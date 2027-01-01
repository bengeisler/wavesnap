//! Comparing two recordings: [`diff`]. The rules are documented on [`diff`].

use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use crate::align::{Pair, align, align_many};
use crate::recording::over::{Reach, align as align_points};
use crate::recording::{LogEntry, Message, Recording, Trace};
use crate::signal::{Kind, SignalDecl, SignalId, SignalPath, Tolerance};
use crate::time::{Tick, Timebase};
use crate::value::{UNDEFINED, Value};

/// Compares an accepted recording (`old`) with a new one. [`assert_snapshot`](crate::assert_snapshot) does this for you,
/// so you only need it to draw or check something yourself.
///
/// # What counts as a difference
///
/// | Difference | Where you find it |
/// |---|---|
/// | a signal has other values | [`Change::Changed`], with the [`spans`](Change::Changed::spans) in which they differ |
/// | a signal has another type (`u8` and `u16`, or 2 and 3 decimal places) | [`Change::Changed`] with [`kind`](Change::Changed::kind) |
/// | a signal has another unit | [`Change::Changed`] with [`unit`](Change::Changed::unit) |
/// | a signal is only in one of the recordings | [`Change::Added`], [`Change::Removed`] |
/// | one recording is longer | [`Diff::end`] |
/// | a message is missing, was sent at another time, or has other values | [`Diff::messages`] |
/// | a field of a message has another type or unit | [`Diff::fields`] |
/// | a log entry is missing, comes at another time, or says something else | [`Diff::log`] |
/// | a tick has another length, or things happen in another order within a tick | [`Diff::notes`] |
/// | the recording has other points, or is [over](crate::Recorder::over) another signal | [`Diff::notes`] |
///
/// # What doesn't count
///
/// - Numbers that are within their tolerance. The tolerance of the `new` recording counts, because it comes from the test.
/// - Values that are within the [tolerance along the axis](crate::Recorder::over).
/// - The order of the signals, states that never occur, and the tolerances themselves.
/// - Everything that belongs to the [`View`](crate::View).
///
/// # In detail
///
/// If one recording is longer, values are only compared up to the end of the shorter one. If the type of a signal has
/// changed, its values are still compared as far as possible, so that 7 is the same as `u8` and as `u16`.
///
/// Recordings [over](crate::Recorder::over) a signal are compared where this signal has the same value. If one of them has more
/// points than the other, the ticks in the [`Diff`] count the points of both.
///
/// Messages are compared like the lines of two texts: wavesnap matches those with the same participants and name, so that as
/// many as possible are the same. What is left was added or removed.
///
/// # Example
///
/// ```
/// use wavesnap::{Change, Recorder, Tick, Timebase, diff};
///
/// fn record(start: u64) -> wavesnap::Recording {
///     let mut rec = Recorder::new(Timebase::ticks());
///     let on = rec.bool("pump.on");
///     for t in 0..10 {
///         rec.tick(t);
///         rec.set(on, t >= start);
///     }
///     rec.finish()
/// }
///
/// // Same recording: no differences.
/// assert!(diff(&record(3), &record(3)).is_empty());
///
/// // The pump now starts at tick 5 instead of 3: `pump.on` differs during ticks 3 and 4.
/// let d = diff(&record(3), &record(5));
/// assert_eq!(d.signals.len(), 1);
/// assert_eq!(d.signals[0].path.as_str(), "pump.on");
/// let Change::Changed { kind, spans, .. } = &d.signals[0].change else { panic!() };
/// assert_eq!(*kind, None);
/// assert_eq!(*spans, [Tick(3)..Tick(5)]);
/// ```
#[must_use]
pub fn diff(old: &Recording, new: &Recording) -> Diff {
    let (old, new) = align_points(old, new);
    let (old, new) = (&*old, &*new);
    let reach = Reach::new(old, new);
    let old_ids = ids_by_path(old);
    let new_ids = ids_by_path(new);
    let limit = old.end().min(new.end());

    // Removed signals keep their old position: each goes right after the last preceding old
    // signal that still exists (slot = that signal's new index + 1; slot 0 = before all).
    let mut removed: Vec<Vec<SignalDiff>> = vec![Vec::new(); new.signals().len() + 1];
    let mut slot = 0;
    for decl in old.signals() {
        match new_ids.get(decl.path.as_str()) {
            Some(id) => slot = id.index() + 1,
            None => removed[slot].push(SignalDiff {
                path: decl.path.clone(),
                change: Change::Removed,
            }),
        }
    }

    let mut signals = std::mem::take(&mut removed[0]);
    for new_id in new.ids() {
        let nd = new.decl(new_id);
        match old_ids.get(nd.path.as_str()) {
            None => signals.push(SignalDiff {
                path: nd.path.clone(),
                change: Change::Added,
            }),
            Some(&old_id) => {
                let od = old.decl(old_id);
                let (kind, unit) = declaration(od, nd);
                let traces = (old.trace(old_id), new.trace(new_id));
                // The tolerance of the position itself has decided already which points belong together.
                let reach = reach.as_ref().filter(|_| new.over() != Some(new_id));
                let reach = reach.map(|reach| (reach, old_id));
                let spans = spans(traces.0, od, traces.1, nd, &nd.tolerance, reach, limit);
                if kind.is_some() || unit.is_some() || !spans.is_empty() {
                    signals.push(SignalDiff {
                        path: nd.path.clone(),
                        change: Change::Changed { kind, unit, spans },
                    });
                }
            }
        }
        signals.append(&mut removed[new_id.index() + 1]);
    }

    let mut notes = Vec::new();
    if old.timebase() != new.timebase() {
        notes.push(Note::Timebase {
            old: old.timebase(),
            new: new.timebase(),
        });
    }
    let over = |w: &Recording| w.over().map(|id| w.decl(id).path.clone());
    if over(old) != over(new) {
        notes.push(Note::Over {
            old: over(old),
            new: over(new),
        });
    }
    let (removed, added) = (new.missing_points(), old.missing_points());
    if let Some(over) = over(new).filter(|_| removed + added > 0) {
        notes.push(Note::Points {
            over,
            removed,
            added,
        });
    }
    let log: Vec<LogDiff> = (log_pairs(old, new).into_iter())
        .filter_map(|pair| match pair {
            Pair::Gone(i) => Some(LogDiff::Removed(i)),
            Pair::New(j) => Some(LogDiff::Added(j)),
            Pair::Both(old_at, new_at) => {
                let moved = old.log()[old_at].tick != new.log()[new_at].tick;
                moved.then_some(LogDiff::Moved {
                    old: old_at,
                    new: new_at,
                })
            }
        })
        .collect();
    if log.is_empty() && old.log() != new.log() {
        notes.push(Note::LogOrder);
    }
    let messages = messages(old, new);
    let order =
        |w: &Recording| -> Vec<usize> { w.messages().iter().map(|m| m.log_before).collect() };
    let same_log = old.log() == new.log();
    if same_log && messages.is_empty() && order(old) != order(new) {
        notes.push(Note::EventOrder);
    }
    Diff {
        signals,
        messages,
        fields: declared(old.fields(), new.fields()),
        end: (old.end() != new.end()).then_some((old.end(), new.end())),
        log,
        notes,
    }
}

