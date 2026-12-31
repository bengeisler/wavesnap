//! Drawing representations that are text: rows of cells, as Markdown, HTML and for the terminal.
//! See the [render docs](super).

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::ops::Range;

use super::plot::{
    TimeLabels, left_out, legend, log_line, one_line, same_type, signal_label, value_text,
};
use super::summary::summary;
use super::svg::{DARK, LIGHT};
use super::{Drawing, TermOptions};
use crate::diff::{Diff, same_value};
use crate::recording::Recording;
use crate::representation::{Block, Laid};
use crate::signal::{Kind, SignalId};
use crate::time::Tick;
use crate::value::Value;
use crate::view::View;

/// Cells of a bar.
const BAR: usize = 10;
/// The terminal shows at most this many rows.
const MAX_ROWS: usize = 100;
/// Rows shown before and after one that differs, in the terminal.
const CONTEXT: usize = 2;
/// Tables with more pairs of rows than this are not matched by their keys.
const MAX_PAIRS: usize = 4_000_000;

/// What a column shows; columns with the same one are the same.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Column {
    Start,
    Duration,
    Value(Box<str>),
    Last(Box<str>),
    Bar(Box<str>),
    Note(Box<str>),
}

impl Column {
    fn of(block: &Block) -> Option<Self> {
        Some(match block {
            Block::Start => Self::Start,
            Block::Duration => Self::Duration,
            Block::Value(signal) => Self::Value(signal.clone()),
            Block::Last(signal) => Self::Last(signal.clone()),
            Block::Bar { signal, .. } => Self::Bar(signal.clone()),
            Block::Note { name, .. } => Self::Note(name.clone()),
            Block::Curve(_) | Block::Annotation(_) => return None,
        })
    }

    fn signal(&self) -> Option<&str> {
        match self {
            Self::Value(signal) | Self::Last(signal) | Self::Bar(signal) => Some(signal),
            Self::Start | Self::Duration | Self::Note(_) => None,
        }
    }

    /// The heading: the signal of the first recording that has it, with its unit.
    fn heading(&self, recordings: &[&Recording]) -> String {
        match self {
            Self::Start => "at".to_owned(),
            Self::Duration => "for".to_owned(),
            Self::Note(name) => name.to_string(),
            Self::Value(signal) | Self::Last(signal) | Self::Bar(signal) => (recordings.iter())
                .find_map(|w| w.lookup(signal).map(|id| signal_label(w.decl(id))))
                .unwrap_or_else(|| signal.to_string()),
        }
    }
}

/// A cell: its text, and the value it stands for.
#[derive(Debug, Clone, PartialEq)]
struct Cell {
    text: String,
    data: Data,
}

#[derive(Debug, Clone, PartialEq)]
enum Data {
    /// When a row starts. Never compared: if one row takes longer, all later ones start later.
    Start,
    /// How long it lasts; the last one goes on to the end.
    Duration,
    /// The value at this tick, and whether the signal has others in the section.
    Value(SignalId, Tick, bool),
    /// Not a value of the recording.
    Other,
}

/// One recording as rows.
struct Side<'a> {
    w: &'a Recording,
    view: &'a View,
    labels: TimeLabels,
    rows: Vec<Laid>,
}

impl<'a> Side<'a> {
    /// `end`: of the longer recording, so that both have the same unit of time.
    fn new(w: &'a Recording, view: &'a View, end: Tick) -> Self {
        Side {
            w,
            view,
            labels: TimeLabels::new(w.timebase(), end),
            rows: view.lay_out(w),
        }
    }

    /// The columns of all rows, in the order in which they appear.
    fn columns(&self) -> Vec<Column> {
        let mut known = HashSet::new();
        (self.rows.iter().flat_map(|row| &row.blocks))
            .filter_map(Column::of)
            .filter(|column| known.insert(column.clone()))
            .collect()
    }

    /// The cells of row `i`; `None` where it has no such block.
    fn cells(&self, i: usize, columns: &[Column]) -> Vec<Option<Cell>> {
        let row = &self.rows[i];
        columns
            .iter()
            .map(|column| {
                (row.blocks.iter())
                    .find(|b| Column::of(b).as_ref() == Some(column))
                    .map(|b| self.cell(b, &row.ticks, i + 1 == self.rows.len()))
            })
            .collect()
    }

    fn cell(&self, block: &Block, ticks: &Range<Tick>, last_row: bool) -> Cell {
        let text = |text: String| Cell {
            text,
            data: Data::Other,
        };
        match block {
            Block::Start => Cell {
                text: self.labels.point(ticks.start),
                data: Data::Start,
            },
            Block::Duration => {
                let length = (!last_row).then(|| ticks.end.0 - ticks.start.0);
                Cell {
                    text: length.map_or("to the end".to_owned(), |l| self.labels.length(l)),
                    data: Data::Duration,
                }
            }
            Block::Value(signal) => self.value(signal, ticks, false, |value, partial| {
                if partial {
                    format!("{value} …")
                } else {
                    value
                }
            }),
            Block::Last(signal) => self.value(signal, ticks, true, |value, partial| {
                if partial {
                    format!("… {value}")
                } else {
                    value
                }
            }),
            Block::Bar { signal, low, high } => {
                let fraction = self.w.lookup(signal).and_then(|id| {
                    let x = number(&self.w.decl(id).kind, self.w.value_at(id, last(ticks)))?;
                    Some((x - low) / (high - low))
                });
                self.value(signal, ticks, true, |value, partial| {
                    let gap = if partial { "… " } else { "" };
                    format!("{} {gap}{value}", bar(fraction))
                })
            }
            Block::Note { text: note, .. } => text(note.to_string()),
            Block::Curve(_) | Block::Annotation(_) => text(String::new()),
        }
    }

