//! The result of comparing two recordings with [`diff`](crate::diff()).
//!
//! Two words say on which side something is: what is [missing](Change::Missing) is only in the expected recording, and what is
//! [extra](Change::Extra) is only in the actual one.

use std::collections::{HashMap, VecDeque};
use std::iter;
use std::ops::Range;

use crate::align::{Pair, align, align_many};
use crate::recording::over::{Reach, align as align_points};
use crate::recording::{LogEntry, Message, Recording, Trace};
use crate::register::bits;
use crate::signal::{Deviation, Kind, SignalDecl, SignalId, SignalPath, Tolerance};
use crate::time::{Tick, Timebase};
use crate::value::{UNDEFINED, Value};

/// Compares a recording (`actual`) with the one that it should be like (`expected`). In a snapshot test, this is the accepted
/// one, and the other one is new. [`assert_snapshot`](crate::assert_snapshot) does this for you,
/// so you only need it to draw or check something yourself.
///
/// # What counts as a difference
///
/// | Difference | Where you find it |
/// |---|---|
/// | a signal has other values | [`Change::Changed`], with the [`spans`](Change::Changed::spans) in which they differ |
/// | a signal has another type (`u8` and `u16`, or 2 and 3 decimal places) | [`Change::Changed`] with [`kind`](Change::Changed::kind) |
/// | a signal has another unit | [`Change::Changed`] with [`unit`](Change::Changed::unit) |
/// | a signal is only in one of the recordings | [`Change::Missing`], [`Change::Extra`] |
/// | one recording is longer | [`Diff::end`] |
/// | a message is missing, was sent at another time, or has other values | [`Diff::messages`] |
/// | a field of a message has another type or unit | [`Diff::fields`] |
/// | a log entry is missing, comes at another time, or says something else | [`Diff::log`] |
/// | a tick has another length, or things happen in another order within a tick | [`Diff::notes`] |
/// | the recording has other points, or is [over](crate::Recorder::over) another signal | [`Diff::notes`] |
///
/// # What doesn't count
///
/// - Numbers that are within their tolerance. The tolerance of `actual` counts, because it comes from the test.
/// - Values, messages and log entries that are within the [tolerance of the time](crate::Recorder::time_tolerance), or
///   [along the axis](crate::Recorder::over). This also applies to the end. Each value needs a counterpart in the other
///   recording, so that nothing is missing either.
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
/// use wavesnap::diff::Change;
/// use wavesnap::{Recorder, Tick, Timebase, diff};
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
pub fn diff(expected: &Recording, actual: &Recording) -> Diff {
    let (expected, actual) = align_points(expected, actual);
    let (expected, actual) = (&*expected, &*actual);
    let reach = Reach::new(expected, actual);
    let signals = signals(expected, actual, reach.as_ref());
    let is_near = |a: Tick, b: Tick| a == b || reach.as_ref().is_some_and(|r| r.is_near(a, b));
    let mut notes = notes_of(expected, actual);
    let log: Vec<LogDiff> = (log_pairs(expected, actual).into_iter())
        .filter_map(|pair| match pair {
            Pair::Gone(i) => Some(LogDiff::Missing(i)),
            Pair::New(j) => Some(LogDiff::Extra(j)),
            Pair::Both(old_at, new_at) => {
                let moved = !is_near(expected.log()[old_at].tick, actual.log()[new_at].tick);
                moved.then_some(LogDiff::Moved {
                    expected: old_at,
                    actual: new_at,
                })
            }
        })
        .collect();
    let texts =
        |w: &Recording| -> Vec<Box<str>> { w.log().iter().map(|e| e.text.clone()).collect() };
    if log.is_empty() && texts(expected) != texts(actual) {
        notes.push(Note::LogOrder);
    }
    let messages = messages(expected, actual, is_near);
    let order =
        |w: &Recording| -> Vec<usize> { w.messages().iter().map(|m| m.log_before).collect() };
    // Within a tolerance, they can change their places.
    let same_log = reach.is_none() && expected.log() == actual.log();
    if same_log && messages.is_empty() && order(expected) != order(actual) {
        notes.push(Note::EventOrder);
    }
    Diff {
        signals,
        messages,
        fields: declared(expected.fields(), actual.fields()),
        end: Some((expected.end(), actual.end())).filter(|(a, b)| {
            a != b && !reach.as_ref().is_some_and(|reach| reach.ends_near(actual))
        }),
        log,
        notes,
    }
}

