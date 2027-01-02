//! A table as an image, and the differences between two. It looks like the table on the page of `cargo wavesnap report`.

use std::fmt::Write as _;

use super::{Grid, Line, LogLine, Mark, Shown};
use crate::render::beside;
use crate::render::diagram::{self, Pair, bar_style, colors, legend_svg, pair, value, wash};
use crate::render::names::Columns;
use crate::render::svg::{CHAR, FONT, MARGIN, n, page, text, wrap, wrapped};
use crate::render::way::Way;

/// A row with one line of text.
const ROW: f64 = 25.0;
/// The height of more lines, and where a text stands in its row.
const LINE: f64 = 18.0;
const BASE: f64 = 17.0;
/// On the left and on the right of each cell.
const LEFT: f64 = 8.0;
const RIGHT: f64 = 20.0;
/// The size of a small curve.
const WAY: [f64; 2] = [92.0, 16.0];
/// As wide as an image is at least, in characters, so that lines below the table have room.
const LEAST: usize = 60;

/// Where the cells are.
struct Places {
    /// The left end of each column, and the right end of the last one.
    columns: Vec<f64>,
    /// The first and the last one of each heading.
    headings: Vec<[usize; 2]>,
}

impl Places {
    fn new(grid: &Grid, lines: &[&Line]) -> Self {
        let sign = if grid.has_signs() {
            chars(grid.sign(Mark::Gone).trim_end()).max(chars(grid.sign(Mark::New).trim_end()))
                + LEFT
                + RIGHT / 2.0
        } else {
            0.0
        };
        let mut columns = vec![MARGIN + sign];
        let mut headings = Vec::new();
        for (last, heading) in grid.columns() {
            let first = last + 1 - heading.columns;
            let start = columns[first];
            for c in first..=last {
                let widest = lines
                    .iter()
                    .map(|line| width_of(&line.cells[c], line.mark, grid));
                let widest = widest.fold(0.0, f64::max);
                // What belongs together is closer.
                let right = if c == last { RIGHT } else { RIGHT / 2.0 };
                columns.push(columns[c] + LEFT + widest + right);
            }
            let least = start + LEFT + chars(&heading.text) + RIGHT;
            let end = columns.len() - 1;
            columns[end] = columns[end].max(least);
            headings.push([first, last]);
        }
        Self { columns, headings }
    }

    fn end(&self) -> f64 {
        self.columns[self.columns.len() - 1]
    }
}

pub(super) fn draw(grid: &Grid) -> String {
    let folds = grid.folds();
    let is_shown = |i: &usize| !folds.iter().any(|fold| fold.contains(i));
    let lines: Vec<&Line> = (0..grid.lines.len())
        .filter(is_shown)
        .map(|i| &grid.lines[i])
        .collect();
    let places = Places::new(grid, &lines);
    let legend = Columns::new(&grid.short, LEAST);
    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    let least =
        2.0 * MARGIN + legend.width.max(LEAST).max(diagram::key_width(&grid.sides)) as f64 * CHAR;
    let beside_width = beside::svg_width(&grid.beside);
    let width = (places.end() + beside_width + MARGIN).max(least);

    let mut body = String::new();
    let mut y = MARGIN;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a few hundred characters"
    )]
    let most = ((width - 2.0 * MARGIN) / CHAR) as usize;
    for line in grid.title.iter().flat_map(|title| wrap(title, most)) {
        text(&mut body, MARGIN, y + FONT, "", &line);
        y += FONT + 8.0;
    }
    y = legend_svg(&mut body, &legend, y);
    if grid.is_diff {
        y += FONT;
        colors(&mut body, y, grid.has_failures(), &grid.sides);
        y += 8.0;
    }
    y = rows(&mut body, grid, &places, y);
    y += 6.0;
    for note in &grid.notes {
        y = wrapped(&mut body, MARGIN, y, width, 4.0, note);
    }
    let styles = diagram::styles(false) + CSS + bar_style(&body);
    let mark = grid.mark.as_deref();
    page([width, y + MARGIN], &body, &styles, mark, &grid.sides)
}

