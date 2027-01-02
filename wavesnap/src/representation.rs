//! Your own way to draw a recording. You implement [`Representation`], and its page explains how.
//!
//! [`Plot`](crate::Plot), [`XyPlot`](crate::XyPlot), [`Table`](crate::Table) and
//! [`SequenceDiagram`](crate::SequenceDiagram) use nothing else.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::ops::Range;

use crate::annotation::{Annotation, AnnotationKind, Edge, bit_mask, check_unit, resolve};
use crate::recording::{LogEntry, Message, Recording};
use crate::render::value_text;
use crate::signal::{Kind, SignalId};
use crate::time::Tick;
use crate::value::Value;
use crate::view::{Interpolation, Look, Radix, Scale, check_range, one_line, valid_range};
use crate::xy::Symbol;
use crate::xy::turn_of;

/// How a recording is shown. [`Plot`](crate::Plot), [`XyPlot`](crate::XyPlot), [`Table`](crate::Table) and
/// [`SequenceDiagram`](crate::SequenceDiagram) are representations, and you can write your own if none of them fits.
///
/// You answer two questions: where does a new row start, and what does it show? This table has a row for each step, and shows
/// the level as a bar:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__representation.svg"))]
///
/// ```
/// use wavesnap::representation::{Cut, Representation, Row, Section};
/// use wavesnap::{Recorder, Recording, Timebase, View, assert_snapshot};
///
/// #[derive(Debug)]
/// struct Steps;
///
/// impl Representation for Steps {
///     fn sections(&self, recording: &Recording) -> Vec<Cut> {
///         recording.cuts_at_changes(["step"])
///     }
///
///     fn draw(&self, _: &Section, row: &mut Row) {
///         row.value("step");
///         row.duration();
///         row.bar("level", 0.0, 100.0);
///     }
/// }
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let step = rec.enumeration("step", ["Idle", "Fill", "Drain"]);
/// let level = rec.int::<u8>("level");
/// for t in 0..30 {
///     rec.tick(t);
///     rec.set(step, if t < 5 { "Idle" } else if t < 20 { "Fill" } else { "Drain" });
///     rec.set(level, match t as u8 {
///         t @ 5..20 => 5 * (t - 4),
///         t @ 20.. => 75 - 3 * (t - 19),
///         _ => 0,
///     });
/// }
/// assert_snapshot("representation", &rec.finish(), &View::of(Steps));
/// ```
///
/// You only name the signals. wavesnap reads and writes their values, marks the differences, and says what isn't shown. So
/// your representation can't show a wrong value, and it can't hide a difference.
///
/// When a test fails, wavesnap also draws the accepted recording with your representation. It may be older and lack some of
/// the signals, so don't rely on them if you look at the data yourself.
///
/// This trait may still change before version 1.0.
pub trait Representation: fmt::Debug + Send + Sync {
    /// Whether it is a table or a drawing. By default, it is a table. Always return the same.
    fn output(&self) -> Output {
        Output::Table
    }

    /// Where a new row starts. A row goes on until the next one starts, and the first one always starts at tick 0. By
    /// default, there is only one row for the whole recording.
    ///
    /// [`Recording::cuts_at_changes`] and [`Recording::cuts_at_messages`] are often all you need.
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        let _ = recording;
        Vec::new()
    }

    /// What a row shows. Call the methods of `row` in the order of the columns.
    fn draw(&self, section: &Section, row: &mut Row);

    /// Checks the options of your representation, if it has any. wavesnap already checks that all signals exist.
    ///
    /// # Errors
    /// If something doesn't fit, return a text that says what. The test panics with it.
    fn check(&self, recording: &Recording) -> Result<(), String> {
        let _ = recording;
        Ok(())
    }
}

/// What a [`Representation`] makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Output {
    /// A table. Its cells are times ([`start`](Row::start), [`after`](Row::after), [`duration`](Row::duration)), values
    /// ([`value`](Row::value), [`last`](Row::last), [`bar`](Row::bar)) and your own texts ([`note`](Row::note)).
    Table,
    /// An image. It shows one of these:
    ///
    /// - Curves, with [`curve`](Row::curve), [`marker`](Row::marker) and [`ruler`](Row::ruler). They always show the whole
    ///   recording, so you don't need more than one row. Above them, [`xy`](Row::xy) draws one signal over another, and
    ///   [`xy_points`](Row::xy_points) single points.
    /// - Messages, with [`arrow`](Row::arrow) and [`span`](Row::span). The cells of a table can be next to them, such as the
    ///   step in which a message is sent, and so can markers and rulers. With very many messages, you see all this in the
    ///   sequence diagrams below the overview.
    Drawing,
}

/// Says that a new [`Section`] starts here.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cut {
    tick: Tick,
    key: Box<str>,
}

impl Cut {
    /// A new section at `tick`. When two recordings are compared, wavesnap uses the `key` to find the rows that belong
    /// together. Choose something that stays the same, such as the name of a step. Several sections can have the same key.
    #[must_use]
    pub fn new(tick: Tick, key: impl Into<Box<str>>) -> Self {
        Self {
            tick,
            key: key.into(),
        }
    }

    pub(crate) fn tick(&self) -> Tick {
        self.tick
    }
}

impl Recording {
    /// A new section whenever one of these signals changes. The name of a group stands for all signals in it. The key is the
    /// value of the first signal that has no [tolerance](crate::Recorder::tolerance).
    ///
    /// ```
    /// use wavesnap::representation::Cut;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let step = rec.enumeration("step", ["Idle", "Fill"]);
    /// let valve = rec.bool("valve");
    /// rec.set(step, "Idle");
    /// rec.set(valve, false);
    /// rec.tick(3);
    /// rec.set(step, "Fill");
    /// rec.tick(5);
    /// rec.set(valve, true);
    /// assert_eq!(rec.finish().cuts_at_changes(["step", "valve"]), [
    ///     Cut::new(Tick(0), "Idle"),
    ///     Cut::new(Tick(3), "Fill"),
    ///     Cut::new(Tick(5), "Fill"),
    /// ]);
    /// ```
    #[must_use]
    pub fn cuts_at_changes<S: AsRef<str>>(&self, signals: impl IntoIterator<Item = S>) -> Vec<Cut> {
        let ids: Vec<SignalId> = (self.expand(signals).iter())
            .filter_map(|path| self.lookup(path))
            .collect();
        let mut ticks: Vec<Tick> = ids
            .iter()
            .flat_map(|id| self.trace(*id).changes().iter().map(|(t, _)| *t))
            .chain([Tick(0)])
            .collect();
        ticks.sort_unstable();
        ticks.dedup();
        let key = |tick| {
            let mut exact = ids.iter().filter(|id| self.decl(**id).tolerance.is_zero());
            exact.next().map_or_else(String::new, |id| {
                value_text(self.decl(*id), Radix::Dec, self.value_at(*id, tick))
            })
        };
        ticks.into_iter().map(|t| Cut::new(t, key(t))).collect()
    }

