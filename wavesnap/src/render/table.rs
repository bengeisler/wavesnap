//! Drawing representations made of rows: cells, as Markdown, HTML and for the terminal, and messages as
//! arrows, see [`diagram`](super::diagram). See the [render docs](super).

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;

use super::diagram::{self, Arrow, Item, Layout, Tone, brackets};
use super::log::Entry;
use super::names::{Columns, Names};
use super::plot::{
    TimeLabels, event_lines, last_lines, left_out, log_line, one_line, same_type, value_text,
};
use super::sides::Sides;
use super::spans::{Measured, Span, spans};
use super::summary::{Visible, summary, within_tolerance};
use super::svg::{DARK, LIGHT, NAMED_DARK, NAMED_LIGHT};
use super::x_axis::XAxis;
use super::{Drawing, TermOptions};
use crate::align::{Pair, align};
use crate::diff::{Diff, LogDiff, MessageDiff, Near, field_tolerance, same_value};
use crate::recording::Recording;
use crate::recording::over::Reach;
use crate::representation::{Block, Output};
use crate::review::mark;
use crate::signal::{Deviation, Kind, SignalDecl, SignalId};
use crate::time::Tick;
use crate::value::Value;
use crate::view::{Radix, View};

/// Cells of a bar.
const BAR: usize = 10;
/// The terminal shows at most this many rows.
const MAX_ROWS: usize = 100;

/// After a tolerance that doesn't allow the difference, where there is no gray. Equally long.
pub(super) const EXCEEDED: &str = " ✗";
pub(super) const ASCII_EXCEEDED: &str = " !";
/// The same time decides between rows that are otherwise equally similar, however many there are.
const TIES: usize = 1_000_000;
/// Rows shown before and after one that differs.
const CONTEXT: usize = 2;
/// If there are fewer unchanged rows, it isn't worth it to leave them out.
const LEAST_FOLDED: usize = 3;

/// Marks the end of the recording in a table. Next to messages, the lines of their participants end.
const END: &str = "■";
const ASCII_END: &str = "#";

/// The heading of the time since the row before, and what it is without Unicode.
const DELTA: &str = "Δ";
const ASCII_DELTA: &str = "dt";

/// What a column shows; columns with the same one are the same.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Column {
    Start,
    After,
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
            Block::After => Self::After,
            Block::Duration => Self::Duration,
            Block::Value(signal) => Self::Value(signal.clone()),
            Block::Last(signal) => Self::Last(signal.clone()),
            Block::Bar { signal, .. } => Self::Bar(signal.clone()),
            Block::Note { name, .. } => Self::Note(name.clone()),
            Block::Curve(_)
            | Block::Annotation(_)
            | Block::Arrow(_)
            | Block::Log(_)
            | Block::Explanation(..)
            | Block::Span(..)
            | Block::Participants(_) => {
                return None;
            }
        })
    }

    fn signal(&self) -> Option<&str> {
        match self {
            Self::Value(signal) | Self::Last(signal) | Self::Bar(signal) => Some(signal),
            Self::Start | Self::After | Self::Duration | Self::Note(_) => None,
        }
    }

    /// The heading: the signal of the first recording that has it, with its unit.
    /// `time_unit`: that of all times, if they have the same.
    fn heading(&self, recordings: &[&Recording], names: &Names, time_unit: Option<&str>) -> String {
        let time = |what: &str| match time_unit {
            Some(unit) => format!("{what} [{unit}]"),
            None => what.to_owned(),
        };
        match self {
            Self::Start => time("@"),
            Self::After => time(DELTA),
            Self::Duration => time("for"),
            Self::Note(name) => name.to_string(),
            Self::Value(signal) | Self::Last(signal) | Self::Bar(signal) => (recordings.iter())
                .find_map(|w| w.lookup(signal).map(|id| names.signal(w.decl(id))))
                .unwrap_or_else(|| signal.to_string()),
        }
    }
}

/// A cell: its text, and the value it stands for.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cell {
    pub(super) text: String,
    data: Data,
}

impl Cell {
    /// The signal whose value it shows.
    fn signal(&self) -> Option<SignalId> {
        match self.data {
            Data::Value(id, ..) => Some(id),
            _ => None,
        }
    }

    /// Whether it says when a row starts, which is never compared.
    pub(super) fn is_start(&self) -> bool {
        matches!(self.data, Data::Start | Data::End)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Data {
    /// When a row starts. Never compared: if one row takes longer, all later ones start later.
    Start,
    /// How long after the one before it starts, with both ticks.
    After(Range<Tick>),
    /// How long it lasts.
    Duration(Range<Tick>),
    /// Nothing to show or compare: the row before isn't there.
    Unknown,
    /// When the end is. Compared, as nothing follows that would be later as well.
    End,
    /// The value at this tick, and whether the signal has others in the section.
    Value(SignalId, Tick, bool),
    /// Not a value of the recording.
    Other,
}

/// The messages of a [`Block::Span`].
type SpanEnds = Option<(usize, Option<usize>)>;

/// One recording as rows.
pub(super) struct Side<'a> {
    pub(super) w: &'a Recording,
    view: &'a View,
    labels: TimeLabels,
    /// For the time since the row before.
    lengths: TimeLabels,
    /// Whether times have their unit, as it isn't in the heading.
    with_unit: bool,
    rows: Vec<SideRow<'a>>,
    /// Who the representation wants above the arrows.
    participants: Vec<Box<str>>,
    /// From one message to another, see [`Block::Span`].
    spans: Vec<(Box<str>, SpanEnds)>,
}

/// A row of a representation. If it shows several messages, there is one for each.
#[derive(Clone)]
struct SideRow<'a> {
    ticks: Range<Tick>,
    /// Ticks since the start of the row before, if that is known.
    after: Option<u64>,
    key: String,
    blocks: Vec<Block>,
    message: Option<SideMessage<'a>>,
    /// The position of a log entry.
    log: Option<usize>,
    /// Not a row of the representation, but in place of so many messages.
    left_out: usize,
    /// Not a row of the representation, but the end of the recording.
    is_end: bool,
}

/// What a row of its own shows.
enum Happened {
    Message(usize),
    Log(usize),
}

/// A part of a sequence diagram.
#[derive(Debug, Clone)]
pub(super) struct Window {
    /// Where rows are shown. Between two of them, it is said how many messages are left out.
    pub(super) ticks: Vec<Range<u64>>,
    /// The messages between these participants, or all.
    pub(super) pairs: Vec<[Box<str>; 2]>,
    /// The usual time from one message to the next.
    pub(super) usual: u64,
    /// How the time from one to the next is written.
    pub(super) lengths: TimeLabels,
}

impl Window {
    /// Whether a row is in it, or left out in between.
    fn covers(&self, w: &Recording, row: &SideRow) -> bool {
        let (Some(first), Some(last)) = (self.ticks.first(), self.ticks.last()) else {
            return false;
        };
        let is_concerned = |m: &SideMessage| {
            let m = &w.messages()[m.index];
            let has = |pair: &[Box<str>; 2]| pair.contains(&m.from) && pair.contains(&m.to);
            self.pairs.is_empty() || self.pairs.iter().any(has)
        };
        (first.start..last.end).contains(&row.ticks.start.0)
            && row.message.as_ref().is_none_or(is_concerned)
    }
}

#[derive(Clone)]
struct SideMessage<'a> {
    index: usize,
    explanations: Vec<Box<str>>,
    fields: Vec<(&'a SignalDecl, &'a Value)>,
}

impl<'a> Side<'a> {
    /// `end`: of the longer recording, so that both have the same unit of time.
    pub(super) fn new(w: &'a Recording, view: &'a View, end: Tick) -> Self {
        let is_drawing = view.output() == Output::Drawing;
        let mut participants = Vec::new();
        let mut spans = Vec::new();
        let mut rows: Vec<SideRow> = Vec::new();
        for laid in view.lay_out(w) {
            let mut events = Vec::new();
            let mut explanations = Vec::new();
            let mut cells = Vec::new();
            for block in laid.blocks {
                match block {
                    Block::Arrow(i) if i < w.messages().len() => events.push(Happened::Message(i)),
                    Block::Log(i) if i < w.log().len() => events.push(Happened::Log(i)),
                    Block::Arrow(_) | Block::Log(_) => {}
                    Block::Explanation(i, text) => explanations.push((i, text)),
                    Block::Span(label, ends) => spans.push((label, ends)),
                    Block::Participants(names) => {
                        for name in names {
                            if !participants.contains(&name) {
                                participants.push(name);
                            }
                        }
                    }
                    block => cells.push(block),
                }
            }
            let mut add = |ticks: Range<Tick>, key: String, blocks, message, log| {
                let before = rows.last().map_or(0, |row| row.ticks.start.0);
                rows.push(SideRow {
                    after: Some(ticks.start.0.saturating_sub(before)),
                    ticks,
                    key,
                    blocks,
                    message,
                    log,
                    left_out: 0,
                    is_end: false,
                });
            };
            // Nothing to show, such as the time before the first message.
            if events.is_empty() && !(is_drawing && cells.is_empty()) {
                add(laid.ticks, laid.key.to_string(), cells, None, None);
                continue;
            }
            for (k, event) in events.into_iter().enumerate() {
                // Only the times are repeated.
                let blocks = (cells.iter())
                    .filter(|b| k == 0 || matches!(b, Block::Start | Block::After))
                    .cloned()
                    .collect();
                let end = laid.ticks.end;
                match event {
                    Happened::Message(index) => {
                        let m = &w.messages()[index];
                        let key = format!("{}>{}:{}", m.from, m.to, m.name);
                        let own = explanations.iter().filter(|(i, _)| *i == index);
                        let message = SideMessage {
                            index,
                            explanations: own.map(|(_, text)| text.clone()).collect(),
                            fields: w.message_fields(index),
                        };
                        add(m.tick..end, key, blocks, Some(message), None);
                    }
                    Happened::Log(index) => {
                        let entry = &w.log()[index];
                        let key = format!("log {}", entry.text);
                        add(entry.tick..end, key, blocks, None, Some(index));
                    }
                }
            }
        }
        // The end has the time columns of the other rows. Without any, it can't be shown.
        let is_time = |b: &&Block| matches!(b, Block::Start | Block::After | Block::Duration);
        let mut times: Vec<Block> = Vec::new();
        for block in rows.iter().flat_map(|row| &row.blocks).filter(is_time) {
            if !times.iter().any(|b| Column::of(b) == Column::of(block)) {
                times.push(block.clone());
            }
        }
        if let Some(last) = rows.last().filter(|_| !times.is_empty()) {
            rows.push(SideRow {
                ticks: w.end()..w.end(),
                after: Some(w.end().0.saturating_sub(last.ticks.start.0)),
                key: "(end)".to_owned(),
                blocks: times,
                message: None,
                log: None,
                left_out: 0,
                is_end: true,
            });
        }
        Side {
            w,
            view,
            labels: TimeLabels::new(w.timebase(), end)
                .with_zero(w.zero())
                .along(XAxis::of(None, w, |decl| decl.path.to_string()).map(Rc::new)),
            lengths: TimeLabels::new(w.timebase(), end),
            with_unit: false,
            rows,
            participants,
            spans,
        }
    }