/// How the signals differ, in their order.
fn signals(expected: &Recording, actual: &Recording, reach: Option<&Reach>) -> Vec<SignalDiff> {
    let back = Reach::back(expected, actual);
    let compared = Compared {
        reaches: reach.zip(back.as_ref()),
    };
    let old_ids = ids_by_path(expected);
    let new_ids = ids_by_path(actual);

    // Missing signals keep their position: each goes right after the last preceding expected
    // signal that still exists (slot = that signal's actual index + 1; slot 0 = before all).
    let mut removed: Vec<Vec<SignalDiff>> = vec![Vec::new(); actual.signals().len() + 1];
    let mut slot = 0;
    for decl in expected.signals() {
        match new_ids.get(decl.path.as_str()) {
            Some(id) => slot = id.index() + 1,
            None => removed[slot].push(SignalDiff {
                path: decl.path.clone(),
                change: Change::Missing,
            }),
        }
    }

    let mut signals = std::mem::take(&mut removed[0]);
    for new_id in actual.ids() {
        let nd = actual.decl(new_id);
        match old_ids.get(nd.path.as_str()) {
            None => signals.push(SignalDiff {
                path: nd.path.clone(),
                change: Change::Extra,
            }),
            Some(&old_id) => {
                signals.extend(compared.of((expected, old_id), (actual, new_id)));
            }
        }
        signals.append(&mut removed[new_id.index() + 1]);
    }
    signals
}

/// How parts of registers differ, by their paths. The test only compares the whole numbers, so they aren't in a [`Diff`] until a
/// picture shows them.
pub(crate) fn of_parts<'a>(
    expected: &Recording,
    actual: &Recording,
    paths: impl IntoIterator<Item = &'a str>,
) -> Vec<SignalDiff> {
    let (expected, actual) = align_points(expected, actual);
    let (reach, back) = (
        Reach::new(&expected, &actual),
        Reach::back(&expected, &actual),
    );
    let compared = Compared {
        reaches: reach.as_ref().zip(back.as_ref()),
    };
    let diff = |path: &str| match (expected.lookup(path), actual.lookup(path)) {
        (Some(old), Some(new)) => compared.of((&expected, old), (&actual, new)),
        (Some(old), None) => Some(SignalDiff {
            path: expected.decl(old).path.clone(),
            change: Change::Missing,
        }),
        (None, Some(new)) => Some(SignalDiff {
            path: actual.decl(new).path.clone(),
            change: Change::Extra,
        }),
        (None, None) => None,
    };
    paths.into_iter().filter_map(diff).collect()
}

/// Whether some parts of a register tell all about how it differs, in `spans`: each bit that differs belongs to one of them in both
/// recordings, and wherever the test fails, one of them does.
pub(crate) fn are_all_in_parts(
    (expected, old): (&Recording, SignalId),
    (actual, new): (&Recording, SignalId),
    spans: &[Range<Tick>],
    parts: &[&SignalDiff],
) -> bool {
    let (expected, actual) = align_points(expected, actual);
    let (od, nd) = (expected.decl(old), actual.decl(new));
    let Some(register) = nd.register.as_ref().filter(|_| od.kind == nd.kind) else {
        return false;
    };
    let is_shown = |name: &str| {
        let path = nd.path.child(name);
        parts.iter().any(|part| part.path == path)
    };
    let mut failing: Vec<&Range<Tick>> = (parts.iter())
        .filter_map(|part| match &part.change {
            Change::Changed { spans, .. } => Some(spans),
            _ => None,
        })
        .flatten()
        .collect();
    failing.sort_by_key(|span| span.start);
    let fails_all_along = |span: &Range<Tick>| {
        let first = failing.partition_point(|other| other.end <= span.start);
        let mut reached = span.start;
        for other in &failing[first..] {
            if other.start > reached || reached >= span.end {
                break;
            }
            reached = reached.max(other.end);
        }
        reached >= span.end
    };
    let all = bits(&nd.kind, &Value::Int(-1)).unwrap_or(u128::MAX);
    let known = |value: &Value| {
        let number = bits(&nd.kind, value);
        number.map(|number| (number, register.known(number, is_shown) & all))
    };
    let (old, new) = (expected.trace(old), actual.trace(new));
    let tells = |tick: Tick| match (known(old.value_at(tick)), known(new.value_at(tick))) {
        (Some((a, of_a)), Some((b, of_b))) => (a ^ b) & !(of_a & of_b) == 0,
        // All that there is.
        (Some((_, known)), None) | (None, Some((_, known))) => known == all,
        (None, None) => true,
    };
    let ticks = |trace: &'_ Trace, span: &Range<Tick>| -> Vec<Tick> {
        let changes = trace.changes();
        let first = changes.partition_point(|(tick, _)| *tick <= span.start);
        let inside = changes[first..].iter().map(|(tick, _)| *tick);
        inside.take_while(|tick| *tick < span.end).collect()
    };
    spans.iter().all(|span| {
        let changes = [old, new].into_iter().flat_map(|trace| ticks(trace, span));
        fails_all_along(span) && iter::once(span.start).chain(changes).all(tells)
    })
}

