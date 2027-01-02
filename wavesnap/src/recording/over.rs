//! Recordings over a signal instead of over time, see [`Recorder::over`](crate::Recorder::over).
//!
//! The value of that signal is the position. A tick is a point, and has one position.
//!
//! - [`every`] makes such a recording from one over time, with a point at each multiple of a distance.
//! - [`align`] gives the same position in two recordings the same tick. All that compares or draws them together works
//!   with ticks, and needs nothing else.
//! - [`Reach`] is the tolerance along the axis: which accepted values are close enough to a point, or to a time.
//! - [`even`] works out the values at even times from those at uneven ones.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::iter;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use super::builder::RecordingBuilder;
use super::part::Part;
use super::{Event, LogEntry, Message, Place, Reader, Recording, Trace};
use crate::signal::{SignalDecl, SignalId, SignalPath, Tolerance};
use crate::time::{Tick, Timebase};
use crate::value::{Value, nanos};

/// More points are a mistake, such as a distance in another unit.
const MOST_POINTS: usize = 1_000_000;

/// A position before it was rounded counts in such parts of its last decimal.
const FINE: i128 = 1_000_000;

/// What [`align`] did to a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Alignment {
    /// As it was before.
    original: Recording,
    /// How many points only the other one has, before this one ends.
    missing: usize,
}

impl Alignment {
    pub(super) fn with_durations(
        &self,
        declare: &dyn Fn(&SignalDecl, bool) -> Option<SignalDecl>,
    ) -> Self {
        Self {
            original: self.original.with_durations(declare),
            missing: self.missing,
        }
    }
}

impl Recording {
    /// How many points only the other recording has, if this one is [aligned](align).
    pub(crate) fn missing_points(&self) -> usize {
        self.alignment.as_ref().map_or(0, |a| a.missing)
    }

    /// Before it was [aligned](align).
    pub(crate) fn original(&self) -> &Recording {
        self.alignment.as_ref().map_or(self, |a| &a.original)
    }
}

/// The ticks during which the position stays the same.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Point {
    ticks: Range<Tick>,
    /// In units of the last decimal; `None` if it has no value.
    position: Option<i128>,
}

impl Point {
    fn len(&self) -> u64 {
        self.ticks.end.0 - self.ticks.start.0
    }
}

fn units(value: &Value) -> Option<i128> {
    value.units()
}

/// Of a value that can change steadily from one tick to the next.
pub(crate) fn steady_units(value: &Value) -> Option<i64> {
    match value {
        Value::Real(units) => Some(*units),
        Value::Duration(time) => nanos(*time),
        _ => None,
    }
}

fn decimals(decl: &SignalDecl) -> u8 {
    decl.kind.decimals().unwrap_or(0)
}

/// The points of `w`, with `prec` decimals.
fn points(w: &Recording, id: SignalId, prec: u8) -> Vec<Point> {
    let scale = 10_i128.pow(u32::from(prec - decimals(w.decl(id))));
    let changes = w.trace(id).changes();
    let mut starts: Vec<(Tick, Option<i128>)> = (changes.iter())
        .map(|(tick, value)| (*tick, units(value).map(|x| x.saturating_mul(scale))))
        .collect();
    if starts.first().is_none_or(|(tick, _)| *tick > Tick(0)) {
        starts.insert(0, (Tick(0), None));
    }
    let ends: Vec<Tick> = (starts.iter().skip(1).map(|(tick, _)| *tick))
        .chain([w.end()])
        .collect();
    (starts.into_iter().zip(ends))
        .map(|((start, position), end)| Point {
            ticks: start..end,
            position,
        })
        .filter(|point| point.ticks.start < point.ticks.end)
        .collect()
}

/// The parts in which the position only goes up, or only down. The point where it turns around belongs to the part before.
fn runs(points: &[Point]) -> Vec<(Range<usize>, i32)> {
    let mut runs: Vec<(Range<usize>, i32)> = Vec::new();
    for (i, point) in points.iter().enumerate() {
        let step = match (i.checked_sub(1).map(|i| points[i].position), point.position) {
            (Some(Some(before)), Some(now)) => now.cmp(&before) as i32,
            _ => 0,
        };
        match runs.last_mut() {
            Some((run, direction)) if step != 0 && (*direction == 0 || *direction == step) => {
                // After turning around, a run has one point at first, and its direction is known from the next one.
                run.end = i + 1;
                *direction = step;
            }
            _ => runs.push((i..i + 1, 0)),
        }
    }
    runs
}

/// Which points of two recordings belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pair {
    Both(usize, usize),
    Old(usize),
    New(usize),
}

/// Matches points with the same position, in order: the way there with the way there, and the way back with the way back.
/// `tolerance` says how far the position of a new point may be off.
fn pairs(old: &[Point], new: &[Point], tolerance: impl Fn(&Point) -> i128) -> Vec<Pair> {
    let (old_runs, new_runs) = (runs(old), runs(new));
    let mut pairs = Vec::new();
    for k in 0..old_runs.len().max(new_runs.len()) {
        let none = (0..0, 0);
        let (old_run, up_old) = old_runs.get(k).unwrap_or(&none);
        let (new_run, up_new) = new_runs.get(k).unwrap_or(&none);
        if up_old * up_new < 0 {
            pairs.extend(old_run.clone().map(Pair::Old));
            pairs.extend(new_run.clone().map(Pair::New));
            continue;
        }
        let direction = if *up_old == 0 { *up_new } else { *up_old };
        let (mut i, mut j) = (old_run.start, new_run.start);
        while i < old_run.end && j < new_run.end {
            let (Some(x), Some(y)) = (old[i].position, new[j].position) else {
                pairs.push(match (old[i].position, new[j].position) {
                    (None, None) => Pair::Both(i, j),
                    (None, _) => Pair::Old(i),
                    _ => Pair::New(j),
                });
                match pairs.last() {
                    Some(Pair::Both(..)) => (i, j) = (i + 1, j + 1),
                    Some(Pair::Old(_)) => i += 1,
                    _ => j += 1,
                }
                continue;
            };
            let distance = |x: i128, y: i128| x.saturating_sub(y).saturating_abs();
            let apart = distance(x, y);
            let next = |points: &[Point], i: usize, end: usize| {
                (i + 1 < end).then(|| points[i + 1].position).flatten()
            };
            // The next one may fit better.
            let skips_old = next(old, i, old_run.end).is_some_and(|x| distance(x, y) < apart);
            let skips_new = next(new, j, new_run.end).is_some_and(|y| distance(x, y) < apart);
            if apart <= tolerance(&new[j]) && !skips_old && !skips_new {
                pairs.push(Pair::Both(i, j));
                (i, j) = (i + 1, j + 1);
            } else if skips_old && !skips_new
                || (skips_old == skips_new && if direction < 0 { x >= y } else { x <= y })
            {
                pairs.push(Pair::Old(i));
                i += 1;
            } else {
                pairs.push(Pair::New(j));
                j += 1;
            }
        }
        pairs.extend((i..old_run.end).map(Pair::Old));
        pairs.extend((j..new_run.end).map(Pair::New));
    }
    pairs
}

/// The signal over which both are recorded, if it is the same.
fn common<'a>(old: &Recording, new: &'a Recording) -> Option<(SignalId, SignalId, &'a SignalDecl)> {
    let (a, b) = (old.over()?, new.over()?);
    let decl = new.decl(b);
    (old.decl(a).path == decl.path).then_some((a, b, decl))
}

/// Gives points with the same position the same tick in both recordings. If a recording lacks a point of the other one:
///
/// - Between two of its own points, its curves go on straight, and states stay as they are.
/// - Where it never was, its signals have no value.
/// - After its last point, it has ended.
///
/// Recordings over time, or with the same points, stay as they are.
pub(crate) fn align<'a>(
    old: &'a Recording,
    new: &'a Recording,
) -> (Cow<'a, Recording>, Cow<'a, Recording>) {
    let same = || (Cow::Borrowed(old), Cow::Borrowed(new));
    if old.alignment.is_some() || new.alignment.is_some() {
        return same();
    }
    let Some((a, b, decl)) = common(old, new) else {
        return same();
    };
    let prec = decimals(old.decl(a)).max(decimals(decl));
    let (old_points, new_points) = (points(old, a, prec), points(new, b, prec));
    let scale = 10_i128.pow(u32::from(prec - decimals(decl)));
    let pairs = pairs(&old_points, &new_points, |point| {
        let deviation = decl.tolerance.at(point.ticks.start);
        deviation.around_scaled(point.position.unwrap_or(0), scale)
    });
    let is_same = |pair: &Pair| match *pair {
        Pair::Both(i, j) => old_points[i].ticks.start == new_points[j].ticks.start,
        _ => false,
    };
    // What one of them has after the end of the other one is at the same ticks already.
    let count = old_points.len().min(new_points.len());
    // Unless the shorter one stands still at its end, while the other one goes on.
    let goes_on = old_points.len() != new_points.len();
    let stands_still = count
        .checked_sub(1)
        .is_some_and(|last| goes_on && old_points[last].ticks.end != new_points[last].ticks.end);
    if !stands_still && pairs.iter().take(count).all(is_same) {
        return same();
    }

    let (mut old_side, mut new_side) = (
        Placed::new(old, new, a, &old_points),
        Placed::new(new, old, b, &new_points),
    );
    let mut tick = 0;
    for pair in &pairs {
        let len = match *pair {
            Pair::Both(i, j) => {
                old_side.starts.push(Tick(tick));
                new_side.starts.push(Tick(tick));
                old_points[i].len().max(new_points[j].len())
            }
            Pair::Old(i) => {
                old_side.starts.push(Tick(tick));
                new_side.lacks(Tick(tick)..Tick(tick + old_points[i].len()), &old_points[i]);
                old_points[i].len()
            }
            Pair::New(j) => {
                new_side.starts.push(Tick(tick));
                old_side.lacks(Tick(tick)..Tick(tick + new_points[j].len()), &new_points[j]);
                new_points[j].len()
            }
        };
        tick += len;
    }
    (
        Cow::Owned(old_side.finish(prec)),
        Cow::Owned(new_side.finish(prec)),
    )
}

/// Whether the signal jumps from one value to the next, and has none in between. One of the recordings may be from a file,
/// which doesn't say it.
fn jumps(decl: &SignalDecl, other: &Recording) -> bool {
    let theirs = other
        .lookup(decl.path.as_str())
        .and_then(|id| other.decl(id).steady);
    decl.steady == Some(false) || theirs == Some(false)
}

/// Points that a recording lacks, next to each other.
struct Gap {
    ticks: Range<Tick>,
    /// How many points it has before.
    after: usize,
    positions: Vec<(Tick, Option<i128>)>,
}

/// A recording whose points get other ticks.
struct Placed<'a> {
    w: &'a Recording,
    other: &'a Recording,
    over: SignalId,
    points: &'a [Point],
    /// Where each of its points starts now.
    starts: Vec<Tick>,
    gaps: Vec<Gap>,
}

impl<'a> Placed<'a> {
    fn new(w: &'a Recording, other: &'a Recording, over: SignalId, points: &'a [Point]) -> Self {
        Self {
            w,
            other,
            over,
            points,
            starts: Vec::new(),
            gaps: Vec::new(),
        }
    }

    fn lacks(&mut self, ticks: Range<Tick>, point: &Point) {
        let position = (ticks.start, point.position);
        let after = self.starts.len();
        match self.gaps.last_mut() {
            Some(gap) if gap.after == after => {
                gap.ticks.end = ticks.end;
                gap.positions.push(position);
            }
            _ => self.gaps.push(Gap {
                ticks,
                after,
                positions: vec![position],
            }),
        }
    }