    /// The rulers whose messages have rows. `line_of`: the line of a row.
    fn measured(&self, line_of: impl Fn(usize) -> Option<usize>) -> Vec<Measured> {
        let row_of = |message: usize| {
            let is_it = |row: &SideRow| row.message.as_ref().is_some_and(|m| m.index == message);
            self.rows.iter().position(is_it)
        };
        let messages = self.w.messages();
        (self.spans.iter())
            .filter_map(|(label, ends)| {
                let (from, to) = (*ends)?;
                let end = match to {
                    Some(to) => row_of(to)?,
                    None => self.rows.iter().position(|row| row.is_end)?,
                };
                let until = to.map_or(self.w.end(), |to| messages[to].tick);
                Some(Measured {
                    label: label.clone(),
                    rows: [line_of(row_of(from)?)?, line_of(end)?],
                    ticks: until.0.saturating_sub(messages[from].tick.0),
                    is_whole: to.is_some(),
                })
            })
            .collect()
    }

    /// Lines about rulers that start nowhere.
    fn without_span(&self) -> impl Iterator<Item = String> {
        let nowhere = self.spans.iter().filter(|(_, ends)| ends.is_none());
        nowhere.map(|(label, _)| format!("{label}: never"))
    }

    /// Whether every row is a message or a log entry, with nothing next to it but times.
    pub(super) fn has_only_messages(&self) -> bool {
        self.own_rows().all(|row| {
            let is_time = |b: &Block| matches!(b, Block::Start | Block::After);
            (row.message.is_some() || row.log.is_some()) && row.blocks.iter().all(is_time)
        })
    }

    /// When the rows start that are in a part.
    pub(super) fn ticks_in(&self, window: &Window) -> Vec<u64> {
        let rows = self.own_rows().filter(|row| window.covers(self.w, row));
        rows.map(|row| row.ticks.start.0).collect()
    }