/// Two recordings, with what is near a tick if there is a tolerance.
struct Compared<'a> {
    reaches: Option<(&'a Reach<'a>, &'a Reach<'a>)>,
}

impl Compared<'_> {
    /// How a signal that both have differs, if it does.
    fn of(
        &self,
        (expected, old_id): (&Recording, SignalId),
        (actual, new_id): (&Recording, SignalId),
    ) -> Option<SignalDiff> {
        let (od, nd) = (expected.decl(old_id), actual.decl(new_id));
        let (kind, unit) = declaration(od, nd);
        let traces = (expected.trace(old_id), actual.trace(new_id));
        // The tolerance of the position itself has decided already which points belong together.
        let near = self.reaches.filter(|_| actual.over() != Some(new_id));
        let near = near.map(|(reach, back)| Near {
            expected: (reach, old_id),
            actual: (back, new_id),
        });
        let limit = expected.end().min(actual.end());
        let spans = spans(traces.0, od, traces.1, nd, &nd.tolerance, near, limit);
        (kind.is_some() || unit.is_some() || !spans.is_empty()).then(|| SignalDiff {
            path: nd.path.clone(),
            change: Change::Changed { kind, unit, spans },
        })
    }
}

/// What differs about the whole recordings.
fn notes_of(expected: &Recording, actual: &Recording) -> Vec<Note> {
    let mut notes = Vec::new();
    if expected.timebase() != actual.timebase() {
        notes.push(Note::Timebase {
            expected: expected.timebase(),
            actual: actual.timebase(),
        });
    }
    if expected.zero() != actual.zero() {
        notes.push(Note::Zero {
            expected: expected.zero(),
            actual: actual.zero(),
        });
    }
    let over = |w: &Recording| w.over().map(|id| w.decl(id).path.clone());
    if over(expected) != over(actual) {
        notes.push(Note::Over {
            expected: over(expected),
            actual: over(actual),
        });
    }
    let (missing, extra) = (actual.missing_points(), expected.missing_points());
    if let Some(over) = over(actual).filter(|_| missing + extra > 0) {
        notes.push(Note::Points {
            over,
            missing,
            extra,
        });
    }
    notes
}

