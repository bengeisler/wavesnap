//! The single owner of all [`Recording`] invariants.
//!
//! ```text
//! Recorder (typed handles, f64 → fixed point) ─┐
//! Parser   (text → Value, line spans)           ├─► RecordingBuilder ──finish──► Recording
//! proptest strategies (cfg(test))              ─┘
//! ```
//!
//! Untyped: works on [`Value`]s. Float conversion lives in the recorder, text parsing in the
//! parser.
//!
//! # The builder reports, callers decide
//!
//! The builder never decides whether something is acceptable for its caller. It reports what
//! happened via [`SetOutcome`] and [`BuildError`]:
//!
//! | Event | Recorder | Parser |
//! |---|---|---|
//! | [`SetOutcome::Unchanged`] | ignore | error: file not canonical |
//! | [`SetOutcome::Replaced`] | ignore: last write wins | error: duplicate assignment |
//! | `advance` to the same tick | no-op | error: `@t` must strictly increase |
//! | unknown enum label | `intern_variant` appends it | error: not declared |
//! | [`BuildError`] | panic at the caller | parse error at the current line |
//!
//! # Time model
//!
//! A cursor moves forward through time ([`RecordingBuilder::advance`]). [`RecordingBuilder::set`]
//! always writes at the cursor. Signals can be declared at any time; a late signal is `Undefined`
//! before its declaration. [`RecordingBuilder::finish`] closes the recording at an exclusive `end`.
//!
//! # Testing
//!
//! Example tests document each rule. The main safety net is a model-based property test
//! (`tests::model`): random operation sequences, including invalid ones, run against the builder
//! and against a deliberately naive model that stores every signal's value at every tick. Both
//! must agree on every result, error and value.

use std::collections::{HashMap, HashSet};
use std::fmt;

use super::{LogEntry, Message, Recording, Trace};
use crate::register::Register;
use crate::signal::{Deviation, Kind, KindError, SignalDecl, SignalId, SignalPath, validate_label};
use crate::time::{Tick, Timebase};
use crate::value::{UNDEFINED, Value, ValueError};

/// Builds a [`Recording`] step by step, enforcing every invariant as it goes.
///
/// See the [module docs](self) for how callers use it.
pub(crate) struct RecordingBuilder {
    timebase: Timebase,
    /// Over which signal, if not over time.
    pub(super) over: Option<SignalPath>,
    pub(super) step: Option<i64>,
    pub(crate) time_tolerance: u64,
    pub(super) zero: Tick,
    /// Declarations in declaration order; index = `SignalId`.
    signals: Vec<SignalDecl>,
    /// Change points per signal, parallel to `signals`. Canonical at all times.
    traces: Vec<Vec<(Tick, Value)>>,
    /// Path → id, for duplicate detection and the parser's lookups.
    by_path: HashMap<SignalPath, SignalId>,
    /// Every group of every declared path (`a.b.c` adds `a` and `a.b`), so a new signal can be
    /// checked against existing groups in `O(depth)` instead of scanning all paths.
    groups: HashSet<Box<str>>,
    /// Where `set` writes. Only moves forward.
    cursor: Tick,
    /// Log entries in order; ticks never decrease.
    log: Vec<LogEntry>,
    /// Messages in order; ticks never decrease.
    messages: Vec<Message>,
    /// Their fields, see [`Recording`].
    fields: Option<Recording>,
}

/// What a [`RecordingBuilder::set`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetOutcome {
    /// A new change point at the cursor.
    Changed,
    /// The value equals the current one; nothing stored.
    Unchanged,
    /// The change point at the cursor was replaced, or removed because the signal is back at
    /// its value from before this tick.
    Replaced,
}

/// Why a builder operation was rejected. Its `Display` is the message users see (recorder panic
/// text, parse error text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BuildError {
    DuplicatePath(SignalPath),
    PathConflict {
        path: SignalPath,
        other: SignalPath,
    },
    Kind {
        path: SignalPath,
        source: KindError,
    },
    /// A tolerance on a signal that isn't a number.
    Tolerance {
        path: SignalPath,
        message: String,
    },
    UnknownSignal(SignalId),
    Value {
        path: SignalPath,
        source: ValueError,
    },
    /// Recorded over something that isn't a number, or doesn't exist.
    Over(SignalPath),
    NotEnum(SignalPath),
    TickBackwards {
        from: Tick,
        to: Tick,
    },
    EndTooEarly {
        end: Tick,
        last_change: Tick,
    },
    /// A log entry that can't be written on one line as it is.
    Log(Box<str>),
    /// A message that has arrived before.
    Arrived {
        name: Box<str>,
        tick: Tick,
    },
    /// A message that it doesn't have, or not yet.
    UnknownMessage,
    /// A message with an invalid name or participant.
    Message {
        what: &'static str,
        name: Box<str>,
    },
}

