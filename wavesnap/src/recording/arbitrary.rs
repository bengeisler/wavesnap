//! Proptest strategies for arbitrary recordings and snapshots. Test-only.
//!
//! Recordings are built through the [`RecordingBuilder`], so invariants hold by construction and
//! shrinking yields minimal recordings. Value domains are small and biased toward edge cases:
//! values that need quoting, `x`, empty text, extreme ints and reals, huge ticks.

use std::time::Duration;

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;

use super::Recording;
use super::builder::{RecordingBuilder, SetOutcome};
use crate::annotation::Edge;
use crate::format::{Header, Snapshot};
use crate::signal::{Kind, SignalDecl, SignalId, SignalPath};
use crate::time::{Tick, Timebase};
use crate::value::Value;
use crate::view::{Interpolation, Plot, Radix, Scale, View};

const LABELS: [&str; 4] = ["Idle", "Run", "x", "a b"];

fn kind() -> impl Strategy<Value = Kind> {
    prop_oneof![
        Just(Kind::Bool),
        Just(Kind::Int {
            signed: true,
            bits: 8
        }),
        Just(Kind::Int {
            signed: false,
            bits: 127
        }),
        Just(Kind::Enum {
            variants: LABELS.iter().map(|&l| l.into()).collect()
        }),
        Just(Kind::Real { prec: 2 }),
        Just(Kind::Real { prec: 0 }),
        Just(Kind::Text),
    ]
}

/// All values a signal of `kind` takes in these strategies.
pub(crate) fn domain(kind: &Kind) -> Vec<Value> {
    let mut values = vec![Value::Undefined];
    match kind {
        Kind::Bool => values.extend([Value::Bool(false), Value::Bool(true)]),
        Kind::Int { signed: true, .. } => {
            values.extend([-128, 0, 127].map(Value::Int));
        }
        Kind::Int { signed: false, .. } => {
            values.extend([0, 1, i128::MAX].map(Value::Int));
        }
        Kind::Enum { variants } => {
            values.extend((0..u32::try_from(variants.len()).unwrap()).map(Value::Enum));
        }
        Kind::Real { .. } => values.extend([-5, 0, 150, i64::MIN].map(Value::Real)),
        Kind::Text => values.extend(
            ["", "x", "a b", "Störung", "q\"\\", "line\nbreak"].map(|s| Value::Text(s.into())),
        ),
    }
    values
}

fn timebase() -> impl Strategy<Value = Timebase> {
    prop_oneof![
        Just(Timebase::ticks()),
        Just(Timebase::cycles(Duration::from_millis(10))),
        Just(Timebase::cycles(Duration::from_micros(1500))),
    ]
}

/// A declaration for signal `i`: every other one inside group `grp`.
fn decl(i: usize, kind: Kind, unit: Option<&str>, tolerance: bool) -> SignalDecl {
    let path = if i.is_multiple_of(2) {
        format!("sig{i}")
    } else {
        format!("grp.sig{i}")
    };
    let mut decl = SignalDecl::new(SignalPath::new(&path).unwrap(), kind);
    decl.unit = unit.map(Into::into);
    if tolerance && matches!(decl.kind, Kind::Real { .. }) {
        decl.tolerance = 5;
    }
    decl
}

/// Builds a recording from declarations, canonical per-signal change lists, and log entries with ticks
/// that never decrease.
pub(crate) fn build(
    timebase: Timebase,
    decls: Vec<SignalDecl>,
    traces: &[Vec<(Tick, Value)>],
    log: &[(Tick, String)],
    end: Tick,
) -> Recording {
    let mut b = RecordingBuilder::new(timebase);
    let ids: Vec<SignalId> = decls.into_iter().map(|d| b.declare(d).unwrap()).collect();
    let mut all: Vec<(Tick, usize, &Value)> = traces
        .iter()
        .enumerate()
        .flat_map(|(i, t)| t.iter().map(move |(tick, v)| (*tick, i, v)))
        .collect();
    all.sort_by_key(|(tick, i, _)| (*tick, *i));
    let mut log = log.iter().peekable();
    let mut log_before = |b: &mut RecordingBuilder, limit: Option<Tick>| {
        while let Some((tick, text)) = log.next_if(|(t, _)| limit.is_none_or(|limit| *t < limit)) {
            b.advance(*tick).unwrap();
            b.log(text).unwrap();
        }
    };
    for (tick, i, value) in all {
        log_before(&mut b, Some(tick));
        b.advance(tick).unwrap();
        assert_eq!(b.set(ids[i], value.clone()), Ok(SetOutcome::Changed));
    }
    log_before(&mut b, None);
    b.finish(end).unwrap()
}

