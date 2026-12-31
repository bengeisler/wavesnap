//! Edges of signals, and the markers and rulers of a [`Plot`](crate::Plot) attached to them.
//!
//! A view names edges, not ticks, so markers and rulers always match the recording. An [`Edge`] is
//! looked up in a recording when that is drawn ([`resolve`]).

use std::fmt;
use std::ops::Range;

use crate::recording::Recording;
use crate::signal::{Kind, SignalId};
use crate::time::Tick;
use crate::value::{Value, value_from_text};

/// A change of a signal, for [`Plot::marker`](crate::Plot::marker) and
/// [`Plot::ruler`](crate::Plot::ruler). It occurs at every change that matches, except changes from
/// undefined.
///
/// ```
/// use wavesnap::Edge;
///
/// let on = Edge::rise("pump.on");
/// let off = Edge::fall("pump.on");
/// let any = Edge::change("pump.level");
/// let running = Edge::becomes("pump.state", "Running");
/// let full = Edge::becomes("pump.level", 100);
/// assert_eq!(running.to_string(), "pump.state=Running");
/// assert_eq!(on.to_string(), "pump.on:rise");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    path: String,
    on: Condition,
}

/// What has to happen. [`Becomes`](Condition::Becomes) holds the value as text until the signal's
/// kind is known.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Condition {
    Rise,
    Fall,
    Change,
    Becomes(String),
}

impl Edge {
    /// A bool signal turning on.
    #[must_use]
    pub fn rise(path: &str) -> Self {
        Self::new(path, Condition::Rise)
    }

    /// A bool signal turning off.
    #[must_use]
    pub fn fall(path: &str) -> Self {
        Self::new(path, Condition::Fall)
    }

    /// Any change of a signal.
    #[must_use]
    pub fn change(path: &str) -> Self {
        Self::new(path, Condition::Change)
    }

    /// A signal changing to `value`: a bool, a number, an enum label or a text. A real can't have
    /// more decimals than the signal; a [`Duration`](std::time::Duration) sampled without unit is
    /// given in the unit it is recorded in (see the snapshot file).
    ///
    /// ```
    /// use wavesnap::{Edge, Plot};
    ///
    /// let plot = Plot::all()
    ///     .marker("started", Edge::becomes("on", true))
    ///     .marker("half full", Edge::becomes("level", 0.5));
    /// ```
    #[must_use]
    pub fn becomes(path: &str, value: impl fmt::Display) -> Self {
        Self::new(path, Condition::Becomes(value.to_string()))
    }

    /// As fields of a [review file](crate::review).
    pub(crate) fn fields(&self) -> [&str; 3] {
        let (on, value) = match &self.on {
            Condition::Rise => ("rise", ""),
            Condition::Fall => ("fall", ""),
            Condition::Change => ("change", ""),
            Condition::Becomes(value) => ("becomes", value.as_str()),
        };
        [on, &self.path, value]
    }

    pub(crate) fn from_fields([on, path, value]: [&str; 3]) -> Option<Self> {
        Some(match on {
            "rise" => Self::rise(path),
            "fall" => Self::fall(path),
            "change" => Self::change(path),
            "becomes" => Self::becomes(path, value),
            _ => return None,
        })
    }

    fn new(path: &str, on: Condition) -> Self {
        Self {
            path: path.to_owned(),
            on,
        }
    }
}

impl fmt::Display for Edge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.on {
            Condition::Rise => write!(f, "{}:rise", self.path),
            Condition::Fall => write!(f, "{}:fall", self.path),
            Condition::Change => write!(f, "{}:change", self.path),
            Condition::Becomes(value) => write!(f, "{}={value}", self.path),
        }
    }
}

/// An [`Edge`] looked up in a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Trigger {
    id: SignalId,
    on: On,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum On {
    Rise,
    Fall,
    Change,
    Becomes(Value),
    /// The signal never has this value.
    Never,
}

/// A marker or ruler of a plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Annotation {
    pub(crate) label: Box<str>,
    pub(crate) kind: AnnotationKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AnnotationKind {
    /// A labelled line at every occurrence.
    Marker(Edge),
    /// The distance from each occurrence of the first edge to the next one of the second.
    Ruler(Edge, Edge),
}