    /// A new section at each tick with messages, so that you can show signals next to them. The key is the name of the first
    /// message. This sequence diagram also shows the step in which each message is sent:
    ///
    /// ```
    /// use wavesnap::representation::{Cut, Output, Representation, Row, Section};
    /// use wavesnap::Recording;
    ///
    /// /// The step in which each message is sent.
    /// #[derive(Debug)]
    /// struct WithStep;
    ///
    /// impl Representation for WithStep {
    ///     fn output(&self) -> Output {
    ///         Output::Drawing
    ///     }
    ///     fn sections(&self, recording: &Recording) -> Vec<Cut> {
    ///         recording.cuts_at_messages()
    ///     }
    ///     fn draw(&self, section: &Section, row: &mut Row) {
    ///         for (i, _) in section.messages() {
    ///             row.after();
    ///             row.value("step");
    ///             row.arrow(i);
    ///         }
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn cuts_at_messages(&self) -> Vec<Cut> {
        let mut cuts: Vec<Cut> = (self.messages().iter())
            .map(|m| Cut::new(m.tick, m.name.clone()))
            .collect();
        cuts.dedup_by_key(|cut| cut.tick);
        cuts
    }

    /// Replaces the names of groups by the signals in them. A name that is neither a signal nor a group stays as it is.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.bool("pump.on");
    /// rec.int::<u8>("pump.level");
    /// rec.bool("alarm");
    /// assert_eq!(rec.finish().expand(["alarm", "pump"]), ["alarm", "pump.on", "pump.level"]);
    /// ```
    #[must_use]
    pub fn expand<S: AsRef<str>>(&self, names: impl IntoIterator<Item = S>) -> Vec<String> {
        let mut paths = Vec::new();
        let mut known = HashSet::new();
        for name in names {
            let name = name.as_ref();
            let mut found = (self.signals().iter())
                .map(|d| d.path.as_str())
                .filter(|path| selects(name, path))
                .peekable();
            if found.peek().is_none() && known.insert(name.to_owned()) {
                paths.push(name.to_owned());
            }
            for path in found {
                if known.insert(path.to_owned()) {
                    paths.push(path.to_owned());
                }
            }
        }
        paths
    }
}

/// Whether `name` is `path` or one of its groups.
pub(crate) fn selects(name: &str, path: &str) -> bool {
    path.strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The part of a recording that a row shows, from one [`Cut`] to the next.
#[derive(Debug)]
pub struct Section<'a> {
    recording: &'a Recording,
    ticks: Range<Tick>,
    key: Box<str>,
}

