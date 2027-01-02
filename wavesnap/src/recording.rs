//! Immutable recording data.
//!
//! [`Recording`] is the read-only result. The crate-private [`builder`] is the only way to create
//! one, and owns all invariants.

#[cfg(test)]
pub(crate) mod arbitrary;
pub(crate) mod builder;
pub(crate) mod over;
pub(crate) mod part;

use builder::BuildError;
use over::steady_units;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use crate::amount::nanos_per;
use crate::register::Register;
use crate::signal::{Deviation, Kind, SignalDecl, SignalId, SignalPath, Tolerance};
use crate::time::{Tick, Timebase};
use crate::value::{UNDEFINED, Value};

/// What a test has recorded: signals, messages and log entries. You get one from
/// [`Recorder::finish`](crate::Recorder::finish), or by reading a [`.wave` file](crate::format).
///
/// For a normal test, you only pass it on to [`assert_snapshot`](crate::assert_snapshot). But you can also read it, for
/// example to check something yourself or to write a [`Representation`](crate::representation::Representation).
///
/// A recording goes from tick 0 to its [`end`](Self::end). For each signal, it has a description ([`SignalDecl`]) and the
/// changes of its value ([`Trace`]).
///
/// # Canonical form
///
/// If the same things happen, the recordings are equal, no matter how the test has recorded them. For this reason, every
/// recording follows these rules:
///
/// - signal paths are unique, and no path is also a group of another (`a` and `a.b`)
/// - kinds are valid ([`Kind`] limits, [`MAX_PREC`](crate::data::MAX_PREC))
/// - per trace: ticks strictly increasing, all before `end`
/// - per trace: no value equals its predecessor; the first change is not `Undefined`
///   (every signal implicitly starts [`Value::Undefined`] at tick 0)
/// - every value fits its signal's kind; only ints and reals have a tolerance, whose changes are before
///   `end`
/// - messages and log entries are in order, all before `end`; no message arrives before it is sent
///
/// `==` compares everything, including tolerances and the order of signals and enum labels. For what
/// a snapshot test compares, see [`diff()`](crate::diff()).
///
/// ```
/// use wavesnap::data::Value;
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// for t in 0..6 {
///     rec.tick(t);
///     rec.set(on, (2..4).contains(&t)); // high at ticks 2 and 3
/// }
/// let recording = rec.finish();
///
/// assert_eq!(recording.end(), Tick(6));
/// assert_eq!(
///     recording.trace(on.id()).changes(),
///     [
///         (Tick(0), Value::Bool(false)),
///         (Tick(2), Value::Bool(true)),
///         (Tick(4), Value::Bool(false)),
///     ],
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    timebase: Timebase,
    /// The signal over which it is recorded, if it isn't the time.
    over: Option<SignalPath>,
    /// The distance of its points, in units of the last decimal of that signal. There can be others in between.
    step: Option<i64>,
    /// By how many ticks something may be earlier or later than in the accepted recording.
    time_tolerance: u64,
    /// The tick at which its trigger occurs. Its time is 0.
    zero: Tick,
    end: Tick,
    signals: Vec<SignalDecl>,
    traces: Vec<Trace>,
    log: Vec<LogEntry>,
    messages: Vec<Message>,
    /// The fields of the messages, if there are any: signals named `<message>.<field>` whose ticks are
    /// the positions in `messages`. So they have kinds, units and tolerances, and are compared, like
    /// other signals. A value only means something at the messages of that name.
    fields: Option<Box<Recording>>,
    /// Only in one that is drawn or compared with another one.
    alignment: Option<Arc<over::Alignment>>,
    parts: Parts,
}

/// How many nanoseconds the last digit of a duration is.
fn nanos_of_last_digit(decl: &SignalDecl) -> i64 {
    let unit = decl.unit.as_deref().and_then(nanos_per);
    match (&decl.kind, unit) {
        (Kind::Real { prec }, Some(unit)) => unit / 10_i64.pow((*prec).into()),
        _ => 1,
    }
}

/// The parts of its registers as signals. They are worked out when someone needs them, and a copy forgets them, as it may get
/// other signals or values. They follow from the rest, so they don't matter for `==`.
#[derive(Default)]
struct Parts(OnceLock<Box<[PartSignal]>>);

struct PartSignal {
    path: SignalPath,
    /// The position of its register in `signals`, and its own one in there.
    register: usize,
    part: usize,
    signal: OnceLock<(SignalDecl, Trace)>,
}

impl Clone for Parts {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Parts {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Parts {}

impl fmt::Debug for Parts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Parts")
    }
}

/// A message that one participant has sent to another, see [`Recording::messages`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Message {
    /// When it was sent.
    pub tick: Tick,
    /// When it arrived. Most messages arrive in the tick in which they are sent. `None`: it got lost, or was still on its
    /// way when the recording ended.
    pub arrived: Option<Tick>,
    /// Who sent it.
    pub from: Box<str>,
    /// Who receives it.
    pub to: Box<str>,
    /// What it is, such as `open`.
    pub name: Box<str>,
    /// How many log entries come before it, as both keep one common order.
    pub(crate) log_before: usize,
}

impl Message {
    /// How many ticks it took to arrive. `None` if it never did.
    pub(crate) fn time_on_way(&self) -> Option<u64> {
        self.arrived.map(|tick| tick.0 - self.tick.0)
    }
}

/// A message or a log entry, in the order in which they happened.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Event<'a> {
    /// Its position in [`Recording::messages`].
    Message(usize, &'a Message),
    Log(&'a LogEntry),
}

impl Event<'_> {
    pub(crate) fn tick(&self) -> Tick {
        match self {
            Event::Message(_, m) => m.tick,
            Event::Log(e) => e.tick,
        }
    }
}