/// What a [`BuildError::Message`] can be about.
const MESSAGE: &str = "message name";

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::DuplicatePath(p) => write!(f, "signal `{p}` is already declared"),
            BuildError::PathConflict { path, other } => write!(
                f,
                "signal `{path}` conflicts with `{other}`: a signal can't also be a group"
            ),
            BuildError::Kind { path, source } => write!(f, "signal `{path}`: {source}"),
            BuildError::Tolerance { path, message } => write!(f, "signal `{path}`: {message}"),
            BuildError::UnknownSignal(id) => {
                write!(
                    f,
                    "unknown signal id {} (handle from another recorder?)",
                    id.index()
                )
            }
            BuildError::Value { path, source } => write!(f, "signal `{path}`: {source}"),
            BuildError::Over(path) => write!(
                f,
                "can't compare over `{path}`: it has to be a signal that is an int or real"
            ),
            BuildError::NotEnum(p) => write!(f, "signal `{p}` is not an enum"),
            BuildError::TickBackwards { from, to } => {
                write!(f, "time can't go backwards: from {from} to {to}")
            }
            BuildError::EndTooEarly { end, last_change } => {
                write!(
                    f,
                    "end {end} must be after the last change at {last_change}"
                )
            }
            BuildError::Log(text) => write!(
                f,
                "log entry {text:?}: must not be empty, start or end with whitespace, or contain \
                 control characters"
            ),
            BuildError::Arrived { name, tick } => {
                write!(f, "message `{name}` has already arrived at {tick}")
            }
            BuildError::UnknownMessage => f.write_str("unknown message (from another recorder?)"),
            BuildError::Message { what, name } => write!(
                f,
                "invalid {what} {name:?}: use A-Z a-z 0-9 _{}",
                if *what == MESSAGE { "" } else { " and dots" }
            ),
        }
    }
}

impl RecordingBuilder {
    /// An empty builder with the cursor at tick 0.
    pub(crate) fn new(timebase: Timebase) -> Self {
        Self {
            timebase,
            over: None,
            step: None,
            time_tolerance: 0,
            zero: Tick(0),
            signals: Vec::new(),
            traces: Vec::new(),
            by_path: HashMap::new(),
            groups: HashSet::new(),
            cursor: Tick(0),
            log: Vec::new(),
            messages: Vec::new(),
            fields: None,
        }
    }

    /// Adds a log entry at the cursor, after the ones already there.
    pub(crate) fn log(&mut self, text: &str) -> Result<(), BuildError> {
        let valid = !text.is_empty()
            && !text.starts_with(char::is_whitespace)
            && !text.ends_with(char::is_whitespace)
            && !text.contains(char::is_control);
        if !valid {
            return Err(BuildError::Log(text.into()));
        }
        self.log.push(LogEntry {
            tick: self.cursor,
            text: text.into(),
        });
        Ok(())
    }

    /// Adds a message at the cursor, after the events already there. It hasn't arrived yet. Returns its position. Participants
    /// are named like signals; the name of a message has no dots, as its fields are in the group of
    /// that name.
    pub(crate) fn message(
        &mut self,
        from: &str,
        to: &str,
        name: &str,
    ) -> Result<usize, BuildError> {
        let valid = |what, name: &str| match SignalPath::new(name) {
            Ok(path) if what != MESSAGE || path.segments().count() == 1 => Ok(name.into()),
            _ => Err(BuildError::Message {
                what,
                name: name.into(),
            }),
        };
        self.messages.push(Message {
            tick: self.cursor,
            arrived: None,
            from: valid("sender", from)?,
            to: valid("receiver", to)?,
            name: valid(MESSAGE, name)?,
            log_before: self.log.len(),
        });
        Ok(self.messages.len() - 1)
    }

    /// The message at this position arrives at the cursor, or as the parser knows it in advance, later.
    pub(crate) fn arrive(&mut self, index: usize, tick: Tick) -> Result<(), BuildError> {
        let message = (self.messages.get_mut(index))
            .filter(|message| message.tick <= tick)
            .ok_or(BuildError::UnknownMessage)?;
        if let Some(tick) = message.arrived {
            let name = message.name.clone();
            return Err(BuildError::Arrived { name, tick });
        }
        message.arrived = Some(tick);
        Ok(())
    }

    /// Before the fields of a message named `group` are set at the cursor: it doesn't have those of
    /// the one before.
    pub(crate) fn clear_group(&mut self, group: &str) {
        for i in 0..self.signals.len() {
            if self.signals[i].path.segments().next() == Some(group) {
                let cleared = self.set(SignalId::from_index(i), Value::Undefined);
                debug_assert!(cleared.is_ok(), "any signal can be undefined");
            }
        }
    }

    /// The fields of all messages. Their ticks are the positions of the messages.
    pub(crate) fn set_fields(&mut self, fields: Recording) {
        self.fields = (!fields.signals.is_empty()).then_some(fields);
    }

    /// The tick `set` writes at.
    pub(crate) fn cursor(&self) -> Tick {
        self.cursor
    }

