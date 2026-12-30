//! The writer: [`Snapshot`] → `.wave` text. See the [format docs](super) for the layout.
//!
//! Output is a pure function of the data: fixed header key order, signals in declaration order,
//! changes merged by tick and within a tick in declaration order. Reals are written from their
//! fixed-point integer, so no float formatting is involved anywhere.

use std::fmt::{self, Write};
use std::time::Duration;

use super::escape::write_escaped;
use super::{FORMAT_VERSION, Snapshot};
use crate::annotation::{Annotation, AnnotationKind, Edge};
use crate::recording::Recording;
use crate::signal::{Interpolation, Kind, Radix, Scale, SignalDecl};
use crate::time::Tick;
use crate::value::{Value, format_fixed};

/// Writes the whole file.
pub(super) fn write_snapshot(out: &mut impl Write, snapshot: &Snapshot) -> fmt::Result {
    let header = &snapshot.header;
    let w = &snapshot.recording;

    out.write_str("---\n")?;
    // The lowest version that has what the file uses, so older readers read what they can.
    let version = if !w.log().is_empty() {
        FORMAT_VERSION
    } else if !w.annotations().is_empty() {
        2
    } else {
        1
    };
    writeln!(out, "version: {version}")?;
    let optional = [
        ("source", header.source.as_deref()),
        ("expression", header.expression.as_deref()),
        ("description", w.description()),
    ];
    for (key, value) in optional {
        if let Some(value) = value {
            write_kv(out, key, value)?;
        }
    }
    write_kv(out, "time-unit", w.timebase().unit.as_str())?;
    if let Some(period) = w.timebase().period {
        write_kv(out, "period", &format_duration(period))?;
    }
    for (key, value) in header.extra() {
        write_kv(out, key, value)?;
    }
    out.write_str("---\n")?;

    for decl in w.signals() {
        write_decl(out, decl)?;
    }
    for annotation in w.annotations() {
        out.write_str(&annotation_line(w, annotation))?;
        out.write_char('\n')?;
    }
    out.write_char('\n')?;

    // Merge the per-signal traces and the log into one time-ordered list; the stable sort keeps
    // declaration order within a tick, and the log after the changes, in its order.
    let mut lines: Vec<(Tick, BodyItem)> = w
        .ids()
        .flat_map(|id| {
            let decl = w.decl(id);
            w.trace(id)
                .changes()
                .iter()
                .map(move |(tick, value)| (*tick, BodyItem::Change(decl, value)))
        })
        .collect();
    lines.extend(w.log().iter().map(|e| (e.tick, BodyItem::Log(&e.text))));
    lines.sort_by_key(|(tick, item)| (*tick, matches!(item, BodyItem::Log(_))));

    let mut current = None;
    for (tick, item) in lines {
        if current != Some(tick) {
            writeln!(out, "{tick}")?;
            current = Some(tick);
        }
        match item {
            BodyItem::Change(decl, value) => {
                write!(out, "  {}=", decl.path)?;
                write_value(out, decl, value)?;
            }
            BodyItem::Log(text) => write!(out, "  * {text}")?,
        }
        out.write_char('\n')?;
    }
    writeln!(out, "end {}", w.end())
}

/// A line under a tick.
enum BodyItem<'a> {
    Change(&'a SignalDecl, &'a Value),
    Log(&'a str),
}

/// `marker <label> <event>` or `ruler <label> <from> <to>`, without line break.
pub(crate) fn annotation_line(w: &Recording, annotation: &Annotation) -> String {
    let mut line = String::new();
    let (keyword, triggers) = match &annotation.kind {
        AnnotationKind::Marker(at) => ("marker", vec![at]),
        AnnotationKind::Ruler(from, to) => ("ruler", vec![from, to]),
    };
    line.push_str(keyword);
    line.push(' ');
    write_escaped(&mut line, &annotation.label).expect("writing to a String");
    for trigger in triggers {
        let decl = w.decl(trigger.id);
        let _ = write!(line, " {}", decl.path);
        match &trigger.edge {
            Edge::Rise => line.push_str(":rise"),
            Edge::Fall => line.push_str(":fall"),
            Edge::Change => line.push_str(":change"),
            Edge::Becomes(value) => {
                line.push('=');
                write_value(&mut line, decl, value).expect("writing to a String");
            }
        }
    }
    line
}

