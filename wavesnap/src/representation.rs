//! The interface for representations: [`Representation`] and what it works with. The included ones
//! ([`Plot`](crate::Plot), [`Table`](crate::Table)) use nothing else.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::ops::Range;

use crate::annotation::{Annotation, AnnotationKind, Edge, resolve};
use crate::recording::{LogEntry, Message, Recording};
use crate::render::value_text;
use crate::signal::{Kind, SignalId};
use crate::time::Tick;
use crate::view::{Interpolation, Look, Radix, Scale, one_line};

/// How a recording is shown. [`Plot`](crate::Plot), [`Table`](crate::Table) and [`Sequence`](crate::Sequence) are
/// representations, and you can write your own if none of them fits.
///
/// You answer two questions: where does a new row start, and what does it show? This table has a row for each step, and shows
/// the level as a bar:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__representation.md"))]
///
/// ```
/// use wavesnap::{
///     Cut, Recorder, Recording, Representation, Row, Section, Timebase, View, assert_snapshot,
/// };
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
/// The [Bode plot](https://github.com/bengeisler/wavesnap/tree/main/examples/bode) is a larger example. It explains step by
/// step how to build a plot of your own.
///
/// This trait may still change before version 1.0.
pub trait Representation: fmt::Debug + Send + Sync {
    /// Whether it is a table or a drawing. By default, it is a table. Always return the same, because the type of the file
    /// depends on it.
    fn output(&self) -> Output {
        Output::Text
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
    Text,
    /// An image. It shows one of these:
    ///
    /// - Curves, with [`curve`](Row::curve), [`marker`](Row::marker) and [`ruler`](Row::ruler). They always show the whole
    ///   recording, so you don't need more than one row. With [`axis`](Row::axis), they are over a signal instead of the time.
    /// - Messages, with [`arrow`](Row::arrow) and [`span`](Row::span). The cells of a table can be next to them, such as the
    ///   step in which a message is sent.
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
}

impl Recording {
    /// A new section whenever one of these signals changes. The name of a group stands for all signals in it. The key is the
    /// value of the first signal that has no [tolerance](crate::Recorder::tolerance).
    ///
    /// ```
    /// use wavesnap::{Cut, Recorder, Tick, Timebase};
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
    /// use wavesnap::{Cut, Output, Recording, Representation, Row, Section};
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

    /// A column with the value that a signal has at the start of the row. `…` after it means that it changes later on.
    pub fn value(&mut self, signal: &str) {
        self.blocks.push(Block::Value(signal.into()));
    }

    /// A column with the value that a signal has at the end of the row. `…` in front of it means that it was another one
    /// before.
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
    /// # use wavesnap::Row;
    /// # let row = &mut Row::default();
    /// row.curve("tank.level").reference("tank.limit");
    /// ```
    pub fn curve(&mut self, signal: &str) -> Curve<'_> {
        self.blocks.push(Block::Curve(CurveBlock {
            signal: signal.into(),
            look: Look::default(),
            references: Vec::new(),
        }));
        match self.blocks.last_mut() {
            Some(Block::Curve(block)) => Curve { block },
            _ => unreachable!("just added"),
        }
    }

    /// An arrow for the message at this position in [`Recording::messages`]. You get the position from
    /// [`Section::messages`].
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

    /// A bracket with the time from one message to another, as in [`Sequence::ruler`](crate::Sequence::ruler). Both need an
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

    /// The order of the participants in a sequence diagram, from left to right. Those that you don't name come last.
    pub fn participants<S: AsRef<str>>(&mut self, names: impl IntoIterator<Item = S>) {
        let names = names.into_iter().map(|n| n.as_ref().into()).collect();
        self.blocks.push(Block::Participants(names));
    }