    /// The id of the signal at `path`, if declared. One hash lookup.
    pub(crate) fn lookup(&self, path: &str) -> Option<SignalId> {
        self.by_path.get(path).copied()
    }

    /// The declaration of `id`, or `UnknownSignal` (e.g. a handle from another recorder).
    pub(crate) fn decl(&self, id: SignalId) -> Result<&SignalDecl, BuildError> {
        self.signals
            .get(id.index())
            .ok_or(BuildError::UnknownSignal(id))
    }

    /// Whether the signal changes steadily between two values.
    pub(crate) fn set_steady(&mut self, id: SignalId, is_steady: bool) -> Result<(), BuildError> {
        let decl = (self.signals.get_mut(id.index())).ok_or(BuildError::UnknownSignal(id))?;
        decl.steady = Some(is_steady);
        Ok(())
    }

    /// Says what the bits of a signal mean.
    pub(crate) fn set_register(&mut self, id: SignalId, register: &Register) -> Result<(), String> {
        let decl = (self.signals.get_mut(id.index()))
            .ok_or_else(|| BuildError::UnknownSignal(id).to_string())?;
        register.check(decl)?;
        decl.register = Some(register.clone());
        Ok(())
    }

    /// Reals change steadily if nothing else has been said.
    pub(crate) fn make_steady(&mut self) {
        for decl in &mut self.signals {
            if matches!(decl.kind, Kind::Real { .. }) && decl.steady.is_none() {
                decl.steady = Some(true);
            }
        }
    }

    /// Mutable access to a signal's unit, which may change at any time.
    pub(crate) fn unit_mut(&mut self, id: SignalId) -> Result<&mut Option<Box<str>>, BuildError> {
        let decl = (self.signals.get_mut(id.index())).ok_or(BuildError::UnknownSignal(id))?;
        Ok(&mut decl.unit)
    }

    /// Applies a tolerance from `tick` on. It must fit the signal's kind ([`SignalDecl::check_tolerance`]).
    pub(crate) fn set_tolerance(
        &mut self,
        id: SignalId,
        tick: Tick,
        deviation: Deviation,
    ) -> Result<(), BuildError> {
        self.change_tolerance(id, tick, |current| *current = deviation)
    }

    /// The same for only a part of it.
    pub(crate) fn change_tolerance(
        &mut self,
        id: SignalId,
        tick: Tick,
        change: impl FnOnce(&mut Deviation),
    ) -> Result<(), BuildError> {
        let decl = (self.signals.get_mut(id.index())).ok_or(BuildError::UnknownSignal(id))?;
        let before = decl.tolerance.at(tick);
        let mut deviation = before;
        change(&mut deviation);
        if deviation != before {
            decl.tolerance.set_from(tick, deviation);
        }
        Ok(())
    }

    pub(crate) fn timebase(&self) -> Timebase {
        self.timebase
    }

    pub(crate) fn has_values(&self, id: SignalId) -> bool {
        let trace = self.traces.get(id.index());
        trace.is_some_and(|t| !t.is_empty())
    }

    /// Whether the signal has a value before the cursor.
    pub(crate) fn has_past(&self, id: SignalId) -> bool {
        let trace = self.traces.get(id.index());
        trace.is_some_and(|t| t.first().is_some_and(|(tick, _)| *tick < self.cursor))
    }

    /// The values of a real signal that are compared exactly at some tick, as the tolerance is 0 there.
    pub(crate) fn exact_reals(&self, id: SignalId) -> Vec<i64> {
        let tolerance = &self.signals[id.index()].tolerance;
        let trace = &self.traces[id.index()];
        let ends = trace.iter().skip(1).map(|(tick, _)| *tick);
        (trace.iter().zip(ends.chain([Tick(u64::MAX)])))
            .filter_map(|((from, value), end)| match value {
                Value::Real(x) if !tolerance.exact_in(&[*from..end]).is_empty() => Some(*x),
                _ => None,
            })
            .collect()
    }

    /// Changes a real signal to `prec` decimal places, dividing its values and tolerance by
    /// `divisor`. The tolerance must be a multiple of it; values are rounded half to even, and
    /// change points that end up without a change are dropped.
    pub(crate) fn rescale_real(&mut self, id: SignalId, prec: u8, divisor: i64) {
        let decl = &mut self.signals[id.index()];
        debug_assert!(matches!(decl.kind, Kind::Real { .. }));
        decl.kind = Kind::Real { prec };
        decl.tolerance.divide(divisor);
        let trace = &mut self.traces[id.index()];
        for (_, value) in trace.iter_mut() {
            if let Value::Real(x) = value {
                let (q, r) = (x.div_euclid(divisor), x.rem_euclid(divisor));
                let up = r > divisor - r || (r == divisor - r && q % 2 != 0);
                *x = q + i64::from(up);
            }
        }
        trace.dedup_by(|next, kept| next.1 == kept.1);
    }

