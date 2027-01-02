//! Signals with states, i.e. enums and texts, as a strip: a box for each state, as long as the state, with its
//! name in it. Unlike a number, a state is neither higher nor lower than another one.
//!
//! In a diff, there are two strips, the accepted one above the new one. In the image and on the page, they are one if all
//! states have a [`Level`]. A state too short for its name has it outside, at a line to the box: [`hang`]. If there is no
//! room there either, the renderers draw a curve instead, or a close-up.

use std::ops::Range;

use super::layout::Column;
use super::plot::{Side, YAxis, start_of};
use crate::signal::Kind;
use crate::time::Tick;
use crate::value::Value;

/// Names that don't fit into their boxes are in at most this many rows.
pub(super) const MAX_ROWS: usize = 3;

/// A box of a strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct State {
    /// The columns of the axis it covers.
    pub(super) columns: Range<usize>,
    pub(super) name: String,
    /// Whether it also starts there in the other recording.
    pub(super) is_shared: bool,
    /// Whether the other recording has another state somewhere in it.
    pub(super) differs: bool,
    /// Its height, if it has one.
    pub(super) level: Option<Level>,
}

/// The height of a state instead of a box with its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Level {
    /// The lowest one is 0.
    pub(super) index: usize,
    pub(super) count: usize,
}

impl Level {
    pub(super) fn of(side: Side, value: &Value, levels: &[Box<str>]) -> Option<Self> {
        let name = match (value, &side.decl().kind) {
            (Value::Bool(true), _) => "1",
            (Value::Bool(false), _) => "0",
            (Value::Text(text), _) => &**text,
            (Value::Enum(i), Kind::Enum { variants }) => &*variants[*i as usize],
            _ => return None,
        };
        let index = levels.iter().position(|level| **level == *name)?;
        Some(Self {
            index,
            count: levels.len(),
        })
    }

    /// From 0 to `most`. The lowest one is empty, and the next one is `least` high.
    #[allow(clippy::cast_precision_loss, reason = "a few levels")]
    pub(super) fn height(self, least: f64, most: f64) -> f64 {
        match self.index {
            0 => 0.0,
            i if i + 1 == self.count => most,
            i => least + (most - least) * (i - 1) as f64 / (self.count - 2) as f64,
        }
    }
}

/// The states of `side` in `columns`, with the heights of `levels`. Where it is undefined, there is none. `apart`: whether the `other` recording
/// has another state in a column.
pub(super) fn states(
    side: Side,
    other: Option<Side>,
    axis: &YAxis,
    levels: &[Box<str>],
    columns: &[Column],
    apart: impl Fn(&Column) -> bool,
) -> Vec<State> {
    let Some(first) = columns.first().map(start_of) else {
        return Vec::new();
    };
    let column_at = |tick: Tick| columns.partition_point(|column| start_of(column) < tick);
    let changes = side.w.trace(side.id).changes();
    let is_shared = |tick: Tick, name: &str| {
        let Some(other) = other else { return true };
        let theirs = other.w.trace(other.id).changes();
        let same = theirs.binary_search_by_key(&tick, |(tick, _)| *tick);
        same.is_ok_and(|i| axis.name(other.decl(), &theirs[i].1).as_deref() == Some(name))
    };
    (changes.iter().enumerate())
        .filter_map(|(i, (tick, value))| {
            let name = axis.name(side.decl(), value)?;
            let end = changes.get(i + 1).map_or(side.w.end(), |(tick, _)| *tick);
            let columns_of = column_at(*tick)..column_at(end);
            (!columns_of.is_empty()).then(|| State {
                is_shared: *tick < first || is_shared(*tick, &name),
                differs: columns[columns_of.clone()].iter().any(&apart),
                columns: columns_of,
                level: Level::of(side, value, levels),
                name,
            })
        })
        .collect()
}

/// Where names outside of their boxes are.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Hung {
    /// The row of each name, from the strip outwards.
    pub(super) rows: Vec<usize>,
    /// Which names next to each other need more than [`MAX_ROWS`].
    pub(super) crowds: Vec<Range<usize>>,
}

impl Hung {
    pub(super) fn depth(&self) -> usize {
        let is_crowded = |i: &usize| self.crowds.iter().any(|crowd| crowd.contains(i));
        let rows = (self.rows.iter().enumerate()).filter(|(i, _)| !is_crowded(i));
        rows.map(|(_, row)| row + 1).max().unwrap_or(0)
    }
}

/// Finds rows for names, each `(from, to)` with its line at `from`, in their order. Names don't cover each
/// other, and no line runs through a name: of two, the one on the left is further away from the strip.
pub(super) fn hang(names: &[(f64, f64)]) -> Hung {
    let mut hung = Hung {
        rows: vec![0; names.len()],
        crowds: Vec::new(),
    };
    let mut start = 0;
    while start < names.len() {
        // Up to the next one that has nothing to do with those before it.
        let mut right = names[start].1;
        let mut end = start + 1;
        while end < names.len() && names[end].0 <= right {
            right = right.max(names[end].1);
            end += 1;
        }
        for i in (start..end).rev() {
            let covered = (i + 1..end).take_while(|&j| names[j].0 <= names[i].1);
            hung.rows[i] = covered.map(|j| hung.rows[j] + 1).max().unwrap_or(0);
            if hung.rows[i] >= MAX_ROWS {
                hung.crowds.push(start..end);
                break;
            }
        }
        start = end;
    }
    hung
}

#[cfg(test)]
pub(super) mod tests {
    use proptest::prelude::*;

    use super::super::layout::Axis;
    use super::super::plot::Shown;
    use super::*;
    use crate::{Plot, Recorder, Recording, Timebase, View};