    /// Whether each recording has a point there, and not only where one is needed.
    fn is_regular(&self, position: Option<i128>, prec: u8) -> bool {
        let Some((position, step)) = position.zip(self.other.step) else {
            return true;
        };
        let other = self
            .other
            .over()
            .map_or(0, |id| decimals(self.other.decl(id)));
        let step = i128::from(step) * 10_i128.pow(u32::from(prec.saturating_sub(other)));
        position % step == 0
    }

    fn place(&self, tick: Tick) -> Tick {
        let after = self.points.partition_point(|p| p.ticks.start <= tick);
        let Some(i) = after.checked_sub(1) else {
            return tick;
        };
        Tick(self.starts[i].0 + (tick.0 - self.points[i].ticks.start.0))
    }

    /// The positions before and after a gap, if its own ones are all between them, in order.
    fn neighbors(&self, gap: &Gap) -> Option<(i128, i128)> {
        let before = self.points[gap.after.checked_sub(1)?].position?;
        let after = self.points.get(gap.after)?.position?;
        let mut positions = vec![before];
        for (_, position) in &gap.positions {
            positions.push((*position)?);
        }
        positions.push(after);
        let goes = |ordering| {
            positions
                .windows(2)
                .all(|pair| pair[0].cmp(&pair[1]) == ordering)
        };
        (goes(Ordering::Less) || goes(Ordering::Greater)).then_some((before, after))
    }

    fn trace(&self, id: SignalId, prec: u8) -> Trace {
        let decl = self.w.decl(id);
        let trace = self.w.trace(id);
        let mut changes: Vec<(Tick, Value)> = (trace.changes().iter())
            .map(|(tick, value)| (self.place(*tick), value.clone()))
            .collect();
        for gap in &self.gaps {
            let Some(next) = self.points.get(gap.after) else {
                continue;
            };
            let after = trace.value_at(next.ticks.start);
            let last = gap.after.checked_sub(1).map(|i| self.points[i].ticks.end);
            let before = last.map_or(&Value::Undefined, |end| trace.value_at(Tick(end.0 - 1)));
            if id == self.over {
                let scale = 10_i128.pow(u32::from(prec - decimals(decl)));
                changes.extend(gap.positions.iter().map(|(tick, position)| {
                    let value = position
                        .map_or(Value::Undefined, |x| Value::of_units(&decl.kind, x / scale));
                    (*tick, value)
                }));
            } else if let Some((from, to)) = self.neighbors(gap) {
                let ends = if decl.kind.can_be_steady() && !jumps(decl, self.other) {
                    steady_units(before).zip(steady_units(after))
                } else {
                    None
                };
                if let Some((a, b)) = ends {
                    changes.extend(gap.positions.iter().filter_map(|(tick, position)| {
                        let part = position.as_ref()?.checked_sub(from)?;
                        let value = between(a, b, part, to.checked_sub(from)?)?;
                        Some((*tick, Value::of_units(&decl.kind, value.into())))
                    }));
                }
            } else if gap
                .positions
                .iter()
                .any(|(_, position)| self.is_regular(*position, prec))
            {
                changes.push((gap.ticks.start, Value::Undefined));
            }
            changes.push((gap.ticks.end, after.clone()));
        }
        changes.sort_by_key(|(tick, _)| *tick);
        // What was pushed last at a tick is the same as what was there.
        let mut kept: Vec<(Tick, Value)> = Vec::new();
        for (tick, value) in changes {
            if kept.last().is_some_and(|(t, _)| *t == tick) {
                kept.pop();
            }
            if kept.last().map_or(&Value::Undefined, |(_, v)| v) != &value {
                kept.push((tick, value));
            }
        }
        Trace { changes: kept }
    }

    fn finish(mut self, prec: u8) -> Recording {
        let count = self.points.len();
        self.gaps.retain(|gap| gap.after < count);
        let positions = self.gaps.iter().flat_map(|gap| &gap.positions);
        let missing = positions
            .filter(|(_, position)| self.is_regular(*position, prec))
            .count();
        let w = self.w;
        let signals = (w.signals.iter())
            .map(|decl| {
                let mut placed = decl.clone();
                placed.tolerance = Tolerance::default();
                for (tick, deviation) in decl.tolerance.changes() {
                    placed.tolerance.set_from(self.place(*tick), *deviation);
                }
                placed
            })
            .collect();
        let log = w.log.iter().map(|entry| LogEntry {
            tick: self.place(entry.tick),
            text: entry.text.clone(),
        });
        let messages = w.messages.iter().map(|message| Message {
            tick: self.place(message.tick),
            arrived: message.arrived.map(|tick| self.place(tick)),
            ..message.clone()
        });
        let recording = Recording {
            timebase: w.timebase,
            over: w.over.clone(),
            step: w.step,
            time_tolerance: w.time_tolerance,
            zero: w.zero,
            end: w
                .end
                .0
                .checked_sub(1)
                .map_or(Tick(0), |last| Tick(self.place(Tick(last)).0 + 1)),
            signals,
            traces: w.ids().map(|id| self.trace(id, prec)).collect(),
            log: log.collect(),
            messages: messages.collect(),
            fields: w.fields.clone(),
            alignment: Some(Arc::new(Alignment {
                original: w.clone(),
                missing,
            })),
            parts: super::Parts::default(),
        };
        debug_assert_eq!(recording.check_invariants(), Ok(()));
        recording
    }
}

/// On a straight line from `a` to `b`, after `part` of `whole`. Rounded, halves away from zero. `None` if the numbers are
/// too large to calculate with.
fn between(a: i64, b: i64, part: i128, whole: i128) -> Option<i64> {
    let (a, b) = (i128::from(a), i128::from(b));
    let way = (b - a).checked_mul(part)?.checked_mul(whole.signum())?;
    let whole = whole.checked_abs()?;
    let rounded = way.checked_abs()?.checked_mul(2)?.checked_add(whole)? / whole.checked_mul(2)?;
    i64::try_from(a + rounded * way.signum()).ok()
}

/// Which accepted values are within the tolerance along the axis: that of the position, or that of the time.
pub(crate) struct Reach<'a> {
    old: &'a Recording,
    new: &'a Recording,
    along: Along<'a>,
    /// Where it has found the last change that comes, and the last one that goes.
    places: [Place; 2],
    /// Where it has found the last value.
    value: Place,
}

enum Along<'a> {
    Signal {
        points: Vec<Point>,
        tolerance: &'a Tolerance,
        scale: i128,
    },
    /// So many ticks.
    Time(u64),
}

impl<'a> Along<'a> {
    /// With the position `over` of `w`, and the tolerance of `decl`. The other recording has the position with `prec` decimals.
    fn signal(w: &Recording, over: SignalId, decl: &'a SignalDecl, prec: u8) -> Option<Self> {
        if decl.tolerance.is_zero() {
            return None;
        }
        let prec = prec.max(decimals(decl));
        Some(Self::Signal {
            points: points(w, over, prec),
            tolerance: &decl.tolerance,
            scale: 10_i128.pow(u32::from(prec - decimals(decl))),
        })
    }
}

/// The accepted values within reach of a tick, and how far it goes on from the first and the last one: for a part of the
/// way to the value at another tick.
struct Window {
    ticks: Range<Tick>,
    edges: [Option<(Tick, i128, i128)>; 2],
}

impl<'a> Reach<'a> {
    /// `None` if there is no such tolerance.
    pub(crate) fn new(old: &'a Recording, new: &'a Recording) -> Option<Self> {
        if let Some(ticks @ 1..) = old.over.is_none().then_some(new.time_tolerance) {
            return Some(Self::along(old, new, Along::Time(ticks)));
        }
        let (id, _, decl) = common(old, new)?;
        let along = Along::signal(old, id, decl, decimals(old.decl(id)))?;
        Some(Self::along(old, new, along))
    }

    /// The other way round: what of `new` is within reach of a tick of `old`. An expected peak that the new recording doesn't
    /// have is only found like this.
    pub(crate) fn back(old: &'a Recording, new: &'a Recording) -> Option<Self> {
        if let Some(ticks @ 1..) = old.over.is_none().then_some(new.time_tolerance) {
            return Some(Self::along(new, old, Along::Time(ticks)));
        }
        let (id, own, decl) = common(old, new)?;
        let along = Along::signal(new, own, decl, decimals(old.decl(id)))?;
        Some(Self::along(new, old, along))
    }

    fn along(old: &'a Recording, new: &'a Recording, along: Along<'a>) -> Self {
        Self {
            old,
            new,
            along,
            places: Default::default(),
            value: Place::default(),
        }
    }

    /// The ticks at which something else of the signal `id` may be within reach, as lists in order.
    pub(crate) fn ticks(&self, id: SignalId) -> Vec<Vec<Tick>> {
        match &self.along {
            Along::Signal {
                points, tolerance, ..
            } => vec![
                points.iter().map(|p| p.ticks.start).collect(),
                tolerance.changes().iter().map(|(t, _)| *t).collect(),
            ],
            Along::Time(reach) => {
                let changes = self.old.trace(id).changes();
                let moved = |to: &dyn Fn(u64) -> u64| {
                    changes.iter().map(|(Tick(t), _)| Tick(to(*t))).collect()
                };
                vec![
                    moved(&|t| t.saturating_sub(*reach)),
                    moved(&|t| t.saturating_add(*reach)),
                ]
            }
        }
    }

    /// The next of these [`ticks`](Self::ticks).
    pub(crate) fn next_change(&self, id: SignalId, tick: Tick) -> Option<Tick> {
        let [coming, going] = &self.places;
        match &self.along {
            Along::Signal {
                points, tolerance, ..
            } => {
                let next = coming.count(points, |p| p.ticks.start <= tick);
                let changes = tolerance.changes();
                let other = going.count(changes, |(t, _)| *t <= tick);
                (changes.get(other).map(|(t, _)| *t).into_iter())
                    .chain(points.get(next).map(|p| p.ticks.start))
                    .min()
            }
            Along::Time(reach) => {
                let changes = self.old.trace(id).changes();
                // When a change comes within reach, and when the value before it is out of it.
                let comes = coming.count(changes, |(t, _)| t.0.saturating_sub(*reach) <= tick.0);
                let goes = going.count(changes, |(t, _)| t.0.saturating_add(*reach) <= tick.0);
                let comes = changes.get(comes).map(|(t, _)| t.0.saturating_sub(*reach));
                let goes = changes.get(goes).map(|(t, _)| t.0.saturating_add(*reach));
                // One at the largest tick never goes.
                let next = comes.into_iter().chain(goes).filter(|t| *t > tick.0);
                next.min().map(Tick)
            }
        }
    }

    /// Whether a real signal also has all values between two others. In a recording cycle by cycle, this isn't known, so one
    /// has to say it.
    pub(crate) fn is_steady(&self, id: SignalId) -> bool {
        let decl = self.old.decl(id);
        let theirs = self
            .new
            .lookup(decl.path.as_str())
            .and_then(|id| self.new.decl(id).steady);
        match &self.along {
            Along::Signal { .. } => !jumps(decl, self.new),
            Along::Time(_) => {
                !jumps(decl, self.new) && (decl.steady == Some(true) || theirs == Some(true))
            }
        }
    }

    /// Whether something at one tick may be at the other one as well.
    pub(crate) fn is_near(&self, old: Tick, new: Tick) -> bool {
        old == new
            || self
                .window(new)
                .is_some_and(|window| window.ticks.contains(&old))
    }