    /// Only the rows in a part.
    fn part(&self, window: &Window) -> Side<'a> {
        let mut rows: Vec<SideRow> = Vec::new();
        let mut left_out = 0;
        let mut before = None;
        for row in self.own_rows().filter(|row| window.covers(self.w, row)) {
            let tick = row.ticks.start.0;
            if !window.ticks.iter().any(|ticks| ticks.contains(&tick)) {
                left_out += 1;
                continue;
            }
            if left_out > 0 {
                rows.push(SideRow {
                    ticks: row.ticks.clone(),
                    after: None,
                    key: "(left out)".to_owned(),
                    blocks: Vec::new(),
                    message: None,
                    log: None,
                    left_out: std::mem::take(&mut left_out),
                    is_end: false,
                });
                before = None;
            }
            rows.push(SideRow {
                after: before.map(|before| tick - before),
                ..row.clone()
            });
            before = Some(tick);
        }
        Side {
            rows,
            labels: self.labels.clone(),
            lengths: window.lengths.clone(),
            // Only those with a message here.
            participants: Vec::new(),
            spans: self.spans.clone(),
            ..*self
        }
    }

    /// Lines about what no row shows.
    pub(super) fn left_out(&self) -> Vec<String> {
        let mut notes = left_out(self.w, self.view, &HashSet::new());
        notes.extend(self.hidden_messages());
        notes
    }

    fn hidden_messages(&self) -> Option<String> {
        let hidden = self.w.messages().len() - self.messages().len();
        let s = if hidden == 1 { "" } else { "s" };
        (hidden > 0).then(|| format!("not shown: {hidden} message{s}"))
    }

    /// From how many ticks on it is worth showing that time passes between two rows.
    fn long_time(&self) -> u64 {
        let mut times: Vec<u64> = (self.own_rows().skip(1))
            .filter_map(|row| row.after.filter(|after| *after > 0))
            .collect();
        times.sort_unstable();
        match times.get(times.len() / 2) {
            Some(usual) if times.len() >= 4 => usual * 4,
            _ => u64::MAX,
        }
    }

    /// The messages that have an arrow.
    pub(super) fn messages(&self) -> HashSet<usize> {
        (self.rows.iter())
            .filter_map(|row| Some(row.message.as_ref()?.index))
            .collect()
    }

    /// The log entries that have a row.
    fn log(&self) -> HashSet<usize> {
        self.rows.iter().filter_map(|row| row.log).collect()
    }

    /// The text of the log entry in row `i`.
    fn log_text(&self, i: usize) -> Option<String> {
        match self.rows[i].left_out {
            0 => {}
            1 => return Some("1 message left out".to_owned()),
            count => return Some(format!("{count} messages left out")),
        }
        Some(one_line(&self.w.log()[self.rows[i].log?].text))
    }

    /// The rows of the representation, without the end.
    fn own_rows(&self) -> impl Iterator<Item = &SideRow<'a>> {
        self.rows.iter().filter(|row| !row.is_end)
    }

    /// Whether each row says how long after the one before it starts.
    fn has_after(&self) -> bool {
        self.own_rows()
            .all(|row| row.blocks.iter().any(|b| matches!(b, Block::After)))
    }

    /// Whether there is a row for the end that says when it is.
    fn shows_end(&self) -> bool {
        let has_time = |row: &SideRow| row.blocks.iter().any(|b| matches!(b, Block::Start));
        self.rows
            .last()
            .is_some_and(|row| row.is_end && has_time(row))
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
        if row.is_end {
            return self.end_cells(row, columns);
        }
        columns
            .iter()
            .map(|column| {
                (row.blocks.iter())
                    .find(|b| Column::of(b).as_ref() == Some(column))
                    .map(|b| self.cell(b, row))
            })
            .collect()
    }

    /// The cells of the end. In a text, its symbol stands in the column of durations, or else in the first
    /// one that isn't a time.
    fn end_cells(&self, row: &SideRow, columns: &[Column]) -> Vec<Option<Cell>> {
        let is_time = |c: &Column| matches!(c, Column::Start | Column::After);
        let symbol = (columns.iter().position(|c| *c == Column::Duration))
            .or_else(|| columns.iter().position(|c| !is_time(c)))
            .filter(|_| self.view.output() == Output::Table);
        columns
            .iter()
            .enumerate()
            .map(|(i, column)| {
                let has = |b: &Block| Column::of(b).as_ref() == Some(column);
                match column {
                    Column::Start if row.blocks.iter().any(has) => {
                        let cell = self.cell(&Block::Start, row);
                        Some(Cell {
                            data: Data::End,
                            ..cell
                        })
                    }
                    Column::After if row.blocks.iter().any(has) => Some(Cell {
                        text: match row.after.unwrap_or(0) {
                            after if self.labels.axis.is_some() => {
                                self.way(&(Tick(row.ticks.start.0 - after)..row.ticks.start))
                            }
                            after => self.length(after),
                        },
                        data: Data::After(after_of(row, row.after.unwrap_or(0))),
                    }),
                    _ if Some(i) == symbol => Some(Cell {
                        text: END.to_owned(),
                        data: Data::Other,
                    }),
                    _ => None,
                }
            })
            .collect()
    }

    fn cell(&self, block: &Block, row: &SideRow) -> Cell {
        let ticks = &row.ticks;
        let text = |text: String| Cell {
            text,
            data: Data::Other,
        };
        match block {
            Block::Start => Cell {
                text: if self.with_unit {
                    self.labels.point(ticks.start)
                } else {
                    self.labels.label(ticks.start)
                },
                data: Data::Start,
            },
            Block::After => match row.after {
                Some(after) if self.labels.axis.is_some() => Cell {
                    text: self.way(&after_of(row, after)),
                    data: Data::After(after_of(row, after)),
                },
                Some(after) if !self.with_unit => Cell {
                    text: self.lengths.amount(after),
                    data: Data::After(after_of(row, after)),
                },
                Some(after) => Cell {
                    text: self.length(after),
                    data: Data::After(after_of(row, after)),
                },
                None => Cell {
                    text: String::new(),
                    data: Data::Unknown,
                },
            },
            Block::Duration => Cell {
                text: self.way(ticks),
                data: Data::Duration(ticks.clone()),
            },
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
            Block::Curve(_)
            | Block::Annotation(_)
            | Block::Arrow(_)
            | Block::Log(_)
            | Block::Explanation(..)
            | Block::Span(..)
            | Block::Participants(_) => text(String::new()),
        }
    }

    fn way(&self, ticks: &Range<Tick>) -> String {
        let [with_unit, without] = self.labels.way(ticks);
        if self.with_unit { with_unit } else { without }
    }

    fn length(&self, ticks: u64) -> String {
        if self.with_unit {
            self.labels.length(ticks)
        } else {
            self.labels.amount(ticks)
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
        let changes = self.w.trace(id).changes();
        let next = changes.partition_point(|(t, _)| *t <= ticks.start);
        let partial = changes.get(next).is_some_and(|(t, _)| *t < ticks.end);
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
        for (i, row) in self.rows.iter().enumerate().filter(|(_, row)| !row.is_end) {
            let cells = self.cells(i, columns);
            let timed = row.blocks.iter().any(|b| matches!(b, Block::Duration));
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

/// The time from `after` ticks before the start of a row to its start.
fn after_of(row: &SideRow, after: u64) -> Range<Tick> {
    Tick(row.ticks.start.0 - after)..row.ticks.start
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
pub(super) enum Shown {
    /// No such cell in this row.
    Nothing,
    Same(Cell),
    /// Accepted and new.
    Differs {
        old: String,
        new: String,
        /// `(±0.05)`, if the signal has one.
        tolerance: Option<String>,
        /// Whether it doesn't allow that.
        fails: bool,
    },
}

/// A cell of a single row.
fn only(cell: Option<Cell>) -> Shown {
    let cell = cell.filter(|cell| cell.data != Data::Unknown);
    cell.map_or(Shown::Nothing, Shown::Same)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mark {
    Same,
    /// Only in the accepted recording.
    Gone,
    /// Only in the new one.
    New,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub(super) mark: Mark,
    pub(super) cells: Vec<Shown>,
    pub(super) arrow: Option<Arrow>,
    /// A log entry.
    pub(super) log: Option<String>,
    /// Much time has passed since the line before.
    pub(super) is_late: bool,
    /// The end of the recording.
    pub(super) is_end: bool,
}

impl Line {
    pub(super) fn differs(&self) -> bool {
        self.mark != Mark::Same
            || self
                .cells
                .iter()
                .any(|c| matches!(c, Shown::Differs { fails: true, .. }))
            || self.arrow.as_ref().is_some_and(Arrow::differs)
    }

    /// Whether something isn't the same although the tolerance allows it.
    fn deviates(&self) -> bool {
        self.cells
            .iter()
            .any(|c| matches!(c, Shown::Differs { fails: false, .. }))
            || self.arrow.as_ref().is_some_and(Arrow::deviates)
    }
}

/// Everything a renderer writes.
pub(super) struct Grid {
    pub(super) title: Option<String>,
    /// Abbreviations and what they stand for.
    pub(super) short: Vec<(String, String)>,
    pub(super) headings: Vec<String>,
    /// The participants of the messages.
    pub(super) lanes: Vec<String>,
    pub(super) lines: Vec<Line>,
    /// Brackets next to the arrows.
    pub(super) spans: Vec<Span>,
    /// Log entries that differ and have no row, and how times are written.
    pub(super) log: Vec<Entry>,
    pub(super) labels: TimeLabels,
    /// Lines below the table.
    pub(super) notes: Vec<String>,
    pub(super) is_diff: bool,
    /// Of the recording, if there is only one.
    pub(super) mark: Option<String>,
    /// What the two recordings are called.
    pub(super) sides: Sides,
}

/// Who takes part in the messages: as the representation says, then in the order of their messages.
fn participants(sides: &[&Side]) -> Vec<Box<str>> {
    let mut all: Vec<Box<str>> = Vec::new();
    let wanted = sides.iter().flat_map(|side| &side.participants);
    let shown = sides.iter().flat_map(|side| {
        (side.rows.iter().filter_map(|row| row.message.as_ref()))
            .map(|m| &side.w.messages()[m.index])
            .flat_map(|m| [&m.from, &m.to])
    });
    for name in wanted.chain(shown) {
        if !all.contains(name) {
            all.push(name.clone());
        }
    }
    all
}

/// `(±0.05)`, after two values that aren't the same: how far the `expected` one allows the other one to be.
fn tolerance_text(
    decl: &SignalDecl,
    radix: Radix,
    deviation: Deviation,
    expected: &Value,
) -> String {
    let expected = match expected {
        Value::Int(i) => *i,
        Value::Real(units) => i128::from(*units),
        _ => 0,
    };
    let units = deviation.around(expected);
    let tolerance = match decl.kind {
        Kind::Real { .. } => Value::Real(i64::try_from(units).unwrap_or(i64::MAX)),
        _ => Value::Int(units),
    };
    format!("(±{})", value_text(decl, radix, &tolerance))
}

/// The arrow of a row, for a message of the accepted recording, the new one, or both.
fn arrow(
    old: Option<(&Side, &SideMessage)>,
    new: Option<(&Side, &SideMessage)>,
    lanes: &[Box<str>],
    names: &Names,
) -> Option<Arrow> {
    let (side, message) = new.or(old)?;
    let m = &side.w.messages()[message.index];
    let lane = |name: &str| lanes.iter().position(|l| **l == *name);
    let field = |decl: &SignalDecl, values: Vec<(&SignalDecl, &Value, Tone)>| {
        let (name, unit) = names.field(decl);
        let mut parts = vec![(name, Tone::Field)];
        let count = values.len();
        for (i, (decl, value, tone)) in values.into_iter().enumerate() {
            let mut text = value_text(decl, side.view.radix_of_field(decl), value);
            if let Some(unit) = unit.as_ref().filter(|_| i + 1 == count) {
                text = format!("{text} {unit}");
            }
            parts.push((text, tone));
        }
        Item(parts)
    };
    let mut items = vec![Item(vec![(names.short(&m.name), Tone::Name)])];
    let (Some((_, before)), Some(_)) = (old, new) else {
        let only = message.fields.iter();
        items.extend(only.map(|&(decl, value)| field(decl, vec![(decl, value, Tone::Value)])));
        return Some(Arrow {
            from: lane(&m.from)?,
            to: lane(&m.to)?,
            items,
            explanations: message.explanations.clone(),
        });
    };
    let find = |fields: &[(&SignalDecl, &Value)], decl: &SignalDecl| {
        fields.iter().position(|(d, _)| d.path == decl.path)
    };
    for &(decl, value) in &message.fields {
        let values = match find(&before.fields, decl).map(|i| before.fields[i]) {
            Some((od, ov)) if same_value(ov, od, value, decl, Deviation::default()) => {
                vec![(decl, value, Tone::Value)]
            }
            Some((od, ov)) => {
                let mut item = field(decl, vec![(od, ov, Tone::Old), (decl, value, Tone::New)]);
                if !decl.tolerance.is_zero() && same_type(od, decl) {
                    let tolerance = field_tolerance(decl, message.index);
                    let is_allowed = same_value(ov, od, value, decl, tolerance);
                    let text = tolerance_text(decl, side.view.radix_of_field(decl), tolerance, ov);
                    let tone = if is_allowed {
                        Tone::Allowed
                    } else {
                        Tone::Exceeded
                    };
                    item.0.push((text, tone));
                }
                items.push(item);
                continue;
            }
            None => vec![(decl, value, Tone::New)],
        };
        items.push(field(decl, values));
    }
    for &(decl, value) in &before.fields {
        if find(&message.fields, decl).is_none() {
            items.push(field(decl, vec![(decl, value, Tone::Old)]));
        }
    }
    Some(Arrow {
        from: lane(&m.from)?,
        to: lane(&m.to)?,
        items,
        explanations: message.explanations.clone(),
    })
}

/// What the rows show of a difference, if they mark anything at all.
fn visible<'a>(
    a: &Side<'a>,
    b: &Side<'a>,
    columns: &[Column],
    diff: &Diff,
    differs: bool,
) -> Visible<'a> {
    // A signal needs no line of its own if the cells show all of it.
    let mut signals = a.complete(columns);
    let in_new = b.complete(columns);
    signals.retain(|path| in_new.contains(path) && differs);
    // Neither does a message with an arrow. That it is only late shows in the time after the one before,
    // of this one or an earlier one.
    let (in_a, in_b) = (a.messages(), b.messages());
    let timed = a.has_after() && b.has_after() && differs;
    let messages = (diff.messages.iter().enumerate())
        .filter(|(_, m)| match m {
            MessageDiff::Missing(i) => in_a.contains(i),
            MessageDiff::Extra(j) => in_b.contains(j),
            MessageDiff::Changed {
                expected: i,
                actual: j,
                ..
            } => {
                let same_time = a.w.messages()[*i].tick == b.w.messages()[*j].tick;
                in_a.contains(i) && in_b.contains(j) && (same_time || timed)
            }
        })
        .map(|(k, _)| k)
        .collect();
    Visible {
        signals,
        messages,
        end: a.shows_end() && b.shows_end(),
    }
}

/// The log entries that differ and that no row shows, as for messages in [`visible`].
fn hidden_log(a: &Side, b: &Side, diff: &Diff, differs: bool) -> Vec<Entry> {
    let (in_a, in_b) = (a.log(), b.log());
    let timed = a.has_after() && b.has_after() && differs;
    (diff.log.iter())
        .filter(|entry| match entry {
            LogDiff::Missing(i) => !in_a.contains(i),
            LogDiff::Extra(j) => !in_b.contains(j),
            LogDiff::Moved {
                expected: old,
                actual: new,
            } => !(in_a.contains(old) && in_b.contains(new) && timed),
        })
        .map(|entry| Entry::of_diff(a.w, b.w, entry))
        .collect()
}

/// The rows of a recording. `long`: from how many ticks on much time has passed.
fn lines(side: &Side, columns: &[Column], who: &[Box<str>], names: &Names, long: u64) -> Vec<Line> {
    (side.rows.iter().enumerate())
        .map(|(i, row)| Line {
            mark: Mark::Same,
            is_late: !row.is_end && i > 0 && row.after.is_some_and(|after| after > long),
            is_end: row.is_end,
            log: side.log_text(i),
            arrow: (row.message.as_ref()).and_then(|m| arrow(None, Some((side, m)), who, names)),
            cells: (side.cells(i, columns).into_iter()).map(only).collect(),
        })
        .collect()
}

fn columns_of_both(a: &Side, b: &Side) -> Vec<Column> {
    let mut columns = b.columns();
    for column in a.columns() {
        if !columns.contains(&column) {
            columns.push(column);
        }
    }
    columns
}

/// The rows of the accepted recording (`a`) and the new one, matched, with the brackets next to them.
fn lines_of_both(
    a: &Side,
    b: &Side,
    columns: &[Column],
    who: &[Box<str>],
    names: &Names,
    long: u64,
) -> (Vec<Line>, Vec<Span>) {
    let cells = |side: &Side| -> Vec<Vec<Option<Cell>>> {
        (0..side.rows.len())
            .map(|i| side.cells(i, columns))
            .collect()
    };
    let (old_cells, new_cells) = (cells(a), cells(b));
    let compare = Compare::new(a, b);
    let same = |x: &Option<Cell>, y: &Option<Cell>| compare.same(x.as_ref(), y.as_ref());
    let pairs = align(a.rows.len(), b.rows.len(), |i, j| {
        (a.rows[i].key == b.rows[j].key).then(|| {
            let equal = old_cells[i].iter().zip(&new_cells[j]);
            // What a message says counts more than when it was sent.
            let same = equal.filter(|(x, y)| same(x, y)).count()
                + 2 * equal_fields(&a.rows[i], &b.rows[j]);
            // Of several that are the same, such as cyclic ones, the one at the same time.
            let is_same_time = a.rows[i].ticks.start == b.rows[j].ticks.start;
            // One more for the match itself, which `align` counts as well.
            (same + 1) * TIES - 1 + usize::from(is_same_time)
        })
    });
    let old_message = |i: usize| a.rows[i].message.as_ref().map(|m| (a, m));
    let new_message = |j: usize| b.rows[j].message.as_ref().map(|m| (b, m));
    let one_sided = |mark, cells: &[Option<Cell>], arrow, log| Line {
        mark,
        arrow,
        log,
        is_late: false,
        is_end: false,
        cells: (cells.iter().cloned()).map(only).collect(),
    };
    let line_of = |is_it: &dyn Fn(&Pair) -> bool| pairs.iter().position(is_it);
    let old = a.measured(|row| {
        line_of(&|pair| matches!(pair, Pair::Gone(i) | Pair::Both(i, _) if *i == row))
    });
    let new = b.measured(|row| {
        line_of(&|pair| matches!(pair, Pair::New(j) | Pair::Both(_, j) if *j == row))
    });
    let tolerance = (b.w.time_tolerance(), b.view.names.is_some());
    let spans = spans(Some(&old), &new, tolerance, &b.labels);
    let lines = pairs
        .into_iter()
        .map(|pair| match pair {
            Pair::Gone(i) => {
                let arrow = arrow(old_message(i), None, who, names);
                one_sided(Mark::Gone, &old_cells[i], arrow, a.log_text(i))
            }
            Pair::New(j) => {
                let arrow = arrow(None, new_message(j), who, names);
                one_sided(Mark::New, &new_cells[j], arrow, b.log_text(j))
            }
            Pair::Both(i, j) => Line {
                mark: Mark::Same,
                is_late: !b.rows[j].is_end
                    && j > 0
                    && b.rows[j].after.is_some_and(|after| after > long),
                is_end: b.rows[j].is_end,
                log: b.log_text(j),
                arrow: arrow(old_message(i), new_message(j), who, names),
                cells: (old_cells[i].iter().zip(&new_cells[j]))
                    .map(|(x, y)| compare.shown(x.as_ref(), y.as_ref(), b.view))
                    .collect(),
            },
        })
        .collect();
    (lines, spans)
}

impl Grid {
    /// Whether something has the background of what makes the test fail.
    pub(super) fn has_failures(&self) -> bool {
        self.lines.iter().any(Line::differs) || self.log.iter().any(Entry::differs)
    }

    pub(super) fn of_recording(w: &Recording, view: &View) -> Self {
        let side = Side::new(w, view, w.end());
        let names = Names::new(view, vec![w]);
        let who = participants(&[&side]);
        let columns = side.columns();
        let lines = lines(&side, &columns, &who, &names, side.long_time());
        let shown: HashSet<SignalId> = (columns.iter())
            .filter_map(|c| w.lookup(c.signal()?))
            .collect();
        let mut notes = left_out(w, view, &shown);
        let partial = side.partial(&columns);
        if !partial.is_empty() {
            notes.push(format!("shown in part: {}", partial.join(", ")));
        }
        if view.output() == Output::Drawing {
            notes.extend(side.hidden_messages());
            notes.extend(side.without_span());
            let shown = side.log();
            let hidden = (w.log().iter().zip(0..)).filter(|(_, i)| !shown.contains(i));
            notes.extend(hidden.map(|(e, _)| log_line(&side.labels, e.tick, &e.text)));
        } else {
            notes.extend(event_lines(w, &side.labels));
        }
        notes.extend(last_lines(view));
        let headings = (columns.iter())
            .map(|c| c.heading(&[w], &names, Some(side.labels.unit())))
            .collect();
        let participants = who.iter().map(|name| names.short(name)).collect();
        Grid {
            title: view.title.as_deref().map(str::to_owned),
            short: names.legend(),
            headings,
            lanes: participants,
            lines,
            spans: spans(None, &side.measured(Some), (0, false), &side.labels),
            log: Vec::new(),
            labels: side.labels,
            notes,
            is_diff: false,
            mark: (view.output() == Output::Drawing).then(|| mark(w)),
            sides: Sides::of(view),
        }
    }

    pub(super) fn of_diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> Self {
        let end = old.end().max(new.end());
        let (mut a, mut b) = (Side::new(old, view, end), Side::new(new, view, end));
        let has_same_unit = a.labels.unit() == b.labels.unit();
        (a.with_unit, b.with_unit) = (!has_same_unit, !has_same_unit);
        let (a, b) = (a, b);
        let time_unit = has_same_unit.then(|| b.labels.unit());
        let columns = columns_of_both(&a, &b);
        let names = Names::new(view, vec![old, new]);
        let who = participants(&[&b, &a]);
        let (lines, spans) = lines_of_both(&a, &b, &columns, &who, &names, b.long_time());
        let differs = lines.iter().any(Line::differs);
        let visible = visible(&a, &b, &columns, diff, differs);
        let sides = Sides::of(view);
        let mut notes = summary(old, new, diff, &visible, &b.labels, &sides);
        let shown: BTreeSet<usize> = (0..b.rows.len())
            .flat_map(|i| b.cells(i, &columns))
            .flatten()
            .filter_map(|cell| cell.signal())
            .map(SignalId::index)
            .collect();
        let shown = shown.into_iter().map(SignalId::from_index);
        // If the recordings have names, this is nothing special.
        if !sides.are_named() {
            notes.extend(shown.filter_map(|id| within_tolerance(old, new, diff, id)));
        }
        notes.extend(b.without_span());
        notes.extend(last_lines(view));
        let headings = (columns.iter())
            .map(|c| c.heading(&[new, old], &names, time_unit))
            .collect();
        let participants = who.iter().map(|name| names.short(name)).collect();
        Grid {
            title: view.title.as_deref().map(str::to_owned),
            short: names.legend(),
            headings,
            lanes: participants,
            lines,
            spans,
            log: hidden_log(&a, &b, diff, differs),
            labels: b.labels,
            notes,
            is_diff: true,
            mark: None,
            sides,
        }
    }

    /// A part of a sequence diagram of one recording, or of an accepted one and a new one.
    pub(super) fn part(sides: &[Side], window: &Window, view: &View) -> Self {
        let parts: Vec<Side> = sides.iter().map(|side| side.part(window)).collect();
        let recordings: Vec<&Recording> = parts.iter().rev().map(|side| side.w).collect();
        let names = Names::new(view, recordings.clone());
        let (columns, who, (lines, spans)) = match parts.as_slice() {
            [a, b] => {
                let (columns, who) = (columns_of_both(a, b), participants(&[b, a]));
                let lines = lines_of_both(a, b, &columns, &who, &names, window.usual);
                (columns, who, lines)
            }
            [side, ..] => {
                let (columns, who) = (side.columns(), participants(&[side]));
                let lines = lines(side, &columns, &who, &names, window.usual);
                let spans = spans(None, &side.measured(Some), (0, false), &side.labels);
                (columns, who, (lines, spans))
            }
            [] => (Vec::new(), Vec::new(), (Vec::new(), Vec::new())),
        };
        let labels = sides[sides.len() - 1].labels.clone();
        let headings = (columns.iter())
            .map(|c| {
                let is_after = *c == Column::After;
                let labels = if is_after { &window.lengths } else { &labels };
                c.heading(&recordings, &names, Some(labels.unit()))
            })
            .collect();
        Grid {
            title: None,
            headings,
            lanes: who.iter().map(|name| names.short(name)).collect(),
            short: names.legend(),
            lines,
            spans,
            log: Vec::new(),
            labels,
            notes: Vec::new(),
            is_diff: false,
            mark: None,
            sides: Sides::of(view),
        }
    }

    /// Whether rows have a sign in front, as some are gone or new.
    pub(super) fn has_signs(&self) -> bool {
        self.lines.iter().any(|line| line.mark != Mark::Same)
    }

    /// The sign of a row, if there are any.
    fn sign(&self, mark: Mark) -> String {
        if self.has_signs() {
            self.sides.sign(mark)
        } else {
            String::new()
        }
    }

    /// An image with the messages as arrows.
    pub(super) fn svg(&self) -> String {
        diagram::svg(self)
    }

    /// A Markdown table.
    pub(super) fn markdown(&self) -> String {
        let mut out = format!("{MARKDOWN_START}\n");
        if let Some(title) = &self.title {
            let _ = writeln!(out, "\n**{}**", markdown_text(title));
        }
        let short = |(short, meaning): &(String, String)| {
            format!("{} = {}", markdown_text(short), markdown_text(meaning))
        };
        if !self.short.is_empty() {
            let entries: Vec<String> = self.short.iter().map(short).collect();
            let _ = writeln!(out, "\n{}", entries.join(", "));
        }
        if let Some(key) = self.sides.key(false).filter(|_| self.is_diff) {
            let _ = writeln!(out, "\n{}", markdown_text(&key));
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
                        Shown::Differs {
                            old,
                            new,
                            tolerance,
                            fails,
                        } => {
                            let tolerance = after(tolerance.as_deref(), *fails, false);
                            let (old, new) = (markdown_text(old), markdown_text(new));
                            if self.sides.are_named() {
                                format!("{old} / {new}{tolerance}")
                            } else {
                                format!("~~{old}~~ **{new}**{tolerance}")
                            }
                        }
                    })
                    .collect();
                row(&mut out, &cells);
            }
        }
        let plain = TermOptions::default();
        for entry in &self.log {
            let text = entry.terminal(&self.labels, &plain);
            let _ = writeln!(out, "\nlog  {}", markdown_text(&text));
        }
        for note in &self.notes {
            let _ = writeln!(out, "\n{}", markdown_text(note));
        }
        out
    }

    /// A complete HTML page.
    pub(super) fn html(&self) -> String {
        let named = if self.sides.are_named() {
            format!(
                ":root{{{NAMED_LIGHT}}}@media (prefers-color-scheme:dark){{:root{{{NAMED_DARK}}}}}{NAMED}"
            )
        } else {
            String::new()
        };
        let mut out = format!(
            "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{}</title>\
             <style>:root{{{LIGHT}}}@media (prefers-color-scheme:dark){{:root{{{DARK}}}}}{CSS}{named}</style></head><body>\n",
            html_text(self.title.as_deref().unwrap_or("wavesnap")),
        );
        if let Some(title) = &self.title {
            let _ = writeln!(out, "<p>{}</p>", html_text(title));
        }
        for (short, meaning) in &self.short {
            let (short, meaning) = (html_text(short), html_text(meaning));
            let _ = writeln!(out, "<p class=\"muted\">{short} = {meaning}</p>");
        }
        if self.is_diff {
            let [old, new] = self.sides.names().map(html_text);
            let _ = write!(
                out,
                "<p class=\"muted key\"><span><del>0</del> {old}</span><span><ins>1</ins> {new}</span>"
            );
            if self.has_failures() {
                let fails = self.sides.fails();
                let _ = write!(
                    out,
                    "<span><span class=\"fails\"><del>0</del> <ins>1</ins></span> {fails}</span>"
                );
            }
            out.push_str("</p>\n");
        }
        out.push_str(&self.html_table());
        for entry in &self.log {
            out.push_str(&entry.html(&self.labels, &self.sides));
        }
        for note in &self.notes {
            let _ = writeln!(out, "<p class=\"muted\">{}</p>", html_text(note));
        }
        out.push_str("</body></html>\n");
        out
    }

    /// The table of the page.
    fn html_table(&self) -> String {
        let mut out = format!("<table>\n{}", self.html_headings());
        let rows = self.html_rows();
        let mut next = 0;
        for fold in self.folds() {
            out.extend(rows[next..fold.start].iter().map(String::as_str));
            let (count, what) = (fold.len(), self.what_is_in(&fold));
            let columns = self.headings.len() + usize::from(self.has_signs());
            let _ = writeln!(
                out,
                "<tr class=\"fold\"><td colspan=\"{columns}\">⋯ {count} {what}</td></tr>"
            );
            next = fold.end;
        }
        out.extend(rows[next..].iter().map(String::as_str));
        out + "</table>\n"
    }

    /// The first row of the table.
    pub(super) fn html_headings(&self) -> String {
        // A sign in front of the others, as in any diff: colors alone don't reach everyone.
        let mut out = String::from(if self.has_signs() {
            "<tr><th></th>"
        } else {
            "<tr>"
        });
        for heading in &self.headings {
            let _ = write!(out, "<th>{}</th>", html_text(heading));
        }
        out + "</tr>\n"
    }

    /// The other rows, also those that are left out.
    pub(super) fn html_rows(&self) -> Vec<String> {
        let signs = self.has_signs();
        let row = |line: &Line| {
            let mut out = String::new();
            out.push_str(match line.mark {
                Mark::Same => "<tr>",
                Mark::Gone => "<tr class=\"gone\">",
                Mark::New => "<tr class=\"fresh\">",
            });
            if signs {
                let _ = write!(
                    out,
                    "<td>{}</td>",
                    html_text(self.sides.sign(line.mark).trim_end())
                );
            }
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
                    (
                        Shown::Differs {
                            old,
                            new,
                            tolerance,
                            fails,
                        },
                        _,
                    ) => {
                        let tolerance = (tolerance.as_ref()).map_or_else(String::new, |t| {
                            format!(" <span class=\"muted\">{t}</span>")
                        });
                        let (old, new) = (html_text(old), html_text(new));
                        let text = format!("<del>{old}</del> <ins>{new}</ins>{tolerance}");
                        if *fails {
                            write!(out, "<td><span class=\"fails\">{text}</span></td>")
                        } else if self.sides.are_named() {
                            write!(out, "<td class=\"agrees\">{text}</td>")
                        } else {
                            write!(out, "<td>{text}</td>")
                        }
                    }
                };
            }
            out + "</tr>\n"
        };
        self.lines.iter().map(row).collect()
    }

    /// For the terminal. In a table of differences, only rows near one that differs.
    pub(super) fn terminal(&self, opts: &TermOptions) -> Drawing {
        let shown = self.shown_lines(opts.context, MAX_ROWS);
        let folds = gaps(&shown);
        let shown: Vec<usize> = (0..shown.len()).filter(|i| shown[*i]).collect();
        let mut rows: Vec<Vec<(usize, String)>> = vec![
            (self.headings.iter())
                .map(|h| heading_text(h, opts))
                .map(|h| (h.chars().count(), h))
                .collect(),
        ];
        rows.extend(shown.iter().map(|&i| {
            let line = &self.lines[i];
            line.cells
                .iter()
                .map(|c| written(c, line.mark, opts))
                .collect()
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
            out
        };
        // Rows that are gone or new have a sign in front, as colors may be missing.
        let gap = if opts.ascii { ":" } else { "⋯" };
        let mut rows = rows.into_iter();
        let headings = rows.next().filter(|h| !h.is_empty());
        let left: usize =
            self.sign(Mark::Same).chars().count() + widths.iter().map(|w| w + 2).sum::<usize>();
        let layout = Layout::terminal(
            self,
            opts.width
                .saturating_sub(left + diagram::brackets_width(&self.spans, opts.ascii)),
        );
        let lanes = (headings.iter())
            .map(|h| format(&self.sign(Mark::Same), h) + &layout.heading(&self.lanes))
            .map(|line| line.trim_end().to_owned())
            .collect();
        let mut plots = Vec::new();
        // The line of each row that has its arrow.
        let mut arrow_lines = vec![None; self.lines.len()];
        let mut folds = folds.into_iter().peekable();
        let mut skipped = |out: &mut Vec<String>, before: usize| {
            while let Some(fold) = folds.next_if(|fold| fold.start < before) {
                let what = self.what_is_in(&fold);
                out.push(format!("{gap} {} {what}", fold.len()));
            }
        };
        for &i in &shown {
            skipped(&mut plots, i);
            let row = rows.next().expect("one per shown line");
            let line = &self.lines[i];
            let mut start = format(&self.sign(line.mark), &row);
            let arrow = line.arrow.as_ref();
            if line.is_late {
                plots.extend(layout.pause(opts).map(|line| " ".repeat(left) + &line));
            }
            arrow_lines[i] = Some(plots.len() + arrow.map_or(0, |a| layout.arrow_line(a)));
            let drawn = match (arrow, &line.log) {
                (Some(arrow), _) => layout.lines(arrow, line.mark, opts),
                (None, Some(text)) => layout.log(text, line.mark, opts),
                (None, None) if line.is_end => layout.end(opts),
                (None, None) => Vec::new(),
            };
            if drawn.is_empty() {
                plots.push(start.trim_end().to_owned());
            }
            for line in drawn {
                plots.push((start + &line).trim_end().to_owned());
                start = " ".repeat(left);
            }
        }
        skipped(&mut plots, self.lines.len());
        let brackets = brackets(&self.spans, &arrow_lines, plots.len(), opts);
        for (line, bracket) in plots.iter_mut().zip(brackets) {
            if !bracket.is_empty() {
                let free = (left + layout.width() + 1).saturating_sub(visible_width(line));
                line.push_str(&" ".repeat(free));
                line.push_str(&bracket);
            }
        }
        Drawing {
            title: self.title.clone(),
            legend: self.legend(opts),
            lanes,
            plots,
            signals: Vec::new(),
            axis: Vec::new(),
            close_ups: Vec::new(),
            notes: (self.log.iter())
                .map(|entry| format!("log  {}", entry.terminal(&self.labels, opts)))
                .chain(self.notes.iter().cloned())
                .collect(),
            plot_x: 0,
            columns: Vec::new(),
            full: Tick(0)..Tick(0),
            shown: Tick(0)..Tick(0),
        }
    }

    /// Which value is which, and the abbreviations.
    fn legend(&self, opts: &TermOptions) -> Vec<String> {
        let key = self.sides.key(opts.color).filter(|_| self.is_diff);
        (key.into_iter())
            .chain(Columns::new(&self.short, opts.width).text())
            .collect()
    }

    /// The rows that a picture leaves out, as they are the same in both recordings. If nothing differs, the picture is complete.
    pub(super) fn folds(&self) -> Vec<Range<usize>> {
        let differs = self.lines.iter().any(Line::differs);
        if !self.is_diff || !differs && self.changed_spans().next().is_none() {
            return Vec::new();
        }
        gaps(&self.shown_lines(false, usize::MAX))
    }

    /// Says what is left out, without the number: `unchanged messages`.
    pub(super) fn what_is_in(&self, fold: &Range<usize>) -> String {
        let lines = &self.lines[fold.clone()];
        let what = if lines.iter().all(|line| line.arrow.is_some()) {
            "messages"
        } else {
            "rows"
        };
        // The terminal leaves out more if there are very many.
        if !self.is_diff || lines.iter().any(Line::differs) {
            format!("more {what}")
        } else if self.sides.are_named() {
            format!("{what} agree")
        } else {
            format!("unchanged {what}")
        }
    }

    fn changed_spans(&self) -> impl Iterator<Item = &Span> {
        let spans = self.spans.iter();
        spans.filter(|span| span.mark != Mark::Same || span.old.is_some())
    }

    /// Which lines are shown if it isn't complete: those near a difference, but only about so many.
    fn shown_lines(&self, all: bool, most: usize) -> Vec<bool> {
        let count = self.lines.len();
        let mut shown = vec![all; count];
        let mut free = most;
        let mut show = |shown: &mut Vec<bool>, rows: Range<usize>| {
            let rows = shown[rows.start..rows.end.min(count)].iter_mut();
            for row in rows.filter(|row| !**row).take(free) {
                *row = true;
                free -= 1;
            }
        };
        if !self.is_diff {
            show(&mut shown, 0..count);
        }
        let rows_with = |is_it: fn(&Line) -> bool| {
            let lines = self.lines.iter().enumerate();
            lines.filter(move |(_, line)| is_it(line)).map(|(i, _)| i)
        };
        for i in rows_with(Line::differs) {
            show(&mut shown, i.saturating_sub(CONTEXT)..i + CONTEXT + 1);
        }
        // What the tolerance allows as well, but never in place of a difference.
        for i in rows_with(Line::deviates).filter(|_| !self.sides.are_named()) {
            show(&mut shown, i..i + 1);
        }
        // A bracket needs both of its ends. And always how far it goes.
        for i in (self.changed_spans().flat_map(|span| span.rows)).chain(rows_with(|l| l.is_end)) {
            shown[i] = true;
        }
        for gap in gaps(&shown).iter().filter(|gap| gap.len() < LEAST_FOLDED) {
            shown[gap.clone()].fill(true);
        }
        shown
    }
}

/// Where lines aren't shown.
fn gaps(shown: &[bool]) -> Vec<Range<usize>> {
    let mut next = 0;
    let runs = shown.chunk_by(|a, b| a == b).map(|run| {
        let rows = next..next + run.len();
        next = rows.end;
        (run[0], rows)
    });
    runs.filter(|(is_shown, _)| !is_shown)
        .map(|(_, rows)| rows)
        .collect()
}

/// ` (±0.05)` after two values as plain text. There is no gray there, so a sign says if it is exceeded.
fn after(tolerance: Option<&str>, fails: bool, ascii: bool) -> String {
    let Some(tolerance) = tolerance else {
        return String::new();
    };
    let sign = match (fails, ascii) {
        (false, _) => "",
        (true, false) => EXCEEDED,
        (true, true) => ASCII_EXCEEDED,
    };
    let tolerance = if ascii {
        tolerance.replace('±', "+-")
    } else {
        tolerance.to_owned()
    };
    format!(" {tolerance}{sign}")
}

/// The width a cell takes in the terminal, and what is written, which may have colors.
fn written(cell: &Shown, mark: Mark, opts: &TermOptions) -> (usize, String) {
    let paint = |text: &str, code: &str| {
        if opts.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    };
    let between = opts.sides.between(opts.ascii);
    let [first, second] = opts.sides.colors();
    let width = |s: &str| s.chars().count();
    match (cell, mark) {
        (Shown::Nothing, _) => (0, String::new()),
        (Shown::Same(cell), _) if cell.text == END && opts.ascii => (1, ASCII_END.to_owned()),
        (Shown::Same(cell), mark) => {
            let text = match mark {
                Mark::Same => cell.text.clone(),
                Mark::Gone => paint(&cell.text, first),
                Mark::New => paint(&cell.text, second),
            };
            (width(&cell.text), text)
        }
        (
            Shown::Differs {
                old,
                new,
                tolerance,
                fails,
            },
            _,
        ) => {
            let tolerance = after(tolerance.as_deref(), *fails, opts.ascii);
            let (shown_old, shown_new) = if *fails || !opts.sides.are_named() {
                (paint(old, first), paint(new, second))
            } else {
                (old.clone(), new.clone())
            };
            (
                width(old) + width(new) + width(between) + width(&tolerance),
                format!("{shown_old}{between}{shown_new}{tolerance}"),
            )
        }
    }
}

/// How many characters are seen, without the codes of colors.
fn visible_width(line: &str) -> usize {
    let mut parts = line.split('\x1b');
    let first = parts.next().map_or(0, |part| part.chars().count());
    let after = parts.map(|part| {
        part.split_once('m')
            .map_or(0, |(_, text)| text.chars().count())
    });
    first + after.sum::<usize>()
}

fn heading_text(heading: &str, opts: &TermOptions) -> String {
    if opts.ascii {
        heading.replace(DELTA, ASCII_DELTA)
    } else {
        heading.to_owned()
    }
}

/// The first line of a Markdown file, by which wavesnap knows that it wrote it.
pub(super) const MARKDOWN_START: &str = "<!-- written by wavesnap -->";

const CSS: &str = "\
body{margin:12px;background:var(--ws-bg);color:var(--ws-fg);font:13px/1.5 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}\
p{margin:4px 0}.muted,th{color:var(--ws-muted);font-weight:400}\
table{border-collapse:collapse;margin:8px 0}th,td{text-align:left;padding:3px 20px 3px 8px;border-bottom:1px solid var(--ws-grid);white-space:pre}\
th{border-color:var(--ws-muted)}\
del,ins{padding:1px 4px;border-radius:3px}del{color:var(--ws-gone)}\
ins{color:var(--ws-fresh);font-weight:600;text-decoration:none}\
.fails del{background:color-mix(in srgb,var(--ws-gone) 12%,transparent)}.fails ins{background:color-mix(in srgb,var(--ws-fresh) 12%,transparent)}\
.gone{color:var(--ws-gone);background:color-mix(in srgb,var(--ws-gone) 12%,transparent)}\
.fresh{color:var(--ws-fresh);background:color-mix(in srgb,var(--ws-fresh) 12%,transparent)}\
tr.gone del,tr.fresh ins{padding:0;font-weight:400;text-decoration:none}\
.fold td{color:var(--ws-muted);background:color-mix(in srgb,var(--ws-muted) 10%,transparent)}\
.key>*{margin-right:16px}";

/// In addition, for two recordings with names.
const NAMED: &str = "\
del{text-decoration:none}.fails del,.fails ins,.gone,.fresh{background:var(--ws-outside)}\
.agrees del,.agrees ins{color:var(--ws-same);font-weight:400}";

/// Compares the cells of matched rows.
struct Compare<'a> {
    old: &'a Recording,
    new: &'a Recording,
    /// If something may be earlier or later, or at another position.
    reach: Option<Reach<'a>>,
    back: Option<Reach<'a>>,
    /// By how much, as text.
    reaches: Option<String>,
}