    /// The first or last value of a signal in `ticks`, written by `write`, which also gets whether
    /// there are others.
    fn value(
        &self,
        signal: &str,
        ticks: &Range<Tick>,
        at_end: bool,
        write: impl Fn(String, bool) -> String,
    ) -> Cell {
        let Some(id) = self.w.lookup(signal) else {
            return Cell {
                text: "–".to_owned(),
                data: Data::Other,
            };
        };
        let tick = if at_end { last(ticks) } else { ticks.start };
        let partial =
            (self.w.trace(id).changes().iter()).any(|(t, _)| *t > ticks.start && *t < ticks.end);
        let value = value_text(
            self.w.decl(id),
            self.view.radix_of(signal),
            self.w.value_at(id, tick),
        );
        Cell {
            text: write(value, partial),
            data: Data::Value(id, tick, partial),
        }
    }

    /// The signals of which every value can be read from the rows: each row has one, it is the only
    /// one, and each row says how long it lasts.
    fn complete(&self, columns: &[Column]) -> HashSet<&'a str> {
        let mut complete: HashSet<&str> =
            (self.w.signals().iter()).map(|d| d.path.as_str()).collect();
        for i in 0..self.rows.len() {
            let cells = self.cells(i, columns);
            let timed = cells.iter().flatten().any(|c| c.data == Data::Duration);
            let whole: HashSet<&str> = (cells.iter().flatten())
                .filter_map(|c| match c.data {
                    Data::Value(id, _, false) => Some(self.w.decl(id).path.as_str()),
                    _ => None,
                })
                .collect();
            complete.retain(|path| timed && whole.contains(path));
        }
        complete
    }

    /// The signals that have a cell, but with others in between.
    fn partial(&self, columns: &[Column]) -> Vec<String> {
        let partial: BTreeSet<usize> = (0..self.rows.len())
            .flat_map(|i| self.cells(i, columns))
            .flatten()
            .filter_map(|c| match c.data {
                Data::Value(id, _, true) => Some(id.index()),
                _ => None,
            })
            .collect();
        (partial.into_iter())
            .map(|i| self.w.signals()[i].path.to_string())
            .collect()
    }
}

/// The last tick of a section.
fn last(ticks: &Range<Tick>) -> Tick {
    Tick(ticks.end.0.saturating_sub(1).max(ticks.start.0))
}

/// For the length of a bar only.
#[allow(clippy::cast_precision_loss, reason = "ten cells don't need more")]
fn number(kind: &Kind, value: &Value) -> Option<f64> {
    match (value, kind) {
        (Value::Int(i), _) => Some(*i as f64),
        (Value::Real(v), Kind::Real { prec }) => Some(*v as f64 / 10f64.powi(i32::from(*prec))),
        _ => None,
    }
}

/// `███░░░░░░░`; empty without a value, or for a range that is none.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "clamped to the length of the bar"
)]
fn bar(fraction: Option<f64>) -> String {
    let full = fraction
        .filter(|f| f.is_finite())
        .map_or(0, |f| (f.clamp(0.0, 1.0) * BAR as f64).round() as usize);
    "█".repeat(full) + &"░".repeat(BAR - full)
}

/// What a cell of the picture shows.
#[derive(Debug, Clone, PartialEq)]
enum Shown {
    /// No such cell in this row.
    Nothing,
    Same(Cell),
    /// Accepted and new.
    Differs(String, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Same,
    /// Only in the accepted recording.
    Gone,
    /// Only in the new one.
    New,
}

#[derive(Debug, Clone, PartialEq)]
struct Line {
    mark: Mark,
    cells: Vec<Shown>,
}

impl Line {
    fn differs(&self) -> bool {
        self.mark != Mark::Same || self.cells.iter().any(|c| matches!(c, Shown::Differs(..)))
    }
}

/// Everything a renderer writes.
pub(super) struct Grid {
    title: Option<String>,
    headings: Vec<String>,
    lines: Vec<Line>,
    /// Lines below the table.
    notes: Vec<String>,
    is_diff: bool,
}

impl Grid {
    pub(super) fn of_recording(w: &Recording, view: &View) -> Self {
        let side = Side::new(w, view, w.end());
        let columns = side.columns();
        let lines = (0..side.rows.len())
            .map(|i| Line {
                mark: Mark::Same,
                cells: (side.cells(i, &columns).into_iter())
                    .map(|c| c.map_or(Shown::Nothing, Shown::Same))
                    .collect(),
            })
            .collect();
        let shown: HashSet<SignalId> = (columns.iter())
            .filter_map(|c| w.lookup(c.signal()?))
            .collect();
        let mut notes = left_out(w, view, &shown);
        let partial = side.partial(&columns);
        if !partial.is_empty() {
            notes.push(format!("shown in part: {}", partial.join(", ")));
        }
        notes.extend((w.log().iter()).map(|e| log_line(&side.labels, e.tick, &e.text)));
        notes.extend(legend(view));
        Grid {
            title: view.title.as_deref().map(str::to_owned),
            headings: columns.iter().map(|c| c.heading(&[w])).collect(),
            lines,
            notes,
            is_diff: false,
        }
    }