/// How the declarations of fields differ. Their values belong to the messages.
fn declared(old: &[SignalDecl], new: &[SignalDecl]) -> Vec<SignalDiff> {
    let find = |decls: &[SignalDecl], path: &SignalPath| decls.iter().position(|d| d.path == *path);
    let only = |decls: &[SignalDecl], others: &[SignalDecl], change: &Change| -> Vec<SignalDiff> {
        (decls.iter().filter(|d| find(others, &d.path).is_none()))
            .map(|d| SignalDiff {
                path: d.path.clone(),
                change: change.clone(),
            })
            .collect()
    };
    let mut fields = only(old, new, &Change::Removed);
    fields.extend(only(new, old, &Change::Added));
    for nd in new {
        let Some(od) = find(old, &nd.path).map(|i| &old[i]) else {
            continue;
        };
        let (kind, unit) = declaration(od, nd);
        if kind.is_some() || unit.is_some() {
            let spans = Vec::new();
            fields.push(SignalDiff {
                path: nd.path.clone(),
                change: Change::Changed { kind, unit, spans },
            });
        }
    }
    fields
}

/// `(old, new)` of kind and unit, where they differ.
#[allow(clippy::type_complexity, reason = "as in `Change`")]
fn declaration(
    od: &SignalDecl,
    nd: &SignalDecl,
) -> (
    Option<(Kind, Kind)>,
    Option<(Option<Box<str>>, Option<Box<str>>)>,
) {
    let kind = (!same_kind(&od.kind, &nd.kind)).then(|| (od.kind.clone(), nd.kind.clone()));
    let unit = (od.unit != nd.unit).then(|| (od.unit.clone(), nd.unit.clone()));
    (kind, unit)
}

/// The messages that differ.
fn messages(old: &Recording, new: &Recording) -> Vec<MessageDiff> {
    type Fields<'a> = Vec<(&'a SignalDecl, &'a Value)>;
    let old_fields: Vec<Fields> = (0..old.messages().len())
        .map(|i| old.message_fields(i))
        .collect();
    let new_fields: Vec<Fields> = (0..new.messages().len())
        .map(|i| new.message_fields(i))
        .collect();
    // The names of the fields that differ, and how many don't.
    let compare = |i: usize, j: usize| -> (Vec<Box<str>>, usize) {
        let (a, b) = (&old_fields[i], &new_fields[j]);
        let find =
            |fields: &Fields, path: &SignalPath| fields.iter().position(|(d, _)| d.path == *path);
        let mut differ = Vec::new();
        let mut equal = 0;
        for (nd, value) in b {
            let same = find(a, &nd.path)
                .is_some_and(|k| same_value(a[k].1, a[k].0, value, nd, field_tolerance(nd, j)));
            if same {
                equal += 1;
            } else {
                differ.push(field_name(nd).into());
            }
        }
        let gone = a.iter().filter(|(od, _)| find(b, &od.path).is_none());
        differ.extend(gone.map(|(od, _)| field_name(od).into()));
        (differ, equal)
    };
    let who = |m: &Message| (m.from.clone(), m.to.clone(), m.name.clone());
    let (a, b) = (old.messages(), new.messages());
    // What is equal at the start needs no matching.
    let same = |i: usize, j: usize| {
        a[i].tick == b[j].tick && who(&a[i]) == who(&b[j]) && compare(i, j).0.is_empty()
    };
    let start = (0..a.len().min(b.len()))
        .take_while(|&i| same(i, i))
        .count();
    // Of very many, those that are the same at the same time.
    let anchors = || {
        let (mut i, mut j) = (start, start);
        let mut anchors = Vec::new();
        while i < a.len() && j < b.len() {
            let tick = b[j].tick;
            // Others can come first at the same time.
            let found = (j..b.len())
                .take_while(|&j| a[i].tick == tick && b[j].tick == tick)
                .find(|&j| same(i, j));
            if let Some(j) = found {
                anchors.push((i - start, j - start));
            }
            match found {
                Some(found) => (i, j) = (i + 1, found + 1),
                None if a[i].tick <= tick => i += 1,
                None => j += 1,
            }
        }
        anchors
    };
    let pairs = align_many(a.len() - start, b.len() - start, anchors, |i, j| {
        let (i, j) = (i + start, j + start);
        let matches = a[i].from == b[j].from && a[i].to == b[j].to && a[i].name == b[j].name;
        // What a message says counts more than when it was sent.
        matches.then(|| 2 * compare(i, j).1 + usize::from(a[i].tick == b[j].tick))
    });
    pairs
        .into_iter()
        .filter_map(|pair| match pair {
            Pair::Gone(i) => Some(MessageDiff::Removed(i + start)),
            Pair::New(j) => Some(MessageDiff::Added(j + start)),
            Pair::Both(i, j) => {
                let (old, new) = (i + start, j + start);
                let fields = compare(old, new).0;
                (!fields.is_empty() || a[old].tick != b[new].tick).then_some(MessageDiff::Changed {
                    old,
                    new,
                    fields,
                })
            }
        })
        .collect()
}