impl<'a> Section<'a> {
    /// The whole recording.
    #[must_use]
    pub fn recording(&self) -> &'a Recording {
        self.recording
    }

    /// The first tick.
    #[must_use]
    pub fn start(&self) -> Tick {
        self.ticks.start
    }

    /// The tick after the last one.
    #[must_use]
    pub fn end(&self) -> Tick {
        self.ticks.end
    }

    /// The value of a signal at the start of the row, to decide what the row shows or to write a [`note`](Row::note). `None` if it
    /// has none, or if the recording doesn't have the signal: an older one may not.
    ///
    /// ```
    /// use wavesnap::representation::{Cut, Representation, Row, Section};
    /// use wavesnap::{Radix, Recorder, Recording, Timebase, View, assert_snapshot};
    ///
    /// /// The state of a drive, as its statusword says.
    /// #[derive(Debug)]
    /// struct States;
    ///
    /// impl Representation for States {
    ///     fn sections(&self, recording: &Recording) -> Vec<Cut> {
    ///         recording.cuts_at_changes(["statusword"])
    ///     }
    ///
    ///     fn draw(&self, section: &Section, row: &mut Row) {
    ///         row.start();
    ///         row.value("statusword");
    ///         let state = match section.int("statusword").map(|word| word & 0x6F) {
    ///             Some(0x21) => "ready to switch on",
    ///             Some(0x27) => "operation enabled",
    ///             _ => "",
    ///         };
    ///         row.note("state", state);
    ///     }
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let word = rec.int::<u16>("statusword");
    /// for (t, value) in (0..).zip([0x0250, 0x0231, 0x0237]) {
    ///     rec.tick(t);
    ///     rec.set(word, value);
    /// }
    /// let view = View::of(States).radix("statusword", Radix::Hex);
    /// assert_snapshot("section", &rec.finish(), &view);
    /// ```
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__section.svg"))]
    #[must_use]
    pub fn value(&self, signal: &str) -> Option<&'a Value> {
        let id = self.recording.lookup(signal)?;
        let value = self.recording.value_at(id, self.ticks.start);
        (!value.is_undefined()).then_some(value)
    }

    /// The same for a bool. `None` if it is something else.
    #[must_use]
    pub fn bool(&self, signal: &str) -> Option<bool> {
        match self.value(signal)? {
            Value::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// The same for a whole number. `None` if it is something else.
    #[must_use]
    pub fn int(&self, signal: &str) -> Option<i128> {
        match self.value(signal)? {
            Value::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// The same for a number, also for a whole one. `None` if it is something else.
    #[must_use]
    pub fn real(&self, signal: &str) -> Option<f64> {
        let value = self.value(signal)?;
        let kind = &self.recording.decl(self.recording.lookup(signal)?).kind;
        #[allow(clippy::cast_precision_loss, reason = "a picture doesn't need more")]
        match (value, kind) {
            (Value::Int(value), _) => Some(*value as f64),
            (Value::Real(units), Kind::Real { prec }) => {
                Some(*units as f64 / 10_f64.powi((*prec).into()))
            }
            _ => None,
        }
    }

    /// The same for a text or the name of a state. `None` if it is something else.
    #[must_use]
    pub fn text(&self, signal: &str) -> Option<&'a str> {
        let value = self.value(signal)?;
        let kind = &self.recording.decl(self.recording.lookup(signal)?).kind;
        match (value, kind) {
            (Value::Text(text), _) => Some(text),
            (Value::Enum(i), Kind::Enum { variants }) => Some(&variants[*i as usize]),
            _ => None,
        }
    }

    /// The messages in this section, with their positions in [`Recording::messages`].
    pub fn messages(&self) -> impl Iterator<Item = (usize, &'a Message)> {
        let ticks = self.ticks.clone();
        (self.recording.messages().iter().enumerate()).filter(move |(_, m)| ticks.contains(&m.tick))
    }

    /// The log entries in this section, with their positions in [`Recording::log`].
    pub fn log(&self) -> impl Iterator<Item = (usize, &'a LogEntry)> {
        let ticks = self.ticks.clone();
        (self.recording.log().iter().enumerate()).filter(move |(_, e)| ticks.contains(&e.tick))
    }

    /// The key of its [`Cut`]. It is empty if there is no cut at tick 0.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// A row of a table, or a part of a drawing. In [`Representation::draw`], you say what it shows by calling these methods.
///
/// The test panics if you name a signal that isn't recorded.
#[derive(Debug, Default)]
pub struct Row {
    blocks: Vec<Block>,
}

impl Row {
    /// A column `@` with the time at which the row starts.
    ///
    /// A table with any column for times also gets a last row for the end of the recording.
    pub fn start(&mut self) {
        self.blocks.push(Block::Start);
    }

    /// A column `Δ` with the time since the previous row has started, or for the first one, since the recording has.
    pub fn after(&mut self) {
        self.blocks.push(Block::After);
    }

    /// A column `for` with the time that the row lasts.
    pub fn duration(&mut self) {
        self.blocks.push(Block::Duration);
    }

    /// A column with the value of a signal. If it changes during the row, you see the value at the start, a small curve, and the
    /// value at the end.
    pub fn value(&mut self, signal: &str) {
        self.blocks.push(Block::Value(signal.into()));
    }

    /// A column with only the value that a signal has at the end of the row, and `at end` in the heading. It suits rows that
    /// stand for a cycle, and counters.
    pub fn last(&mut self, signal: &str) {
        self.blocks.push(Block::Last(signal.into()));
    }

    /// Like [`last`](Self::last), but with a bar next to the number. It is empty at `low` and full at `high`.
    pub fn bar(&mut self, signal: &str, low: f64, high: f64) {
        self.blocks.push(Block::Bar {
            signal: signal.into(),
            low,
            high,
        });
    }

    /// A column `name` with a text of your own. It is in italics, so that nobody takes it for a recorded value.
    ///
    /// # Panics
    /// If `name` or `text` contains a line break or other control character.
    #[track_caller]
    pub fn note(&mut self, name: &str, text: &str) {
        self.blocks.push(Block::Note {
            name: one_line("note", name),
            text: one_line("note", text),
        });
    }

    /// The plot of a signal. You can add options to it, as in a [`Plot`](crate::Plot):
    ///
    /// ```
    /// # use wavesnap::representation::Row;
    /// # let row = &mut Row::default();
    /// row.curve("tank.level").reference("tank.limit");
    /// ```
    pub fn curve(&mut self, signal: &str) -> Curve<'_> {
        self.blocks.push(Block::Curve(CurveBlock {
            signal: signal.into(),
            look: Look::default(),
            has_difference: false,
            references: Vec::new(),
            levels: Vec::new(),
            bits: Vec::new(),
            shares_with: None,
        }));
        match self.blocks.last_mut() {
            Some(Block::Curve(block)) => Curve { block },
            _ => unreachable!("just added"),
        }
    }

    /// An arrow for the message at this position in [`Recording::messages`]. You get the position from
    /// [`Section::messages`].
    ///
    /// Next to curves, the arrow goes from one of them to another: those of the signals with the names of the sender and the
    /// receiver. So there has to be a curve for the receiver. Without one for the sender, the arrow is short.
    ///
    /// If the message takes time, the arrow goes to the time or to the row of its arrival. wavesnap adds this row itself.
    pub fn arrow(&mut self, message: usize) {
        self.blocks.push(Block::Arrow(message));
    }

    /// A text of your own below the [arrow](Self::arrow) of this message. It isn't compared.
    ///
    /// # Panics
    /// If `text` contains a line break or other control character.
    #[track_caller]
    pub fn explain(&mut self, message: usize, text: &str) {
        self.blocks
            .push(Block::Explanation(message, one_line("explanation", text)));
    }

    /// A bracket with the time from one message to another, as in [`SequenceDiagram::ruler`](crate::SequenceDiagram::ruler). Both need an
    /// [arrow](Self::arrow). Without the second message, the bracket goes on to the end of the recording.
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[track_caller]
    pub fn span(&mut self, label: &str, from: usize, to: Option<usize>) {
        let label = one_line("label", label);
        self.blocks.push(Block::Span(label, Some((from, to))));
    }

    /// The first message of a [`span`](Self::span) doesn't occur.
    #[track_caller]
    pub(crate) fn no_span(&mut self, label: &str) {
        self.blocks
            .push(Block::Span(one_line("label", label), None));
    }

    /// The log entry at this position in [`Recording::log`], across the whole sequence diagram. You get the position from
    /// [`Section::log`]. Arrows and log entries appear in the order in which you add them.
    pub fn log(&mut self, entry: usize) {
        self.blocks.push(Block::Log(entry));
    }

    /// A column `log` with all log entries during the row. It is only for tables; a sequence diagram has a line for each
    /// [`log`](Self::log) entry.
    pub fn log_entries(&mut self) {
        self.blocks.push(Block::LogEntries);
    }

    /// The order of the participants in a sequence diagram, from left to right. Those that you don't name come last.
    pub fn participants<S: AsRef<str>>(&mut self, names: impl IntoIterator<Item = S>) {
        let names = names.into_iter().map(|n| n.as_ref().into()).collect();
        self.blocks.push(Block::Participants(names));
    }

    /// One signal over another, as in [`XyPlot`](crate::XyPlot). Both have to be numbers. With the options of [`Xy`], more paths and
    /// points are in the same plot; calling `xy` again makes another plot, next to it if there is room. It stands above all
    /// curves, and also has all [markers](Self::marker) and [rulers](Self::ruler).
    pub fn xy(&mut self, x: &str, y: &str) -> Xy<'_> {
        self.plane(Line::new(x, y, Form::Path))
    }

    /// The same with a symbol in each place instead of a line, as in [`XyPlot::points_of`](crate::XyPlot::points_of).
    pub fn xy_points(&mut self, x: &str, y: &str, symbol: Symbol) -> Xy<'_> {
        self.plane(Line::new(x, y, Form::Points(symbol)))
    }

    /// The same around a center, as in [`XyPlot::polar`](crate::XyPlot::polar).
    pub fn polar(&mut self, angle: &str, radius: &str) -> Xy<'_> {
        let xy = self.plane(Line::new(angle, radius, Form::Path));
        xy.block.is_polar = true;
        xy
    }

    fn plane(&mut self, first: Line) -> Xy<'_> {
        self.blocks.push(Block::Xy(XyBlock {
            lines: vec![first],
            ranges: [None; 2],
            window: None,
            is_polar: false,
        }));
        match self.blocks.last_mut() {
            Some(Block::Xy(block)) => Xy { block },
            _ => unreachable!("just pushed"),
        }
    }

    /// A marker next to curves, as in [`Plot::marker`](crate::Plot::marker), or next to the rows of a table, as in
    /// [`Table::marker`](crate::Table::marker). Next to messages, it is a line between two of them if it happens there. One row is
    /// enough to name it, as it belongs to the whole picture.
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[track_caller]
    pub fn marker(&mut self, label: &str, at: Edge) {
        self.annotate(label, AnnotationKind::Marker(at));
    }

    /// A ruler next to curves, as in [`Plot::ruler`](crate::Plot::ruler), or next to the rows of a table, as in
    /// [`Table::ruler`](crate::Table::ruler). Next to messages, it can start and end between two of them, other than a
    /// [`span`](Self::span). One row is enough to name it, as it belongs to the whole picture.
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[track_caller]
    pub fn ruler(&mut self, label: &str, from: Edge, to: Edge) {
        self.annotate(label, AnnotationKind::Ruler(from, to));
    }

    /// A [`ruler`](Self::ruler) that counts in the time that `signal` says, as in [`Plot::ruler_in`](crate::Plot::ruler_in).
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[track_caller]
    pub fn ruler_in(&mut self, signal: &str, label: &str, from: Edge, to: Edge) {
        let ruler = Annotation::new(one_line("label", label), AnnotationKind::Ruler(from, to));
        self.blocks.push(Block::Annotation(ruler.in_unit(signal)));
    }

    pub(crate) fn annotations(&mut self, all: &[Annotation]) {
        let blocks = all.iter().cloned().map(Block::Annotation);
        self.blocks.extend(blocks);
    }

    #[track_caller]
    fn annotate(&mut self, label: &str, kind: AnnotationKind) {
        let label = one_line("label", label);
        self.blocks
            .push(Block::Annotation(Annotation::new(label, kind)));
    }
}