impl<'a> Compare<'a> {
    fn new(a: &Side<'a>, b: &Side<'a>) -> Self {
        let reach = Reach::new(a.w, b.w);
        let text = || match b.w.over() {
            Some(id) => {
                let decl = b.w.decl(id);
                let deviation = decl.tolerance.at(Tick(0));
                if let Some(percent) = deviation.percent_text() {
                    return format!("(±{percent})");
                }
                let radix = b.view.radix_of(decl.path.as_str());
                tolerance_text(decl, radix, deviation, &Value::Undefined)
            }
            None => format!("(±{})", b.length(b.w.time_tolerance())),
        };
        Self {
            old: a.w,
            new: b.w,
            reaches: reach.as_ref().map(|_| text()),
            back: Reach::back(a.w, b.w),
            reach,
        }
    }

    /// Whether the time from one tick to another is the same. The test compares when something happens, and not how long it
    /// takes. So if there is a tolerance, this is where something first is too early or too late, or a time that by itself
    /// differs by too much.
    fn same_time(&self, old: &Range<Tick>, new: &Range<Tick>) -> bool {
        let Some(reach) = &self.reach else {
            return false;
        };
        let is_near = |a: Tick, b: Tick| {
            let are_ends = a == self.old.end() && b == self.new.end();
            reach.is_near(a, b) || are_ends && reach.ends_near(self.new)
        };
        if is_near(old.end, new.end) {
            return true;
        }
        let length = |ticks: &Range<Tick>| ticks.end.0 - ticks.start.0;
        let apart = length(old).abs_diff(length(new));
        !is_near(old.start, new.start) && apart <= self.new.time_tolerance()
    }

