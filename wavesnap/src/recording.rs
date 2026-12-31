//! Immutable recording data.
//!
//! [`Recording`] is the read-only result. The crate-private [`builder`] is the only way to create
//! one, and owns all invariants.

#[cfg(test)]
pub(crate) mod arbitrary;
pub(crate) mod builder;

use std::collections::{HashMap, HashSet};

use crate::signal::{Kind, SignalDecl, SignalId};
use crate::time::{Tick, Timebase};
use crate::value::{UNDEFINED, Value};

/// Recorded signals over time. Built by [`Recorder`](crate::Recorder), or parsed from a
/// snapshot file.
///
/// A recording covers the ticks `[0, end)`. Each signal has a declaration ([`SignalDecl`]) and a
/// [`Trace`] of change points, both in declaration order.
///
/// # Canonical form
///
/// Every recording satisfies these invariants, so one signal history has exactly one
/// representation:
///
/// - signal paths are unique, and no path is also a group of another (`a` and `a.b`)
/// - kinds are valid ([`Kind`] limits, [`MAX_PREC`](crate::MAX_PREC))
/// - per trace: ticks strictly increasing, all before `end`
/// - per trace: no value equals its predecessor; the first change is not `Undefined`
///   (every signal implicitly starts [`Value::Undefined`] at tick 0)
/// - every value fits its signal's kind; only ints and reals have a tolerance
/// - log entries are in order, all before `end`
///
/// `==` compares everything, including tolerances and the order of signals and enum labels. For what
/// a snapshot test compares, see [`diff()`](crate::diff()).
///
/// ```
/// use wavesnap::{Recorder, Tick, Timebase, Value};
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
    end: Tick,
    signals: Vec<SignalDecl>,
    traces: Vec<Trace>,
    log: Vec<LogEntry>,
}

/// A log entry: what happened at a tick, see [`Recording::log`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LogEntry {
    /// When.
    pub tick: Tick,
    /// What; one line.
    pub text: Box<str>,
}

/// The change points of one signal: `(tick, new value)`, strictly increasing ticks.
///
/// Between change points the value holds (sample-and-hold). Before the first change point it is
/// [`Value::Undefined`].
///
/// ```
/// use wavesnap::{Recorder, Tick, Timebase, Value};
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
/// assert_eq!(trace.value_at(Tick(5)), &Value::Int(20));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Trace {
    changes: Vec<(Tick, Value)>,
}

impl Trace {
    /// Change points, strictly increasing ticks.
    #[must_use]
    pub fn changes(&self) -> &[(Tick, Value)] {
        &self.changes
    }

    /// The value at `tick` (sample-and-hold). Binary search, `O(log n)`.
    ///
    /// Ticks at or after the recording's end return the last value.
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

impl Recording {
    /// How ticks map to real time.
    #[must_use]
    pub fn timebase(&self) -> Timebase {
        self.timebase
    }

    /// Exclusive end: the recording covers `[0, end)`.
    ///
    /// Stored explicitly, so a quiet stretch after the last change still counts: a recording that
    /// ends at tick 100 differs from one ending at tick 50, even with identical changes.
    #[must_use]
    pub fn end(&self) -> Tick {
        self.end
    }

    /// What happened, as text at ticks, such as alarms and operator commands: in order, ticks
    /// never decreasing, several per tick possible. Added with
    /// [`Recorder::log`](crate::Recorder::log).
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

    /// Signal declarations in declaration order. Index `i` belongs to `SignalId` with index `i`.
    #[must_use]
    pub fn signals(&self) -> &[SignalDecl] {
        &self.signals
    }

    /// Ids of all signals in declaration order.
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

    /// Declaration of a signal.
    ///
    /// # Panics
    /// If `id` does not belong to this recording.
    #[must_use]
    pub fn decl(&self, id: SignalId) -> &SignalDecl {
        &self.signals[id.index()]
    }

    /// Change points of a signal.
    ///
    /// # Panics
    /// If `id` does not belong to this recording.
    #[must_use]
    pub fn trace(&self, id: SignalId) -> &Trace {
        &self.traces[id.index()]
    }

    /// Finds a signal by path. Linear search.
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
            .map(SignalId::from_index)
    }

    /// The value of a signal at `tick`. Shorthand for `self.trace(id).value_at(tick)`.
    ///
    /// # Panics
    /// If `id` does not belong to this recording.
    #[must_use]
    pub fn value_at(&self, id: SignalId, tick: Tick) -> &Value {
        self.trace(id).value_at(tick)
    }

    /// The same recording with the signals and enum labels in the order of `other`, as far as it has
    /// them. Snapshot files don't have an order, but pictures do.
    pub(crate) fn arranged_like(&self, other: &Recording) -> Recording {
        self.arranged(&other.signals)
    }

    /// The same with the order of these declarations.
    pub(crate) fn arranged(&self, like: &[SignalDecl]) -> Recording {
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
            ..*self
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
                value
                    .check_fits(&decl.kind)
                    .map_err(|e| format!("{}: {e} at {tick}", decl.path))?;
                prev_value = value;
                prev_tick = Some(*tick);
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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