/// How the declarations of fields differ. Their values belong to the messages.
fn declared(expected: &[SignalDecl], actual: &[SignalDecl]) -> Vec<SignalDiff> {
    let find = |decls: &[SignalDecl], path: &SignalPath| decls.iter().position(|d| d.path == *path);
    let only = |decls: &[SignalDecl], others: &[SignalDecl], change: &Change| -> Vec<SignalDiff> {
        (decls.iter().filter(|d| find(others, &d.path).is_none()))
            .map(|d| SignalDiff {
                path: d.path.clone(),
                change: change.clone(),
            })
            .collect()
    };
    let mut fields = only(expected, actual, &Change::Missing);
    fields.extend(only(actual, expected, &Change::Extra));
    for nd in actual {
        let Some(od) = find(expected, &nd.path).map(|i| &expected[i]) else {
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

/// `(expected, actual)` of kind and unit, where they differ.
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
fn messages(
    expected: &Recording,
    actual: &Recording,
    is_near: impl Fn(Tick, Tick) -> bool,
) -> Vec<MessageDiff> {
    type Fields<'a> = Vec<(&'a SignalDecl, &'a Value)>;
    let old_fields: Vec<Fields> = (0..expected.messages().len())
        .map(|i| expected.message_fields(i))
        .collect();
    let new_fields: Vec<Fields> = (0..actual.messages().len())
        .map(|i| actual.message_fields(i))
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
    let arrives_near = |a: &Message, b: &Message| match (a.arrived, b.arrived) {
        (Some(a), Some(b)) => is_near(a, b),
        (a, b) => a == b,
    };
    let times_near = |a: &Message, b: &Message| is_near(a.tick, b.tick) && arrives_near(a, b);
    let who = |m: &Message| (m.from.clone(), m.to.clone(), m.name.clone());
    let (a, b) = (expected.messages(), actual.messages());
    // What is equal at the start needs no matching.
    let same = |i: usize, j: usize| {
        times_near(&a[i], &b[j]) && who(&a[i]) == who(&b[j]) && compare(i, j).0.is_empty()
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
            Pair::Gone(i) => Some(MessageDiff::Missing(i + start)),
            Pair::New(j) => Some(MessageDiff::Extra(j + start)),
            Pair::Both(i, j) => {
                let (expected, actual) = (i + start, j + start);
                let fields = compare(expected, actual).0;
                (!fields.is_empty() || !times_near(&a[expected], &b[actual])).then_some(
                    MessageDiff::Changed {
                        expected,
                        actual,
                        fields,
                    },
                )
            }
        })
        .collect()
}

/// How far the field `decl` of the message at position `index` may differ.
pub(crate) fn field_tolerance(decl: &SignalDecl, index: usize) -> Deviation {
    decl.tolerance.at(Tick(index as u64))
}

/// Where the values of a number differ at all, even if the tolerance allows it.
pub(crate) fn deviations(
    expected: (&Recording, SignalId),
    actual: (&Recording, SignalId),
) -> Vec<Range<Tick>> {
    let limit = expected.0.end().min(actual.0.end());
    let (od, nd) = (expected.0.decl(expected.1), actual.0.decl(actual.1));
    let traces = (expected.0.trace(expected.1), actual.0.trace(actual.1));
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

/// Whether there are such [`deviations`]. This is often known from the first values already.
pub(crate) fn deviates(expected: (&Recording, SignalId), actual: (&Recording, SignalId)) -> bool {
    let limit = expected.0.end().min(actual.0.end());
    let count = |trace: &Trace| trace.changes().partition_point(|(tick, _)| *tick < limit);
    let is_same = expected.0.decl(expected.1).kind == actual.0.decl(actual.1).kind;
    if is_same {
        let (old, new) = (expected.0.trace(expected.1), actual.0.trace(actual.1));
        return old.changes()[..count(old)] != new.changes()[..count(new)];
    }
    !deviations(expected, actual).is_empty()
}

/// `position` of the field `open.position`.
pub(crate) fn field_name(decl: &SignalDecl) -> &str {
    let path = decl.path.as_str();
    path.split_once('.').map_or(path, |(_, name)| name)
}

/// Which log entries of two recordings belong together, in the order of their ticks: first those that are the
/// same, then of what is left, those with the same text in their order.
pub(crate) fn log_pairs(expected: &Recording, actual: &Recording) -> Vec<Pair> {
    let (a, b) = (expected.log(), actual.log());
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
    /// The signals that differ, in the order of the actual recording.
    pub signals: Vec<SignalDiff>,
    /// The messages that differ.
    pub messages: Vec<MessageDiff>,
    /// The fields of messages that have another type or unit, or that are only in one of the recordings.
    pub fields: Vec<SignalDiff>,
    /// The ends of the expected and the actual recording, if they differ.
    pub end: Option<(Tick, Tick)>,
    /// Log entries that differ, in the order of their ticks. If they only changed their order within a tick, that is a
    /// [`Note::LogOrder`].
    pub log: Vec<LogDiff>,
    /// Other differences.
    pub notes: Vec<Note>,
}

impl Diff {
    /// Where the values of a signal differ.
    pub(crate) fn spans_of(&self, path: &str) -> &[Range<Tick>] {
        let signal = self.signals.iter().find(|s| s.path.as_str() == path);
        match signal.map(|signal| &signal.change) {
            Some(Change::Changed { spans, .. }) => spans,
            _ => &[],
        }
    }

    /// Whether there are no differences, so that the test passes.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase, diff};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let level = rec.real("tank.level", 2);
    /// rec.tolerance(level, 0.05);
    /// rec.set(level, 1.00);
    /// let expected = rec.finish();
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let level = rec.real("tank.level", 2);
    /// rec.tolerance(level, 0.05);
    /// rec.set(level, 1.04); // within tolerance
    /// let actual = rec.finish();
    ///
    /// assert!(diff(&expected, &actual).is_empty());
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
/// use wavesnap::data::Kind;
/// use wavesnap::diff::Change;
/// use wavesnap::{Recorder, Timebase, diff};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let level = rec.int::<u8>("level");
/// rec.set(level, 7);
/// let expected = rec.finish();
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let level = rec.int::<u16>("level"); // wider, same value
/// rec.set(level, 7);
/// rec.bool("on");
/// let actual = rec.finish();
///
/// let d = diff(&expected, &actual);
/// let [level, on] = d.signals.as_slice() else { panic!() };
/// let Change::Changed { kind, spans, .. } = &level.change else { panic!() };
/// let u = |bits| Kind::Int { signed: false, bits };
/// assert_eq!(*kind, Some((u(8), u(16))));
/// assert!(spans.is_empty());
/// assert_eq!((on.path.as_str(), &on.change), ("on", &Change::Extra));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Change {
    /// The signal is only in the actual recording.
    Extra,
    /// The signal is only in the expected recording.
    Missing,
    /// The signal is in both, with another type, unit or other values.
    #[non_exhaustive]
    Changed {
        /// The expected and the actual type, if they differ.
        kind: Option<(Kind, Kind)>,
        /// The expected and the actual unit, if they differ.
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
    /// Only in the expected recording, at this position.
    Missing(usize),
    /// Only in the actual recording, at this position.
    Extra(usize),
    /// In both, but it is sent or arrives at another tick, or has other fields.
    #[non_exhaustive]
    Changed {
        /// The position in the expected recording.
        expected: usize,
        /// The position in the actual recording.
        actual: usize,
        /// The fields whose values differ, or that only one of them has.
        fields: Vec<Box<str>>,
    },
}

/// How one log entry differs. Positions are those in [`Recording::log`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogDiff {
    /// Only in the expected recording, at this position.
    Missing(usize),
    /// Only in the actual recording, at this position.
    Extra(usize),
    /// In both, at another tick.
    #[non_exhaustive]
    Moved {
        /// The position in the expected recording.
        expected: usize,
        /// The position in the actual recording.
        actual: usize,
    },
}

/// A difference that isn't one of a signal, a message or a log entry.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Note {
    /// The timebase changed.
    #[non_exhaustive]
    Timebase {
        /// The expected one.
        expected: Timebase,
        /// The actual one.
        actual: Timebase,
    },
    /// They start at another time before their [trigger](crate::Recorder::trigger).
    #[non_exhaustive]
    Zero {
        /// The expected one.
        expected: Tick,
        /// The actual one.
        actual: Tick,
    },
    /// They were recorded [over](crate::Recorder::over) something else. `None` stands for the time.
    #[non_exhaustive]
    Over {
        /// The expected one.
        expected: Option<SignalPath>,
        /// The actual one.
        actual: Option<SignalPath>,
    },
    /// Recorded [over](crate::Recorder::over) the same signal, but not at the same points. Points after the end of a
    /// recording aren't among them, see [`Diff::end`].
    #[non_exhaustive]
    Points {
        /// The signal.
        over: SignalPath,
        /// How many points only the expected recording has.
        missing: usize,
        /// How many points only the actual recording has.
        extra: usize,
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
fn same_kind(expected: &Kind, actual: &Kind) -> bool {
    matches!((expected, actual), (Kind::Enum { .. }, Kind::Enum { .. })) || expected == actual
}

/// Merges the change points of both traces and of the tolerance, and collects the stretches before `limit`
/// where the values differ by more. Between two consecutive change points all three are constant, so one
/// comparison per stretch suffices. With a tolerance along the axis, its points are change points as well.
fn spans(
    expected: &Trace,
    od: &SignalDecl,
    actual: &Trace,
    nd: &SignalDecl,
    tolerance: &Tolerance,
    near: Option<Near>,
    limit: Tick,
) -> Vec<Range<Tick>> {
    let (old_changes, new_changes) = (expected.changes(), actual.changes());
    let (mut oi, mut ni, mut ti) = (0, 0, 0);
    let mut allowed = Deviation::default();
    let (mut old_value, mut new_value) = (&UNDEFINED, &UNDEFINED);
    let mut out: Vec<Range<Tick>> = Vec::new();
    let mut stretch = Stretch::default();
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
        while let Some((_, now)) = tolerance.changes().get(ti).filter(|(tick, _)| *tick <= t) {
            allowed = *now;
            ti += 1;
        }
        let changes = [old_changes.get(oi), new_changes.get(ni)];
        let next = (changes.into_iter().flatten().map(|(tick, _)| *tick))
            .chain(tolerance.changes().get(ti).map(|(tick, _)| *tick))
            .chain(near.and_then(|near| near.next_change(t)))
            .min()
            .map_or(limit, |n| n.min(limit));
        if same_value(old_value, od, new_value, nd, allowed) {
            out.append(&mut stretch.end());
        } else {
            let (old, new) = (((t, old_value), od), ((t, new_value), nd));
            let is_expected = near.is_some_and(|near| near.is_expected(old, new, allowed));
            let is_there = near.is_some_and(|near| near.is_there(old, new, allowed));
            stretch.add(t..next, is_expected, is_there);
        }
        t = next;
    }
    out.append(&mut stretch.end());
    out
}

/// The tolerance of the time or of the position, for one signal.
#[derive(Clone, Copy)]
pub(crate) struct Near<'a> {
    /// Finds the values of the expected recording near a tick.
    pub(crate) expected: (&'a Reach<'a>, SignalId),
    /// Finds those of the actual one.
    pub(crate) actual: (&'a Reach<'a>, SignalId),
}

impl Near<'_> {
    fn next_change(&self, tick: Tick) -> Option<Tick> {
        let all = [self.expected, self.actual];
        all.into_iter()
            .filter_map(|(reach, id)| reach.next_change(id, tick))
            .min()
    }

    /// Whether both values, each with its tick, have a counterpart in the other recording.
    pub(crate) fn allows(&self, old: At, new: At, tolerance: Deviation) -> bool {
        self.is_expected(old, new, tolerance) && self.is_there(old, new, tolerance)
    }

    /// Whether the expected recording has the new value near its tick.
    fn is_expected(&self, (_, od): At, ((tick, new), nd): At, tolerance: Deviation) -> bool {
        let (reach, id) = self.expected;
        match (extent(reach, id, tick, [od, nd]), real(new, [nd, od])) {
            (Some([low, high]), Some(x)) => {
                let around = |x: i128| tolerance.around_scaled(x, one(nd, od));
                low - around(low) <= x && x <= high + around(high)
            }
            _ => reach.any(id, tick, |old| same_value(old, od, new, nd, tolerance)),
        }
    }

    /// Whether the actual recording has the expected value near its tick. If it is only there for a short time, such as a peak,
    /// the new values all fit without it.
    fn is_there(&self, ((tick, old), od): At, (_, nd): At, tolerance: Deviation) -> bool {
        let (reach, id) = self.actual;
        match (extent(reach, id, tick, [nd, od]), real(old, [od, nd])) {
            (Some([low, high]), Some(x)) => {
                let around = tolerance.around_scaled(x, one(nd, od));
                low - around <= x && x <= high + around
            }
            _ => reach.any(id, tick, |new| same_value(old, od, new, nd, tolerance)),
        }
    }
}

/// A value with its tick, and its signal.
type At<'a> = ((Tick, &'a Value), &'a SignalDecl);

