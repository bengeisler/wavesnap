//! The way of a value within a row of a table, from the value at its start to the one at its end: a small curve between both.

use std::fmt::Write as _;
use std::ops::Range;

use super::svg::n;
use crate::recording::{Recording, Trace};
use crate::signal::{Kind, SignalDecl, SignalId};
use crate::time::Tick;
use crate::value::Value;

/// Into how many parts a row is divided. Each has at most four points, as one couldn't see more of them.
const PARTS: usize = 46;
/// How wide it is in characters.
pub(super) const CHARS: usize = 8;
/// Two curves that are nowhere further apart than this look like one.
const VISIBLE: f64 = 1.0 / 16.0;

/// Times go from 0 at the start of the row to 1 at its end, and heights from 0 for the lowest value of the signal to 1.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Way {
    /// From each time on, how high it is, unless it has no value.
    Curve(Vec<(f64, Option<f64>)>),
    /// Words have no height, so these are the times at which there is another one.
    Changes(Vec<f64>),
}

/// The value as a number, if it is one.
#[allow(clippy::cast_precision_loss, reason = "a curve doesn't need more")]
pub(super) fn number(kind: &Kind, value: &Value) -> Option<f64> {
    match (value, kind) {
        (Value::Bool(on), _) => Some(f64::from(u8::from(*on))),
        (Value::Int(i), _) => Some(*i as f64),
        (Value::Real(v), Kind::Real { prec }) => Some(*v as f64 / 10f64.powi(i32::from(*prec))),
        _ => None,
    }
}

/// The lowest and the highest value that a signal has in these recordings. All rows have this scale.
pub(super) fn ends(recordings: &[&Recording], path: &str) -> [f64; 2] {
    let traces = recordings.iter().filter_map(|w| {
        let id = w.lookup(path)?;
        Some((w.decl(id), w.trace(id)))
    });
    let numbers = traces.flat_map(|(decl, trace): (&SignalDecl, &Trace)| {
        let values = trace.changes().iter();
        values.filter_map(|(_, value)| number(&decl.kind, value))
    });
    numbers.fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], x| {
        [low.min(x), high.max(x)]
    })
}

impl Way {
    #[allow(clippy::cast_precision_loss, reason = "a few hundred pixels")]
    pub(super) fn of(
        w: &Recording,
        id: SignalId,
        ticks: &Range<Tick>,
        [low, high]: [f64; 2],
    ) -> Self {
        let (kind, trace) = (&w.decl(id).kind, w.trace(id));
        let all = trace.changes();
        let first = all.partition_point(|(tick, _)| *tick <= ticks.start);
        let last = all.partition_point(|(tick, _)| *tick < ticks.end);
        let changes = &all[first..last.max(first)];
        let length = (ticks.end.0 - ticks.start.0).max(1) as f64;
        let time = |tick: Tick| (tick.0 - ticks.start.0) as f64 / length;
        if matches!(kind, Kind::Enum { .. } | Kind::Text) {
            let mut times: Vec<f64> = changes.iter().map(|(tick, _)| time(*tick)).collect();
            times.dedup_by_key(|time| part_of(*time));
            return Self::Changes(times);
        }
        let height = |value: &Value| {
            let x = number(kind, value)?;
            Some(if high > low {
                (x - low) / (high - low)
            } else {
                0.5
            })
        };
        let changes = changes
            .iter()
            .map(|(tick, value)| (time(*tick), height(value)));
        let all: Vec<_> = [(0.0, height(trace.value_at(ticks.start)))]
            .into_iter()
            .chain(changes)
            .collect();
        Self::Curve(thinned(&all))
    }

    /// Whether one could see that it isn't the same as the other one.
    #[allow(clippy::cast_precision_loss, reason = "a few parts")]
    pub(super) fn looks_different(&self, other: &Self) -> bool {
        let (Self::Curve(a), Self::Curve(b)) = (self, other) else {
            return self != other;
        };
        let at = |points: &[(f64, Option<f64>)], time: f64| {
            let after = points.partition_point(|(t, _)| *t <= time);
            points[after.max(1) - 1].1
        };
        (0..PARTS).any(|i| {
            let time = (i as f64 + 0.5) / PARTS as f64;
            match (at(a, time), at(b, time)) {
                (Some(a), Some(b)) => (a - b).abs() > VISIBLE,
                (a, b) => a.is_some() != b.is_some(),
            }
        })
    }

    /// The path in an image, from `x` on, with the highest value at `top`.
    pub(super) fn path(&self, [x, top]: [f64; 2], [width, height]: [f64; 2]) -> String {
        let (x_of, y_of) = (
            |time: f64| n(x + time * width),
            |part: f64| n(top + (1.0 - part) * height),
        );
        let mut d = String::new();
        match self {
            Self::Curve(points) => {
                let mut is_drawn = false;
                for (i, (time, part)) in points.iter().enumerate() {
                    if is_drawn {
                        let _ = write!(d, "H{}", x_of(*time));
                    }
                    if let Some(part) = part {
                        let y = y_of(*part);
                        let _ = if is_drawn {
                            write!(d, "V{y}")
                        } else {
                            write!(d, "M{} {y}", x_of(*time))
                        };
                    }
                    is_drawn = part.is_some();
                    if is_drawn && i + 1 == points.len() {
                        let _ = write!(d, "H{}", x_of(1.0));
                    }
                }
            }
            Self::Changes(times) => {
                let _ = write!(d, "M{} {}H{}", x_of(0.0), y_of(0.5), x_of(1.0));
                for time in times {
                    let _ = write!(d, "M{} {}V{}", x_of(*time), y_of(1.0), y_of(0.0));
                }
            }
        }
        d
    }

