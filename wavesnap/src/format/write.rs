//! The writer: [`Snapshot`] → `.wave` text. See the [format docs](super) for the layout.
//!
//! Output is a pure function of the data: fixed header key order, signals and fields sorted by path,
//! changes merged by tick and within a tick sorted by path. Reals are written from their fixed-point
//! integer, so no float formatting is involved anywhere.

use std::fmt::{self, Write};

use super::escape::write_escaped;
use super::{FORMAT_VERSION, Snapshot};
use crate::recording::{Event, Message, Recording};
use crate::signal::{Kind, SignalDecl, SignalId};
use crate::time::Tick;
use crate::value::{Value, format_duration, format_fixed};

/// Writes the whole file.
pub(super) fn write_snapshot(out: &mut impl Write, snapshot: &Snapshot) -> fmt::Result {
    let header = &snapshot.header;
    let w = &snapshot.recording;

    out.write_str("---\n")?;
    writeln!(out, "version: {FORMAT_VERSION}")?;
    if let Some(source) = &header.source {
        write_kv(out, "source", source)?;
    }
    write_axis(out, w)?;
    for (key, value) in header.extra() {
        write_kv(out, key, value)?;
    }
    out.write_str("---\n")?;

    let ids = sorted_ids(w);
    let mut fields: Vec<&SignalDecl> = w.fields().iter().collect();
    fields.sort_by(|a, b| a.path.cmp(&b.path));
    for &id in &ids {
        write_decl(out, "signal", w.decl(id))?;
    }
    for decl in &fields {
        write_decl(out, "field", decl)?;
    }
    out.write_char('\n')?;

    // Merge the per-signal traces and the events into one time-ordered list; the stable sort keeps
    // the order of signals within a tick, and the events after the changes, in their order.
    let mut lines: Vec<(Tick, BodyItem)> = ids
        .iter()
        .flat_map(|&id| {
            let decl = w.decl(id);
            w.trace(id)
                .changes()
                .iter()
                .map(move |(tick, value)| (*tick, BodyItem::Change(decl, value)))
        })
        .collect();
    lines.extend((w.events().into_iter()).map(|e| (e.tick(), BodyItem::Event(e))));
    lines.sort_by_key(|(tick, item)| (*tick, matches!(item, BodyItem::Event(_))));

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
            BodyItem::Event(Event::Log(e)) => write!(out, "  * {}", e.text)?,
            BodyItem::Event(Event::Message(i, message)) => {
                out.write_str("  ")?;
                write_message(out, w, i, message)?;
            }
        }
        out.write_char('\n')?;
    }
    writeln!(out, "end {}", w.end())?;

    let mut first = true;
    if w.time_tolerance() > 0 {
        write!(out, "\ntolerance time {}\n", w.time_tolerance())?;
        first = false;
    }
    let signals = ids.iter().map(|&id| ("signal", w.decl(id)));
    for (what, decl) in signals.chain(fields.into_iter().map(|decl| ("field", decl))) {
        if let [(start, _), ..] = decl.tolerance.changes() {
            let text = |units: i64| decl.format_value(&Value::of_units(&decl.kind, units.into()));
            if first {
                out.write_char('\n')?;
                first = false;
            }
            write!(out, "tolerance {what} {}", decl.path)?;
            if *start > Tick(0) {
                write!(out, " {}", text(0))?;
            }
            for (tick, deviation) in decl.tolerance.changes() {
                match (tick, what) {
                    (Tick(0), _) => {}
                    (Tick(index), "field") => write!(out, " #{index}")?,
                    _ => write!(out, " {tick}")?,
                }
                let percent = deviation.percent_text();
                if deviation.units != 0 || percent.is_none() {
                    write!(out, " {}", text(deviation.units))?;
                }
                if let Some(percent) = percent {
                    write!(out, " {percent}")?;
                }
            }
            out.write_char('\n')?;
        }
    }
    Ok(())
}