    /// One signal that has each state for so many ticks. `?` is undefined.
    pub(in crate::render) fn record(states: &[(&str, u64)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let mut names: Vec<&str> = states.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        let state = rec.enumeration("state", names);
        let mut tick = 0;
        for (name, ticks) in states {
            rec.tick(tick);
            if *name == "?" {
                rec.set_undefined(state);
            } else {
                rec.set(state, name);
            }
            tick += ticks;
        }
        rec.tick(tick - 1);
        rec.finish()
    }

    /// A machine with the states of `PackML`, on hold for so many ticks.
    pub(in crate::render) fn machine(on_hold: u64) -> Recording {
        record(&[
            ("Idle", 5),
            ("Starting", 4),
            ("Execute", 16),
            ("Holding", 2),
            ("Held", on_hold),
            ("Unholding", 2),
            ("Execute", 16),
            ("Complete", 20 - on_hold),
        ])
    }

    #[test]
    fn a_box_for_each_state() {
        let old = record(&[("a", 2), ("b", 2), ("?", 2), ("c", 2)]);
        let new = record(&[("a", 3), ("b", 1), ("?", 2), ("c", 2)]);
        let view = View::default();
        let shown = Shown::new(&view, &new, None);
        let [a, b] = [&old, &new].map(|w| Side::find(w, "state", &shown).unwrap());
        let columns = Axis::range(Tick(0)..Tick(8), Tick(1)..Tick(8), 7, 7).columns();
        let boxes = |side, other| {
            let apart = |column: &Column| start_of(column) == Tick(2);
            let states = states(
                side,
                Some(other),
                &YAxis::new(&[a, b]),
                &[],
                &columns,
                apart,
            );
            (states.into_iter())
                .map(|s| (s.name, s.columns, s.is_shared, s.differs))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            boxes(a, b),
            [
                ("a".to_owned(), 0..1, true, false),
                ("b".to_owned(), 1..3, false, true),
                ("c".to_owned(), 5..7, true, false)
            ]
        );
        assert_eq!(
            boxes(b, a),
            [
                ("a".to_owned(), 0..2, true, true),
                ("b".to_owned(), 2..3, false, false),
                ("c".to_owned(), 5..7, true, false)
            ]
        );
    }

    /// What has started before the first column has no start there that could differ.
    #[test]
    fn states_that_go_on() {
        let (old, new) = (record(&[("a", 2), ("b", 6)]), record(&[("a", 3), ("b", 5)]));
        let view = View::default();
        let shown = Shown::new(&view, &new, None);
        let [a, b] = [&old, &new].map(|w| Side::find(w, "state", &shown).unwrap());
        let columns = Axis::range(Tick(0)..Tick(8), Tick(3)..Tick(8), 5, 5).columns();
        let is_shared = |side, other| {
            let states = states(
                side,
                Some(other),
                &YAxis::new(&[a, b]),
                &[],
                &columns,
                |_| false,
            );
            states
                .iter()
                .map(|s| (s.columns.clone(), s.is_shared))
                .collect::<Vec<_>>()
        };
        assert_eq!(is_shared(a, b), [(0..5, true)]);
        assert_eq!(is_shared(b, a), [(0..5, false)]);
    }

    #[test]
    fn too_many_names_are_a_crowd() {
        let alone = hang(&[(0.0, 5.0), (6.0, 9.0)]);
        assert_eq!((alone.depth(), alone.rows), (1, vec![0, 0]));
        let two = hang(&[(0.0, 5.0), (3.0, 9.0), (20.0, 21.0)]);
        assert_eq!((two.depth(), two.rows), (2, vec![1, 0, 0]));
        let four: Vec<(f64, f64)> = [0.0, 1.0, 2.0, 3.0].map(|x| (x, x + 9.0)).to_vec();
        assert_eq!(hang(&four[..3]).depth(), 3);
        let crowd = hang(&[four, vec![(50.0, 51.0)]].concat());
        assert_eq!((crowd.depth(), crowd.crowds.len()), (1, 1));
        assert_eq!(crowd.crowds[0], 0..4);
    }

    proptest! {
        #[test]
        fn names_and_lines_are_free(names in proptest::collection::vec((0_u32..300, 1_u32..40), 0..30)) {
            let mut names: Vec<(f64, f64)> = names
                .iter()
                .map(|(x, len)| (f64::from(*x), f64::from(x + len)))
                .collect();
            names.sort_by(|a, b| a.0.total_cmp(&b.0));
            names.dedup_by_key(|name| name.0);
            let hung = hang(&names);
            let free: Vec<usize> = (0..names.len())
                .filter(|i| !hung.crowds.iter().any(|crowd| crowd.contains(i)))
                .collect();
            for &i in &free {
                prop_assert!(hung.rows[i] < MAX_ROWS);
                for &j in free.iter().filter(|j| **j > i && names[**j].0 <= names[i].1) {
                    // The name of i, and the line of j, which goes up to its own row.
                    prop_assert!(hung.rows[j] < hung.rows[i]);
                }
            }
        }
    }

    /// A task that waits, is ready and runs, each for some ticks.
    pub(in crate::render) fn levels() -> View {
        View::of(Plot::all().levels("state", ["waits", "ready", "runs"]))
    }

    #[test]
    fn heights_from_empty_to_full() {
        let of = |count: usize| -> Vec<f64> {
            let levels = (0..count).map(|index| Level { index, count });
            levels.map(|level| level.height(3.0, 18.0)).collect()
        };
        assert_eq!(of(2), [0.0, 18.0]);
        assert_eq!(of(3), [0.0, 3.0, 18.0]);
        assert_eq!(of(5), [0.0, 3.0, 8.0, 13.0, 18.0]);
    }
}