    pub(super) fn of_diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> Self {
        let end = old.end().max(new.end());
        let (a, b) = (Side::new(old, view, end), Side::new(new, view, end));
        let mut columns = b.columns();
        for column in a.columns() {
            if !columns.contains(&column) {
                columns.push(column);
            }
        }
        let cells = |side: &Side| -> Vec<Vec<Option<Cell>>> {
            (0..side.rows.len())
                .map(|i| side.cells(i, &columns))
                .collect()
        };
        let (old_cells, new_cells) = (cells(&a), cells(&b));
        let same = |x: &Option<Cell>, y: &Option<Cell>| same_cell(old, new, x.as_ref(), y.as_ref());
        let pairs = align(a.rows.len(), b.rows.len(), |i, j| {
            (a.rows[i].key == b.rows[j].key).then(|| {
                let equal = old_cells[i].iter().zip(&new_cells[j]);
                equal.filter(|(x, y)| same(x, y)).count()
            })
        });
        let one_sided = |mark, cells: &[Option<Cell>]| Line {
            mark,
            cells: (cells.iter().cloned())
                .map(|c| c.map_or(Shown::Nothing, Shown::Same))
                .collect(),
        };
        let text = |c: &Option<Cell>| {
            c.as_ref()
                .map_or_else(|| "–".to_owned(), |c| c.text.clone())
        };
        let lines: Vec<Line> = pairs
            .into_iter()
            .map(|pair| match pair {
                Pair::Gone(i) => one_sided(Mark::Gone, &old_cells[i]),
                Pair::New(j) => one_sided(Mark::New, &new_cells[j]),
                Pair::Both(i, j) => Line {
                    mark: Mark::Same,
                    cells: (old_cells[i].iter().zip(&new_cells[j]))
                        .map(|(x, y)| match y {
                            _ if !same(x, y) => Shown::Differs(text(x), text(y)),
                            Some(cell) => Shown::Same(cell.clone()),
                            None => Shown::Nothing,
                        })
                        .collect(),
                },
            })
            .collect();
        // A signal needs no line of its own if the cells show all of it.
        let mut visible = a.complete(&columns);
        let in_new = b.complete(&columns);
        visible.retain(|path| in_new.contains(path) && lines.iter().any(Line::differs));
        let mut notes = summary(old, new, diff, &visible);
        notes.extend(legend(view));
        Grid {
            title: view.title.as_deref().map(str::to_owned),
            headings: columns.iter().map(|c| c.heading(&[new, old])).collect(),
            lines,
            notes,
            is_diff: true,
        }
    }

    /// A Markdown table.
    pub(super) fn markdown(&self) -> String {
        let mut out = format!("{MARKDOWN_START}\n");
        if let Some(title) = &self.title {
            let _ = writeln!(out, "\n**{}**", markdown_text(title));
        }
        if !self.headings.is_empty() {
            out.push('\n');
            let row = |out: &mut String, cells: &[String]| {
                let _ = writeln!(out, "| {} |", cells.join(" | "));
            };
            let headings: Vec<String> = self.headings.iter().map(|h| markdown_text(h)).collect();
            row(&mut out, &headings);
            let _ = writeln!(out, "|{}", "---|".repeat(headings.len()));
            for line in &self.lines {
                let cells: Vec<String> = (line.cells.iter())
                    .map(|cell| match cell {
                        Shown::Nothing => String::new(),
                        Shown::Same(cell) => markdown_text(&cell.text),
                        Shown::Differs(old, new) => {
                            format!("~~{}~~ **{}**", markdown_text(old), markdown_text(new))
                        }
                    })
                    .collect();
                row(&mut out, &cells);
            }
        }
        for note in &self.notes {
            let _ = writeln!(out, "\n{}", markdown_text(note));
        }
        out
    }