/// How far the field `decl` of the message at position `index` may differ.
pub(crate) fn field_tolerance(decl: &SignalDecl, index: usize) -> i64 {
    decl.tolerance.at(Tick(index as u64))
}

/// Where the values of a number differ at all, even if the tolerance allows it.
pub(crate) fn deviations(
    old: (&Recording, SignalId),
    new: (&Recording, SignalId),
) -> Vec<Range<Tick>> {
    let limit = old.0.end().min(new.0.end());
    let (od, nd) = (old.0.decl(old.1), new.0.decl(new.1));
    let traces = (old.0.trace(old.1), new.0.trace(new.1));
    spans(
        traces.0,
        od,
        traces.1,
        nd,
        &Tolerance::default(),
        None,
        limit,
    )
}

/// `position` of the field `open.position`.
pub(crate) fn field_name(decl: &SignalDecl) -> &str {
    let path = decl.path.as_str();
    path.split_once('.').map_or(path, |(_, name)| name)
}

/// Which log entries of two recordings belong together, in the order of their ticks: first those that are the
/// same, then of what is left, those with the same text in their order.
pub(crate) fn log_pairs(old: &Recording, new: &Recording) -> Vec<Pair> {
    let (a, b) = (old.log(), new.log());
    // Few are left, however long the logs are.
    let mut free: HashMap<&LogEntry, VecDeque<usize>> = HashMap::new();
    for (j, entry) in b.iter().enumerate() {
        free.entry(entry).or_default().push_back(j);
    }
    let mut pairs = Vec::new();
    let mut gone = Vec::new();
    for (i, entry) in a.iter().enumerate() {
        match free.get_mut(entry).and_then(VecDeque::pop_front) {
            Some(j) => pairs.push(Pair::Both(i, j)),
            None => gone.push(i),
        }
    }
    let mut added: Vec<usize> = free.into_values().flatten().collect();
    added.sort_unstable();
    let moved = align(gone.len(), added.len(), |i, j| {
        (a[gone[i]].text == b[added[j]].text).then_some(0)
    });
    pairs.extend(moved.into_iter().map(|pair| match pair {
        Pair::Both(i, j) => Pair::Both(gone[i], added[j]),
        Pair::Gone(i) => Pair::Gone(gone[i]),
        Pair::New(j) => Pair::New(added[j]),
    }));
    // What is gone comes first within a tick.
    pairs.sort_by_key(|pair| match *pair {
        Pair::Gone(i) => (a[i].tick, 0, i),
        Pair::Both(_, j) | Pair::New(j) => (b[j].tick, 1, j),
    });
    pairs
}

/// The differences between two recordings, see [`diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diff {
    /// The signals that differ, in the order of the new recording.
    pub signals: Vec<SignalDiff>,
    /// The messages that differ.
    pub messages: Vec<MessageDiff>,
    /// The fields of messages that have another type or unit, or that are only in one of the recordings.
    pub fields: Vec<SignalDiff>,
    /// The ends of the accepted and the new recording, if they differ.
    pub end: Option<(Tick, Tick)>,
    /// Log entries that differ, in the order of their ticks. If they only changed their order within a tick, that is a
    /// [`Note::LogOrder`].
    pub log: Vec<LogDiff>,
    /// Other differences.
    pub notes: Vec<Note>,
}

impl Diff {
    /// Whether there are no differences, so that the test passes.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase, diff};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let level = rec.real("tank.level", 2);
    /// rec.tolerance(level, 0.05);
    /// rec.set(level, 1.00);
    /// let old = rec.finish();
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let level = rec.real("tank.level", 2);
    /// rec.tolerance(level, 0.05);
    /// rec.set(level, 1.04); // within tolerance
    /// let new = rec.finish();
    ///
    /// assert!(diff(&old, &new).is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.signals.is_empty()
            && self.messages.is_empty()
            && self.fields.is_empty()
            && self.end.is_none()
            && self.log.is_empty()
            && self.notes.is_empty()
    }
}

/// How one signal differs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SignalDiff {
    /// The signal's path, in both recordings.
    pub path: SignalPath,
    /// What changed.
    pub change: Change,
}

/// What changed about a signal.
///
/// ```
/// use wavesnap::{Change, Kind, Recorder, Timebase, diff};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let level = rec.int::<u8>("level");
/// rec.set(level, 7);
/// let old = rec.finish();
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let level = rec.int::<u16>("level"); // wider, same value
/// rec.set(level, 7);
/// rec.bool("on");
/// let new = rec.finish();
///
/// let d = diff(&old, &new);
/// let [level, on] = d.signals.as_slice() else { panic!() };
/// let Change::Changed { kind, spans, .. } = &level.change else { panic!() };
/// let u = |bits| Kind::Int { signed: false, bits };
/// assert_eq!(*kind, Some((u(8), u(16))));
/// assert!(spans.is_empty());
/// assert_eq!((on.path.as_str(), &on.change), ("on", &Change::Added));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Change {
    /// The signal is only in the new recording.
    Added,
    /// The signal is only in the accepted recording.
    Removed,
    /// The signal is in both, with another type, unit or other values.
    #[non_exhaustive]
    Changed {
        /// The accepted and the new type, if they differ.
        kind: Option<(Kind, Kind)>,
        /// The accepted and the new unit, if they differ.
        #[allow(clippy::type_complexity, reason = "a pair of optional texts")]
        unit: Option<(Option<Box<str>>, Option<Box<str>>)>,
        /// When the values differ.
        spans: Vec<Range<Tick>>,
    },
}