/// Something that was logged, see [`Recording::log`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LogEntry {
    /// When.
    pub tick: Tick,
    /// What; one line.
    pub text: Box<str>,
}

/// The values of a signal over time. Only changes are stored, and between two of them the value stays the same. Before the
/// first one, it is [undefined](Value::Undefined).
///
/// ```
/// use wavesnap::data::Value;
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let level = rec.int::<u8>("tank.level");
/// rec.tick(2);
/// rec.set(level, 10);
/// rec.tick(5);
/// rec.set(level, 20);
/// let recording = rec.finish();
/// let trace = recording.trace(level.id());
///
/// assert_eq!(trace.changes(), [(Tick(2), Value::Int(10)), (Tick(5), Value::Int(20))]);
/// assert_eq!(trace.value_at(Tick(1)), &Value::Undefined);
/// assert_eq!(trace.value_at(Tick(4)), &Value::Int(10));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Trace {
    changes: Vec<(Tick, Value)>,
}

impl Trace {
    pub(crate) fn new(changes: Vec<(Tick, Value)>) -> Self {
        Self { changes }
    }

    /// The changes in the order of time, each with its new value.
    #[must_use]
    pub fn changes(&self) -> &[(Tick, Value)] {
        &self.changes
    }

    /// The value at `tick`. After the end of the recording, it is the last one.
    #[must_use]
    pub fn value_at(&self, tick: Tick) -> &Value {
        let i = self.changes.partition_point(|(t, _)| *t <= tick);
        if i == 0 {
            &UNDEFINED
        } else {
            &self.changes[i - 1].1
        }
    }
}

/// Counts the items of an ordered list up to some place. If one asks for one place after the other, it is right next to the last
/// one, so it is found much faster than in the whole list.
#[derive(Debug, Default)]
pub(crate) struct Place(Cell<usize>);

impl Place {
    /// How many items at the start of the list are `before` the place.
    pub(crate) fn count<T>(&self, list: &[T], before: impl Fn(&T) -> bool) -> usize {
        const NEAR: usize = 4;
        let mut at = self.0.get().min(list.len());
        for _ in 0..NEAR {
            if at < list.len() && before(&list[at]) {
                at += 1;
            } else if at > 0 && !before(&list[at - 1]) {
                at -= 1;
            } else {
                self.0.set(at);
                return at;
            }
        }
        at = list.partition_point(before);
        self.0.set(at);
        at
    }

    /// The same as [`Trace::value_at`].
    pub(crate) fn value_at<'a>(&self, trace: &'a Trace, tick: Tick) -> &'a Value {
        let after = self.count(&trace.changes, |(t, _)| *t <= tick);
        let last = after.checked_sub(1);
        last.map_or(&UNDEFINED, |i| &trace.changes[i].1)
    }

    /// The changes after the first of these ticks.
    pub(crate) fn changes_in<'a>(
        &self,
        trace: &'a Trace,
        ticks: &Range<Tick>,
    ) -> &'a [(Tick, Value)] {
        let first = self.count(&trace.changes, |(t, _)| *t <= ticks.start);
        let last = self.count(&trace.changes, |(t, _)| *t < ticks.end);
        &trace.changes[first..last.max(first)]
    }
}

/// Reads the values of a signal at one tick after the other, see [`Place`].
pub(crate) struct Reader<'a> {
    trace: &'a Trace,
    place: Place,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(trace: &'a Trace) -> Self {
        Self {
            trace,
            place: Place::default(),
        }
    }

    /// The same as [`Trace::value_at`].
    pub(crate) fn value_at(&self, tick: Tick) -> &'a Value {
        self.place.value_at(self.trace, tick)
    }

    /// The changes after the first of these ticks.
    pub(crate) fn changes_in(&self, ticks: &Range<Tick>) -> &'a [(Tick, Value)] {
        self.place.changes_in(self.trace, ticks)
    }
}

impl Recording {
    /// How long a tick is.
    #[must_use]
    pub fn timebase(&self) -> Timebase {
        self.timebase
    }

    /// The signal over which it is recorded, see [`Recorder::over`](crate::Recorder::over). `None` if it is over time.
    #[must_use]
    pub fn over(&self) -> Option<SignalId> {
        self.lookup(self.over.as_ref()?.as_str())
    }

    /// The distance of its points, see [`Over::every`](crate::record::Over::every), as it is in the file.
    pub(crate) fn step_text(&self) -> Option<String> {
        let decl = self.decl(self.over()?);
        let step = Value::of_units(&decl.kind, self.step?.into());
        Some(decl.format_value(&step))
    }

    /// Says of these signals that they change steadily.
    pub(crate) fn with_steady(mut self, paths: &[&str]) -> Self {
        for decl in &mut self.signals {
            if paths.contains(&decl.path.as_str()) {
                decl.steady = Some(true);
            }
        }
        self
    }

    /// Calls `f` for each signal and each field that is a duration, with all of its values in nanoseconds.
    pub(crate) fn for_each_duration(&self, mut f: impl FnMut(bool, &SignalDecl, Vec<i64>)) {
        let fields = self.fields.as_deref();
        for (w, is_field) in [(Some(self), false), (fields, true)] {
            for (decl, trace) in w.iter().flat_map(|w| w.signals.iter().zip(&w.traces)) {
                if decl.kind == Kind::Duration {
                    let values = trace
                        .changes()
                        .iter()
                        .filter_map(|(_, value)| steady_units(value));
                    f(is_field, decl, values.collect());
                }
            }
        }
    }

    /// The same with other declarations of durations, where `declare` has one. It is told whether it is a field.
    pub(crate) fn with_durations(
        &self,
        declare: &dyn Fn(&SignalDecl, bool) -> Option<SignalDecl>,
    ) -> Self {
        let mut w = self.clone();
        w.declare_durations(declare, false);
        w
    }