    /// The same in [`CHARS`] characters: of dots, as plots in the terminal, or if it has to be ASCII, of lines.
    pub(super) fn text(&self, ascii: bool) -> String {
        const LINES: [char; 4] = ['\'', '-', '.', '_'];
        const DOTS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
        let columns: Vec<Option<Range<usize>>> = (0..2 * CHARS).map(|i| self.rows(i)).collect();
        let chars = columns.chunks(2).map(|both| {
            if ascii {
                let row = both.iter().flatten().next_back();
                return match self {
                    Self::Changes(_) if both.iter().flatten().any(|rows| rows.len() > 1) => '|',
                    _ => row.map_or(' ', |rows| LINES[usize::midpoint(rows.start, rows.end - 1)]),
                };
            }
            let dots = both.iter().enumerate().flat_map(|(x, rows)| {
                let rows = rows.clone().unwrap_or(0..0);
                rows.map(move |y| DOTS[y][x])
            });
            char::from_u32(0x2800 + dots.fold(0, |all, dot| all | dot)).unwrap_or(' ')
        });
        chars.collect()
    }

    /// Which of the four rows of dots it passes in a column of dots, from the top.
    #[allow(clippy::cast_precision_loss, reason = "a few columns")]
    fn rows(&self, column: usize) -> Option<Range<usize>> {
        let count = (2 * CHARS) as f64;
        let times = column as f64 / count..(column + 1) as f64 / count;
        match self {
            Self::Curve(points) => {
                let first = points
                    .partition_point(|(time, _)| *time <= times.start)
                    .max(1)
                    - 1;
                let passed = points[first..].iter().enumerate();
                let passed = passed.take_while(|(i, (time, _))| *i == 0 || *time < times.end);
                let rows = passed.filter_map(|(_, (_, part))| part.map(row_of));
                rows.fold(None, |all: Option<Range<usize>>, row| {
                    let all = all.unwrap_or(row..row + 1);
                    Some(all.start.min(row)..all.end.max(row + 1))
                })
            }
            Self::Changes(changes) if changes.iter().any(|time| times.contains(time)) => Some(0..4),
            Self::Changes(_) => Some(2..3),
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "from 0 to 3"
)]
fn row_of(part: f64) -> usize {
    3 - (part.clamp(0.0, 1.0) * 3.0).round() as usize
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "from 0 to the number of parts"
)]
fn part_of(time: f64) -> usize {
    (time * PARTS as f64) as usize
}

/// Of many points in a part, only the first, the lowest, the highest and the last one.
fn thinned(points: &[(f64, Option<f64>)]) -> Vec<(f64, Option<f64>)> {
    let mut out = Vec::new();
    for near in
        points.chunk_by(|a, b| part_of(a.0) == part_of(b.0) && a.1.is_some() == b.1.is_some())
    {
        let by_height = |a: &usize, b: &usize| {
            let height = |i: usize| near[i].1.unwrap_or(0.0);
            height(*a).total_cmp(&height(*b))
        };
        let lowest = (0..near.len()).min_by(by_height).unwrap_or(0);
        let highest = (0..near.len()).max_by(by_height).unwrap_or(0);
        let mut kept = vec![0, lowest, highest, near.len() - 1];
        kept.sort_unstable();
        kept.dedup();
        out.extend(kept.into_iter().map(|i| near[i]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Recorder, Timebase};

    fn way(values: &[f64], ticks: Range<u64>) -> Way {
        let mut rec = Recorder::new(Timebase::ticks());
        let x = rec.real("x", 1);
        for (t, value) in (0..).zip(values) {
            rec.tick(t);
            rec.set(x, *value);
        }
        let w = rec.finish();
        let ends = ends(&[&w], "x");
        Way::of(&w, x.id(), &(Tick(ticks.start)..Tick(ticks.end)), ends)
    }

    #[test]
    fn up_and_down() {
        let values: Vec<f64> = (0..=32)
            .map(f64::from)
            .chain((0..32).rev().map(f64::from))
            .collect();
        assert_eq!(way(&values, 0..65).text(false), "⣠⠴⠒⠋⠙⠒⠦⣄");
        assert_eq!(way(&values, 0..32).text(true), "_...--''");
        // Another part of it has the same scale.
        assert_eq!(way(&values, 0..5).text(false), "⣀⣀⣀⣀⣀⣀⣀⣀");
    }

    #[test]
    fn a_short_peak_is_visible() {
        let mut values = vec![0.0; 1000];
        values[501] = 9.0;
        let way = way(&values, 0..1000);
        assert_eq!(way.text(false), "⣀⣀⣀⣀⣇⣀⣀⣀");
        assert_eq!(
            way.path([0.0, 0.0], [92.0, 18.0]),
            "M0 18H46.1V0H46.2V18H92"
        );
    }

    #[test]
    fn words_have_no_height() {
        let mut rec = Recorder::new(Timebase::ticks());
        let state = rec.text("state");
        for (t, text) in [(0, "a"), (5, "b"), (6, "c")] {
            rec.tick(t);
            rec.set(state, text);
        }
        rec.tick(9);
        let w = rec.finish();
        let way = Way::of(&w, state.id(), &(Tick(0)..Tick(10)), [0.0, 1.0]);
        assert_eq!(way.text(false), "⠤⠤⠤⠤⣿⠤⠤⠤");
        assert_eq!(way.text(true), "....|...");
    }
}