/// Looks up `edge` in `w`, or says why it doesn't fit: there is no such signal, or it has another
/// kind.
pub(crate) fn resolve(w: &Recording, edge: &Edge) -> Result<Trigger, String> {
    let id = w
        .lookup(&edge.path)
        .ok_or_else(|| format!("there is no signal `{}`", edge.path))?;
    let kind = &w.decl(id).kind;
    let on = match &edge.on {
        Condition::Rise | Condition::Fall if *kind != Kind::Bool => {
            return Err(format!(
                "rise and fall need a bool signal, `{}` is {}",
                edge.path,
                kind.keyword()
            ));
        }
        Condition::Rise => On::Rise,
        Condition::Fall => On::Fall,
        Condition::Change => On::Change,
        Condition::Becomes(text) => match value_from_text(kind, text) {
            Some(value) => {
                value
                    .check_fits(kind)
                    .map_err(|e| format!("signal `{}`: {e}", edge.path))?;
                On::Becomes(value)
            }
            // Labels are known only once they have occurred.
            None if matches!(kind, Kind::Enum { .. }) => On::Never,
            None => {
                return Err(format!(
                    "`{text}` is not a value of `{}`, which is {}",
                    edge.path,
                    kind.keyword()
                ));
            }
        },
    };
    Ok(Trigger { id, on })
}

/// The messages whose `field`, such as `open.position`, has this value, by their positions.
pub(crate) fn messages_with(w: &Recording, field: &str, value: &str) -> Result<Vec<usize>, String> {
    let none = || format!("there is no field `{field}` in a message");
    let fields = w.fields_recording().ok_or_else(none)?;
    fields.lookup(field).ok_or_else(none)?;
    let On::Becomes(wanted) = resolve(fields, &Edge::becomes(field, value))?.on else {
        return Ok(Vec::new());
    };
    let has_it = |i: &usize| {
        let of_message = w.message_fields(*i);
        (of_message.iter()).any(|(decl, value)| decl.path.as_str() == field && **value == wanted)
    };
    Ok((0..w.messages().len()).filter(has_it).collect())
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
            edge && match &trigger.on {
                On::Rise => *value == Value::Bool(true),
                On::Fall => *value == Value::Bool(false),
                On::Change => true,
                On::Becomes(target) => value == target,
                On::Never => false,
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

    fn ticks(ts: &[u64]) -> Vec<Tick> {
        ts.iter().map(|&t| Tick(t)).collect()
    }

    #[test]
    fn occurrences_skip_the_first_value() {
        let w = recording();
        let at = |edge| occurrences(&w, &resolve(&w, &edge).unwrap());
        assert_eq!(at(Edge::rise("on")), ticks(&[1, 4, 7]));
        assert_eq!(at(Edge::fall("on")), ticks(&[3, 5]));
        assert_eq!(at(Edge::change("on")), ticks(&[1, 3, 4, 5, 7]));
        assert_eq!(at(Edge::becomes("n", 0)), ticks(&[3, 6]));
    }

    #[test]
    fn rulers_pair_each_start_with_the_next_end_before_the_next_start() {
        let w = recording();
        let at = |edge: Edge| resolve(&w, &edge).unwrap();
        let measure = |from, to| measure(&w, &at(from), &at(to));
        let rise = || Edge::rise("on");
        let fall = || Edge::fall("on");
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
        let two = Edge::becomes("n", 2);
        assert_eq!(measure(two, fall()), [Tick(2)..Tick(3), Tick(5)..Tick(5)]);
    }

    /// An end at the tick of the next start belongs to that one: from tick 1 there is no end before
    /// `from` occurs again.
    #[test]
    fn an_end_at_the_next_start_belongs_to_it() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (from, to) = (rec.bool("from"), rec.bool("to"));
        for t in 0..5 {
            rec.tick(t);
            rec.set(from, t == 1 || t == 3);
            rec.set(to, t >= 3);
        }
        let w = rec.finish();
        let at = |path| resolve(&w, &Edge::rise(path)).unwrap();
        assert_eq!(measure(&w, &at("from"), &at("to")), [Tick(3)..Tick(3)]);
    }

    #[test]
    fn edges_must_fit_the_signal() {
        let w = recording();
        let error = |edge| resolve(&w, &edge).unwrap_err();
        assert_eq!(error(Edge::rise("off")), "there is no signal `off`");
        assert_eq!(
            error(Edge::fall("n")),
            "rise and fall need a bool signal, `n` is int"
        );
        assert_eq!(
            error(Edge::becomes("on", "yes")),
            "`yes` is not a value of `on`, which is bool"
        );
        assert_eq!(
            error(Edge::becomes("n", 0.5)),
            "`0.5` is not a value of `n`, which is int"
        );
        assert!(error(Edge::becomes("n", 256)).starts_with("signal `n`: "));
    }

    #[test]
    fn labels_that_never_occur_match_nothing() {
        let mut rec = Recorder::new(Timebase::ticks());
        let state = rec.enumeration("state", ["Idle"]);
        rec.set(state, "Idle");
        let w = rec.finish();
        let trigger = resolve(&w, &Edge::becomes("state", "Fault")).unwrap();
        assert_eq!(occurrences(&w, &trigger), []);
    }
}