    /// Whether the recordings end close enough to each other.
    pub(crate) fn ends_near(&self, new: &Recording) -> bool {
        let (own, other) = (self.old.end(), new.end());
        match &self.along {
            _ if own == other => true,
            Along::Time(reach) => own.0.abs_diff(other.0) <= *reach,
            Along::Signal {
                tolerance, scale, ..
            } => {
                let last = |w: &Recording| {
                    let (id, end) = (w.over()?, Tick(w.end().0.checked_sub(1)?));
                    let prec = decimals(w.decl(id));
                    Some((units(w.value_at(id, end))?, prec, end))
                };
                let (Some((x, px, _)), Some((y, py, end))) = (last(self.old), last(new)) else {
                    return false;
                };
                let p = px.max(py);
                let scaled = |x: i128, prec| x.saturating_mul(10_i128.pow(u32::from(p - prec)));
                let apart = scaled(x, px).saturating_sub(scaled(y, py)).saturating_abs();
                apart <= tolerance.at(end).around_scaled(scaled(x, px), *scale)
            }
        }
    }

    fn window(&self, tick: Tick) -> Option<Window> {
        match &self.along {
            Along::Time(reach) => {
                let end = tick.0.saturating_add(*reach).saturating_add(1);
                let ticks = Tick(tick.0.saturating_sub(*reach))..Tick(end).min(self.old.end());
                let edges = [None, None];
                (ticks.start < ticks.end).then_some(Window { ticks, edges })
            }
            Along::Signal {
                points,
                tolerance,
                scale,
            } => {
                let at = points.partition_point(|p| p.ticks.start <= tick);
                let position = points.get(at.checked_sub(1)?)?.position?;
                let reach = tolerance.at(tick).around_scaled(position, *scale);
                let (window, edges) = window_of(points, tick, reach)?;
                let ticks = |i: usize| &points[i].ticks;
                // The last tick of the point before, or the first one of the next.
                let edge = |(i, part, whole): (usize, i128, i128)| {
                    let is_before = i < window.start;
                    let tick = if is_before {
                        Tick(ticks(i).end.0 - 1)
                    } else {
                        ticks(i).start
                    };
                    (tick, part, whole)
                };
                Some(Window {
                    ticks: ticks(window.start).start..ticks(window.end - 1).end,
                    edges: edges.map(|e| e.map(edge)),
                })
            }
        }
    }

    /// The lowest and highest accepted value of a number within reach of `tick`. Between two points, those with decimals change
    /// steadily. Whole numbers can jump, so not every value between both has to be allowed.
    pub(crate) fn extent(&self, id: SignalId, tick: Tick) -> Option<[i128; 2]> {
        let Window { ticks, edges } = self.window(tick)?;
        let trace = self.old.trace(id);
        let real = |value: &Value| steady_units(value).map(i128::from);
        let mut ends: Option<[i128; 2]> = None;
        let mut add = |x: i128| {
            let [low, high] = ends.unwrap_or([x; 2]);
            ends = Some([low.min(x), high.max(x)]);
        };
        (self.values(trace, &ticks).filter_map(units)).for_each(&mut add);
        for (edge, from) in (edges.into_iter()).zip([ticks.start, Tick(ticks.end.0 - 1)]) {
            let Some((to, part, whole)) = edge else {
                continue;
            };
            if let (Some(a), Some(b)) = (real(trace.value_at(from)), real(trace.value_at(to))) {
                // Of very large numbers, the whole way.
                match (b - a).checked_mul(part) {
                    Some(way) => {
                        [a + way.div_euclid(whole), a - (-way).div_euclid(whole)]
                            .into_iter()
                            .for_each(&mut add);
                    }
                    None => [a, b].into_iter().for_each(&mut add),
                }
            }
        }
        ends
    }

    /// Whether an accepted value within reach of `tick` is what `is_it` looks for.
    pub(crate) fn any(&self, id: SignalId, tick: Tick, is_it: impl Fn(&Value) -> bool) -> bool {
        let trace = self.old.trace(id);
        match self.window(tick) {
            Some(window) => self.values(trace, &window.ticks).any(is_it),
            None => is_it(self.value.value_at(trace, tick)),
        }
    }

    /// All values during `ticks`.
    fn values<'b>(&self, trace: &'b Trace, ticks: &Range<Tick>) -> impl Iterator<Item = &'b Value> {
        let first = self.value.value_at(trace, ticks.start);
        let changes = self.value.changes_in(trace, ticks);
        iter::once(first).chain(changes.iter().map(|(_, value)| value))
    }
}

/// The points at most `reach` from the one at `tick`, on the way there or on the way back, and how far it goes on from the
/// first and the last one: to another point, for a part of the way.
#[allow(clippy::type_complexity, reason = "used once")]
fn window_of(
    points: &[Point],
    tick: Tick,
    reach: i128,
) -> Option<(Range<usize>, [Option<(usize, i128, i128)>; 2])> {
    let i = points
        .partition_point(|p| p.ticks.start <= tick)
        .checked_sub(1)?;
    let center = points[i].position?;
    let mut window = i..i + 1;
    let mut edges = [None, None];
    for (side, edge) in edges.iter_mut().enumerate() {
        let mut at = i;
        let mut direction = 0;
        loop {
            let next = if side == 0 {
                at.checked_sub(1)
            } else {
                Some(at + 1)
            };
            let here = points[at].position.expect("only points with a position");
            let Some((next, there)) = next.and_then(|n| Some((n, points.get(n)?.position?))) else {
                break;
            };
            let step = there.cmp(&here) as i32;
            // Here it turns around: what comes then is another part of the way.
            if direction != 0 && step != direction {
                break;
            }
            direction = step;
            let apart = |x: i128, y: i128| x.saturating_sub(y).saturating_abs();
            if apart(there, center) > reach {
                let rest = reach - apart(here, center);
                *edge = (rest > 0).then_some((next, rest, apart(there, here)));
                break;
            }
            at = next;
            window = window.start.min(at)..window.end.max(at + 1);
        }
    }
    Some((window, edges))
}
/// A place on the way: at this tick, or for a part of the way to it from the one before.
pub(crate) type Moment = (Tick, Part);

/// Where a recording starts, and where it ends if it doesn't go on to the last tick.
pub(crate) type Piece = (Moment, Option<Moment>);

/// The values of `w` at each multiple of `step` of the signal `over`, in the order in which it passes them, and in between
/// where something would be missing otherwise. `step` is in units of its last decimal. `exact` has its values before they
/// were rounded, if they are known. `turn` is after how many steps it starts again at 0, if it does. Without a `piece`, it is the
/// whole recording.
///
/// Between two ticks, reals change steadily, except for those that jump. Everything else stays as it is until the next tick.
pub(crate) fn every(
    w: &Recording,
    over: SignalId,
    step: i64,
    exact: &[(Tick, f64)],
    turn: Option<i64>,
    piece: Option<Piece>,
) -> Result<Recording, String> {
    let decl = w.decl(over);
    let (positions, whole) = positions(w, over, step, exact, turn, piece);
    let mut points = passed(&positions, whole, piece.map(|(start, _)| start))?;
    for point in &mut points {
        if let (Some(multiple), Some(turn)) = (&mut point.multiple, turn) {
            *multiple = multiple.rem_euclid(turn);
        }
    }
    let ends = piece.map(|piece| cut(w, over, step, turn, piece, &mut points));
    if points.iter().all(|point| point.multiple.is_none()) {
        let step = decl.format_value(&Value::of_units(&decl.kind, step.into()));
        return Err(format!("`{}` is never at a multiple of {step}", decl.path));
    }
    let mut needed = needed(w, over, &points, &positions);
    if let Some((start, end)) = piece {
        let is_later = |tick: Tick| tick > start.0 || tick == start.0 && !start.1.is_all();
        needed.retain(|tick| is_later(*tick) && end.is_none_or(|(end, _)| *tick < end));
    }
    if points.len() + needed.len() > MOST_POINTS {
        return Err(format!("it would have more than {MOST_POINTS} points"));
    }
    points.extend(needed.into_iter().map(|tick| Passed {
        multiple: None,
        tick,
        part: Part::ALL,
    }));
    // On the way to a tick comes before the tick itself. The others are in order.
    points.sort_by_key(|point| (point.tick, point.part.is_all()));
    let mut known = BTreeMap::new();
    for (i, position) in [0, points.len() - 1]
        .into_iter()
        .zip(ends.into_iter().flatten())
    {
        if let Some(position) = position.filter(|_| points[i].multiple.is_none()) {
            known.insert((i, over), position);
        }
    }
    resampled(w, &points, Some((over, step)), &known)
}

/// Leaves only the `points` of this piece, with one at its start and one at its end. Returns the positions of these two.
fn cut(
    w: &Recording,
    over: SignalId,
    step: i64,
    turn: Option<i64>,
    (start, end): Piece,
    points: &mut Vec<Passed>,
) -> [Option<Value>; 2] {
    points.retain(|point| {
        point.compare(start).is_ge() && end.is_none_or(|end| point.compare(end).is_le())
    });
    let step = i128::from(step);
    // As shown, so a trigger at 5.5 is at 5.5.
    let position = |(tick, part): Moment| {
        let before = Tick(tick.0 - u64::from(!part.is_all()));
        let of = |tick| Some((tick, units(w.value_at(over, tick))));
        let ends = unwound(of(before).into_iter().chain(of(tick)).collect(), step, turn);
        let position = part.between(ends[0].1?, ends[1].1?);
        Some(turn.map_or(position, |turn| {
            position.rem_euclid(step * i128::from(turn))
        }))
    };
    let at = |(tick, part): Moment| {
        let position = position((tick, part))?;
        let multiple = (position % step == 0).then(|| i64::try_from(position / step).ok());
        let point = Passed {
            multiple: multiple.flatten(),
            tick,
            part,
        };
        Some((point, Value::of_units(&w.decl(over).kind, position)))
    };
    let is_same = |a: &Passed, b: &Passed| a.multiple.is_some() && a.multiple == b.multiple;
    // Of two that are the same, the first one counts, as everywhere on the way.
    let (start, end) = (at(start), end.and_then(at));
    let [start, end] = [start, end].map(Option::unzip);
    if let Some(start) = start.0 {
        if points.first().is_some_and(|point| is_same(point, &start)) {
            points.remove(0);
        }
        points.insert(0, start);
    }
    if let Some(end) = end.0
        && !points.last().is_some_and(|point| is_same(point, &end))
    {
        points.push(end);
    }
    [start.1, end.1]
}

/// The value that a signal has at a point.
fn value_of(decl: &SignalDecl, reader: &Reader, point: &Passed) -> Value {
    if point.part.is_all() {
        return reader.value_at(point.tick).clone();
    }
    // What is valid on the way to the tick.
    let held = reader.value_at(Tick(point.tick.0 - 1));
    match (
        steady_units(held),
        steady_units(reader.value_at(point.tick)),
    ) {
        (Some(a), Some(b)) if decl.steady != Some(false) => {
            Value::of_units(&decl.kind, point.part.between(a.into(), b.into()))
        }
        _ => held.clone(),
    }
}

/// For each signal, in the order of their ids.
fn readers(w: &Recording) -> Vec<Reader<'_>> {
    w.ids().map(|id| Reader::new(w.trace(id))).collect()
}

/// The values of a signal during `ticks`, each with its first tick.
fn during<'a>(reader: &Reader<'a>, ticks: &Range<Tick>) -> Vec<(Tick, &'a Value)> {
    if ticks.start >= ticks.end {
        return Vec::new();
    }
    let changes = reader.changes_in(ticks).iter().map(|(t, v)| (*t, v));
    [(ticks.start, reader.value_at(ticks.start))]
        .into_iter()
        .chain(changes)
        .collect()
}

/// What a tolerance allows at least around `expected`: numbers are rounded, so the last decimal can always be off by one.
fn least(decl: &SignalDecl, tick: Tick, expected: i128) -> i128 {
    let rounding = i128::from(decl.kind.can_be_steady());
    decl.tolerance.at(tick).around(expected).max(rounding)
}