/// The options of a path, see [`Row::xy`].
#[derive(Debug)]
pub struct Xy<'a> {
    block: &'a mut XyBlock,
}

#[allow(
    clippy::return_self_not_must_use,
    clippy::must_use_candidate,
    reason = "the options are set in the row"
)]
impl Xy<'_> {
    /// Another path in the same plot, as in [`XyPlot::path`](crate::XyPlot::path).
    pub fn path(self, x: &str, y: &str) -> Self {
        self.line(x, y, Form::Path)
    }

    /// Single points in the same plot, as in [`XyPlot::points`](crate::XyPlot::points).
    pub fn points(self, x: &str, y: &str, symbol: Symbol) -> Self {
        self.line(x, y, Form::Points(symbol))
    }

    /// A thin line to compare the others with, as in [`XyPlot::reference`](crate::XyPlot::reference).
    pub fn reference(self, x: &str, y: &str) -> Self {
        self.line(x, y, Form::Reference)
    }

    fn line(self, x: &str, y: &str, form: Form) -> Self {
        self.block.lines.push(Line::new(x, y, form));
        self
    }

    /// Shows only this part, as in [`XyPlot::window`](crate::XyPlot::window).
    ///
    /// # Panics
    /// If the first number of an axis isn't smaller than the second one.
    #[track_caller]
    pub fn window(self, x: [f64; 2], y: [f64; 2]) -> Self {
        self.block.window = Some([x, y].map(|[low, high]| valid_range(low, high)));
        self
    }

    /// From where to where the x-axis goes, as in [`XyPlot::range_x`](crate::XyPlot::range_x).
    ///
    /// # Panics
    /// If `low` isn't smaller than `high`.
    #[track_caller]
    pub fn range_x(self, low: f64, high: f64) -> Self {
        self.block.ranges[0] = Some(valid_range(low, high));
        self
    }

    /// From where to where the y-axis goes, as in [`XyPlot::range_y`](crate::XyPlot::range_y).
    ///
    /// # Panics
    /// If `low` isn't smaller than `high`.
    #[track_caller]
    pub fn range_y(self, low: f64, high: f64) -> Self {
        self.block.ranges[1] = Some(valid_range(low, high));
        self
    }
}

/// The options of a plot, see [`Row::curve`].
#[derive(Debug)]
pub struct Curve<'a> {
    block: &'a mut CurveBlock,
}

#[allow(
    clippy::return_self_not_must_use,
    clippy::must_use_candidate,
    reason = "the options are set in the row"
)]
impl Curve<'_> {
    /// How the values are spread over the y-axis, as in [`Plot::scale`](crate::Plot::scale).
    pub fn scale(self, scale: Scale) -> Self {
        self.block.look.scale = scale;
        self
    }

    /// From where to where the y-axis goes, as in [`Plot::range`](crate::Plot::range).
    ///
    /// # Panics
    /// If `low` isn't smaller than `high`.
    #[track_caller]
    pub fn range(self, low: f64, high: f64) -> Self {
        self.block.look.range = Some(valid_range(low, high));
        self
    }

    /// How the values are connected, as in [`Plot::interpolation`](crate::Plot::interpolation).
    pub fn interpolation(self, interpolation: Interpolation) -> Self {
        self.block.look.interpolation = Some(interpolation);
        self
    }

    /// Draws the difference between two recordings in a plot of its own, as in [`Plot::difference`](crate::Plot::difference).
    pub fn difference(self) -> Self {
        self.block.has_difference = true;
        self
    }

    /// Draws states as heights, from the lowest to the highest one, as in [`Plot::levels`](crate::Plot::levels).
    ///
    /// # Panics
    /// If there are fewer than 2 or more than 5 states, or one of them twice.
    #[track_caller]
    pub fn levels<S: AsRef<str>>(self, states: impl IntoIterator<Item = S>) -> Self {
        self.block.levels = valid_levels(states);
        self
    }

    /// Draws these bits of a register below it, each with a name, as in [`Plot::bits`](crate::Plot::bits).
    ///
    /// # Panics
    /// If there are no bits, one of them is greater than 63, or one is there twice.
    #[track_caller]
    pub fn bits<S: AsRef<str>>(self, bits: impl IntoIterator<Item = (u32, S)>) -> Self {
        self.block.bits = valid_bits(bits);
        self
    }

    /// Draws another signal in the same plot to compare it with, as in [`Plot::reference`](crate::Plot::reference).
    pub fn reference(self, signal: &str) -> Self {
        self.block.references.push(signal.into());
        self
    }

    /// Draws it on the same axis as the curve of `signal`, as in [`Plot::together`](crate::Plot::together). Further curves name the same
    /// `signal`:
    ///
    /// ```
    /// # use wavesnap::representation::Row;
    /// # let row = &mut Row::default();
    /// row.curve("i.u");
    /// row.curve("i.v").together_with("i.u");
    /// row.curve("i.w").together_with("i.u");
    /// ```
    pub fn together_with(self, signal: &str) -> Self {
        self.block.shares_with = Some(signal.into());
        self
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Block {
    Start,
    After,
    Duration,
    Value(Box<str>),
    Last(Box<str>),
    Bar {
        signal: Box<str>,
        low: f64,
        high: f64,
    },
    Note {
        name: Box<str>,
        text: Box<str>,
    },
    Curve(CurveBlock),
    Xy(XyBlock),
    Annotation(Annotation),
    Arrow(usize),
    Log(usize),
    LogEntries,
    Explanation(usize, Box<str>),
    /// From one message to another one, or to the end. `None`: there is no such message.
    Span(Box<str>, Option<(usize, Option<usize>)>),
    Participants(Vec<Box<str>>),
}

/// What a block can be combined with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// A text, or next to arrows.
    Cell,
    Curves,
    Arrows,
}

