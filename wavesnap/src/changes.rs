//! The change list: what exactly changed between two recordings, as text. [`changes`] documents what
//! it guarantees.
//!
//! The list is made from the data alone. Views have no part in it, so none can hide a change.
//!
//! Every signal is a *stream* of values with the ticks at which they start, and so is the log. Two
//! streams are [aligned](align) by value, also if values moved in time. What can't be matched is no
//! longer there, or new. How far matched values moved is told once for as long as it stays the same.
//!
//! The text has to be unambiguous, as the tests read it back. Lines that aren't about one signal start
//! with words separated by a space, which no signal name contains. Values and units are quoted as in
//! snapshot files.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use crate::diff::{same_kind, same_value, spans};
use crate::format::escape::write_escaped;
use crate::recording::Recording;
use crate::render::{TimeLabels, kind_text, timebase_text, value_text};
use crate::signal::{Kind, SignalDecl, SignalId};
use crate::time::Tick;
use crate::value::Value;
use crate::view::Radix;

/// Largest table for the best alignment. Beyond it, only values at the same tick are matched: the
/// list gets longer, but stays complete.
const MAX_CELLS: usize = 4_000_000;

/// Lists what changed from an accepted recording (`old`) to a new one, one change per line.
///
/// - **Complete:** the list and the old recording together give the new one, apart from differences
///   within the tolerance.
/// - **Exact:** it has the values and times themselves, not a drawing of them.
/// - **Short:** if values only moved in time, that is said once, with all the signals it concerns.
/// - **Empty** exactly if [`diff(old, new)`](crate::diff()) is, that is, if a test passes.
///
/// What it doesn't mention hasn't changed, neither in value nor in time.
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Recorder, Recording, Timebase, changes};
///
/// /// A motor that starts at `start` and gets warm.
/// fn record(start: u64, warm: f64) -> Recording {
///     let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
///     let (on, fan, temp) = (rec.bool("on"), rec.bool("fan"), rec.real("temp", 1));
///     rec.unit(temp, "°C");
///     for t in 0..20 {
///         rec.tick(t);
///         rec.set(on, t >= start && t < start + 10);
///         rec.set(fan, t >= start + 2 && t < start + 12);
///         rec.set(temp, if t >= 6 { warm } else { 20.0 });
///     }
///     rec.finish()
/// }
///
/// let list = changes(&record(3, 45.0), &record(5, 48.5));
/// assert_eq!(list.to_string(), "\
/// 20 ms later: on from 30 ms; fan from 50 ms
/// temp: 45.0 → 48.5 °C at 60 ms
/// ");
/// ```
#[must_use]
pub fn changes(old: &Recording, new: &Recording) -> Changes {
    changes_within(old, new, MAX_CELLS)
}

/// [`changes`] with another limit instead of [`MAX_CELLS`].
fn changes_within(old: &Recording, new: &Recording, max_cells: usize) -> Changes {
    // Pictures and lists name signals in the same order.
    let old = &old.arranged_like(new);
    let end = old.end().max(new.end());
    let mut list = List {
        old: TimeLabels::new(old.timebase(), end),
        new: TimeLabels::new(new.timebase(), end),
        max_cells,
        structure: Vec::new(),
        shifts: BTreeMap::new(),
        values: Vec::new(),
    };
    if old.timebase() != new.timebase() {
        list.structure.push(format!(
            "time base: {} → {}",
            timebase_text(old.timebase()),
            timebase_text(new.timebase())
        ));
    }
    if old.end() != new.end() {
        list.structure.push(format!(
            "recording end: {} → {}",
            list.old.point(old.end()),
            list.new.point(new.end())
        ));
    }
    signals(&mut list, old, new);
    let log = |w: &Recording| -> Vec<Point> {
        w.log()
            .iter()
            .map(|e| Point::exact(e.tick, Value::Text(e.text.clone())))
            .collect()
    };
    let write = |value: &Value| match value {
        Value::Text(text) => quoted(text),
        _ => unreachable!("log entries are texts"),
    };
    list.stream(&Stream {
        name: "log entry",
        unit: None,
        old: &log(old),
        new: &log(new),
        same: &|a, b| a.value == b.value,
        old_text: &write,
        new_text: &write,
    });
    list.finish()
}

/// What changed between two recordings, from [`changes`]. Its `Display` is the whole list, one line per
/// change, each ending in a line break.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changes {
    lines: Vec<String>,
}

impl Changes {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The list, one line per change.
    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// At most `max` lines (at least one); if that isn't all, the last one tells how many are missing.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase, changes};
    ///
    /// let old = Recorder::new(Timebase::ticks()).finish();
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// for name in ["a", "b", "c", "d"] {
    ///     rec.bool(name);
    /// }
    /// let list = changes(&old, &rec.finish());
    /// assert_eq!(list.folded(9), list.lines());
    /// assert_eq!(list.folded(3), ["new signal: a bool", "new signal: b bool", "… and 2 more changes"]);
    /// ```
    #[must_use]
    pub fn folded(&self, max: usize) -> Vec<String> {
        if self.lines.len() <= max.max(1) {
            return self.lines.clone();
        }
        let kept = max.saturating_sub(1);
        let mut lines = self.lines[..kept].to_vec();
        lines.push(format!("… and {} more changes", self.lines.len() - kept));
        lines
    }
}

impl fmt::Display for Changes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for line in &self.lines {
            writeln!(f, "{line}")?;
        }
        Ok(())
    }
}

