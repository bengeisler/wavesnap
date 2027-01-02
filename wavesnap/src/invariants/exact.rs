//! Checks the calculated values once more, with whole numbers only.
//!
//! The tests don't calculate a value and compare it. They check that it is the whole number nearest to the exact one, which is a
//! fraction. They don't use anything that wavesnap calculates with, or they would repeat its mistakes.

use std::time::Duration;

use crate::value::Value;
use crate::{Edge, Recorder, Recording, Tick, Timebase, diff};

/// A signal that goes steadily from one point to the next, in whole units.
#[derive(Debug)]
pub(super) struct Path(Vec<(i128, i128)>);

impl Path {
    /// From one point to the next, `x` always gets larger. `y` either never falls or never rises, so no peak gets a point of its own.
    pub(super) fn new(steps: &[(u32, u32)], falls: bool) -> Self {
        let (mut x, mut y) = (0, 0);
        let mut points = vec![(x, y)];
        for (right, up) in steps {
            x += i128::from(*right) + 1;
            y += i128::from(*up) * if falls { -1 } else { 1 };
            points.push((x, y));
        }
        Self(points)
    }

    /// A distance with which there are at most 300 points on it.
    pub(super) fn least_step(&self) -> u32 {
        u32::try_from(self.0[self.0.len() - 1].0 / 300).unwrap()
    }

    /// Its points around `x / scale`.
    fn around(&self, x: i128, scale: i128) -> [(i128, i128); 2] {
        let pairs = self.0.windows(2).map(|pair| [pair[0], pair[1]]);
        let mut around = pairs.filter(|[a, b]| a.0 * scale < x && x <= b.0 * scale);
        around.next().unwrap_or([self.0[0]; 2])
    }

    /// Checks that `y` is the whole number nearest to what it is at `x / scale`. In the middle between two, it is the even one.
    fn check(&self, x: i128, scale: i128, y: i128) {
        let [a, b] = self.around(x, scale);
        let whole = ((b.0 - a.0) * scale).max(1);
        // Everything `whole` times as large, so there is no fraction.
        let exact = a.1 * whole + (b.1 - a.1) * (x - a.0 * scale);
        let off = (y * whole - exact).abs() * 2;
        assert!(
            off < whole || off == whole && y % 2 == 0,
            "{y} instead of {exact}/{whole}, between {a:?} and {b:?}"
        );
    }
}

fn units(w: &Recording, path: &str, tick: u64) -> i128 {
    let value = w.value_at(w.lookup(path).unwrap(), Tick(tick));
    match value {
        Value::Real(units) => (*units).into(),
        Value::Int(value) => *value,
        Value::Duration(time) => i128::try_from(time.as_nanos()).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// So that durations are positive.
const HIGH: i128 = 1 << 50;

fn duration(nanos: i128) -> Duration {
    Duration::from_nanos(u64::try_from(nanos).unwrap())
}

#[allow(clippy::cast_precision_loss, reason = "small numbers")]
fn real(units: i128, scale: i32) -> f64 {
    units as f64 / f64::from(scale)
}

/// The time stamps are the `x` of the path, in nanoseconds. With a `trigger`, the recording starts where the signal gets above this
/// value.
pub(super) fn time_stamps(path: &Path, period: u64, trigger: Option<i128>) {
    let Path(points) = path;
    let (first, last) = (points[0], points[points.len() - 1]);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_nanos(period)));
    let mut start = first.0;
    if let Some(limit) = trigger {
        let Some(pair) = (points.windows(2)).find(|pair| pair[0].1 <= limit && limit < pair[1].1)
        else {
            return;
        };
        rec.trigger(Edge::above("real", real(limit, 100)));
        // Here it is turned round: the time for a value. It is known to the nanosecond.
        let (a, b) = (pair[0], pair[1]);
        let way = (limit - a.1) * (b.0 - a.0);
        let whole = b.1 - a.1;
        let (down, rest) = (a.0 + way / whole, way % whole);
        let is_up = rest * 2 > whole || rest * 2 == whole && down % 2 == 1;
        start = down + i128::from(is_up);
    }
    let (x, time, held) = (
        rec.real("real", 2),
        rec.duration("time"),
        rec.int::<i64>("held"),
    );
    for point in points {
        rec.at(duration(point.0));
        rec.set(x, real(point.1, 100));
        rec.set(time, duration(HIGH + point.1));
        rec.set(held, i64::try_from(point.1).unwrap());
    }
    let w = rec.finish();
    let period = i128::from(period);
    // The last values are valid at the next even time.
    let periods = (last.0 - start + period - 1) / period;
    assert_eq!(i128::from(w.end().0), periods + 1);
    for tick in 0..w.end().0 {
        let now = (start + i128::from(tick) * period).min(last.0);
        path.check(now, 1, units(&w, "real", tick));
        path.check(now, 1, units(&w, "time", tick) - HIGH);
        let before = points.iter().rev().find(|point| point.0 <= now).unwrap();
        assert_eq!(units(&w, "held", tick), before.1, "at {now}");
    }
}