    /// A complete HTML page.
    pub(super) fn html(&self) -> String {
        let mut out = format!(
            "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{}</title>\
             <style>:root{{{LIGHT}}}@media (prefers-color-scheme:dark){{:root{{{DARK}}}}}{CSS}</style></head><body>\n",
            html_text(self.title.as_deref().unwrap_or("wavesnap"))
        );
        if let Some(title) = &self.title {
            let _ = writeln!(out, "<p>{}</p>", html_text(title));
        }
        if self.is_diff {
            out.push_str(
                "<p class=\"muted\"><del>0</del> accepted <ins>1</ins> new \
                 <span class=\"key\"></span> differs</p>\n",
            );
        }
        out.push_str("<table>\n<tr>");
        for heading in &self.headings {
            let _ = write!(out, "<th>{}</th>", html_text(heading));
        }
        out.push_str("</tr>\n");
        for line in &self.lines {
            out.push_str(if line.mark == Mark::Same {
                "<tr>"
            } else {
                "<tr class=\"differs\">"
            });
            for cell in &line.cells {
                let _ = match (cell, line.mark) {
                    (Shown::Nothing, _) => write!(out, "<td></td>"),
                    (Shown::Same(cell), Mark::Same) => {
                        let class = if cell.data == Data::Start {
                            " class=\"muted\""
                        } else {
                            ""
                        };
                        write!(out, "<td{class}>{}</td>", html_text(&cell.text))
                    }
                    (Shown::Same(cell), Mark::Gone) => {
                        write!(out, "<td><del>{}</del></td>", html_text(&cell.text))
                    }
                    (Shown::Same(cell), Mark::New) => {
                        write!(out, "<td><ins>{}</ins></td>", html_text(&cell.text))
                    }
                    (Shown::Differs(old, new), _) => write!(
                        out,
                        "<td class=\"differs\"><del>{}</del> <ins>{}</ins></td>",
                        html_text(old),
                        html_text(new)
                    ),
                };
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</table>\n");
        for note in &self.notes {
            let _ = writeln!(out, "<p class=\"muted\">{}</p>", html_text(note));
        }
        out.push_str("</body></html>\n");
        out
    }

    /// For the terminal. In a table of differences, only rows near one that differs.
    pub(super) fn terminal(&self, opts: &TermOptions) -> Drawing {
        let paint = |text: &str, code: &str| {
            if opts.color {
                format!("\x1b[{code}m{text}\x1b[0m")
            } else {
                text.to_owned()
            }
        };
        let arrow = if opts.ascii { "->" } else { "→" };
        // The width a cell takes, and what is written, which may have colors.
        let written = |cell: &Shown, mark: Mark| -> (usize, String) {
            let width = |s: &str| s.chars().count();
            match (cell, mark) {
                (Shown::Nothing, _) => (0, String::new()),
                (Shown::Same(cell), mark) => {
                    let text = match mark {
                        Mark::Same => cell.text.clone(),
                        Mark::Gone => paint(&cell.text, OLD),
                        Mark::New => paint(&cell.text, NEW),
                    };
                    (width(&cell.text), text)
                }
                (Shown::Differs(old, new), _) => (
                    width(old) + width(new) + width(arrow) + 2,
                    format!("{} {arrow} {}", paint(old, OLD), paint(new, NEW)),
                ),
            }
        };
        let shown = self.shown_lines(opts.context);
        let mut rows: Vec<Vec<(usize, String)>> = vec![
            (self.headings.iter())
                .map(|h| (h.chars().count(), h.clone()))
                .collect(),
        ];
        rows.extend(shown.iter().map(|&i| {
            let line = &self.lines[i];
            line.cells.iter().map(|c| written(c, line.mark)).collect()
        }));
        let widths: Vec<usize> = (0..self.headings.len())
            .map(|c| rows.iter().map(|row| row[c].0).max().unwrap_or(0))
            .collect();
        let format = |mark: &str, row: &[(usize, String)]| {
            let mut out = String::from(mark);
            for ((width, text), column) in row.iter().zip(&widths) {
                out.push_str(text);
                out.push_str(&" ".repeat(column - width + 2));
            }
            out.trim_end().to_owned()
        };
        // Rows that are gone or new have a sign in front, as colors may be missing.
        let signs = self.lines.iter().any(|l| l.mark != Mark::Same);
        let sign = |mark| match mark {
            _ if !signs => "",
            Mark::Same => "  ",
            Mark::Gone => "- ",
            Mark::New => "+ ",
        };
        let gap = if opts.ascii { ":" } else { "⋯" };
        let mut rows = rows.into_iter();
        let headings = rows.next().filter(|h| !h.is_empty());
        let lanes = (headings.iter())
            .map(|h| format(sign(Mark::Same), h))
            .collect();
        let mut plots = Vec::new();
        let mut next = 0;
        let skipped = |out: &mut Vec<String>, from: usize, to: usize| {
            if to > from {
                let s = if to - from == 1 { "" } else { "s" };
                out.push(format!("{gap} {} row{s}", to - from));
            }
        };
        for &i in &shown {
            skipped(&mut plots, next, i);
            next = i + 1;
            let row = rows.next().expect("one per shown line");
            plots.push(format(sign(self.lines[i].mark), &row));
        }
        skipped(&mut plots, next, self.lines.len());
        Drawing {
            title: self.title.clone(),
            lanes,
            plots,
            signals: Vec::new(),
            axis: Vec::new(),
            notes: self.notes.clone(),
            plot_x: 0,
            columns: Vec::new(),
            full: Tick(0)..Tick(0),
            shown: Tick(0)..Tick(0),
        }
    }

    /// The lines the terminal shows.
    fn shown_lines(&self, all: bool) -> Vec<usize> {
        let near = |i: usize| {
            let from = i.saturating_sub(CONTEXT);
            let to = (i + CONTEXT + 1).min(self.lines.len());
            self.lines[from..to].iter().any(Line::differs)
        };
        (0..self.lines.len())
            .filter(|&i| all || !self.is_diff || near(i))
            .take(if all { usize::MAX } else { MAX_ROWS })
            .collect()
    }
}

/// Terminal colors of accepted and new values, as in plots.
const OLD: &str = "2";
const NEW: &str = "31";

/// The first line of a Markdown file, by which wavesnap knows that it wrote it.
pub(super) const MARKDOWN_START: &str = "<!-- written by wavesnap -->";

const CSS: &str = "\
body{margin:12px;background:var(--ws-bg);color:var(--ws-fg);font:13px/1.5 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}\
p{margin:4px 0}.muted,th{color:var(--ws-muted);font-weight:400}\
table{border-collapse:collapse;margin:8px 0}th,td{text-align:left;padding:3px 20px 3px 8px;border-bottom:1px solid var(--ws-grid);white-space:pre}\
th{border-color:var(--ws-muted)}del{color:var(--ws-old)}ins{color:var(--ws-new);font-weight:600;text-decoration:none}\
.differs{background:color-mix(in srgb,var(--ws-diff) 10%,transparent)}\
.key{display:inline-block;width:20px;height:12px;margin-left:12px;background:color-mix(in srgb,var(--ws-diff) 10%,transparent)}\
.muted ins{margin-left:12px}";

/// Whether two cells of matched rows show the same. Values may differ by the tolerance.
fn same_cell(old: &Recording, new: &Recording, x: Option<&Cell>, y: Option<&Cell>) -> bool {
    let (x, y) = match (x, y) {
        (None, None) => return true,
        (Some(x), Some(y)) => (x, y),
        _ => return false,
    };
    match (&x.data, &y.data) {
        (Data::Start, Data::Start) => true,
        (Data::Value(old_id, from, old_more), Data::Value(new_id, to, new_more)) => {
            let (od, nd) = (old.decl(*old_id), new.decl(*new_id));
            let (a, b) = (old.value_at(*old_id, *from), new.value_at(*new_id, *to));
            // With a tolerance, further values may be noise.
            let more = old_more == new_more || nd.tolerance > 0;
            more && same_type(od, nd) && same_value(a, od, b, nd)
        }
        _ => x == y,
    }
}

/// Rows of the accepted and the new recording that belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pair {
    Both(usize, usize),
    Gone(usize),
    New(usize),
}

/// Matches `n` rows with `m` others in their order, so that as many cells as possible are the same.
/// `equal` counts them; `None` if the rows can't belong together.
fn align(n: usize, m: usize, equal: impl Fn(usize, usize) -> Option<usize>) -> Vec<Pair> {
    if n.saturating_mul(m) > MAX_PAIRS {
        let common = (0..n.min(m)).flat_map(|i| match equal(i, i) {
            Some(_) => vec![Pair::Both(i, i)],
            None => vec![Pair::Gone(i), Pair::New(i)],
        });
        let rest = (m.min(n)..n)
            .map(Pair::Gone)
            .chain((n.min(m)..m).map(Pair::New));
        return common.chain(rest).collect();
    }
    // The best for the rows from i and j on. A match counts even if no cell is the same.
    let at = |i, j| i * (m + 1) + j;
    let mut best = vec![0_usize; at(n, m) + 1];
    let score = |i, j| equal(i, j).map(|cells| cells + 1);
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let skip = best[at(i + 1, j)].max(best[at(i, j + 1)]);
            let both = score(i, j).map_or(0, |s| s + best[at(i + 1, j + 1)]);
            best[at(i, j)] = skip.max(both);
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut pairs = Vec::new();
    while i < n || j < m {
        let here = best[at(i, j)];
        let both = i < n && j < m;
        if both && score(i, j).is_some_and(|s| s + best[at(i + 1, j + 1)] == here) {
            pairs.push(Pair::Both(i, j));
            i += 1;
            j += 1;
        } else if j == m || (both && best[at(i + 1, j)] == here) {
            pairs.push(Pair::Gone(i));
            i += 1;
        } else {
            pairs.push(Pair::New(j));
            j += 1;
        }
    }
    pairs
}

/// Text that Markdown shows as it is, on one line.
fn markdown_text(text: &str) -> String {
    let chars: Vec<char> = one_line(text).chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let word = |i: Option<usize>| {
            i.and_then(|i| chars.get(i))
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
        };
        let special = match c {
            '\\' | '`' | '*' | '~' | '|' | '<' | '>' | '&' | '[' | ']' | '$' => true,
            // Within a word, as in `raw_level`, it has no meaning.
            '_' => !(word(i.checked_sub(1)) && word(Some(i + 1))),
            // Would make a list or a heading at the start of a line.
            '#' | '+' | '-' | '=' => i == 0,
            _ => false,
        };
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn html_text(text: &str) -> String {
    super::svg::escape(&one_line(text))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;
    use proptest::sample::Index;

    use super::*;
    use crate::diff::tests::pair;
    use crate::{Cut, Recorder, Representation, Row, Section, Table, Timebase, diff};

    /// A tank fills, heats and drains, 100 ms per cycle. `fill` in cycles; `stuck`: the heater stays
    /// on while it drains.
    fn tank(fill: u64, stuck: bool) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
        let step = rec.enumeration("step", ["Idle", "Fill", "Heat", "Drain"]);
        let (valve, heater) = (rec.bool("valve"), rec.bool("heater"));
        let level = rec.real("level", 1);
        rec.unit(level, "l");
        for t in 0..32 {
            rec.tick(t);
            let now = match t {
                _ if (3..3 + fill).contains(&t) => "Fill",
                _ if (3 + fill..13 + fill).contains(&t) => "Heat",
                _ if (13 + fill..17 + fill).contains(&t) => "Drain",
                _ => "Idle",
            };
            rec.set(step, now);
            rec.set(valve, now == "Fill");
            rec.set(heater, now == "Heat" || (stuck && now == "Drain"));
            rec.set(level, if now == "Fill" { 4.0 } else { 0.0 });
        }
        rec.finish()
    }

    fn view() -> View {
        View::of(Table::of(["step", "valve", "heater"])).title("Fill, heat, drain")
    }

    fn grid(old: &Recording, new: &Recording, view: &View) -> Grid {
        Grid::of_diff(old, new, &diff(old, new), view)
    }

    fn terminal(grid: &Grid) -> Vec<String> {
        let text = grid.terminal(&TermOptions::default()).to_string();
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn one_step_takes_longer_and_a_valve_is_stuck() {
        let grid = grid(&tank(8, false), &tank(10, true), &view());
        assert_eq!(
            terminal(&grid),
            [
                "Fill, heat, drain",
                "at       for               step   valve  heater",
                "0 ms     300 ms            Idle   0      0",
                "300 ms   800 ms → 1000 ms  Fill   1      0",
                "1300 ms  1000 ms           Heat   0      1",
                "2300 ms  400 ms            Drain  0      0 → 1",
                "2700 ms  to the end        Idle   0      0",
                // Not in the table, so it is named here.
                "level: differs 1100–1300 ms (by at most 4.0 l)",
            ]
        );
        insta::assert_snapshot!("tank_diff.html", grid.html());
    }

    #[test]
    fn a_recording_as_markdown() {
        let view = view().legend("heater", "only on *below* the limit | see `docs`");
        insta::assert_snapshot!(
            "tank.md",
            Grid::of_recording(&tank(8, false), &view).markdown()
        );
    }

    #[test]
    fn rows_can_be_gone_or_new() {
        let record = |steps: &[&'static str]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let step = rec.enumeration("step", ["A", "B", "C", "D"]);
            for (t, s) in (0..).zip(steps) {
                rec.tick(t);
                rec.set(step, s);
            }
            rec.finish()
        };
        let (old, new) = (record(&["A", "B", "D"]), record(&["A", "C", "D"]));
        let view = View::of(Table::of(["step"]));
        let grid = grid(&old, &new, &view);
        assert_eq!(
            terminal(&grid),
            [
                "  at      for         step",
                "  tick 0  1 tick      A",
                "- tick 1  1 tick      B",
                "+ tick 1  1 tick      C",
                "  tick 2  to the end  D",
            ]
        );
        let html = grid.html();
        assert!(html.contains("<tr class=\"differs\"><td><del>tick 1</del></td>"));
        assert!(html.contains("<tr class=\"differs\"><td><ins>tick 1</ins></td>"));
        let colors = grid.terminal(&TermOptions::default().color(true));
        assert_eq!(
            colors.plots[1],
            "- \x1b[2mtick 1\x1b[0m  \x1b[2m1 tick\x1b[0m      \x1b[2mB\x1b[0m"
        );
        let ascii = grid.terminal(&TermOptions::default().ascii(true));
        assert_eq!((ascii.lanes.len(), ascii.plots.len()), (1, 4));
    }

    /// Every block of a text.
    #[derive(Debug)]
    struct Blocks;

    impl Representation for Blocks {
        fn sections(&self, _: &Recording) -> Vec<Cut> {
            // Out of order, twice the same tick, and one after the end.
            [(4, "b"), (0, "a"), (4, "ignored"), (99, "late")]
                .map(|(t, key)| Cut::new(Tick(t), key))
                .to_vec()
        }

        fn draw(&self, section: &Section, row: &mut Row) {
            row.start();
            row.value("n");
            row.last("n");
            row.bar("n", 0.0, 10.0);
            if section.start() > Tick(0) {
                row.note("remark", section.key());
            }
        }
    }

    fn count(values: &[u8], tolerance: u8) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let n = rec.int::<u8>("n");
        rec.tolerance(n, tolerance);
        for (t, v) in (0..).zip(values) {
            rec.tick(t);
            rec.set(n, *v);
        }
        rec.finish()
    }

    #[test]
    fn a_cell_says_if_there_is_more() {
        let w = count(&[1, 1, 3, 3, 12, 12], 0);
        let grid = Grid::of_recording(&w, &View::of(Blocks));
        assert_eq!(
            terminal(&grid),
            [
                "at      n    n    n               remark",
                "tick 0  1 …  … 3  ███░░░░░░░ … 3",
                "tick 4  12   12   ██████████ 12   b",
                "shown in part: n",
            ]
        );
    }

    /// The line of a signal is only left out if the table shows all its values, in both recordings.
    #[test]
    fn a_signal_that_changes_within_a_row_keeps_its_line() {
        #[derive(Debug)]
        struct First(bool);
        impl Representation for First {
            fn draw(&self, _: &Section, row: &mut Row) {
                if self.0 {
                    row.duration();
                }
                row.value("n");
            }
        }
        let line = "n: differs tick 1";
        let (flat, step) = (count(&[1, 1], 0), count(&[1, 2], 0));
        for (old, new) in [(&flat, &step), (&step, &flat)] {
            let grid = grid(old, new, &View::of(First(true)));
            assert_eq!(grid.notes, [line]);
        }
        // Without the durations, the table doesn't show when something happens.
        let (old, new) = (count(&[1, 1], 0), count(&[2, 2], 0));
        let notes = |timed| grid(&old, &new, &View::of(First(timed))).notes;
        assert_eq!(notes(true), [""; 0]);
        assert_eq!(notes(false), ["n: differs ticks 0–1"]);
    }

    #[test]
    fn a_tolerance_applies_to_cells() {
        let old = count(&[1, 1, 3, 3, 12, 12], 0);
        let differing = |new: &Recording| {
            let grid = grid(&old, new, &View::of(Blocks));
            let cells = grid.lines.iter().flat_map(|l| &l.cells);
            cells.filter(|c| matches!(c, Shown::Differs(..))).count()
        };
        assert_eq!(differing(&count(&[1, 1, 3, 3, 12, 12], 0)), 0);
        assert_eq!(differing(&count(&[1, 1, 3, 3, 12, 13], 1)), 0);
        // The value at the start is the same, but not that there is another one later.
        assert_eq!(differing(&count(&[1, 1, 3, 3, 12, 13], 0)), 3);
        assert_eq!(differing(&count(&[1, 1, 3, 3, 14, 14], 1)), 3);
    }

    #[test]
    fn bars() {
        #[derive(Debug)]
        struct Shifted;
        impl Representation for Shifted {
            fn draw(&self, _: &Section, row: &mut Row) {
                row.bar("n", 10.0, 20.0);
            }
        }
        let bars = [
            None,
            Some(-1.0),
            Some(0.24),
            Some(0.25),
            Some(2.0),
            Some(f64::NAN),
        ]
        .map(bar);
        assert_eq!(
            bars.map(|b| b.matches('█').count()),
            [0, 0, 2, 3, 10, 0],
            "rounded, within the range"
        );
        let grid = Grid::of_recording(&count(&[14], 0), &View::of(Shifted));
        assert_eq!(terminal(&grid), ["n", "████░░░░░░ 14"], "from low to high");
        let real = Kind::Real { prec: 2 };
        assert_eq!(number(&real, &Value::Real(150)), Some(1.5));
    }

    #[test]
    fn long_tables_are_cut_in_the_terminal() {
        let record = |odd: Option<u64>| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (n, x) = (rec.int::<u64>("n"), rec.bool("x"));
            for t in 0..150 {
                rec.tick(t);
                rec.set(n, t);
                rec.set(x, Some(t) == odd);
            }
            rec.finish()
        };
        let view = View::of(Table::of(["n", "x"]));
        let whole = terminal(&Grid::of_recording(&record(None), &view));
        assert_eq!(whole.len(), 1 + MAX_ROWS + 1);
        assert_eq!(whole.last().unwrap(), "⋯ 50 rows");
        let near = terminal(&grid(&record(None), &record(Some(70)), &view));
        assert_eq!(
            near,
            [
                "at       for     n   x",
                "⋯ 68 rows",
                "tick 68  1 tick  68  0",
                "tick 69  1 tick  69  0",
                "tick 70  1 tick  70  0 → 1",
                "tick 71  1 tick  71  0",
                "tick 72  1 tick  72  0",
                "⋯ 77 rows",
            ]
        );
        let all = TermOptions::default().context(true);
        assert_eq!(
            grid(&record(None), &record(Some(70)), &view)
                .terminal(&all)
                .plots
                .len(),
            150
        );
        let near = terminal(&grid(&record(None), &record(Some(3)), &view));
        assert_eq!(
            near[..3],
            ["at      for     n  x", "⋯ 1 row", "tick 1  1 tick  1  0"]
        );
    }