    /// Declares a signal. Allowed at any time; a late signal is `Undefined` before.
    ///
    /// Checks, in this order: the kind is valid, the tolerance fits it, the path is new, the path is not a group of an
    /// existing signal (`a` after `a.b`), and no group of the path is an existing signal
    /// (`a.b` after `a`). Path hashing happens only here, never in `set`.
    pub(crate) fn declare(&mut self, decl: SignalDecl) -> Result<SignalId, BuildError> {
        decl.kind.validate().map_err(|source| BuildError::Kind {
            path: decl.path.clone(),
            source,
        })?;
        if let Err(message) = decl.check_tolerance() {
            return Err(BuildError::Tolerance {
                path: decl.path,
                message,
            });
        }
        if self.by_path.contains_key(&decl.path) {
            return Err(BuildError::DuplicatePath(decl.path));
        }
        if self.groups.contains(decl.path.as_str()) {
            let prefix = format!("{}.", decl.path);
            let other = self
                .signals
                .iter()
                .map(|d| &d.path)
                .find(|p| p.as_str().starts_with(&prefix))
                .expect("group exists only with a member")
                .clone();
            return Err(BuildError::PathConflict {
                path: decl.path,
                other,
            });
        }
        let conflict = decl
            .path
            .groups()
            .find(|g| self.by_path.contains_key(*g))
            .map(|g| SignalPath::new(g).expect("prefix of a valid path"));
        if let Some(other) = conflict {
            return Err(BuildError::PathConflict {
                path: decl.path,
                other,
            });
        }
        let id = SignalId::from_index(self.signals.len());
        self.groups.extend(decl.path.groups().map(Box::from));
        self.by_path.insert(decl.path.clone(), id);
        self.signals.push(decl);
        self.traces.push(Vec::new());
        Ok(id)
    }

    /// Index of `label` in an enum signal's variants, appending it if new.
    ///
    /// Labels are learned in first-seen order, so indices are not stable across runs; comparing
    /// enum values must therefore go by label, never by index.
    pub(crate) fn intern_variant(&mut self, id: SignalId, label: &str) -> Result<u32, BuildError> {
        let decl = self
            .signals
            .get_mut(id.index())
            .ok_or(BuildError::UnknownSignal(id))?;
        let Kind::Enum { variants } = &mut decl.kind else {
            return Err(BuildError::NotEnum(decl.path.clone()));
        };
        let index = if let Some(i) = variants.iter().position(|v| &**v == label) {
            i
        } else {
            validate_label(label).map_err(|source| BuildError::Kind {
                path: decl.path.clone(),
                source,
            })?;
            variants.push(label.into());
            variants.len() - 1
        };
        Ok(u32::try_from(index).expect("more than u32::MAX variants"))
    }

    /// Moves the cursor to `to`. Advancing to the current tick is a no-op; going back is
    /// `TickBackwards`.
    pub(crate) fn advance(&mut self, to: Tick) -> Result<(), BuildError> {
        if to < self.cursor {
            return Err(BuildError::TickBackwards {
                from: self.cursor,
                to,
            });
        }
        self.cursor = to;
        Ok(())
    }

    /// Sets a signal's value at the cursor. `O(1)` amortized: compares with the last change point
    /// only.
    ///
    /// - Equal to the current value → [`SetOutcome::Unchanged`], nothing stored.
    /// - No change point at the cursor yet → push one, [`SetOutcome::Changed`].
    /// - A change point at the cursor exists (second write within a tick) → replace it,
    ///   [`SetOutcome::Replaced`]. If the new value equals the value from *before* this tick, the
    ///   change point is removed instead: `on` is `false`, at tick 5 set `true` then `false` →
    ///   no change at tick 5.
    ///
    /// Errors: unknown signal, or the value doesn't fit the signal's kind.
    pub(crate) fn set(&mut self, id: SignalId, value: Value) -> Result<SetOutcome, BuildError> {
        let decl = self.decl(id)?;
        value
            .check_fits(&decl.kind)
            .map_err(|source| BuildError::Value {
                path: decl.path.clone(),
                source,
            })?;
        let cursor = self.cursor;
        let trace = &mut self.traces[id.index()];
        let n = trace.len();
        match trace.last() {
            Some((tick, pending)) if *tick == cursor => {
                if *pending == value {
                    return Ok(SetOutcome::Unchanged);
                }
                let before = if n >= 2 { &trace[n - 2].1 } else { &UNDEFINED };
                if *before == value {
                    trace.pop();
                } else {
                    trace[n - 1].1 = value;
                }
                Ok(SetOutcome::Replaced)
            }
            last => {
                let current = last.map_or(&UNDEFINED, |(_, v)| v);
                if *current == value {
                    Ok(SetOutcome::Unchanged)
                } else {
                    trace.push((cursor, value));
                    Ok(SetOutcome::Changed)
                }
            }
        }
    }