/// `key: value` with the value quoted as needed.
fn write_kv(out: &mut impl Write, key: &str, value: &str) -> fmt::Result {
    write!(out, "{key}: ")?;
    write_escaped(out, value)?;
    out.write_char('\n')
}

/// `signal <path> <kind> [params] [hints]`.
fn write_decl(out: &mut impl Write, decl: &SignalDecl) -> fmt::Result {
    write!(out, "signal {} {}", decl.path, decl.kind.keyword())?;
    match &decl.kind {
        Kind::Int { signed, bits } => write!(out, " {}{bits}", if *signed { 'i' } else { 'u' })?,
        Kind::Enum { variants } => {
            for label in variants {
                out.write_char(' ')?;
                write_escaped(out, label)?;
            }
        }
        Kind::Real { prec } => write!(out, " prec={prec}")?,
        Kind::Bool | Kind::Text => {}
    }
    if let Some(unit) = &decl.display.unit {
        out.write_str(" unit=")?;
        write_escaped(out, unit)?;
    }
    match decl.display.radix {
        Radix::Dec => {}
        Radix::Hex => out.write_str(" radix=hex")?,
        Radix::Bin => out.write_str(" radix=bin")?,
    }
    match decl.display.scale {
        Scale::Linear => {}
        Scale::SymLog => out.write_str(" scale=symlog")?,
    }
    match decl.display.interpolation {
        Interpolation::Step => {}
        Interpolation::Linear => out.write_str(" interp=linear")?,
    }
    if let Some(target) = &decl.display.guide {
        write!(out, " guide={target}")?;
    }
    if let Kind::Real { prec } = decl.kind {
        if decl.compare.tolerance != 0 {
            write!(out, " tol={}", format_fixed(decl.compare.tolerance, prec))?;
        }
    }
    out.write_char('\n')
}

/// A value in its file notation; the declaration supplies enum labels and real precision.
fn write_value(out: &mut impl Write, decl: &SignalDecl, value: &Value) -> fmt::Result {
    match value {
        Value::Undefined => out.write_char('x'),
        Value::Bool(b) => out.write_char(if *b { '1' } else { '0' }),
        Value::Int(i) => write!(out, "{i}"),
        Value::Enum(index) => {
            let Kind::Enum { variants } = &decl.kind else {
                unreachable!("recording invariant: enum values only on enum signals")
            };
            write_escaped(out, &variants[*index as usize])
        }
        Value::Real(v) => {
            let Kind::Real { prec } = decl.kind else {
                unreachable!("recording invariant: real values only on real signals")
            };
            out.write_str(&format_fixed(*v, prec))
        }
        Value::Text(text) => write_escaped(out, text),
    }
}