    /// What a row shows of two cells.
    fn shown(&self, x: Option<&Cell>, y: Option<&Cell>, view: &View) -> Shown {
        let fails = !self.same(x, y);
        let mut differs = fails;
        let mut tolerance = None;
        if let (Some(Data::Value(old_id, from, _)), Some(Data::Value(new_id, to, _))) =
            (x.map(|c| &c.data), y.map(|c| &c.data))
        {
            let (od, nd) = (self.old.decl(*old_id), self.new.decl(*new_id));
            let a = self.old.value_at(*old_id, *from);
            let b = self.new.value_at(*new_id, *to);
            differs |= !same_value(a, od, b, nd, Deviation::default());
            if !nd.tolerance.is_zero() && same_type(od, nd) {
                let radix = view.radix_of(nd.path.as_str());
                tolerance = Some(tolerance_text(nd, radix, nd.tolerance.at(*to), a));
            }
        }
        if let (Some(x), Some(y)) = (x, y)
            && matches!(y.data, Data::After(_) | Data::Duration(_) | Data::End)
            && x.text != y.text
        {
            differs = true;
            tolerance.clone_from(&self.reaches);
        }
        if differs {
            let text = |c: Option<&Cell>| c.map_or_else(|| "–".to_owned(), |c| c.text.clone());
            return Shown::Differs {
                old: text(x),
                new: text(y),
                tolerance,
                fails,
            };
        }
        only(y.cloned())
    }