/// What its ticks stand for.
fn write_axis(out: &mut impl Write, w: &Recording) -> fmt::Result {
    write_kv(out, "time-unit", w.timebase().unit.as_str())?;
    if let Some(period) = w.timebase().period {
        write_kv(out, "period", &format_duration(period))?;
    }
    if w.zero() > Tick(0) {
        write_kv(out, "zero", &w.zero().0.to_string())?;
    }
    if let Some(over) = w.over() {
        write_kv(out, "over", w.decl(over).path.as_str())?;
        if let Some(step) = w.step_text() {
            write_kv(out, "every", &step)?;
        }
    }
    Ok(())
}

/// `plc -> valve @32: open position=80 ramp=500`, with the fields sorted. Without the tick if it arrives at once.
pub(crate) fn write_message(
    out: &mut impl Write,
    w: &Recording,
    index: usize,
    message: &Message,
) -> fmt::Result {
    let Message { from, to, name, .. } = message;
    write!(out, "{from} -> {to}")?;
    match message.arrived {
        Some(tick) if tick == message.tick => {}
        Some(tick) => write!(out, " {tick}")?,
        None => out.write_str(" @never")?,
    }
    write!(out, ": {name}")?;
    let mut fields = w.message_fields(index);
    fields.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path));
    for (decl, value) in fields {
        write!(out, " {}=", &decl.path.as_str()[name.len() + 1..])?;
        write_value(out, decl, value)?;
    }
    Ok(())
}

/// All signals sorted by path. The order in which a test declares them is not data.
pub(super) fn sorted_ids(w: &Recording) -> Vec<SignalId> {
    let mut ids: Vec<SignalId> = w.ids().collect();
    ids.sort_by(|a, b| w.decl(*a).path.cmp(&w.decl(*b).path));
    ids
}

/// A line under a tick.
enum BodyItem<'a> {
    Change(&'a SignalDecl, &'a Value),
    Event(Event<'a>),
}

/// `key: value` with the value quoted as needed.
fn write_kv(out: &mut impl Write, key: &str, value: &str) -> fmt::Result {
    write!(out, "{key}: ")?;
    write_escaped(out, value)?;
    out.write_char('\n')
}