/// The headings, all rows that are shown, and what is next to them. Returns the y below them.
fn rows(body: &mut String, grid: &Grid, places: &Places, mut y: f64) -> f64 {
    for ([first, last], heading) in places.headings.iter().zip(&grid.headings) {
        let x = if heading.is_right {
            places.columns[last + 1] - RIGHT - chars(&heading.text)
        } else {
            places.columns[*first] + LEFT
        };
        text(body, x, y + BASE, "muted", &heading.text);
    }
    y += ROW;
    rule(body, [MARGIN, places.end()], y, "axis");
    let folds = grid.folds();
    // The top and the bottom of each line.
    let mut heights = vec![None; grid.lines.len()];
    for (i, line) in grid.lines.iter().enumerate() {
        if let Some(fold) = folds.iter().find(|fold| fold.contains(&i)) {
            if fold.start == i {
                let what = format!("⋯ {} {}", fold.len(), grid.what_is_in(fold));
                rect(body, "fold", [MARGIN, y, places.end() - MARGIN, ROW]);
                text(body, MARGIN + LEFT, y + BASE, "muted", &what);
                y += ROW;
            }
            continue;
        }
        let is_after_gap = folds.iter().any(|fold| fold.end == i);
        let height = height_of(line);
        let class = match line.mark {
            Mark::Same => "",
            Mark::Gone => "area gone",
            Mark::New => "area fresh",
        };
        if !class.is_empty() {
            rect(body, class, [MARGIN, y, places.end() - MARGIN, height]);
            let sign = grid.sign(line.mark);
            text(body, MARGIN + LEFT, y + BASE, &class[5..], sign.trim_end());
        }
        let is_first = heights.iter().all(Option::is_none) && folds.iter().all(|f| f.start > i);
        if grid.has_signs() && !is_first {
            rule(body, [MARGIN, places.columns[0]], y, "grid");
        }
        for ((last, heading), [first, _]) in grid.columns().zip(&places.headings) {
            let is_repeated = !is_after_gap && grid.is_repeated(i, (last, heading));
            if is_repeated {
                continue;
            }
            if !is_first {
                rule(
                    body,
                    [places.columns[*first], places.columns[last + 1]],
                    y,
                    "grid",
                );
            }
            for c in *first..=last {
                let ends = [places.columns[c] + LEFT, places.columns[c + 1]];
                let right = if c == last { RIGHT } else { RIGHT / 2.0 };
                let at = [ends[0], ends[1] - right, y];
                cell(body, grid, line, c, at, heading.is_right);
            }
        }
        heights[i] = Some([y, y + height]);
        y += height;
    }
    rule(body, [MARGIN, places.end()], y, "grid");
    beside::svg(body, &grid.beside, &heights, places.end(), &grid.sides);
    y
}

