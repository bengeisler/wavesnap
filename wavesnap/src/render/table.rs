//! Drawing representations made of rows: cells, as images, HTML and for the terminal, and messages as
//! arrows, see [`diagram`](super::diagram). See the [render docs](super).

mod svg;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;

use super::beside::{self, Allowed, Beside, Found};
use super::diagram::{self, Arrival, Arrow, Flight, Item, Layout, Tone, brackets};
use super::markers::not_found;
use super::names::{Columns, Names};
use super::plot::{TimeLabels, last_lines, left_out, one_line, same_type, value_text};
use super::registers::NamedBits;
use super::sides::Sides;
use super::spans::{Measured, Place, Span, in_lines, spans};
use super::summary::{Visible, not_in_picture, summary, within_tolerance};
use super::way::{self, Way, ends};
use super::x_axis::XAxis;
use super::{Drawing, TermOptions};
use crate::align::{Pair, align};
use crate::annotation::{Annotation, AnnotationKind};
use crate::diff::{Diff, LogDiff, MessageDiff, Near, field_tolerance, same_value};
use crate::recording::over::Reach;
use crate::recording::{Message, Recording};
use crate::representation::{Block, Laid, Output, selects};
use crate::review::mark;
use crate::signal::{Deviation, Kind, SignalDecl, SignalId};
use crate::time::Tick;
use crate::value::Value;
use crate::view::{Radix, View};

/// Cells of a bar.
pub(super) const BAR: usize = 10;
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
    /// If a value changes within a row, its column has two more in front: the value at the start of the row, and its way.
    From(Box<str>),
    Way(Box<str>),
    Value(Box<str>),
    Last(Box<str>),
    Bar(Box<str>),
    Note(Box<str>),
    Log,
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
            Block::LogEntries => Self::Log,
            Block::Curve(_)
            | Block::Xy(_)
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
            Self::From(signal)
            | Self::Way(signal)
            | Self::Value(signal)
            | Self::Last(signal)
            | Self::Bar(signal) => Some(signal),
            Self::Start | Self::After | Self::Duration | Self::Note(_) | Self::Log => None,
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
            Self::Log => "log".to_owned(),
            Self::From(signal)
            | Self::Way(signal)
            | Self::Value(signal)
            | Self::Last(signal)
            | Self::Bar(signal) => {
                let name = (recordings.iter())
                    .find_map(|w| w.lookup(signal).map(|id| names.signal(w.decl(id))))
                    .unwrap_or_else(|| signal.to_string());
                match (self, name.rsplit_once(" [")) {
                    (Self::Last(_), Some((name, unit))) => format!("{name} at end [{unit}"),
                    (Self::Last(_), None) => format!("{name} at end"),
                    _ => name,
                }
            }
        }
    }

    /// Whether `block` fills it.
    fn is_of(&self, block: &Block) -> bool {
        match (self, block) {
            (Self::From(signal) | Self::Way(signal), Block::Value(other)) => signal == other,
            _ => Self::of(block).as_ref() == Some(self),
        }
    }

    /// Whether it has numbers, which are on the right, so that one can compare their sizes.
    fn has_numbers(&self, recordings: &[&Recording]) -> bool {
        match self {
            Self::Start | Self::After | Self::Duration => true,
            Self::Bar(_) | Self::Note(_) | Self::Log => false,
            _ => (recordings.iter())
                .find_map(|w| w.lookup(self.signal()?).map(|id| &w.decl(id).kind))
                .is_some_and(|kind| kind.decimals().is_some()),
        }
    }

    /// Whether an empty cell can stand for the same as in the row above. Times are different ones, even if they are equal.
    fn can_repeat(&self) -> bool {
        matches!(self, Self::Value(_) | Self::Last(_) | Self::Note(_))
    }
}

/// What stands above one column, or above the three of a value that changes within a row.
pub(super) struct Heading {
    pub(super) text: String,
    pub(super) columns: usize,
    is_right: bool,
    can_repeat: bool,
}

/// The headings of a table, or of the cells next to messages. These are all on the left and complete.
fn headings(
    columns: &[Column],
    recordings: &[&Recording],
    output: Output,
    text: impl Fn(&Column) -> String,
) -> Vec<Heading> {
    let is_table = output == Output::Table;
    let of_their_own = columns.iter().enumerate().filter(|(_, column)| {
        // They belong to the value after them.
        !matches!(column, Column::From(_) | Column::Way(_))
    });
    of_their_own
        .map(|(i, column)| {
            let has_way = i > 0 && matches!(columns[i - 1], Column::Way(_));
            Heading {
                text: text(column),
                columns: if has_way { 3 } else { 1 },
                is_right: is_table && column.has_numbers(recordings),
                can_repeat: is_table && column.can_repeat(),
            }
        })
        .collect()
}