impl Block {
    /// What it is called, and where it belongs.
    fn describe(&self) -> (&'static str, Place) {
        match self {
            Block::Start => ("start", Place::Cell),
            Block::After => ("after", Place::Cell),
            Block::Duration => ("duration", Place::Cell),
            Block::Value(_) => ("value", Place::Cell),
            Block::Last(_) => ("last", Place::Cell),
            Block::Bar { .. } => ("bar", Place::Cell),
            Block::Note { .. } => ("note", Place::Cell),
            Block::LogEntries => ("log_entries", Place::Cell),
            Block::Curve(_) => ("curve", Place::Curves),
            Block::Xy(_) => ("path", Place::Curves),
            Block::Annotation(a) => match a.kind {
                AnnotationKind::Marker(_) => ("marker", Place::Curves),
                AnnotationKind::Ruler(..) => ("ruler", Place::Curves),
            },
            Block::Arrow(_) => ("arrow", Place::Arrows),
            Block::Log(_) => ("log entry", Place::Arrows),
            Block::Explanation(..) => ("explanation", Place::Arrows),
            Block::Span(..) => ("span", Place::Arrows),
            Block::Participants(_) => ("list of participants", Place::Arrows),
        }
    }

    /// Whether it needs an axis of the time, which a diagram of messages doesn't have.
    pub(crate) fn is_curve(&self) -> bool {
        matches!(self, Block::Curve(_) | Block::Xy(_))
    }

    /// Whether it makes a drawing a diagram of messages. Markers and rulers fit both.
    pub(crate) fn is_diagram(&self) -> bool {
        !self.is_curve() && !matches!(self, Block::Annotation(_))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CurveBlock {
    pub(crate) signal: Box<str>,
    /// Without the radix, which belongs to the view.
    pub(crate) look: Look,
    /// Whether the difference between two recordings is drawn as well.
    pub(crate) has_difference: bool,
    pub(crate) references: Vec<Box<str>>,
    /// Its states from the lowest to the highest one, if they are drawn as heights.
    pub(crate) levels: Vec<Box<str>>,
    /// Those with a row of their own, and their names.
    pub(crate) bits: Vec<(u32, Box<str>)>,
    /// A curve on whose axis it is drawn.
    pub(crate) shares_with: Option<Box<str>>,
}

/// What one signal over another looks like in an [`XyPlot`](crate::XyPlot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    Path,
    Points(Symbol),
    Reference,
}

/// One signal over another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) x: Box<str>,
    pub(crate) y: Box<str>,
    pub(crate) form: Form,
}