/// Ticks one after the other in which both values aren't the same.
#[derive(Default)]
struct Stretch {
    /// New values that aren't expected.
    wrong: Vec<Range<Tick>>,
    /// Expected values that are missing.
    missing: Vec<Range<Tick>>,
}

impl Stretch {
    fn add(&mut self, ticks: Range<Tick>, is_expected: bool, is_there: bool) {
        for (list, is_fine) in [
            (&mut self.wrong, is_expected),
            (&mut self.missing, is_there),
        ] {
            match list.last_mut() {
                _ if is_fine => {}
                Some(last) if last.end == ticks.start => last.end = ticks.end,
                _ => list.push(ticks.clone()),
            }
        }
    }

    /// Where it fails. If something is too late, both are the same difference, so one is enough.
    fn end(&mut self) -> Vec<Range<Tick>> {
        let Self { wrong, missing } = std::mem::take(self);
        if wrong.is_empty() { missing } else { wrong }
    }
}

/// How many units of the finer one of two reals are one of `decl`.
fn one(decl: &SignalDecl, other: &SignalDecl) -> i128 {
    let digits = |decl: &SignalDecl| decl.kind.decimals().unwrap_or(0);
    10_i128.pow(u32::from(digits(other).saturating_sub(digits(decl))))
}

/// A real in units of the finer one of both.
fn real(value: &Value, [decl, other]: [&SignalDecl; 2]) -> Option<i128> {
    match value {
        Value::Real(_) | Value::Duration(_) => Some(value.units()? * one(decl, other)),
        _ => None,
    }
}

