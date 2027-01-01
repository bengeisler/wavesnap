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

/// A way to show a recording, such as [`Plot`](crate::Plot) and [`Table`](crate::Table), or one of
/// your own.
///
/// It answers two questions: where does a new [`Section`] start, and what does it show? It only names
/// what to show. wavesnap reads the values and writes them, marks what changed, and names what isn't
/// shown. So a representation can be confusing, but it can't show a wrong value, and it can't hide
/// that a signal differs.
///
/// ```
/// use wavesnap::{Cut, Recorder, Recording, Representation, Row, Section, Timebase, View};
/// use wavesnap::render::{TermOptions, terminal};
///
/// /// One row per step, with the levels as bars.
/// #[derive(Debug)]
/// struct Tank;
///
/// impl Representation for Tank {
///     fn sections(&self, recording: &Recording) -> Vec<Cut> {
///         recording.cuts_at_changes(["step"])
///     }
///
///     fn draw(&self, _: &Section, row: &mut Row) {
///         row.start();
///         row.value("step");
///         row.bar("level", 0.0, 10.0);
///     }
/// }
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let step = rec.enumeration("step", ["Idle", "Fill", "Drain"]);
/// let level = rec.int::<u8>("level");
/// for (t, (s, l)) in [("Idle", 0), ("Fill", 3), ("Fill", 7), ("Drain", 7)].into_iter().enumerate() {
///     rec.tick(t as u64);
///     rec.set(step, s);
///     rec.set(level, l);
/// }
/// let text = terminal(&rec.finish(), &View::of(Tank), &TermOptions::default());
/// assert_eq!(text.lines().collect::<Vec<_>>(), [
///     "@ [tick]  step   level",
///     "0         Idle   ░░░░░░░░░░ 0",
///     "1         Fill   ███████░░░ … 7",
///     "3         Drain  ███████░░░ 7",
///     "4         ■",
///     "shown in part: level",
/// ]);
/// ```
///
/// The accepted recording is drawn with today's representation as well. It may lack signals that the
/// test records by now, so don't rely on them when looking at the data.
///
/// This interface may still change before 1.0.
pub trait Representation: fmt::Debug + Send + Sync {
    /// Whether it is text or a drawing. Always the same for a representation, as it decides the type of
    /// the file next to the snapshot.
    fn output(&self) -> Output {
        Output::Text
    }

    /// Where sections start, in any order. There is always one at tick 0, and each goes on to the
    /// next, so every tick is in exactly one. By default, the whole recording is one section.
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        let _ = recording;
        Vec::new()
    }

    /// Shows a section, by adding blocks to `row`.
    fn draw(&self, section: &Section, row: &mut Row);

    /// Whether its options fit the recording. The test panics with the message if they don't. That
    /// the signals in `row` exist is checked anyway.
    ///
    /// # Errors
    /// What doesn't fit.
    fn check(&self, recording: &Recording) -> Result<(), String> {
        let _ = recording;
        Ok(())
    }
}

/// What a [`Representation`] consists of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Output {
    /// Rows of cells: a Markdown file next to the snapshot. A row can have [`start`](Row::start),
    /// [`after`](Row::after), [`duration`](Row::duration), [`value`](Row::value), [`last`](Row::last), [`bar`](Row::bar) and
    /// [`note`](Row::note).
    Text,
    /// An SVG image next to the snapshot, of one of two kinds:
    ///
    /// - Curves over time, with [`curve`](Row::curve), [`marker`](Row::marker) and
    ///   [`ruler`](Row::ruler). They always span the whole recording, so sections make no difference.
    /// - Messages as [`arrow`](Row::arrow)s, from top to bottom, with the time from one to another as a
    ///   [`span`](Row::span). The blocks of a [text](Self::Text) can stand next to them, such as the step in which a
    ///   message is sent.
    Drawing,
}

/// Where a [`Section`] starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cut {
    tick: Tick,
    key: Box<str>,
}

impl Cut {
    /// A section that starts at `tick`. In a picture of differences, it is compared with one of the
    /// accepted recording that has the same `key`, such as the name of a step. So keys needn't be
    /// unique. With a bad key, more rows than necessary are shown as gone and new.
    #[must_use]
    pub fn new(tick: Tick, key: impl Into<Box<str>>) -> Self {
        Self {
            tick,
            key: key.into(),
        }
    }
}

impl Recording {
    /// A cut at every change of one of these signals, and at tick 0. The name of a group stands for
    /// all its signals. The key is the value of the first signal without a
    /// [tolerance](crate::Recorder::tolerance), as the others needn't be the same in both recordings.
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

    /// A cut at every tick with messages, to show signals next to them. The key is the name of the first
    /// one.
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

    /// The paths of the signals that `names` stand for, each once: a signal itself, or all signals of
    /// a group. A name that is neither stays as it is, so that it is reported when it is shown.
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

/// A stretch of a recording, from one [`Cut`] to the next. A representation can look at the data to
/// decide what to show.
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