    /// Finishes the recording covering `[0, end)`. `end` must be after every change point.
    ///
    /// In debug builds, re-verifies the result with `Recording::check_invariants`.
    pub(crate) fn finish(self, end: Tick) -> Result<Recording, BuildError> {
        let last_change = self
            .traces
            .iter()
            .filter_map(|t| t.last().map(|(tick, _)| *tick))
            .chain(self.log.last().map(|entry| entry.tick))
            .chain(self.messages.last().map(|message| message.tick))
            .chain(self.messages.iter().filter_map(|message| message.arrived))
            .max();
        if let Some(last_change) = last_change
            && end <= last_change
        {
            return Err(BuildError::EndTooEarly { end, last_change });
        }
        if let Some(path) = &self.over {
            let decl = self.signals.iter().find(|decl| decl.path == *path);
            if decl.is_none_or(|decl| decl.kind.decimals().is_none()) {
                return Err(BuildError::Over(path.clone()));
            }
        }
        let recording = Recording {
            timebase: self.timebase,
            over: self.over,
            step: self.step,
            time_tolerance: self.time_tolerance,
            zero: self.zero,
            end,
            signals: self.signals,
            traces: self
                .traces
                .into_iter()
                .map(|changes| Trace { changes })
                .collect(),
            log: self.log,
            messages: self.messages,
            fields: self.fields.map(Box::new),
            alignment: None,
            parts: super::Parts::default(),
        };
        debug_assert_eq!(recording.check_invariants(), Ok(()));
        Ok(recording)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str) -> SignalPath {
        SignalPath::new(p).unwrap()
    }

    fn bool_decl(p: &str) -> SignalDecl {
        SignalDecl::new(path(p), Kind::Bool)
    }

    fn builder() -> RecordingBuilder {
        RecordingBuilder::new(Timebase::ticks())
    }

    #[test]
    fn only_numbers_have_a_tolerance() {
        let mut b = builder();
        let mut on = bool_decl("on");
        on.tolerance.set_from(Tick(0), Deviation::of_units(1));
        assert_eq!(
            b.declare(on).unwrap_err().to_string(),
            "signal `on`: only numbers have a tolerance, this one is bool"
        );
        let mut raw = SignalDecl::new(
            path("raw"),
            Kind::Int {
                signed: false,
                bits: 16,
            },
        );
        raw.tolerance.set_from(Tick(0), Deviation::of_units(-1));
        assert_eq!(
            b.declare(raw.clone()).unwrap_err().to_string(),
            "signal `raw`: negative tolerance"
        );
        raw.tolerance.set_from(Tick(0), Deviation::of_units(1));
        assert!(b.declare(raw).is_ok());
    }

    #[test]
    fn conflicts_name_the_first_signal_of_the_group() {
        let mut b = builder();
        for p in ["a.b", "a.c", "a.d"] {
            b.declare(bool_decl(p)).unwrap();
        }
        assert_eq!(
            b.declare(bool_decl("a")),
            Err(BuildError::PathConflict {
                path: path("a"),
                other: path("a.b")
            })
        );
    }

    #[test]
    fn rescaling_rounds_and_drops_lost_changes() {
        let mut b = builder();
        let decl = SignalDecl::new(path("d"), Kind::Real { prec: 3 });
        let d = b.declare(decl).unwrap();
        for (t, v) in (0..).zip([1000, 1001, 2500, 3500, 3501]) {
            b.advance(Tick(t)).unwrap();
            b.set(d, Value::Real(v)).unwrap();
        }
        b.rescale_real(d, 0, 1000);
        let w = b.finish(Tick(5)).unwrap();
        assert_eq!(
            w.trace(d).changes(),
            [
                (Tick(0), Value::Real(1)),
                (Tick(2), Value::Real(2)),
                (Tick(3), Value::Real(4)),
            ]
        );
    }

    #[test]
    fn same_tick_revert_removes_change_point() {
        let mut b = builder();
        let on = b.declare(bool_decl("on")).unwrap();
        assert_eq!(b.set(on, Value::Bool(false)), Ok(SetOutcome::Changed));
        b.advance(Tick(5)).unwrap();
        assert_eq!(b.set(on, Value::Bool(true)), Ok(SetOutcome::Changed));
        assert_eq!(b.set(on, Value::Bool(false)), Ok(SetOutcome::Replaced));
        let w = b.finish(Tick(10)).unwrap();
        assert_eq!(w.trace(on).changes(), [(Tick(0), Value::Bool(false))]);
    }

    #[test]
    fn same_tick_overwrite_replaces() {
        let mut b = builder();
        let n = b
            .declare(SignalDecl::new(
                path("n"),
                Kind::Int {
                    signed: true,
                    bits: 8,
                },
            ))
            .unwrap();
        b.set(n, Value::Int(1)).unwrap();
        assert_eq!(b.set(n, Value::Int(2)), Ok(SetOutcome::Replaced));
        assert_eq!(b.set(n, Value::Int(2)), Ok(SetOutcome::Unchanged));
        let w = b.finish(Tick(1)).unwrap();
        assert_eq!(w.trace(n).changes(), [(Tick(0), Value::Int(2))]);
    }