impl Line {
    pub(crate) fn new(x: &str, y: &str, form: Form) -> Self {
        Self {
            x: x.into(),
            y: y.into(),
            form,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct XyBlock {
    /// At least one. The first one isn't a reference, and its signals decide how the axes look.
    pub(crate) lines: Vec<Line>,
    /// Of both axes.
    pub(crate) ranges: [Option<[f64; 2]>; 2],
    /// The same, but what is beyond isn't drawn.
    pub(crate) window: Option<[[f64; 2]; 2]>,
    /// The first signal of each line is an angle, and the second one the distance from the center.
    pub(crate) is_polar: bool,
}

impl XyBlock {
    /// All of its signals. One can be in it several times.
    pub(crate) fn signals(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().flat_map(|line| [&*line.x, &*line.y])
    }
}

/// A row with the ticks it covers.
#[derive(Debug, Clone)]
pub(crate) struct Laid {
    pub(crate) ticks: Range<Tick>,
    pub(crate) key: Box<str>,
    pub(crate) blocks: Vec<Block>,
}

/// The rows of a representation for `recording`: without gaps or overlaps, whatever it returns.
pub(crate) fn lay_out(representation: &dyn Representation, recording: &Recording) -> Vec<Laid> {
    let end = recording.end();
    let mut cuts = representation.sections(recording);
    cuts.retain(|c| c.tick < end);
    // Stable: of several at one tick, the first counts.
    cuts.sort_by_key(|c| c.tick);
    cuts.dedup_by_key(|c| c.tick);
    if cuts.first().is_none_or(|c| c.tick != Tick(0)) {
        cuts.insert(0, Cut::new(Tick(0), ""));
    }
    let ends: Vec<Tick> = (cuts.iter().skip(1).map(|c| c.tick)).chain([end]).collect();
    cuts.into_iter()
        .zip(ends)
        .map(|(cut, end)| {
            let section = Section {
                recording,
                ticks: cut.tick..end,
                key: cut.key,
            };
            let mut row = Row::default();
            representation.draw(&section, &mut row);
            Laid {
                ticks: section.ticks,
                key: section.key,
                blocks: row.blocks,
            }
        })
        .collect()
}

/// Checks that every block fits the recording and the representation's output.
pub(crate) fn check(
    representation: &dyn Representation,
    recording: &Recording,
) -> Result<(), String> {
    representation.check(recording)?;
    let output = representation.output();
    let rows = lay_out(representation, recording);
    let has_curves = (rows.iter().flat_map(|row| &row.blocks)).any(Block::is_curve);
    let curves: HashSet<&str> = (rows.iter().flat_map(|row| &row.blocks))
        .filter_map(|block| match block {
            Block::Curve(curve) => Some(&*curve.signal),
            _ => None,
        })
        .collect();
    check_stems(&rows)?;
    check_shared_axes(recording, &rows)?;
    for block in rows.iter().flat_map(|row| &row.blocks) {
        let (name, place) = block.describe();
        // Markers and rulers fit everything.
        let is_annotation = matches!(block, Block::Annotation(_));
        if output == Output::Table && place != Place::Cell && !is_annotation {
            return Err(format!(
                "a {name} needs `Output::Drawing`, this representation is a text"
            ));
        }
        let is_arrow = matches!(block, Block::Arrow(_));
        if output == Output::Drawing && has_curves && block.is_diagram() && !is_arrow {
            return Err(format!("a {name} can't be combined with curves"));
        }
        match block {
            Block::Start
            | Block::After
            | Block::Duration
            | Block::Note { .. }
            | Block::LogEntries
            | Block::Participants(_) => {}
            Block::Arrow(i) | Block::Explanation(i, _) if *i < recording.messages().len() => {
                let Message { to, name, .. } = &recording.messages()[*i];
                if has_curves && !curves.contains(&**to) {
                    return Err(format!("the message `{name}` needs a curve of `{to}`"));
                }
            }
            Block::Arrow(i) | Block::Explanation(i, _) => {
                return Err(format!("there is no message {i}"));
            }
            Block::Span(label, ends) => {
                let (from, to) = ends.map_or((None, None), |(from, to)| (Some(from), to));
                let count = recording.messages().len();
                if let Some(i) = from.into_iter().chain(to).find(|i| *i >= count) {
                    return Err(format!("`{label}`: there is no message {i}"));
                }
            }
            Block::Log(i) if *i < recording.log().len() => {}
            Block::Log(i) => return Err(format!("there is no log entry {i}")),
            Block::Value(signal) | Block::Last(signal) => {
                kind(recording, signal)?;
            }
            Block::Bar { signal, .. } => number(recording, "bar", signal)?,
            Block::Curve(curve) => {
                kind(recording, &curve.signal)?;
                for reference in &curve.references {
                    number(recording, "reference", reference)?;
                    number(recording, "reference", &curve.signal)?;
                }
                if curve.look.scale != Scale::default() {
                    number(recording, "scale", &curve.signal)?;
                }
                if let Some(range) = curve.look.range {
                    check_range(recording, &curve.signal, range)?;
                }
                if curve.has_difference {
                    number(recording, "difference", &curve.signal)?;
                }
                check_levels(recording, &curve.signal, &curve.levels)?;
                check_bits(kind(recording, &curve.signal)?, &curve.signal, &curve.bits)?;
                if curve.look.interpolation.is_some() {
                    number(recording, "interpolation", &curve.signal)?;
                }
            }
            Block::Xy(path) => {
                for signal in path.signals() {
                    number(recording, "xy", signal)?;
                }
                check_plane(recording, path)?;
            }
            Block::Annotation(annotation) => {
                let edges = match &annotation.kind {
                    AnnotationKind::Marker(at) => vec![at],
                    AnnotationKind::Ruler(from, to) => vec![from, to],
                };
                for edge in edges {
                    resolve(recording, edge).map_err(|e| format!("`{}`: {e}", annotation.label))?;
                }
                if let Some(signal) = &annotation.unit {
                    check_unit(recording, signal)
                        .map_err(|e| format!("`{}`: {e}", annotation.label))?;
                }
            }
        }
    }
    Ok(())
}

/// States that can be told apart by their heights.
#[track_caller]
pub(crate) fn valid_levels<S: AsRef<str>>(states: impl IntoIterator<Item = S>) -> Vec<Box<str>> {
    let states: Vec<Box<str>> = states.into_iter().map(|s| s.as_ref().into()).collect();
    let is_valid = (2..=5).contains(&states.len());
    assert!(
        is_valid,
        "wavesnap: levels need 2 to 5 states, got {}",
        states.len()
    );
    for (i, state) in states.iter().enumerate() {
        assert!(
            !states[..i].contains(state),
            "wavesnap: `{state}` can't have two levels"
        );
    }
    states
}

/// A reference is a line next to the values of another signal. So it can't have stems itself.
fn check_stems(rows: &[Laid]) -> Result<(), String> {
    let curves = || {
        let blocks = rows.iter().flat_map(|row| &row.blocks);
        blocks.filter_map(|block| match block {
            Block::Curve(curve) => Some(curve),
            _ => None,
        })
    };
    let references: HashSet<&str> = curves()
        .flat_map(|curve| curve.references.iter().map(|path| &**path))
        .collect();
    let mut stems = curves().filter(|curve| curve.look.has_stems());
    match stems.find(|curve| references.contains(&*curve.signal)) {
        Some(CurveBlock { signal, .. }) => {
            Err(format!("`{signal}` is a reference, so it can't have stems"))
        }
        None => Ok(()),
    }
}

/// Curves on one axis are lines of numbers with the same unit.
fn check_shared_axes(recording: &Recording, rows: &[Laid]) -> Result<(), String> {
    let blocks = rows.iter().flat_map(|row| &row.blocks);
    let curves: Vec<&CurveBlock> = (blocks.clone())
        .filter_map(|block| match block {
            Block::Curve(curve) => Some(curve),
            _ => None,
        })
        .collect();
    let references: HashSet<&str> = curves
        .iter()
        .flat_map(|curve| curve.references.iter().map(|path| &**path))
        .collect();
    let unit =
        |path: &str| (recording.lookup(path)).and_then(|id| recording.decl(id).unit.as_deref());
    for curve in &curves {
        let (signal, Some(with)) = (&curve.signal, &curve.shares_with) else {
            continue;
        };
        let Some(other) = curves.iter().find(|other| other.signal == *with) else {
            return Err(format!(
                "`{signal}` can't be together with `{with}`, which has no curve"
            ));
        };
        if signal == with || other.shares_with.is_some() {
            return Err(format!(
                "`{signal}` can't be together with `{with}`, as that one isn't the first curve of its axis"
            ));
        }
        for curve in [curve, other] {
            let signal = &curve.signal;
            number(recording, "a shared axis", signal)?;
            if curve.look.has_stems() {
                return Err(format!("`{signal}` shares an axis, so it can't have stems"));
            }
            if references.contains(&**signal) {
                return Err(format!(
                    "`{signal}` is a reference, so it can't share an axis"
                ));
            }
        }
        if unit(signal) != unit(with) {
            let [a, b] = [signal, with]
                .map(|path| unit(path).map_or("none".to_owned(), |unit| format!("`{unit}`")));
            return Err(format!(
                "curves on one axis need the same unit, but `{signal}` has {a} and `{with}` has {b}"
            ));
        }
    }
    Ok(())
}

/// Bits that can have rows.
#[track_caller]
pub(crate) fn valid_bits<S: AsRef<str>>(
    bits: impl IntoIterator<Item = (u32, S)>,
) -> Vec<(u32, Box<str>)> {
    let bits: Vec<(u32, Box<str>)> = (bits.into_iter())
        .map(|(bit, name)| (bit, one_line("the name of a bit", name.as_ref())))
        .collect();
    assert!(!bits.is_empty(), "wavesnap: there are no bits to draw");
    for (i, (bit, _)) in bits.iter().enumerate() {
        // It panics if there is no such bit.
        bit_mask(*bit);
        assert!(
            bits[..i].iter().all(|(other, _)| other != bit),
            "wavesnap: bit {bit} can't have two names"
        );
    }
    bits
}

/// Checks that a number has these bits.
pub(crate) fn check_bits(kind: &Kind, path: &str, bits: &[(u32, Box<str>)]) -> Result<(), String> {
    let Some(highest) = bits.iter().map(|(bit, _)| *bit).max() else {
        return Ok(());
    };
    match kind {
        Kind::Int { bits, .. } if highest < u32::from(*bits) => Ok(()),
        Kind::Int { bits, .. } => Err(format!(
            "there is no bit {highest}, `{path}` has only {bits} bits"
        )),
        other => Err(format!(
            "bits need an int signal, `{path}` is {}",
            other.keyword()
        )),
    }
}

/// Checks that a signal can have these states.
fn check_levels(recording: &Recording, path: &str, levels: &[Box<str>]) -> Result<(), String> {
    if levels.is_empty() {
        return Ok(());
    }
    match kind(recording, path)? {
        Kind::Text => Ok(()),
        Kind::Bool => match levels.iter().find(|state| !["0", "1"].contains(&&***state)) {
            Some(state) => Err(format!(
                "`{path}` has no state `{state}`, a bool has `0` and `1`"
            )),
            None => Ok(()),
        },
        Kind::Enum { variants } => match levels.iter().find(|state| !variants.contains(state)) {
            Some(state) => Err(format!("`{path}` has no state `{state}`")),
            None => Ok(()),
        },
        other => Err(format!(
            "levels need a bool, an enum or a text, `{path}` is {}",
            other.keyword()
        )),
    }
}

/// Checks the angles of a polar plot, and the ends of both axes.
fn check_plane(recording: &Recording, path: &XyBlock) -> Result<(), String> {
    if path.is_polar {
        for line in &path.lines {
            let id = recording.lookup(&line.x);
            let unit = id.and_then(|id| recording.decl(id).unit.as_deref());
            if turn_of(unit).is_none() {
                let what = unit.map_or_else(|| "none".to_owned(), |unit| format!("`{unit}`"));
                return Err(format!(
                    "the angle of a polar plot needs the unit `deg`, `°` or `rad`, `{}` has {what}",
                    line.x
                ));
            }
        }
        if path.window.is_some() || path.ranges[0].is_some() {
            return Err(
                "a polar plot always goes all around, so it can only have a `range_y`".to_owned(),
            );
        }
    }
    let has_range = path.ranges.iter().any(Option::is_some);
    if has_range && path.window.is_some() {
        return Err("an XY plot with a window can't have a range as well".to_owned());
    }
    let ends = path.window.map_or(path.ranges, |ends| ends.map(Some));
    let first = &path.lines[0];
    for (signal, range) in [&first.x, &first.y].into_iter().zip(ends) {
        if let Some(range) = range {
            check_range(recording, signal, range)?;
        }
    }
    Ok(())
}

/// The kind of the signal at `path`, or that there is none.
pub(crate) fn kind<'a>(recording: &'a Recording, path: &str) -> Result<&'a Kind, String> {
    (recording.lookup(path))
        .map(|id| &recording.decl(id).kind)
        .ok_or_else(|| format!("there is no signal `{path}`"))
}

/// Checks that the signal at `path` is an int or real.
pub(crate) fn number(recording: &Recording, what: &str, path: &str) -> Result<(), String> {
    let kind = kind(recording, path)?;
    match kind.decimals() {
        Some(_) => Ok(()),
        None => Err(format!(
            "{what} needs an int or real signal, `{path}` is {}",
            kind.keyword()
        )),
    }
}

/// The curves, markers and rulers of a drawing.
#[derive(Debug, Default)]
pub(crate) struct Curves {
    /// Each signal once, in order.
    signals: Vec<Box<str>>,
    looks: BTreeMap<Box<str>, Look>,
    /// Each reference with a signal in whose plot it is drawn.
    references: BTreeSet<(Box<str>, Box<str>)>,
    /// Those with a curve of their difference.
    pub(crate) differences: BTreeSet<Box<str>>,
    /// The states that are drawn as heights.
    levels: BTreeMap<Box<str>, Vec<Box<str>>>,
    /// The bits with rows of their own, and their names.
    bits: BTreeMap<Box<str>, Vec<(u32, Box<str>)>>,
    /// The positions of messages between curves.
    pub(crate) arrows: Vec<usize>,
    pub(crate) annotations: Vec<Annotation>,
    /// Above all curves.
    pub(crate) paths: Vec<XyBlock>,
    /// The signals of each axis with several curves, in order.
    pub(crate) shared: Vec<Vec<Box<str>>>,
}

impl Curves {
    pub(crate) fn of(rows: Vec<Laid>) -> Self {
        let mut curves = Self::default();
        // Each with the first one of its axis.
        let mut members: BTreeMap<Box<str>, Box<str>> = BTreeMap::new();
        for block in rows.into_iter().flat_map(|row| row.blocks) {
            match block {
                Block::Curve(curve) => {
                    if curve.has_difference {
                        curves.differences.insert(curve.signal.clone());
                    }
                    if let Some(with) = curve.shares_with {
                        members.insert(curve.signal.clone(), with);
                    }
                    for reference in curve.references {
                        curves.references.insert((reference, curve.signal.clone()));
                    }
                    if !curves.looks.contains_key(&curve.signal) {
                        curves.signals.push(curve.signal.clone());
                        curves.levels.insert(curve.signal.clone(), curve.levels);
                        if !curve.bits.is_empty() {
                            curves.bits.insert(curve.signal.clone(), curve.bits);
                        }
                        curves.looks.insert(curve.signal, curve.look);
                    }
                }
                Block::Arrow(i) => curves.arrows.push(i),
                Block::Xy(path) if !curves.paths.contains(&path) => curves.paths.push(path),
                Block::Annotation(a) if !curves.annotations.contains(&a) => {
                    curves.annotations.push(a);
                }
                _ => {}
            }
        }
        curves.share_axes(&members);
        curves
    }