/// The parts of a recording, for [`build`].
pub(crate) fn traces(w: &Recording) -> Vec<Vec<(Tick, Value)>> {
    w.ids().map(|id| w.trace(id).changes().to_vec()).collect()
}

/// The parts of a recording, for [`build`].
pub(crate) fn log(w: &Recording) -> Vec<(Tick, String)> {
    w.log()
        .iter()
        .map(|e| (e.tick, e.text.to_string()))
        .collect()
}

/// Turns raw `(gap, value)` lists into canonical change lists: strictly increasing ticks
/// starting at `base`, no value equal to its predecessor.
fn canonical(base: u64, raw: Vec<(u64, Value)>) -> Vec<(Tick, Value)> {
    let mut out: Vec<(Tick, Value)> = Vec::new();
    let mut tick = None;
    for (gap, value) in raw {
        let prev = out.last().map_or(&Value::Undefined, |(_, v)| v);
        if *prev == value {
            continue;
        }
        let t = match tick {
            None => base + gap,
            Some(t) => t + gap.max(1),
        };
        tick = Some(t);
        out.push((Tick(t), value));
    }
    out
}

/// An edge of the signal at `path`, picked by `pick`. It fits, except for some that name another
/// value or signal: drawings have to cope with those.
fn edge(path: &str, kind: &Kind, pick: Index) -> Edge {
    let mut options = vec![
        Edge::change(path),
        Edge::becomes(path, "nonsense"),
        Edge::rise("missing"),
    ];
    if *kind == Kind::Bool {
        options.extend([Edge::rise(path), Edge::fall(path)]);
    }
    options.extend(domain(kind).iter().filter_map(|v| match (v, kind) {
        (Value::Bool(b), _) => Some(Edge::becomes(path, b)),
        (Value::Int(i), _) => Some(Edge::becomes(path, i)),
        (Value::Text(t), _) => Some(Edge::becomes(path, t)),
        (Value::Enum(i), Kind::Enum { variants }) => {
            Some(Edge::becomes(path, &variants[*i as usize]))
        }
        _ => None,
    }));
    pick.get(&options).clone()
}

/// Arbitrary recordings with 0–4 signals of every kind and log entries: before, between, at and after
/// the changes, and several at one tick.
pub(crate) fn recording() -> impl Strategy<Value = Recording> {
    let text = prop::sample::select(vec!["x", "raised alarms.a: \"quoted\" = 1", "é ü"]);
    (
        plain_recording(),
        vec((any::<Index>(), 0..2u64, text), 0..4),
    )
        .prop_map(|(w, entries)| {
            let Some(last) = w.end().0.checked_sub(1) else {
                return w;
            };
            let traces = traces(&w);
            let mut ticks: Vec<u64> = traces.iter().flatten().map(|(t, _)| t.0).collect();
            ticks.extend([0, last]);
            let mut log: Vec<(Tick, String)> = entries
                .into_iter()
                .map(|(near, gap, text)| {
                    let tick = (near.get(&ticks) + gap).min(last);
                    (Tick(tick), text.to_owned())
                })
                .collect();
            log.sort_by_key(|(tick, _)| *tick);
            build(w.timebase(), w.signals().to_vec(), &traces, &log, w.end())
        })
}

/// A recording with a view of it: any selection of signals, all options, some of which don't fit.
pub(crate) fn recording_and_view() -> impl Strategy<Value = (Recording, View)> {
    let looks = vec((any::<Index>(), 0..5u8, any::<Index>()), 0..6);
    let edges = vec(
        (
            prop::sample::select(vec!["start", "a b", "x", ""]),
            any::<bool>(),
            [
                any::<Index>(),
                any::<Index>(),
                any::<Index>(),
                any::<Index>(),
            ],
        ),
        0..3,
    );
    (
        recording(),
        prop::option::of(vec(
            prop::sample::select(vec!["sig0", "grp", "sig2", "missing"]),
            0..3,
        )),
        prop::option::of(prop::sample::select(vec!["what it shows", "x", ""])),
        looks,
        edges,
    )
        .prop_map(|(w, signals, title, looks, edges)| {
            let mut plot = signals.map_or_else(Plot::all, Plot::of);
            let mut radix = None;
            if !w.signals().is_empty() {
                let path = |i: Index| i.get(w.signals()).path.as_str();
                for (signal, option, other) in looks {
                    let signal = path(signal);
                    plot = match option {
                        0 => plot.scale(signal, Scale::SymLog),
                        1 => plot.interpolation(signal, Interpolation::Linear),
                        2 => plot.guide(signal, path(other)),
                        _ => {
                            radix =
                                Some((signal, if option == 3 { Radix::Hex } else { Radix::Bin }));
                            plot
                        }
                    };
                }
                for (label, ruler, [s1, e1, s2, e2]) in edges {
                    let edge = |s: Index, e| {
                        let decl = s.get(w.signals());
                        edge(decl.path.as_str(), &decl.kind, e)
                    };
                    plot = if ruler {
                        plot.ruler(label, edge(s1, e1), edge(s2, e2))
                    } else {
                        plot.marker(label, edge(s1, e1))
                    };
                }
            }
            let mut view = View::of(plot).legend("sig0", "the first signal");
            if let Some((signal, radix)) = radix {
                view = view.radix(signal, radix);
            }
            if let Some(title) = title {
                view = view.title(title);
            }
            (w, view)
        })
}