    fn declare_durations(
        &mut self,
        declare: &dyn Fn(&SignalDecl, bool) -> Option<SignalDecl>,
        is_field: bool,
    ) {
        for (decl, trace) in self.signals.iter_mut().zip(&mut self.traces) {
            let Some(new) = declare(decl, is_field) else {
                continue;
            };
            let [from, to] = [&*decl, &new].map(nanos_of_last_digit);
            let convert = |units: i64| units * from / to;
            for (_, value) in &mut trace.changes {
                if let Some(units) = steady_units(value) {
                    *value = Value::of_units(&new.kind, convert(units).into());
                }
            }
            if self.over.as_ref() == Some(&decl.path) {
                self.step = self.step.map(convert);
            }
            *decl = new;
            decl.tolerance.map_units(convert);
        }
        if let Some(fields) = &mut self.fields {
            fields.declare_durations(declare, true);
        }
        if let Some(alignment) = &self.alignment {
            self.alignment = Some(Arc::new(alignment.with_durations(declare)));
        }
    }

    /// As the test has recorded it. In a picture, its durations are [numbers with a unit](crate::render).
    pub(crate) fn recorded(&self) -> Cow<'_, Self> {
        if !(self.signals.iter().chain(self.fields())).any(|decl| decl.was_duration) {
            return Cow::Borrowed(self);
        }
        Cow::Owned(self.with_durations(&|decl, _| {
            decl.was_duration.then(|| SignalDecl {
                kind: Kind::Duration,
                unit: None,
                was_duration: false,
                ..decl.clone()
            })
        }))
    }

    /// The bits of these fields and signals mean this.
    pub(crate) fn with_registers(mut self, registers: &[(bool, String, Register)]) -> Self {
        let fields = self.fields.as_mut().map(|fields| {
            fields.parts = Parts::default();
            &mut fields.signals
        });
        let fields = fields.into_iter().flatten().map(|decl| (true, decl));
        for (is_field, decl) in (self.signals.iter_mut().map(|decl| (false, decl))).chain(fields) {
            let register = registers
                .iter()
                .find(|(of_field, path, _)| *of_field == is_field && decl.path.as_str() == path);
            let register = register.map(|(_, _, register)| register);
            decl.register = register
                .filter(|register| register.check_bits(decl).is_ok())
                .cloned();
        }
        self.parts = Parts::default();
        self
    }

    /// By how many ticks something may be earlier or later, see
    /// [`Recorder::time_tolerance`](crate::Recorder::time_tolerance).
    #[must_use]
    pub fn time_tolerance(&self) -> u64 {
        self.time_tolerance
    }

    /// The tick at which its time is 0: the first one, or that of its [trigger](crate::Recorder::trigger).
    #[must_use]
    pub fn zero(&self) -> Tick {
        self.zero
    }

    /// Only the ticks of `ticks`, counted from the first of them, and only what happens during `events`.
    pub(crate) fn cut(&self, ticks: &Range<Tick>, events: &Range<Tick>) -> Recording {
        let place = |tick: Tick| Tick(tick.0 - ticks.start.0);
        let moved = |changes: Vec<(Tick, Value)>, start: &Value| -> Vec<(Tick, Value)> {
            let first = (*start != Value::Undefined).then(|| (Tick(0), start.clone()));
            let later = (changes.into_iter())
                .filter(|(t, _)| ticks.start < *t && *t < ticks.end)
                .map(|(t, value)| (place(t), value));
            first.into_iter().chain(later).collect()
        };
        let signals = (self.signals.iter())
            .map(|decl| {
                let mut decl = decl.clone();
                let tolerance = std::mem::take(&mut decl.tolerance);
                decl.tolerance.set_from(Tick(0), tolerance.at(ticks.start));
                for (tick, deviation) in tolerance.changes() {
                    if ticks.start < *tick && *tick < ticks.end {
                        decl.tolerance.set_from(place(*tick), *deviation);
                    }
                }
                decl
            })
            .collect();
        let traces = (self.traces.iter())
            .map(|trace| Trace {
                changes: moved(trace.changes.clone(), trace.value_at(ticks.start)),
            })
            .collect();
        let gone = self.log.partition_point(|entry| entry.tick < events.start);
        let log = (self.log[gone..]
            .iter()
            .filter(|entry| entry.tick < events.end))
        .map(|entry| LogEntry {
            tick: place(entry.tick),
            text: entry.text.clone(),
        })
        .collect();
        let first = self.messages.partition_point(|m| m.tick < events.start);
        let last = self.messages.partition_point(|m| m.tick < events.end);
        let messages = (self.messages[first..last].iter())
            .map(|message| Message {
                tick: place(message.tick),
                arrived: (message.arrived.filter(|tick| *tick < events.end)).map(place),
                log_before: message.log_before.saturating_sub(gone),
                ..message.clone()
            })
            .collect();
        // Their ticks are the positions of the messages.
        let fields = (self.fields.as_ref())
            .filter(|_| first < last)
            .map(|fields| {
                let positions = Tick(first as u64)..Tick(last as u64);
                Box::new(fields.cut(&positions, &positions))
            });
        let cut = Recording {
            timebase: self.timebase,
            over: self.over.clone(),
            step: self.step,
            time_tolerance: self.time_tolerance,
            zero: Tick(0),
            end: place(ticks.end),
            signals,
            traces,
            log,
            messages,
            fields,
            alignment: None,
            parts: Parts::default(),
        };
        debug_assert_eq!(cut.check_invariants(), Ok(()));
        cut
    }

    /// The same, with its time 0 at another tick.
    pub(crate) fn with_zero(self, zero: Tick) -> Self {
        Self { zero, ..self }
    }

    /// The same, with each tick as a point of a signal.
    pub(crate) fn with_points_of(mut self, path: SignalPath) -> Result<Self, BuildError> {
        let decl = self.lookup(path.as_str()).map(|id| self.decl(id));
        if decl.is_none_or(|decl| decl.kind.decimals().is_none()) {
            return Err(BuildError::Over(path));
        }
        for decl in &mut self.signals {
            if decl.kind.can_be_steady() && decl.steady.is_none() {
                decl.steady = Some(true);
            }
        }
        self.over = Some(path);
        Ok(self)
    }

    /// The first tick after the recording.
    ///
    /// It is compared as well. If a test runs for 100 ticks instead of 50, it fails, even if nothing happens in the
    /// other 50.
    #[must_use]
    pub fn end(&self) -> Tick {
        self.end
    }

    /// The log entries in the order in which they were recorded with [`Recorder::log`](crate::Recorder::log). There can be
    /// several at the same tick.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.tick(3);
    /// rec.log("raised alarms.overflow");
    /// rec.log("set params.limit = 7, was 5");
    /// let w = rec.finish();
    /// assert_eq!(w.log()[1].tick, Tick(3));
    /// assert_eq!(&*w.log()[1].text, "set params.limit = 7, was 5");
    /// ```
    #[must_use]
    pub fn log(&self) -> &[LogEntry] {
        &self.log
    }

    /// The messages in the order in which they were recorded with [`Recorder::message`](crate::Recorder::message) or
    /// [`message_with`](crate::Recorder::message_with), or sent with [`send`](crate::Recorder::send). There
    /// can be several at the same tick.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.tick(3);
    /// rec.message_with("plc", "valve", "open", &80_u8, |s, position| {
    ///     s.field("position", *position).unit("%");
    /// });
    /// let recording = rec.finish();
    ///
    /// let open = &recording.messages()[0];
    /// assert_eq!((open.tick, &*open.name), (Tick(3), "open"));
    /// assert_eq!((&*open.from, &*open.to), ("plc", "valve"));
    /// let (position, value) = recording.message_fields(0)[0];
    /// assert_eq!(position.path.as_str(), "open.position");
    /// assert_eq!(value, &Value::Int(80));
    /// ```
    #[must_use]
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Describes the fields of all messages. They are named after the message, such as `open.position`.
    #[must_use]
    pub fn fields(&self) -> &[SignalDecl] {
        self.fields.as_deref().map_or(&[], |f| &f.signals)
    }

    /// The fields of one message with their values: of the one at position `index` in [`messages`](Self::messages).
    ///
    /// # Panics
    /// If there is no such message.
    #[must_use]
    pub fn message_fields(&self, index: usize) -> Vec<(&SignalDecl, &Value)> {
        let name = &*self.messages[index].name;
        let Some(fields) = &self.fields else {
            return Vec::new();
        };
        (fields.signals.iter().zip(&fields.traces))
            .filter(|(decl, _)| decl.path.segments().next() == Some(name))
            .map(|(decl, trace)| (decl, trace.value_at(Tick(index as u64))))
            .filter(|(_, value)| **value != UNDEFINED)
            .collect()
    }

    /// The fields of the messages as signals, whose ticks are the positions of the messages.
    pub(crate) fn fields_recording(&self) -> Option<&Recording> {
        self.fields.as_deref()
    }

    pub(crate) fn events(&self) -> Vec<Event<'_>> {
        let mut log = self.log.iter();
        let mut events = Vec::new();
        let mut before = 0;
        for (i, message) in self.messages.iter().enumerate() {
            events.extend(
                log.by_ref()
                    .take(message.log_before - before)
                    .map(Event::Log),
            );
            before = message.log_before;
            events.push(Event::Message(i, message));
        }
        events.extend(log.map(Event::Log));
        events
    }

    /// Describes all signals, in the order in which the test declares them.
    #[must_use]
    pub fn signals(&self) -> &[SignalDecl] {
        &self.signals
    }

    /// The ids of all signals, in the order in which the test declares them.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.bool("a");
    /// rec.bool("b");
    /// let recording = rec.finish();
    ///
    /// let paths: Vec<_> = recording.ids().map(|id| recording.decl(id).path.to_string()).collect();
    /// assert_eq!(paths, ["a", "b"]);
    /// ```
    pub fn ids(&self) -> impl Iterator<Item = SignalId> + use<> {
        (0..self.signals.len()).map(SignalId::from_index)
    }

    /// Describes a signal: its name, type, unit and tolerance.
    ///
    /// # Panics
    /// If `id` does not belong to this recording.
    #[must_use]
    pub fn decl(&self, id: SignalId) -> &SignalDecl {
        match self.signals.get(id.index()) {
            Some(decl) => decl,
            None => &self.part_signal(id).0,
        }
    }

    /// The values of a signal over time.
    ///
    /// # Panics
    /// If `id` does not belong to this recording.
    #[must_use]
    pub fn trace(&self, id: SignalId) -> &Trace {
        match self.traces.get(id.index()) {
            Some(trace) => trace,
            None => &self.part_signal(id).1,
        }
    }

    /// Finds a signal by its name.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// let recording = rec.finish();
    /// assert_eq!(recording.lookup("pump.on"), Some(on.id()));
    /// assert_eq!(recording.lookup("pump"), None); // groups are not signals
    /// ```
    #[must_use]
    pub fn lookup(&self, path: &str) -> Option<SignalId> {
        self.signals
            .iter()
            .position(|d| d.path.as_str() == path)
            .or_else(|| {
                let parts = self.parts();
                let part = parts.iter().position(|part| part.path.as_str() == path)?;
                Some(self.signals.len() + part)
            })
            .map(SignalId::from_index)
    }

    /// The parts of all registers.
    fn parts(&self) -> &[PartSignal] {
        self.parts.0.get_or_init(|| {
            let signals = self.signals.iter().enumerate();
            let registers =
                signals.filter_map(|(i, decl)| Some((i, decl, decl.register.as_ref()?)));
            let parts = registers.flat_map(|(i, decl, register)| {
                (register.parts().iter().enumerate()).map(move |(k, part)| PartSignal {
                    path: decl.path.child(&part.name),
                    register: i,
                    part: k,
                    signal: OnceLock::new(),
                })
            });
            parts.collect()
        })
    }

    fn part_signal(&self, id: SignalId) -> &(SignalDecl, Trace) {
        let part = &self.parts()[id.index() - self.signals.len()];
        part.signal.get_or_init(|| {
            let (decl, trace) = (&self.signals[part.register], &self.traces[part.register]);
            let register = decl.register.as_ref().expect("has this part");
            register.parts()[part.part].signal(part.path.clone(), decl, trace)
        })
    }

    /// The signal of which it is a part, if it is one.
    pub(crate) fn register_of(&self, id: SignalId) -> Option<SignalId> {
        let part = self
            .parts()
            .get(id.index().checked_sub(self.signals.len())?)?;
        Some(SignalId::from_index(part.register))
    }

    /// The signals, each followed by its parts, with their paths.
    pub(crate) fn with_parts(&self) -> impl Iterator<Item = (SignalId, &SignalPath)> {
        let parts = self.parts();
        self.ids().zip(&self.signals).flat_map(move |(id, decl)| {
            let own = parts.iter().zip(self.signals.len()..);
            let own = own.filter(move |(part, _)| part.register == id.index());
            let own = own.map(|(part, i)| (SignalId::from_index(i), &part.path));
            std::iter::once((id, &decl.path)).chain(own)
        })
    }

    /// The value of a signal at `tick`.
    ///
    /// # Panics
    /// If `id` does not belong to this recording.
    #[must_use]
    pub fn value_at(&self, id: SignalId, tick: Tick) -> &Value {
        self.trace(id).value_at(tick)
    }

    /// The same recording with what a snapshot file doesn't have, but a picture needs: the signals and enum labels in the
    /// order of `other`, as far as it has them, and which of them change steadily.
    pub(crate) fn arranged_like(&self, other: &Recording) -> Recording {
        let mut recording = self.arranged(&other.signals, other.fields());
        for decl in &mut recording.signals {
            if let Some(id) = other.lookup(decl.path.as_str()) {
                decl.steady = other.decl(id).steady;
            }
        }
        recording.take_registers_of(other);
        recording
    }

    /// From now on, the bits of its signals and fields mean what they do in `other`. What only this recording has stays.
    pub(crate) fn take_registers_of(&mut self, other: &Recording) {
        for decl in &mut self.signals {
            let theirs = other.signals.iter().find(|d| d.path == decl.path);
            let theirs = theirs.and_then(|d| d.register.as_ref());
            // It can have had another type.
            if let Some(register) = theirs.filter(|register| register.check_bits(decl).is_ok()) {
                decl.register = Some(register.clone());
            }
        }
        self.parts = Parts::default();
        if let (Some(fields), Some(theirs)) = (&mut self.fields, &other.fields) {
            fields.take_registers_of(theirs);
        }
    }

    /// If only one of them knows what the bits of a signal mean, both do. If they don't say the same, `other` is right. If that one
    /// has a tolerance instead, it is a number in both, as the tolerance counts.
    pub(crate) fn sharing_registers<'a>(&'a self, other: &'a Recording) -> [Cow<'a, Recording>; 2] {
        let registers = |w: &'a Recording| {
            let all = w.signals.iter().chain(w.fields());
            all.filter_map(|d| Some((&d.path, d.register.as_ref()?)))
                .collect::<HashMap<_, _>>()
        };
        let has_tolerance = |w: &Recording, path: &SignalPath, is_field: bool| {
            let decls = if is_field { w.fields() } else { &w.signals };
            (decls.iter()).any(|decl| decl.path == *path && !decl.tolerance.is_zero())
        };
        let is_number = |is_field: bool| {
            move |decl: &SignalDecl| {
                decl.register.is_some() && has_tolerance(other, &decl.path, is_field)
            }
        };
        let fits = |w: &Recording| {
            !w.signals.iter().any(is_number(false)) && !w.fields().iter().any(is_number(true))
        };
        if registers(self) == registers(other) && fits(self) {
            return [Cow::Borrowed(self), Cow::Borrowed(other)];
        }
        let (mut both, mut new) = (self.clone(), other.clone());
        both.take_registers_of(other);
        new.take_registers_of(&both);
        for w in [&mut both, &mut new] {
            for decl in &mut w.signals {
                if is_number(false)(decl) {
                    decl.register = None;
                }
            }
            if let Some(fields) = &mut w.fields {
                for decl in &mut fields.signals {
                    if is_number(true)(decl) {
                        decl.register = None;
                    }
                }
                fields.parts = Parts::default();
            }
            w.parts = Parts::default();
        }
        [Cow::Owned(both), Cow::Owned(new)]
    }

    /// Whether the bits of a signal or field have names.
    pub(crate) fn has_registers(&self) -> bool {
        (self.signals.iter().chain(self.fields())).any(|decl| decl.register.is_some())
    }

    /// The same with these tolerances of signals and fields.
    pub(crate) fn with_tolerances(
        &self,
        time: u64,
        tolerance: impl Fn(&SignalDecl) -> Tolerance,
    ) -> Self {
        let mut recording = self.clone();
        recording.time_tolerance = time;
        let fields = recording.fields.as_mut().map(|fields| &mut fields.signals);
        for decl in recording
            .signals
            .iter_mut()
            .chain(fields.into_iter().flatten())
        {
            decl.tolerance = tolerance(decl);
        }
        recording
    }

    /// Without what `other` doesn't record at all: its signals, the fields of its messages, and, if it has none, messages and
    /// log entries. Also what has been left out, in words.
    pub(crate) fn common_with(&self, other: &Recording) -> (Recording, Vec<String>) {
        let mut out = self.clone();
        let mut gone = out.keep(|path| other.lookup(path).is_some());
        if other.messages.is_empty() && !out.messages.is_empty() {
            out.messages.clear();
            out.fields = None;
            gone.push("messages".to_owned());
        }
        if let Some(fields) = &mut out.fields {
            let is_there = |path: &str| other.fields().iter().any(|d| d.path.as_str() == path);
            let fields_gone = fields.keep(is_there);
            gone.extend(fields_gone.iter().map(|path| format!("field {path}")));
            if fields.signals.is_empty() {
                out.fields = None;
            }
        }
        if other.log.is_empty() && !out.log.is_empty() {
            out = out.without_log();
            gone.push("log entries".to_owned());
        }
        debug_assert_eq!(out.check_invariants(), Ok(()));
        (out, gone)
    }

    /// The same without log entries.
    pub(crate) fn without_log(&self) -> Recording {
        let mut out = self.clone();
        out.log.clear();
        for message in &mut out.messages {
            message.log_before = 0;
        }
        out
    }

    /// Removes all other signals, and returns their paths.
    fn keep(&mut self, is_kept: impl Fn(&str) -> bool) -> Vec<String> {
        let kept: Vec<bool> = (self.signals.iter())
            .map(|decl| is_kept(decl.path.as_str()) || self.over.as_ref() == Some(&decl.path))
            .collect();
        let gone = (self.signals.iter().zip(&kept))
            .filter(|(_, kept)| !**kept)
            .map(|(decl, _)| decl.path.to_string())
            .collect();
        let mut of_signals = kept.iter();
        self.signals.retain(|_| of_signals.next() == Some(&true));
        let mut of_traces = kept.iter();
        self.traces.retain(|_| of_traces.next() == Some(&true));
        gone
    }

    /// Only what it consists of, without any values: the signals with their tolerances, and how long it is.
    pub(crate) fn without_values(&self) -> Recording {
        let mut out = self.clone();
        for trace in &mut out.traces {
            trace.changes.clear();
        }
        out.messages.clear();
        out.log.clear();
        out
    }

    /// Only this signal and the one over which it is recorded, in these ticks: it has no value before them, and the recording ends after them.
    pub(crate) fn part(&self, id: SignalId, ticks: &Range<Tick>) -> Recording {
        let end = ticks.end.min(self.end);
        let part = |id| {
            let trace: &Trace = self.trace(id);
            let first = Some((ticks.start, trace.value_at(ticks.start).clone()))
                .filter(|(tick, value)| *tick < end && *value != Value::Undefined);
            let later = trace
                .changes
                .iter()
                .filter(|(t, _)| ticks.start < *t && *t < end);
            let mut decl = self.decl(id).clone();
            decl.tolerance.end_at(end);
            let changes = first.into_iter().chain(later.cloned()).collect();
            (decl, Trace { changes })
        };
        // The tolerance of the position matters for the other signals.
        let over = self.over().filter(|over| *over != id);
        let (signals, traces) = [id].into_iter().chain(over).map(part).unzip();
        let part = Recording {
            timebase: self.timebase,
            over: self.over.clone(),
            step: self.step,
            time_tolerance: self.time_tolerance,
            zero: self.zero,
            end,
            signals,
            traces,
            log: Vec::new(),
            messages: Vec::new(),
            fields: None,
            alignment: None,
            parts: Parts::default(),
        };
        debug_assert!(self.alignment.is_some() || part.check_invariants() == Ok(()));
        part
    }

    /// The same with the order of these declarations.
    pub(crate) fn arranged(&self, like: &[SignalDecl], fields: &[SignalDecl]) -> Recording {
        let rank: HashMap<&str, usize> = (like.iter().map(|d| d.path.as_str())).zip(0..).collect();
        let mut signals: Vec<(SignalDecl, Trace)> = (self.signals.iter().cloned())
            .zip(self.traces.iter().cloned())
            .collect();
        signals.sort_by_key(|(d, _)| rank.get(d.path.as_str()).copied().unwrap_or(usize::MAX));
        for (decl, trace) in &mut signals {
            let Some(&i) = rank.get(decl.path.as_str()) else {
                continue;
            };
            if let (Kind::Enum { variants }, Kind::Enum { variants: like }) =
                (&mut decl.kind, &like[i].kind)
            {
                let mut arranged = like.clone();
                arranged.extend(variants.iter().filter(|v| !like.contains(v)).cloned());
                for (_, value) in &mut trace.changes {
                    if let Value::Enum(index) = value {
                        let label = &variants[*index as usize];
                        let new = arranged.iter().position(|v| v == label);
                        *index = u32::try_from(new.expect("has all labels"))
                            .expect("variant count fits u32");
                    }
                }
                *variants = arranged;
            }
        }
        let (signals, traces) = signals.into_iter().unzip();
        let arranged = Recording {
            signals,
            traces,
            log: self.log.clone(),
            messages: self.messages.clone(),
            fields: (self.fields.as_ref()).map(|f| Box::new(f.arranged(fields, &[]))),
            timebase: self.timebase,
            over: self.over.clone(),
            step: self.step,
            time_tolerance: self.time_tolerance,
            zero: self.zero,
            end: self.end,
            alignment: None,
            parts: Parts::default(),
        };
        debug_assert_eq!(arranged.check_invariants(), Ok(()));
        arranged
    }

    /// Re-verifies every invariant listed under [canonical form](Recording#canonical-form).
    ///
    /// Independent of the builder's logic on purpose: it checks the result, not the steps. Called
    /// by a `debug_assert!` in the builder's `finish`, so by every test, for recorded and parsed
    /// recordings alike, and by the fuzz target. Returns a message naming the signal and tick of the
    /// first violation.
    pub(crate) fn check_invariants(&self) -> Result<(), String> {
        if self.signals.len() != self.traces.len() {
            return Err(format!(
                "{} signals but {} traces",
                self.signals.len(),
                self.traces.len()
            ));
        }
        let mut paths = HashSet::new();
        for decl in &self.signals {
            decl.kind
                .validate()
                .map_err(|e| format!("{}: {e}", decl.path))?;
            decl.check_tolerance()
                .map_err(|e| format!("{}: {e}", decl.path))?;
            // One from the start on is fine even in an empty recording.
            let end = self.end.max(Tick(1));
            let mut before = (None, Deviation::default());
            for &(tick, deviation) in decl.tolerance.changes() {
                if before.0 >= Some(tick) || before.1 == deviation || tick >= end {
                    return Err(format!("{}: tolerance not canonical at {tick}", decl.path));
                }
                before = (Some(tick), deviation);
            }
            if !paths.insert(decl.path.as_str()) {
                return Err(format!("{}: duplicate path", decl.path));
            }
        }
        for decl in &self.signals {
            if let Some(group) = decl.path.groups().find(|g| paths.contains(g)) {
                return Err(format!(
                    "{}: {group} is both a signal and a group",
                    decl.path
                ));
            }
        }
        for (decl, trace) in self.signals.iter().zip(&self.traces) {
            let mut prev_value = &UNDEFINED;
            let mut prev_tick = None;
            for (tick, value) in &trace.changes {
                if prev_tick.is_some_and(|p| *tick <= p) {
                    return Err(format!("{}: ticks not increasing at {tick}", decl.path));
                }
                if *tick >= self.end {
                    return Err(format!(
                        "{}: change at {tick} not before end {}",
                        decl.path, self.end
                    ));
                }
                if value == prev_value {
                    return Err(format!("{}: repeated value at {tick}", decl.path));
                }
                // At a point that only the other recording has, the position can be too large for this one.
                let is_from_other = self.alignment.is_some()
                    && self.over.as_ref() == Some(&decl.path)
                    && matches!(value, Value::Int(_));
                if !is_from_other {
                    (value.check_fits(&decl.kind))
                        .map_err(|e| format!("{}: {e} at {tick}", decl.path))?;
                }
                prev_value = value;
                prev_tick = Some(*tick);
            }
        }
        if let Some(path) = &self.over {
            let decl = self.signals.iter().find(|decl| decl.path == *path);
            if decl.is_none_or(|decl| decl.kind.decimals().is_none()) {
                return Err(format!(
                    "recorded over {path}, which isn't a recorded number"
                ));
            }
        }
        let mut prev_log = Tick(0);
        for LogEntry { tick, text } in &self.log {
            if *tick < prev_log || *tick >= self.end {
                return Err(format!(
                    "log entry {text:?} at {tick}: out of order or not before end"
                ));
            }
            prev_log = *tick;
        }
        self.check_messages()
    }

    fn check_messages(&self) -> Result<(), String> {
        let (mut prev_tick, mut prev_log) = (Tick(0), 0);
        for (i, m) in self.messages.iter().enumerate() {
            let what = |problem| Err(format!("message {i} `{}` at {}: {problem}", m.name, m.tick));
            if m.tick < prev_tick || m.tick >= self.end {
                return what("out of order or not before end");
            }
            if m.arrived
                .is_some_and(|tick| tick < m.tick || tick >= self.end)
            {
                return what("arrives before it is sent, or not before end");
            }
            let ordered = (self.log.get(..m.log_before)).is_some_and(|before| {
                m.log_before >= prev_log
                    && before.iter().all(|e| e.tick <= m.tick)
                    && self.log[m.log_before..].iter().all(|e| e.tick >= m.tick)
            });
            if !ordered {
                return what("not in order with the log");
            }
            (prev_tick, prev_log) = (m.tick, m.log_before);
        }
        let Some(fields) = &self.fields else {
            return Ok(());
        };
        if fields.signals.is_empty() || fields.end != Tick(self.messages.len() as u64) {
            return Err("fields don't belong to the messages".to_owned());
        }
        if !fields.log.is_empty() || !fields.messages.is_empty() {
            return Err("fields with events".to_owned());
        }
        for (decl, trace) in fields.signals.iter().zip(&fields.traces) {
            for (index, _) in &trace.changes {
                let message = usize::try_from(index.0)
                    .ok()
                    .and_then(|i| self.messages.get(i));
                if message.map(|m| &*m.name) != decl.path.segments().next() {
                    return Err(format!("{}: changes at another message", decl.path));
                }
            }
        }
        fields.check_invariants()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Recorder;

    /// A valid recording of 3 ticks with `log` in place of its log.
    fn with_log(log: &[(u64, &str)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.tick(2);
        let mut w = rec.finish();
        w.log = log
            .iter()
            .map(|(t, s)| LogEntry {
                tick: Tick(*t),
                text: (*s).into(),
            })
            .collect();
        w
    }

    /// A valid recording of 3 ticks with messages, changed by `change`.
    fn with_messages(change: impl FnOnce(&mut Recording)) -> Result<(), String> {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.log("first");
        rec.message("a", "b", "open");
        rec.tick(1);
        rec.message_with("a", "b", "close", &1_u8, |s, x| {
            s.field("x", *x);
        });
        rec.log("last");
        rec.tick(2);
        let mut w = rec.finish();
        assert_eq!(w.check_invariants(), Ok(()));
        change(&mut w);
        w.check_invariants()
    }

    #[test]
    fn messages_are_in_order_and_fit_their_fields() {
        let wrong = |change: fn(&mut Recording), problem: &str| {
            let error = with_messages(change).unwrap_err();
            assert!(error.contains(problem), "{error}");
        };
        wrong(
            |w| {
                w.log.clear();
                w.messages.iter_mut().for_each(|m| m.log_before = 0);
                w.messages[0].tick = Tick(2);
                w.messages[0].arrived = None;
            },
            "out of order",
        );
        wrong(|w| w.messages[1].tick = Tick(3), "not before end");
        wrong(
            |w| w.messages[1].arrived = Some(Tick(0)),
            "before it is sent",
        );
        wrong(|w| w.messages[0].arrived = Some(Tick(3)), "not before end");
        // Between log entries that are earlier and later.
        wrong(
            |w| w.messages[0].log_before = 2,
            "not in order with the log",
        );
        wrong(
            |w| w.messages[1].log_before = 0,
            "not in order with the log",
        );
        wrong(
            |w| w.messages[1].log_before = 3,
            "not in order with the log",
        );
        wrong(|w| w.fields.as_mut().unwrap().end = Tick(5), "don't belong");
        wrong(
            |w| w.fields.as_mut().unwrap().signals.clear(),
            "don't belong",
        );
        wrong(
            |w| {
                w.fields.as_mut().unwrap().log.push(LogEntry {
                    tick: Tick(0),
                    text: "x".into(),
                });
            },
            "fields with events",
        );
        wrong(
            |w| {
                let message = w.messages[0].clone();
                w.fields.as_mut().unwrap().messages.push(message);
            },
            "fields with events",
        );
        wrong(
            |w| w.messages[1].name = "other".into(),
            "close.x: changes at another message",
        );
    }

    #[test]
    fn log_entries_are_in_order_and_before_the_end() {
        assert_eq!(
            with_log(&[(0, "a"), (2, "b"), (2, "c")]).check_invariants(),
            Ok(())
        );
        assert!(
            with_log(&[(2, "a"), (1, "b")]).check_invariants().is_err(),
            "out of order"
        );
        assert!(
            with_log(&[(3, "a")]).check_invariants().is_err(),
            "at the end"
        );
    }

    #[test]
    fn a_part_has_the_same_values() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (_, n) = (rec.bool("other"), rec.int::<u8>("n"));
        rec.tick(2);
        rec.tolerance(n, 1);
        for (tick, value) in [(2, 5), (4, 6), (7, 7)] {
            rec.tick(tick);
            rec.set(n, value);
        }
        rec.tolerance(n, 3);
        rec.tick(9);
        rec.set_undefined(n);
        let w = rec.finish();
        for (from, to) in [
            (0, 10),
            (0, 2),
            (1, 3),
            (3, 5),
            (4, 7),
            (5, 8),
            (9, 10),
            (6, 99),
            (10, 12),
        ] {
            let part = w.part(n.id(), &(Tick(from)..Tick(to)));
            assert_eq!(part.end(), Tick(to.min(10)));
            assert_eq!(part.signals().len(), 1);
            let id = SignalId::from_index(0);
            for t in (from..to.min(10)).map(Tick) {
                assert_eq!(
                    part.value_at(id, t),
                    w.value_at(n.id(), t),
                    "{t} in {from}..{to}"
                );
                assert_eq!(
                    part.decl(id).tolerance.at(t),
                    w.decl(n.id()).tolerance.at(t)
                );
            }
        }
    }

    #[test]
    fn tolerances_are_canonical() {
        let check = |sections: &[(u64, i64)], end| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.int::<u8>("n");
            let mut w = rec.finish();
            w.end = Tick(end);
            for &(tick, units) in sections {
                let deviation = Deviation::of_units(units);
                w.signals[0].tolerance.set_from(Tick(tick), deviation);
            }
            w.check_invariants().is_ok()
        };
        assert!(check(&[(0, 1), (3, 2)], 4));
        assert!(!check(&[(0, 1), (3, 2)], 3), "at the end");
        assert!(check(&[(0, 1)], 0), "from the start");
    }

    #[test]
    fn arranging_keeps_the_values() {
        let record = |paths: [&str; 3], labels: [&str; 2]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let signals = paths.map(|path| rec.enumeration(path, labels));
            for t in 0..3 {
                rec.tick(t);
                for signal in signals {
                    rec.set(signal, if t == 1 { "Run" } else { "Idle" });
                }
            }
            rec.finish()
        };
        let old = record(["a", "b", "gone"], ["Run", "Idle"]);
        let new = record(["b", "a", "new"], ["Idle", "Run"]);
        let arranged = old.arranged_like(&new);
        let paths: Vec<_> = arranged.signals().iter().map(|d| d.path.as_str()).collect();
        assert_eq!(paths, ["b", "a", "gone"]);
        assert_eq!(
            arranged.decl(arranged.lookup("a").unwrap()).kind,
            new.decl(new.lookup("a").unwrap()).kind
        );
        assert!(crate::diff(&old, &arranged).is_empty());
    }

    proptest! {
        /// In any order, also far apart.
        #[test]
        fn a_reader_finds_the_same(changes in prop::collection::btree_map(0_u64..60, 0_i128..9, 0..40), ticks in prop::collection::vec((0_u64..70, 0_u64..9), 1..20)) {
            let changes = changes.into_iter().map(|(tick, x)| (Tick(tick), Value::Int(x)));
            let trace = Trace { changes: changes.collect() };
            let reader = Reader::new(&trace);
            for (tick, count) in ticks {
                prop_assert_eq!(reader.value_at(Tick(tick)), trace.value_at(Tick(tick)));
                let is_in = |t: Tick| tick < t.0 && t.0 < tick + count;
                let expected = trace.changes().iter().filter(|(t, _)| is_in(*t));
                let found = reader.changes_in(&(Tick(tick)..Tick(tick + count)));
                prop_assert!(found.iter().eq(expected));
            }
        }
    }
}