/// Two more columns for each value that changes within a row.
fn with_ways(columns: Vec<Column>, sides: &[&Side]) -> Vec<Column> {
    let moves = |signal: &str| {
        sides.iter().any(|side| {
            let rows = side.rows.iter().filter(|row| !row.is_end);
            let mut rows = rows.filter(|row| {
                let is_it = |b: &Block| matches!(b, Block::Value(other) if **other == *signal);
                row.blocks.iter().any(is_it)
            });
            rows.any(|row| {
                side.w
                    .lookup(signal)
                    .is_some_and(|id| side.moves(id, &row.ticks))
            })
        })
    };
    let all = columns.into_iter().flat_map(|column| match column {
        Column::Value(signal) if moves(&signal) => vec![
            Column::From(signal.clone()),
            Column::Way(signal.clone()),
            Column::Value(signal),
        ],
        column => vec![column],
    });
    all.collect()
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

    /// What the bits of its value are, if they have names.
    fn register(&self) -> Option<&NamedBits> {
        match &self.data {
            Data::Value(_, _, _, register) => register.as_ref(),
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
    /// The value at this tick, whether the signal has others in the section, and what its bits are if they have names.
    Value(SignalId, Tick, bool, Option<NamedBits>),
    /// How the value changes during these ticks.
    Way(SignalId, Range<Tick>),
    /// The log entries of a row that starts at this tick.
    Log(Tick, Vec<usize>),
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
    /// The markers and rulers, each once.
    annotations: Vec<Annotation>,
    /// If it is only a part: these ticks.
    within: Option<Vec<Range<u64>>>,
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
    /// Not a row of the representation, but the arrival of the message at this position.
    arrival: Option<usize>,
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
    /// Whether a row is in it, or left out in between. An arrival belongs to its message.
    fn covers(&self, w: &Recording, row: &SideRow) -> bool {
        let (Some(first), Some(last)) = (self.ticks.first(), self.ticks.last()) else {
            return false;
        };
        if row.arrival.is_some() {
            return false;
        }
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
    /// Whether its arrival has a row of its own.
    takes_time: bool,
    /// Each with the field that it is about.
    explanations: Vec<(Box<str>, Box<str>)>,
    fields: Vec<(&'a SignalDecl, &'a Value)>,
}

impl<'a> Side<'a> {
    /// `end`: of the longer recording, so that both have the same unit of time.
    pub(super) fn new(w: &'a Recording, view: &'a View, end: Tick) -> Self {
        Self::of(w, view, end, view.lay_out(w))
    }

    /// The accepted recording, which is compared with `new`.
    pub(super) fn accepted(w: &'a Recording, new: &Recording, view: &'a View, end: Tick) -> Self {
        Self::of(w, view, end, view.lay_out_accepted(w, new))
    }

    fn of(w: &'a Recording, view: &'a View, end: Tick, laid: Vec<Laid>) -> Self {
        let is_drawing = view.output() == Output::Drawing;
        let mut participants = Vec::new();
        let mut spans = Vec::new();
        let mut annotations = Vec::new();
        let mut rows: Vec<SideRow> = Vec::new();
        for laid in laid {
            let mut events = Vec::new();
            let mut explanations = Vec::new();
            let mut cells = Vec::new();
            for block in laid.blocks {
                match block {
                    Block::Arrow(i) if i < w.messages().len() => events.push(Happened::Message(i)),
                    Block::Log(i) if i < w.log().len() => events.push(Happened::Log(i)),
                    Block::Arrow(_) | Block::Log(_) => {}
                    // They have rows there.
                    Block::LogEntries if is_drawing => {}
                    Block::Explanation(i, field, text) => explanations.push((i, (field, text))),
                    Block::Span(label, ends) => spans.push((label, ends)),
                    Block::Annotation(annotation) => {
                        if !annotations.contains(&annotation) {
                            annotations.push(annotation);
                        }
                    }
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
                    arrival: None,
                    log,
                    left_out: 0,
                    is_end: false,
                });
            };
            // Nothing to show, such as the time before the first message.
            if events.is_empty() && !cells.is_empty() {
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
                            takes_time: false,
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
        rows.extend(end_row(w, &rows));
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
            annotations,
            within: None,
        }
    }

    /// Adds a row for each arrival, as messages can arrive in another order than they are sent. Only for messages that take time
    /// in one of the `recordings`, so that both have the same rows if only one of them does.
    pub(super) fn with_arrivals(mut self, recordings: &[&Recording]) -> Self {
        let kind = |m: &Message| [m.from.clone(), m.to.clone(), m.name.clone()];
        let slow = recordings.iter().flat_map(|w| w.messages());
        let slow: HashSet<_> = slow
            .filter(|m| m.arrived != Some(m.tick))
            .map(kind)
            .collect();
        if slow.is_empty() {
            return self;
        }
        let messages = self.w.messages();
        let is_time = |b: &&Block| matches!(b, Block::Start | Block::After);
        let mut known = HashSet::new();
        let mut arrivals: Vec<SideRow> = Vec::new();
        for row in &mut self.rows {
            let Some(message) = row.message.as_mut() else {
                continue;
            };
            let sent = &messages[message.index];
            message.takes_time = slow.contains(&kind(sent));
            let Some(tick) = sent.arrived.filter(|_| message.takes_time) else {
                continue;
            };
            if known.insert(message.index) {
                arrivals.push(SideRow {
                    ticks: tick..tick,
                    // How long it was on its way, so that the next one isn't said to be earlier if this one is later.
                    after: Some(tick.0 - sent.tick.0),
                    key: "(arrival)".to_owned(),
                    blocks: row.blocks.iter().filter(is_time).cloned().collect(),
                    message: None,
                    arrival: Some(message.index),
                    log: None,
                    left_out: 0,
                    is_end: false,
                });
            }
        }
        arrivals.sort_by_key(|row| row.ticks.start);
        // What arrives comes before what is sent at the same time: that can be the answer.
        let mut rows = Vec::new();
        for row in self.rows {
            let (start, sent) = (row.ticks.start, row.message.as_ref().map(|m| m.index));
            let is_before = |arrival: &mut SideRow| {
                let tick = arrival.ticks.start;
                row.is_end || tick < start || tick == start && arrival.after != Some(0)
            };
            rows.extend(arrivals.extract_if(.., is_before));
            rows.push(row);
            let is_at_once =
                |arrival: &mut SideRow| arrival.arrival == sent && arrival.after == Some(0);
            rows.extend(arrivals.extract_if(.., is_at_once));
        }
        rows.append(&mut arrivals);
        Side { rows, ..self }
    }

    /// The row in which the message of row `i` arrives. `None` if it never does.
    fn arrival_of(&self, i: usize) -> Option<usize> {
        let message = self.rows[i].message.as_ref()?.index;
        self.w.messages()[message].arrived?;
        let is_it = |row: &SideRow| row.arrival == Some(message);
        Some(i + self.rows[i..].iter().position(is_it)?)
    }

    /// Where the markers and rulers of a table are.
    fn found(&self) -> Vec<Found> {
        let starts: Vec<Tick> = self.own_rows().map(|row| row.ticks.start).collect();
        beside::find(&self.annotations, self.w, &starts)
    }

    /// What stands next to the rows of a diagram: rulers whose messages have rows, and markers and rulers of signals.
    /// `line_of`: the line of a row. `differs`: whether a signal of a marker or ruler does.
    fn measured(
        &self,
        line_of: impl Fn(usize) -> Option<usize>,
        differs: impl Fn(&Annotation) -> bool,
    ) -> Vec<Measured> {
        let row_of = |message: usize| {
            let is_it = |row: &SideRow| row.message.as_ref().is_some_and(|m| m.index == message);
            self.rows.iter().position(is_it)
        };
        let messages = self.w.messages();
        let of_messages = (self.spans.iter()).filter_map(|(label, ends)| {
            let (from, to) = (*ends)?;
            let end = match to {
                Some(to) => row_of(to)?,
                None => self.rows.iter().position(|row| row.is_end)?,
            };
            let until = to.map_or(self.w.end(), |to| messages[to].tick);
            Some(Measured {
                label: label.clone(),
                ends: [line_of(row_of(from)?)?, line_of(end)?].map(Place::Row),
                is_point: false,
                ticks: until.0.saturating_sub(messages[from].tick.0),
                unit: None,
                is_whole: to.is_some(),
                can_fail: true,
            })
        });
        let mut all: Vec<Measured> = of_messages.collect();
        if self.view.output() == Output::Drawing {
            all.extend(self.events(line_of, differs));
        }
        all
    }

    /// Markers and rulers of signals. Such an event can also be between two rows.
    fn events(
        &self,
        line_of: impl Fn(usize) -> Option<usize>,
        differs: impl Fn(&Annotation) -> bool,
    ) -> Vec<Measured> {
        let starts: Vec<Tick> = self.own_rows().map(|row| row.ticks.start).collect();
        let place = |tick: Tick| {
            let after = starts.partition_point(|start| *start <= tick);
            let Some(row) = after.checked_sub(1) else {
                return Place::Before(0);
            };
            if starts[row] == tick {
                // Of several messages at the same time, the first one.
                Place::Row(starts.partition_point(|start| *start < tick))
            } else {
                Place::After(row)
            }
        };
        let mut all = Vec::new();
        for annotation in self.annotations.iter().filter(|_| !starts.is_empty()) {
            let can_fail = differs(annotation);
            for stretch in beside::stretches(self.w, annotation) {
                // Of a part, only what is in it completely.
                let is_here = |tick: Tick| {
                    let mut all = self.within.iter().flatten();
                    self.within.is_none() || all.any(|ticks| ticks.contains(&tick.0))
                };
                if !is_here(stretch.ticks.start) || !is_here(stretch.ticks.end) {
                    continue;
                }
                let end = if stretch.ends {
                    place(stretch.ticks.end)
                } else {
                    Place::Row(self.rows.len() - 1)
                };
                let ends = [place(stretch.ticks.start), end];
                let lines = ends.map(|end| Some(end.at(line_of(end.row())?)));
                let [Some(from), Some(to)] = lines else {
                    continue;
                };
                all.push(Measured {
                    label: annotation.label.clone(),
                    ends: [from, to],
                    is_point: matches!(annotation.kind, AnnotationKind::Marker(_)),
                    ticks: stretch.ticks.end.0 - stretch.ticks.start.0,
                    unit: stretch.unit,
                    is_whole: stretch.ends,
                    can_fail,
                });
            }
        }
        all
    }

    /// The labels of markers and rulers that the recording doesn't have. Else one wouldn't notice a wrong name, or that the
    /// test doesn't get as far as one thinks.
    fn not_found(&self, found: &[Found]) -> Option<String> {
        let nowhere = self.spans.iter().filter(|(_, ends)| ends.is_none());
        let labels = nowhere.map(|(label, _)| &**label);
        let labels: Vec<&str> = labels
            .chain(beside::without(&self.annotations, found))
            .collect();
        not_found(&labels)
    }

    /// Whether every row is a message or a log entry. There can be cells next to it.
    pub(super) fn has_only_messages(&self) -> bool {
        self.own_rows()
            .all(|row| row.message.is_some() || row.arrival.is_some() || row.log.is_some())
    }

    /// The names of its markers and rulers.
    pub(super) fn names_of_annotations(&self) -> impl Iterator<Item = &str> {
        self.annotations.iter().map(|annotation| &*annotation.label)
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
        // The messages that are shown.
        let mut sent = HashSet::new();
        for row in self.own_rows() {
            let tick = row.ticks.start.0;
            let is_arrival = row.arrival.is_some_and(|message| sent.contains(&message));
            if !is_arrival && !window.covers(self.w, row) {
                continue;
            }
            if !is_arrival && !window.ticks.iter().any(|ticks| ticks.contains(&tick)) {
                left_out += 1;
                continue;
            }
            sent.extend(row.message.as_ref().map(|message| message.index));
            if left_out > 0 {
                rows.push(SideRow {
                    ticks: row.ticks.clone(),
                    after: None,
                    key: "(left out)".to_owned(),
                    blocks: Vec::new(),
                    message: None,
                    arrival: None,
                    log: None,
                    left_out: std::mem::take(&mut left_out),
                    is_end: false,
                });
                before = None;
            }
            if is_arrival {
                rows.push(row.clone());
                continue;
            }
            rows.push(SideRow {
                after: before.map(|before| tick - before),
                ..row.clone()
            });
            before = Some(tick);
        }
        // Only those with a message here, in the order of the whole diagram.
        let messages = rows.iter().filter_map(|row| row.message.as_ref());
        let here: HashSet<&str> = messages
            .map(|m| &self.w.messages()[m.index])
            .flat_map(|m| [&*m.from, &*m.to])
            .collect();
        let mut participants = participants(&[self]);
        participants.retain(|name| here.contains(&**name));
        Side {
            rows,
            labels: self.labels.clone(),
            lengths: window.lengths.clone(),
            participants,
            spans: self.spans.clone(),
            annotations: self.annotations.clone(),
            within: Some(window.ticks.clone()),
            ..*self
        }
    }

    /// Lines about what no row shows, if these signals have cells.
    pub(super) fn left_out(&self, shown: &HashSet<SignalId>) -> Vec<String> {
        let messages = self.w.messages().len() - self.messages().len();
        let log = self.w.log().len() - self.log().len();
        left_out(self.w, self.view, shown, [messages, log], true)
    }

    /// From how many ticks on it is worth showing that time passes between two rows.
    fn long_time(&self) -> u64 {
        let sent = self.own_rows().filter(|row| row.arrival.is_none());
        let mut times: Vec<u64> = (sent.skip(1))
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
        let in_cells = self
            .rows
            .iter()
            .filter(|row| row.blocks.iter().any(|b| matches!(b, Block::LogEntries)));
        let in_cells = in_cells.flat_map(|row| self.log_during(&row.ticks));
        let own = self.rows.iter().filter_map(|row| row.log);
        own.chain(in_cells).collect()
    }

    /// The positions of the log entries during these ticks.
    fn log_during(&self, ticks: &Range<Tick>) -> Range<usize> {
        let log = self.w.log();
        let before = |tick: Tick| log.partition_point(|entry| entry.tick < tick);
        before(ticks.start)..before(ticks.end)
    }

    /// Whether rows say how long they last, or how long after the one before they start.
    fn has_lengths(&self) -> bool {
        let is_length = |b: &Block| matches!(b, Block::Duration | Block::After);
        self.rows.iter().any(|row| row.blocks.iter().any(is_length))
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
                let block = row.blocks.iter().find(|b| column.is_of(b))?;
                Some(self.cell(column, block, row))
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
                let has = |b: &Block| column.is_of(b);
                match column {
                    Column::Start if row.blocks.iter().any(has) => {
                        let cell = self.cell(column, &Block::Start, row);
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

    fn cell(&self, column: &Column, block: &Block, row: &SideRow) -> Cell {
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
            Block::Value(signal) => match (column, self.w.lookup(signal)) {
                (Column::Way(_), Some(id)) => Cell {
                    text: String::new(),
                    data: Data::Way(id, ticks.clone()),
                },
                (Column::Way(_), None) => Cell {
                    text: String::new(),
                    data: Data::Unknown,
                },
                (Column::From(_), _) => self.value(signal, ticks, ticks.start),
                _ => self.value(signal, ticks, last(ticks)),
            },
            Block::Last(signal) => self.value(signal, ticks, last(ticks)),
            Block::Bar { signal, low, high } => {
                let fraction = self.w.lookup(signal).and_then(|id| {
                    let (decl, value) = (self.w.decl(id), self.w.value_at(id, last(ticks)));
                    let x = way::number(&decl.kind, value)?;
                    let [low, high] = [low, high].map(|end| end.number_in(decl).ok());
                    let (low, high) = (low?, high?);
                    Some((x - low) / (high - low))
                });
                let cell = self.value(signal, ticks, last(ticks));
                Cell {
                    text: format!("{} {}", bar(fraction), cell.text),
                    ..cell
                }
            }
            Block::Note { text: note, .. } => text(note.to_string()),
            Block::LogEntries => Cell {
                text: String::new(),
                data: Data::Log(ticks.start, self.log_during(ticks).collect()),
            },
            Block::Curve(_)
            | Block::Xy(_)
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

    /// The value of a signal at `tick`, in a row with these `ticks`.
    fn value(&self, signal: &str, ticks: &Range<Tick>, tick: Tick) -> Cell {
        let Some(id) = self.w.lookup(signal) else {
            return Cell {
                text: "–".to_owned(),
                data: Data::Other,
            };
        };
        let (decl, value) = (self.w.decl(id), self.w.value_at(id, tick));
        let register = NamedBits::of_signal(decl, value);
        Cell {
            text: value_text(decl, self.view.radix_of(decl), value),
            data: Data::Value(id, tick, self.moves(id, ticks), register),
        }
    }

    /// Whether a signal changes after the first of these ticks.
    fn moves(&self, id: SignalId, ticks: &Range<Tick>) -> bool {
        changes_in(self.w, id, ticks).next().is_some()
    }

    /// The signals of which every value can be read from the rows: each row has one, it is the only
    /// one, and each row says how long it lasts.
    fn complete(&self, columns: &[Column]) -> HashSet<&'a str> {
        let mut complete: HashSet<&str> = (self.w.with_parts())
            .map(|(_, path)| path.as_str())
            .collect();
        let rows = self.rows.iter().enumerate();
        for (i, row) in rows.filter(|(_, row)| !row.is_end && row.arrival.is_none()) {
            let cells = self.cells(i, columns);
            let timed = row.blocks.iter().any(|b| matches!(b, Block::Duration));
            let whole: HashSet<&str> = (cells.iter().flatten())
                .filter_map(|c| match c.data {
                    Data::Value(id, _, false, _) => Some(self.w.decl(id).path.as_str()),
                    _ => None,
                })
                .collect();
            complete.retain(|path| timed && whole.contains(path));
        }
        complete
    }

    /// The signals that have only the value at the end, although there are others.
    fn partial(&self, columns: &[Column]) -> Vec<String> {
        let only_end = |column: &&Column| matches!(column, Column::Last(_) | Column::Bar(_));
        let columns: Vec<Column> = columns.iter().filter(only_end).cloned().collect();
        let partial: BTreeSet<SignalId> = (0..self.rows.len())
            .flat_map(|i| self.cells(i, &columns))
            .flatten()
            .filter_map(|c| match c.data {
                Data::Value(id, _, true, _) => Some(id),
                _ => None,
            })
            .collect();
        (partial.into_iter())
            .map(|id| self.w.decl(id).path.to_string())
            .collect()
    }
}

/// The end of the recording. It has the time columns of the other rows; without any, it can't be shown.
fn end_row<'a>(w: &Recording, rows: &[SideRow<'a>]) -> Option<SideRow<'a>> {
    let is_time = |b: &&Block| matches!(b, Block::Start | Block::After | Block::Duration);
    let mut times: Vec<Block> = Vec::new();
    for block in rows.iter().flat_map(|row| &row.blocks).filter(is_time) {
        if !times.iter().any(|b| Column::of(b) == Column::of(block)) {
            times.push(block.clone());
        }
    }
    let last = rows.last().filter(|_| !times.is_empty())?;
    Some(SideRow {
        ticks: w.end()..w.end(),
        after: Some(w.end().0.saturating_sub(last.ticks.start.0)),
        key: "(end)".to_owned(),
        blocks: times,
        message: None,
        arrival: None,
        log: None,
        left_out: 0,
        is_end: true,
    })
}

/// The time from `after` ticks before the start of a row to its start.
fn after_of(row: &SideRow, after: u64) -> Range<Tick> {
    Tick(row.ticks.start.0 - after)..row.ticks.start
}

/// The last tick of a section.
fn last(ticks: &Range<Tick>) -> Tick {
    Tick(ticks.end.0.saturating_sub(1).max(ticks.start.0))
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

/// How much of the [`bar`] is full that a text starts with, if it does, and what comes after it.
pub(super) fn bar_of(text: &str) -> Option<(usize, &str)> {
    let without_full = text.trim_start_matches('█');
    let rest = without_full.trim_start_matches('░');
    let count = |from: &str, to: &str| from.chars().count() - to.chars().count();
    let is_bar = count(text, rest) == BAR && rest.starts_with(' ');
    is_bar.then(|| (count(text, without_full), &rest[1..]))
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
        register: Option<NamedBits>,
    },
    /// The way from the value at the start of the row to the one at its end. Of an accepted and a new one that look the same,
    /// it is only the new one.
    Way {
        old: Option<Way>,
        new: Option<Way>,
        fails: bool,
    },
    /// What was logged during the row.
    Log(Vec<LogLine>),
}

impl Shown {
    /// What the bits of its number are, if they have names.
    pub(super) fn register(&self) -> Option<&NamedBits> {
        match self {
            Shown::Same(cell) => cell.register(),
            Shown::Differs { register, .. } => register.as_ref(),
            _ => None,
        }
    }
}

/// A log entry in a cell.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct LogLine {
    mark: Mark,
    text: String,
    /// If it comes at another time within its row: how long after the start of the row, in both recordings.
    moved: Option<[String; 2]>,
}

impl LogLine {
    fn same(text: String) -> Self {
        Self {
            mark: Mark::Same,
            text,
            moved: None,
        }
    }

    fn differs(&self) -> bool {
        self.mark != Mark::Same || self.moved.is_some()
    }
}

/// The cell of a row in which this was logged. Of very many entries, only the first ones, and all that differ.
fn log_cell(lines: Vec<LogLine>) -> Shown {
    const MOST: usize = 5;
    if lines.is_empty() {
        return Shown::Nothing;
    }
    let count = lines.len();
    let kept = lines
        .into_iter()
        .enumerate()
        .filter(|(i, line)| *i < MOST || line.differs());
    let mut kept: Vec<LogLine> = kept.map(|(_, line)| line).collect();
    if let Some(more @ 1..) = count.checked_sub(kept.len()) {
        kept.push(LogLine::same(format!("{more} more")));
    }
    Shown::Log(kept)
}

/// From the lowest to the highest value, for each column with a [`Way`]. So all of its rows have the same scale.
type Scales = Vec<[f64; 2]>;

fn scales(columns: &[Column], recordings: &[&Recording]) -> Scales {
    let scale = |column: &Column| match column {
        Column::Way(signal) => ends(recordings, signal),
        _ => [0.0; 2],
    };
    columns.iter().map(scale).collect()
}

/// The cells of a row that only one recording has.
fn only(
    side: &Side,
    (columns, scales): (&[Column], &Scales),
    cells: Vec<Option<Cell>>,
) -> Vec<Shown> {
    let one = |(cell, scale): (Option<Cell>, &[f64; 2])| match cell {
        None => Shown::Nothing,
        Some(cell) => match &cell.data {
            Data::Way(id, ticks) if side.moves(*id, ticks) => Shown::Way {
                old: None,
                new: Some(Way::of(side.w, *id, ticks, *scale)),
                fails: false,
            },
            Data::Log(_, entries) => {
                let texts = entries.iter().map(|i| one_line(&side.w.log()[*i].text));
                log_cell(texts.map(LogLine::same).collect())
            }
            Data::Way(..) | Data::Unknown => Shown::Nothing,
            _ => Shown::Same(cell),
        },
    };
    without_start(columns, cells.into_iter().zip(scales).map(one).collect())
}

/// Where a value stays the same during the row, one number is enough.
fn without_start(columns: &[Column], mut cells: Vec<Shown>) -> Vec<Shown> {
    for (i, column) in columns.iter().enumerate() {
        if matches!(column, Column::Way(_)) && cells[i] == Shown::Nothing {
            cells[i - 1] = Shown::Nothing;
        }
    }
    cells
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
    /// The end of an arrow that starts in another line.
    pub(super) arrival: Option<Arrival>,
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
            || self.cells.iter().any(|c| match c {
                Shown::Differs { fails, .. } | Shown::Way { fails, .. } => *fails,
                Shown::Log(lines) => lines.iter().any(LogLine::differs),
                Shown::Nothing | Shown::Same(_) => false,
            })
            || self.arrow.as_ref().is_some_and(Arrow::differs)
    }

    /// Whether its arrow ends in another line.
    pub(super) fn takes_time(&self) -> bool {
        (self.arrow.as_ref()).is_some_and(|arrow| !arrow.flights.is_empty())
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
    pub(super) headings: Vec<Heading>,
    /// The participants of the messages.
    pub(super) lanes: Vec<String>,
    pub(super) lines: Vec<Line>,
    /// Brackets next to the arrows.
    pub(super) spans: Vec<Span>,
    /// Brackets and markers next to the rows of a table.
    pub(super) beside: Vec<Beside>,
    /// Lines below the table.
    pub(super) notes: Vec<String>,
    /// The signals that differ, but aren't in the picture.
    pub(super) elsewhere: Vec<String>,
    /// Whether there are also such messages, and log entries.
    pub(super) has_messages_elsewhere: bool,
    pub(super) has_log_elsewhere: bool,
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
        let mut register = None;
        for (i, (decl, value, tone)) in values.into_iter().enumerate() {
            let mut text = value_text(decl, side.view.radix_of_field(decl), value);
            if let Some(unit) = unit.as_ref().filter(|_| i + 1 == count) {
                text = format!("{text} {unit}");
            }
            parts.push((text, tone));
            register = NamedBits::pair(register, NamedBits::of_field(decl, value));
        }
        Item { parts, register }
    };
    let mut items = vec![Item::new(vec![(names.short(&m.name), Tone::Name)])];
    let (Some((_, before)), Some(_)) = (old, new) else {
        let only = message.fields.iter();
        items.extend(only.map(|&(decl, value)| field(decl, vec![(decl, value, Tone::Value)])));
        return Some(Arrow {
            from: lane(&m.from)?,
            to: lane(&m.to)?,
            items,
            flights: Vec::new(),
            explanations: explained(&message.explanations, &message.explanations),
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
                    item.parts.push((text, tone));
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
        flights: Vec::new(),
        explanations: explained(&before.explanations, &message.explanations),
    })
}

/// The texts below an arrow, each with its field. Where they aren't the same, an accepted one is next to the new one of this
/// field.
fn explained(old: &[(Box<str>, Box<str>)], new: &[(Box<str>, Box<str>)]) -> Vec<Item> {
    let part = |(_, text): &(Box<str>, Box<str>), tone| (text.to_string(), tone);
    let mut gone: Vec<_> = old.iter().filter(|text| !new.contains(text)).collect();
    let mut items: Vec<Item> = (new.iter())
        .map(|text| {
            if old.contains(text) {
                return Item::new(vec![part(text, Tone::Value)]);
            }
            let of_field = gone.iter().position(|old| old.0 == text.0);
            let before = of_field.map(|i| part(gone.remove(i), Tone::Old));
            Item::new(before.into_iter().chain([part(text, Tone::New)]).collect())
        })
        .collect();
    items.extend((gone.into_iter()).map(|text| Item::new(vec![part(text, Tone::Old)])));
    items
}

/// The end of the arrow of a message, in the row of its arrival.
fn arrival(side: &Side, row: &SideRow, lanes: &[Box<str>], names: &Names) -> Option<Arrival> {
    let m = &side.w.messages()[row.arrival?];
    let lane = |name: &str| lanes.iter().position(|l| **l == *name);
    Some(Arrival {
        from: lane(&m.from)?,
        to: lane(&m.to)?,
        name: names.short(&m.name),
    })
}

/// How a message gets from the line in which it is sent to the one in which it arrives.
fn flights(
    old: Option<(&Side, usize)>,
    new: Option<(&Side, usize)>,
    line_of_old: impl Fn(usize) -> Option<usize>,
    line_of_new: impl Fn(usize) -> Option<usize>,
) -> Vec<Flight> {
    let takes_time = |(side, i): &(&Side, usize)| {
        let message = side.rows[*i].message.as_ref();
        message.is_some_and(|message| message.takes_time)
    };
    if !old.iter().chain(&new).any(takes_time) {
        return Vec::new();
    }
    let flight = |to, mark| Flight { to, mark };
    let old = old.map(|(side, i)| side.arrival_of(i).and_then(line_of_old));
    let new = new.map(|(side, i)| side.arrival_of(i).and_then(line_of_new));
    match (old, new) {
        (Some(old), Some(new)) if old != new => {
            vec![flight(old, Mark::Gone), flight(new, Mark::New)]
        }
        (old, new) => (new.or(old).into_iter())
            .map(|to| flight(to, Mark::Same))
            .collect(),
    }
}

/// What the rows show of a difference, if they mark anything at all.
fn visible<'a>(
    a: &Side<'a>,
    b: &Side<'a>,
    columns: &[Column],
    diff: &'a Diff,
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
    let is_there = |message: &MessageDiff| match message {
        MessageDiff::Missing(i) => in_a.contains(i),
        MessageDiff::Extra(j) => in_b.contains(j),
        MessageDiff::Changed {
            expected: i,
            actual: j,
            ..
        } => in_a.contains(i) && in_b.contains(j),
    };
    let is_complete = |message: &MessageDiff| match message {
        MessageDiff::Changed {
            expected: i,
            actual: j,
            ..
        } => {
            let (old, new) = (&a.w.messages()[*i], &b.w.messages()[*j]);
            // One sees that one of them never arrives.
            let arrivals = old.arrived.zip(new.arrived);
            timed || old.tick == new.tick && arrivals.is_none_or(|(old, new)| old == new)
        }
        _ => true,
    };
    let positions = |is_it: &dyn Fn(&MessageDiff) -> bool| {
        let all = diff.messages.iter().zip(0..);
        all.filter(|(message, _)| is_it(message))
            .map(|(_, i)| i)
            .collect()
    };
    let in_picture: HashSet<&str> = columns.iter().filter_map(Column::signal).collect();
    Visible {
        signals,
        elsewhere: not_in_picture(b.w, diff, &in_picture),
        messages: positions(&|message| is_there(message) && is_complete(message)),
        messages_elsewhere: positions(&|message| !is_there(message)),
        has_log_elsewhere: has_hidden_log(a, b, diff, differs),
        end: a.shows_end() && b.shows_end(),
    }
}

/// Whether there are log entries that differ and that no row shows, as for messages in [`visible`].
fn has_hidden_log(a: &Side, b: &Side, diff: &Diff, differs: bool) -> bool {
    let (in_a, in_b) = (a.log(), b.log());
    let timed = a.has_lengths() && b.has_lengths() && differs;
    diff.log.iter().any(|entry| match entry {
        LogDiff::Missing(i) => !in_a.contains(i),
        LogDiff::Extra(j) => !in_b.contains(j),
        LogDiff::Moved {
            expected: old,
            actual: new,
        } => !(in_a.contains(old) && in_b.contains(new) && timed),
    })
}

/// The rows of a recording. `long`: from how many ticks on much time has passed.
fn lines(side: &Side, columns: &[Column], who: &[Box<str>], names: &Names, long: u64) -> Vec<Line> {
    let scales = scales(columns, &[side.w]);
    (side.rows.iter().enumerate())
        .map(|(i, row)| Line {
            mark: Mark::Same,
            is_late: !row.is_end
                && row.arrival.is_none()
                && i > 0
                && row.after.is_some_and(|after| after > long),
            is_end: row.is_end,
            log: side.log_text(i),
            arrow: (row.message.as_ref())
                .and_then(|m| arrow(None, Some((side, m)), who, names))
                .map(|arrow| Arrow {
                    flights: flights(None, Some((side, i)), |_| None, Some),
                    ..arrow
                }),
            arrival: arrival(side, row, who, names),
            cells: only(side, (columns, &scales), side.cells(i, columns)),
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
    with_ways(columns, &[a, b])
}

/// The rows of two recordings.
#[derive(Default)]
struct Matched {
    lines: Vec<Line>,
    spans: Vec<Span>,
    beside: Vec<Beside>,
}

/// The rows of the accepted recording (`a`) and the new one, matched, with what stands next to them. `late`: from how many
/// ticks on much time has passed.
fn lines_of_both(
    a: &Side,
    b: &Side,
    columns: &[Column],
    who: &[Box<str>],
    names: &Names,
    (late, diff): (u64, Option<&Diff>),
) -> Matched {
    let cells = |side: &Side| -> Vec<Vec<Option<Cell>>> {
        (0..side.rows.len())
            .map(|i| side.cells(i, columns))
            .collect()
    };
    let (old_cells, new_cells) = (cells(a), cells(b));
    let compare = Compare::new(a, b, diff.map_or(&[], |diff| &diff.log));
    let scales = scales(columns, &[a.w, b.w]);
    let same = |x: &Option<Cell>, y: &Option<Cell>| compare.same(x.as_ref(), y.as_ref());
    let equal = |i: usize, j: usize| {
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
    };
    let pairs = pairs_of_rows(a, b, equal, |old, new| compare.same_length(old, new));
    let one_sided = |mark, (side, row): (&Side, usize), cells: &[Option<Cell>], arrow| Line {
        mark,
        arrow,
        arrival: arrival(side, &side.rows[row], who, names),
        log: side.log_text(row),
        is_late: false,
        is_end: false,
        cells: only(side, (columns, &scales), cells.to_vec()),
    };
    let lines_of = lines_of_rows(&pairs, [a.rows.len(), b.rows.len()]);
    let [old_line, new_line] = [0, 1].map(|side| {
        let lines: &[Option<usize>] = &lines_of[side];
        move |row: usize| lines[row]
    });
    let differs = |annotation: &Annotation| diff.is_none_or(|diff| concerns(annotation, diff));
    let (old, new) = (a.measured(old_line, differs), b.measured(new_line, differs));
    let tolerance = (b.w.time_tolerance(), b.view.names.is_some());
    let spans = spans(Some(&old), &new, tolerance, &b.labels);
    let (old, new) = (found_at(a, old_line), found_at(b, new_line));
    let allowed = Allowed {
        ticks: tolerance.0,
        differs: &|i| differs(&b.annotations[i]),
        sides: &Sides::of(b.view),
    };
    let beside = if b.view.output() == Output::Table {
        beside::beside_both((&old, &a.labels), (&new, &b.labels), &allowed)
    } else {
        Vec::new()
    };
    let arrow = |old: Option<usize>, new: Option<usize>| {
        let of_old = old.and_then(|i| Some((a, a.rows[i].message.as_ref()?)));
        let of_new = new.and_then(|j| Some((b, b.rows[j].message.as_ref()?)));
        let arrow = arrow(of_old, of_new, who, names)?;
        let (old, new) = (old.map(|i| (a, i)), new.map(|j| (b, j)));
        Some(Arrow {
            flights: flights(old, new, old_line, new_line),
            ..arrow
        })
    };
    let lines = pairs
        .into_iter()
        .map(|pair| match pair {
            Pair::Gone(i) => one_sided(Mark::Gone, (a, i), &old_cells[i], arrow(Some(i), None)),
            Pair::New(j) => one_sided(Mark::New, (b, j), &new_cells[j], arrow(None, Some(j))),
            Pair::Both(i, j) => Line {
                mark: Mark::Same,
                is_late: !b.rows[j].is_end
                    && b.rows[j].arrival.is_none()
                    && j > 0
                    && b.rows[j].after.is_some_and(|after| after > late),
                is_end: b.rows[j].is_end,
                log: b.log_text(j),
                arrow: arrow(Some(i), Some(j)),
                arrival: arrival(b, &b.rows[j], who, names),
                cells: {
                    let cells = (old_cells[i].iter().zip(&new_cells[j])).zip(&scales).map(
                        |((x, y), scale)| compare.shown(x.as_ref(), y.as_ref(), (b.view, *scale)),
                    );
                    without_start(columns, cells.collect())
                },
            },
        })
        .collect();
    Matched {
        lines,
        spans,
        beside,
    }
}

/// In which line each row of the two recordings is.
fn lines_of_rows(pairs: &[Pair], counts: [usize; 2]) -> [Vec<Option<usize>>; 2] {
    let [mut old, mut new] = counts.map(|count| vec![None; count]);
    for (line, pair) in pairs.iter().enumerate() {
        if let Pair::Gone(i) | Pair::Both(i, _) = pair {
            old[*i] = Some(line);
        }
        if let Pair::New(j) | Pair::Both(_, j) = pair {
            new[*j] = Some(line);
        }
    }
    [old, new]
}

/// The rows that belong together. Arrivals do if their messages do, and if these take the same time.
fn pairs_of_rows(
    a: &Side,
    b: &Side,
    equal: impl Fn(usize, usize) -> Option<usize>,
    is_same_time: impl Fn(&Range<Tick>, &Range<Tick>) -> bool,
) -> Vec<Pair> {
    let others = |side: &Side| -> Vec<usize> {
        let rows = (0..side.rows.len()).filter(|i| side.rows[*i].arrival.is_none());
        rows.collect()
    };
    let (old, new) = (others(a), others(b));
    let pairs = align(old.len(), new.len(), |i, j| equal(old[i], new[j]));
    if old.len() == a.rows.len() && new.len() == b.rows.len() {
        return pairs;
    }
    let mut both: BTreeMap<usize, usize> = (pairs.iter())
        .filter_map(|pair| match pair {
            Pair::Both(i, j) => Some((old[*i], new[*j])),
            _ => None,
        })
        .collect();
    let sent: Vec<(usize, usize)> = both.iter().map(|(i, j)| (*i, *j)).collect();
    for (i, j) in sent {
        let Some((i, j)) = a.arrival_of(i).zip(b.arrival_of(j)) else {
            continue;
        };
        let way = |row: &SideRow| after_of(row, row.after.unwrap_or(0));
        // Each keeps its place in both orders.
        let is_between = both
            .range(..i)
            .next_back()
            .is_none_or(|(_, before)| *before < j)
            && both.range(i..).next().is_none_or(|(_, after)| *after > j);
        if is_between && is_same_time(&way(&a.rows[i]), &way(&b.rows[j])) {
            both.insert(i, j);
        }
    }
    let mut all = Vec::new();
    let (mut next_i, mut next_j) = (0, 0);
    for (i, j) in both.into_iter().chain([(a.rows.len(), b.rows.len())]) {
        all.extend((next_i..i).map(Pair::Gone));
        all.extend((next_j..j).map(Pair::New));
        if i < a.rows.len() {
            all.push(Pair::Both(i, j));
        }
        (next_i, next_j) = (i + 1, j + 1);
    }
    all
}

/// The markers and rulers of a recording, at the lines of their rows.
fn found_at(side: &Side, line_of: impl Fn(usize) -> Option<usize>) -> Vec<Found> {
    let found = side.found().into_iter();
    found.filter_map(|found| found.at(&line_of)).collect()
}

/// Whether a signal of a marker or ruler differs.
fn concerns(annotation: &Annotation, diff: &Diff) -> bool {
    let edges = match &annotation.kind {
        AnnotationKind::Marker(at) => [at, at],
        AnnotationKind::Ruler(from, to) => [from, to],
    };
    // A part of a register differs if the register does.
    let mut differing = diff.signals.iter().map(|signal| signal.path.as_str());
    differing.any(|path| edges.iter().any(|edge| selects(path, edge.path())))
}

impl Grid {
    /// Whether something has the background of what makes the test fail.
    pub(super) fn has_failures(&self) -> bool {
        self.lines.iter().any(Line::differs)
    }

    pub(super) fn of_recording(w: &Recording, view: &View) -> Self {
        let side = Side::new(w, view, w.end()).with_arrivals(&[w]);
        let names = Names::new(view, vec![w]);
        let who = participants(&[&side]);
        let columns = with_ways(side.columns(), &[&side]);
        let lines = lines(&side, &columns, &who, &names, side.long_time());
        let shown: HashSet<SignalId> = (columns.iter())
            .filter_map(|c| w.lookup(c.signal()?))
            .collect();
        let mut notes = side.left_out(&shown);
        let partial = side.partial(&columns);
        if !partial.is_empty() {
            notes.push(format!("shown in part: {}", partial.join(", ")));
        }
        let found = side.found();
        notes.extend(side.not_found(&found));
        notes.extend(last_lines(view));
        let headings = headings(&columns, &[w], view.output(), |c| {
            c.heading(&[w], &names, Some(side.labels.unit()))
        });
        let participants = who.iter().map(|name| names.short(name)).collect();
        Grid {
            title: view.title.as_deref().map(str::to_owned),
            short: names.legend(),
            headings,
            lanes: participants,
            lines,
            spans: spans(
                None,
                &side.measured(Some, |_| true),
                (0, false),
                &side.labels,
            ),
            beside: if view.output() == Output::Table {
                beside::beside(&found, &side.labels)
            } else {
                Vec::new()
            },
            notes,
            is_diff: false,
            elsewhere: Vec::new(),
            has_messages_elsewhere: false,
            has_log_elsewhere: false,
            mark: Some(mark(w)),
            sides: Sides::of(view),
        }
        .on_the_left()
    }

    pub(super) fn of_diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> Self {
        let end = old.end().max(new.end());
        let mut a = Side::accepted(old, new, view, end).with_arrivals(&[old, new]);
        let mut b = Side::new(new, view, end).with_arrivals(&[old, new]);
        let has_same_unit = a.labels.unit() == b.labels.unit();
        (a.with_unit, b.with_unit) = (!has_same_unit, !has_same_unit);
        let (a, b) = (a, b);
        let time_unit = has_same_unit.then(|| b.labels.unit());
        let columns = columns_of_both(&a, &b);
        let names = Names::new(view, vec![old, new]);
        let who = participants(&[&b, &a]);
        let Matched {
            lines,
            spans,
            beside,
        } = lines_of_both(&a, &b, &columns, &who, &names, (b.long_time(), Some(diff)));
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
        notes.extend(last_lines(view));
        let headings = headings(&columns, &[new, old], view.output(), |c| {
            c.heading(&[new, old], &names, time_unit)
        });
        let participants = who.iter().map(|name| names.short(name)).collect();
        Grid {
            title: view.title.as_deref().map(str::to_owned),
            short: names.legend(),
            headings,
            lanes: participants,
            lines,
            spans,
            beside,
            notes,
            is_diff: true,
            has_messages_elsewhere: !visible.messages_elsewhere.is_empty(),
            has_log_elsewhere: visible.has_log_elsewhere,
            elsewhere: visible
                .elsewhere
                .iter()
                .map(|path| (*path).to_owned())
                .collect(),
            mark: None,
            sides,
        }
        .on_the_left()
    }

    /// A part of a sequence diagram of one recording, or of an accepted one and a new one.
    pub(super) fn part(sides: &[Side], window: &Window, view: &View) -> Self {
        let parts: Vec<Side> = sides.iter().map(|side| side.part(window)).collect();
        let recordings: Vec<&Recording> = parts.iter().rev().map(|side| side.w).collect();
        let names = Names::new(view, recordings.clone());
        let (columns, who, rows) = match parts.as_slice() {
            [a, b] => {
                let (columns, who) = (columns_of_both(a, b), participants(&[b, a]));
                let lines = lines_of_both(a, b, &columns, &who, &names, (window.usual, None));
                (columns, who, lines)
            }
            [side, ..] => {
                let columns = with_ways(side.columns(), &[side]);
                let who = participants(&[side]);
                let lines = lines(side, &columns, &who, &names, window.usual);
                let spans = spans(
                    None,
                    &side.measured(Some, |_| true),
                    (0, false),
                    &side.labels,
                );
                let rows = Matched {
                    lines,
                    spans,
                    beside: Vec::new(),
                };
                (columns, who, rows)
            }
            [] => (Vec::new(), Vec::new(), Matched::default()),
        };
        let labels = sides[sides.len() - 1].labels.clone();
        let headings = headings(&columns, &recordings, view.output(), |c| {
            let is_after = *c == Column::After;
            let labels = if is_after { &window.lengths } else { &labels };
            c.heading(&recordings, &names, Some(labels.unit()))
        });
        Grid {
            title: None,
            headings,
            lanes: who.iter().map(|name| names.short(name)).collect(),
            short: names.legend(),
            lines: rows.lines,
            spans: rows.spans,
            beside: rows.beside,
            notes: Vec::new(),
            is_diff: false,
            elsewhere: Vec::new(),
            has_messages_elsewhere: false,
            has_log_elsewhere: false,
            mark: None,
            sides: Sides::of(view),
        }
        .on_the_left()
    }

    /// Whether there are markers next to messages.
    pub(super) fn has_markers(&self) -> bool {
        self.spans.iter().any(|span| span.is_point)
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

    /// The position of the last column of each heading.
    fn columns(&self) -> impl Iterator<Item = (usize, &Heading)> {
        let mut next = 0;
        self.headings.iter().map(move |heading| {
            next += heading.columns;
            (next - 1, heading)
        })
    }

    /// How many columns there are.
    pub(super) fn width(&self) -> usize {
        self.headings.iter().map(|heading| heading.columns).sum()
    }

    /// Whether the last column `c` of a heading has the same as in the row above, so that it can stay empty. Rows that only one
    /// recording has are always complete, and the first one after them as well.
    fn is_repeated(&self, i: usize, (c, heading): (usize, &Heading)) -> bool {
        let Some(before) = i.checked_sub(1).map(|i| &self.lines[i]) else {
            return false;
        };
        let line = &self.lines[i];
        // One that stays the same can also be the first of three, see `on_the_left`.
        let end = |line: &Line| match &line.cells[c] {
            Shown::Nothing if heading.columns > 1 => line.cells[c - 2].clone(),
            cell => cell.clone(),
        };
        let moves = heading.columns > 1 && line.cells[c - 1] != Shown::Nothing;
        heading.can_repeat
            && !moves
            && [before, line].iter().all(|line| line.mark == Mark::Same)
            && match (end(before), end(line)) {
                (Shown::Same(above), Shown::Same(cell)) => above.text == cell.text,
                _ => false,
            }
    }

    /// A value that stays the same is below the other ends. But if the column isn't on the right, it starts where all others do.
    fn on_the_left(mut self) -> Self {
        let mut next = 0;
        for heading in &self.headings {
            next += heading.columns;
            if heading.columns == 1 || heading.is_right {
                continue;
            }
            for line in &mut self.lines {
                if line.cells[next - 2] == Shown::Nothing {
                    line.cells.swap(next - 3, next - 1);
                }
            }
        }
        self
    }

    /// An image with the messages as arrows.
    pub(super) fn svg(&self) -> String {
        diagram::svg(self)
    }

    /// An image of a table.
    pub(super) fn table_svg(&self) -> String {
        svg::draw(self)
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
            let class = if heading.is_right { " class=\"n\"" } else { "" };
            let span = match heading.columns {
                1 => String::new(),
                count => format!(" colspan=\"{count}\""),
            };
            let _ = write!(out, "<th{class}{span}>{}</th>", html_text(&heading.text));
        }
        for _ in 0..beside::levels(&self.beside) {
            out.push_str("<th class=\"beside\"></th>");
        }
        out + "</tr>\n"
    }

    /// The other rows, also those that are left out.
    pub(super) fn html_rows(&self) -> Vec<String> {
        let signs = self.has_signs();
        let row = |(i, line): (usize, &Line)| {
            let mut out = String::from(match line.mark {
                Mark::Same => "<tr>",
                Mark::Gone => "<tr class=\"gone\">",
                Mark::New => "<tr class=\"fresh\">",
            });
            if signs {
                let sign = self.sides.sign(line.mark);
                let _ = write!(out, "<td>{}</td>", html_text(sign.trim_end()));
            }
            for (c, heading) in self.columns() {
                let is_repeated = self.is_repeated(i, (c, heading));
                for cell in &line.cells[c + 1 - heading.columns..=c] {
                    self.html_cell(&mut out, cell, line.mark, [heading.is_right, is_repeated]);
                }
            }
            out + "</tr>\n"
        };
        self.lines.iter().enumerate().map(row).collect()
    }

    fn html_log_line(&self, line: &LogLine) -> String {
        let text = html_text(&line.text);
        let sign = html_text(self.sides.sign(line.mark).trim_end());
        match (line.mark, &line.moved) {
            (Mark::Gone, _) => format!("<div class=\"gone\">{sign} {text}</div>"),
            (Mark::New, _) => format!("<div class=\"fresh\">{sign} {text}</div>"),
            (_, Some([old, new])) => {
                let times = format!("<del>{old}</del> <ins>{new}</ins>");
                format!("<div>after <span class=\"fails\">{times}</span>: {text}</div>")
            }
            _ => format!("<div>{text}</div>"),
        }
    }

    fn html_cell(
        &self,
        out: &mut String,
        cell: &Shown,
        mark: Mark,
        [is_right, is_repeated]: [bool; 2],
    ) {
        let is_start = matches!(cell, Shown::Same(cell) if cell.data == Data::Start);
        let agrees = matches!(cell, Shown::Differs { fails: false, .. }) && self.sides.are_named();
        let classes = [
            (is_right, "n"),
            (is_repeated, "repeated"),
            (is_start && mark == Mark::Same, "muted"),
            (agrees, "agrees"),
            (matches!(cell, Shown::Way { .. }), "way"),
            (matches!(cell, Shown::Log(_)), "log"),
        ];
        let classes: Vec<&str> = (classes.into_iter())
            .filter_map(|(is_it, class)| is_it.then_some(class))
            .collect();
        out.push_str("<td");
        if !classes.is_empty() {
            let _ = write!(out, " class=\"{}\"", classes.join(" "));
        }
        out.push('>');
        let register = cell.register();
        if let Some(register) = register {
            let _ = write!(out, "<span{}>", register.attribute());
        }
        let _ = match (cell, mark) {
            (Shown::Nothing, _) => Ok(()),
            (Shown::Same(cell), Mark::Same) => write!(out, "{}", html_value(&cell.text)),
            (Shown::Same(cell), Mark::Gone) => {
                write!(out, "<del>{}</del>", html_value(&cell.text))
            }
            (Shown::Same(cell), Mark::New) => write!(out, "<ins>{}</ins>", html_value(&cell.text)),
            (Shown::Log(lines), _) => {
                for line in lines {
                    out.push_str(&self.html_log_line(line));
                }
                Ok(())
            }
            (Shown::Way { old, new, .. }, _) => {
                let class = match (mark, old) {
                    (Mark::Gone, _) => "gone",
                    (Mark::New, _) | (_, Some(_)) => "fresh",
                    _ => "both",
                };
                out.push_str("<svg width=\"92\" height=\"20\">");
                for (way, class) in [(old, "gone"), (new, class)] {
                    if let Some(way) = way {
                        let d = way.path([0.0, 2.0], [92.0, 16.0]);
                        let _ = write!(out, "<path class=\"{class}\" d=\"{d}\"/>");
                    }
                }
                write!(out, "</svg>")
            }
            (
                Shown::Differs {
                    old,
                    new,
                    tolerance,
                    fails,
                    ..
                },
                _,
            ) => {
                let tolerance = (tolerance.as_ref()).map_or_else(String::new, |t| {
                    format!(" <span class=\"muted\">{t}</span>")
                });
                let (old, new) = (html_value(old), html_value(new));
                let text = format!("<del>{old}</del> <ins>{new}</ins>{tolerance}");
                if *fails {
                    write!(out, "<span class=\"fails\">{text}</span>")
                } else {
                    write!(out, "{text}")
                }
            }
        };
        if register.is_some() {
            out.push_str("</span>");
        }
        out.push_str("</td>");
    }

    /// For the terminal. In a table of differences, only rows near one that differs.
    pub(super) fn terminal(&self, opts: &TermOptions) -> Drawing {
        let shown = self.shown_lines(opts.context, MAX_ROWS);
        let folds = gaps(&shown);
        let shown: Vec<usize> = (0..shown.len()).filter(|i| shown[*i]).collect();
        let cells = TextCells::new(self, &shown, &folds, opts);
        // Rows that are gone or new have a sign in front, as colors may be missing.
        let gap = if opts.ascii { ":" } else { "⋯" };
        let left = cells.width();
        let spans = in_lines(&self.spans);
        let layout = Layout::terminal(
            self,
            opts.width
                .saturating_sub(left + diagram::brackets_width(&spans, opts.ascii)),
        );
        let lanes = (cells.headings().into_iter())
            .map(|line| (line + &layout.heading(&self.lanes)).trim_end().to_owned())
            .collect();
        let mut plots = Vec::new();
        // The line of each row that has its arrow.
        let mut arrow_lines = vec![None; self.lines.len()];
        // The first and the last line of each row.
        let mut ends = vec![None; self.lines.len()];
        let mut folds = folds.into_iter().peekable();
        let mut skipped = |out: &mut Vec<String>, before: usize| {
            while let Some(fold) = folds.next_if(|fold| fold.start < before) {
                let what = self.what_is_in(&fold);
                out.push(format!("{gap} {} {what}", fold.len()));
            }
        };
        for (n, &i) in shown.iter().enumerate() {
            skipped(&mut plots, i);
            let line = &self.lines[i];
            let mut start = cells.row(n, line.mark);
            let arrow = line.arrow.as_ref();
            if line.is_late {
                plots.extend(layout.pause(opts).map(|line| " ".repeat(left) + &line));
            }
            let first = plots.len();
            arrow_lines[i] = Some(first + arrow.map_or(0, |a| layout.arrow_line(a)));
            let drawn = match (arrow, &line.log) {
                (Some(arrow), _) => layout.lines(arrow, line.mark, opts),
                (None, Some(text)) => layout.log(text, line.mark, opts),
                _ if line.arrival.is_some() => {
                    let arrival = line.arrival.as_ref().expect("checked above");
                    layout.arrival(arrival, line.mark, opts)
                }
                (None, None) if line.is_end => layout.end(opts),
                (None, None) => Vec::new(),
            };
            if drawn.is_empty() {
                plots.push(start.trim_end().to_owned());
                plots.extend(cells.more_lines(n));
            }
            for line in drawn {
                plots.push((start + &line).trim_end().to_owned());
                start = " ".repeat(left);
            }
            ends[i] = Some([first, plots.len() - 1]);
        }
        skipped(&mut plots, self.lines.len());
        let brackets = brackets(&spans, &arrow_lines, plots.len(), opts);
        let beside = beside::terminal(&self.beside, &ends, plots.len(), opts);
        // A table has the one, and a diagram the other.
        let both = brackets.into_iter().zip(beside);
        for (line, (mut bracket, beside)) in plots.iter_mut().zip(both) {
            bracket.push_str(&beside);
            if !bracket.is_empty() {
                let free = (left + layout.width() + 1).saturating_sub(visible_width(line));
                line.push_str(&" ".repeat(free));
                line.push_str(&bracket);
            }
        }
        Drawing {
            title: self.title.clone(),
            legend: self.legend(opts),
            paths: Vec::new(),
            lanes,
            plots,
            signals: Vec::new(),
            axis: Vec::new(),
            close_ups: Vec::new(),
            notes: self.notes.clone(),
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
        if !self.is_diff || !differs && self.ends_of_changed().next().is_none() {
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

    /// The first and last lines of all brackets that differ.
    fn ends_of_changed(&self) -> impl Iterator<Item = usize> {
        let spans = self.spans.iter();
        let spans = spans.filter(|span| span.mark != Mark::Same || span.old.is_some());
        let beside = self.beside.iter().filter(|beside| beside.differs());
        (spans.map(|span| span.ends.map(Place::row)))
            .chain(beside.map(|beside| beside.rows))
            .flatten()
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
        // An arrow needs both of its ends as well.
        for (i, line) in self.lines.iter().enumerate() {
            for to in line.arrow.iter().flat_map(Arrow::arrivals) {
                let is_shown = shown[i] || shown[to];
                (shown[i], shown[to]) = (is_shown, is_shown);
            }
        }
        // A bracket needs both of its ends. And always how far it goes.
        for i in self.ends_of_changed().chain(rows_with(|line| line.is_end)) {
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

/// The cells of a table in the terminal, one column below the other.
struct TextCells<'a> {
    grid: &'a Grid,
    opts: &'a TermOptions,
    /// For each line that is shown, how wide its cells are, and what is in them.
    rows: Vec<Vec<(usize, String)>>,
    /// The column with the log, and the other lines of its cells.
    log: usize,
    more: Vec<Vec<(usize, String)>>,
    widths: Vec<usize>,
}

impl<'a> TextCells<'a> {
    fn new(grid: &'a Grid, shown: &[usize], folds: &[Range<usize>], opts: &'a TermOptions) -> Self {
        let mut is_after_gap = vec![false; grid.lines.len() + 1];
        for fold in folds {
            is_after_gap[fold.end] = true;
        }
        let rows = shown.iter().map(|&i| {
            let line = &grid.lines[i];
            let mut row: Vec<(usize, String)> = (line.cells.iter())
                .map(|c| written(c, line.mark, opts))
                .collect();
            for (c, heading) in grid.columns() {
                if !is_after_gap[i] && grid.is_repeated(i, (c, heading)) {
                    row[c] = (0, String::new());
                }
            }
            row
        });
        let mut rows: Vec<Vec<(usize, String)>> = rows.collect();
        let mut more = vec![Vec::new(); rows.len()];
        let mut log = 0;
        for ((row, more), i) in rows.iter_mut().zip(&mut more).zip(shown) {
            let line = &grid.lines[*i];
            for (c, cell) in line.cells.iter().enumerate() {
                if let Shown::Log(lines) = cell {
                    let mut lines = lines
                        .iter()
                        .map(|entry| log_line_text(entry, line.mark, opts));
                    row[c] = lines.next().unwrap_or_default();
                    log = c;
                    more.extend(lines);
                }
            }
        }
        let mut widths: Vec<usize> = (0..grid.width())
            .map(|c| rows.iter().map(|row| row[c].0).max().unwrap_or(0))
            .collect();
        if let Some(width) = widths.get_mut(log) {
            let longest = more.iter().flatten().map(|(width, _)| *width).max();
            *width = (*width).max(longest.unwrap_or(0));
        }
        let mut cells = Self {
            grid,
            opts,
            rows,
            log,
            more,
            widths,
        };
        for (c, heading) in grid.columns() {
            let own = heading_text(&heading.text, opts).chars().count();
            let more = own.saturating_sub(cells.width_of(c, heading));
            cells.widths[c + 1 - heading.columns] += more;
        }
        cells
    }

    /// How wide the columns of a heading are, of which `c` is the last one.
    fn width_of(&self, c: usize, heading: &Heading) -> usize {
        let own = &self.widths[c + 1 - heading.columns..=c];
        own.iter().sum::<usize>() + 2 * (heading.columns - 1)
    }

    /// How wide all of them are, with the sign in front.
    fn width(&self) -> usize {
        let sign = self.grid.sign(Mark::Same).chars().count();
        sign + self.widths.iter().map(|width| width + 2).sum::<usize>()
    }

    fn headings(&self) -> Option<String> {
        let mut out = self.grid.sign(Mark::Same);
        for (c, heading) in self.grid.columns() {
            let text = heading_text(&heading.text, self.opts);
            let cell = (text.chars().count(), text.as_str());
            push_aligned(&mut out, cell, self.width_of(c, heading), heading.is_right);
        }
        (!self.grid.headings.is_empty()).then_some(out)
    }

    /// What was logged in this line as well, each below the first entry.
    fn more_lines(&self, n: usize) -> impl Iterator<Item = String> {
        let before = self.grid.sign(Mark::Same).chars().count();
        let left = before + self.widths[..self.log].iter().map(|w| w + 2).sum::<usize>();
        let lines = self.more[n].iter();
        lines.map(move |(_, text)| format!("{}{text}", " ".repeat(left)))
    }

    /// The cells of the line that is shown at position `n`.
    fn row(&self, n: usize, mark: Mark) -> String {
        let mut out = self.grid.sign(mark);
        for (c, heading) in self.grid.columns() {
            for c in c + 1 - heading.columns..=c {
                let (width, text) = &self.rows[n][c];
                push_aligned(&mut out, (*width, text), self.widths[c], heading.is_right);
            }
        }
        out
    }
}

fn push_aligned(out: &mut String, (width, text): (usize, &str), room: usize, is_right: bool) {
    let free = " ".repeat(room - width);
    let _ = if is_right {
        write!(out, "{free}{text}  ")
    } else {
        write!(out, "{text}{free}  ")
    };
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
        // The log can have more lines than one, see `TextCells`.
        (Shown::Nothing | Shown::Log(_), _) => (0, String::new()),
        (Shown::Same(cell), _) if cell.text == END && opts.ascii => (1, ASCII_END.to_owned()),
        (Shown::Same(cell), mark) => {
            let text = match mark {
                Mark::Same => cell.text.clone(),
                Mark::Gone => paint(&cell.text, first),
                Mark::New => paint(&cell.text, second),
            };
            (width(&cell.text), text)
        }
        // There is room for one only.
        (Shown::Way { old, new, .. }, mark) => {
            let Some(way) = new.as_ref().or(old.as_ref()) else {
                return (0, String::new());
            };
            let text = way.text(opts.ascii);
            let text = match mark {
                Mark::Gone => paint(&text, first),
                Mark::New => paint(&text, second),
                Mark::Same if old.is_some() => paint(&text, second),
                Mark::Same => text,
            };
            (way::CHARS, text)
        }
        (
            Shown::Differs {
                old,
                new,
                tolerance,
                fails,
                ..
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

/// A log entry in a cell of the terminal, and how wide it is. `row`: of the whole row.
fn log_line_text(line: &LogLine, row: Mark, opts: &TermOptions) -> (usize, String) {
    let sign = opts.sides.sign(line.mark);
    let text = match (line.mark, &line.moved) {
        (Mark::Same, Some([old, new])) => {
            let between = opts.sides.between(opts.ascii);
            format!("after {old}{between}{new}: {}", line.text)
        }
        (Mark::Same, None) => line.text.clone(),
        _ => format!("{} {}", sign.trim_end(), line.text),
    };
    let [first, second] = opts.sides.colors();
    let color = match (row, line.mark) {
        (Mark::Gone, _) | (_, Mark::Gone) => Some(first),
        (Mark::New, _) | (_, Mark::New) => Some(second),
        _ => line.moved.as_ref().map(|_| second),
    };
    let width = text.chars().count();
    match color.filter(|_| opts.color) {
        Some(code) => (width, format!("\x1b[{code}m{text}\x1b[0m")),
        None => (width, text),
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

/// Compares the cells of matched rows.
struct Compare<'a> {
    old: &'a Recording,
    new: &'a Recording,
    /// If something may be earlier or later, or at another position.
    reach: Option<Reach<'a>>,
    back: Option<Reach<'a>>,
    /// By how much, as text.
    reaches: Option<String>,
    /// The log entries of each that the other one doesn't have at this time.
    log: [HashSet<usize>; 2],
    lengths: TimeLabels,
}

impl<'a> Compare<'a> {
    fn new(a: &Side<'a>, b: &Side<'a>, log: &[LogDiff]) -> Self {
        let old = log.iter().filter_map(|entry| match entry {
            LogDiff::Missing(i) | LogDiff::Moved { expected: i, .. } => Some(*i),
            LogDiff::Extra(_) => None,
        });
        let new = log.iter().filter_map(|entry| match entry {
            LogDiff::Extra(j) | LogDiff::Moved { actual: j, .. } => Some(*j),
            LogDiff::Missing(_) => None,
        });
        let log = [old.collect(), new.collect()];
        let reach = Reach::new(a.w, b.w);
        let text = || match b.w.over() {
            Some(id) => {
                let decl = b.w.decl(id);
                let deviation = decl.tolerance.at(Tick(0));
                if let Some(percent) = deviation.percent_text() {
                    return format!("(±{percent})");
                }
                let radix = b.view.radix_of(decl);
                tolerance_text(decl, radix, deviation, &Value::Undefined)
            }
            None => format!("(±{})", b.length(b.w.time_tolerance())),
        };
        Self {
            old: a.w,
            new: b.w,
            reaches: reach.as_ref().map(|_| text()),
            back: Reach::back(a.w, b.w),
            log,
            lengths: b.lengths.clone(),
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

    /// The same for a time that no cell shows.
    fn same_length(&self, old: &Range<Tick>, new: &Range<Tick>) -> bool {
        let length = |ticks: &Range<Tick>| ticks.end.0 - ticks.start.0;
        length(old) == length(new) || self.same_time(old, new)
    }

    /// What a row shows of two cells.
    fn shown(&self, x: Option<&Cell>, y: Option<&Cell>, (view, scale): (&View, [f64; 2])) -> Shown {
        let of_way = |cell: Option<&Cell>| match cell.map(|cell| &cell.data) {
            Some(Data::Way(id, ticks)) => Some((*id, ticks.clone())),
            _ => None,
        };
        match (of_way(x), of_way(y)) {
            (None, None) => {}
            (old, new) => return self.way(old, new, scale),
        }
        let of_log = |cell: Option<&Cell>| match cell.map(|cell| &cell.data) {
            Some(Data::Log(start, entries)) => Some((*start, entries.clone())),
            _ => None,
        };
        match (of_log(x), of_log(y)) {
            (None, None) => {}
            (old, new) => {
                return log_cell(self.log(&old.unwrap_or_default(), &new.unwrap_or_default()));
            }
        }
        let fails = !self.same(x, y);
        let mut differs = fails;
        let mut tolerance = None;
        if let (Some(Data::Value(old_id, from, ..)), Some(Data::Value(new_id, to, ..))) =
            (x.map(|c| &c.data), y.map(|c| &c.data))
        {
            let (od, nd) = (self.old.decl(*old_id), self.new.decl(*new_id));
            let ticks = (*from).min(*to)..Tick((*from).max(*to).0 + 1);
            if from != to && self.agree((*old_id, *new_id), &ticks) {
                return y.map_or(Shown::Nothing, |cell| Shown::Same(cell.clone()));
            }
            let a = self.old.value_at(*old_id, *from);
            let b = self.new.value_at(*new_id, *to);
            differs |= !same_value(a, od, b, nd, Deviation::default());
            if !nd.tolerance.is_zero() && same_type(od, nd) {
                let radix = view.radix_of(nd);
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
                register: NamedBits::pair(
                    x.and_then(Cell::register).cloned(),
                    y.and_then(Cell::register).cloned(),
                ),
            };
        }
        match y {
            Some(cell) if cell.data != Data::Unknown => Shown::Same(cell.clone()),
            _ => Shown::Nothing,
        }
    }

    /// What was logged in a row, which can start later as a whole. The entries are positions in the log.
    fn log(
        &self,
        (old_start, old): &(Tick, Vec<usize>),
        (new_start, new): &(Tick, Vec<usize>),
    ) -> Vec<LogLine> {
        let (of_old, of_new) = (
            |i: usize| &self.old.log()[old[i]],
            |j: usize| &self.new.log()[new[j]],
        );
        let [gone, fresh] = &self.log;
        let after = |i: usize, j: usize| {
            [
                of_old(i).tick.0 - old_start.0,
                of_new(j).tick.0 - new_start.0,
            ]
        };
        // Of several with the same text, those at the same time in their row.
        let pairs = align(old.len(), new.len(), |i, j| {
            let [a, b] = after(i, j);
            (of_old(i).text == of_new(j).text).then_some(usize::from(a == b))
        });
        let line = |mark, text: &str| LogLine {
            mark,
            ..LogLine::same(one_line(text))
        };
        // If the logs agree, such an entry is in another row, which starts a little earlier or later there.
        let differs = !gone.is_empty() || !fresh.is_empty();
        let lines = pairs.into_iter().filter_map(|pair| match pair {
            Pair::Gone(i) => differs.then(|| line(Mark::Gone, &of_old(i).text)),
            Pair::New(j) => {
                let mark = if differs { Mark::New } else { Mark::Same };
                Some(line(mark, &of_new(j).text))
            }
            Pair::Both(i, j) => {
                let [a, b] = after(i, j);
                let differs = a != b && (gone.contains(&old[i]) || fresh.contains(&new[j]));
                let times = || [self.lengths.amount(a), self.lengths.length(b)];
                Some(LogLine {
                    moved: differs.then(times),
                    ..line(Mark::Same, &of_new(j).text)
                })
            }
        });
        lines.collect()
    }

    /// How a value changes during a row, if it does.
    fn way(
        &self,
        old: Option<(SignalId, Range<Tick>)>,
        new: Option<(SignalId, Range<Tick>)>,
        scale: [f64; 2],
    ) -> Shown {
        let moves = |w: &Recording, (id, ticks): &(SignalId, Range<Tick>)| {
            changes_in(w, *id, ticks).next().is_some()
        };
        if !old.iter().any(|old| moves(self.old, old))
            && !new.iter().any(|new| moves(self.new, new))
        {
            return Shown::Nothing;
        }
        let both = old.as_ref().zip(new.as_ref());
        let fails = both.is_some_and(|(old, new)| !self.is_same_way(old, new));
        let is_only_row = both.is_some_and(|((a, old), (b, new))| {
            let ticks = old.start.min(new.start)..old.end.max(new.end);
            old != new && self.agree((*a, *b), &ticks)
        });
        let of =
            |w: &Recording, (id, ticks): (SignalId, Range<Tick>)| Way::of(w, id, &ticks, scale);
        let (old, new) = (
            old.map(|old| of(self.old, old)),
            new.map(|new| of(self.new, new)),
        );
        let is_one = |old: &Way, new: &Way| !fails && !old.looks_different(new);
        match (old, new) {
            (Some(old), Some(new)) if is_only_row || is_one(&old, &new) => Shown::Way {
                old: None,
                new: Some(new),
                fails: false,
            },
            (old, new) => Shown::Way { old, new, fails },
        }
    }

    /// Whether the values of two rows are the same at each of their ticks. If one takes longer, this is said elsewhere.
    fn is_same_way(
        &self,
        (old_id, old): &(SignalId, Range<Tick>),
        (new_id, new): &(SignalId, Range<Tick>),
    ) -> bool {
        let length = |ticks: &Range<Tick>| ticks.end.0 - ticks.start.0;
        if length(old) != length(new) {
            return true;
        }
        let after = |w, id, ticks: &Range<Tick>| {
            let start = ticks.start.0;
            changes_in(w, id, ticks)
                .map(move |tick| tick.0 - start)
                .collect::<Vec<u64>>()
        };
        let ticks = [after(self.old, *old_id, old), after(self.new, *new_id, new)].concat();
        ticks.into_iter().all(|after| {
            let (from, to) = (Tick(old.start.0 + after), Tick(new.start.0 + after));
            self.same_values((*old_id, from), (*new_id, to))
        })
    }

    /// Whether a signal is the same at each of these ticks. Two rows that belong together can start at different ticks, if another
    /// signal has changed earlier. Then their numbers differ as well, but the signal doesn't.
    fn agree(&self, (old, new): (SignalId, SignalId), ticks: &Range<Tick>) -> bool {
        let changes = changes_in(self.old, old, ticks).chain(changes_in(self.new, new, ticks));
        let mut all = changes.chain([ticks.start]);
        all.all(|tick| self.same_values((old, tick), (new, tick)))
    }

    /// Whether the value of a signal at a tick is the same as in the new recording at another one, within the tolerances.
    fn same_values(
        &self,
        (old_id, from): (SignalId, Tick),
        (new_id, to): (SignalId, Tick),
    ) -> bool {
        let (od, nd) = (self.old.decl(old_id), self.new.decl(new_id));
        let a = self.old.value_at(old_id, from);
        let b = self.new.value_at(new_id, to);
        let tolerance = nd.tolerance.at(to);
        let near = self.reach.as_ref().zip(self.back.as_ref());
        let is_near = |(reach, back)| {
            let near = Near {
                expected: (reach, old_id),
                actual: (back, new_id),
            };
            let are_there = from < self.old.end() && to < self.new.end();
            are_there && near.allows(((from, a), od), ((to, b), nd), tolerance)
        };
        same_type(od, nd) && (same_value(a, od, b, nd, tolerance) || near.is_some_and(is_near))
    }

    /// Whether two cells show the same. Values may differ by the tolerance.
    fn same(&self, x: Option<&Cell>, y: Option<&Cell>) -> bool {
        let (x, y) = match (x, y) {
            (None, None) => return true,
            (Some(x), Some(y)) => (x, y),
            _ => return false,
        };
        match (&x.data, &y.data) {
            // Of a way, the numbers and the duration are compared.
            (Data::Start, Data::Start)
            | (Data::Unknown, _)
            | (_, Data::Unknown)
            | (Data::Way(..), Data::Way(..)) => true,
            (Data::Value(old, from, ..), Data::Value(new, to, ..)) => {
                self.same_values((*old, *from), (*new, *to))
            }
            (Data::Log(_, old), Data::Log(_, new)) => {
                let old = old.iter().map(|i| &self.old.log()[*i].text);
                old.eq(new.iter().map(|j| &self.new.log()[*j].text))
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

/// The ticks at which a signal changes, after the first of `ticks`.
fn changes_in(w: &Recording, id: SignalId, ticks: &Range<Tick>) -> impl Iterator<Item = Tick> {
    let changes = w.trace(id).changes();
    let first = changes.partition_point(|(tick, _)| *tick <= ticks.start);
    let end = ticks.end;
    (changes[first..].iter().map(|(tick, _)| *tick)).take_while(move |tick| *tick < end)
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

pub(super) fn html_text(text: &str) -> String {
    super::svg::escape(&one_line(text))
}

/// The text of a cell. If it starts with a bar, that one is drawn.
fn html_value(text: &str) -> String {
    let Some((full, rest)) = bar_of(text) else {
        return html_text(text);
    };
    format!(
        "<svg class=\"bar\" viewBox=\"0 0 {BAR} 1\" preserveAspectRatio=\"none\">\
         <rect class=\"track\" width=\"{BAR}\" height=\"1\"/>\
         <rect width=\"{full}\" height=\"1\"/></svg> {}",
        html_text(rest)
    )
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::Duration;

    use proptest::prelude::*;
    use proptest::sample::Index;

    use super::super::pictures;
    use super::super::summary::ELSEWHERE;
    use super::*;
    use crate::diff::tests::{pair, with_tolerance};
    use crate::recording::arbitrary::with_registers;
    use crate::representation::{Cut, Representation, Row, Section};
    use crate::{Edge, Recorder, Table, Timebase, diff};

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

    /// What the page of `cargo wavesnap report` gets.
    fn rows_of(grid: &Grid) -> String {
        grid.html_headings() + &grid.html_rows().concat()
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
                "@ [ms]    for [ms]  step   valve  heater",
                "     0         300  Idle   0      0",
                "   300  800 → 1000  Fill   1",
                "  1300        1000  Heat   0      1",
                "  2300         400  Drain         0 → 1",
                "  2700   700 → 500  Idle          0",
                "  3200           ■",
                // Not in the table, so it is named here.
                "also differs, not in this picture: level",
            ]
        );
        insta::assert_snapshot!("tank_diff.svg", grid.table_svg());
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
        assert_eq!(lines(4, 6).last().unwrap(), "      10           ■");
        // A test that runs for a fixed time.
        assert_eq!(
            lines(5, 5),
            [
                "       0       4 → 5  A",
                "       5       6 → 5  B",
                "      10           ■"
            ]
        );
        // All of it is later.
        assert_eq!(
            lines(5, 6),
            [
                "       0       4 → 5  A",
                "       5           6  B",
                " 10 → 11           ■"
            ]
        );
        // The end alone is another one.
        assert_eq!(
            lines(4, 8),
            [
                "       0           4  A",
                "       4       6 → 8  B",
                " 10 → 12           ■"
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
            ["       0  A", "          B", " 10 → 12  ■"]
        );
        assert_eq!(
            lines(&later, &only_start),
            [
                "       0  A",
                "          B",
                " 10 → 11  ■",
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
            [" 10 → 11         6  ■", "step: differs tick 4"]
        );
        // The last row doesn't say how long it lasts.
        let some = View::of(Times(|row| {
            row.start();
            row.duration();
        }));
        assert_eq!(lines(&longer, &some)[2], " 10 → 12           ■");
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
                "              @             for  on",
                "           0 ms  3 ticks → 3 ms  0",
                "           3 ms  8 ticks → 8 ms  1",
                "tick 11 → 11 ms               ■",
                "timebase: tick → cycle (1ms)",
            ]
        );
    }

    #[test]
    fn a_recording_as_an_image() {
        let view = view().explain("heater", "only on <below> the limit");
        insta::assert_snapshot!(
            "tank.svg",
            Grid::of_recording(&tank(8, false), &view).table_svg()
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
                "         0           1  A",
                "-        1           1  B",
                "+        1           1  C",
                "         2           1  D",
                "         3           ■",
            ]
        );
        let html = rows_of(&grid);
        assert!(html.contains("<tr class=\"gone\"><td>-</td><td class=\"n\"><del>1</del></td>"));
        assert!(html.contains("<tr class=\"fresh\"><td>+</td><td class=\"n\"><ins>1</ins></td>"));
        let colors = grid.terminal(&TermOptions::default().color(true));
        assert_eq!(
            colors.plots[1],
            "-        \x1b[31m1\x1b[0m           \x1b[31m1\x1b[0m  \x1b[31mB\x1b[0m"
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
                "@ [tick]                n  n at end  n              remark",
                "       0  1  ⣀⣀⣀⣀⠤⠤⠤⠤   3         3  ███░░░░░░░ 3",
                "       4               12        12  ██████████ 12  b",
                "       6",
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
                "dt [tick]  step                  b           a",
                "1          Idle  .....|..  Run   |<-- one ---|",
                "3          Run                   |--- two -->|",
                "0                                |<- three --|",
                "6                                +           +",
                "not shown: 1 message",
            ]
        );
        let mut more = messages.to_vec();
        more.push((6, "c", "a", "elsewhere"));
        assert_eq!(text(&sent(&more)).last().unwrap(), "not shown: 2 messages");
        // All of them have an arrow.
        assert_eq!(text(&sent(&messages[..3])).len(), 5);
        // A table says how many there are.
        let table = Grid::of_recording(&sent(&messages), &View::of(Table::of(["step"])));
        assert_eq!(table.notes, ["not shown: 4 messages"]);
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
                ["also differs, not in this picture: messages between a and c"]
            );
            let mut more = base.to_vec();
            more.push((6, "c", "a", "w"));
            assert_eq!(
                notes(after, &more),
                ["also differs, not in this picture: messages between c and a"]
            );
            more[3] = (6, "b", "a", "w");
            assert_eq!(notes(after, &more), [""; 0]);
            // Later, without an arrow.
            assert_eq!(
                notes(after, &with(1, (3, "a", "c", "y"))),
                ["also differs, not in this picture: messages between a and c"]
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
                "@ [tick]  for [tick]                                             p  step",
                "       0           2                              1.0 → 1.1 (±0.5)     0",
                "       2           2  1.0 → 1.3 (±0.5)  ⠉⠉⠉⠉⣀⣀⣀⣀               1.0     1",
                "       4           ■",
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
        let html = rows_of(&failing);
        let cell = "<td class=\"n\"><span class=\"fails\"><del>2.00</del> <ins>2.06</ins> \
                    <span class=\"muted\">(±0.05)</span></span></td>";
        assert!(html.contains(cell), "{html}");
        let svg = failing.table_svg();
        assert!(
            svg.contains(">fails</text>") && svg.contains(">(±0.05)</text>"),
            "{svg}"
        );
        // Without a tolerance, nothing else could be meant.
        let html = rows_of(&grid(2.0, false));
        assert!(html.contains("<span class=\"fails\"><del>1</del> <ins>0</ins></span>"));
        assert!(terminal(&grid(2.0, false))[1].ends_with("1 → 0"));
        let html = rows_of(&grid(2.05, true));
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
                "       0           3     1                 1.00  0",
                "       3           1     2  2.00 → 2.04 (±0.05)  1 → 0",
                "       4           ■",
                "p: differs within the tolerance (by at most 0.04)",
            ]
        );
        let ascii = TermOptions::default().ascii(true);
        let text = grid(&new, &view).terminal(&ascii).plots.join("\n");
        assert!(text.contains("2.00 -> 2.04 (+-0.05)  1 -> 0"), "{text}");
        let html = rows_of(&grid(&new, &view));
        let cell = "<del>2.00</del> <ins>2.04</ins> <span class=\"muted\">(±0.05)</span>";
        assert!(html.contains(cell), "{html}");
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
    fn html_is_escaped() {
        assert_eq!(html_text("<b>\n&"), "&lt;b&gt; &amp;");
        assert!(html_value("███░░░░░░░ <").ends_with("</svg> &lt;"));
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
        assert_eq!(bar_of("████░░░░░░ 14"), Some((4, "14")));
        for text in ["14", "█", "████░░░░░░", "███████████ 14", "░█████████ 14"]
        {
            assert_eq!(bar_of(text), None, "{text}");
        }
        let svg = grid.table_svg();
        assert!(svg.contains(">14</text>") && !svg.contains('█'), "{svg}");
        assert_eq!(svg.matches(r#"<rect class="bar""#).count(), 1, "{svg}");
        let real = Kind::Real { prec: 2 };
        assert_eq!(way::number(&real, &Value::Real(150)), Some(1.5));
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
        assert_eq!(
            whole[whole.len() - 2..],
            ["⋯ 50 more rows", "     150           ■"]
        );
        let near = terminal(&grid(&record(None), &record(Some(70)), &view));
        assert_eq!(
            near,
            [
                "@ [tick]  for [tick]   n  x",
                "⋯ 68 unchanged rows",
                "      68           1  68  0",
                "      69           1  69",
                "      70           1  70  0 → 1",
                "      71           1  71  0",
                "      72           1  72",
                "⋯ 77 unchanged rows",
                "     150           ■",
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
                "       0           1  0  0",
                "       1           1  1"
            ],
            "a single row isn't left out"
        );
    }

    /// An axis moves to a position in each step, and then stands still for a while.
    fn steps(target: f64, tolerance: f64) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let (step, done) = (rec.text("step"), rec.bool("done"));
        let position = rec.real("position", 1);
        rec.unit(position, "mm");
        rec.tolerance(position, tolerance);
        for t in 0..40_u32 {
            rec.tick(t.into());
            rec.set(step, ["start", "move", "wait", "stop"][t as usize / 10]);
            rec.set(done, t >= 20);
            rec.set(
                position,
                f64::from(t.saturating_sub(10).min(10)) * target / 10.0,
            );
        }
        rec.finish()
    }

    #[test]
    fn a_value_has_its_way_and_repeated_ones_are_empty() {
        let view = View::of(Table::of(["step", "done", "position"]));
        let (old, new) = (steps(8.0, 0.5), steps(9.0, 0.5));
        let alone = Grid::of_recording(&old, &view);
        assert_eq!(
            terminal(&alone),
            [
                "@ [tick]  for [tick]  step   done       position [mm]",
                "       0          10  start  0                    0.0",
                "      10          10  move         0.0  ⣀⣠⠤⠤⠒⠒⠒⠋  7.2",
                "      20          10  wait   1                    8.0",
                "      30          10  stop",
                "      40           ■",
            ]
        );
        let svg = alone.table_svg();
        assert_eq!(svg.matches(">1</text>").count(), 1, "{svg}");
        assert_eq!(svg.matches(r#"<path class="new""#).count(), 1, "{svg}");

        let grid = grid(&old, &new, &view);
        let rows = grid.html_rows();
        // Those of a value that moves are one below the other.
        assert!(rows[1].contains("<td class=\"n\">0.0</td><td class=\"n way\"><svg"));
        let (_, end) = rows[1].split_once("</svg>").unwrap();
        assert!(end.starts_with(
            "</td><td class=\"n\"><span class=\"fails\"><del>7.2</del> <ins>8.1</ins>"
        ));
        assert!(
            rows[1].contains("<path class=\"gone\"") && rows[1].contains("<path class=\"fresh\"")
        );
        // The page needs the value of a repeated cell, and what differs is always there.
        assert!(
            rows[3].contains("<td class=\"repeated\">1</td>") && rows[3].contains("<del>8.0</del>")
        );
        assert!(
            grid.html_headings()
                .contains("<th class=\"n\" colspan=\"3\">position [mm]</th>")
        );
    }

    /// The accepted file still has the old tolerance then. That is no reason to match no row at all.
    #[test]
    fn a_new_tolerance_changes_no_rows() {
        let record = |tolerance: u8, odd: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (count, on) = (rec.int::<u8>("count"), rec.bool("on"));
            rec.tolerance(count, tolerance);
            for t in 0..8_u8 {
                rec.tick(t.into());
                rec.set(count, t / 2);
                rec.set(on, t < 2 || odd && t == 5);
            }
            rec.finish()
        };
        let view = View::of(Table::of(["count", "on"]));
        let (old, new) = (record(0, false), record(1, true));
        for (view, name) in [
            (view.clone(), "the test"),
            (replay(&view, &old, &new), "the tool"),
        ] {
            let grid = grid(&old, &new, &view);
            let marks: Vec<Mark> = grid.lines.iter().map(|line| line.mark).collect();
            assert!(!marks.contains(&Mark::Gone), "{name}: {marks:?}");
            assert_eq!(
                marks.iter().filter(|mark| **mark == Mark::Same).count(),
                3,
                "{name}"
            );
        }
    }

    /// The view as `cargo wavesnap` has it.
    fn replay(view: &View, old: &Recording, new: &Recording) -> View {
        let file = crate::review::write(view, Some(old), new);
        let review = crate::review::read(&file, Some(old), new);
        review.expect("the same version").view
    }

    /// Both ends are the same, but not what is in between.
    #[test]
    fn a_way_can_differ_by_itself() {
        let record = |peak: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (step, x) = (rec.text("step"), rec.real("x", 0));
            rec.tolerance(x, 1.0);
            for t in 0..20 {
                rec.tick(t);
                rec.set(step, if t < 10 { "up" } else { "down" });
                rec.set(x, if t == 5 { peak } else { 0.0 });
            }
            rec.finish()
        };
        let view = View::of(Table::of(["step", "x"]));
        let way = |peak| {
            let grid = grid(&record(9.0), &record(peak), &view);
            (grid.lines[0].cells[4].clone(), grid.lines[0].differs())
        };
        assert!(matches!(
            way(5.0),
            (
                Shown::Way {
                    old: Some(_),
                    fails: true,
                    ..
                },
                true
            )
        ));
        assert!(matches!(way(8.0), (Shown::Way { fails: false, .. }, false)));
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
        assert_eq!(folds(&[], 0, &view).0.len(), 0);
        assert_eq!(folds(&[10], 1, &view).0.len(), 0);
        let named = view.clone().comparing(["a", "b"], Vec::new());
        let agree = "rows agree".to_owned();
        assert_eq!(folds(&[10], 0, &named), (vec![0..8, 13..40], agree));

        let svg = grid(&record(&[], 0), &record(&[10], 0), &view).table_svg();
        assert!(svg.contains(">⋯ 8 unchanged rows</text>"), "{svg}");
        assert_eq!(svg.matches("class=\"fold\"").count(), 2, "{svg}");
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
                    5 => row.log_entries(),
                    6 => row.marker("m", Edge::change(signal)),
                    7 => row.ruler("r", Edge::change("sig0"), Edge::change(signal)),
                    _ => row.note("remark", "x"),
                }
            }
        }
    }

    fn random() -> impl Strategy<Value = View> {
        let table = prop::collection::vec(
            prop::sample::select(vec![
                "sig0",
                "sig0.ready",
                "sig0.state",
                "grp",
                "sig2",
                "sig2.state",
                "missing",
            ]),
            0..4,
        );
        let cuts = prop::collection::vec((any::<Index>(), any::<bool>()), 0..6);
        let blocks = prop::collection::vec((0..9u8, 0..4usize), 0..6);
        prop_oneof![
            table.prop_map(|signals| View::of(Table::of(signals))),
            (cuts, blocks).prop_map(|(cuts, blocks)| View::of(Random { cuts, blocks })),
        ]
    }

    /// `state` changes one tick earlier, and its row with it. The number at the start of this row is another one then, but `level`
    /// is the same at each tick.
    #[test]
    fn a_row_that_starts_earlier() {
        let record = |ready: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (state, level) = (rec.text("state"), rec.int::<u8>("level"));
            rec.tolerance(level, 1);
            for (t, value) in (0..).zip([0, 0, 50, 90, 90]) {
                rec.tick(t);
                rec.set(state, if t < ready { "fill" } else { "ready" });
                rec.set(level, value);
            }
            rec.finish()
        };
        let (old, new) = (record(3), record(2));
        let d = diff(&old, &new);
        assert_eq!(d.signals.len(), 1);
        let opts = TermOptions::default().width(80);
        let view = View::of(Table::all());
        let text = crate::render::terminal_diff(&old, &new, &d, &view, &opts);
        insta::assert_snapshot!(text, @r"
        @ [tick]  for [tick]  state             level
               0       3 → 2  fill    0  ⣀⣀⣀⣀⣀⣀⣀⣀   0
               2       2 → 3  ready  50  ⠒⠒⠚⠉⠉⠉⠉⠉  90
               5           ■
        ");
    }

    /// Which messages are marked in a sequence diagram, if both recordings have the same ones.
    pub(crate) fn failing_messages(old: &Recording, new: &Recording, diff: &Diff) -> BTreeSet<u64> {
        let view = View::of(crate::SequenceDiagram::all());
        let grid = Grid::of_diff(old, new, diff, &view);
        let messages = grid.lines.iter().filter(|line| line.arrow.is_some());
        let marked = (0..).zip(messages).filter(|(_, line)| line.differs());
        marked.map(|(i, _)| i).collect()
    }

    /// The signals whose cells say that the test fails, and whether a whole row is only in one of the recordings.
    pub(crate) fn failing_columns(
        old: &Recording,
        new: &Recording,
        diff: &Diff,
    ) -> (HashSet<String>, bool) {
        let grid = Grid::of_diff(old, new, diff, &View::of(Table::all()));
        let fails = |cell: &Shown| {
            matches!(
                cell,
                Shown::Differs { fails: true, .. } | Shown::Way { fails: true, .. }
            )
        };
        // A way and the numbers at both of its ends have one heading.
        let of_heading = |heading: &Heading| {
            let name = heading.text.split(" [").next().unwrap();
            let long = grid.short.iter().find(|(short, _)| short == name);
            let name = long.map_or(name, |(_, long)| long).to_owned();
            std::iter::repeat_n(name, heading.columns)
        };
        let names: Vec<String> = grid.headings.iter().flat_map(of_heading).collect();
        let mut failing = HashSet::new();
        for cells in grid.lines.iter().map(|line| &line.cells) {
            let of_row = names.iter().zip(cells).filter(|(_, cell)| fails(cell));
            failing.extend(of_row.map(|(name, _)| name.clone()));
        }
        let has_own_row = grid.lines.iter().any(|line| line.mark != Mark::Same);
        (failing, has_own_row)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1024))]

        /// Whatever a representation does, no difference goes unnoticed: each signal that differs has
        /// a line below the table, or the table shows all of it and marks something.
        #[test]
        fn no_difference_is_hidden((old, new) in pair(), view in random()) {
            let (old, new) = (with_registers(&old), with_registers(&new));
            // What the parts of a register tell is checked there.
            let d = diff(&old, &new);
            let d = &*pictures::own(&old, &new, &d, &view);
            let grid = Grid::of_diff(&old, &new, d, &view);
            let marked = grid.lines.iter().any(Line::differs);
            for signal in &d.signals {
                let start = format!("{}: ", signal.path);
                let mut lines = grid.notes.iter().filter_map(|n| n.strip_prefix(ELSEWHERE));
                let is_elsewhere = lines.any(|names| names.split(", ").any(|n| n == signal.path.as_str()));
                let named = is_elsewhere || grid.notes.iter().any(|n| n.starts_with(&start));
                let heading = |h: &Heading| h.text.split(' ').next() == Some(signal.path.as_str());
                prop_assert!(named || (marked && grid.headings.iter().any(heading)), "{}", signal.path);
            }
            if !d.is_empty() {
                prop_assert!(marked || !grid.notes.is_empty());
            }
            // An entry that is missing or new is marked in its row, or the log is named below. If its row has such an entry in
            // both recordings, it is only later there.
            let is_marked = |text: &str, mark: Mark| {
                let text = one_line(text);
                grid.lines.iter().any(|line| {
                    let in_row = line.log.as_deref() == Some(&*text) && line.mark == mark;
                    let has = |cell: &Shown| matches!(cell, Shown::Log(lines) if lines.iter().any(|entry| {
                        entry.text == text && (entry.mark == mark || line.mark == mark)
                    }));
                    in_row || line.cells.iter().any(has)
                })
            };
            let is_there = |text: &str| {
                let text = one_line(text);
                let has = |cell: &Shown| matches!(cell, Shown::Log(lines) if lines.iter().any(|entry| entry.text == text));
                grid.lines.iter().flat_map(|line| &line.cells).any(has)
            };
            for entry in &d.log {
                let is_shown = match entry {
                    LogDiff::Missing(i) => {
                        let text = &old.log()[*i].text;
                        is_marked(text, Mark::Gone) || marked && is_there(text)
                    }
                    LogDiff::Extra(j) => {
                        let text = &new.log()[*j].text;
                        is_marked(text, Mark::New) || marked && is_there(text)
                    }
                    LogDiff::Moved { .. } => marked,
                };
                prop_assert!(is_shown || grid.has_log_elsewhere, "{entry:?}");
            }
            if d.end.is_some() {
                let named = grid.notes.iter().any(|n| n.starts_with("end: "));
                prop_assert!(marked || named, "the end");
            }
        }

        /// If the logs agree within the tolerance, no entry is marked, also if it is in another row then.
        #[test]
        fn a_log_that_agrees_has_no_marks((old, new) in pair(), ticks in 1_u64..6, view in random()) {
            let mut new = with_tolerance(&new, ticks, Deviation::of_units(40));
            if !diff(&old, &new).is_empty() {
                // Few pairs agree, so this one is the same but for its tolerance.
                new = with_tolerance(&old, ticks, Deviation::of_units(40));
            }
            let d = diff(&old, &new);
            prop_assert!(d.is_empty());
            let grid = Grid::of_diff(&old, &new, &d, &view);
            let differs = |cell: &Shown| matches!(cell, Shown::Log(lines) if lines.iter().any(LogLine::differs));
            prop_assert!(!grid.lines.iter().flat_map(|line| &line.cells).any(differs));
            prop_assert!(!grid.has_log_elsewhere);
        }

        /// The same recording has no marks, and every value is shown or its signal is named.
        #[test]
        fn a_picture_names_its_gaps((w, _) in pair(), view in random()) {
            let same = grid(&w, &w, &view);
            prop_assert!(!same.lines.iter().any(Line::differs));
            prop_assert_eq!(&same.notes, &Vec::<String>::new());
            prop_assert!(!same.beside.iter().any(Beside::differs));
            let grid = Grid::of_recording(&w, &view);
            for decl in w.signals() {
                let path = decl.path.as_str();
                let heading = |h: &Heading| h.text.split(' ').next() == Some(path);
                let named = |n: &String| {
                    n.split([' ', ',', ':']).any(|word| word == path)
                };
                prop_assert!(grid.headings.iter().any(heading) || grid.notes.iter().any(named), "{path}");
            }
        }

        /// All outputs can be written, and HTML tags are closed.
        #[test]
        fn renders_anything((old, new) in pair(), view in random(), color in any::<bool>()) {
            let (old, new) = (with_registers(&old), with_registers(&new));
            let grid = grid(&old, &new, &view);
            for fold in grid.folds() {
                prop_assert!(fold.len() >= LEAST_FOLDED);
                let lines = &grid.lines[fold];
                prop_assert!(!lines.iter().any(|line| line.differs() || line.is_end));
            }
            let html = rows_of(&grid);
            for tag in ["tr", "td", "del", "ins", "p"] {
                let open = html.matches(&format!("<{tag}>")).count() + html.matches(&format!("<{tag} ")).count();
                prop_assert_eq!(open, html.matches(&format!("</{tag}>")).count(), "{}", tag);
            }
            let _ = grid.terminal(&TermOptions::default().color(color)).to_string();
            // Every text of a cell is there, and inside of the image.
            for svg in [&grid, &Grid::of_recording(&new, &view)].map(Grid::table_svg) {
            prop_assert!(!svg.contains("NaN"), "{svg}");
            let (_, width) = svg.split_once("width=\"").unwrap();
            let width: f64 = width.split('"').next().unwrap().parse().unwrap();
            for element in svg.split("<text").skip(1) {
                let (_, x) = element.split_once(" x=\"").unwrap();
                let x: f64 = x.split('"').next().unwrap().parse().unwrap();
                let (_, text) = element.split_once('>').unwrap();
                let (text, _) = text.split_once('<').unwrap();
                // `&lt;` and `&quot;` are one character.
                let parts = text.split('&').enumerate();
                let count: usize = parts.map(|(i, part)| {
                    let escaped = part.split_once(';').filter(|_| i > 0);
                    escaped.map_or(part.chars().count(), |(_, rest)| 1 + rest.chars().count())
                }).sum();
                let count = f64::from(u32::try_from(count).unwrap());
                prop_assert!(x >= 0.0 && x + count * 7.2 <= width + 1.0, "{text} at {x} of {width}");
            }
            }
        }
    }
}