/// A cell between `left` and `right`, in the row at `top`.
fn cell(
    body: &mut String,
    grid: &Grid,
    line: &Line,
    c: usize,
    [left, right, top]: [f64; 3],
    is_right: bool,
) {
    let cell = &line.cells[c];
    let base = top + BASE;
    let x = if is_right {
        right - width_of(cell, line.mark, grid)
    } else {
        left
    };
    let own = match line.mark {
        Mark::Same => "",
        Mark::Gone => "gone",
        Mark::New => "fresh",
    };
    match cell {
        Shown::Nothing => {}
        Shown::Same(cell) => {
            let class = match line.mark {
                Mark::Same if cell.is_start() && !line.is_end => "muted",
                _ => own,
            };
            value(body, x, base, class, &cell.text);
        }
        Shown::Differs {
            old,
            new,
            tolerance,
            fails,
            ..
        } => pair(
            body,
            [x, base],
            [old, new],
            tolerance.as_deref(),
            Pair::of(*fails, &grid.sides),
        ),
        Shown::Way { old, new, .. } => {
            let class = match (line.mark, old) {
                (Mark::Gone, _) => "gone-line",
                (Mark::New, _) | (_, Some(_)) => "fresh-line",
                _ => "new",
            };
            let mut draw = |way: &Option<Way>, class: &str| {
                if let Some(way) = way {
                    let d = way.path([left, top + (ROW - WAY[1]) / 2.0], WAY);
                    let _ = write!(body, r#"<path class="{class}" d="{d}"/>"#);
                }
            };
            draw(old, "gone-line");
            draw(new, class);
        }
        Shown::Log(entries) => {
            for (k, entry) in (0_u8..).zip(entries) {
                log_line(body, grid, entry, [left, base + f64::from(k) * LINE], own);
            }
        }
    }
}

/// An entry of the log. `own`: the class of its row.
fn log_line(body: &mut String, grid: &Grid, entry: &LogLine, [x, y]: [f64; 2], own: &str) {
    let class = match entry.mark {
        Mark::Same => own,
        Mark::Gone => "gone",
        Mark::New => "fresh",
    };
    if let Some([old, new]) = &entry.moved {
        let after = "after ";
        text(body, x, y, class, after);
        let x = x + chars(after);
        pair(body, [x, y], [old, new], None, Pair::Fails);
        let x = x + chars(old) + CHAR + chars(new);
        text(body, x, y, class, &format!(": {}", entry.text));
        return;
    }
    let written = format!("{}{}", sign_of(grid, entry), entry.text);
    if entry.mark != Mark::Same {
        wash(body, class, x, y, written.chars().count());
    }
    text(body, x, y, class, &written);
}

fn sign_of(grid: &Grid, entry: &LogLine) -> String {
    match entry.mark {
        Mark::Same => String::new(),
        mark => grid.sides.before(mark),
    }
}

/// How wide the content of a cell is.
fn width_of(cell: &Shown, mark: Mark, grid: &Grid) -> f64 {
    match cell {
        Shown::Way { .. } => WAY[0],
        Shown::Log(entries) => {
            let width = |entry: &LogLine| match &entry.moved {
                Some([old, new]) => {
                    chars("after ")
                        + chars(old)
                        + CHAR
                        + chars(new)
                        + chars(": ")
                        + chars(&entry.text)
                }
                None => chars(&sign_of(grid, entry)) + chars(&entry.text),
            };
            entries.iter().map(width).fold(0.0, f64::max)
        }
        _ => {
            #[allow(clippy::cast_precision_loss, reason = "a few characters")]
            let width = diagram::width_of(cell) as f64 * CHAR;
            let _ = mark;
            width
        }
    }
}

fn height_of(line: &Line) -> f64 {
    let entries = line.cells.iter().map(|cell| match cell {
        Shown::Log(entries) => entries.len(),
        _ => 1,
    });
    #[allow(clippy::cast_precision_loss, reason = "a few lines")]
    let more = (entries.max().unwrap_or(1).max(1) - 1) as f64;
    ROW + more * LINE
}

#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn chars(text: &str) -> f64 {
    text.chars().count() as f64 * CHAR
}

fn rule(body: &mut String, [from, to]: [f64; 2], y: f64, class: &str) {
    let _ = write!(
        body,
        r#"<path class="{class}" d="M{} {}H{}"/>"#,
        n(from),
        n(y),
        n(to)
    );
}

fn rect(body: &mut String, class: &str, [x, y, width, height]: [f64; 4]) {
    let _ = write!(
        body,
        r#"<rect class="{class}" x="{}" y="{}" width="{}" height="{}"/>"#,
        n(x),
        n(y),
        n(width),
        n(height)
    );
}

/// What a table has in addition to a diagram.
const CSS: &str = "\
.wavesnap .fold{fill:var(--ws-muted);fill-opacity:.1}\
.wavesnap path.moment{fill:none;stroke:var(--ws-blue);stroke-width:1.5}.wavesnap text.moment{fill:var(--ws-blue)}\
.wavesnap .explains.beside{fill:var(--ws-blue)}.wavesnap .explains.gone{fill:var(--ws-gone)}.wavesnap .explains.fresh{fill:var(--ws-fresh)}\
.wavesnap .behind{fill:var(--ws-bg)}";