    #[test]
    fn rows_are_matched_by_key_and_cells() {
        use Pair::{Both, Gone, New};
        let align = |old: &[(u8, u8)], new: &[(u8, u8)]| {
            align(old.len(), new.len(), |i, j| {
                (old[i].0 == new[j].0).then(|| usize::from(old[i].1 == new[j].1))
            })
        };
        assert_eq!(align(&[], &[(1, 0)]), [New(0)]);
        assert_eq!(align(&[(1, 0)], &[]), [Gone(0)]);
        assert_eq!(align(&[(1, 0)], &[(2, 0)]), [Gone(0), New(0)]);
        // Of two rows with the same key, the one with the same cells.
        assert_eq!(align(&[(1, 5)], &[(1, 0), (1, 5)]), [New(0), Both(0, 1)]);
        assert_eq!(align(&[(1, 0), (1, 5)], &[(1, 5)]), [Gone(0), Both(1, 0)]);
        assert_eq!(
            align(&[(1, 0), (2, 0), (3, 0)], &[(1, 1), (3, 0)]),
            [Both(0, 0), Gone(1), Both(2, 1)]
        );
        // Too many to compare each with each.
        let n = 2100;
        let pairs = super::align(n, n + 1, |i, _| (i != 7).then_some(1));
        assert_eq!(pairs[6..10], [Both(6, 6), Gone(7), New(7), Both(8, 8)]);
        assert_eq!(pairs.last(), Some(&New(n)));
        let pairs = super::align(n + 1, n, |_, _| Some(1));
        assert_eq!(pairs.last(), Some(&Gone(n)));
    }