/// Over the `x` of the path, in tenths, with a point every `step`. It can also go back from the largest to the smallest one. With a
/// `piece`, it has time stamps, and only this part of the way is recorded, in the order of the two numbers on the way.
pub(super) fn over_a_signal(
    path: &Path,
    step: u32,
    is_back: bool,
    is_duration: bool,
    piece: Option<[u32; 2]>,
) {
    let Path(points) = path;
    let step = i128::from(step) + 1;
    // Somewhere between two multiples.
    let offset = step / 3;
    let last = points[points.len() - 1].0;
    // A limit is crossed inside of the way.
    let piece = piece.filter(|_| last > 2).map(|piece| {
        let [a, b] = piece.map(|x| 1 + i128::from(x) % (last - 1));
        (a.min(b), a.max(b))
    });
    let ends = piece.unwrap_or((0, last));
    if piece.is_some() && ends.0 == ends.1 {
        return;
    }
    let multiples: Vec<i128> = (0..=(last + offset) / step)
        .map(|n| n * step - offset)
        .filter(|x| (ends.0..=ends.1).contains(x))
        .collect();
    if multiples.is_empty() {
        return;
    }
    let mut rec = Recorder::new(if piece.is_some() {
        Timebase::cycles(Duration::from_millis(1))
    } else {
        Timebase::ticks()
    });
    if piece.is_some() {
        let limit = |x: i128| crosses(x + offset, is_back, is_duration);
        let (from, to) = if is_back { (ends.1, ends.0) } else { ends };
        rec.trigger(limit(from)).until(limit(to));
    }
    let over = rec.over("x");
    let (time, x) = if is_duration {
        over.every(duration(step));
        (Some(rec.duration("x")), None)
    } else {
        over.every(real(step, 10));
        (None, Some(rec.real("x", 1)))
    };
    let (y, held) = (rec.real("y", 1), rec.int::<i64>("held"));
    let mut way: Vec<(i128, i128)> = points.clone();
    if is_back {
        way.reverse();
    }
    for (t, point) in (0..).zip(&way) {
        if piece.is_some() {
            rec.at(Duration::from_micros(t * t * 700));
        } else {
            rec.tick(t);
        }
        let position = point.0 + offset;
        match (time, x) {
            (Some(time), _) => rec.set(time, duration(position)),
            (_, Some(x)) => rec.set(x, real(position, 10)),
            _ => unreachable!(),
        }
        rec.set(y, real(point.1, 10));
        rec.set(held, i64::try_from(point.1).unwrap());
    }
    let w = rec.finish();
    let position = |tick: u64| units(&w, "x", tick) - offset;
    let mut there: Vec<i128> = (0..w.end().0).map(position).collect();
    for (tick, x) in (0..).zip(&there) {
        path.check(*x, 1, units(&w, "y", tick));
        let mut passed = way.iter().rev();
        let before = passed.find(|point| {
            if is_back {
                point.0 >= *x
            } else {
                point.0 <= *x
            }
        });
        assert_eq!(units(&w, "held", tick), before.unwrap().1, "at {x}");
    }
    if is_back {
        there.reverse();
    }
    assert!(there.is_sorted_by(|a, b| a < b), "{there:?}");
    for x in &multiples {
        assert!(there.contains(x), "no point at {x}");
    }
    if piece.is_some() {
        assert!(
            there.iter().all(|x| (ends.0..=ends.1).contains(x)),
            "{there:?} {ends:?}"
        );
        assert!(
            there.contains(&ends.0) && there.contains(&ends.1),
            "{there:?} {ends:?}"
        );
    }
    // Something else needs a point where it changes, and nowhere else.
    let inside = |x: &&i128| !multiples.contains(x) && ![ends.0, ends.1].contains(x);
    for x in there.iter().filter(inside) {
        assert!(way.iter().any(|point| point.0 == *x), "a point at {x}");
    }
}

fn crosses(x: i128, falls: bool, is_duration: bool) -> Edge {
    match (is_duration, falls) {
        (true, false) => Edge::above("x", duration(x)),
        (true, true) => Edge::below("x", duration(x)),
        (false, false) => Edge::above("x", real(x, 10)),
        (false, true) => Edge::below("x", real(x, 10)),
    }
}

/// A tolerance of hundredths of a percent and of units: whether the new value passes.
pub(super) fn tolerance(old: i32, new: i32, percent: u16, allowed: u16) {
    let run = |value: i32| {
        let mut rec = Recorder::new(Timebase::ticks());
        let (int, real) = (rec.int::<i32>("int"), rec.real("real", 2));
        rec.tolerance_percent(int, f64::from(percent) / 100.0);
        rec.tolerance(int, allowed);
        rec.tolerance_percent(real, f64::from(percent) / 100.0);
        rec.tolerance(real, f64::from(allowed) / 100.0);
        rec.set(int, value);
        rec.set(real, f64::from(value) / 100.0);
        rec.finish()
    };
    let apart = (i128::from(old) - i128::from(new)).abs();
    let passes =
        apart <= allowed.into() || apart * 10_000 <= i128::from(percent) * i128::from(old).abs();
    let d = diff(&run(old), &run(new));
    assert_eq!(d.signals.len(), if passes { 0 } else { 2 }, "{d:#?}");
}