    #[test]
    fn undefined_at_tick_zero_is_unchanged() {
        let mut b = builder();
        let on = b.declare(bool_decl("on")).unwrap();
        assert_eq!(b.set(on, Value::Undefined), Ok(SetOutcome::Unchanged));
        let w = b.finish(Tick(0)).unwrap();
        assert_eq!(w.trace(on).changes(), []);
    }

    #[test]
    fn late_declaration_is_undefined_before() {
        let mut b = builder();
        b.advance(Tick(10)).unwrap();
        let on = b.declare(bool_decl("on")).unwrap();
        b.set(on, Value::Bool(true)).unwrap();
        let w = b.finish(Tick(11)).unwrap();
        assert_eq!(w.value_at(on, Tick(9)), &Value::Undefined);
        assert_eq!(w.value_at(on, Tick(10)), &Value::Bool(true));
    }

    #[test]
    fn duplicate_path() {
        let mut b = builder();
        b.declare(bool_decl("a")).unwrap();
        assert_eq!(
            b.declare(bool_decl("a")),
            Err(BuildError::DuplicatePath(path("a")))
        );
    }

    #[test]
    fn leaf_group_conflict_signal_first() {
        let mut b = builder();
        b.declare(bool_decl("a.b")).unwrap();
        assert_eq!(
            b.declare(bool_decl("a.b.c")),
            Err(BuildError::PathConflict {
                path: path("a.b.c"),
                other: path("a.b")
            })
        );
    }

    #[test]
    fn leaf_group_conflict_group_first() {
        let mut b = builder();
        b.declare(bool_decl("a.b.c")).unwrap();
        assert_eq!(
            b.declare(bool_decl("a.b")),
            Err(BuildError::PathConflict {
                path: path("a.b"),
                other: path("a.b.c")
            })
        );
        // Siblings sharing a group are fine.
        assert!(b.declare(bool_decl("a.b.d")).is_ok());
    }

    #[test]
    fn invalid_kind() {
        let mut b = builder();
        let err = b
            .declare(SignalDecl::new(path("r"), Kind::Real { prec: 10 }))
            .unwrap_err();
        assert!(matches!(
            err,
            BuildError::Kind {
                source: KindError::Prec(10),
                ..
            }
        ));
    }

    #[test]
    fn intern_variant_dedupes_and_appends() {
        let mut b = builder();
        let s = b
            .declare(SignalDecl::new(
                path("s"),
                Kind::Enum {
                    variants: vec!["Idle".into()],
                },
            ))
            .unwrap();
        assert_eq!(b.intern_variant(s, "Run"), Ok(1));
        assert_eq!(b.intern_variant(s, "Idle"), Ok(0));
        assert_eq!(b.intern_variant(s, "Run"), Ok(1));
        assert!(b.intern_variant(s, "").is_err());
        let on = b.declare(bool_decl("on")).unwrap();
        assert_eq!(
            b.intern_variant(on, "A"),
            Err(BuildError::NotEnum(path("on")))
        );
    }

    #[test]
    fn tick_backwards() {
        let mut b = builder();
        b.advance(Tick(5)).unwrap();
        b.advance(Tick(5)).unwrap();
        assert_eq!(
            b.advance(Tick(4)),
            Err(BuildError::TickBackwards {
                from: Tick(5),
                to: Tick(4)
            })
        );
    }

    #[test]
    fn end_must_be_after_last_change() {
        let mut b = builder();
        let on = b.declare(bool_decl("on")).unwrap();
        b.advance(Tick(3)).unwrap();
        b.set(on, Value::Bool(true)).unwrap();
        let b2 = {
            let mut b2 = builder();
            let on = b2.declare(bool_decl("on")).unwrap();
            b2.advance(Tick(3)).unwrap();
            b2.set(on, Value::Bool(true)).unwrap();
            b2
        };
        assert_eq!(
            b.finish(Tick(3)),
            Err(BuildError::EndTooEarly {
                end: Tick(3),
                last_change: Tick(3)
            })
        );
        assert_eq!(b2.finish(Tick(4)).unwrap().end(), Tick(4));
    }

    #[test]
    fn empty_recording() {
        let w = builder().finish(Tick(0)).unwrap();
        assert_eq!(w.signals(), []);
        assert_eq!(w.end(), Tick(0));
    }

    #[test]
    fn large_ticks() {
        let mut b = builder();
        let on = b.declare(bool_decl("on")).unwrap();
        b.advance(Tick(u64::MAX - 1)).unwrap();
        b.set(on, Value::Bool(true)).unwrap();
        let w = b.finish(Tick(u64::MAX)).unwrap();
        assert_eq!(w.value_at(on, Tick(u64::MAX - 2)), &Value::Undefined);
        assert_eq!(w.value_at(on, Tick(u64::MAX - 1)), &Value::Bool(true));
    }