/// Signals gone, new, renamed or declared differently, and the changes of their values.
fn signals(list: &mut List, old: &Recording, new: &Recording) {
    let limit = old.end().min(new.end());
    let only = |a: &Recording, b: &Recording| -> Vec<SignalId> {
        a.ids()
            .filter(|id| b.lookup(a.decl(*id).path.as_str()).is_none())
            .collect()
    };
    let (mut gone, mut added) = (only(old, new), only(new, old));
    // A signal has a new name if exactly one that is gone and one that is new are the same.
    let same = |o: SignalId, n: SignalId| {
        let (od, nd) = (old.decl(o), new.decl(n));
        let (a, b) = (old.trace(o).changes(), new.trace(n).changes());
        same_kind(&od.kind, &nd.kind)
            && od.unit == nd.unit
            && a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|((s, v), (t, w))| s == t && same_value_exactly(v, od, w, nd))
    };
    let renamed: Vec<(SignalId, SignalId)> = gone
        .iter()
        .filter_map(|&o| {
            let mut like = added.iter().copied().filter(|&n| same(o, n));
            let n = like.next().filter(|_| like.next().is_none())?;
            (gone.iter().filter(|&&other| same(other, n)).count() == 1).then_some((o, n))
        })
        .collect();
    gone.retain(|id| !renamed.iter().any(|(o, _)| o == id));
    added.retain(|id| !renamed.iter().any(|(_, n)| n == id));
    for (o, n) in renamed {
        let (from, to) = (&old.decl(o).path, &new.decl(n).path);
        list.structure
            .push(format!("signal renamed: {from} → {to}"));
    }
    for id in gone {
        let path = &old.decl(id).path;
        list.structure.push(format!("signal gone: {path}"));
    }
    for id in new.ids() {
        let nd = new.decl(id);
        let path = nd.path.as_str();
        let new_text = |value: &Value| text_of(nd, value);
        if added.contains(&id) {
            let unit = nd.unit.as_deref().map(|u| format!(" unit={}", quoted(u)));
            let declaration = format!("{path} {}{}", kind_text(&nd.kind), unit.unwrap_or_default());
            list.structure.push(format!("new signal: {declaration}"));
            list.stream(&Stream {
                name: path,
                unit: nd.unit.as_deref(),
                old: &[],
                new: &points(new, id),
                same: &|_, _| false,
                old_text: &new_text,
                new_text: &new_text,
            });
            continue;
        }
        let Some(old_id) = old.lookup(path) else {
            continue;
        };
        let od = old.decl(old_id);
        if !same_kind(&od.kind, &nd.kind) {
            let (from, to) = (kind_text(&od.kind), kind_text(&nd.kind));
            list.structure.push(format!("{path}: kind {from} → {to}"));
        }
        if od.unit != nd.unit {
            let unit = |d: &SignalDecl| d.unit.as_deref().map_or_else(|| "none".to_owned(), quoted);
            list.structure
                .push(format!("{path}: unit {} → {}", unit(od), unit(nd)));
        }
        let new_points = if nd.tolerance > 0 {
            tolerated(old, old_id, new, id, limit)
        } else {
            points(new, id)
        };
        list.stream(&Stream {
            name: path,
            unit: nd.unit.as_deref(),
            old: &points(old, old_id),
            new: &new_points,
            same: &|a, b| b.accepts(&a.value, od, nd),
            old_text: &|value| text_of(od, value),
            new_text: &new_text,
        });
    }
}

/// A value as in a snapshot file.
fn text_of(decl: &SignalDecl, value: &Value) -> String {
    match (value, &decl.kind) {
        (Value::Enum(i), Kind::Enum { variants }) => quoted(&variants[*i as usize]),
        _ => value_text(decl, Radix::Dec, value),
    }
}

/// A value of a stream and the tick from which it holds.
#[derive(Debug, Clone)]
struct Point {
    tick: Tick,
    value: Value,
    /// With a tolerance: the numbers that are close enough to everything this point stands for.
    range: Option<(i128, i128)>,
}

impl Point {
    fn exact(tick: Tick, value: Value) -> Self {
        Point {
            tick,
            value,
            range: None,
        }
    }

    /// Whether `old` can stand for this new value.
    fn accepts(&self, old: &Value, od: &SignalDecl, nd: &SignalDecl) -> bool {
        match (self.range, old) {
            (Some((low, high)), Value::Real(x)) if od.kind == nd.kind => {
                (low..=high).contains(&i128::from(*x))
            }
            _ => same_value_exactly(old, od, &self.value, nd),
        }
    }
}

/// [`same_value`] without tolerance.
fn same_value_exactly(old: &Value, od: &SignalDecl, new: &Value, nd: &SignalDecl) -> bool {
    match (old, new) {
        (Value::Real(_), Value::Real(_)) => {
            let exact = SignalDecl {
                tolerance: 0,
                ..nd.clone()
            };
            same_value(old, od, new, &exact)
        }
        _ => same_value(old, od, new, nd),
    }
}

/// The changes of a signal.
fn points(w: &Recording, id: SignalId) -> Vec<Point> {
    w.trace(id)
        .changes()
        .iter()
        .map(|(tick, value)| Point::exact(*tick, value.clone()))
        .collect()
}