/// From where to where a real goes near `tick`, in units of the finer one of both. `None` if it isn't one that changes steadily,
/// so that only its own values count.
fn extent(
    reach: &Reach,
    id: SignalId,
    tick: Tick,
    [decl, other]: [&SignalDecl; 2],
) -> Option<[i128; 2]> {
    let are_real = [decl, other].iter().all(|decl| decl.kind.can_be_steady());
    if !are_real || !reach.is_steady(id) {
        return None;
    }
    let ends = reach.extent(id, tick)?;
    Some(ends.map(|units| units * one(decl, other)))
}

/// Value equality as described on [`diff`], with a tolerance in units of `nd`.
pub(crate) fn same_value(
    expected: &Value,
    od: &SignalDecl,
    actual: &Value,
    nd: &SignalDecl,
    tolerance: Deviation,
) -> bool {
    match (expected, actual) {
        (Value::Undefined, Value::Undefined) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Int(a), Value::Int(b)) => a.abs_diff(*b) <= tolerance.around(*a).unsigned_abs(),
        (Value::Duration(_), Value::Duration(_)) => {
            let [a, b] = [expected, actual].map(|time| time.units().unwrap_or(i128::MAX));
            (a - b).abs() <= tolerance.around(a)
        }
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
fn reals_close(a: i64, pa: u8, b: i64, pb: u8, tolerance: Deviation) -> bool {
    let p = pa.max(pb);
    let scale = |v: i64, from: u8| i128::from(v) * 10i128.pow(u32::from(p - from));
    let (a, b) = (scale(a, pa), scale(b, pb));
    (a - b).abs() <= tolerance.around_scaled(a, scale(1, pb))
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
        let d = Deviation::of_units;
        assert!(reals_close(150, 2, 15, 1, d(0))); // 1.50 = 1.5
        assert!(!reals_close(151, 2, 15, 1, d(0)));
        assert!(reals_close(151, 2, 15, 1, d(1))); // tolerance 0.1 at prec 1
        assert!(reals_close(i64::MIN, 0, i64::MIN, 0, d(0)));
        assert!(!reals_close(i64::MAX, 0, i64::MIN, 9, d(i64::MAX)));
    }

    #[test]
    fn removed_signals_keep_their_position() {
        let mut rec = Recorder::new(Timebase::ticks());
        for path in ["a", "b", "c", "d"] {
            rec.bool(path);
        }
        let expected = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("x");
        rec.bool("c");
        let actual = rec.finish();
        let d = diff(&expected, &actual);
        let order: Vec<_> = d
            .signals
            .iter()
            .map(|s| (s.path.as_str(), s.change.clone()))
            .collect();
        assert_eq!(
            order,
            [
                ("a", Change::Missing),
                ("b", Change::Missing),
                ("x", Change::Extra),
                ("d", Change::Missing), // after `c`, its old predecessor (unchanged, not listed)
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
        let expected = record(cycles(1), ["a", "b"]);
        assert!(diff(&expected, &record(cycles(1), ["b", "a"])).is_empty());
        let d = diff(&expected, &record(cycles(2), ["b", "a"]));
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
        let expected = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.text("s");
        rec.tick(2);
        rec.set(s, "1");
        rec.tick(5);
        let actual = rec.finish();
        let d = diff(&expected, &actual);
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
        let expected = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.enumeration("s", ["Run", "Fault", "Idle"]);
        rec.set(s, "Run");
        let actual = rec.finish();
        assert!(diff(&expected, &actual).is_empty());
    }

    #[test]
    fn different_end() {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        rec.set(on, true);
        rec.tick(9);
        let expected = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        rec.set(on, true);
        rec.tick(4);
        rec.set(on, false);
        let actual = rec.finish();
        let d = diff(&expected, &actual);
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
    fn values_differ(expected: &Recording, actual: &Recording, path: &str, t: Tick) -> bool {
        let (o, n) = (expected.lookup(path).unwrap(), actual.lookup(path).unwrap());
        !same_value(
            expected.value_at(o, t),
            expected.decl(o),
            actual.value_at(n, t),
            actual.decl(n),
            actual.decl(n).tolerance.at(t),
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
                let decls = signals.iter_mut().chain(&mut events.fields);
                for decl in decls.filter(|decl| decl.kind != Kind::Duration) {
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

    /// The same with these tolerances of the time and of all numbers.
    pub(crate) fn with_tolerance(w: &Recording, ticks: u64, deviation: Deviation) -> Recording {
        w.with_tolerances(ticks, |decl| {
            let mut tolerance = Tolerance::default();
            if decl.kind.decimals().is_some() {
                tolerance.set_from(Tick(0), deviation);
            }
            tolerance
        })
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
        let expected = logged(&[(1, "a"), (2, "b"), (2, "b"), (3, "c")]);
        assert!(diff(&expected, &expected).is_empty());
        let actual = logged(&[(1, "a"), (2, "b"), (4, "c"), (5, "d")]);
        let d = diff(&expected, &actual);
        let moved = LogDiff::Moved {
            expected: 3,
            actual: 2,
        };
        assert_eq!(d.log, [LogDiff::Missing(2), moved, LogDiff::Extra(3)]);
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
        let expected = record(1.0, &[]);
        let actual = record(1.1, &[(0, 0.05), (2, 0.1), (4, 0.09), (6, 0.2)]);
        let d = diff(&expected, &actual);
        let [signal] = d.signals.as_slice() else {
            panic!("{d:?}")
        };
        let Change::Changed { spans, .. } = &signal.change else {
            panic!("{d:?}")
        };
        assert_eq!(*spans, [Tick(0)..Tick(2), Tick(4)..Tick(6)]);
        // The accepted one has none.
        assert_eq!(diff(&actual, &expected).signals.len(), 1);
        let id = SignalId::from_index(0);
        assert_eq!(
            deviations((&expected, id), (&actual, id)),
            [Tick(0)..Tick(10)]
        );
        assert_eq!(deviations((&expected, id), (&expected, id)), []);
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
        let [
            MessageDiff::Changed {
                actual: 1, fields, ..
            },
        ] = d.messages.as_slice()
        else {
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
        let equal = |expected, actual, tolerance| {
            diff(&raw(expected, 0), &raw(actual, tolerance)).is_empty()
        };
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
        use MessageDiff::{Extra, Missing};
        let expected = opened(&[(1, 80), (3, 50), (5, 20)]);
        assert!(diff(&expected, &expected).is_empty());
        assert!(diff(&expected, &opened(&[(1, 82), (3, 50), (5, 20)])).is_empty());
        let messages = |actual: &Recording| diff(&expected, actual).messages;
        let changed = |expected, actual, fields: &[&str]| MessageDiff::Changed {
            expected,
            actual,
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
            [Missing(2), Missing(3)]
        );
        assert_eq!(
            messages(&opened(&[(1, 80), (3, 50), (4, 7), (5, 20)])),
            [Extra(4), Extra(5)]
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
        let removed = [200, 201, 8000, 8001].map(MessageDiff::Missing);
        assert_eq!(d.messages, removed);
        let d = diff(&polled(&[100]), &polled(&[4000]));
        let expected = [
            MessageDiff::Extra(200),
            MessageDiff::Extra(201),
            MessageDiff::Missing(7998),
            MessageDiff::Missing(7999),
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
        let messages = |expected, actual| diff(&opens(expected), &opens(actual)).messages;
        let moved = |expected, actual| MessageDiff::Changed {
            expected,
            actual,
            fields: Vec::new(),
        };
        assert_eq!(
            messages(&[(1, 80), (3, 50)], &[(2, 50)]),
            [MessageDiff::Missing(0), moved(1, 0)]
        );
        assert_eq!(
            messages(&[(1, 80), (3, 80)], &[(3, 80)]),
            [MessageDiff::Missing(0)]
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
        let expected = record(None, false);
        for actual in [record(Some("%"), false), record(None, true)] {
            let d = diff(&expected, &actual);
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
            matches!(removed.log.as_slice(), [LogDiff::Missing(_)]),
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
                Change::Extra => Change::Missing,
                Change::Missing => Change::Extra,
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

    /// The signals with values that differ.
    fn with_spans(d: &Diff) -> Vec<&str> {
        let mut paths: Vec<&str> = (d.signals.iter())
            .filter(|s| matches!(&s.change, Change::Changed { spans, .. } if !spans.is_empty()))
            .map(|s| s.path.as_str())
            .collect();
        paths.sort_unstable();
        paths
    }

    proptest! {
        #[test]
        fn the_same_is_fine_with_any_tolerance(w in arbitrary::recording(), ticks in 0_u64..6, units in 0_i64..50, hundredths in 0_u16..=10_000) {
            let d = diff(&w, &with_tolerance(&w, ticks, Deviation { units, hundredths }));
            prop_assert!(d.is_empty(), "{:?}", d);
        }

        #[test]
        fn with_more_tolerance_nothing_more_fails(
            (a, b) in pair(),
            (ticks, more_ticks) in (0_u64..6, 0_u64..4),
            (units, more_units) in (0_i64..50, 0_i64..50),
            (hundredths, more) in (0_u16..5000, 0_u16..5000),
        ) {
            let strict = diff(&a, &with_tolerance(&b, ticks, Deviation { units, hundredths }));
            let deviation = Deviation { units: units + more_units, hundredths: hundredths + more };
            let loose = diff(&a, &with_tolerance(&b, ticks + more_ticks, deviation));
            let before = with_spans(&strict);
            prop_assert!(with_spans(&loose).iter().all(|path| before.contains(path)));
            prop_assert!(loose.end.is_none() || strict.end.is_some());
        }

        #[test]
        fn whether_something_deviates((a, b) in pair()) {
            for (id, decl) in a.ids().zip(a.signals()) {
                let Some(other) = b.lookup(decl.path.as_str()) else { continue };
                let both = ((&a, id), (&b, other));
                prop_assert_eq!(deviates(both.0, both.1), !deviations(both.0, both.1).is_empty());
            }
        }

        /// So nothing is hidden on one of the two sides, such as a peak that is missing.
        #[test]
        fn both_directions_are_the_same((a, b) in pair(), ticks in 0_u64..6, units in 0_i64..50) {
            let has_same_kind = |d: &SignalDecl| b.lookup(d.path.as_str()).is_none_or(|id| b.decl(id).kind == d.kind);
            prop_assume!(a.signals().iter().all(has_same_kind));
            let to = |w| with_tolerance(w, ticks, Deviation::of_units(units));
            let (one, other) = (diff(&a, &to(&b)), diff(&b, &to(&a)));
            prop_assert_eq!(with_spans(&one), with_spans(&other));
            prop_assert_eq!(one.messages.is_empty(), other.messages.is_empty());
        }
    }
}