    /// Whether two cells show the same. Values may differ by the tolerance.
    fn same(&self, x: Option<&Cell>, y: Option<&Cell>) -> bool {
        let (x, y) = match (x, y) {
            (None, None) => return true,
            (Some(x), Some(y)) => (x, y),
            _ => return false,
        };
        match (&x.data, &y.data) {
            (Data::Start, Data::Start) | (Data::Unknown, _) | (_, Data::Unknown) => true,
            (Data::Value(old_id, from, old_more), Data::Value(new_id, to, new_more)) => {
                let (od, nd) = (self.old.decl(*old_id), self.new.decl(*new_id));
                let a = self.old.value_at(*old_id, *from);
                let b = self.new.value_at(*new_id, *to);
                // With a tolerance, further values may be noise.
                let more = old_more == new_more || !nd.tolerance.is_zero();
                let tolerance = nd.tolerance.at(*to);
                let near = self.reach.as_ref().zip(self.back.as_ref());
                let is_near = |(reach, back)| {
                    let near = Near {
                        expected: (reach, *old_id),
                        actual: (back, *new_id),
                    };
                    let are_there = *from < self.old.end() && *to < self.new.end();
                    are_there && near.allows(((*from, a), od), ((*to, b), nd), tolerance)
                };
                more && same_type(od, nd)
                    && (same_value(a, od, b, nd, tolerance) || near.is_some_and(is_near))
            }
            (Data::After(old), Data::After(new)) | (Data::Duration(old), Data::Duration(new)) => {
                x.text == y.text || self.same_time(old, new)
            }
            (Data::End, Data::End) => {
                let ends_near = |reach: &Reach| reach.ends_near(self.new);
                x.text == y.text || self.reach.as_ref().is_some_and(ends_near)
            }
            _ => x == y,
        }
    }
}