/// The changes of a new real signal, with the old value wherever that is within the tolerance: such
/// differences are none.
fn tolerated(
    old: &Recording,
    old_id: SignalId,
    new: &Recording,
    id: SignalId,
    limit: Tick,
) -> Vec<Point> {
    let (od, nd) = (old.decl(old_id), new.decl(id));
    if od.kind != nd.kind {
        return points(new, id);
    }
    let (old_trace, new_trace) = (old.trace(old_id), new.trace(id));
    let differing = spans(old_trace, od, new_trace, nd, limit);
    let mut starts: Vec<Tick> = (old_trace.changes().iter())
        .chain(new_trace.changes())
        .map(|(tick, _)| *tick)
        .chain(differing.iter().flat_map(|s| [s.start, s.end]))
        .chain([Tick(0), limit])
        .filter(|tick| *tick < new.end())
        .collect();
    starts.sort_unstable();
    starts.dedup();
    let mut out: Vec<Point> = Vec::new();
    let mut spans = differing.iter().peekable();
    for tick in starts {
        while spans.next_if(|s| s.end <= tick).is_some() {}
        let differs = tick >= limit || spans.peek().is_some_and(|s| s.contains(&tick));
        let recorded = new_trace.value_at(tick);
        let value = if differs {
            recorded
        } else {
            old_trace.value_at(tick)
        };
        let range = match recorded {
            Value::Real(x) => {
                let (x, tolerance) = (i128::from(*x), i128::from(nd.tolerance));
                Some((x - tolerance, x + tolerance))
            }
            _ => None,
        };
        match out.last_mut() {
            Some(last) if last.value == *value => {
                last.range = last
                    .range
                    .zip(range)
                    .map(|((a, b), (c, d))| (a.max(c), b.min(d)));
            }
            None if value.is_undefined() => {}
            _ => out.push(Point {
                tick,
                value: value.clone(),
                range,
            }),
        }
    }
    out
}

/// What [`align`] says about one point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The old point with this index is still there, so many ticks later.
    Kept(usize, i128),
    /// The old point with this index is gone.
    Gone(usize),
    /// The new point with this index is new.
    New(usize),
}

/// Matches old and new points in order: as many as possible, and among those as many as possible at
/// the same tick.
fn align(
    old: &[Point],
    new: &[Point],
    same: &dyn Fn(&Point, &Point) -> bool,
    max_cells: usize,
) -> Vec<Step> {
    let shift = |i: usize, j: usize| i128::from(new[j].tick.0) - i128::from(old[i].tick.0);
    // What is unchanged at the start and moved by the same time at the end needs no search.
    let shorter = old.len().min(new.len());
    let start = (0..shorter)
        .take_while(|&i| shift(i, i) == 0 && same(&old[i], &new[i]))
        .count();
    let from_end = |k: usize| (old.len() - 1 - k, new.len() - 1 - k);
    let end = (0..shorter - start)
        .take_while(|&k| {
            let ((i, j), (last_i, last_j)) = (from_end(k), from_end(0));
            shift(i, j) == shift(last_i, last_j) && same(&old[i], &new[j])
        })
        .count();
    let olds = start..old.len() - end;
    let news = start..new.len() - end;

    let mut steps: Vec<Step> = (0..start).map(|i| Step::Kept(i, 0)).collect();
    let score =
        |i: usize, j: usize| same(&old[i], &new[j]).then(|| if shift(i, j) == 0 { 3 } else { 2 });
    if olds.len().saturating_mul(news.len()) <= max_cells {
        best_match(olds, news, &score, &shift, &mut steps);
    } else {
        match_ticks(old, new, olds, news, same, &mut steps);
    }
    steps.extend((0..end).rev().map(|k| {
        let (i, j) = from_end(k);
        Step::Kept(i, shift(i, j))
    }));
    steps
}

/// The alignment with the highest sum of scores (longest common subsequence).
fn best_match(
    olds: Range<usize>,
    news: Range<usize>,
    score: &dyn Fn(usize, usize) -> Option<u32>,
    shift: &dyn Fn(usize, usize) -> i128,
    steps: &mut Vec<Step>,
) {
    // `best[at(i, j)]`: the highest sum for everything from `i` and `j` on.
    let width = news.len() + 1;
    let at = |i: usize, j: usize| (i - olds.start) * width + (j - news.start);
    let mut best = vec![0u32; (olds.len() + 1) * width];
    let matched = |best: &[u32], i, j| score(i, j).map(|s| s + best[at(i + 1, j + 1)]);
    for i in olds.clone().rev() {
        for j in news.clone().rev() {
            best[at(i, j)] = matched(&best, i, j)
                .unwrap_or(0)
                .max(best[at(i + 1, j)])
                .max(best[at(i, j + 1)]);
        }
    }
    let (mut i, mut j) = (olds.start, news.start);
    while i < olds.end || j < news.end {
        let here = best[at(i, j)];
        if i < olds.end && j < news.end && matched(&best, i, j) == Some(here) {
            steps.push(Step::Kept(i, shift(i, j)));
            (i, j) = (i + 1, j + 1);
        } else if j == news.end || (i < olds.end && best[at(i + 1, j)] == here) {
            steps.push(Step::Gone(i));
            i += 1;
        } else {
            steps.push(Step::New(j));
            j += 1;
        }
    }
}

/// Matches only what is at the same tick, in linear time.
fn match_ticks(
    old: &[Point],
    new: &[Point],
    olds: Range<usize>,
    news: Range<usize>,
    same: &dyn Fn(&Point, &Point) -> bool,
    steps: &mut Vec<Step>,
) {
    let (mut i, mut j) = (olds.start, news.start);
    while i < olds.end || j < news.end {
        let order = if j == news.end {
            Ordering::Less
        } else if i == olds.end {
            Ordering::Greater
        } else {
            old[i].tick.cmp(&new[j].tick)
        };
        if order.is_eq() && same(&old[i], &new[j]) {
            steps.push(Step::Kept(i, 0));
            (i, j) = (i + 1, j + 1);
        } else if order.is_gt() {
            steps.push(Step::New(j));
            j += 1;
        } else {
            steps.push(Step::Gone(i));
            i += 1;
        }
    }
}

/// Two versions of a stream.
struct Stream<'a> {
    name: &'a str,
    unit: Option<&'a str>,
    old: &'a [Point],
    new: &'a [Point],
    same: &'a dyn Fn(&Point, &Point) -> bool,
    old_text: &'a dyn Fn(&Value) -> String,
    new_text: &'a dyn Fn(&Value) -> String,
}