/// The largest unit that represents `d` exactly: `10ms`, `1500us`, `7ns`; zero is `0s`.
pub(crate) fn format_duration(d: Duration) -> String {
    let ns = d.as_nanos();
    for (unit, scale) in [("s", 1_000_000_000), ("ms", 1_000_000), ("us", 1_000)] {
        if ns % scale == 0 {
            return format!("{}{unit}", ns / scale);
        }
    }
    format!("{ns}ns")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::Event;
    use crate::format::Header;
    use crate::recording::arbitrary;
    use crate::{Radix, Recorder, Recording, Timebase};

    #[test]
    fn module_doc_example_is_accurate() {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let on = rec.bool("pump.on");
        let level = rec.int::<u8>("pump.level");
        let pressure = rec.real("pump.pressure", 2);
        let state = rec.enumeration("pump.state", ["Idle", "Run"]);
        rec.radix(level, Radix::Hex);
        rec.unit(pressure, "bar");
        rec.tolerance(pressure, 0.05);
        rec.describe("pump starts after 3 cycles");
        rec.marker("start", Event::rise("pump.on"));
        rec.ruler(
            "spin-up",
            Event::rise("pump.on"),
            Event::becomes("pump.state", "Run"),
        );
        for t in 0..10 {
            rec.tick(t);
            let running = t >= 3;
            rec.set(on, running);
            rec.set(level, 0);
            rec.set(pressure, if running { 1.5 } else { 0.0 });
            rec.set(state, if running { "Run" } else { "Idle" });
            if t == 3 {
                rec.log("set params.speed = 50, was 0");
            }
        }
        let mut snapshot = Snapshot::new(rec.finish());
        snapshot.header.source = Some("tests/pump.rs:42".into());

        // The first code block of the docs, without the comment markers.
        let docs: String = include_str!("../format.rs")
            .lines()
            .skip_while(|l| *l != "//! ```text")
            .skip(1)
            .take_while(|l| *l != "//! ```")
            .map(|l| l.trim_start_matches("//!").replacen(' ', "", 1) + "\n")
            .collect();
        assert_eq!(snapshot.to_string(), docs);
    }

    #[test]
    fn empty_recording() {
        let w = Recorder::new(Timebase::ticks()).finish();
        assert_eq!(
            Snapshot::new(w).to_string(),
            "---\nversion: 1\ntime-unit: tick\n---\n\nend @1\n"
        );
    }

    fn decl_lines(w: &Recording) -> Vec<String> {
        Snapshot::new(w.clone())
            .to_string()
            .lines()
            .filter(|l| l.starts_with("signal "))
            .map(String::from)
            .collect()
    }

    #[test]
    fn declarations() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.int::<i16>("a");
        rec.int::<u64>("b");
        let c = rec.real("c", 0);
        rec.text("d");
        rec.enumeration("e", ["Idle", "x", "a b", "k=v"]);
        rec.enumeration("f", [] as [&str; 0]);
        let g = rec.int::<u8>("g");
        rec.unit(c, "m s");
        rec.radix(g, Radix::Bin);
        assert_eq!(
            decl_lines(&rec.finish()),
            [
                "signal a int i16",
                "signal b int u64",
                r#"signal c real prec=0 unit="m s""#,
                "signal d text",
                r#"signal e enum Idle "x" "a b" "k=v""#,
                "signal f enum",
                "signal g int u8 radix=bin",
            ]
        );
    }

    #[test]
    fn values() {
        let mut rec = Recorder::new(Timebase::ticks());
        let flag = rec.bool("b");
        let big = rec.int::<i128>("i");
        let real = rec.real("r", 2);
        let text = rec.text("t");
        let state = rec.enumeration("e", [] as [&str; 0]);
        rec.set(flag, true);
        rec.set(big, i128::MIN);
        rec.set(real, -0.05);
        rec.set(text, "x");
        rec.set(state, "a b");
        rec.tick(1);
        rec.set_undefined(flag);
        rec.set(text, "");
        rec.set(state, "Störung");
        let text = Snapshot::new(rec.finish()).to_string();
        let body: Vec<_> = text.lines().skip_while(|l| !l.is_empty()).skip(1).collect();
        assert_eq!(
            body,
            [
                "@0",
                "  b=1",
                "  i=-170141183460469231731687303715884105728",
                "  r=-0.05",
                r#"  t="x""#,
                r#"  e="a b""#,
                "@1",
                "  b=x",
                r#"  t="""#,
                "  e=Störung",
                "end @2",
            ]
        );
    }

    #[test]
    fn within_a_tick_declaration_order_wins() {
        let mut rec = Recorder::new(Timebase::ticks());
        let a = rec.bool("a");
        let b = rec.bool("b");
        rec.set(b, true);
        rec.set(a, true);
        let text = Snapshot::new(rec.finish()).to_string();
        assert!(text.contains("@0\n  a=1\n  b=1\n"), "{text}");
    }

    #[test]
    fn header_order_and_quoting() {
        let mut header = Header {
            source: Some("tests/a b.rs:1".into()),
            expression: Some("multi\nline".into()),
            ..Header::default()
        };
        header.insert_extra("zeta", "1").unwrap();
        header.insert_extra("alpha", "").unwrap();
        let mut rec = Recorder::new(Timebase::ticks());
        rec.describe("what it shows");
        let snapshot = Snapshot {
            header,
            recording: rec.finish(),
        };
        let text = snapshot.to_string();
        let head: Vec<_> = text.lines().take(8).collect();
        assert_eq!(
            head,
            [
                "---",
                "version: 1",
                r#"source: "tests/a b.rs:1""#,
                r#"expression: "multi\nline""#,
                r#"description: "what it shows""#,
                "time-unit: tick",
                "zeta: 1",
                r#"alpha: """#,
            ]
        );
    }

    #[test]
    fn durations() {
        let cases = [
            (Duration::from_millis(10), "10ms"),
            (Duration::from_secs(2), "2s"),
            (Duration::from_micros(1500), "1500us"),
            (Duration::from_nanos(7), "7ns"),
            (Duration::from_nanos(1_000_001), "1000001ns"),
            (Duration::ZERO, "0s"),
        ];
        for (d, want) in cases {
            assert_eq!(format_duration(d), want, "{d:?}");
        }
        for period in [Duration::MAX, Duration::new(18_446_744_074, 1)] {
            let snapshot = Snapshot::new(Recorder::new(Timebase::cycles(period)).finish());
            assert_eq!(snapshot.to_string().parse(), Ok(snapshot));
        }
    }

    proptest! {
        /// Structural rules every written file follows.
        #[test]
        fn output_is_well_formed(snapshot in arbitrary::snapshot()) {
            let text = snapshot.to_string();
            prop_assert!(text.ends_with('\n'));
            prop_assert!(!text.contains(['\r', '\t']));
            let lines: Vec<_> = text.lines().collect();
            prop_assert_eq!(lines[0], "---");
            let close = 1 + lines[1..].iter().position(|l| *l == "---").unwrap();
            let blank = close + 1 + lines[close + 1..].iter().position(|l| l.is_empty()).unwrap();
            for line in &lines {
                prop_assert!(!line.ends_with(' '), "trailing space: {line:?}");
            }
            // Signals first, then markers and rulers.
            let annotations = lines[close + 1..blank]
                .iter()
                .position(|l| !l.starts_with("signal "))
                .map_or(blank, |i| close + 1 + i);
            for line in &lines[close + 1..annotations] {
                prop_assert!(line.starts_with("signal "), "{line:?}");
            }
            for line in &lines[annotations..blank] {
                prop_assert!(line.starts_with("marker ") || line.starts_with("ruler "), "{line:?}");
            }
            let (last, body) = lines[blank + 1..].split_last().unwrap();
            prop_assert!(last.starts_with("end @"), "{last:?}");
            for line in body {
                let tick = line.strip_prefix('@').is_some_and(|t| t.parse::<u64>().is_ok());
                let change = line.strip_prefix("  ").is_some_and(|c| c.contains('='));
                let log = line.strip_prefix("  * ").is_some_and(|t| !t.is_empty());
                prop_assert!(tick || change || log, "{line:?}");
            }
        }

        /// One changed value = exactly one changed line, and that line holds only this change
        /// (the guiding rule of the format). Counting lines alone would miss a writer that puts
        /// all changes of a tick on one line.
        #[test]
        fn one_change_is_one_line((w, signal, index, value) in arbitrary::recording_with_one_change()) {
            let decl = w.decl(signal);
            let mut expected = format!("  {}=", decl.path);
            write_value(&mut expected, decl, &value).unwrap();

            let before = Snapshot::new(w.clone()).to_string();
            let after = Snapshot::new(arbitrary::replace_value(&w, signal, index, value)).to_string();
            let before: Vec<_> = before.lines().collect();
            let after: Vec<_> = after.lines().collect();
            prop_assert_eq!(before.len(), after.len());
            let differing: Vec<_> = after.iter().zip(&before).filter(|(a, b)| a != b).collect();
            prop_assert_eq!(differing.len(), 1);
            prop_assert_eq!(*differing[0].0, expected.as_str());
        }
    }
}