    #[test]
    fn text_is_escaped() {
        let md = [
            ("raw_level", "raw_level"),
            ("_a_", "\\_a\\_"),
            ("a|b*c", "a\\|b\\*c"),
            ("# 1", "\\# 1"),
            ("-1", "\\-1"),
            ("a-b", "a-b"),
            ("two\nlines", "two lines"),
        ];
        for (text, escaped) in md {
            assert_eq!(markdown_text(text), escaped);
        }
        assert_eq!(html_text("<b>\n&"), "&lt;b&gt; &amp;");
    }

    /// Sections anywhere, keys and blocks at random.
    #[derive(Debug, Clone)]
    struct Random {
        cuts: Vec<(Index, bool)>,
        blocks: Vec<(u8, usize)>,
    }

    impl Representation for Random {
        fn sections(&self, recording: &Recording) -> Vec<Cut> {
            let mut ticks: Vec<Tick> = (recording.ids())
                .flat_map(|id| recording.trace(id).changes().iter().map(|(t, _)| *t))
                .collect();
            ticks.push(Tick(0));
            (self.cuts.iter())
                .map(|(i, key)| Cut::new(*i.get(&ticks), if *key { "a" } else { "b" }))
                .collect()
        }

        fn draw(&self, _: &Section, row: &mut Row) {
            for (kind, signal) in &self.blocks {
                let signal = ["sig0", "grp.sig1", "sig2", "missing"][*signal];
                match kind {
                    0 => row.start(),
                    1 => row.duration(),
                    2 => row.value(signal),
                    3 => row.last(signal),
                    4 => row.bar(signal, 0.0, 100.0),
                    _ => row.note("remark", "x"),
                }
            }
        }
    }