    #[test]
    fn value_must_fit_kind() {
        let mut b = builder();
        let on = b.declare(bool_decl("on")).unwrap();
        assert!(matches!(
            b.set(on, Value::Int(1)),
            Err(BuildError::Value { .. })
        ));
        assert_eq!(
            b.set(SignalId::from_index(7), Value::Bool(true)),
            Err(BuildError::UnknownSignal(SignalId::from_index(7)))
        );
    }

    /// Model-based test: random operation sequences run against the builder and a dense model
    /// that stores every signal's value at every tick.
    mod model {
        use proptest::collection::vec;
        use proptest::prelude::*;

        use super::super::*;

        const NAMES: [&str; 5] = ["a", "b", "a.b", "a.c", "c"];
        const LABELS: [&str; 3] = ["A", "B", ""];

        fn kind(i: usize) -> Kind {
            match i {
                0 => Kind::Bool,
                1 => Kind::Int {
                    signed: true,
                    bits: 2,
                },
                2 => Kind::Enum {
                    variants: vec!["A".into()],
                },
                3 => Kind::Real { prec: 1 },
                4 => Kind::Text,
                _ => Kind::Real { prec: 10 }, // invalid
            }
        }

        #[derive(Debug, Clone)]
        enum Op {
            Declare { name: usize, kind: usize },
            Advance(i8),
            Set { sig: usize, value: Value },
            Intern { sig: usize, label: usize },
        }

        /// Tiny value domains, so repeats and same-tick reverts happen constantly.
        fn value() -> impl Strategy<Value = Value> {
            prop_oneof![
                Just(Value::Undefined),
                any::<bool>().prop_map(Value::Bool),
                (-3i128..=2).prop_map(Value::Int),
                (0u32..3).prop_map(Value::Enum),
                (0i64..3).prop_map(Value::Real),
                prop::sample::select(vec!["", "x"]).prop_map(|s| Value::Text(s.into())),
            ]
        }

        fn op() -> impl Strategy<Value = Op> {
            prop_oneof![
                2 => (0..NAMES.len(), 0..6usize).prop_map(|(name, kind)| Op::Declare { name, kind }),
                3 => (-1i8..=2).prop_map(Op::Advance),
                8 => (0..6usize, value()).prop_map(|(sig, value)| Op::Set { sig, value }),
                1 => (0..6usize, 0..LABELS.len()).prop_map(|(sig, label)| Op::Intern { sig, label }),
            ]
        }

        #[derive(Default)]
        struct Model {
            names: Vec<&'static str>,
            kinds: Vec<Kind>,
            cursor: u64,
            cur: Vec<Value>,
            before: Vec<Value>,
            /// `dense[s][t]` for finished ticks `t < cursor`.
            dense: Vec<Vec<Value>>,
        }

        impl Model {
            fn fits(kind: &Kind, v: &Value) -> bool {
                match (kind, v) {
                    (_, Value::Undefined)
                    | (Kind::Bool, Value::Bool(_))
                    | (Kind::Real { .. }, Value::Real(_))
                    | (Kind::Text, Value::Text(_)) => true,
                    (Kind::Int { .. }, Value::Int(i)) => (-2..=1).contains(i),
                    (Kind::Enum { variants }, Value::Enum(i)) => (*i as usize) < variants.len(),
                    _ => false,
                }
            }

            fn declare(&mut self, name: &'static str, kind: Kind) -> Result<usize, &'static str> {
                if matches!(kind, Kind::Real { prec } if prec > 9) {
                    return Err("kind");
                }
                if self.names.contains(&name) {
                    return Err("duplicate");
                }
                let conflict = self.names.iter().any(|n| {
                    name.starts_with(&format!("{n}.")) || n.starts_with(&format!("{name}."))
                });
                if conflict {
                    return Err("conflict");
                }
                self.names.push(name);
                self.kinds.push(kind);
                self.cur.push(Value::Undefined);
                self.before.push(Value::Undefined);
                self.dense.push(vec![
                    Value::Undefined;
                    usize::try_from(self.cursor).unwrap()
                ]);
                Ok(self.names.len() - 1)
            }

            fn advance(&mut self, to: u64) -> Result<(), &'static str> {
                if to < self.cursor {
                    return Err("backwards");
                }
                for (s, series) in self.dense.iter_mut().enumerate() {
                    for _ in self.cursor..to {
                        series.push(self.cur[s].clone());
                    }
                }
                if to > self.cursor {
                    self.before.clone_from(&self.cur);
                }
                self.cursor = to;
                Ok(())
            }