    /// The messages in it, with their positions in [`Recording::messages`].
    pub fn messages(&self) -> impl Iterator<Item = (usize, &'a Message)> {
        let ticks = self.ticks.clone();
        (self.recording.messages().iter().enumerate()).filter(move |(_, m)| ticks.contains(&m.tick))
    }

    /// The log entries in it, with their positions in [`Recording::log`].
    pub fn log(&self) -> impl Iterator<Item = (usize, &'a LogEntry)> {
        let ticks = self.ticks.clone();
        (self.recording.log().iter().enumerate()).filter(move |(_, e)| ticks.contains(&e.tick))
    }

    /// The key of its [`Cut`]; empty at tick 0 without a cut there.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// What a [`Section`] shows: blocks, in the order in which they are added.
///
/// All of them name a signal by its path. If it isn't there, the test panics; if only the accepted
/// recording lacks it, it is shown as missing.
#[derive(Debug, Default)]
pub struct Row {
    blocks: Vec<Block>,
}

impl Row {
    /// When the section starts. The column is called `@`. If there is one with times, wavesnap adds a last
    /// row for the end of the recording.
    pub fn start(&mut self) {
        self.blocks.push(Block::Start);
    }

    /// How long after the previous row the section starts, for the first one after the start of the
    /// recording. The column is called `Δ`.
    pub fn after(&mut self) {
        self.blocks.push(Block::After);
    }

    /// How long the section lasts. The column is called `for`.
    pub fn duration(&mut self) {
        self.blocks.push(Block::Duration);
    }

    /// The value of a signal when the section starts, followed by `…` if it changes later on.
    pub fn value(&mut self, signal: &str) {
        self.blocks.push(Block::Value(signal.into()));
    }

    /// The value of a signal when the section ends, after a `…` if it was another one before.
    pub fn last(&mut self, signal: &str) {
        self.blocks.push(Block::Last(signal.into()));
    }

    /// Like [`last`](Self::last), with a bar that is empty at `low` and full at `high`. For ints and
    /// reals.
    pub fn bar(&mut self, signal: &str, low: f64, high: f64) {
        self.blocks.push(Block::Bar {
            signal: signal.into(),
            low,
            high,
        });
    }

    /// A text of your own in the column `name`. It is in italics, so that nobody takes it for data.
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

    /// The course of a signal: a line, or for an enum or a text, a box for each state with its name.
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

    /// A message, as an arrow with its fields: the one at this position in [`Recording::messages`], see
    /// [`Section::messages`].
    pub fn arrow(&mut self, message: usize) {
        self.blocks.push(Block::Arrow(message));
    }

    /// A text of your own below the [arrow](Self::arrow) of this message. Like the rest of the view, it isn't
    /// compared.
    ///
    /// # Panics
    /// If `text` contains a line break or other control character.
    #[track_caller]
    pub fn explain(&mut self, message: usize, text: &str) {
        self.blocks
            .push(Block::Explanation(message, one_line("explanation", text)));
    }

    /// Measures from one message to another, both with an [arrow](Self::arrow): a bracket next to them, with the
    /// time. Without the second one, up to the end of the recording. See [`Sequence::ruler`](crate::Sequence::ruler).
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

    /// A log entry, across all participants: the one at this position in [`Recording::log`], see
    /// [`Section::log`]. Arrows and log entries are shown in the order in which they are added.
    pub fn log(&mut self, entry: usize) {
        self.blocks.push(Block::Log(entry));
    }

    /// Who stands above the arrows, from left to right. Participants that aren't named here follow, in
    /// the order of their first message.
    pub fn participants<S: AsRef<str>>(&mut self, names: impl IntoIterator<Item = S>) {
        let names = names.into_iter().map(|n| n.as_ref().into()).collect();
        self.blocks.push(Block::Participants(names));
    }

    /// Marks every occurrence of `at`, see [`Plot::marker`](crate::Plot::marker).
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[track_caller]
    pub fn marker(&mut self, label: &str, at: Edge) {
        self.annotate(label, AnnotationKind::Marker(at));
    }

    /// Measures from each occurrence of `from` to the next occurrence of `to`, see
    /// [`Plot::ruler`](crate::Plot::ruler).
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

/// Options of a [`Row::curve`].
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
    /// The y-axis of an int or real signal.
    pub fn scale(self, scale: Scale) -> Self {
        self.block.look.scale = scale;
        self
    }

    /// How the values of an int or real signal are connected.
    pub fn interpolation(self, interpolation: Interpolation) -> Self {
        self.block.look.interpolation = interpolation;
        self
    }

    /// Draws `signal` as a thin line in the same plot, such as a setpoint or a limit, with its name at the end. Both
    /// are ints or reals.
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