    fn random() -> impl Strategy<Value = View> {
        let table = prop::collection::vec(
            prop::sample::select(vec!["sig0", "grp", "sig2", "missing"]),
            0..4,
        );
        let cuts = prop::collection::vec((any::<Index>(), any::<bool>()), 0..6);
        let blocks = prop::collection::vec((0..6u8, 0..4usize), 0..6);
        prop_oneof![
            table.prop_map(|signals| View::of(Table::of(signals))),
            (cuts, blocks).prop_map(|(cuts, blocks)| View::of(Random { cuts, blocks })),
        ]
    }

    /// The best score there is, by trying everything.
    fn best(old: &[(u8, u8)], new: &[(u8, u8)]) -> usize {
        let (Some((o, old_rest)), Some((n, new_rest))) = (old.split_first(), new.split_first())
        else {
            return 0;
        };
        let skip = best(old_rest, new).max(best(old, new_rest));
        if o.0 == n.0 {
            skip.max(1 + usize::from(o.1 == n.1) + best(old_rest, new_rest))
        } else {
            skip
        }
    }

    proptest! {
        #[test]
        fn the_best_match_is_found(
            old in prop::collection::vec((0..3u8, 0..2u8), 0..6),
            new in prop::collection::vec((0..3u8, 0..2u8), 0..6),
        ) {
            let pairs = align(old.len(), new.len(), |i, j| {
                (old[i].0 == new[j].0).then(|| usize::from(old[i].1 == new[j].1))
            });
            let score = |p: &Pair| match *p {
                Pair::Both(i, j) => 1 + usize::from(old[i].1 == new[j].1),
                _ => 0,
            };
            prop_assert_eq!(pairs.iter().map(score).sum::<usize>(), best(&old, &new));
            // Every row is there once, in order.
            let olds = pairs.iter().filter_map(|p| match p {
                Pair::Both(i, _) | Pair::Gone(i) => Some(*i),
                Pair::New(_) => None,
            });
            prop_assert!(olds.eq(0..old.len()));
            let news = pairs.iter().filter_map(|p| match p {
                Pair::Both(_, j) | Pair::New(j) => Some(*j),
                Pair::Gone(_) => None,
            });
            prop_assert!(news.eq(0..new.len()));
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1024))]