/// The list while it is written.
struct List {
    old: TimeLabels,
    new: TimeLabels,
    max_cells: usize,
    /// Time base, end, signals gone, new and renamed, kinds and units.
    structure: Vec<String>,
    /// Ticks → the streams that moved by them, and from where on.
    shifts: BTreeMap<i128, Vec<String>>,
    values: Vec<String>,
}

impl List {
    fn stream(&mut self, s: &Stream) {
        let steps = align(s.old, s.new, s.same, self.max_cells);
        let unit = s
            .unit
            .map_or_else(String::new, |u| format!(" {}", quoted(u)));
        let name = s.name;
        let mut current = 0;
        let mut k = 0;
        while k < steps.len() {
            match steps[k] {
                Step::Kept(i, shift) if shift != current => {
                    let next = steps[k + 1..].iter().find_map(|step| match step {
                        Step::Kept(_, shift) => Some(*shift),
                        _ => None,
                    });
                    let from = place(&self.old, s.old, i);
                    if shift != 0 && next == Some(current) {
                        // Only this one moved; what follows didn't.
                        let tick = i128::from(s.old[i].tick.0) + shift;
                        let to = self.new.point(tick_from(tick));
                        let value = (s.old_text)(&s.old[i].value);
                        self.values
                            .push(format!("{name}: {value}{unit} moved from {from} to {to}"));
                    } else {
                        current = shift;
                        if shift == 0 {
                            self.values
                                .push(format!("{name}: as before from {from} on"));
                        } else {
                            let entry = self.shifts.entry(shift).or_default();
                            entry.push(format!("{name} from {from}"));
                        }
                    }
                }
                Step::Kept(..) => {}
                Step::Gone(i) => {
                    // Another value at the same tick replaces this one.
                    if let Some(Step::New(j)) = steps.get(k + 1).copied() {
                        let alone = |points: &[Point], i: usize| same_tick(points, i).1 == 1;
                        if s.old[i].tick == s.new[j].tick && alone(s.old, i) && alone(s.new, j) {
                            self.values.push(format!(
                                "{name}: {} → {}{unit} at {}",
                                (s.old_text)(&s.old[i].value),
                                (s.new_text)(&s.new[j].value),
                                place(&self.new, s.new, j)
                            ));
                            k += 2;
                            continue;
                        }
                    }
                    let value = (s.old_text)(&s.old[i].value);
                    let from = place(&self.old, s.old, i);
                    self.values
                        .push(format!("{name}: no longer {value}{unit} at {from}"));
                }
                Step::New(j) => {
                    let value = (s.new_text)(&s.new[j].value);
                    let from = place(&self.new, s.new, j);
                    self.values
                        .push(format!("{name}: now {value}{unit} at {from}"));
                }
            }
            k += 1;
        }
    }

    fn finish(self) -> Changes {
        let mut lines = self.structure;
        for (shift, streams) in self.shifts {
            let by = self.new.length(tick_from(shift.abs()).0);
            let direction = if shift > 0 { "later" } else { "earlier" };
            lines.push(format!("{by} {direction}: {}", streams.join("; ")));
        }
        lines.extend(self.values);
        Changes { lines }
    }
}

fn tick_from(tick: i128) -> Tick {
    Tick(u64::try_from(tick).expect("a tick or a distance of two"))
}

/// The position of point `i` among those at its tick, from 1, and how many there are.
fn same_tick(points: &[Point], i: usize) -> (usize, usize) {
    let tick = points[i].tick;
    let first = points.partition_point(|p| p.tick < tick);
    let after = points.partition_point(|p| p.tick <= tick);
    (i - first + 1, after - first)
}