    /// `members`: each signal with the first one of its axis. Their options for the axis count for all of them.
    fn share_axes(&mut self, members: &BTreeMap<Box<str>, Box<str>>) {
        let firsts: BTreeSet<&Box<str>> = members.values().collect();
        for first in firsts {
            let signals = self.signals.iter();
            let signals =
                signals.filter(|signal| *signal == first || members.get(*signal) == Some(first));
            let signals: Vec<Box<str>> = signals.cloned().collect();
            let looks = || signals.iter().filter_map(|signal| self.looks.get(signal));
            let scale = looks()
                .map(|look| look.scale)
                .find(|scale| *scale != Scale::default());
            let range = (looks().filter_map(|look| look.range))
                .reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]);
            for signal in &signals {
                if let Some(look) = self.looks.get_mut(signal) {
                    look.scale = scale.unwrap_or_default();
                    look.range = range;
                }
            }
            self.shared.push(signals);
        }
    }

    /// The signals that `recording` has.
    pub(crate) fn select(&self, recording: &Recording) -> Vec<SignalId> {
        (self.signals.iter())
            .filter_map(|path| recording.lookup(path))
            .collect()
    }

    /// Whether a curve compares it with another one, or its two recordings with each other.
    pub(crate) fn is_compared(&self, signal: &str) -> bool {
        let pairs = self.references.iter();
        let mut shared = self.shared.iter().flatten();
        self.is_on_path(signal)
            || shared.any(|other| **other == *signal)
            || self.differences.contains(signal)
            || pairs
                .flat_map(|(a, b)| [a, b])
                .any(|path| &**path == signal)
    }

    /// Whether the signal is part of a path.
    pub(crate) fn is_on_path(&self, signal: &str) -> bool {
        self.paths
            .iter()
            .flat_map(XyBlock::signals)
            .any(|other| other == signal)
    }

    /// Whether there is a curve of the signal, or it is a reference.
    pub(crate) fn shows(&self, path: &str) -> bool {
        self.looks.contains_key(path) || self.is_reference(path)
    }

    pub(crate) fn look(&self, path: &str) -> Look {
        self.looks.get(path).copied().unwrap_or_default()
    }

    /// The states of a signal from the lowest to the highest one, if they are drawn as heights.
    pub(crate) fn levels(&self, path: &str) -> &[Box<str>] {
        self.levels.get(path).map_or(&[], Vec::as_slice)
    }

    /// The registers with rows for some of their bits, and the names of those.
    pub(crate) fn bits(&self) -> impl Iterator<Item = (&str, &[(u32, Box<str>)])> {
        self.bits.iter().map(|(path, bits)| (&**path, &bits[..]))
    }

    /// The signals in whose plots the signal at `path` is drawn, if it is a reference.
    pub(crate) fn reference_targets(&self, path: &str) -> impl Iterator<Item = &str> {
        (self.references.iter())
            .filter(move |(reference, _)| &**reference == path)
            .map(|(_, target)| &**target)
    }

    pub(crate) fn is_reference(&self, path: &str) -> bool {
        self.reference_targets(path).next().is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::{Recorder, Timebase};

    /// A curve, a marker and a ruler in each section; writes down what the sections are.
    #[derive(Debug, Default)]
    struct Repeating(Mutex<Vec<(Tick, Tick, String)>>);

    impl Representation for Repeating {
        fn output(&self) -> Output {
            Output::Drawing
        }

        fn sections(&self, _: &Recording) -> Vec<Cut> {
            [(5, "b"), (2, "a"), (5, "again"), (6, "at the end")]
                .map(|(t, key)| Cut::new(Tick(t), key))
                .to_vec()
        }

        fn draw(&self, section: &Section, row: &mut Row) {
            let key = section.key().to_owned();
            let ticks = (section.start(), section.end(), key);
            self.0.lock().unwrap().push(ticks);
            row.curve("on").reference("limit");
            row.curve("on").scale(Scale::SymLog);
            row.marker("m", Edge::rise("on"));
            row.ruler("r", Edge::rise("on"), Edge::fall("on"));
        }
    }

    fn six_ticks() -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("on");
        rec.tick(5);
        rec.finish()
    }

    #[test]
    fn values_of_a_section() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (on, n, x) = (rec.bool("on"), rec.int::<i8>("n"), rec.real("x", 2));
        let (mode, text) = (rec.enumeration("mode", ["Auto", "Hand"]), rec.text("text"));
        rec.int::<u8>("unknown");
        rec.set(on, true);
        rec.set(n, -3);
        rec.set(x, 1.25);
        rec.set(mode, "Hand");
        rec.set(text, "a b");
        rec.tick(5);
        rec.set(n, 4);
        let recording = rec.finish();
        let section = |from: u64| Section {
            recording: &recording,
            ticks: Tick(from)..Tick(6),
            key: "".into(),
        };
        let all = section(0);
        assert_eq!(
            (all.bool("on"), all.int("n"), section(5).int("n")),
            (Some(true), Some(-3), Some(4))
        );
        assert_eq!((all.real("x"), all.real("n")), (Some(1.25), Some(-3.0)));
        assert_eq!(
            (all.text("mode"), all.text("text")),
            (Some("Hand"), Some("a b"))
        );
        // Something else, no value, and no such signal.
        assert_eq!(
            (all.bool("n"), all.int("x"), all.text("on")),
            (None, None, None)
        );
        assert_eq!((all.int("unknown"), all.int("nope")), (None, None));
    }

    #[test]
    fn sections_have_no_gaps_and_no_overlaps() {
        let repeating = Repeating::default();
        lay_out(&repeating, &six_ticks());
        let section = |from, to, key: &str| (Tick(from), Tick(to), key.to_owned());
        assert_eq!(
            *repeating.0.lock().unwrap(),
            [section(0, 2, ""), section(2, 5, "a"), section(5, 6, "b")]
        );
    }

    /// Drawings span the whole recording, so what several sections add is there once.
    #[test]
    fn a_drawing_has_everything_once() {
        let curves = Curves::of(lay_out(&Repeating::default(), &six_ticks()));
        assert_eq!(curves.signals, ["on".into()]);
        assert_eq!(curves.annotations.len(), 2);
        assert!(curves.reference_targets("limit").eq(["on"]));
        assert_eq!(
            curves.look("on").scale,
            Scale::Linear,
            "the first one counts"
        );
    }
}