    /// Writes the values of a signal along the x-axis instead of the time. Use it if the ticks of your recording aren't points
    /// in time, but for example the frequencies of a measurement:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__axis.svg"))]
    ///
    /// ```
    /// use wavesnap::{
    ///     Interpolation, Output, Recorder, Representation, Row, Section, Timebase, View, assert_snapshot,
    /// };
    ///
    /// /// How strongly a filter reacts to each frequency.
    /// #[derive(Debug)]
    /// struct OverFrequency;
    ///
    /// impl Representation for OverFrequency {
    ///     fn output(&self) -> Output {
    ///         Output::Drawing
    ///     }
    ///     fn draw(&self, _: &Section, row: &mut Row) {
    ///         row.axis("frequency");
    ///         row.curve("gain").interpolation(Interpolation::Linear);
    ///     }
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let (frequency, gain) = (rec.int::<u32>("frequency"), rec.real("gain", 1));
    /// rec.unit(frequency, "Hz");
    /// rec.unit(gain, "dB");
    /// for (t, f) in [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000].into_iter().enumerate() {
    ///     rec.tick(t as u64);
    ///     rec.set(frequency, f);
    ///     // A low-pass filter for 50 Hz.
    ///     rec.set(gain, -10.0 * (1.0 + (f64::from(f) / 50.0).powi(2)).log10());
    /// }
    /// assert_snapshot("axis", &rec.finish(), &View::of(OverFrequency));
    /// ```
    ///
    /// Each tick is as wide as the others, so the values of the signal decide about the scale. If each one is larger than the
    /// last by the same factor, as here, the scale is logarithmic. The signal has to be a number. A [ruler](Self::ruler) says
    /// from which value to which one it goes.
    pub fn axis(&mut self, signal: &str) {
        self.blocks.push(Block::Axis(signal.into()));
    }

    /// A marker, as in [`Plot::marker`](crate::Plot::marker).
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[track_caller]
    pub fn marker(&mut self, label: &str, at: Edge) {
        self.annotate(label, AnnotationKind::Marker(at));
    }

    /// A ruler, as in [`Plot::ruler`](crate::Plot::ruler).
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[track_caller]
    pub fn ruler(&mut self, label: &str, from: Edge, to: Edge) {
        self.annotate(label, AnnotationKind::Ruler(from, to));
    }