/// Which of these `values` one would miss if one only saw `from` and `to`, before and after them:
///
/// - Of numbers, those that aren't between both, by more than the tolerance.
/// - Of everything else, all that come and go again.
fn missed(decl: &SignalDecl, values: &[(Tick, &Value)], from: &Value, to: &Value) -> Vec<Tick> {
    if decl.kind.decimals().is_some()
        && let (Some(a), Some(b)) = (units(from), units(to))
        && values.iter().all(|(_, value)| units(value).is_some())
    {
        let beyond = |x: i128| a.min(b).saturating_sub(x).max(x.saturating_sub(a.max(b)));
        let farthest = (values.iter().enumerate())
            .map(|(i, (tick, value))| {
                let x = units(value).unwrap_or(a);
                (beyond(x) - least(decl, *tick, x), i)
            })
            .max_by_key(|(far, i)| (*far, std::cmp::Reverse(*i)));
        let Some((1.., i)) = farthest else {
            return Vec::new();
        };
        let (tick, value) = values[i];
        let mut missed = missed(decl, &values[..i], from, value);
        missed.push(tick);
        // One that holds its value goes straight back.
        let holds = decl.steady == Some(false) || !decl.kind.can_be_steady();
        missed.extend(values.get(i + 1).filter(|_| holds).map(|(back, _)| *back));
        missed.extend(self::missed(decl, &values[i + 1..], value, to));
        return missed;
    }
    // One change is expected. It is also fine if it comes a bit before the next point.
    let mut runs: Vec<(Tick, &Value)> = Vec::new();
    for (tick, value) in values {
        if runs.last().map_or(from, |(_, last)| last) != *value {
            runs.push((*tick, value));
        }
    }
    if runs.len() == 1 && runs[0].1 == to {
        runs.pop();
    }
    runs.into_iter().map(|(tick, _)| tick).collect()
}

/// The ticks between the points, before the first and after the last one, that need a point of their own.
fn needed(
    w: &Recording,
    over: SignalId,
    points: &[Passed],
    positions: &[(Tick, Option<i128>)],
) -> BTreeSet<Tick> {
    let mut needed = BTreeSet::new();
    let readers = readers(w);
    let after = |point: &Passed| {
        if point.part.is_all() {
            Tick(point.tick.0 + 1)
        } else {
            point.tick
        }
    };
    // It has to be somewhere.
    let has_position = |tick: &Tick| *readers[over.index()].value_at(*tick) != Value::Undefined;
    for i in 0..=points.len() {
        let before = i.checked_sub(1).map(|i| &points[i]);
        let next = points.get(i);
        let ticks = before.map_or(Tick(0), after)..next.map_or(w.end(), |p| p.tick);
        if ticks.start >= ticks.end {
            continue;
        }
        // At the start and at the end, there is only a point on one side. On the other one is the first or the last tick.
        let end = match (before, next) {
            (None, _) => Some(ticks.start),
            (_, None) => Some(Tick(ticks.end.0 - 1)),
            _ => None,
        };
        for id in w.ids().filter(|id| *id != over) {
            let (decl, reader) = (w.decl(id), &readers[id.index()]);
            let at = |point: Option<&Passed>| match (point, end) {
                (Some(point), _) => value_of(decl, reader, point),
                (None, end) => reader.value_at(end.unwrap_or_default()).clone(),
            };
            let (from, to) = (at(before), at(next));
            // A number has to be near the only point, or it is missed.
            let point = if before.is_some() { &from } else { &to };
            let is_alone = end.is_some() && units(point).is_some();
            let (low, high) = if is_alone {
                (point, point)
            } else {
                (&from, &to)
            };
            let missed = missed(decl, &during(reader, &ticks), low, high);
            let is_other = match (units(&from), units(&to)) {
                (Some(a), Some(b)) => {
                    a.saturating_sub(b).saturating_abs() > least(decl, ticks.start, a)
                }
                _ => from != to,
            };
            let end = end.filter(|_| is_other || !missed.is_empty());
            needed.extend(missed.into_iter().chain(end).filter(has_position));
        }
    }
    // While it stands still, something else can change. That is known from the unrounded position only: a rounded one also
    // stays the same for a while if it moves slowly.
    for (i, (start, position)) in positions.iter().enumerate() {
        let end = positions.get(i + 1).map_or(w.end(), |(next, _)| *next);
        let last = Tick(end.0 - 1);
        let is_change = |id: SignalId| {
            let reader = &readers[id.index()];
            let (a, b) = (reader.value_at(*start), reader.value_at(last));
            match (units(a), units(b)) {
                (Some(a), Some(b)) => {
                    a.saturating_sub(b).saturating_abs() > least(w.decl(id), last, a)
                }
                _ => a != b,
            }
        };
        if last > *start && position.is_some() && w.ids().any(is_change) {
            needed.insert(last);
        }
    }
    needed
}

/// The values of `w` after each `period` from `start` on, if its ticks are at these `times`. The first one may be before.
/// `count` is how many of them, if it doesn't go on to the end.
///
/// Between two ticks, reals change steadily. Everything else stays as it is until the next tick.
pub(crate) fn even(
    w: &Recording,
    times: &[Duration],
    period: Duration,
    start: Duration,
    count: Option<u64>,
) -> Result<Recording, String> {
    let since_start = |time: Duration| {
        let nanos = |time: Duration| i128::try_from(time.as_nanos()).expect("below 2^94");
        nanos(time) - nanos(start)
    };
    let positions: Vec<(Tick, Option<i128>)> = (0..)
        .map(Tick)
        .zip(times.iter().map(|t| Some(since_start(*t))))
        .collect();
    let whole = since_start(start.saturating_add(period));
    let mut points = passed(&positions, whole, None)?;
    // The first time can be many periods before the start.
    points.retain(|point| point.multiple.is_none_or(|multiple| multiple >= 0));
    // The last values are valid at the next even time, or nobody would see them.
    if let Some(&(tick, Some(last))) = positions.last()
        && last > 0
        && last % whole != 0
    {
        points.push(Passed {
            multiple: None,
            tick,
            part: Part::ALL,
        });
    }
    let is_cut = count.is_some_and(|count| points.len() as u64 > count);
    if let Some(count) = count.and_then(|count| usize::try_from(count).ok()) {
        points.truncate(count);
    }
    let peaks = peaks(w, &points, &positions, whole, is_cut);
    resampled(w, &points, None, &peaks)
}

/// What one would miss between two even times, with the time that is nearest to it. Of several, the largest.
fn peaks(
    w: &Recording,
    points: &[Passed],
    positions: &[(Tick, Option<i128>)],
    whole: i128,
    is_cut: bool,
) -> BTreeMap<(usize, SignalId), Value> {
    let mut peaks: BTreeMap<(usize, SignalId), (i128, Value)> = BTreeMap::new();
    let readers = readers(w);
    for (i, point) in points.iter().enumerate() {
        let next = points.get(i + 1);
        if next.is_none() && is_cut {
            // What comes then isn't part of the recording.
            break;
        }
        let start = if point.part.is_all() {
            Tick(point.tick.0 + 1)
        } else {
            point.tick
        };
        let ticks = start..next.map_or(w.end(), |p| p.tick);
        for id in w.ids() {
            let (decl, reader) = (w.decl(id), &readers[id.index()]);
            let (from, to) = (
                value_of(decl, reader, point),
                value_of(decl, reader, next.unwrap_or(point)),
            );
            for tick in missed(decl, &during(reader, &ticks), &from, &to) {
                let value = reader.value_at(tick);
                let at = usize::try_from(tick.0)
                    .ok()
                    .and_then(|i| positions.get(i)?.1);
                let is_later = at.is_some_and(|at| at % whole * 2 >= whole) && next.is_some();
                let far = match (units(value), units(&from), units(&to)) {
                    (Some(x), Some(a), Some(b)) => {
                        a.min(b).saturating_sub(x).max(x.saturating_sub(a.max(b)))
                    }
                    _ => 0,
                };
                let peak = peaks
                    .entry((i + usize::from(is_later), id))
                    .or_insert((-1, Value::Undefined));
                if far > peak.0 {
                    *peak = (far, value.clone());
                }
            }
        }
    }
    peaks
        .into_iter()
        .map(|(at, (_, value))| (at, value))
        .collect()
}

/// What `w` has where it has `passed`. A signal over which it is recorded comes with the distance of its points. `peaks` are
/// values that it has instead.
fn resampled(
    w: &Recording,
    passed: &[Passed],
    over: Option<(SignalId, i64)>,
    peaks: &BTreeMap<(usize, SignalId), Value>,
) -> Result<Recording, String> {
    let text = |e: super::builder::BuildError| e.to_string();
    let mut b = RecordingBuilder::new(match over {
        Some(_) => Timebase::ticks(),
        None => w.timebase(),
    });
    let mut ids = Vec::new();
    for decl in w.signals() {
        let mut decl = decl.clone();
        decl.tolerance = Tolerance::default();
        ids.push(b.declare(decl).map_err(text)?);
    }
    let events = w.events();
    let mut events = events.iter().peekable();
    let readers = readers(w);
    for (n, point) in passed.iter().enumerate() {
        b.advance(Tick(n as u64)).map_err(text)?;
        let held = Tick(point.tick.0 - u64::from(!point.part.is_all()));
        for (id, old_id) in ids.iter().copied().zip(w.ids()) {
            let step = over
                .filter(|(over, _)| *over == old_id)
                .map(|(_, step)| step);
            let value = match (step.zip(point.multiple), peaks.get(&(n, old_id))) {
                (Some((step, multiple)), _) => Value::of_units(
                    &w.decl(old_id).kind,
                    i128::from(multiple) * i128::from(step),
                ),
                (_, Some(peak)) => peak.clone(),
                _ => value_of(w.decl(old_id), &readers[old_id.index()], point),
            };
            b.set(id, value).map_err(text)?;
            let deviation = w.decl(old_id).tolerance.at(held);
            b.set_tolerance(id, Tick(n as u64), deviation)
                .map_err(text)?;
        }
        let next = passed.get(n + 1).map(|next| next.tick);
        while let Some(event) = events.next_if(|e| next.is_none_or(|next| e.tick() < next)) {
            match event {
                Event::Log(entry) => b.log(&entry.text).map_err(text)?,
                Event::Message(_, m) => {
                    let index = b.message(&m.from, &m.to, &m.name).map_err(text)?;
                    if let Some(arrived) = m.arrived {
                        let after = passed.partition_point(|point| point.tick <= arrived);
                        let arrived = Tick((after as u64).saturating_sub(1).max(n as u64));
                        b.arrive(index, arrived).map_err(text)?;
                    }
                }
            }
        }
    }
    if let Some(fields) = w.fields_recording() {
        b.set_fields(fields.clone());
    }
    b.make_steady();
    if let Some((over, step)) = over {
        b.set_over(w.decl(over).path.clone());
        b.set_step(step);
    } else {
        b.set_time_tolerance(w.time_tolerance);
        b.set_zero(w.zero);
    }
    b.finish(Tick(passed.len() as u64)).map_err(text)
}