/// How many fields of the messages of two rows are the same.
fn equal_fields(x: &SideRow, y: &SideRow) -> usize {
    let (Some(x), Some(y)) = (&x.message, &y.message) else {
        return 0;
    };
    let same = |(od, ov): &(&SignalDecl, &Value)| {
        (y.fields.iter()).any(|(nd, nv)| {
            nd.path == od.path && same_value(ov, od, nv, nd, field_tolerance(nd, y.index))
        })
    };
    x.fields.iter().filter(|field| same(field)).count()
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

pub(super) fn html_text(text: &str) -> String {
    super::svg::escape(&one_line(text))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;
    use proptest::sample::Index;

    use super::*;
    use crate::diff::tests::pair;
    use crate::representation::{Cut, Representation, Row, Section};
    use crate::{Recorder, Table, Timebase, diff};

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
                "@ [ms]  for [ms]    step   valve  heater",
                "0       300         Idle   0      0",
                "300     800 → 1000  Fill   1      0",
                "1300    1000        Heat   0      1",
                "2300    400         Drain  0      0 → 1",
                "2700    700 → 500   Idle   0      0",
                "3200    ■",
                // Not in the table, so it is named here.
                "level: differs 1100–1300 ms (by at most 4.0 l)",
            ]
        );
        insta::assert_snapshot!("tank_diff.html", grid.html());
    }

    /// The end is compared like everything else: when it is, and how long the last row lasts.
    #[test]
    fn the_end_is_a_row_of_its_own() {
        let table = View::of(Table::of(["step"]));
        let lines = |a, b| {
            let mut lines = terminal(&grid(&two_steps(4, 6), &two_steps(a, b), &table));
            lines.remove(0);
            lines
        };
        assert_eq!(lines(4, 6).last().unwrap(), "10        ■");
        // A test that runs for a fixed time.
        assert_eq!(
            lines(5, 5),
            [
                "0         4 → 5       A",
                "5         6 → 5       B",
                "10        ■"
            ]
        );
        // All of it is later.
        assert_eq!(
            lines(5, 6),
            [
                "0         4 → 5       A",
                "5         6           B",
                "10 → 11   ■"
            ]
        );
        // The end alone is another one.
        assert_eq!(
            lines(4, 8),
            [
                "0         4           A",
                "4         6 → 8       B",
                "10 → 12   ■"
            ]
        );
    }

    /// Steps `A` and `B` with their lengths in ticks.
    fn two_steps(a: u64, b: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let step = rec.enumeration("step", ["A", "B"]);
        rec.set(step, "A");
        rec.tick(a);
        rec.set(step, "B");
        rec.tick(a + b - 1);
        rec.finish()
    }

    /// Whatever times the rows show, a different end is marked, or has a line below.
    #[test]
    fn the_end_is_never_hidden() {
        /// The first row has these cells as well.
        #[derive(Debug)]
        struct Times(fn(&mut Row));
        impl Representation for Times {
            fn sections(&self, recording: &Recording) -> Vec<Cut> {
                recording.cuts_at_changes(["step"])
            }
            fn draw(&self, section: &Section, row: &mut Row) {
                if section.start() == Tick(0) {
                    self.0(row);
                }
                row.value("step");
            }
        }
        let lines = |new: &Recording, view: &View| {
            let mut lines = terminal(&grid(&two_steps(4, 6), new, view));
            lines.remove(0);
            lines
        };
        let (longer, later) = (two_steps(4, 8), two_steps(5, 6));
        let only_start = View::of(Times(Row::start));
        assert_eq!(
            lines(&longer, &only_start),
            ["0         A", "          B", "10 → 12   ■"]
        );
        assert_eq!(
            lines(&later, &only_start),
            [
                "0         A",
                "          B",
                "10 → 11   ■",
                "step: differs tick 4"
            ]
        );
        // Only the first row says how long after the one before it starts, so nothing else says why the
        // end is later.
        let some = View::of(Times(|row| {
            row.start();
            row.after();
        }));
        assert_eq!(
            lines(&later, &some)[2..],
            ["10 → 11   6         ■", "step: differs tick 4"]
        );
        // The last row doesn't say how long it lasts.
        let some = View::of(Times(|row| {
            row.start();
            row.duration();
        }));
        assert_eq!(lines(&longer, &some)[2], "10 → 12   ■");
        // Not even when it starts: then the end has a line below.
        let first = View::of(Times(Row::duration));
        assert_eq!(
            lines(&longer, &first).last().unwrap(),
            "end: 10 ticks → 12 ticks"
        );
        // Without any time, there is no row for the end.
        let notes = lines(&longer, &View::of(Times(|_| ())));
        assert_eq!(notes.last().unwrap(), "end: 10 ticks → 12 ticks");
    }

    /// Without their units, 3 ticks would look like 3 ms.
    /// Dotted lines show that much more time has passed than usual: over four times the median, if there are enough
    /// messages to tell what is usual.
    #[test]
    fn long_pauses() {
        // The first message comes after 100 ticks, which is no pause.
        let record = |value: u8, times: &[u64]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let mut now = 100;
            for time in [0].iter().chain(times) {
                now += time;
                rec.tick(now);
                rec.message_with("a", "b", "x", &value, |s, v| {
                    s.field("value", *v);
                });
            }
            rec.finish()
        };
        let view = View::of(crate::SequenceDiagram::all());
        let pauses = |times: &[u64]| {
            let (old, new) = (record(1, times), record(2, times));
            let count = |grid: &Grid| {
                let lines = terminal(grid);
                lines.iter().filter(|line| line.contains('┊')).count()
            };
            let alone = count(&Grid::of_recording(&new, &view));
            assert_eq!(count(&grid(&old, &new, &view)), alone, "{times:?}");
            alone
        };
        assert_eq!(pauses(&[2, 2, 2, 9]), 1);
        assert_eq!(pauses(&[2, 2, 2, 8]), 0);
        assert_eq!(pauses(&[2, 2, 9]), 0, "too few");
        assert_eq!(pauses(&[1, 1, 2, 2, 7]), 0, "the median is 2");
        assert_eq!(pauses(&[9, 2, 2, 9, 2, 2]), 2);
        // Messages at the same time don't make everything else a pause.
        assert_eq!(pauses(&[0, 0, 0, 0, 0, 0, 2, 2, 2, 2, 9]), 1);
    }

    #[test]
    fn times_have_a_unit_if_it_changes() {
        let record = |timebase| {
            let mut rec = Recorder::new(timebase);
            let on = rec.bool("on");
            rec.set(on, false);
            rec.tick(3);
            rec.set(on, true);
            rec.tick(10);
            rec.finish()
        };
        let old = record(Timebase::ticks());
        let new = record(Timebase::cycles(Duration::from_millis(1)));
        assert_eq!(
            terminal(&grid(&old, &new, &View::of(Table::of(["on"])))),
            [
                "@                for             on",
                "0 ms             3 ticks → 3 ms  0",
                "3 ms             8 ticks → 8 ms  1",
                "tick 11 → 11 ms  ■",
                "timebase: tick → cycle (1ms)",
            ]
        );
    }

    #[test]
    fn a_recording_as_markdown() {
        let view = view().explain("heater", "only on *below* the limit | see `docs`");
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
                "  @ [tick]  for [tick]  step",
                "  0         1           A",
                "- 1         1           B",
                "+ 1         1           C",
                "  2         1           D",
                "  3         ■",
            ]
        );
        let html = grid.html();
        assert!(html.contains("<tr class=\"gone\"><td>-</td><td><del>1</del></td>"));
        assert!(html.contains("<tr class=\"fresh\"><td>+</td><td><ins>1</ins></td>"));
        let colors = grid.terminal(&TermOptions::default().color(true));
        assert_eq!(
            colors.plots[1],
            "- \x1b[31m1\x1b[0m         \x1b[31m1\x1b[0m           \x1b[31mB\x1b[0m"
        );
        let ascii = grid.terminal(&TermOptions::default().ascii(true));
        assert_eq!((ascii.lanes.len(), ascii.plots.len()), (1, 5));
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
                "@ [tick]  n    n    n               remark",
                "0         1 …  … 3  ███░░░░░░░ … 3",
                "4         12   12   ██████████ 12   b",
                "6         ■",
                "shown in part: n",
            ]
        );
    }

    /// Who sends what to whom at which tick.
    fn sent(messages: &[(u64, &str, &str, &str)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let step = rec.enumeration("step", ["Idle", "Run"]);
        for t in 0..10 {
            rec.tick(t);
            rec.set(step, if t < 3 { "Idle" } else { "Run" });
            for (_, from, to, name) in messages.iter().filter(|m| m.0 == t) {
                rec.message(from, to, name);
            }
        }
        rec.finish()
    }

    /// Messages with the step next to them, and only those of `a` and `b`.
    #[derive(Debug)]
    struct WithStep {
        after: bool,
    }

    impl Representation for WithStep {
        fn output(&self) -> Output {
            Output::Drawing
        }

        fn sections(&self, recording: &Recording) -> Vec<Cut> {
            recording.cuts_at_messages()
        }

        fn draw(&self, section: &Section, row: &mut Row) {
            row.participants(["b", "a"]);
            for (i, m) in section.messages() {
                if [&m.from, &m.to].iter().all(|p| ["a", "b"].contains(&&***p)) {
                    if self.after {
                        row.after();
                    }
                    row.value("step");
                    row.arrow(i);
                }
            }
        }
    }

    #[test]
    fn states_can_stand_next_to_messages() {
        let view = View::of(WithStep { after: true });
        let messages = [
            (1, "a", "b", "one"),
            (4, "b", "a", "two"),
            (4, "a", "b", "three"),
            (5, "a", "c", "elsewhere"),
        ];
        let text = |w: &Recording| {
            let opts = TermOptions::default().width(50).ascii(true);
            let text = Grid::of_recording(w, &view).terminal(&opts).to_string();
            text.lines().map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(
            text(&sent(&messages)),
            [
                // The step changes before the next message.
                "dt [tick]  step     b           a",
                "1          Idle …   |<-- one ---|",
                "3          Run      |--- two -->|",
                "0                   |<- three --|",
                "6                   +           +",
                "shown in part: step",
                "not shown: 1 message",
            ]
        );
        let mut more = messages.to_vec();
        more.push((6, "c", "a", "elsewhere"));
        assert_eq!(text(&sent(&more)).last().unwrap(), "not shown: 2 messages");
        // All of them have an arrow.
        assert_eq!(text(&sent(&messages[..3])).len(), 6);
        // A text lists them instead.
        let table = Grid::of_recording(&sent(&messages), &View::of(Table::of(["step"])));
        assert_eq!(table.notes[0], "1 tick  a -> b: one");
        assert_eq!(table.notes.len(), 4);
    }

    /// Of two messages with the same name, the one with the same fields stays.
    #[test]
    fn arrows_are_matched_by_their_fields() {
        let sent = |positions: &[u8]| {
            let mut rec = Recorder::new(Timebase::ticks());
            for (t, position) in (0..).zip(positions) {
                rec.tick(t);
                rec.message_with("a", "b", "open", position, |s, p| {
                    s.field("position", *p);
                    s.field("mode", 1_u8);
                });
            }
            rec.finish()
        };
        let marks = |old: &[u8], new: &[u8]| -> Vec<Mark> {
            let grid = grid(
                &sent(old),
                &sent(new),
                &View::of(crate::SequenceDiagram::all()),
            );
            let arrows = grid.lines.iter().filter(|line| !line.is_end);
            arrows.map(|line| line.mark).collect()
        };
        assert_eq!(marks(&[80, 50], &[50]), [Mark::Gone, Mark::Same]);
        assert_eq!(marks(&[80, 50], &[80]), [Mark::Same, Mark::Gone]);
        assert_eq!(marks(&[50], &[80, 50]), [Mark::New, Mark::Same]);
    }

    /// A message needs no line of its own exactly if its arrow shows what differs.
    #[test]
    fn a_message_without_an_arrow_keeps_its_line() {
        let base = [(1, "a", "b", "x"), (2, "a", "c", "y"), (5, "b", "a", "z")];
        let notes = |after, new: &[(u64, &str, &str, &str)]| {
            grid(&sent(&base), &sent(new), &View::of(WithStep { after })).notes
        };
        let with = |i: usize, message| {
            let mut new = base;
            new[i] = message;
            new
        };
        let late = "a -> b: x at tick 2 (was at tick 1)";
        for after in [true, false] {
            // Gone and new, with and without an arrow.
            assert_eq!(notes(after, &[base[0], base[1]]), [""; 0]);
            assert_eq!(
                notes(after, &[base[0], base[2]]),
                ["message - 2 ticks  a -> c: y"]
            );
            let mut more = base.to_vec();
            more.push((6, "c", "a", "w"));
            assert_eq!(notes(after, &more), ["message + 6 ticks  c -> a: w"]);
            more[3] = (6, "b", "a", "w");
            assert_eq!(notes(after, &more), [""; 0]);
            // Later, without an arrow.
            assert_eq!(
                notes(after, &with(1, (3, "a", "c", "y"))),
                ["a -> c: y at tick 3 (was at tick 2)"]
            );
        }
        // Later, with an arrow: that only shows in the time after the one before.
        assert_eq!(notes(true, &with(0, (2, "a", "b", "x"))), [""; 0]);
        assert_eq!(notes(false, &with(0, (2, "a", "b", "x"))), [late]);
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
            cells
                .filter(|c| matches!(c, Shown::Differs { fails: true, .. }))
                .count()
        };
        assert_eq!(differing(&count(&[1, 1, 3, 3, 12, 12], 0)), 0);
        assert_eq!(differing(&count(&[1, 1, 3, 3, 12, 13], 1)), 0);
        // The value at the start is the same, but not that there is another one later.
        assert_eq!(differing(&count(&[1, 1, 3, 3, 12, 13], 0)), 3);
        assert_eq!(differing(&count(&[1, 1, 3, 3, 14, 14], 1)), 3);
    }

    /// A noisy signal starts no rows, so the steps are the same in both.
    #[test]
    fn noise_starts_no_rows() {
        let record = |noise: &[f64], only: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (p, step) = (rec.real("p", 1), rec.int::<u8>("step"));
            rec.tolerance(p, 0.5);
            for (t, x) in (0..).zip(noise) {
                rec.tick(t);
                rec.set(p, 1.0 + x);
                rec.set(step, if only { 0 } else { u8::from(t >= 2) });
            }
            rec.finish()
        };
        let rows = |names: &[&str]| {
            let new = record(&[0.1, 0.1, 0.3, 0.0], false);
            let grid = grid(&record(&[0.0; 4], false), &new, &View::of(Table::of(names)));
            assert!(!grid.lines.iter().any(Line::differs));
            terminal(&grid)
        };
        // Also if it is the first one.
        assert_eq!(
            rows(&["p", "step"]),
            [
                "@ [tick]  for [tick]  p                   step",
                "0         2           1.0 → 1.1 (±0.5)    0",
                "2         2           1.0 → 1.3 … (±0.5)  1",
                "4         ■",
                "p: differs within the tolerance (by at most 0.3)",
            ]
        );
        // There is nothing else to go by.
        let one = Grid::of_recording(
            &record(&[0.1, 0.2, 0.2, 0.3], true),
            &View::of(Table::of(["p"])),
        );
        assert_eq!(one.lines.len(), 4, "three values and the end");
    }

    /// What fails has a background, with or without a tolerance.
    #[test]
    fn failing_cells_are_marked() {
        let record = |pressure: f64, on: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (step, lamp) = (rec.int::<u8>("step"), rec.bool("on"));
            let p = rec.real("p", 2);
            rec.tolerance(p, 0.05);
            rec.set(step, 1);
            rec.set(p, pressure);
            rec.set(lamp, on);
            rec.finish()
        };
        let view = View::of(Table::of(["step", "p", "on"]));
        let grid = |pressure, on| grid(&record(2.0, true), &record(pressure, on), &view);
        let failing = grid(2.06, true);
        assert!(terminal(&failing)[1].contains("2.00 → 2.06 (±0.05) ✗  1"));
        let ascii = failing.terminal(&TermOptions::default().ascii(true)).plots;
        assert!(ascii[0].contains("2.00 -> 2.06 (+-0.05) !  1"), "{ascii:?}");
        let html = failing.html();
        let cell = "<td><span class=\"fails\"><del>2.00</del> <ins>2.06</ins> \
                    <span class=\"muted\">(±0.05)</span></span></td>";
        assert!(
            html.contains(cell) && html.contains("</span> fails</span></p>"),
            "{html}"
        );
        assert!(failing.markdown().contains("~~2.00~~ **2.06** (±0.05) ✗ |"));
        // Without a tolerance, nothing else could be meant.
        let html = grid(2.0, false).html();
        assert!(html.contains("<span class=\"fails\"><del>1</del> <ins>0</ins></span>"));
        assert!(terminal(&grid(2.0, false))[1].ends_with("1 → 0"));
        let html = grid(2.05, true).html();
        assert!(html.contains("<ins>2.05</ins>") && !html.contains("class=\"fails\""));
    }

    /// What the tolerance allows is a difference like any other, and says that it is allowed.
    #[test]
    fn deviations_within_the_tolerance_are_written() {
        let record = |pressure: f64, on: bool, position: u8| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (step, lamp) = (rec.int::<u8>("step"), rec.bool("on"));
            let p = rec.real("p", 2);
            rec.tolerance(p, 0.05);
            rec.set(step, 1);
            rec.set(p, 1.0);
            rec.set(lamp, false);
            rec.tick(3);
            rec.set(step, 2);
            rec.set(p, pressure);
            rec.set(lamp, on);
            rec.message_with("a", "b", "open", &position, |s, p| {
                s.field("position", *p).unit("%").tolerance(2);
                s.field("code", 7_u8);
            });
            rec.finish()
        };
        let view = View::of(Table::of(["step", "p", "on"]));
        let old = record(2.0, true, 80);
        let grid = |new: &Recording, view: &View| grid(&old, new, view);
        let new = record(2.04, false, 81);
        let lines = terminal(&grid(&new, &view));
        assert_eq!(
            lines[1..],
            [
                "0         3           1     1.00                 0",
                "3         1           2     2.00 → 2.04 (±0.05)  1 → 0",
                "4         ■",
                "p: differs within the tolerance (by at most 0.04)",
            ]
        );
        let ascii = TermOptions::default().ascii(true);
        let text = grid(&new, &view).terminal(&ascii).plots.join("\n");
        assert!(text.contains("2.00 -> 2.04 (+-0.05)  1 -> 0"), "{text}");
        let html = grid(&new, &view).html();
        let cell = "<del>2.00</del> <ins>2.04</ins> <span class=\"muted\">(±0.05)</span>";
        assert!(html.contains(cell), "{html}");
        let markdown = grid(&new, &view).markdown();
        assert!(
            markdown.contains("| ~~2.00~~ **2.04** (±0.05) |"),
            "{markdown}"
        );
        let color = TermOptions::default().color(true);
        let text = grid(&new, &view).terminal(&color).plots.join("\n");
        let cell = "\x1b[31m2.00\x1b[0m → \x1b[32m2.04\x1b[0m (±0.05)  \x1b[31m1";
        assert!(text.contains(cell), "{text:?}");
        assert!(
            !grid(&record(2.04, true, 81), &view)
                .lines
                .iter()
                .any(Line::differs)
        );
        // The same for the fields of messages.
        let view = View::of(crate::SequenceDiagram::all());
        let all = TermOptions::default().context(true);
        let texts = |position| {
            let grid = grid(&record(2.0, true, position), &view);
            (
                grid.terminal(&all).plots.join("\n"),
                grid.lines.iter().any(Line::differs),
            )
        };
        let (text, differs) = texts(81);
        assert!(
            text.contains("position 80 → 81 % (±2)") && !differs,
            "{text}"
        );
        let (text, differs) = texts(80);
        assert!(text.contains("position 80 %") && !differs, "{text}");
        // A row that isn't the same is never folded.
        let folded = |position| terminal(&grid(&record(2.0, true, position), &view)).join("\n");
        assert!(folded(81).contains("position 80 → 81 % (±2)"));
        let ascii =
            grid(&record(2.0, true, 83), &view).terminal(&TermOptions::default().ascii(true));
        assert!(
            ascii
                .plots
                .join("\n")
                .contains("position 80 > 83 % (~2) !  code 7 ")
        );
        let (text, differs) = texts(83);
        assert!(
            text.contains("position 80 → 83 % (±2) ✗  code 7 ") && differs,
            "{text}"
        );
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
        assert_eq!(whole.len(), 1 + MAX_ROWS + 2);
        assert_eq!(whole[whole.len() - 2..], ["⋯ 50 more rows", "150       ■"]);
        let near = terminal(&grid(&record(None), &record(Some(70)), &view));
        assert_eq!(
            near,
            [
                "@ [tick]  for [tick]  n   x",
                "⋯ 68 unchanged rows",
                "68        1           68  0",
                "69        1           69  0",
                "70        1           70  0 → 1",
                "71        1           71  0",
                "72        1           72  0",
                "⋯ 77 unchanged rows",
                "150       ■",
            ]
        );
        let all = TermOptions::default().context(true);
        assert_eq!(
            grid(&record(None), &record(Some(70)), &view)
                .terminal(&all)
                .plots
                .len(),
            151
        );
        let near = terminal(&grid(&record(None), &record(Some(3)), &view));
        assert_eq!(
            near[..3],
            [
                "@ [tick]  for [tick]  n  x",
                "0         1           0  0",
                "1         1           1  0"
            ],
            "a single row isn't left out"
        );
    }

    /// Images and pages show the same rows as the terminal, as long as it has room for them.
    #[test]
    fn what_is_left_out() {
        let record = |odd: &[u64], allowed: u8| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (n, x) = (rec.int::<u64>("n"), rec.int::<u8>("x"));
            rec.tolerance(x, allowed);
            for t in 0..40_u64 {
                rec.tick(t);
                rec.set(n, t);
                rec.set(x, u8::from(odd.contains(&t)));
            }
            rec.finish()
        };
        let view = View::of(Table::of(["n", "x"]));
        let folds = |odd: &[u64], allowed, view: &View| {
            let grid = grid(&record(&[], 0), &record(odd, allowed), view);
            let what = grid.folds().iter().map(|f| grid.what_is_in(f)).next();
            (grid.folds(), what.unwrap_or_default())
        };
        let unchanged = || "unchanged rows".to_owned();
        assert_eq!(folds(&[10], 0, &view), (vec![0..8, 13..40], unchanged()));
        // Two rows in between aren't worth it, but three are.
        assert_eq!(folds(&[10, 17], 0, &view).0, [0..8, 20..40]);
        assert_eq!(folds(&[10, 18], 0, &view).0, [0..8, 13..16, 21..40]);
        // If nothing differs, one wants to see all of it.
        assert_eq!(folds(&[], 0, &view).0, []);
        assert_eq!(folds(&[10], 1, &view).0, []);
        let named = view.clone().comparing(["a", "b"], Vec::new());
        let agree = "rows agree".to_owned();
        assert_eq!(folds(&[10], 0, &named), (vec![0..8, 13..40], agree));

        let html = grid(&record(&[], 0), &record(&[10], 0), &view).html();
        assert!(html.contains("<tr class=\"fold\"><td colspan=\"4\">⋯ 8 unchanged rows</td></tr>"));
        assert_eq!(html.matches("<tr").count(), 1 + 5 + 1 + 2, "{html}");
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
                prop_assert!(marked || !grid.notes.is_empty() || !grid.log.is_empty());
            }
            if view.output() == Output::Table {
                prop_assert_eq!(grid.log.len(), d.log.len());
            }
            if d.end.is_some() {
                let named = grid.notes.iter().any(|n| n.starts_with("end: "));
                prop_assert!(marked || named, "the end");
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
            for fold in grid.folds() {
                prop_assert!(fold.len() >= LEAST_FOLDED);
                let lines = &grid.lines[fold];
                prop_assert!(!lines.iter().any(|line| line.differs() || line.is_end));
            }
            let html = grid.html();
            for tag in ["tr", "td", "del", "ins", "p"] {
                let open = html.matches(&format!("<{tag}>")).count() + html.matches(&format!("<{tag} ")).count();
                prop_assert_eq!(open, html.matches(&format!("</{tag}>")).count(), "{}", tag);
            }
            let _ = grid.terminal(&TermOptions::default().color(color)).to_string();
        }
    }
}