        /// Whatever a representation does, no difference goes unnoticed: each signal that differs has
        /// a line below the table, or the table shows all of it and marks something.
        #[test]
        fn no_difference_is_hidden((old, new) in pair(), view in random()) {
            let d = diff(&old, &new);
            let grid = Grid::of_diff(&old, &new, &d, &view);
            let marked = grid.lines.iter().any(Line::differs);
            for signal in &d.signals {
                let start = format!("{}: ", signal.path);
                let named = grid.notes.iter().any(|n| n.starts_with(&start));
                let heading = |h: &String| h.split(' ').next() == Some(signal.path.as_str());
                prop_assert!(named || (marked && grid.headings.iter().any(heading)), "{}", signal.path);
            }
            if !d.is_empty() {
                prop_assert!(marked || !grid.notes.is_empty());
            }
        }

        /// The same recording has no marks, and every value is shown or its signal is named.
        #[test]
        fn a_picture_names_its_gaps((w, _) in pair(), view in random()) {
            let same = grid(&w, &w, &view);
            prop_assert!(!same.lines.iter().any(Line::differs));
            prop_assert_eq!(&same.notes, &Vec::<String>::new());
            let grid = Grid::of_recording(&w, &view);
            for decl in w.signals() {
                let path = decl.path.as_str();
                let heading = |h: &String| h.split(' ').next() == Some(path);
                let named = |n: &String| {
                    n.split([' ', ',', ':']).any(|word| word == path)
                };
                prop_assert!(grid.headings.iter().any(heading) || grid.notes.iter().any(named), "{path}");
            }
        }

        /// All outputs can be written: Markdown rows have as many cells as the heading, and HTML tags
        /// are closed.
        #[test]
        fn renders_anything((old, new) in pair(), view in random(), color in any::<bool>()) {
            let grid = grid(&old, &new, &view);
            let markdown = grid.markdown();
            let bars = |line: &str| line.replace("\\\\", "").replace("\\|", "").matches('|').count();
            let rows: Vec<&str> = markdown.lines().filter(|l| l.starts_with('|')).collect();
            prop_assert!(rows.iter().all(|r| bars(r) == bars(rows[0])), "{markdown}");
            let html = grid.html();
            for tag in ["tr", "td", "del", "ins", "p"] {
                let open = html.matches(&format!("<{tag}>")).count() + html.matches(&format!("<{tag} ")).count();
                prop_assert_eq!(open, html.matches(&format!("</{tag}>")).count(), "{}", tag);
            }
            let _ = grid.terminal(&TermOptions::default().color(color)).to_string();
        }
    }
}