/// The position from each tick on at which it changes, or `None` if it has no value, and how much one `step` is.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "the units fit into an i64, and the rest is small"
)]
fn positions(
    w: &Recording,
    over: SignalId,
    step: i64,
    exact: &[(Tick, f64)],
    turn: Option<i64>,
    piece: Option<Piece>,
) -> (Vec<(Tick, Option<i128>)>, i128) {
    let changes = w.trace(over).changes();
    let step = i128::from(step);
    if exact.is_empty() {
        let positions = (changes.iter())
            .map(|(tick, value)| (*tick, units(value)))
            .collect();
        return (unwound(positions, step, turn), step);
    }
    let whole = step * FINE;
    let scale = 10_f64.powi(i32::from(decimals(w.decl(over))));
    let fine = |x: f64| {
        // The whole units first, or a large number would lose digits.
        let units = (x * scale).round();
        let rest = (x * scale - units) * FINE as f64;
        let fine = units as i128 * FINE + rest.round() as i128;
        // So a sum like 0.1 + 0.2 isn't next to the point that it should be at.
        let nearest = (fine + whole / 2).div_euclid(whole) * whole;
        let is_near = fine.abs_diff(nearest) < (step.min(FINE / 2)).unsigned_abs();
        if is_near { nearest } else { fine }
    };
    let lost = changes
        .iter()
        .filter(|(_, value)| *value == Value::Undefined);
    let mut positions: Vec<(Tick, Option<i128>)> = (exact.iter())
        .map(|(tick, x)| (*tick, Some(fine(*x))))
        .filter(|(tick, _)| *w.value_at(over, *tick) != Value::Undefined)
        .chain(lost.map(|(tick, _)| (*tick, None)))
        .collect();
    positions.sort_by_key(|(tick, _)| *tick);
    positions.dedup_by(|next, before| next.1 == before.1);
    // Where it starts and ends, it is at a point if it is shown there: 0.04 is 0.0. A tick before the start isn't shown.
    let is_shown = |tick: Tick| {
        piece.is_none_or(|(start, end)| {
            tick >= start.0 && end.is_none_or(|(end, part)| tick < end || part.is_all())
        })
    };
    for i in (0..positions.len())
        .filter(|i| is_shown(positions[*i].0))
        .collect::<Vec<_>>()
    {
        let is_inside = |j: Option<usize>| {
            j.and_then(|j| positions.get(j))
                .is_some_and(|(_, x)| x.is_some())
        };
        if is_inside(i.checked_sub(1)) && is_inside(Some(i + 1)) {
            continue;
        }
        let shown = units(w.value_at(over, positions[i].0)).filter(|x| x % step == 0);
        if let (Some(x), (_, Some(position))) = (shown, &mut positions[i]) {
            *position = x * FINE;
        }
    }
    // It can be at the same point as the one next to it now.
    positions.dedup_by(|next, before| next.1 == before.1);
    (unwound(positions, whole, turn), whole)
}

/// A position that starts again at 0 after each `turn`, as if it went on. Between two ticks, it goes the shorter way. `whole` is
/// one step, and a turn has many of them.
fn unwound(
    mut positions: Vec<(Tick, Option<i128>)>,
    whole: i128,
    turn: Option<i64>,
) -> Vec<(Tick, Option<i128>)> {
    let Some(turn) = turn.map(|turn| i128::from(turn) * whole) else {
        return positions;
    };
    let (mut offset, mut before) = (0, None);
    for (_, position) in &mut positions {
        let Some(now) = position else {
            continue;
        };
        if let Some(before) = before {
            let way: i128 = *now - before;
            let turns = (way.abs() * 2 + turn) / (turn * 2);
            offset -= way.signum() * turns * turn;
        }
        before = Some(*now);
        *now += offset;
    }
    positions
}

/// A point of the new recording.
struct Passed {
    /// The multiple that the position passes there; `None` if it is at the tick itself, wherever that is.
    multiple: Option<i64>,
    /// It is there at this tick, or on the way to it from the one before.
    tick: Tick,
    /// For which part of this way.
    part: Part,
}

impl Passed {
    /// Whether it is before or after this moment.
    fn compare(&self, (tick, part): Moment) -> Ordering {
        (self.tick.cmp(&tick)).then_with(|| self.part.compare(part))
    }
}

/// The points that the position passes. They are `whole` apart. What happens before the `start` isn't part of the recording.
fn passed(
    positions: &[(Tick, Option<i128>)],
    whole: i128,
    start: Option<Moment>,
) -> Result<Vec<Passed>, String> {
    let mut passed: Vec<Passed> = Vec::new();
    let mut before: Option<i128> = None;
    for &(tick, position) in positions {
        let Some(now) = position else {
            before = None;
            continue;
        };
        let from = before.replace(now);
        let (below, above) = (
            |x: i128| x.div_euclid(whole),
            |x: i128| -(-x).div_euclid(whole),
        );
        let (first, last) = match from {
            None if now % whole == 0 => (below(now), below(now)),
            None => continue,
            Some(from) if from < now => (below(from) + 1, below(now)),
            Some(from) => (above(from) - 1, above(now)),
        };
        let from = from.unwrap_or(now);
        let is_up = from <= now;
        if (is_up && first > last) || (!is_up && first < last) {
            continue;
        }
        if passed.len() as u128 + last.abs_diff(first) > MOST_POINTS as u128 {
            return Err(format!("it would have more than {MOST_POINTS} points"));
        }
        let mut next = first;
        loop {
            let multiple = i64::try_from(next)
                .map_err(|_| "it is too large for such small steps".to_owned())?;
            // It trembles, or turned around before the next one.
            let is_again = passed.last().is_some_and(|p| {
                p.multiple == Some(multiple) && start.is_none_or(|start| p.compare(start).is_ge())
            });
            if !is_again {
                passed.push(Passed {
                    multiple: Some(multiple),
                    tick,
                    part: Part::of(from, now, next * whole),
                });
            }
            if next == last {
                break;
            }
            next += if is_up { 1 } else { -1 };
        }
    }
    Ok(passed)
}

impl RecordingBuilder {
    /// Says over which signal it is recorded.
    pub(crate) fn set_over(&mut self, path: SignalPath) {
        self.over = Some(path);
    }

    /// Says how far apart its points are, in units of the last decimal of that signal.
    pub(crate) fn set_step(&mut self, step: i64) {
        self.step = Some(step);
    }

    /// Says at which tick its time is 0.
    pub(crate) fn set_zero(&mut self, zero: Tick) {
        self.zero = zero;
    }

    /// Says by how many ticks something may be earlier or later.
    pub(crate) fn set_time_tolerance(&mut self, ticks: u64) {
        self.time_tolerance = ticks;
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::diff::{Change, Note};
    use crate::format::Snapshot;
    use crate::render::{
        TermOptions, document, document_diff, interactive, terminal, terminal_diff,
    };
    use crate::{Edge, Plot, Recorder, Table, View, XyPlot, diff};

    /// Points with a position and values: a real with one decimal, and a number that is no number on a line.
    type Points = Vec<(i64, i64, u8)>;

    fn recording(points: &[(i64, i64, u8)], reach: i64, tolerance: i64) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x");
        let (x, y, step) = (rec.int::<i64>("x"), rec.real("y", 1), rec.int::<u8>("step"));
        rec.tolerance(x, f64::from(i32::try_from(reach).unwrap()));
        rec.tolerance(y, f64::from(i32::try_from(tolerance).unwrap()) / 10.0);
        for (t, (position, value, state)) in (0..).zip(points) {
            rec.tick(t);
            rec.set(x, *position);
            rec.set(y, f64::from(i32::try_from(*value).unwrap()) / 10.0);
            rec.set(step, *state);
        }
        rec.finish()
    }

    fn values(w: &Recording, path: &str) -> Vec<Option<i128>> {
        let id = w.lookup(path).unwrap();
        (0..w.end().0)
            .map(|t| units(w.value_at(id, Tick(t))))
            .collect()
    }

    fn some(values: &[i128]) -> Vec<Option<i128>> {
        values.iter().copied().map(Some).collect()
    }

    /// `y` is ten times `x` if nothing else is said.
    fn line(positions: &[i64]) -> Points {
        positions.iter().map(|x| (*x, 10 * x, 0)).collect()
    }

    #[test]
    fn the_same_points_need_nothing() {
        let (old, new) = (
            recording(&line(&[0, 1, 2]), 0, 0),
            recording(&line(&[0, 1, 2, 3]), 0, 0),
        );
        assert!(matches!(
            align(&old, &new),
            (Cow::Borrowed(_), Cow::Borrowed(_))
        ));
        let d = diff(&old, &new);
        assert_eq!((d.end, d.notes), (Some((Tick(3), Tick(4))), vec![]));
    }

    #[test]
    fn more_points_in_between() {
        let (old, new) = (
            recording(&line(&[0, 2, 4]), 0, 0),
            recording(&line(&[0, 1, 2, 4]), 0, 0),
        );
        let (a, b) = align(&old, &new);
        assert_eq!(values(&a, "x"), some(&[0, 1, 2, 4]));
        assert_eq!(values(&a, "y"), some(&[0, 10, 20, 40]));
        assert_eq!(values(&a, "x"), values(&b, "x"));
        let d = diff(&old, &new);
        assert!(d.signals.is_empty() && d.end.is_none());
        let over = SignalPath::new("x").unwrap();
        let (missing, extra) = (0, 1);
        assert_eq!(
            d.notes,
            [Note::Points {
                over,
                missing,
                extra
            }]
        );
    }

    /// The press doesn't go down as far, but the way back is compared with the way back.
    #[test]
    fn there_and_back() {
        let there = |bottom: i64| -> Points {
            let down = (0..=bottom).map(|x| (x, 10 * x, 0));
            down.chain((0..bottom).rev().map(|x| (x, 3 * x, 1)))
                .collect()
        };
        let (old, new) = (recording(&there(5), 0, 0), recording(&there(3), 0, 0));
        let (a, b) = align(&old, &new);
        assert_eq!(values(&a, "x"), some(&[0, 1, 2, 3, 4, 5, 4, 3, 2, 1, 0]));
        assert_eq!(values(&a, "x"), values(&b, "x"));
        let mut y = some(&[0, 10, 20, 30]);
        y.extend([None; 4]);
        y.extend(some(&[6, 3, 0]));
        assert_eq!(values(&b, "y"), y);
        // Also if the new one goes further.
        for (old, new) in [(&old, &new), (&new, &old)] {
            let d = diff(old, new);
            let y = d.signals.iter().find(|s| s.path.as_str() == "y").unwrap();
            let Change::Changed { spans, .. } = &y.change else {
                panic!()
            };
            assert_eq!(*spans, [Tick(4)..Tick(8)]);
        }
    }

    /// Found by a random recording: one ends while it stands still, and the other one goes on.
    #[test]
    fn standing_still_at_the_end() {
        let old = recording(&line(&[0, 1, 2]), 0, 0);
        let new = recording(&line(&[0, 1, 1]), 0, 0);
        for (old, new) in [(&old, &new), (&new, &old)] {
            let (a, b) = align(old, new);
            let common = usize::try_from(a.end().min(b.end()).0).unwrap();
            assert_eq!(values(&a, "x")[..common], values(&b, "x")[..common]);
            let d = diff(old, new);
            assert!(d.signals.is_empty() && !d.is_empty());
        }
    }

    /// An angle that starts again at 0 after each turn.
    #[test]
    fn several_turns() {
        let turns = |ys: [i64; 2]| -> Points {
            let turn = |y| [0, 90, 180, 270].map(|x| (x, y, 0));
            ys.into_iter().flat_map(turn).collect()
        };
        let (old, new) = (
            recording(&turns([1, 2]), 0, 0),
            recording(&turns([1, 3]), 0, 0),
        );
        let d = diff(&old, &new);
        let [y] = &d.signals[..] else { panic!("{d:?}") };
        let Change::Changed { spans, .. } = &y.change else {
            panic!()
        };
        assert_eq!(*spans, [Tick(4)..Tick(8)]);
    }