/// Arbitrary recordings with 0–4 signals of every kind, without log entries.
fn plain_recording() -> impl Strategy<Value = Recording> {
    let signal = (
        kind(),
        prop::option::of(prop::sample::select(vec!["bar", "m s", ""])),
        any::<bool>(),
    );
    (
        vec(signal, 0..5),
        timebase(),
        prop::sample::select(vec![0u64, 1_000_000_000_000]),
        0u64..3,
    )
        .prop_flat_map(|(signals, timebase, base, extra)| {
            let traces: Vec<_> = signals
                .iter()
                .map(|(k, ..)| vec((0u64..3, prop::sample::select(domain(k))), 0..6))
                .collect();
            (
                Just(signals),
                traces,
                Just(timebase),
                Just(base),
                Just(extra),
            )
        })
        .prop_map(|(signals, raw, timebase, base, extra)| {
            let decls: Vec<_> = signals
                .into_iter()
                .enumerate()
                .map(|(i, (k, unit, tolerance))| decl(i, k, unit, tolerance))
                .collect();
            let traces: Vec<_> = raw.into_iter().map(|r| canonical(base, r)).collect();
            let last = traces
                .iter()
                .filter_map(|t| t.last())
                .map(|(t, _)| t.0)
                .max();
            let end = last.map_or(0, |t| t + 1) + extra;
            build(timebase, decls, &traces, &[], Tick(end))
        })
}

fn header() -> impl Strategy<Value = Header> {
    let text = || {
        prop::option::of(prop::sample::select(vec![
            "tests/a.rs:1",
            "a b",
            "line\nbreak",
        ]))
    };
    let extra = vec(
        (
            prop::sample::select(vec!["ticket", "zeta-1"]),
            prop::sample::select(vec!["GH-12", "", "x"]),
        ),
        0..3,
    );
    (text(), text(), extra).prop_map(|(source, expression, extra)| {
        let mut h = Header::default();
        h.source = source.map(Into::into);
        h.expression = expression.map(Into::into);
        for (k, v) in extra {
            h.insert_extra(k, v).unwrap();
        }
        h
    })
}

/// Arbitrary snapshots: arbitrary header + arbitrary recording.
pub(crate) fn snapshot() -> impl Strategy<Value = Snapshot> {
    (header(), recording()).prop_map(|(header, recording)| Snapshot { header, recording })
}

/// A recording plus one change point to replace: `(recording, signal, change index, new value)`.
/// The new value differs from the old one and from both neighbors, so the change stays a single
/// change point.
pub(crate) fn recording_with_one_change()
-> impl Strategy<Value = (Recording, SignalId, usize, Value)> {
    (recording(), any::<Index>(), any::<Index>()).prop_filter_map(
        "needs a change point with an alternative value",
        |(w, pick_change, pick_value)| {
            let candidates: Vec<(SignalId, usize)> = w
                .ids()
                .flat_map(|id| (0..w.trace(id).changes().len()).map(move |i| (id, i)))
                .collect();
            if candidates.is_empty() {
                return None;
            }
            let (id, index) = *pick_change.get(&candidates);
            let changes = w.trace(id).changes();
            let prev = if index == 0 {
                &Value::Undefined
            } else {
                &changes[index - 1].1
            };
            let next = changes.get(index + 1).map(|(_, v)| v);
            let current = &changes[index].1;
            let options: Vec<Value> = domain(&w.decl(id).kind)
                .into_iter()
                .filter(|v| v != prev && v != current && Some(v) != next)
                .collect();
            if options.is_empty() {
                return None;
            }
            let value = pick_value.get(&options).clone();
            Some((w, id, index, value))
        },
    )
}

/// `w` with the value of one change point replaced.
pub(crate) fn replace_value(w: &Recording, id: SignalId, index: usize, value: Value) -> Recording {
    let mut traces = traces(w);
    traces[id.index()][index].1 = value;
    build(
        w.timebase(),
        w.signals().to_vec(),
        &traces,
        &log(w),
        w.end(),
    )
}