/// How one message differs. Positions are those in [`Recording::messages`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageDiff {
    /// Only in the old recording, at this position.
    Removed(usize),
    /// Only in the new recording, at this position.
    Added(usize),
    /// In both, at another tick or with other fields.
    #[non_exhaustive]
    Changed {
        /// The position in the old recording.
        old: usize,
        /// The position in the new recording.
        new: usize,
        /// The fields whose values differ, or that only one of them has.
        fields: Vec<Box<str>>,
    },
}

/// How one log entry differs. Positions are those in [`Recording::log`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogDiff {
    /// Only in the old recording, at this position.
    Removed(usize),
    /// Only in the new recording, at this position.
    Added(usize),
    /// In both, at another tick.
    #[non_exhaustive]
    Moved {
        /// The position in the old recording.
        old: usize,
        /// The position in the new recording.
        new: usize,
    },
}

/// A difference that isn't one of a signal, a message or a log entry.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Note {
    /// The timebase changed.
    #[non_exhaustive]
    Timebase {
        /// Before.
        old: Timebase,
        /// After.
        new: Timebase,
    },
    /// They were recorded [over](crate::Recorder::over) something else. `None` stands for the time.
    #[non_exhaustive]
    Over {
        /// Before.
        old: Option<SignalPath>,
        /// After.
        new: Option<SignalPath>,
    },
    /// Recorded [over](crate::Recorder::over) the same signal, but not at the same points. Points after the end of a
    /// recording aren't among them, see [`Diff::end`].
    #[non_exhaustive]
    Points {
        /// The signal.
        over: SignalPath,
        /// How many points only the old recording has.
        removed: usize,
        /// How many points only the new recording has.
        added: usize,
    },
    /// The same log entries, in another order within a tick.
    LogOrder,
    /// The same messages and log entries, but with another order between them within a tick.
    EventOrder,
}

fn ids_by_path(w: &Recording) -> HashMap<&str, SignalId> {
    w.ids().map(|id| (w.decl(id).path.as_str(), id)).collect()
}

/// Kinds are the same if equal, ignoring enum label lists.
fn same_kind(old: &Kind, new: &Kind) -> bool {
    matches!((old, new), (Kind::Enum { .. }, Kind::Enum { .. })) || old == new
}

/// Merges the change points of both traces and of the tolerance, and collects the stretches before `limit`
/// where the values differ by more. Between two consecutive change points all three are constant, so one
/// comparison per stretch suffices. With a tolerance along the axis, its points are change points as well.
fn spans(
    old: &Trace,
    od: &SignalDecl,
    new: &Trace,
    nd: &SignalDecl,
    tolerance: &Tolerance,
    reach: Option<(&Reach, SignalId)>,
    limit: Tick,
) -> Vec<Range<Tick>> {
    let (old_changes, new_changes) = (old.changes(), new.changes());
    let (mut oi, mut ni, mut ti) = (0, 0, 0);
    let mut allowed = 0;
    let (mut old_value, mut new_value) = (&UNDEFINED, &UNDEFINED);
    let mut out: Vec<Range<Tick>> = Vec::new();
    let mut t = Tick(0);
    while t < limit {
        while let Some((_, v)) = old_changes.get(oi).filter(|(tick, _)| *tick <= t) {
            old_value = v;
            oi += 1;
        }
        while let Some((_, v)) = new_changes.get(ni).filter(|(tick, _)| *tick <= t) {
            new_value = v;
            ni += 1;
        }
        while let Some((_, units)) = tolerance.changes().get(ti).filter(|(tick, _)| *tick <= t) {
            allowed = *units;
            ti += 1;
        }
        let changes = [old_changes.get(oi), new_changes.get(ni)];
        let next = (changes.into_iter().flatten().map(|(tick, _)| *tick))
            .chain(tolerance.changes().get(ti).map(|(tick, _)| *tick))
            .chain(reach.and_then(|(reach, _)| reach.next_change(t)))
            .min()
            .map_or(limit, |n| n.min(limit));
        let is_same = same_value(old_value, od, new_value, nd, allowed)
            || reach.is_some_and(|(reach, id)| {
                is_within_reach(reach, id, od, (t, new_value), nd, allowed)
            });
        if !is_same {
            match out.last_mut() {
                Some(span) if span.end == t => span.end = next,
                _ => out.push(t..next),
            }
        }
        t = next;
    }
    out
}

/// Whether the accepted signal `id` has such a value within the tolerance of the position.
fn is_within_reach(
    reach: &Reach,
    id: SignalId,
    od: &SignalDecl,
    (tick, value): (Tick, &Value),
    nd: &SignalDecl,
    tolerance: i64,
) -> bool {
    let (Value::Real(x), Kind::Real { prec: pa }, Kind::Real { prec: pb }) =
        (value, &od.kind, &nd.kind)
    else {
        return reach.any(id, tick, |old| same_value(old, od, value, nd, tolerance));
    };
    let p = *pa.max(pb);
    let scale = |units: i128, from: u8| units * 10_i128.pow(u32::from(p - from));
    let (x, tolerance) = (scale((*x).into(), *pb), scale(tolerance.into(), *pb));
    (reach.extent(id, tick)).is_some_and(|[low, high]| {
        scale(low, *pa) - tolerance <= x && x <= scale(high, *pa) + tolerance
    })
}