            fn set(&mut self, sig: usize, v: &Value) -> Result<SetOutcome, &'static str> {
                if sig >= self.names.len() {
                    return Err("unknown");
                }
                if !Self::fits(&self.kinds[sig], v) {
                    return Err("value");
                }
                let outcome = if *v == self.cur[sig] {
                    SetOutcome::Unchanged
                } else if self.cur[sig] != self.before[sig] {
                    SetOutcome::Replaced
                } else {
                    SetOutcome::Changed
                };
                self.cur[sig] = v.clone();
                Ok(outcome)
            }

            fn intern(&mut self, sig: usize, label: &str) -> Result<u32, &'static str> {
                if sig >= self.names.len() {
                    return Err("unknown");
                }
                let Kind::Enum { variants } = &mut self.kinds[sig] else {
                    return Err("not_enum");
                };
                if let Some(i) = variants.iter().position(|v| &**v == label) {
                    return Ok(u32::try_from(i).unwrap());
                }
                if label.is_empty() {
                    return Err("kind");
                }
                variants.push(label.into());
                Ok(u32::try_from(variants.len() - 1).unwrap())
            }

            /// Value series up to and including the cursor tick.
            fn series(&self, sig: usize) -> Vec<Value> {
                let mut s = self.dense[sig].clone();
                s.push(self.cur[sig].clone());
                s
            }

            fn last_change(&self) -> Option<u64> {
                (0..self.names.len())
                    .filter_map(|sig| {
                        let series = self.series(sig);
                        (0..series.len())
                            .rev()
                            .find(|&t| {
                                let prev = if t == 0 {
                                    &Value::Undefined
                                } else {
                                    &series[t - 1]
                                };
                                series[t] != *prev
                            })
                            .map(|t| u64::try_from(t).unwrap())
                    })
                    .max()
            }

            fn value_at(&self, sig: usize, t: u64) -> Value {
                if t > self.cursor {
                    self.cur[sig].clone()
                } else {
                    self.series(sig)[usize::try_from(t).unwrap()].clone()
                }
            }
        }

        fn tag(e: &BuildError) -> &'static str {
            match e {
                BuildError::DuplicatePath(_) => "duplicate",
                BuildError::PathConflict { .. } => "conflict",
                BuildError::Kind { .. } => "kind",
                BuildError::Tolerance { .. } => "tolerance",
                BuildError::UnknownSignal(_) => "unknown",
                BuildError::Value { .. } => "value",
                BuildError::NotEnum(_) => "not_enum",
                BuildError::Over(_) => "over",
                BuildError::TickBackwards { .. } => "backwards",
                BuildError::EndTooEarly { .. } => "end",
                BuildError::Log(_) => "log",
                BuildError::Arrived { .. } => "arrived",
                BuildError::UnknownMessage => "unknown_message",
                BuildError::Message { .. } => "message",
            }
        }

        proptest! {
            #[test]
            fn builder_matches_model(ops in vec(op(), 0..80), end_delta in -2i8..=2) {
                let mut b = RecordingBuilder::new(Timebase::ticks());
                let mut m = Model::default();
                for op in &ops {
                    match op {
                        Op::Declare { name, kind: k } => {
                            let got = b.declare(SignalDecl::new(SignalPath::new(NAMES[*name]).unwrap(), kind(*k)));
                            let want = m.declare(NAMES[*name], kind(*k));
                            prop_assert_eq!(got.map(SignalId::index).map_err(|e| tag(&e)), want, "{:?}", op);
                        }
                        Op::Advance(delta) => {
                            let to = b.cursor().0.saturating_add_signed(i64::from(*delta));
                            let got = b.advance(Tick(to)).map_err(|e| tag(&e));
                            prop_assert_eq!(got, m.advance(to), "{:?}", op);
                        }
                        Op::Set { sig, value } => {
                            let got = b.set(SignalId::from_index(*sig), value.clone()).map_err(|e| tag(&e));
                            prop_assert_eq!(got, m.set(*sig, value), "{:?}", op);
                        }
                        Op::Intern { sig, label } => {
                            let got = b.intern_variant(SignalId::from_index(*sig), LABELS[*label]).map_err(|e| tag(&e));
                            prop_assert_eq!(got, m.intern(*sig, LABELS[*label]), "{:?}", op);
                        }
                    }
                }

                let end = m.cursor.saturating_add_signed(i64::from(end_delta));
                let result = b.finish(Tick(end));
                if m.last_change().is_some_and(|last| end <= last) {
                    prop_assert_eq!(result.map(|_| ()).map_err(|e| tag(&e)), Err("end"));
                    return Ok(());
                }
                let w = result.map_err(|e| TestCaseError::fail(e.to_string()))?;
                prop_assert_eq!(w.check_invariants(), Ok(()));
                for sig in 0..m.names.len() {
                    for t in 0..=m.cursor + 2 {
                        prop_assert_eq!(
                            w.value_at(SignalId::from_index(sig), Tick(t)),
                            &m.value_at(sig, t),
                            "signal {} at {}", m.names[sig], t
                        );
                    }
                }
            }
        }
    }
}