    /// 50 mm and 50.1 mm are the same position with a tolerance, and the nearest ones belong together.
    #[test]
    fn positions_within_the_tolerance() {
        let (old, new) = (line(&[0, 10, 20, 30]), line(&[1, 11, 19, 30]));
        let points = |w: &Recording| points(w, w.over().unwrap(), 0);
        let matched = |reach| {
            let (old, new) = (recording(&old, 0, 0), recording(&new, reach, 0));
            pairs(&points(&old), &points(&new), |_| reach.into())
        };
        let both = [0, 1, 2, 3].map(|i| Pair::Both(i, i));
        assert_eq!(matched(1), both);
        assert_eq!(matched(100), both);
        assert_eq!(matched(0).len(), 7);
        let (old, new) = (
            recording(&line(&[0, 1, 2]), 0, 0),
            recording(&line(&[1, 2]), 1, 0),
        );
        assert_eq!(
            pairs(&points(&old), &points(&new), |_| 1),
            [Pair::Old(0), Pair::Both(1, 0), Pair::Both(2, 1)]
        );
    }

    /// A steep edge, 2 further on.
    #[test]
    fn a_tolerance_along_the_axis() {
        let edge = |at: i64, reach: i64, tolerance: i64| {
            let points: Points = (0..10)
                .map(|x| (x, 100 * (x - at).clamp(0, 2), u8::from(x >= at)))
                .collect();
            recording(&points, reach, tolerance)
        };
        let old = edge(3, 0, 0);
        let differ = |new: &Recording| -> Vec<String> {
            let d = diff(&old, new);
            assert!(d.notes.is_empty() && d.end.is_none());
            d.signals.iter().map(|s| s.path.to_string()).collect()
        };
        assert_eq!(differ(&edge(5, 0, 0)), ["y", "step"]);
        assert_eq!(differ(&edge(5, 1, 0)), ["y", "step"]);
        assert_eq!(differ(&edge(5, 2, 0)), [""; 0]);
        assert_eq!(differ(&edge(1, 2, 0)), [""; 0]);
        // Both together: 1 further on, and 10 higher.
        assert_eq!(differ(&edge(5, 1, 99)), ["y", "step"]);
        assert_eq!(differ(&edge(5, 1, 100)), ["step"]);
    }