/// Value equality as described on [`diff`], with a tolerance in units of `nd`.
pub(crate) fn same_value(
    old: &Value,
    od: &SignalDecl,
    new: &Value,
    nd: &SignalDecl,
    tolerance: i64,
) -> bool {
    match (old, new) {
        (Value::Undefined, Value::Undefined) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Int(a), Value::Int(b)) => a.abs_diff(*b) <= u128::from(tolerance.unsigned_abs()),
        (Value::Text(a), Value::Text(b)) => a == b,
        (Value::Enum(a), Value::Enum(b)) => label(od, *a) == label(nd, *b),
        (Value::Real(a), Value::Real(b)) => {
            let (Kind::Real { prec: pa }, Kind::Real { prec: pb }) = (&od.kind, &nd.kind) else {
                unreachable!("recording invariant: real values only on real signals")
            };
            reals_close(*a, *pa, *b, *pb, tolerance)
        }
        _ => false,
    }
}

fn label(decl: &SignalDecl, index: u32) -> &str {
    let Kind::Enum { variants } = &decl.kind else {
        unreachable!("recording invariant: enum values only on enum signals")
    };
    &variants[index as usize]
}

/// `|a − b| ≤ tolerance`, exact: `a` at precision `pa`, `b` and `tolerance` at `pb`. Both are
/// scaled to the finer precision in `i128` (`i64::MAX × 10⁹` fits).
fn reals_close(a: i64, pa: u8, b: i64, pb: u8, tolerance: i64) -> bool {
    let p = pa.max(pb);
    let scale = |v: i64, from: u8| i128::from(v) * 10i128.pow(u32::from(p - from));
    (scale(a, pa) - scale(b, pb)).abs() <= scale(tolerance, pb)
}