/// Where point `i` is: its time, and its position if there are several at that tick (log entries).
fn place(labels: &TimeLabels, points: &[Point], i: usize) -> String {
    let time = labels.point(points[i].tick);
    match same_tick(points, i) {
        (_, 1) => time,
        (position, _) => format!("{time} (#{position})"),
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::new();
    write_escaped(&mut out, text).expect("writing to a String");
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;
    use proptest::sample::Index;

    use super::*;
    use crate::recording::arbitrary;
    use crate::{Recorder, SignalPath, Timebase, diff};

    /// A recording as plain text, to compare with what [`Reader`] makes of a list. On purpose
    /// independent of the code above.
    #[derive(Debug, Clone, PartialEq)]
    struct Model {
        unit_of_time: String,
        period: Option<u128>,
        end: u64,
        signals: BTreeMap<String, Signal>,
        log: Vec<(u64, String)>,
    }

    #[derive(Debug, Clone, PartialEq, Default)]
    struct Signal {
        kind: String,
        unit: String,
        values: Vec<(u64, String)>,
    }

    impl Model {
        fn of(w: &Recording) -> Self {
            let signal = |id| {
                let decl = w.decl(id);
                let changes = w.trace(id).changes().iter();
                Signal {
                    kind: kind_text(&decl.kind),
                    unit: decl.unit.as_deref().map_or("none".into(), quoted),
                    values: changes.map(|(t, v)| (t.0, text_of(decl, v))).collect(),
                }
            };
            Model {
                unit_of_time: w.timebase().unit.as_str().into(),
                period: w.timebase().period.map(|p| p.as_nanos()),
                end: w.end().0,
                signals: w
                    .ids()
                    .map(|id| (w.decl(id).path.to_string(), signal(id)))
                    .collect(),
                log: w
                    .log()
                    .iter()
                    .map(|e| (e.tick.0, quoted(&e.text)))
                    .collect(),
            }
        }

        /// The tick of a time like `1.5 ms` or `cycle 7`.
        fn tick(&self, text: &str) -> u64 {
            let (a, b) = text.split_once(' ').unwrap();
            if a == self.unit_of_time {
                return b.parse().unwrap();
            }
            self.ticks(text)
        }

        /// The number of ticks in a distance like `1.5 ms` or `7 cycles`.
        fn ticks(&self, text: &str) -> u64 {
            let (number, unit) = text.split_once(' ').unwrap();
            if unit.trim_end_matches('s') == self.unit_of_time {
                return number.parse().unwrap();
            }
            let decimals = match unit {
                "s" => 9,
                "ms" => 6,
                "us" => 3,
                "ns" => 0,
                _ => panic!("{text:?}"),
            };
            let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
            let nanos: u128 = format!("{whole}{fraction:0<decimals$}").parse().unwrap();
            let period = self.period.unwrap();
            assert_eq!(nanos % period, 0, "{text}: not a whole number of ticks");
            u64::try_from(nanos / period).unwrap()
        }
    }

    /// What a list says about one stream.
    #[derive(Debug, Default)]
    struct Edits {
        /// Old index → ticks everything moves by from there on.
        shifts: BTreeMap<usize, i128>,
        gone: Vec<usize>,
        /// Old index → its tick in the new recording, for single ones.
        moved: BTreeMap<usize, u64>,
        /// Tick, position at that tick from 1 (0: the only one), value.
        new: Vec<(u64, usize, String)>,
    }

    /// Makes the new recording of the old one and the *text* of a list.
    struct Reader {
        old: Model,
        new: Model,
        edits: BTreeMap<String, Edits>,
    }

    impl Reader {
        fn read(old: &Recording, text: &str) -> Model {
            let old = Model::of(old);
            let mut reader = Reader {
                new: old.clone(),
                old,
                edits: BTreeMap::new(),
            };
            for line in text.lines() {
                reader.line(line);
            }
            reader.apply();
            reader.new
        }

        fn line(&mut self, line: &str) {
            let (head, rest) = line.split_once(": ").unwrap();
            let arrow = || rest.split_once(" → ").unwrap();
            match head {
                "time base" => {
                    let to = arrow().1;
                    let (unit, period) = to.split_once(" (").map_or((to, None), |(unit, p)| {
                        let p = p.trim_end_matches(')');
                        let at = p.find(|c: char| !c.is_ascii_digit()).unwrap();
                        let number: u128 = p[..at].parse().unwrap();
                        let scale = match &p[at..] {
                            "s" => 1_000_000_000,
                            "ms" => 1_000_000,
                            "us" => 1_000,
                            _ => 1,
                        };
                        (unit, Some(number * scale))
                    });
                    self.new.unit_of_time = unit.into();
                    self.new.period = period;
                }
                "recording end" => self.new.end = self.new.tick(arrow().1),
                "signal renamed" => {
                    let signal = self.new.signals.remove(arrow().0).unwrap();
                    self.new.signals.insert(arrow().1.into(), signal);
                }
                "signal gone" => assert!(self.new.signals.remove(rest).is_some()),
                "new signal" => {
                    let (path, declaration) = rest.split_once(' ').unwrap();
                    let (kind, unit) = declaration
                        .split_once(" unit=")
                        .unwrap_or((declaration, "none"));
                    let signal = Signal {
                        kind: kind.into(),
                        unit: unit.into(),
                        values: Vec::new(),
                    };
                    self.new.signals.insert(path.into(), signal);
                }
                _ if head.ends_with(" later") || head.ends_with(" earlier") => {
                    let (by, direction) = head.rsplit_once(' ').unwrap();
                    let ticks = i128::from(self.new.ticks(by));
                    let ticks = if direction == "later" { ticks } else { -ticks };
                    for stream in rest.split("; ") {
                        let (name, from) = stream.rsplit_once(" from ").unwrap();
                        let index = self.find(name, from);
                        self.edits(name).shifts.insert(index, ticks);
                    }
                }
                name => self.value(name, rest),
            }
        }

        /// A line about one stream.
        fn value(&mut self, name: &str, rest: &str) {
            // Values can contain anything but are quoted then.
            if let Some(change) = rest.strip_prefix("kind ").filter(|r| !r.starts_with('→')) {
                self.new.signals.get_mut(name).unwrap().kind =
                    change.split_once(" → ").unwrap().1.into();
            } else if let Some(change) = rest.strip_prefix("unit ").filter(|r| !r.starts_with('→'))
            {
                self.new.signals.get_mut(name).unwrap().unit =
                    change.split_once(" → ").unwrap().1.into();
            } else if let Some(from) = rest.strip_prefix("as before from ") {
                let index = self.find(name, from.strip_suffix(" on").unwrap());
                self.edits(name).shifts.insert(index, 0);
            } else if let Some(gone) = rest.strip_prefix("no longer ") {
                let index = self.find(name, gone.rsplit_once(" at ").unwrap().1);
                self.edits(name).gone.push(index);
            } else if let Some(new) = rest.strip_prefix("now ").filter(|r| !r.starts_with('→')) {
                let (value, _) = token(new);
                let (tick, position) = self.place(new.rsplit_once(" at ").unwrap().1);
                self.edits(name).new.push((tick, position, value));
            } else if let Some((value, to)) = arrow_after(rest) {
                // The time is that of the new recording; the old value was at the same tick.
                let (tick, position) = self.place(to.rsplit_once(" at ").unwrap().1);
                let old = Self::stream(&self.old, name);
                let index = old.iter().position(|v| v.0 == tick).unwrap();
                assert_eq!(old[index].1, value);
                self.edits(name).gone.push(index);
                self.edits(name).new.push((tick, position, token(to).0));
            } else {
                let (_, moved) = rest.rsplit_once(" moved from ").unwrap();
                let (from, to) = moved.split_once(" to ").unwrap();
                let index = self.find(name, from);
                let tick = self.new.tick(to);
                self.edits(name).moved.insert(index, tick);
            }
        }

        fn edits(&mut self, name: &str) -> &mut Edits {
            self.edits.entry(name.into()).or_default()
        }

        fn stream(model: &Model, name: &str) -> Vec<(u64, String)> {
            if name == "log entry" {
                return model.log.clone();
            }
            model
                .signals
                .get(name)
                .map_or_else(Vec::new, |s| s.values.clone())
        }

        /// The index of the old value at a place like `50 ms` or `50 ms (#2)`.
        fn find(&self, name: &str, place: &str) -> usize {
            let (time, position) = split_place(place);
            let tick = self.old.tick(time);
            let values = Self::stream(&self.old, name);
            let mut at_tick = (0..values.len()).filter(|&i| values[i].0 == tick);
            assert!(position > 0 || at_tick.clone().count() == 1, "{place}");
            at_tick.nth(position.max(1) - 1).unwrap()
        }

        /// The tick and position of a place in the new recording.
        fn place(&self, place: &str) -> (u64, usize) {
            let (time, position) = split_place(place);
            (self.new.tick(time), position)
        }

        fn apply(&mut self) {
            for (name, mut edits) in std::mem::take(&mut self.edits) {
                let mut values = Vec::new();
                let mut shift = 0;
                for (i, (tick, value)) in Self::stream(&self.old, &name).into_iter().enumerate() {
                    shift = edits.shifts.get(&i).copied().unwrap_or(shift);
                    if edits.gone.contains(&i) {
                        continue;
                    }
                    let moved = u64::try_from(i128::from(tick) + shift).ok();
                    let tick = edits.moved.get(&i).copied().or(moved).unwrap();
                    values.push((tick, value));
                }
                edits.new.sort();
                for (tick, position, value) in edits.new {
                    let first = values.iter().position(|v| v.0 >= tick);
                    let i = first.unwrap_or(values.len()) + position.max(1) - 1;
                    values.insert(i, (tick, value));
                }
                if name == "log entry" {
                    self.new.log = values;
                } else {
                    self.new.signals.get_mut(&name).unwrap().values = values;
                }
            }
        }
    }

    /// The value at the start of `text`: quoted, or up to a space.
    fn token(text: &str) -> (String, &str) {
        let end = if text.starts_with('"') {
            let mut escaped = false;
            let close = text.char_indices().skip(1).find(|(_, c)| {
                let end = *c == '"' && !escaped;
                escaped = *c == '\\' && !escaped;
                end
            });
            close.unwrap().0 + 1
        } else {
            text.find(' ').unwrap_or(text.len())
        };
        (text[..end].to_owned(), &text[end..])
    }

    /// `<value> → <rest>`
    fn arrow_after(text: &str) -> Option<(String, &str)> {
        let (value, rest) = token(text);
        rest.strip_prefix(" → ").map(|rest| (value, rest))
    }

    /// `50 ms (#2)` → `50 ms` and 2.
    fn split_place(place: &str) -> (&str, usize) {
        place.split_once(" (#").map_or((place, 0), |(time, n)| {
            (time, n.trim_end_matches(')').parse().unwrap())
        })
    }

    /// Decimals say nothing about whether two numbers are equal.
    fn normalized(mut model: Model) -> Model {
        for signal in model
            .signals
            .values_mut()
            .filter(|s| s.kind.starts_with("real"))
        {
            for (_, value) in &mut signal.values {
                if value.contains('.') {
                    let digits = value.trim_end_matches('0').trim_end_matches('.').len();
                    value.truncate(digits);
                }
            }
        }
        model
    }

    fn without_tolerance(w: &Recording) -> Recording {
        edited(w, |signals, _| {
            for (decl, _) in signals {
                decl.tolerance = 0;
            }
        })
    }

    type Edited = (SignalDecl, Vec<(Tick, Value)>);

    /// `w` with other signals and log entries; the end follows.
    fn edited(
        w: &Recording,
        edit: impl FnOnce(&mut Vec<Edited>, &mut Vec<(Tick, String)>),
    ) -> Recording {
        let mut signals: Vec<Edited> = (w.signals().iter().cloned())
            .zip(arbitrary::traces(w))
            .collect();
        let mut log = arbitrary::log(w);
        edit(&mut signals, &mut log);
        let last = (signals.iter().filter_map(|(_, t)| t.last().map(|c| c.0)))
            .chain(log.last().map(|l| l.0))
            .max();
        let end = last.map_or(w.end(), |t| w.end().max(Tick(t.0 + 1)));
        let (decls, traces): (Vec<_>, Vec<_>) = signals.into_iter().unzip();
        arbitrary::build(w.timebase(), decls, &traces, &log, end)
    }

    /// A change as it happens in practice.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum Edit {
        /// Everything after some time is later.
        AllLater,
        /// One signal is later.
        OneLater,
        /// Two changes of one signal are later, those after them aren't.
        TwoLater,
        Rename,
        Remove,
        Unit,
        RemoveChange,
        /// A log entry less, or one twice in the same tick.
        Log,
    }

    const EDITS: [Edit; 8] = [
        Edit::AllLater,
        Edit::OneLater,
        Edit::TwoLater,
        Edit::Rename,
        Edit::Remove,
        Edit::Unit,
        Edit::RemoveChange,
        Edit::Log,
    ];

    fn apply(w: &Recording, edit: Edit, pick: Index, by: u64) -> Recording {
        edited(w, |signals, log| {
            let from = Tick(w.end().0.saturating_sub(by + 1));
            let late = |t: &mut Tick| {
                if *t >= from {
                    t.0 += by;
                }
            };
            if edit == Edit::Log {
                if !log.is_empty() {
                    let i = pick.index(log.len());
                    if by == 1 {
                        log.remove(i);
                    } else {
                        log.insert(i, log[i].clone());
                    }
                }
                return;
            }
            if signals.is_empty() {
                return;
            }
            let i = pick.index(signals.len());
            match edit {
                Edit::AllLater => {
                    signals
                        .iter_mut()
                        .flat_map(|s| &mut s.1)
                        .for_each(|c| late(&mut c.0));
                    for (tick, _) in log {
                        late(tick);
                    }
                }
                Edit::OneLater => signals[i].1.iter_mut().for_each(|c| late(&mut c.0)),
                Edit::TwoLater => {
                    let trace = &mut signals[i].1;
                    let first = trace.len() / 3;
                    let fits = |t: &[(Tick, Value)]| t.get(2).is_none_or(|n| t[1].0.0 + by < n.0.0);
                    if trace.len() >= 2 && fits(&trace[first..]) {
                        trace[first..].iter_mut().take(2).for_each(|c| c.0.0 += by);
                    }
                }
                Edit::Rename => {
                    let path = SignalPath::new("other.name").unwrap();
                    if signals.iter().all(|s| s.0.path != path) {
                        signals[i].0.path = path;
                    }
                }
                Edit::Remove => drop(signals.remove(i)),
                Edit::Unit => signals[i].0.unit = Some("a \"b\" → c at 5 ms".into()),
                Edit::RemoveChange => drop(signals[i].1.pop()),
                Edit::Log => unreachable!("handled above"),
            }
        })
    }

    /// `w` with all ticks times five, so that there is room to move single changes.
    fn spread_out(w: &Recording) -> Recording {
        edited(w, |signals, log| {
            let ticks = signals.iter_mut().flat_map(|s| &mut s.1).map(|c| &mut c.0);
            for tick in ticks.chain(log.iter_mut().map(|l| &mut l.0)) {
                tick.0 *= 5;
            }
        })
    }

    /// Two recordings: one edited up to three times, or two that have nothing to do with each other.
    fn pair() -> impl Strategy<Value = (Recording, Recording)> {
        let edit = (prop::sample::select(&EDITS[..]), any::<Index>(), 1u64..4);
        prop_oneof![
            4 => (arbitrary::recording(), any::<bool>(), prop::collection::vec(edit, 0..4)).prop_map(|(w, spread, edits)| {
                let w = if spread { spread_out(&w) } else { w };
                let new = edits.iter().fold(w.clone(), |w, (e, pick, by)| apply(&w, *e, *pick, *by));
                (w, new)
            }),
            1 => (arbitrary::recording(), arbitrary::recording()),
        ]
    }

    /// Whether `read` is `new`, apart from differences within the tolerances of `new`.
    fn close(read: &Model, new: &Recording) -> bool {
        let exact = normalized(Model::of(new));
        let mut read = normalized(read.clone());
        for decl in new.signals().iter().filter(|d| d.tolerance > 0) {
            let path = decl.path.as_str();
            let (a, b) = (&read.signals[path].values, &exact.signals[path].values);
            let number = |values: &[(u64, String)], tick| {
                let text = values
                    .iter()
                    .rev()
                    .find(|v| v.0 <= tick)
                    .map_or("x", |v| &v.1);
                text.parse::<f64>().map_err(|_| text.to_owned())
            };
            let Kind::Real { prec } = decl.kind else {
                unreachable!("only reals have a tolerance")
            };
            let tolerance = crate::value::format_fixed(decl.tolerance, prec);
            let tolerance: f64 = tolerance.parse().unwrap();
            let same =
                (a.iter().chain(b).map(|v| v.0)).all(|t| match (number(a, t), number(b, t)) {
                    (Ok(x), Ok(y)) => (x - y).abs() <= tolerance * 1.000_001,
                    (x, y) => x == y,
                });
            if !same {
                return false;
            }
            read.signals
                .insert(path.into(), exact.signals[path].clone());
        }
        read == exact
    }

    /// Kinds of lines that have to come up in the random tests, or they prove little.
    #[test]
    fn random_pairs_cover_the_difficult_cases() {
        use proptest::strategy::ValueTree;
        use proptest::test_runner::TestRunner;

        let mut runner = TestRunner::deterministic();
        let texts: Vec<String> = (0..5000)
            .map(|_| {
                let (old, new) = pair().new_tree(&mut runner).unwrap().current();
                changes(&old, &new).to_string()
            })
            .collect();
        for part in [
            "time base: ",
            "recording end: ",
            "signal renamed: ",
            "signal gone: ",
            "new signal: ",
            ": kind ",
            ": unit ",
            " later: ",
            " earlier: ",
            "; ",
            " as before from ",
            " moved from ",
            ": no longer ",
            ": now ",
            " (#2)",
            "log entry: now ",
            "log entry: no longer ",
            "log entry from ",
            ": x → ",
        ] {
            let count = texts.iter().filter(|t| t.contains(part)).count();
            assert!(count >= 5, "{part:?} comes up only {count} times");
        }
        let empty = texts.iter().filter(|t| t.is_empty()).count();
        assert!((100..3000).contains(&empty), "{empty} without changes");
    }

    /// A batch: `fill` ticks filling, then heating and draining; `temp` can be off for one tick.
    fn batch(fill: u64, dip: Option<u64>) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
        let step = rec.enumeration("step", ["Idle", "Fill", "Heat", "Drain"]);
        let (valve, level, temp) = (rec.bool("valve"), rec.real("level", 1), rec.real("temp", 1));
        rec.unit(level, "l");
        rec.unit(temp, "°C");
        let (mut l, mut c) = (0.0, 20.0);
        for t in 0..40 {
            rec.tick(t);
            let now = match t {
                0..3 => "Idle",
                t if t < 3 + fill => "Fill",
                t if t < 13 + fill => "Heat",
                _ if l > 0.0 => "Drain",
                _ => "Idle",
            };
            rec.set(step, now);
            rec.set(valve, now == "Fill");
            rec.set(level, l);
            rec.set(temp, if dip == Some(t) { c - 3.0 } else { c });
            if now == "Heat" && t == 3 + fill {
                rec.log("heater on");
            }
            match now {
                "Fill" => l += 1.0,
                "Heat" => c += 4.0,
                "Drain" => l = f64::max(l - 2.0, 0.0),
                _ => {}
            }
        }
        rec.finish()
    }

    #[test]
    fn a_value_for_one_tick() {
        let list = changes(&batch(8, None), &batch(8, Some(15)));
        assert_eq!(list.lines(), ["temp: 36.0 → 33.0 °C at 1500 ms"]);
    }

    #[test]
    fn a_longer_step_is_told_as_a_shift() {
        let list = changes(&batch(8, None), &batch(10, None));
        assert_eq!(
            list.to_string(),
            "\
200 ms later: step from 1100 ms; valve from 1100 ms; temp from 1200 ms; log entry from 1100 ms
300 ms later: step from 2500 ms; level from 2200 ms
level: now 9.0 l at 1200 ms
level: now 10.0 l at 1300 ms
level: now 8.0 l at 2400 ms
"
        );
    }

    #[test]
    fn a_shift_can_end() {
        let record = |ticks: [u64; 4]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let n = rec.int::<u8>("n");
            for (value, tick) in (0u8..).zip(ticks) {
                rec.tick(tick);
                rec.set(n, value);
            }
            rec.finish()
        };
        let list = changes(&record([0, 5, 10, 20]), &record([0, 7, 12, 20]));
        assert_eq!(
            list.lines(),
            [
                "2 ticks later: n from tick 5",
                "n: as before from tick 20 on"
            ]
        );
        let list = changes(&record([0, 5, 10, 20]), &record([0, 5, 11, 20]));
        assert_eq!(list.lines(), ["n: 2 moved from tick 10 to tick 11"]);
    }

    /// Two things in parallel, one of them late: that is one line, and about that one only.
    #[test]
    fn parallel_signals_are_told_apart() {
        let record = |start: u64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
            let tanks = ["tank1", "tank2"].map(|t| rec.enumeration(t, ["Idle", "Fill", "Heat"]));
            for t in 0..30 {
                rec.tick(t);
                for (tank, start) in tanks.into_iter().zip([3, start]) {
                    let s = match t.checked_sub(start) {
                        Some(0..6) => "Fill",
                        Some(6..12) => "Heat",
                        _ => "Idle",
                    };
                    rec.set(tank, s);
                }
            }
            rec.finish()
        };
        let list = changes(&record(7), &record(8));
        assert_eq!(list.lines(), ["100 ms later: tank2 from 700 ms"]);
    }

    #[test]
    fn declarations_and_time() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (step, temp) = (rec.int::<u8>("step"), rec.int::<u8>("temp"));
        rec.bool("spare");
        rec.unit(temp, "°C");
        rec.set(step, 10);
        rec.set(temp, 20);
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let (step, temp) = (rec.int::<u8>("seq.step"), rec.int::<u16>("temp"));
        let fan = rec.enumeration("fan", ["half speed"]);
        rec.set(step, 10);
        rec.set(temp, 20);
        rec.tick(4);
        rec.set(fan, "half speed");
        let new = rec.finish();
        assert_eq!(
            changes(&old, &new).to_string(),
            "\
time base: tick → cycle (10ms)
recording end: tick 1 → 50 ms
signal renamed: step → seq.step
signal gone: spare
temp: kind int u8 → int u16
temp: unit °C → none
new signal: fan enum
fan: now \"half speed\" at 40 ms
"
        );
    }

    /// Thousands of changes that can't be matched must not take minutes or gigabytes.
    #[test]
    fn long_recordings() {
        let record = |by: i64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let n = rec.int::<i64>("n");
            for t in 0..20_000 {
                rec.tick(t);
                rec.set(n, i64::try_from(t).unwrap() * 3 + by);
            }
            rec.finish()
        };
        assert_eq!(changes(&record(0), &record(1)).lines().len(), 20_000);
        assert!(changes(&record(5), &record(5)).is_empty());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        /// The guarantee: the text and the old recording give the new one. Also if the recordings
        /// are too long for the best alignment.
        #[test]
        fn the_text_is_complete((old, new) in pair(), long in any::<bool>()) {
            let (old, new) = (without_tolerance(&old), without_tolerance(&new));
            let list = changes_within(&old, &new, if long { 0 } else { MAX_CELLS });
            let text = list.to_string();
            let read = Reader::read(&old, &text);
            prop_assert_eq!(normalized(read), normalized(Model::of(&new)), "\n{}", text);
            prop_assert_eq!(list.is_empty(), diff(&old, &new).is_empty(), "\n{}", text);
        }

        /// With tolerances, only differences within them are left out, and the list is still empty
        /// exactly if a test passes.
        #[test]
        fn tolerated_differences_are_left_out((old, new) in pair()) {
            let list = changes(&old, &new);
            let text = list.to_string();
            prop_assert_eq!(list.is_empty(), diff(&old, &new).is_empty(), "\n{}", text);
            let read = Reader::read(&old, &text);
            prop_assert!(close(&read, &new), "\n{}\n{:#?}", text, read);
        }
    }
}
