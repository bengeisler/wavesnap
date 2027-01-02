//! Proptest strategies for arbitrary recordings and snapshots. Test-only.
//!
//! Recordings are built through the [`RecordingBuilder`], so invariants hold by construction and
//! shrinking yields minimal recordings. Value domains are small and biased toward edge cases:
//! values that need quoting, `x`, empty text, extreme ints and reals, huge ticks.

use std::time::Duration;

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;

use super::builder::{RecordingBuilder, SetOutcome};
use super::{Event, Recording};
use crate::annotation::Edge;
use crate::format::{Header, Snapshot};
use crate::register::Register;
use crate::sequence::SequenceDiagram;
use crate::signal::{Deviation, Kind, SignalDecl, SignalId, SignalPath, Tolerance};
use crate::time::{Tick, Timebase};
use crate::value::Value;
use crate::view::{Interpolation, Plot, Radix, Scale, View};
use crate::xy::{Symbol, XyPlot};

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
        Just(Kind::Duration),
        Just(Kind::Text),
    ]
}

/// All values a signal of `kind` takes in these strategies.
pub(crate) fn domain(kind: &Kind) -> Vec<Value> {
    let mut values = vec![Value::Undefined];
    match kind {
        Kind::Bool => values.extend([Value::Bool(false), Value::Bool(true)]),
        Kind::Int { signed: true, .. } => {
            values.extend([-128, 0, 4, 127].map(Value::Int));
        }
        Kind::Int { signed: false, .. } => {
            values.extend([0, 1, i128::MAX].map(Value::Int));
        }
        Kind::Enum { variants } => {
            values.extend((0..u32::try_from(variants.len()).unwrap()).map(Value::Enum));
        }
        Kind::Real { .. } => values.extend([-5, 0, 150, i64::MIN].map(Value::Real)),
        // From nanoseconds to years.
        Kind::Duration => values.extend(
            [0, 7, 1_500_000, 2_000_000_000, i64::MAX.unsigned_abs()]
                .map(|nanos| Value::Duration(Duration::from_nanos(nanos))),
        ),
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
fn decl(i: usize, kind: Kind, unit: Option<&str>, tolerance: &[(u64, Deviation)]) -> SignalDecl {
    let path = if i.is_multiple_of(2) {
        format!("sig{i}")
    } else {
        format!("grp.sig{i}")
    };
    let mut decl = SignalDecl::new(SignalPath::new(&path).unwrap(), kind);
    if decl.kind != Kind::Duration {
        decl.unit = unit.map(Into::into);
    }
    if decl.kind.decimals().is_some() {
        for &(tick, deviation) in tolerance {
            decl.tolerance.set_from(Tick(tick), deviation);
        }
    }
    decl
}

/// Messages and log entries in their order, with the declarations of the fields.
#[derive(Debug, Clone, Default)]
pub(crate) struct Events {
    pub(crate) list: Vec<(Tick, Entry)>,
    pub(crate) fields: Vec<SignalDecl>,
}

#[derive(Debug, Clone)]
pub(crate) enum Entry {
    Log(String),
    Message {
        from: String,
        to: String,
        name: String,
        /// After so many ticks. `None`: never.
        arrives: Option<u64>,
        /// By their path: `open.position`.
        fields: Vec<(String, Value)>,
    },
}

impl Events {
    pub(crate) fn without_tolerance(mut self) -> Self {
        for field in &mut self.fields {
            field.tolerance = Tolerance::default();
        }
        self
    }
}

/// Builds a recording from declarations, canonical per-signal change lists, and events with ticks that
/// never decrease.
pub(crate) fn build(
    timebase: Timebase,
    decls: Vec<SignalDecl>,
    traces: &[Vec<(Tick, Value)>],
    events: &Events,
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
    let mut fields = RecordingBuilder::new(Timebase::ticks());
    for decl in &events.fields {
        fields.declare(decl.clone()).unwrap();
    }
    let mut messages = 0;
    let mut events = events.list.iter().peekable();
    let mut events_before = |b: &mut RecordingBuilder, limit: Option<Tick>| {
        while let Some((tick, entry)) =
            events.next_if(|(t, _)| limit.is_none_or(|limit| *t < limit))
        {
            b.advance(*tick).unwrap();
            match entry {
                Entry::Log(text) => b.log(text).unwrap(),
                Entry::Message {
                    from,
                    to,
                    name,
                    arrives,
                    fields: values,
                } => {
                    let index = b.message(from, to, name).unwrap();
                    // What arrives too late is lost.
                    let arrived = arrives.map(|after| Tick(tick.0 + after));
                    if let Some(arrived) = arrived.filter(|arrived| *arrived < end) {
                        b.arrive(index, arrived).unwrap();
                    }
                    fields.advance(Tick(messages)).unwrap();
                    fields.clear_group(name);
                    for (path, value) in values {
                        let id = fields.lookup(path).unwrap();
                        fields.set(id, value.clone()).unwrap();
                    }
                    messages += 1;
                }
            }
        }
    };
    for (tick, i, value) in all {
        events_before(&mut b, Some(tick));
        b.advance(tick).unwrap();
        assert_eq!(b.set(ids[i], value.clone()), Ok(SetOutcome::Changed));
    }
    events_before(&mut b, None);
    b.set_fields(fields.finish(Tick(messages)).unwrap());
    b.finish(end).unwrap()
}

/// The parts of a recording, for [`build`].
pub(crate) fn traces(w: &Recording) -> Vec<Vec<(Tick, Value)>> {
    w.ids().map(|id| w.trace(id).changes().to_vec()).collect()
}

/// The parts of a recording, for [`build`].
pub(crate) fn events(w: &Recording) -> Events {
    let entry = |event: &Event| match event {
        Event::Log(e) => Entry::Log(e.text.to_string()),
        Event::Message(i, m) => Entry::Message {
            from: m.from.to_string(),
            to: m.to.to_string(),
            name: m.name.to_string(),
            arrives: m.arrived.map(|tick| tick.0 - m.tick.0),
            fields: (w.message_fields(*i).into_iter())
                .map(|(decl, value)| (decl.path.to_string(), value.clone()))
                .collect(),
        },
    };
    Events {
        list: w.events().iter().map(|e| (e.tick(), entry(e))).collect(),
        fields: w.fields().to_vec(),
    }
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
        Edge::above(path, 1),
        Edge::below(path, 1),
        Edge::defined(path),
        Edge::undefined(path),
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

/// Fields of two messages, of several kinds.
fn field_decls() -> Vec<SignalDecl> {
    let decl = |path, kind| SignalDecl::new(SignalPath::new(path).unwrap(), kind);
    let int = Kind::Int {
        signed: false,
        bits: 8,
    };
    let mode = Kind::Enum {
        variants: vec!["fast".into(), "a b".into()],
    };
    let mut fields = vec![
        decl("open.position", int.clone()),
        decl("open.mode", mode),
        decl("open.ramp.up", Kind::Real { prec: 2 }),
        decl("ack.position", int),
    ];
    fields[0]
        .tolerance
        .set_from(Tick(0), Deviation::of_units(5));
    fields[2].unit = Some("ms".into());
    fields
}

/// A log entry or a message with some of its fields.
fn entry() -> impl Strategy<Value = Entry> {
    let text = prop::sample::select(vec!["x", "raised alarms.a: \"quoted\" = 1", "a -> b: c"]);
    let participant =
        || prop::sample::select(vec!["plc", "line.valve", "sig0", "grp.sig1", "sig2"]);
    let message = (
        participant(),
        participant(),
        prop::sample::select(vec!["open", "ack", "tick"]),
        vec(prop::option::of(0..3_i64), 4),
        // Most messages arrive at once.
        prop_oneof![3 => Just(Some(0)), 2 => (1..5_u64).prop_map(Some), 1 => Just(None)],
    );
    prop_oneof![
        text.prop_map(|t| Entry::Log(t.to_owned())),
        message.prop_map(|(from, to, name, values, arrives)| {
            let fields = (field_decls().iter().zip(values))
                .filter(|(decl, _)| decl.path.segments().next() == Some(name))
                .filter_map(|(decl, value)| {
                    let v = value?;
                    let value = match decl.kind {
                        Kind::Int { .. } => Value::Int(i128::from(v) * 4),
                        Kind::Enum { .. } => Value::Enum(u32::from(v == 0)),
                        _ => Value::Real(v * 50),
                    };
                    Some((decl.path.to_string(), value))
                })
                .collect();
            Entry::Message {
                from: from.to_owned(),
                to: to.to_owned(),
                name: name.to_owned(),
                arrives,
                fields,
            }
        }),
    ]
}

/// Arbitrary recordings with 0–4 signals of every kind, messages and log entries: before, between, at
/// and after the changes, and several at one tick.
pub(crate) fn recording() -> impl Strategy<Value = Recording> {
    (
        plain_recording(),
        vec((any::<Index>(), 0..2u64, entry()), 0..6),
    )
        .prop_map(|(w, entries)| {
            let Some(last) = w.end().0.checked_sub(1) else {
                return w;
            };
            let traces = traces(&w);
            let mut ticks: Vec<u64> = traces.iter().flatten().map(|(t, _)| t.0).collect();
            ticks.extend([0, last]);
            let mut sorted: Vec<(Tick, Entry)> = entries
                .into_iter()
                .map(|(near, gap, entry)| (Tick((near.get(&ticks) + gap).min(last)), entry))
                .collect();
            sorted.sort_by_key(|(tick, _)| *tick);
            // Only fields that occur are declared, as a recorder would.
            let mut fields = field_decls();
            fields.retain(|decl| {
                sorted.iter().any(|(_, entry)| match entry {
                    Entry::Message { fields, .. } => {
                        fields.iter().any(|(path, _)| path == decl.path.as_str())
                    }
                    Entry::Log(_) => false,
                })
            });
            let events = Events {
                list: sorted,
                fields,
            };
            build(
                w.timebase(),
                w.signals().to_vec(),
                &traces,
                &events,
                w.end(),
            )
        })
}

/// A recording, and the same with one event gone, repeated, later, or with another arrival or another value in a field.
pub(crate) fn recording_with_one_event_changed() -> impl Strategy<Value = (Recording, Recording)> {
    (recording(), any::<Index>(), 0..5u8).prop_filter_map("needs an event", |(w, pick, how)| {
        let mut events = events(&w);
        if events.list.is_empty() {
            return None;
        }
        let i = pick.index(events.list.len());
        match how {
            0 => drop(events.list.remove(i)),
            1 => events.list.insert(i, events.list[i].clone()),
            2 => {
                let limit = events.list.get(i + 1).map_or(w.end().0 - 1, |(t, _)| t.0);
                events.list[i].0 = Tick((events.list[i].0.0 + 1).min(limit));
            }
            3 => match &mut events.list[i] {
                (_, Entry::Log(text)) => text.push('?'),
                (sent, Entry::Message { arrives, .. }) => {
                    *arrives = match *arrives {
                        Some(after) if sent.0 + after + 1 < w.end().0 => Some(after + 1),
                        Some(_) => None,
                        None => Some(0),
                    }
                }
            },
            _ => match &mut events.list[i].1 {
                Entry::Log(text) => text.push('!'),
                Entry::Message { fields, .. } => match &mut fields.first_mut()?.1 {
                    Value::Int(v) => *v += 100,
                    Value::Enum(v) => *v = 1 - *v,
                    Value::Real(v) => *v += 1,
                    _ => return None,
                },
            },
        }
        let traces = traces(&w);
        let changed = build(
            w.timebase(),
            w.signals().to_vec(),
            &traces,
            &events,
            w.end(),
        );
        Some((w, changed))
    })
}

/// The signals and fields whose bits have names, if they are numbers without a tolerance.
pub(crate) fn with_registers(w: &Recording) -> Recording {
    let signal = Register::new().bit(0, "ready").field(1..=2, "mode").states(
        "state",
        [(0x85, 0x04, "On"), (0x85, 0x05, "a b"), (0x80, 0x80, "x")],
    );
    let names = |decls: &[SignalDecl], is_field: bool, register: &Register| {
        let named = decls.iter().filter(|decl| register.check(decl).is_ok());
        named
            .map(|decl| (is_field, decl.path.to_string(), register.clone()))
            .collect::<Vec<_>>()
    };
    let field = Register::new().states("state", [(1, 0, "even"), (3, 1, "one")]);
    let mut all = names(w.signals(), false, &signal);
    all.extend(names(w.fields(), true, &field));
    w.clone().with_registers(&all)
}

/// An option of a plot, which doesn't always fit the signal.
fn with_option(plot: Plot, signal: &str, kind: &Kind, option: u8, other: &str) -> Plot {
    match option {
        0 => plot.scale(signal, Scale::SymLog),
        1 => plot.interpolation(signal, Interpolation::Linear),
        2 => plot.reference(other, signal),
        5 => plot.range(signal, -3.0, 200.0),
        6 => plot.difference(signal),
        7 => plot.xy(signal, other),
        8 if *kind == Kind::Bool => plot.levels(signal, ["0", "1"]),
        8 => plot.levels(signal, ["Idle", "x", "Run"]),
        9 => plot.interpolation(signal, Interpolation::Stem),
        10 => plot.together([signal, other]),
        _ => plot.marker("it changes", Edge::change(signal)),
    }
}

/// A recording with a view of it: any selection of signals, all options, some of which don't fit.
#[allow(clippy::too_many_lines, reason = "one option after the other")]
pub(crate) fn recording_and_view() -> impl Strategy<Value = (Recording, View)> {
    let looks = vec((any::<Index>(), 0..12u8, any::<Index>()), 0..6);
    let others = vec((any::<Index>(), 0..4u8, any::<Index>()), 0..3);
    let edges = vec(
        (
            prop::sample::select(vec!["start", "a b", "x", ""]),
            0..3_u8,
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
            prop::sample::select(vec![
                "sig0",
                "sig0.state",
                "grp",
                "sig2",
                "sig2.mode",
                "missing",
            ]),
            0..3,
        )),
        prop::option::of(prop::sample::select(vec!["what it shows", "x", ""])),
        looks,
        edges,
        others,
    )
        .prop_map(|(w, signals, title, looks, edges, others)| {
            let w = with_registers(&w);
            let paths: Vec<String> = w.with_parts().map(|(_, path)| path.to_string()).collect();
            let mut plot = signals.map_or_else(Plot::all, Plot::of);
            let mut radix = None;
            if !w.signals().is_empty() {
                let path = |i: Index| i.get(&paths).as_str();
                for (signal, option, other) in looks {
                    let signal = path(signal);
                    if let 3 | 4 = option {
                        radix = Some((signal, [Radix::Hex, Radix::Bin][usize::from(option - 3)]));
                    } else {
                        let kind = &w.decl(w.lookup(signal).unwrap()).kind;
                        plot = with_option(plot, signal, kind, option, path(other));
                    }
                }
                for (label, form, [s1, e1, s2, e2]) in edges {
                    let edge = |s: Index, e| {
                        let path = path(s);
                        edge(path, &w.decl(w.lookup(path).unwrap()).kind, e)
                    };
                    let (from, to) = (edge(s1, e1), edge(s2, e2));
                    plot = match form {
                        0 => plot.marker(label, from),
                        1 => plot.ruler(label, from, to),
                        _ => plot.ruler_in(path(e1), label, from, to),
                    };
                }
            }
            // One in four shows the messages instead.
            let view = match (w.messages().len() + w.signals().len()) % 4 {
                3 => {
                    let has = |path: &&str| {
                        w.fields_recording()
                            .is_some_and(|f| f.lookup(path).is_some())
                    };
                    let states = ["ack.position.state"].into_iter().find(has);
                    let sequence = SequenceDiagram::all();
                    View::of(match states {
                        Some(field) => sequence.explain_states(field),
                        None => sequence,
                    })
                }
                _ => View::of(plot),
            };
            let mut view = view.explain("sig0", "the first signal");
            if !w.signals().is_empty() {
                let path = |i: Index| i.get(&paths).as_str();
                for (i, (signal, kind, other)) in others.into_iter().enumerate() {
                    let name = format!("other{i}");
                    view = match kind {
                        0 => view.also(&name, xy_plot(path(signal), path(other))),
                        1 => view.also(&name, SequenceDiagram::all()),
                        2 => view.also(&name, Plot::of([path(signal)])),
                        _ => view.also(
                            &name,
                            Plot::of([path(signal)]).xy(path(other), path(signal)),
                        ),
                    };
                }
            }
            if let Some(decl) = w.signals().first() {
                view = view.abbreviate(decl.path.as_str(), "s");
            }
            if w.fields()
                .iter()
                .any(|d| d.path.as_str() == "open.position")
            {
                view = view.radix("position", Radix::Hex);
            }
            if let Some((signal, radix)) = radix {
                view = view.radix(signal, radix);
            }
            if let Some(title) = title {
                view = view.title(title);
            }
            (w, view)
        })
}

/// Where a tolerance changes, counted from the first possible change of a value, its units, and hundredths of a percent. None,
/// one, or several.
const TOLERANCES: &[&[(u64, i64, u16)]] = &[
    &[],
    &[(0, 5, 0)],
    &[(0, 1, 0), (2, 0, 0), (4, 5, 0)],
    &[(3, 5, 0)],
    &[(0, 0, 250)],
    &[(0, 1, 2000), (2, 0, 2000), (4, 5, 0)],
];

/// Arbitrary recordings with 0–4 signals of every kind, without events.
fn plain_recording() -> impl Strategy<Value = Recording> {
    let signal = (
        kind(),
        prop::option::of(prop::sample::select(vec!["bar", "m s", "deg", "ms", ""])),
        prop::sample::select(TOLERANCES),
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
            let traces: Vec<_> = raw.into_iter().map(|r| canonical(base, r)).collect();
            let last = traces
                .iter()
                .filter_map(|t| t.last())
                .map(|(t, _)| t.0)
                .max();
            let end = last.map_or(0, |t| t + 1) + extra;
            let sections = |tolerance: &[(u64, i64, u16)]| -> Vec<(u64, Deviation)> {
                let from = |&(tick, units, hundredths): &(u64, i64, u16)| {
                    let deviation = Deviation { units, hundredths };
                    (if tick == 0 { 0 } else { base + tick }, deviation)
                };
                let sections = tolerance.iter().map(from);
                sections.filter(|(tick, _)| *tick < end).collect()
            };
            let decls: Vec<_> = (signals.into_iter().enumerate())
                .map(|(i, (k, unit, tolerance))| decl(i, k, unit, &sections(tolerance)))
                .collect();
            build(timebase, decls, &traces, &Events::default(), Tick(end))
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
    (text(), extra).prop_map(|(source, extra)| {
        let mut h = Header::default();
        h.source = source.map(Into::into);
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
        &events(w),
        w.end(),
    )
}

/// With everything that can be in the same plot. Some of it fits only some signals.
fn xy_plot(a: &str, b: &str) -> XyPlot {
    let plot = match (a.len() + b.len()) % 5 {
        0 => return XyPlot::of(a, b),
        1 => XyPlot::points_of(a, b, Symbol::Dot).points(b, a, Symbol::Circle),
        2 => XyPlot::of(a, b).path(b, a).points(a, a, Symbol::Cross),
        // Only if it has the unit of an angle.
        3 => return XyPlot::polar(a, b).range_y(-5.0, 20.0),
        _ => XyPlot::of(a, b).reference(a, a).points(b, b, Symbol::Dot),
    };
    if a < b {
        plot.window([-20.0, 30.0], [-3.0, 50.0])
    } else {
        plot
    }
}