#[cfg(test)]
pub(crate) mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Recorder;
    use crate::format::Snapshot;
    use crate::recording::arbitrary;

    #[test]
    fn reals_across_precisions() {
        assert!(reals_close(150, 2, 15, 1, 0)); // 1.50 = 1.5
        assert!(!reals_close(151, 2, 15, 1, 0));
        assert!(reals_close(151, 2, 15, 1, 1)); // tolerance 0.1 at prec 1
        assert!(reals_close(i64::MIN, 0, i64::MIN, 0, 0));
        assert!(!reals_close(i64::MAX, 0, i64::MIN, 9, i64::MAX));
    }

    #[test]
    fn removed_signals_keep_their_position() {
        let mut rec = Recorder::new(Timebase::ticks());
        for path in ["a", "b", "c", "d"] {
            rec.bool(path);
        }
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("x");
        rec.bool("c");
        let new = rec.finish();
        let d = diff(&old, &new);
        let order: Vec<_> = d
            .signals
            .iter()
            .map(|s| (s.path.as_str(), s.change.clone()))
            .collect();
        assert_eq!(
            order,
            [
                ("a", Change::Removed),
                ("b", Change::Removed),
                ("x", Change::Added),
                ("d", Change::Removed), // after `c`, its old predecessor (unchanged, not listed)
            ]
        );
    }

    #[test]
    fn the_timebase_differs_and_the_order_of_signals_does_not() {
        let record = |timebase, paths: [&str; 2]| {
            let mut rec = Recorder::new(timebase);
            for path in paths {
                rec.bool(path);
            }
            rec.finish()
        };
        let cycles = |ms| Timebase::cycles(std::time::Duration::from_millis(ms));
        let old = record(cycles(1), ["a", "b"]);
        assert!(diff(&old, &record(cycles(1), ["b", "a"])).is_empty());
        let d = diff(&old, &record(cycles(2), ["b", "a"]));
        assert_eq!(d.signals, []);
        assert!(matches!(d.notes.as_slice(), [Note::Timebase { .. }]));
    }

    #[test]
    fn units_differ_even_with_the_same_numbers() {
        let record = |unit: Option<&str>| {
            let mut rec = Recorder::new(Timebase::ticks());
            let t = rec.int::<u8>("t");
            if let Some(unit) = unit {
                rec.unit(t, unit);
            }
            rec.set(t, 2);
            rec.finish()
        };
        let d = diff(&record(Some("s")), &record(Some("ms")));
        let Change::Changed { kind, unit, spans } = &d.signals[0].change else {
            panic!("{d:?}")
        };
        assert_eq!((kind, spans.as_slice()), (&None, &[][..]));
        assert_eq!(*unit, Some((Some("s".into()), Some("ms".into()))));
        assert!(!diff(&record(None), &record(Some("s"))).is_empty());
        assert!(diff(&record(Some("s")), &record(Some("s"))).is_empty());
    }

    #[test]
    fn kind_change_across_categories_differs_except_undefined() {
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.bool("s");
        rec.tick(2);
        rec.set(s, true);
        rec.tick(5);
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.text("s");
        rec.tick(2);
        rec.set(s, "1");
        rec.tick(5);
        let new = rec.finish();
        let d = diff(&old, &new);
        let Change::Changed { kind, spans, .. } = &d.signals[0].change else {
            panic!("{d:?}")
        };
        assert_eq!(*kind, Some((Kind::Bool, Kind::Text)));
        assert_eq!(*spans, [Tick(2)..Tick(6)]);
    }

    #[test]
    fn enums_compare_by_label() {
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.enumeration("s", ["Idle", "Run"]);
        rec.set(s, "Run");
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.enumeration("s", ["Run", "Fault", "Idle"]);
        rec.set(s, "Run");
        let new = rec.finish();
        assert!(diff(&old, &new).is_empty());
    }

    #[test]
    fn different_end() {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        rec.set(on, true);
        rec.tick(9);
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        rec.set(on, true);
        rec.tick(4);
        rec.set(on, false);
        let new = rec.finish();
        let d = diff(&old, &new);
        assert_eq!(d.end, Some((Tick(10), Tick(5))));
        let Change::Changed { spans, .. } = &d.signals[0].change else {
            panic!("{d:?}")
        };
        assert_eq!(*spans, [Tick(4)..Tick(5)]); // compared up to the shorter end only
    }

    /// The data of a snapshot file: the timebase, and everything from the declarations to the end.
    fn data(w: &Recording) -> String {
        let text = Snapshot::new(w.clone()).to_string();
        let (header, body) = text[4..].split_once("---\n").unwrap();
        let (body, _) = body.split_once("\nend ").unwrap();
        let timebase: Vec<&str> = header
            .lines()
            .filter(|l| l.starts_with("time-unit:") || l.starts_with("period:"))
            .collect();
        format!("{}\n{body}\nend {}", timebase.join("\n"), w.end())
    }

    fn without_tolerance(w: &Recording) -> Recording {
        let mut signals = w.signals().to_vec();
        for s in &mut signals {
            s.tolerance = Tolerance::default();
        }
        let events = arbitrary::events(w).without_tolerance();
        arbitrary::build(
            w.timebase(),
            signals,
            &arbitrary::traces(w),
            &events,
            w.end(),
        )
    }

    /// Value at `t` by brute force, for the reference implementation.
    fn values_differ(old: &Recording, new: &Recording, path: &str, t: Tick) -> bool {
        let (o, n) = (old.lookup(path).unwrap(), new.lookup(path).unwrap());
        !same_value(
            old.value_at(o, t),
            old.decl(o),
            new.value_at(n, t),
            new.decl(n),
            new.decl(n).tolerance.at(t),
        )
    }

    /// One change that leaves the values alone.
    #[derive(Debug, Clone, Copy)]
    enum Tweak {
        /// Ints one bit wider (`u127` → `i128`), reals one decimal finer with values rescaled:
        /// a kind change with equal values.
        Widen,
        Unit,
        Timebase,
        LaterEnd,
        ReverseOrder,
    }

    /// `w` with `tweak` applied to every signal it fits; `None` if nothing changed.
    fn tweaked(w: &Recording, tweak: Tweak) -> Option<Recording> {
        let mut signals = w.signals().to_vec();
        let mut traces = arbitrary::traces(w);
        let (mut timebase, mut end) = (w.timebase(), w.end());
        let mut events = arbitrary::events(w);
        match tweak {
            Tweak::Widen => {
                for (decl, trace) in signals.iter_mut().zip(&mut traces) {
                    match &mut decl.kind {
                        Kind::Int { signed, bits } => {
                            (*signed, *bits) = if *bits == 127 {
                                (true, 128)
                            } else {
                                (*signed, *bits + 1)
                            };
                        }
                        Kind::Real { prec } => {
                            *prec += 1;
                            for (_, v) in trace.iter_mut() {
                                if let Value::Real(r) = v {
                                    *r = r.checked_mul(10)?;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Tweak::Unit => {
                for decl in signals.iter_mut().chain(&mut events.fields) {
                    decl.unit = if decl.unit.is_some() {
                        None
                    } else {
                        Some("kPa".into())
                    };
                }
            }
            Tweak::Timebase => {
                timebase = if timebase == Timebase::ticks() {
                    Timebase::cycles(std::time::Duration::from_millis(10))
                } else {
                    Timebase::ticks()
                };
            }
            Tweak::LaterEnd => end = Tick(end.0 + 1),
            Tweak::ReverseOrder => {
                signals.reverse();
                events.fields.reverse();
                traces.reverse();
            }
        }
        let tweaked = arbitrary::build(timebase, signals, &traces, &events, end);
        (tweaked != *w).then_some(tweaked)
    }

    /// A pair of recordings that are often similar: the second is the first, the first with one
    /// value replaced, the first with one [`Tweak`], or an unrelated recording.
    pub(crate) fn pair() -> impl Strategy<Value = (Recording, Recording)> {
        let tweak = prop_oneof![
            Just(Tweak::Widen),
            Just(Tweak::Unit),
            Just(Tweak::Timebase),
            Just(Tweak::LaterEnd),
            Just(Tweak::ReverseOrder),
        ];
        prop_oneof![
            arbitrary::recording().prop_map(|w| (w.clone(), w)),
            (arbitrary::recording(), tweak).prop_filter_map("tweak changed nothing", |(w, t)| {
                tweaked(&w, t).map(|t| (w, t))
            }),
            arbitrary::recording_with_one_change()
                .prop_map(|(w, id, i, v)| { (w.clone(), arbitrary::replace_value(&w, id, i, v)) }),
            arbitrary::recording_with_one_event_changed(),
            (arbitrary::recording(), arbitrary::recording()),
        ]
    }

    /// A recording of 10 ticks with `entries` logged.
    fn logged(entries: &[(u64, &str)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        for (tick, text) in entries {
            rec.tick(*tick);
            rec.log(text);
        }
        rec.tick(9);
        rec.finish()
    }

    #[test]
    fn log_entries_differ_by_tick_text_and_count() {
        let old = logged(&[(1, "a"), (2, "b"), (2, "b"), (3, "c")]);
        assert!(diff(&old, &old).is_empty());
        let new = logged(&[(1, "a"), (2, "b"), (4, "c"), (5, "d")]);
        let d = diff(&old, &new);
        let moved = LogDiff::Moved { old: 3, new: 2 };
        assert_eq!(d.log, [LogDiff::Removed(2), moved, LogDiff::Added(3)]);
        assert!(d.signals.is_empty() && d.notes.is_empty() && !d.is_empty());
    }

    /// Comparing logs must not take quadratic time: with 200,000 entries this would run for
    /// minutes.
    #[test]
    fn long_logs() {
        let entries: Vec<(u64, String)> = (0..200_000).map(|t| (t, format!("entry {t}"))).collect();
        let log = |entries: &[(u64, String)]| {
            let mut rec = Recorder::new(Timebase::ticks());
            for (tick, text) in entries {
                rec.tick(*tick);
                rec.log(text);
            }
            rec.tick(200_000);
            rec.finish()
        };
        let d = diff(&log(&entries), &log(&entries[1..]));
        assert_eq!(d.log.len(), 1);
    }

    /// Values are constant, so only the tolerance decides where they differ.
    #[test]
    fn each_tick_has_its_own_tolerance() {
        let record = |value: f64, sections: &[(u64, f64)]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let p = rec.real("p", 2);
            rec.set(p, value);
            for (t, tolerance) in sections {
                rec.tick(*t);
                rec.tolerance(p, *tolerance);
            }
            rec.tick(9);
            rec.finish()
        };
        let old = record(1.0, &[]);
        let new = record(1.1, &[(0, 0.05), (2, 0.1), (4, 0.09), (6, 0.2)]);
        let d = diff(&old, &new);
        let [signal] = d.signals.as_slice() else {
            panic!("{d:?}")
        };
        let Change::Changed { spans, .. } = &signal.change else {
            panic!("{d:?}")
        };
        assert_eq!(*spans, [Tick(0)..Tick(2), Tick(4)..Tick(6)]);
        // The accepted one has none.
        assert_eq!(diff(&new, &old).signals.len(), 1);
        let id = SignalId::from_index(0);
        assert_eq!(deviations((&old, id), (&new, id)), [Tick(0)..Tick(10)]);
        assert_eq!(deviations((&old, id), (&old, id)), []);
    }

    /// The tolerance of a field is that of the message.
    #[test]
    fn each_message_has_its_own_tolerance() {
        let record = |position: u8| {
            let mut rec = Recorder::new(Timebase::ticks());
            for tolerance in [5, 1] {
                rec.message_with("a", "b", "open", &position, |s, p| {
                    s.field("position", *p).tolerance(tolerance);
                });
            }
            rec.finish()
        };
        let d = diff(&record(80), &record(82));
        let [MessageDiff::Changed { new: 1, fields, .. }] = d.messages.as_slice() else {
            panic!("{d:?}")
        };
        assert_eq!(**fields, ["position".into()]);
    }

    #[test]
    fn ints_within_the_tolerance_are_equal() {
        let raw = |value: i128, tolerance: i32| {
            let mut rec = Recorder::new(Timebase::ticks());
            let raw = rec.int::<i128>("raw");
            rec.tolerance(raw, tolerance);
            rec.set(raw, value);
            rec.finish()
        };
        let equal = |old, new, tolerance| diff(&raw(old, 0), &raw(new, tolerance)).is_empty();
        assert!(equal(1000, 1050, 50) && equal(1000, 950, 50) && equal(-20, 30, 50));
        assert!(!equal(1000, 1051, 50) && !equal(1000, 949, 50));
        assert!(!equal(1000, 1001, 0));
        assert!(!equal(i128::MIN, i128::MAX, 50), "the distance fits");
        // The tolerance of the old recording doesn't count.
        assert!(!diff(&raw(1000, 50), &raw(1001, 0)).is_empty());
    }

    /// `open` with a position at each of these ticks, answered by `ack`.
    fn opened(positions: &[(u64, u8)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        for (tick, position) in positions {
            rec.tick(*tick);
            rec.message_with("plc", "valve", "open", position, |s, p| {
                s.field("position", *p).tolerance(2);
            });
            rec.message("valve", "plc", "ack");
        }
        rec.tick(9);
        rec.finish()
    }

    #[test]
    fn messages_are_matched_in_their_order() {
        use MessageDiff::{Added, Removed};
        let old = opened(&[(1, 80), (3, 50), (5, 20)]);
        assert!(diff(&old, &old).is_empty());
        assert!(diff(&old, &opened(&[(1, 82), (3, 50), (5, 20)])).is_empty());
        let messages = |new: &Recording| diff(&old, new).messages;
        let changed = |old, new, fields: &[&str]| MessageDiff::Changed {
            old,
            new,
            fields: fields.iter().map(|f| (*f).into()).collect(),
        };
        assert_eq!(
            messages(&opened(&[(1, 83), (3, 50), (5, 20)])),
            [changed(0, 0, &["position"])]
        );
        // Later, but otherwise the same.
        assert_eq!(
            messages(&opened(&[(1, 80), (3, 50), (6, 20)])),
            [changed(4, 4, &[]), changed(5, 5, &[])]
        );
        assert_eq!(
            messages(&opened(&[(1, 80), (5, 20)])),
            [Removed(2), Removed(3)]
        );
        assert_eq!(
            messages(&opened(&[(1, 80), (3, 50), (4, 7), (5, 20)])),
            [Added(4), Added(5)]
        );
    }

    /// However many follow, only the one that is missing differs.
    #[test]
    fn one_of_very_many_messages_is_missing() {
        let polled = |lost: &[u64]| {
            let mut rec = Recorder::new(Timebase::ticks());
            for t in 0..5000 {
                rec.tick(t);
                if !lost.contains(&t) {
                    rec.message("a", "b", "ask");
                    rec.message("b", "a", "answer");
                }
            }
            rec.finish()
        };
        let d = diff(&polled(&[]), &polled(&[100, 4000]));
        let removed = [200, 201, 8000, 8001].map(MessageDiff::Removed);
        assert_eq!(d.messages, removed);
        let d = diff(&polled(&[100]), &polled(&[4000]));
        let expected = [
            MessageDiff::Added(200),
            MessageDiff::Added(201),
            MessageDiff::Removed(7998),
            MessageDiff::Removed(7999),
        ];
        assert_eq!(d.messages, expected);
    }

    /// Of several messages with the same name, those with equal fields belong together, or else those
    /// at the same tick.
    #[test]
    fn messages_with_equal_content_belong_together() {
        let opens = |positions: &[(u64, u8)]| {
            let mut rec = Recorder::new(Timebase::ticks());
            for (tick, position) in positions {
                rec.tick(*tick);
                rec.message_with("plc", "valve", "open", position, |s, p| {
                    s.field("position", *p);
                    s.field("mode", 1_u8);
                });
            }
            rec.tick(9);
            rec.finish()
        };
        let messages = |old, new| diff(&opens(old), &opens(new)).messages;
        let moved = |old, new| MessageDiff::Changed {
            old,
            new,
            fields: Vec::new(),
        };
        assert_eq!(
            messages(&[(1, 80), (3, 50)], &[(2, 50)]),
            [MessageDiff::Removed(0), moved(1, 0)]
        );
        assert_eq!(
            messages(&[(1, 80), (3, 80)], &[(3, 80)]),
            [MessageDiff::Removed(0)]
        );
        // The first one is only late.
        assert_eq!(messages(&[(1, 80)], &[(2, 80)]), [moved(0, 0)]);
    }

    #[test]
    fn declarations_of_fields_are_compared() {
        let record = |unit: Option<&'static str>, wide: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.message_with("a", "b", "m", &(), |s, ()| {
                if wide {
                    s.field("x", 1_u16);
                } else if let Some(unit) = unit {
                    s.field("x", 1_u8).unit(unit);
                } else {
                    s.field("x", 1_u8);
                }
            });
            rec.finish()
        };
        let old = record(None, false);
        for new in [record(Some("%"), false), record(None, true)] {
            let d = diff(&old, &new);
            assert!(d.messages.is_empty() && !d.is_empty());
            assert_eq!(d.fields.len(), 1);
            assert_eq!(d.fields[0].path.as_str(), "m.x");
        }
    }

    #[test]
    fn the_order_of_messages_and_log_entries_counts() {
        let record = |log_first: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            if log_first {
                rec.log("x");
            }
            rec.message("a", "b", "m");
            if !log_first {
                rec.log("x");
            }
            rec.finish()
        };
        let d = diff(&record(true), &record(false));
        assert_eq!(d.notes, [Note::EventOrder]);
        assert!(d.messages.is_empty() && d.log.is_empty());
    }

    #[test]
    fn reordered_log_entries_are_a_note() {
        let d = diff(
            &logged(&[(1, "a"), (1, "b")]),
            &logged(&[(1, "b"), (1, "a")]),
        );
        assert_eq!(d.log, []);
        assert_eq!(d.notes, [Note::LogOrder]);
        assert!(!d.is_empty());
        let removed = diff(&logged(&[(1, "a")]), &logged(&[]));
        assert!(
            matches!(removed.log.as_slice(), [LogDiff::Removed(_)]),
            "{:?}",
            removed.log
        );
        assert!(!removed.is_empty());
        assert_eq!(removed.notes, [], "removed, not reordered");
    }

    proptest! {
        #[test]
        fn identical_recordings_have_no_diff(w in arbitrary::recording()) {
            prop_assert!(diff(&w, &w).is_empty());
        }

        /// Swapping old and new swaps added/removed and keeps the spans (with equal tolerances).
        #[test]
        fn symmetric((a, b) in pair()) {
            let (a, b) = (without_tolerance(&a), without_tolerance(&b));
            let ab = diff(&a, &b);
            let ba = diff(&b, &a);
            let flip = |c: &Change| match c {
                Change::Added => Change::Removed,
                Change::Removed => Change::Added,
                Change::Changed { kind, unit, spans } => Change::Changed {
                    kind: kind.clone().map(|(o, n)| (n, o)),
                    unit: unit.clone().map(|(o, n)| (n, o)),
                    spans: spans.clone(),
                },
            };
            let mut forward: Vec<_> = ab.signals.iter().map(|s| (s.path.clone(), flip(&s.change))).collect();
            let mut backward: Vec<_> = ba.signals.iter().map(|s| (s.path.clone(), s.change.clone())).collect();
            forward.sort_by(|x, y| x.0.cmp(&y.0));
            backward.sort_by(|x, y| x.0.cmp(&y.0));
            prop_assert_eq!(forward, backward);
            prop_assert_eq!(ab.end.map(|(o, n)| (n, o)), ba.end);
        }

        /// Spans agree with comparing values tick by tick. Values only change at change points,
        /// so checking the ticks around every change point and every span edge (and the first
        /// and last tick) is as good as checking every tick, also for ticks around 10¹².
        #[test]
        fn spans_match_brute_force((a, b) in pair()) {
            let limit = a.end().min(b.end());
            let d = diff(&a, &b);
            for decl in b.signals() {
                let path = decl.path.as_str();
                let Some(old_id) = a.lookup(path) else {
                    continue;
                };
                let new_id = b.lookup(path).unwrap();
                let spans = d.signals.iter().find(|s| s.path.as_str() == path).map_or(&[][..], |s| match &s.change {
                    Change::Changed { spans, .. } => spans.as_slice(),
                    _ => &[],
                });
                let edges = a.trace(old_id).changes().iter().chain(b.trace(new_id).changes()).map(|(t, _)| *t)
                    .chain(spans.iter().flat_map(|s| [s.start, s.end]))
                    .chain([Tick(0), limit]);
                let mut probes: Vec<Tick> = edges
                    .flat_map(|t| [t.0.saturating_sub(1), t.0])
                    .filter(|&t| t < limit.0)
                    .map(Tick)
                    .collect();
                probes.sort();
                probes.dedup();
                for t in probes {
                    let in_span = spans.iter().any(|s| s.contains(&t));
                    prop_assert_eq!(in_span, values_differ(&a, &b, path, t), "{} at {}", path, t);
                }
                prop_assert!(spans.iter().all(|s| s.start < s.end && s.end <= limit), "{:?}", spans);
                for pair in spans.windows(2) {
                    prop_assert!(pair[0].end < pair[1].start, "spans touch: {:?}", spans);
                }
            }
        }

        /// The fail rule: without tolerances, a diff is empty exactly when the data in the files is
        /// the same.
        #[test]
        fn empty_iff_file_unchanged((a, b) in pair()) {
            let (a, b) = (without_tolerance(&a), without_tolerance(&b));
            prop_assert_eq!(diff(&a, &b).is_empty(), data(&a) == data(&b));
        }
    }
}