/// `signal <path> <kind> [params] [unit]`, or the same with `field`.
fn write_decl(out: &mut impl Write, what: &str, decl: &SignalDecl) -> fmt::Result {
    write!(out, "{what} {} {}", decl.path, decl.kind.keyword())?;
    match &decl.kind {
        Kind::Int { signed, bits } => write!(out, " {}{bits}", if *signed { 'i' } else { 'u' })?,
        Kind::Real { prec } => write!(out, " prec={prec}")?,
        Kind::Bool | Kind::Enum { .. } | Kind::Duration | Kind::Text => {}
    }
    if let Some(unit) = &decl.unit {
        out.write_str(" unit=")?;
        write_escaped(out, unit)?;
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
        Value::Duration(time) => out.write_str(&format_duration(*time)),
        Value::Text(text) => write_escaped(out, text),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::format::Header;
    use crate::recording::arbitrary;
    use crate::value::parse_duration;
    use crate::{Recorder, Recording, Timebase};

    #[test]
    fn module_doc_example_is_accurate() {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let on = rec.bool("pump.on");
        let level = rec.int::<u8>("pump.level");
        let pressure = rec.real("pump.pressure", 2);
        let state = rec.enumeration("pump.state", ["Idle", "Run"]);
        rec.unit(pressure, "bar");
        rec.tolerance(pressure, 0.05);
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
        rec.unit(c, "m s");
        assert_eq!(
            decl_lines(&rec.finish()),
            [
                "signal a int i16",
                "signal b int u64",
                r#"signal c real prec=0 unit="m s""#,
                "signal d text",
                "signal e enum",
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
                r#"  e="a b""#,
                "  i=-170141183460469231731687303715884105728",
                "  r=-0.05",
                r#"  t="x""#,
                "@1",
                "  b=x",
                "  e=Störung",
                r#"  t="""#,
                "end @2",
            ]
        );
    }

    #[test]
    fn the_order_of_declarations_is_not_in_the_file() {
        let record = |paths: [&str; 3]| {
            let mut rec = Recorder::new(Timebase::ticks());
            for path in paths {
                let signal = rec.real(path, 1);
                rec.tolerance(signal, 0.5);
                rec.set(signal, 1.0);
            }
            Snapshot::new(rec.finish()).to_string()
        };
        let text = record(["b", "a.b", "c"]);
        assert_eq!(text, record(["a.b", "c", "b"]));
        let (_, rest) = text.split_once("signal ").unwrap();
        assert_eq!(
            rest,
            "a.b real prec=1\nsignal b real prec=1\nsignal c real prec=1\n\n\
             @0\n  a.b=1.0\n  b=1.0\n  c=1.0\nend @1\n\n\
             tolerance signal a.b 0.5\ntolerance signal b 0.5\ntolerance signal c 0.5\n"
        );
    }

    #[test]
    fn header_order_and_quoting() {
        let mut header = Header {
            source: Some("tests/a b.rs:1".into()),
            ..Header::default()
        };
        header.insert_extra("zeta", "multi\nline").unwrap();
        header.insert_extra("alpha", "").unwrap();
        let rec = Recorder::new(Timebase::ticks());
        let snapshot = Snapshot {
            header,
            recording: rec.finish(),
        };
        let text = snapshot.to_string();
        let head: Vec<_> = text.lines().take(6).collect();
        assert_eq!(
            head,
            [
                "---",
                "version: 1",
                r#"source: "tests/a b.rs:1""#,
                "time-unit: tick",
                r#"zeta: "multi\nline""#,
                r#"alpha: """#,
            ]
        );
    }

    #[test]
    fn durations() {
        let cases = [
            (Duration::from_millis(10), "10ms"),
            (Duration::from_secs(2), "2s"),
            (Duration::from_micros(1500), "1.5ms"),
            (Duration::from_millis(1990), "1.99s"),
            (Duration::from_nanos(7), "7ns"),
            (Duration::from_nanos(1_000_001), "1.000001ms"),
            (Duration::ZERO, "0s"),
        ];
        for (d, want) in cases {
            assert_eq!(format_duration(d), want, "{d:?}");
            assert_eq!(parse_duration(want), Some(d));
        }
        for period in [Duration::MAX, Duration::new(18_446_744_074, 1)] {
            let snapshot = Snapshot::new(Recorder::new(Timebase::cycles(period)).finish());
            assert_eq!(snapshot.to_string().parse(), Ok(snapshot));
        }
    }

    #[test]
    fn what_is_no_duration() {
        for text in [
            "",
            "5",
            "ms",
            ".5s",
            "1.s",
            "-1s",
            "1 ms",
            "1.5ns",
            "0.0000000001s",
            "1min",
        ] {
            assert_eq!(parse_duration(text), None, "{text}");
        }
        for (text, nanos) in [("1500ms", 1_500_000_000), ("0.50us", 500), ("7.0ns", 7)] {
            assert_eq!(parse_duration(text), Some(Duration::from_nanos(nanos)));
        }
    }

    proptest! {
        #[test]
        fn durations_have_one_spelling(nanos in any::<u64>(), digits in 0_u32..20) {
            let time = Duration::from_nanos(nanos / 10_u64.pow(digits));
            prop_assert_eq!(parse_duration(&format_duration(time)), Some(time));
        }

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
            for line in &lines[close + 1..blank] {
                prop_assert!(line.starts_with("signal ") || line.starts_with("field "), "{line:?}");
            }
            // The body, then the tolerances after another blank line.
            let end = lines.iter().position(|l| l.starts_with("end @")).unwrap();
            if let Some((blank, tolerances)) = lines[end + 1..].split_first() {
                prop_assert!(blank.is_empty() && !tolerances.is_empty());
                for line in tolerances {
                    let rest = line.strip_prefix("tolerance ").unwrap_or_default();
                    prop_assert!(rest.starts_with("signal ") || rest.starts_with("field "), "{line:?}");
                }
            }
            for line in &lines[blank + 1..end] {
                let tick = line.strip_prefix('@').is_some_and(|t| t.parse::<u64>().is_ok());
                let change = line.strip_prefix("  ").is_some_and(|c| c.contains('='));
                let log = line.strip_prefix("  * ").is_some_and(|t| !t.is_empty());
                let message = line.split_once(": ").is_some_and(|(who, _)| who.contains(" -> "));
                prop_assert!(tick || change || log || message, "{line:?}");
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