    /// What the signals are worth at a position doesn't depend on how fast it goes there.
    #[test]
    fn a_point_every_step() {
        let record = |cycles: u32, step: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("x").every(step);
            let (x, y) = (rec.real("x", 1), rec.real("y", 2));
            let side = rec.enumeration("side", ["left", "right"]);
            for t in 0..=cycles {
                let now = 10.0 * f64::from(t) / f64::from(cycles);
                rec.tick(t.into());
                rec.set(x, now);
                rec.set(y, 3.0 * now);
                rec.set(side, if now < 4.0 { "left" } else { "right" });
            }
            rec.finish()
        };
        let slow = record(1000, 2.0);
        assert_eq!(values(&slow, "x"), some(&[0, 20, 40, 60, 80, 100]));
        assert_eq!(values(&slow, "y"), some(&[0, 600, 1200, 1800, 2400, 3000]));
        assert_eq!(slow, record(70, 2.0));
        // Fewer cycles than points.
        assert_eq!(
            values(&record(3, 0.5), "y"),
            some(&(0..=20).map(|i| 150 * i).collect::<Vec<_>>())
        );
    }

    #[test]
    fn points_there_and_back() {
        let record = |positions: &[f64]| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("x").every(1.0);
            let x = rec.real("x", 0);
            for (t, position) in (0..).zip(positions) {
                rec.tick(t);
                rec.set(x, *position);
                rec.log(&format!("at {position}"));
            }
            rec.finish()
        };
        let passed = |positions: &[f64]| values(&record(positions), "x");
        assert_eq!(passed(&[0.0, 2.0, 0.0]), some(&[0, 1, 2, 1, 0]));
        // It turns around between two points, and trembles at one.
        assert_eq!(passed(&[0.6, 2.5, 0.6]), some(&[1, 2, 1]));
        // At rest, it isn't exactly at 0.
        assert_eq!(passed(&[0.1, 2.0, 0.1]), some(&[0, 1, 2, 1, 0]));
        assert_eq!(passed(&[-0.1, 2.0, -0.1]), some(&[0, 1, 2, 1, 0]));
        assert_eq!(passed(&[0.1, 0.0, 2.0, 2.1]), some(&[0, 1, 2]));
        assert_eq!(passed(&[0.9, 1.0, 0.2, 0.1]), some(&[1, 0]));
        assert_eq!(passed(&[0.9, 1.1, 0.9, 1.1, 2.0]), some(&[1, 2]));
        // Sums that aren't exact.
        assert_eq!(
            passed(&[0.1 + 0.2 - 0.3, 0.1 * 3.0 * 10.0]),
            some(&[0, 1, 2, 3])
        );
        assert_eq!(passed(&[-1.4, 1.4]), some(&[-1, 0, 1]));
        let ticks = |w: &Recording| -> Vec<u64> { w.log().iter().map(|e| e.tick.0).collect() };
        assert_eq!(ticks(&record(&[0.0, 0.5, 2.0, 2.4])), [0, 0, 2, 2]);
    }

    #[test]
    fn the_position_can_have_no_value() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x").every(1.0);
        let x = rec.real("x", 1);
        for t in 0..12 {
            rec.tick(t);
            if (4..8).contains(&t) {
                rec.set_undefined(x);
            } else {
                rec.set(x, f64::from(u32::try_from(t).unwrap()));
            }
        }
        assert_eq!(
            values(&rec.finish(), "x"),
            some(&[0, 10, 20, 30, 80, 90, 100, 110])
        );
    }

    const MS: Duration = Duration::from_millis(1);

    /// A ramp of 1 per ms, and where it is above 10.
    fn ramp(
        times: impl IntoIterator<Item = u32>,
        period: u32,
        late: u32,
        tolerance: u32,
    ) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(MS * period));
        rec.time_tolerance(MS * tolerance);
        let (y, on) = (rec.real("y", 1), rec.bool("on"));
        for time in times {
            rec.at(MS * (1000 + time));
            let now = f64::from(time.saturating_sub(late));
            rec.set(y, now);
            rec.set(on, now >= 10.0);
        }
        rec.finish()
    }

    #[test]
    fn uneven_times() {
        let even = ramp(0..=40, 2, 0, 0);
        assert_eq!(even.end(), Tick(21));
        assert_eq!(
            values(&even, "y"),
            some(&(0..=20).map(|i| 20 * i).collect::<Vec<_>>())
        );
        // States are known at the time stamps only, and then hold.
        let uneven = ramp([0, 3, 4, 9, 10, 17, 31, 40], 2, 0, 0);
        assert_eq!(uneven, even);
        // The last value is valid at the next even time.
        let w = ramp([0, 3, 7], 2, 0, 0);
        assert_eq!(values(&w, "y"), some(&[0, 20, 40, 60, 70]));
        assert_eq!(ramp([5], 2, 0, 0).end(), Tick(1));
    }

    #[test]
    fn a_tolerance_of_the_time() {
        // It goes up to `to` and stays there.
        let record = |late: u32, tolerance: u32, to: u32| {
            let mut rec = Recorder::new(Timebase::cycles(MS));
            rec.time_tolerance(MS * tolerance);
            let y = rec.real("y", 1);
            for time in 0..=40_u32 {
                rec.at(MS * time);
                rec.set(y, f64::from(time.saturating_sub(late).min(to)));
            }
            rec.finish()
        };
        let differs = |late: u32, tolerance: u32| {
            let d = diff(&record(0, 0, 30), &record(late, tolerance, 30));
            let back = diff(&record(late, 0, 30), &record(0, tolerance, 30));
            assert_eq!(d.is_empty(), back.is_empty(), "too late or too early");
            !d.is_empty()
        };
        assert!(!differs(0, 0) && differs(1, 0));
        assert!(!differs(3, 3) && differs(3, 2));
        // If it still goes on at the end, nobody knows whether the last values would have come.
        let d = diff(&record(0, 0, 99), &record(3, 3, 99));
        assert!(!d.is_empty());
        let w = ramp(0..=4, 1, 0, 2);
        let text = Snapshot::new(w.clone()).to_string();
        assert!(text.ends_with("end @5\n\ntolerance time 2\n"), "{text}");
        assert_eq!(
            text.parse::<Snapshot>().unwrap().recording.time_tolerance(),
            2
        );
    }

    /// A press: its position, a force in 0.1 kN, and a valve, for each cycle. A point every 1 mm.
    fn stroke(cycles: &[(f64, f64, bool)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x").every(1.0);
        let (x, y, step) = (rec.real("x", 2), rec.real("y", 1), rec.int::<u8>("step"));
        rec.tolerance(y, 0.5);
        for (t, (position, force, valve)) in (0..).zip(cycles) {
            rec.tick(t);
            rec.set(x, *position);
            rec.set(y, *force);
            rec.set(step, u8::from(*valve));
        }
        rec.finish()
    }

    #[test]
    fn a_peak_between_two_points_gets_a_point() {
        let cycles: Vec<(f64, f64, bool)> = (0..=40)
            .map(|i| (f64::from(i) / 10.0, 0.0, false))
            .collect();
        let calm = stroke(&cycles);
        assert_eq!(values(&calm, "x"), some(&[0, 100, 200, 300, 400]));
        let with = |changes: &[(usize, f64, bool)]| {
            let mut cycles = cycles.clone();
            for (i, force, valve) in changes {
                (cycles[*i].1, cycles[*i].2) = (*force, *valve);
            }
            stroke(&cycles)
        };
        // At 1.3 mm, and a pulse at 2.5 mm.
        let w = with(&[
            (12, 2.0, false),
            (13, 9.0, false),
            (14, 3.0, false),
            (25, 0.0, true),
        ]);
        assert_eq!(
            values(&w, "x"),
            some(&[0, 100, 130, 200, 250, 260, 300, 400])
        );
        assert_eq!(values(&w, "y"), some(&[0, 0, 90, 0, 0, 0, 0, 0]));
        assert_eq!(values(&w, "step"), some(&[0, 0, 0, 0, 1, 0, 0, 0]));
        // It is compared with the straight line of the other one, and its points are no difference.
        for (a, b) in [(&calm, &w), (&w, &calm)] {
            let d = diff(a, b);
            assert_eq!(d.signals.len(), 2);
            assert!(d.notes.is_empty() && d.end.is_none(), "{d:?}");
        }
        // Within the tolerance, and up and down around it.
        assert_eq!(with(&[(13, 0.5, false)]), calm);
        let w = with(&[(13, 9.0, false), (15, -8.0, false)]);
        assert_eq!(values(&w, "y"), some(&[0, 0, 90, -80, 0, 0, 0]));
    }

    #[test]
    fn what_changes_while_it_stands_still() {
        let mut cycles = vec![(0.0, 0.0, false), (1.0, 5.0, false), (2.0, 9.0, false)];
        cycles.extend((0..50).map(|i| (2.0, 9.0 - f64::from(i) / 10.0, i > 20)));
        cycles.extend([(1.0, 3.0, true), (0.0, 0.0, true)]);
        let w = stroke(&cycles);
        assert_eq!(values(&w, "x"), some(&[0, 100, 200, 200, 100, 0]));
        assert_eq!(values(&w, "y"), some(&[0, 50, 90, 41, 30, 0]));
        // If it moves slowly, its rounded position stays the same for some time as well.
        let slowly: Vec<(f64, f64, bool)> = (0..=4000)
            .map(|i| f64::from(i) / 1000.0)
            .map(|x| (x, 2.0 * x, false))
            .collect();
        assert_eq!(stroke(&slowly).end(), Tick(5));
    }

    #[test]
    fn a_peak_between_two_times_goes_to_the_nearest() {
        let record = |peak: u32| {
            let mut rec = Recorder::new(Timebase::cycles(MS * 10));
            let (y, on) = (rec.real("y", 0), rec.bool("on"));
            for time in 0..=40 {
                rec.at(MS * time);
                rec.set(y, if time == peak { 9.0 } else { 0.0 });
                rec.set(on, time == peak);
            }
            rec.finish()
        };
        for (peak, at) in [(12, 1), (17, 2), (20, 2), (39, 4)] {
            let w = record(peak);
            let y: Vec<i128> = (0..5).map(|t| if t == at { 9 } else { 0 }).collect();
            assert_eq!(values(&w, "y"), some(&y), "{peak}");
            let on = w.lookup("on").unwrap();
            assert_eq!(w.value_at(on, Tick(at)), &Value::Bool(true), "{peak}");
        }
    }

    /// A limit that a program sets never has a value in between.
    #[test]
    fn a_signal_that_jumps() {
        let record = |speed: f64, hold: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("x").every(1.0);
            let (x, limit) = (rec.real("x", 2), rec.real("limit", 0));
            if hold {
                rec.hold(limit);
            }
            let mut now = 0.0;
            for t in 0.. {
                rec.tick(t);
                rec.set(x, now);
                rec.set(limit, if now >= 2.01 { 100.0 } else { 0.0 });
                now += speed;
                if now > 4.0 {
                    break;
                }
            }
            values(&rec.finish(), "limit")
        };
        assert_eq!(record(0.07, true), some(&[0, 0, 0, 100]));
        assert_eq!(record(0.15, true), some(&[0, 0, 0, 100]));
        assert_ne!(record(0.07, false)[2], Some(0));
    }

    #[test]
    fn an_angle_that_starts_again() {
        let record = |speed: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("x").every(90.0).modulo(360.0);
            let (x, y) = (rec.real("x", 1), rec.real("y", 0));
            let mut angle = 0.0;
            for t in 0.. {
                rec.tick(t);
                rec.set(x, angle % 360.0);
                rec.set(y, 1000.0 + angle);
                if angle >= 720.0 {
                    break;
                }
                angle += speed;
            }
            rec.finish()
        };
        let (slow, fast) = (record(1.0), record(7.5));
        assert_eq!(
            values(&slow, "x"),
            some(&[0, 900, 1800, 2700, 0, 900, 1800, 2700, 0])
        );
        assert_eq!(
            values(&slow, "y"),
            some(&[1000, 1090, 1180, 1270, 1360, 1450, 1540, 1630, 1720])
        );
        assert!(diff(&slow, &fast).is_empty());
        // Backwards too.
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x").every(90.0).modulo(360.0);
        let x = rec.real("x", 1);
        for t in 0..30_u32 {
            rec.tick(t.into());
            rec.set(x, f64::from(1000 - 10 * t) % 360.0);
        }
        assert_eq!(values(&rec.finish(), "x"), some(&[2700, 1800, 900, 0]));
    }

    /// Found by a random recording: the value before a change is out of reach as soon as the change is as long ago as the
    /// tolerance.
    /// All new values fit somewhere, but one that is expected never comes.
    #[test]
    fn what_is_missing_for_a_short_time() {
        let record = |peak: Option<f64>, tolerance: u32| {
            let mut rec = Recorder::new(Timebase::cycles(MS));
            rec.time_tolerance(MS * tolerance);
            let (on, y) = (rec.bool("on"), rec.real("y", 1));
            for t in 0..20 {
                rec.tick(t);
                let now = peak.filter(|_| (8..10).contains(&t));
                rec.set(on, now.is_some());
                rec.set(y, now.unwrap_or(1.0));
            }
            rec.finish()
        };
        let fails = |old: &Recording, new: &Recording| -> Vec<Vec<Range<Tick>>> {
            let signals = diff(old, new).signals.into_iter();
            signals
                .map(|signal| match signal.change {
                    Change::Changed { spans, .. } => spans,
                    _ => panic!("it is in both"),
                })
                .collect()
        };
        let place = vec![Tick(8)..Tick(10)];
        for tolerance in 0..5 {
            let (with, without) = (record(Some(9.0), tolerance), record(None, tolerance));
            assert_eq!(fails(&with, &without), [place.clone(), place.clone()]);
            assert_eq!(fails(&without, &with), [place.clone(), place.clone()]);
        }
    }

    #[test]
    fn when_a_value_is_out_of_reach() {
        let record = |values: &[u8]| {
            let mut rec = Recorder::new(Timebase::cycles(MS));
            rec.time_tolerance(MS);
            let n = rec.int::<u8>("n");
            for (t, value) in (0..).zip(values) {
                rec.tick(t);
                rec.set(n, *value);
            }
            rec.finish()
        };
        let d = diff(&record(&[1, 1, 2, 2, 2]), &record(&[1, 1, 1, 1, 1]));
        let Change::Changed { spans, .. } = &d.signals[0].change else {
            panic!()
        };
        assert_eq!(*spans, [Tick(3)..Tick(5)]);
    }

    /// Messages, log entries and the end.
    #[test]
    fn the_tolerance_of_the_time_is_for_everything() {
        let record = |by: u64, tolerance: u32| {
            let mut rec = Recorder::new(Timebase::cycles(MS));
            rec.time_tolerance(MS * tolerance);
            rec.tick(3 + by);
            rec.message("a", "b", "go");
            rec.tick(5 + by);
            rec.log("gone");
            rec.tick(9 + by);
            rec.finish()
        };
        assert!(diff(&record(0, 0), &record(2, 2)).is_empty());
        assert!(diff(&record(2, 0), &record(0, 2)).is_empty());
        let d = diff(&record(0, 0), &record(2, 1));
        assert_eq!(
            (d.messages.len(), d.log.len(), d.end.is_some()),
            (1, 1, true)
        );
    }

    fn panics(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let error = std::panic::catch_unwind(f).unwrap_err();
        *error.downcast::<String>().unwrap()
    }

    #[test]
    fn what_cannot_be() {
        type Case = (fn(&mut Recorder), &'static str);
        let record = |over: &'static str, step: f64| {
            move || {
                let mut rec = Recorder::new(Timebase::ticks());
                rec.over(over).every(step);
                let (x, on) = (rec.real("x", 1), rec.bool("on"));
                rec.set(on, true);
                rec.set(x, 0.1);
                rec.tick(1);
                rec.set(x, 0.3);
                let _ = rec.finish();
            }
        };
        let texts = [
            (
                record("y", 1.0),
                "can't compare over `y`: it has to be a signal that is an int or real",
            ),
            (
                record("on", 1.0),
                "can't compare over `on`: it has to be a signal that is an int or real",
            ),
            (
                record("x", 0.25),
                "`x` has 1 decimal places, so it can't have a point every 0.25",
            ),
            (
                record("x", 1.0),
                "a point every 1 of `x`: `x` is never at a multiple of 1.0",
            ),
            (record("x", -1.0), "there can't be a point every -1"),
        ];
        for (f, text) in texts {
            assert_eq!(panics(f), format!("wavesnap: {text}"));
        }
        let times = |f: fn(&mut Recorder)| {
            move || {
                let mut rec = Recorder::new(Timebase::cycles(MS * 2));
                rec.at(MS * 5);
                f(&mut rec);
                let _ = rec.finish();
            }
        };
        let texts: [Case; 5] = [
            (|rec| rec.tick(1), "use either `tick` or `at`, not both"),
            (
                |rec| rec.at(MS * 4),
                "time can't go backwards: from 5ms to 4ms",
            ),
            (
                |rec| rec.time_tolerance(MS),
                "the tolerance of the time, 1ms, isn't a multiple of 2ms",
            ),
            (
                |rec| {
                    rec.over("x");
                },
                "recorded at times, so `x` needs a distance between its points: use `every`",
            ),
            (
                |rec| {
                    rec.over("x");
                    rec.time_tolerance(MS * 2);
                },
                "recorded over `x`, so there is no time: give `x` a tolerance instead",
            ),
        ];
        for (f, text) in texts {
            assert_eq!(panics(times(f)), format!("wavesnap: {text}"));
        }
        let late = || {
            let mut rec = Recorder::new(Timebase::ticks());
            let x = rec.real("x", 1);
            rec.set(x, 0.1);
            rec.over("x");
        };
        assert_eq!(
            panics(late),
            "wavesnap: call `over` before you record values of `x`"
        );
        let many = || {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("x").every(0.001);
            let x = rec.real("x", 3);
            rec.set(x, 0.0);
            rec.tick(1);
            rec.set(x, 1e9);
            let _ = rec.finish();
        };
        assert!(panics(many).contains("more than 1000000 points"));
    }

    #[test]
    fn what_it_is_over_is_in_the_file() {
        let w = recording(&line(&[0, 1]), 1, 0);
        let text = Snapshot::new(w.clone()).to_string();
        assert!(text.contains("time-unit: tick\nover: \"x\"\n---"), "{text}");
        let read = text.parse::<Snapshot>().unwrap().recording;
        // How values change isn't in the file.
        assert_eq!(read.arranged_like(&w), w);
        let mut rec = Recorder::new(Timebase::ticks());
        let x = rec.int::<i64>("x");
        rec.set(x, 1);
        let d = diff(&rec.finish(), &recording(&[(1, 0, 0)], 0, 0));
        assert!(
            matches!(
                &d.notes[..],
                [Note::Over {
                    expected: None,
                    actual: Some(_)
                }]
            ),
            "{d:?}"
        );
    }

    /// The position goes up and down in random steps.
    fn walk() -> impl Strategy<Value = Points> {
        let step = (
            prop_oneof![1..4_i64, 1..4_i64, -3..0_i64],
            -30..30_i64,
            0..3_u8,
        );
        prop::collection::vec(step, 1..14).prop_map(|steps| {
            let mut x = 0;
            steps
                .into_iter()
                .map(|(step, y, state)| {
                    x += step;
                    (x, y, state)
                })
                .collect()
        })
    }

    /// The accepted position can't have the values of the new one, which are needed where it lacks a point.
    #[test]
    fn a_position_with_another_type() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x");
        let x = rec.int::<u8>("x");
        for t in 0..3_u8 {
            rec.tick(t.into());
            rec.set(x, 100 * t);
        }
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x");
        let x = rec.int::<u16>("x");
        for t in 0..3_u16 {
            rec.tick(t.into());
            rec.set(x, 150 * t);
        }
        let new = rec.finish();
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &View::default(), &TermOptions::default());
        assert!(text.contains("x: kind int u8 → int u16"), "{text}");
        assert!(text.contains("300"), "{text}");
    }

    /// Some points are missing, or have other values.
    fn walks() -> impl Strategy<Value = (Points, Points)> {
        let other = prop::collection::vec((0..8_u8, -30..30_i64), 14);
        prop_oneof![
            (walk(), walk()),
            (walk(), other).prop_map(|(points, other)| {
                let changed =
                    points
                        .iter()
                        .zip(other)
                        .filter_map(|(point, (what, y))| match what {
                            0 => None,
                            1 => Some((point.0, y, point.2)),
                            _ => Some(*point),
                        });
                let changed: Points = changed.collect();
                (
                    points.clone(),
                    if changed.is_empty() { points } else { changed },
                )
            }),
        ]
    }

    /// Where it fails: at new values that are `wrong`. Or in a stretch in which none is, where an expected value is `missing`.
    fn failing(same: &[bool], wrong: &[bool], missing: &[bool]) -> Vec<bool> {
        let mut out = Vec::new();
        for stretch in same.chunk_by(|a, b| a == b) {
            let ticks = out.len()..out.len() + stretch.len();
            let is_wrong = wrong[ticks.clone()].contains(&true);
            let fails = if is_wrong { wrong } else { missing };
            out.extend(fails[ticks].iter().map(|fails| *fails && !stretch[0]));
        }
        out
    }

    proptest! {
        /// Nothing gets lost, whatever is moved.
        #[test]
        fn aligned_recordings_keep_their_points((old, new) in walks()) {
            let (old, new) = (recording(&old, 0, 0), recording(&new, 0, 0));
            let (a, b) = align(&old, &new);
            for (before, after) in [(&old, &a), (&new, &b)] {
                prop_assert_eq!(after.original(), before);
                let rows = |w: &Recording| -> Vec<_> {
                    let [x, y, step] = ["x", "y", "step"].map(|path| values(w, path));
                    x.into_iter().zip(y).zip(step).collect()
                };
                // All of its own points, in their order, among others.
                let (own, mut placed) = (rows(before), rows(after).into_iter());
                for row in own {
                    prop_assert!(placed.any(|other| other == row), "{:?}", row);
                }
                let count = usize::try_from(before.end().0).unwrap() + after.missing_points();
                // A point can last for several ticks.
                prop_assert!(usize::try_from(after.end().0).unwrap() >= count);
            }
            let common = a.end().min(b.end()).0.try_into().unwrap();
            prop_assert_eq!(&values(&a, "x")[..common], &values(&b, "x")[..common]);
        }

        /// The test fails exactly if the file would change, and then the picture says so.
        #[test]
        fn what_differs_is_seen((old, new) in walks()) {
            let (old, new) = (recording(&old, 0, 0), recording(&new, 0, 0));
            let d = diff(&old, &new);
            prop_assert_eq!(d.is_empty(), old == new);
            let reverse = diff(&new, &old);
            prop_assert_eq!(d.is_empty(), reverse.is_empty());
            for view in [View::default(), View::of(Table::of(["step", "y"]))] {
                let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default());
                let picture = document_diff(&old, &new, &d, &view).text;
                prop_assert!(!interactive(Some(&old), &new, &view).is_empty());
                if !d.is_empty() {
                    let signs = ["differs", "point", "end", " → ", "\n- ", "\n+ ", "━"];
                    prop_assert!(signs.iter().any(|sign| text.contains(sign)), "{}", text);
                    prop_assert!(!picture.is_empty());
                }
            }
        }

        /// With every kind of picture, also several of them, and with tolerances in both directions.
        #[test]
        fn can_be_drawn_in_any_way(
            (old, new) in walks(),
            (reach, tolerance) in (0..6_i64, 0..6_i64),
            kinds in prop::collection::vec(0..5_u8, 1..4),
        ) {
            let (old, new) = (recording(&old, reach, tolerance), recording(&new, reach, tolerance));
            let d = diff(&old, &new);
            let (high, step) = (Edge::above("y", 2), Edge::change("step"));
            let plot = Plot::all().reference("y", "x").difference("y");
            let (from, to) = (high.clone(), step.clone());
            let paths = XyPlot::of("x", "y").marker("m", high.clone());
            let all = [
                View::of(plot.marker("m", high.clone()).ruler("r", from.clone(), to.clone())),
                View::of(paths.ruler("r", from.clone(), to.clone())),
                View::of(XyPlot::of("y", "x").ruler("r", to.clone(), from.clone())),
                View::of(Table::of(["step", "y"]).marker("m", high).ruler("r", from, to)),
                View::of(Plot::of(["step"]).xy("x", "y").xy("step", "x")),
            ];
            let mut view = all[usize::from(kinds[0])].clone();
            for (i, kind) in kinds.iter().enumerate().skip(1) {
                view = view.also_first_of(&format!("p{i}"), &all[usize::from(*kind)]);
            }
            prop_assert!(!terminal(&new, &view, &TermOptions::default()).is_empty());
            let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default());
            if !d.is_empty() {
                let signs = ["differs", "point", "end", " → ", "\n- ", "\n+ ", "━", "not in this picture", " accepted "];
                prop_assert!(signs.iter().any(|sign| text.contains(sign)), "{}", text);
            }
            for (_, view) in view.pictures() {
                for text in [document(&new, &view).text, document_diff(&old, &new, &d, &view).text, interactive(Some(&old), &new, &view)] {
                    prop_assert!(!text.contains("NaN") && !text.contains("inf"), "{}", text);
                }
            }
        }

        /// All states that occur also occur at the points, in their order, and numbers never go beyond them.
        #[test]
        fn nothing_gets_lost(
            cycles in prop::collection::vec((-9..9_i32, -30..30_i32, 0..3_u8), 1..40),
        ) {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("x").every(1.0);
            let (x, y, step) = (rec.real("x", 1), rec.real("y", 0), rec.int::<u8>("step"));
            let state = rec.text("state");
            rec.hold(x);
            let mut position = 0;
            // So it passes at least one.
            let mut cycles = cycles;
            cycles.push((10, 0, 0));
            for (t, (way, value, number)) in (0..).zip(&cycles) {
                rec.tick(t);
                position += way;
                rec.set(x, f64::from(position) / 10.0);
                rec.set(y, f64::from(*value));
                rec.set(step, *number);
                rec.set(state, ["a", "b", "c"][usize::from(*number)]);
            }
            let w = rec.finish();
            let id = w.lookup("state").unwrap();
            let mut seen: Vec<&Value> = (0..w.end().0).map(|t| w.value_at(id, Tick(t))).collect();
            seen.dedup();
            let mut occurred: Vec<Value> = cycles.iter().map(|c| Value::Text(["a", "b", "c"][usize::from(c.2)].into())).collect();
            occurred.dedup();
            prop_assert_eq!(seen, occurred.iter().collect::<Vec<_>>());
            let (ys, all) = (values(&w, "y"), cycles.iter().map(|c| i128::from(c.1)));
            let (low, high) = (ys.iter().flatten().min().unwrap(), ys.iter().flatten().max().unwrap());
            prop_assert!(all.clone().min().unwrap() >= low - 1, "{:?}", ys);
            prop_assert!(all.max().unwrap() <= high + 1, "{:?}", ys);
        }

        /// The same for the time, tick by tick.
        #[test]
        fn what_is_within_reach_of_the_time(
            ys in prop::collection::vec((-9..9_i64, 0..3_u8), 1..14),
            others in prop::collection::vec((-9..9_i64, 0..3_u8), 1..14),
            reach in 0..5_u32,
            tolerance in 0..4_i64,
            is_measured in any::<bool>(),
        ) {
            let record = |points: &[(i64, u8)], reach: u32, tolerance: i64| {
                let mut rec = Recorder::new(Timebase::cycles(MS));
                rec.time_tolerance(MS * reach);
                let (y, step) = (rec.real("y", 0), rec.int::<u8>("step"));
                rec.tolerance(y, f64::from(i32::try_from(tolerance).unwrap()));
                for (t, (value, state)) in (0..).zip(points) {
                    if is_measured {
                        rec.at(MS * t);
                    } else {
                        rec.tick(t.into());
                    }
                    rec.set(y, f64::from(i32::try_from(*value).unwrap()));
                    rec.set(step, *state);
                }
                rec.finish()
            };
            let d = diff(&record(&ys, 0, 0), &record(&others, reach, tolerance));
            let differs = |path: &str, t: usize| d.signals.iter().any(|s| {
                let Change::Changed { spans, .. } = &s.change else { return false };
                s.path.as_str() == path && spans.iter().any(|s| s.contains(&Tick(t as u64)))
            });
            let reach = reach as usize;
            let (mut same, mut wrong, mut missing) = (Vec::new(), Vec::new(), Vec::new());
            for t in 0..ys.len().min(others.len()) {
                let near = &ys[t.saturating_sub(reach)..(t + reach + 1).min(ys.len())];
                let (low, high) = (near.iter().map(|p| p.0).min().unwrap(), near.iter().map(|p| p.0).max().unwrap());
                let (y, step) = others[t];
                // Between two measured values, there were all others. Cycle by cycle, there may have been a jump.
                let fits = if is_measured {
                    low - tolerance <= y && y <= high + tolerance
                } else {
                    near.iter().any(|(value, _)| (value - y).abs() <= tolerance)
                };
                wrong.push([!fits, !near.iter().any(|p| p.1 == step)]);
                // The other way round.
                let near = &others[t.saturating_sub(reach)..(t + reach + 1).min(others.len())];
                let (low, high) = (near.iter().map(|p| p.0).min().unwrap(), near.iter().map(|p| p.0).max().unwrap());
                let (old, old_step) = ys[t];
                let is_there = if is_measured {
                    low - tolerance <= old && old <= high + tolerance
                } else {
                    near.iter().any(|(value, _)| (value - old).abs() <= tolerance)
                };
                missing.push([!is_there, !near.iter().any(|p| p.1 == old_step)]);
                same.push([(old - y).abs() <= tolerance, old_step == step]);
            }
            for (i, path) in ["y", "step"].into_iter().enumerate() {
                let of = |list: &[[bool; 2]]| list.iter().map(|p| p[i]).collect::<Vec<_>>();
                let fails = failing(&of(&same), &of(&wrong), &of(&missing));
                for (t, fails) in fails.into_iter().enumerate() {
                    prop_assert_eq!(differs(path, t), fails, "{} at {}", path, t);
                }
            }
            prop_assert_eq!(d.end.is_some(), ys.len().abs_diff(others.len()) > reach);
        }

        /// A value fits if the accepted curve has one close enough, anywhere within reach. Here, one looks for it in small
        /// steps.
        #[test]
        fn what_is_within_reach(
            ys in prop::collection::vec((-30..30_i64, 0..3_u8), 8),
            others in prop::collection::vec((-30..30_i64, 0..3_u8), 8),
            reach in 0..8_i64,
            tolerance in 0..10_i64,
        ) {
            // Each 4 apart, so that the end of the reach is often between two points.
            let points = |ys: &[(i64, u8)]| -> Points {
                (0..).zip(ys).map(|(i, (y, step))| (4 * i, *y, *step)).collect()
            };
            let (old, new) = (points(&ys), points(&others));
            let d = diff(&recording(&old, 0, 0), &recording(&new, reach, tolerance));
            let differs = |path: &str, t: usize| d.signals.iter().any(|s| {
                let Change::Changed { spans, .. } = &s.change else { return false };
                s.path.as_str() == path && spans.iter().any(|s| s.contains(&Tick(t as u64)))
            });
            // Whether none of the values of `others` near `x` is like these.
            let is_missing = |(x, y, step): (i64, i64, u8), others: &Points| {
                let (from, to) = ((x - reach).max(0), (x + reach).min(28));
                // In quarters of the last decimal, all positions have whole values.
                let on_line: Vec<i64> = (from..=to)
                    .map(|x| {
                        let i = usize::try_from(x / 4).unwrap();
                        let (a, b) = (others[i].1, others.get(i + 1).map_or(others[i].1, |p| p.1));
                        4 * a + (b - a) * (x % 4)
                    })
                    .collect();
                // An edge that isn't a whole number is rounded to the next one.
                let low = on_line.iter().min().unwrap().div_euclid(4) - tolerance;
                let high = -(-on_line.iter().max().unwrap()).div_euclid(4) + tolerance;
                let mut states = others.iter().filter(|(at, ..)| (from..=to).contains(at));
                [y < low || y > high, !states.any(|p| p.2 == step)]
            };
            let both = || old.iter().zip(&new);
            let same: Vec<[bool; 2]> =
                both().map(|(a, b)| [(a.1 - b.1).abs() <= tolerance, a.2 == b.2]).collect();
            let wrong: Vec<[bool; 2]> = both().map(|(_, b)| is_missing(*b, &old)).collect();
            let missing: Vec<[bool; 2]> = both().map(|(a, _)| is_missing(*a, &new)).collect();
            for (i, path) in ["y", "step"].into_iter().enumerate() {
                let of = |list: &[[bool; 2]]| list.iter().map(|p| p[i]).collect::<Vec<_>>();
                let fails = failing(&of(&same), &of(&wrong), &of(&missing));
                for (t, fails) in fails.into_iter().enumerate() {
                    prop_assert_eq!(differs(path, t), fails, "{} at {}", path, t);
                }
            }
        }
    }
}