    #[track_caller]
    fn annotate(&mut self, label: &str, kind: AnnotationKind) {
        let label = one_line("label", label);
        self.blocks
            .push(Block::Annotation(Annotation { label, kind }));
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

    /// How the values are connected, as in [`Plot::interpolation`](crate::Plot::interpolation).
    pub fn interpolation(self, interpolation: Interpolation) -> Self {
        self.block.look.interpolation = interpolation;
        self
    }

    /// Draws another signal in the same plot to compare it with, as in [`Plot::reference`](crate::Plot::reference).
    pub fn reference(self, signal: &str) -> Self {
        self.block.references.push(signal.into());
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
    /// The signal along the x-axis.
    Axis(Box<str>),
    Annotation(Annotation),
    Arrow(usize),
    Log(usize),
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
            Block::Curve(_) => ("curve", Place::Curves),
            Block::Axis(_) => ("signal along the x-axis", Place::Curves),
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

    /// Whether it makes a drawing a diagram of messages instead of curves.
    pub(crate) fn is_diagram(&self) -> bool {
        self.describe().1 != Place::Curves
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CurveBlock {
    pub(crate) signal: Box<str>,
    /// Without the radix, which belongs to the view.
    pub(crate) look: Look,
    pub(crate) references: Vec<Box<str>>,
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
    let has_curves = (rows.iter().flat_map(|row| &row.blocks)).any(|b| !b.is_diagram());
    let mut axis = None;
    for block in rows.iter().flat_map(|row| &row.blocks) {
        let (name, place) = block.describe();
        if output == Output::Text && place != Place::Cell {
            return Err(format!(
                "a {name} needs `Output::Drawing`, this representation is a text"
            ));
        }
        if has_curves && place != Place::Curves {
            return Err(format!("a {name} can't be combined with curves"));
        }
        match block {
            Block::Start
            | Block::After
            | Block::Duration
            | Block::Note { .. }
            | Block::Participants(_) => {}
            Block::Arrow(i) | Block::Explanation(i, _) if *i < recording.messages().len() => {}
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
            Block::Axis(signal) => {
                number(recording, "the x-axis", signal)?;
                if let Some(other) = axis.replace(signal).filter(|other| *other != signal) {
                    return Err(format!("the x-axis is both `{other}` and `{signal}`"));
                }
            }
            Block::Curve(curve) => {
                kind(recording, &curve.signal)?;
                for reference in &curve.references {
                    number(recording, "reference", reference)?;
                    number(recording, "reference", &curve.signal)?;
                }
                if curve.look.scale != Scale::default() {
                    number(recording, "scale", &curve.signal)?;
                }
                if curve.look.interpolation != Interpolation::default() {
                    number(recording, "interpolation", &curve.signal)?;
                }
            }
            Block::Annotation(annotation) => {
                let edges = match &annotation.kind {
                    AnnotationKind::Marker(at) => vec![at],
                    AnnotationKind::Ruler(from, to) => vec![from, to],
                };
                for edge in edges {
                    resolve(recording, edge).map_err(|e| format!("`{}`: {e}", annotation.label))?;
                }
            }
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
    /// The signal along the x-axis, if it isn't the time.
    pub(crate) axis: Option<Box<str>>,
    pub(crate) annotations: Vec<Annotation>,
}

impl Curves {
    pub(crate) fn of(rows: Vec<Laid>) -> Self {
        let mut curves = Self::default();
        for block in rows.into_iter().flat_map(|row| row.blocks) {
            match block {
                Block::Curve(curve) => {
                    for reference in curve.references {
                        curves.references.insert((reference, curve.signal.clone()));
                    }
                    if !curves.looks.contains_key(&curve.signal) {
                        curves.signals.push(curve.signal.clone());
                        curves.looks.insert(curve.signal, curve.look);
                    }
                }
                Block::Axis(signal) => {
                    curves.axis.get_or_insert(signal);
                }
                Block::Annotation(a) if !curves.annotations.contains(&a) => {
                    curves.annotations.push(a);
                }
                _ => {}
            }
        }
        curves
    }

    /// The signals that `recording` has.
    pub(crate) fn select(&self, recording: &Recording) -> Vec<SignalId> {
        (self.signals.iter())
            .filter_map(|path| recording.lookup(path))
            .collect()
    }

    /// Whether there is a curve of the signal, or it is a reference.
    pub(crate) fn shows(&self, path: &str) -> bool {
        self.looks.contains_key(path) || self.is_reference(path)
    }

    pub(crate) fn look(&self, path: &str) -> Look {
        self.looks.get(path).copied().unwrap_or_default()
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

    /// Draws `on` over these signals.
    #[derive(Debug)]
    struct Over(&'static [&'static str], Output);

    impl Representation for Over {
        fn output(&self) -> Output {
            self.1
        }

        fn draw(&self, _: &Section, row: &mut Row) {
            for signal in self.0 {
                row.axis(signal);
            }
        }
    }

    #[test]
    fn an_axis_is_one_number() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("on");
        rec.int::<u8>("x");
        rec.int::<u8>("y");
        let w = rec.finish();
        let error = |signals, output| check(&Over(signals, output), &w).err();
        let drawing = |signals| error(signals, Output::Drawing);
        assert_eq!(drawing(&["x", "x"]), None);
        assert_eq!(
            drawing(&["x", "y"]).unwrap(),
            "the x-axis is both `x` and `y`"
        );
        assert_eq!(
            drawing(&["on"]).unwrap(),
            "the x-axis needs an int or real signal, `on` is bool"
        );
        assert_eq!(drawing(&["z"]).unwrap(), "there is no signal `z`");
        assert!(
            error(&["x"], Output::Text)
                .unwrap()
                .starts_with("a signal along the x-axis needs")
        );
    }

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
