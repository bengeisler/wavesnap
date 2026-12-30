//! Markers and rulers: labelled points and distances on the time axis, attached to signal
//! edges instead of fixed ticks, so they always match the recorded data.

use std::fmt;
use std::ops::Range;

use crate::recording::Recording;
use crate::signal::SignalId;
use crate::time::Tick;
use crate::value::Value;

/// A signal edge for [`Recorder::marker`](crate::Recorder::marker) and
/// [`Recorder::ruler`](crate::Recorder::ruler). It occurs at every change of the signal that
/// matches, except changes from undefined: those are not edges.
///
/// ```
/// use wavesnap::Event;
///
/// let on = Event::rise("pump.on");
/// let off = Event::fall("pump.on");
/// let any = Event::change("pump.level");
/// let running = Event::becomes("pump.state", "Running");
/// let full = Event::becomes("pump.level", 100);
/// assert_eq!(running.to_string(), "pump.state=Running");
/// assert_eq!(on.to_string(), "pump.on:rise");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub(crate) path: String,
    pub(crate) edge: EdgeSpec,
}

/// An edge as given by the user; [`Becomes`](EdgeSpec::Becomes) holds the value as text until
/// the signal's kind is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EdgeSpec {
    Rise,
    Fall,
    Change,
    Becomes(String),
}

impl Event {
    /// A bool signal turning on.
    #[must_use]
    pub fn rise(path: &str) -> Self {
        Self::new(path, EdgeSpec::Rise)
    }

    /// A bool signal turning off.
    #[must_use]
    pub fn fall(path: &str) -> Self {
        Self::new(path, EdgeSpec::Fall)
    }

    /// Any change of a signal.
    #[must_use]
    pub fn change(path: &str) -> Self {
        Self::new(path, EdgeSpec::Change)
    }

    /// A signal changing to `value`: a bool, a number, an enum label or a text. A real can't have
    /// more decimals than the signal; a [`Duration`](std::time::Duration) sampled without unit is
    /// given in the unit it is recorded in (see the snapshot file).
    ///
    /// ```
    /// use wavesnap::{Event, Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let (on, level) = (rec.bool("on"), rec.real("level", 2));
    /// rec.marker("started", Event::becomes("on", true));
    /// rec.marker("half full", Event::becomes("level", 0.5));
    /// rec.set(on, true);
    /// rec.set(level, 0.5);
    /// let _ = rec.finish();
    /// ```
    #[must_use]
    pub fn becomes(path: &str, value: impl fmt::Display) -> Self {
        Self::new(path, EdgeSpec::Becomes(value.to_string()))
    }

    fn new(path: &str, edge: EdgeSpec) -> Self {
        Self {
            path: path.to_owned(),
            edge,
        }
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.edge {
            EdgeSpec::Rise => write!(f, "{}:rise", self.path),
            EdgeSpec::Fall => write!(f, "{}:fall", self.path),
            EdgeSpec::Change => write!(f, "{}:change", self.path),
            EdgeSpec::Becomes(value) => write!(f, "{}={value}", self.path),
        }
    }
}

/// A resolved edge of a signal in a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Trigger {
    pub(crate) id: SignalId,
    pub(crate) edge: Edge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Edge {
    Rise,
    Fall,
    Change,
    Becomes(Value),
}

/// A marker or ruler of a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Annotation {
    pub(crate) label: Box<str>,
    pub(crate) kind: AnnotationKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AnnotationKind {
    /// A labelled line at every occurrence.
    Marker(Trigger),
    /// The distance from each occurrence of the first trigger to the next one of the second.
    Ruler(Trigger, Trigger),
}

/// Where `trigger` occurs in `w`.
pub(crate) fn occurrences(w: &Recording, trigger: &Trigger) -> Vec<Tick> {
    let changes = w.trace(trigger.id).changes();
    changes
        .iter()
        .enumerate()
        .filter(|&(i, (_, value))| {
            let before = i.checked_sub(1).map(|j| &changes[j].1);
            let edge = before.is_some_and(|b| !b.is_undefined()) && !value.is_undefined();
            edge && match &trigger.edge {
                Edge::Rise => *value == Value::Bool(true),
                Edge::Fall => *value == Value::Bool(false),
                Edge::Change => true,
                Edge::Becomes(target) => value == target,
            }
        })
        .map(|(_, (tick, _))| *tick)
        .collect()
}

/// A ruler's measurements: from each occurrence of `from` to the first occurrence of `to` at or
/// after it (after it, if both are the same trigger), unless `from` occurs again first.
pub(crate) fn measure(w: &Recording, from: &Trigger, to: &Trigger) -> Vec<Range<Tick>> {
    let starts = occurrences(w, from);
    let ends = occurrences(w, to);
    let same = from == to;
    starts
        .iter()
        .enumerate()
        .filter_map(|(i, &start)| {
            let next = starts.get(i + 1).copied().unwrap_or(Tick(u64::MAX));
            let before = |&end: &Tick| if same { end <= start } else { end < start };
            ends.get(ends.partition_point(before))
                .copied()
                .filter(|&end| end < next || (same && end == next))
                .map(|end| start..end)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Recorder, Timebase};

    /// `on` is 0 1 1 0 1 0 0 1 (ticks 0..8), `n` counts 0 1 2 0 1 2 0 1.
    fn recording() -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        let n = rec.int::<u8>("n");
        for (t, (b, v)) in [
            (0, 0),
            (1, 1),
            (1, 2),
            (0, 0),
            (1, 1),
            (0, 2),
            (0, 0),
            (1, 1),
        ]
        .into_iter()
        .enumerate()
        {
            rec.tick(t as u64);
            rec.set(on, b == 1);
            rec.set(n, v);
        }
        rec.finish()
    }

    fn trigger(w: &Recording, path: &str, edge: Edge) -> Trigger {
        Trigger {
            id: w.lookup(path).unwrap(),
            edge,
        }
    }

    fn ticks(ts: &[u64]) -> Vec<Tick> {
        ts.iter().map(|&t| Tick(t)).collect()
    }

    #[test]
    fn occurrences_skip_the_first_value() {
        let w = recording();
        let at = |path, edge| occurrences(&w, &trigger(&w, path, edge));
        assert_eq!(at("on", Edge::Rise), ticks(&[1, 4, 7]));
        assert_eq!(at("on", Edge::Fall), ticks(&[3, 5]));
        assert_eq!(at("on", Edge::Change), ticks(&[1, 3, 4, 5, 7]));
        assert_eq!(at("n", Edge::Becomes(Value::Int(0))), ticks(&[3, 6]));
    }

    #[test]
    fn rulers_pair_each_start_with_the_next_end_before_the_next_start() {
        let w = recording();
        let measure = |from, to| measure(&w, &from, &to);
        let rise = || trigger(&w, "on", Edge::Rise);
        let fall = || trigger(&w, "on", Edge::Fall);
        assert_eq!(
            measure(rise(), fall()),
            [Tick(1)..Tick(3), Tick(4)..Tick(5)]
        );
        // Same trigger: from one occurrence to the next.
        assert_eq!(
            measure(rise(), rise()),
            [Tick(1)..Tick(4), Tick(4)..Tick(7)]
        );
        // `n` becomes 2 at 2 and 5; a fall at the same tick counts.
        let two = trigger(&w, "n", Edge::Becomes(Value::Int(2)));
        assert_eq!(measure(two, fall()), [Tick(2)..Tick(3), Tick(5)..Tick(5)]);
    }
}
