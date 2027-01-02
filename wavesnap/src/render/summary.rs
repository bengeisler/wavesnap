//! The lines below a drawing of differences: which signals differ, and where. They are made from the
//! data alone, so they also name what a view leaves out and what is too small to see.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::ops::Range;

use super::plot::{
    TimeLabels, arrival_text, kind_text, log_line, message_text, one_line, quoted, same_type,
    timebase_text, value_text,
};
use super::sides::Sides;
use super::table::Mark;
use crate::diff::{Change, Diff, MessageDiff, Note, deviations, field_name};
use crate::recording::Recording;
use crate::recording::over::Reach;
use crate::signal::{Kind, SignalId, SignalPath};
use crate::time::{Tick, Timebase};
use crate::value::{Value, format_fixed};
use crate::view::Radix;

/// A line names at most this many stretches.
const MAX_SPANS: usize = 5;

/// A picture lists at most this many messages that differ.
const MAX_MESSAGES: usize = 20;

/// How the line starts that names what differs, but isn't in the picture at all: signals and messages.
pub(super) const ELSEWHERE: &str = "also differs, not in this picture: ";

/// It names at most this many.
const MAX_SIGNALS: usize = 20;

/// The signals with other values that aren't `in_picture`. The one on the x-axis is always there.
pub(super) fn not_in_picture<'a>(
    new: &Recording,
    diff: &'a Diff,
    in_picture: &HashSet<&str>,
) -> Vec<&'a str> {
    let axis = new.over().map(|id| new.decl(id).path.as_str());
    let differs = diff.signals.iter().filter(
        |signal| matches!(&signal.change, Change::Changed { spans, .. } if !spans.is_empty()),
    );
    let paths = differs.map(|signal| signal.path.as_str());
    paths
        .filter(|path| !in_picture.contains(path) && axis != Some(*path))
        .collect()
}

/// What the picture itself shows of a difference.
#[derive(Debug, Default, Clone)]
pub(super) struct Visible<'a> {
    /// Paths of signals that say all about their differences.
    pub(super) signals: HashSet<&'a str>,
    /// Paths of those that aren't in the picture. They only have a common line, as times alone say little.
    pub(super) elsewhere: Vec<&'a str>,
    /// Positions in [`Diff::messages`].
    pub(super) messages: HashSet<usize>,
    /// Those that aren't in the picture. They are in the common line as well: after one that comes later, all others do too.
    pub(super) messages_elsewhere: HashSet<usize>,
    /// Whether there are log entries that aren't in the picture.
    pub(super) has_log_elsewhere: bool,
    /// The end of the recording.
    pub(super) end: bool,
}

/// Everything in `diff(old, new)` except for log entries, at least one line per differing signal. Where the values of the
/// signals in `visible` differ is left out, as the picture shows it, and so are its messages.
pub(super) fn summary(
    old: &Recording,
    new: &Recording,
    diff: &Diff,
    visible: &Visible,
    labels: &TimeLabels,
    sides: &Sides,
) -> Vec<String> {
    let [missing, extra] = [true, false].map(|is_old| sides.alone(is_old));
    let mut lines = Vec::new();
    for signal in &diff.signals {
        let path = signal.path.as_str();
        match &signal.change {
            Change::Extra => lines.push(format!("{path}: {extra}")),
            Change::Missing => lines.push(format!("{path}: {missing}")),
            Change::Changed { kind, unit, spans } => {
                lines.extend(declaration(path, kind.as_ref(), unit.as_ref(), sides));
                let is_shown = visible.signals.contains(path) || visible.elsewhere.contains(&path);
                if !spans.is_empty() && !is_shown {
                    let most = match unit {
                        None => largest_difference(old, new, path, spans),
                        Some(_) => None,
                    };
                    let most = most.map_or_else(String::new, |m| format!(" (by at most {m})"));
                    lines.push(format!("{path}: differs {}{most}", places(labels, spans)));
                }
            }
        }
    }
    lines.extend(elsewhere(old, new, diff, visible));
    let is_shown = |i| visible.messages.contains(&i) || visible.messages_elsewhere.contains(&i);
    let all_visible = (0..diff.messages.len()).all(is_shown);
    // If all messages are shown, so is every field that has a value.
    let in_messages = |w: &Recording, path: &str| {
        let has = |i| {
            w.message_fields(i)
                .iter()
                .any(|(d, _)| d.path.as_str() == path)
        };
        all_visible && !diff.messages.is_empty() && (0..w.messages().len()).any(has)
    };
    for field in &diff.fields {
        let name = field.path.as_str();
        let path = format!("field {name}");
        match &field.change {
            Change::Extra if in_messages(new, name) => {}
            Change::Missing if in_messages(old, name) => {}
            Change::Extra => lines.push(format!("{path}: {extra}")),
            Change::Missing => lines.push(format!("{path}: {missing}")),
            Change::Changed { kind, unit, .. } => {
                lines.extend(declaration(&path, kind.as_ref(), unit.as_ref(), sides));
            }
        }
    }
    let hidden = || (diff.messages.iter().zip(0..)).filter(|(_, i)| !is_shown(*i));
    let messages = hidden().map(|(m, _)| message(old, new, m, labels, sides));
    lines.extend(messages.take(MAX_MESSAGES));
    if let Some(more @ 1..) = hidden().count().checked_sub(MAX_MESSAGES) {
        lines.push(format!("and {more} more messages that differ"));
    }
    if let Some((from, to)) = diff.end.filter(|_| !visible.end) {
        let (from, to) = (labels.whole(from), labels.whole(to));
        lines.push(format!("end: {}", sides.both(&from, &to)));
    }
    lines.extend(diff.notes.iter().map(|note| note_text(note, labels, sides)));
    lines
}

/// The line that names what isn't in the picture.
fn elsewhere(old: &Recording, new: &Recording, diff: &Diff, visible: &Visible) -> Option<String> {
    let mut names: Vec<String> = (visible.elsewhere.iter().take(MAX_SIGNALS))
        .map(|path| (*path).to_owned())
        .collect();
    if let Some(more @ 1..) = visible.elsewhere.len().checked_sub(MAX_SIGNALS) {
        names.push(format!("{more} more signals"));
    }
    let messages = (diff.messages.iter().zip(0..))
        .filter(|(_, i)| visible.messages_elsewhere.contains(i))
        .map(|(message, _)| match message {
            MessageDiff::Missing(i) => &old.messages()[*i],
            MessageDiff::Extra(j) | MessageDiff::Changed { actual: j, .. } => &new.messages()[*j],
        });
    let mut who: Vec<&str> = Vec::new();
    for name in messages.flat_map(|message| [&*message.from, &*message.to]) {
        if !who.contains(&name) {
            who.push(name);
        }
    }
    match who[..] {
        [] => {}
        [one, other] => names.push(format!("messages between {one} and {other}")),
        _ => names.push("messages".to_owned()),
    }
    if visible.has_log_elsewhere {
        names.push("log".to_owned());
    }
    (!names.is_empty()).then(|| format!("{ELSEWHERE}{}", names.join(", ")))
}

/// A line each for another kind and another unit, given as `(old, new)`.
#[allow(clippy::type_complexity, reason = "as in `Change`")]
fn declaration(
    path: &str,
    kind: Option<&(Kind, Kind)>,
    unit: Option<&(Option<Box<str>>, Option<Box<str>>)>,
    sides: &Sides,
) -> Vec<String> {
    let kind = kind.map(|(from, to)| {
        let (from, to) = (kind_text(from), kind_text(to));
        format!("{path}: kind {}", sides.both(&from, &to))
    });
    let unit = unit.map(|(from, to)| {
        let text =
            |unit: &Option<Box<str>>| unit.as_deref().map_or_else(|| "none".to_owned(), quoted);
        format!("{path}: unit {}", sides.both(&text(from), &text(to)))
    });
    kind.into_iter().chain(unit).collect()
}

/// `plc -> valve: open at 300 ms: ramp 500 → 700 ms`.
fn message(
    old: &Recording,
    new: &Recording,
    diff: &MessageDiff,
    labels: &TimeLabels,
    sides: &Sides,
) -> String {
    let line = |w: &Recording, i: usize| {
        log_line(labels, w.messages()[i].tick, &message_text(labels, w, i))
    };
    match diff {
        MessageDiff::Missing(i) => format!("message {}{}", sides.before(Mark::Gone), line(old, *i)),
        MessageDiff::Extra(j) => format!("message {}{}", sides.before(Mark::New), line(new, *j)),
        MessageDiff::Changed {
            expected: i,
            actual: j,
            fields,
        } => {
            let (before, now) = (&old.messages()[*i], &new.messages()[*j]);
            let mut text = format!(
                "{} -> {}: {} at {}",
                now.from,
                now.to,
                now.name,
                labels.point(now.tick)
            );
            if before.tick != now.tick {
                let was = labels.point(before.tick);
                let _ = if sides.are_named() {
                    write!(text, " ({} at {was})", sides.name(true))
                } else {
                    write!(text, " (was at {was})")
                };
            }
            if before.time_on_way() != now.time_on_way() {
                text += &arrival_text(labels, now);
                let was = match before.arrived {
                    Some(tick) => format!("at {}", labels.point(tick)),
                    None => "never".to_owned(),
                };
                let _ = if sides.are_named() {
                    write!(text, " ({} {was})", sides.name(true))
                } else {
                    write!(text, " (was {was})")
                };
            }
            let value = |w: &Recording, index: usize, name: &str| {
                (w.message_fields(index).into_iter())
                    .find(|(decl, _)| field_name(decl) == name)
                    .map_or_else(
                        || "none".to_owned(),
                        |(decl, value)| value_text(decl, Radix::Dec, value),
                    )
            };
            for (k, name) in fields.iter().enumerate() {
                let sign = if k == 0 { ':' } else { ',' };
                let (a, b) = (value(old, *i, name), value(new, *j, name));
                let _ = write!(text, "{sign} {name} {}", sides.both(&a, &b));
            }
            text
        }
    }
}

/// `110–130 ms, 180–240 ms`. Without a period, the ticks that differ: `tick 3, ticks 7–9`.
fn places(labels: &TimeLabels, spans: &[Range<Tick>]) -> String {
    let shown: Vec<String> = spans
        .iter()
        .take(MAX_SPANS)
        .map(|s| labels.stretch(s))
        .collect();
    let text = shown.join(", ");
    match spans.split_at_checked(MAX_SPANS) {
        Some((_, [more @ .., last])) => {
            let last = labels.stretch(last);
            format!("{text} and {} more, the last at {last}", more.len() + 1)
        }
        _ => text,
    }
}

/// The line for a signal of `new` whose values aren't the same, but nowhere differ by more than the
/// tolerance.
pub(super) fn within_tolerance(
    old: &Recording,
    new: &Recording,
    diff: &Diff,
    id: SignalId,
) -> Option<String> {
    let decl = new.decl(id);
    let is_exact = decl.tolerance.is_zero() && Reach::new(old, new).is_none();
    if is_exact || diff.signals.iter().any(|s| s.path == decl.path) {
        return None;
    }
    let path = decl.path.as_str();
    let spans = deviations((old, old.lookup(path)?), (new, id));
    if spans.is_empty() {
        return None;
    }
    let most = largest_difference(old, new, path, &spans);
    let most = most.map_or_else(String::new, |m| format!(" (by at most {m})"));
    Some(format!("{path}: differs within the tolerance{most}"))
}

/// The largest difference between the values of the signal within `spans`, with its unit. `None` if
/// it isn't a number everywhere, or an int without a tolerance: that may be a step or a status word,
/// where a distance means nothing.
pub(crate) fn largest_difference(
    old: &Recording,
    new: &Recording,
    path: &str,
    spans: &[Range<Tick>],
) -> Option<String> {
    let (o, n) = (old.lookup(path)?, new.lookup(path)?);
    let (old_decl, new_decl) = (old.decl(o), new.decl(n));
    let exact_int = matches!(new_decl.kind, Kind::Int { .. }) && new_decl.tolerance.is_zero();
    if exact_int || !same_type(old_decl, new_decl) {
        return None;
    }
    let (old_prec, new_prec) = (old_decl.kind.decimals()?, new_decl.kind.decimals()?);
    let digits = old_prec.max(new_prec);
    // Fits: i64 times at most 10⁹.
    let scaled = |value: &Value, prec: u8| match value {
        Value::Int(v) => Some(*v),
        Value::Duration(_) => value.units(),
        Value::Real(v) => Some(i128::from(*v) * 10_i128.pow(u32::from(digits - prec))),
        _ => None,
    };
    let mut most = 0;
    for span in spans {
        // Values only change at the changes of either recording.
        let changes = [old.trace(o).changes(), new.trace(n).changes()]
            .into_iter()
            .flat_map(|changes| {
                let from = changes.partition_point(|(t, _)| *t <= span.start);
                let to = changes.partition_point(|(t, _)| *t < span.end);
                &changes[from..to]
            })
            .map(|(t, _)| *t);
        for t in changes.chain([span.start]) {
            let a = scaled(old.value_at(o, t), old_prec)?;
            let b = scaled(new.value_at(n, t), new_prec)?;
            most = most.max(a.abs_diff(b));
        }
    }
    if new_decl.kind == Kind::Duration {
        return Some(new_decl.format_value(&Value::of_units(
            &Kind::Duration,
            i128::try_from(most).ok()?,
        )));
    }
    let number = match digits {
        0 => most.to_string(),
        _ => format_fixed(i64::try_from(most).ok()?, digits),
    };
    Some(match &new_decl.unit {
        Some(unit) => format!("{number} {}", one_line(unit)),
        None => number,
    })
}

fn note_text(note: &Note, labels: &TimeLabels, sides: &Sides) -> String {
    match note {
        Note::Timebase {
            expected: old,
            actual: new,
        } => {
            let text = |t: &Timebase| timebase_text(*t);
            format!("timebase: {}", sides.both(&text(old), &text(new)))
        }
        Note::Zero { expected, actual } => {
            let (was, is) = (labels.length(expected.0), labels.length(actual.0));
            format!("time before the trigger: {}", sides.both(&was, &is))
        }
        Note::Over {
            expected: old,
            actual: new,
        } => {
            let text = |path: &Option<SignalPath>| {
                path.as_ref()
                    .map_or_else(|| "time".to_owned(), ToString::to_string)
            };
            format!("compared over: {}", sides.both(&text(old), &text(new)))
        }
        Note::Points {
            over,
            missing,
            extra,
        } => {
            let count = |n: &usize, what: &str| {
                let points = if *n == 1 { "point" } else { "points" };
                (*n > 0).then(|| format!("{n} {points} {what}"))
            };
            let only = if sides.are_named() {
                [true, false].map(|is_old| sides.alone(is_old))
            } else {
                ["missing", "extra"].map(str::to_owned)
            };
            let counts = [count(missing, &only[0]), count(extra, &only[1])];
            let counts: Vec<String> = counts.into_iter().flatten().collect();
            format!("{over}: {}", counts.join(", "))
        }
        Note::LogOrder => "log entries reordered".to_owned(),
        Note::EventOrder => "messages and log entries reordered".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::diff::tests::pair;
    use crate::{Recorder, diff};

    fn lines(old: &Recording, new: &Recording) -> Vec<String> {
        let labels = TimeLabels::new(new.timebase(), old.end().max(new.end()));
        let visible = Visible::default();
        summary(
            old,
            new,
            &diff(old, new),
            &visible,
            &labels,
            &Sides::default(),
        )
    }

    /// A list of times says little if one can't see the signal.
    #[test]
    fn signals_that_are_not_in_the_picture() {
        let record = |on: bool, count: usize| {
            let mut rec = Recorder::new(Timebase::ticks());
            for i in 0..count {
                let signal = rec.bool(&format!("s{i}"));
                rec.set(signal, on);
            }
            rec.finish()
        };
        let line = |count, shown: &[&str]| {
            let (old, new) = (record(false, count), record(true, count));
            let (d, labels) = (diff(&old, &new), TimeLabels::new(new.timebase(), new.end()));
            let visible = Visible {
                elsewhere: not_in_picture(&new, &d, &shown.iter().copied().collect()),
                ..Visible::default()
            };
            summary(&old, &new, &d, &visible, &labels, &Sides::default())
        };
        assert_eq!(
            line(3, &["s1"]),
            [
                "s1: differs tick 0",
                "also differs, not in this picture: s0, s2"
            ]
        );
        let many = line(23, &[]);
        assert!(
            many.len() == 1 && many[0].ends_with(", s19, 3 more signals"),
            "{many:?}"
        );
    }

    /// `temp` in °C with `values` per tick, 100 ms each.
    fn temp(prec: u8, tolerance: f64, values: &[f64]) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(100)));
        let temp = rec.real("temp", prec);
        rec.unit(temp, "°C");
        rec.tolerance(temp, tolerance);
        for (t, v) in (0..).zip(values) {
            rec.tick(t);
            rec.set(temp, *v);
        }
        rec.finish()
    }

    #[test]
    fn where_and_by_how_much() {
        let old = temp(1, 0.0, &[36.0, 36.0, 36.0, 36.0, 36.0, 36.0]);
        let new = temp(1, 0.0, &[36.0, 36.2, 35.5, 36.0, 36.0, 35.9]);
        assert_eq!(
            lines(&old, &new),
            ["temp: differs 100–300 ms, 500–600 ms (by at most 0.5 °C)"]
        );
        // The first tick of a stretch counts, and so does the last change in it.
        let new = temp(1, 0.0, &[37.0, 36.1, 36.1, 36.2, 36.0, 36.0]);
        assert_eq!(
            lines(&old, &new),
            ["temp: differs 0–400 ms (by at most 1.0 °C)"]
        );
        let new = temp(1, 0.0, &[36.1, 36.1, 36.1, 37.0, 36.0, 36.0]);
        assert_eq!(
            lines(&old, &new),
            ["temp: differs 0–400 ms (by at most 1.0 °C)"]
        );
        // With another precision, exactly.
        let new = temp(2, 0.0, &[36.0, 36.25, 36.0, 36.0, 36.0, 36.0]);
        assert_eq!(
            lines(&old, &new),
            [
                "temp: kind real prec=1 → real prec=2",
                "temp: differs 100–200 ms (by at most 0.25 °C)"
            ]
        );
    }

    #[test]
    fn only_what_both_have_is_compared() {
        let old = temp(1, 0.0, &[36.0, 36.0, 36.0]);
        let new = temp(1, 0.0, &[36.0, 36.0, 36.5, 40.0]);
        assert_eq!(
            lines(&old, &new),
            [
                "temp: differs 200–300 ms (by at most 0.5 °C)",
                "end: 300 ms → 400 ms"
            ]
        );
    }

    #[test]
    fn values_within_the_tolerance_do_not_differ() {
        let old = temp(1, 0.2, &[36.0, 36.0, 36.0]);
        assert_eq!(lines(&old, &temp(1, 0.2, &[36.0, 36.2, 35.8])), [""; 0]);
        assert_eq!(
            lines(&old, &temp(1, 0.2, &[36.0, 36.2, 35.7])),
            ["temp: differs 200–300 ms (by at most 0.3 °C)"]
        );
    }

    #[test]
    fn ticks_without_a_period() {
        let record = |on: &[u64], end: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let id = rec.bool("on");
            for t in 0..end {
                rec.tick(t);
                rec.set(id, on.contains(&t));
            }
            rec.finish()
        };
        let off = record(&[], 20);
        assert_eq!(
            lines(&off, &record(&[3, 7, 8, 9], 20)),
            ["on: differs tick 3, ticks 7–9"]
        );
        assert_eq!(
            lines(&off, &record(&[1, 3, 5, 7, 9], 20)),
            ["on: differs tick 1, tick 3, tick 5, tick 7, tick 9"]
        );
        assert_eq!(
            lines(&off, &record(&[1, 3, 5, 7, 9, 11, 13, 14], 20)),
            [
                "on: differs tick 1, tick 3, tick 5, tick 7, tick 9 and 2 more, the last at ticks 13–14"
            ]
        );
        assert_eq!(lines(&off, &record(&[], 25)), ["end: 20 ticks → 25 ticks"]);
    }

    #[test]
    fn differences_that_are_no_numbers() {
        let record = |f: &dyn Fn(&mut Recorder)| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.tick(1);
            f(&mut rec);
            rec.tick(3);
            rec.finish()
        };
        let int = |unit: Option<&'static str>, value: Option<u64>| {
            record(&move |rec| {
                let n = rec.int::<u64>("n");
                if let Some(unit) = unit {
                    rec.unit(n, unit);
                }
                if let Some(value) = value {
                    rec.set(n, value);
                }
            })
        };
        let bool = record(&|rec| {
            let n = rec.bool("n");
            rec.set(n, true);
        });
        // A value that isn't always there, another unit, another kind.
        assert_eq!(
            lines(&int(None, None), &int(None, Some(5))),
            ["n: differs ticks 1–3"]
        );
        assert_eq!(
            lines(&int(None, Some(5)), &int(Some("bar"), Some(7))),
            ["n: unit none → bar", "n: differs ticks 1–3"]
        );
        assert_eq!(
            lines(&int(None, Some(1)), &bool),
            ["n: kind int u64 → bool", "n: differs ticks 1–3"]
        );
        // An int may be a step number, unless it has a tolerance.
        assert_eq!(
            lines(&int(None, Some(0)), &int(None, Some(5))),
            ["n: differs ticks 1–3"]
        );
        let raw = record(&|rec| {
            let n = rec.int::<u64>("n");
            rec.tolerance(n, 1);
            rec.set(n, u64::MAX);
        });
        assert_eq!(
            lines(&int(None, Some(0)), &raw),
            ["n: differs ticks 1–3 (by at most 18446744073709551615)"]
        );
        // An int is never equal to a real, not even 5 to 5.0.
        let real = record(&|rec| {
            let n = rec.real("n", 1);
            rec.set(n, 5.0);
        });
        assert_eq!(
            lines(&int(None, Some(5)), &real),
            ["n: kind int u64 → real prec=1", "n: differs ticks 1–3"]
        );
        let none = record(&|_| ());
        assert_eq!(lines(&none, &bool), ["n: added"]);
        assert_eq!(lines(&bool, &none), ["n: removed"]);
    }

    #[test]
    fn messages_say_what_changed() {
        let record = |ramp: u16, opened: u64, closed: bool, count: u8| {
            let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(10)));
            rec.tick(30);
            rec.message_with("plc", "valve", "open", &ramp, |s, ramp| {
                s.field("ramp", *ramp).unit("ms");
            });
            rec.tick(opened);
            rec.message("valve", "plc", "opened");
            rec.tick(200);
            rec.message("valve", "plc", if closed { "closed" } else { "fault" });
            for i in 0..count {
                rec.tick(201 + u64::from(i));
                rec.message("a", "b", "c");
            }
            rec.tick(300);
            rec.finish()
        };
        let old = record(500, 90, true, 0);
        assert_eq!(
            lines(&old, &record(700, 110, false, 0)),
            [
                "plc -> valve: open at 300 ms: ramp 500 → 700",
                "valve -> plc: opened at 1100 ms (was at 900 ms)",
                "message - 2000 ms  valve -> plc: closed",
                "message + 2000 ms  valve -> plc: fault",
            ]
        );
        let many = lines(&old, &record(500, 90, true, 25));
        assert_eq!(many.len(), 21);
        assert_eq!(many[20], "and 5 more messages that differ");
        assert_eq!(lines(&old, &record(500, 90, true, 20)).len(), 20);
    }

    #[test]
    fn messages_say_when_they_arrive() {
        let record = |arrives: Option<u64>, name: &str| {
            let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(10)));
            let sent = rec.send("plc", "valve", name);
            if let Some(tick) = arrives {
                rec.tick(tick);
                rec.arrive(sent);
            }
            rec.tick(9);
            rec.finish()
        };
        let (soon, late, never) = (Some(2), Some(5), None);
        let changed = |a, b| lines(&record(a, "open"), &record(b, "open"));
        let open = "plc -> valve: open at 0 ms";
        assert_eq!(
            changed(soon, late),
            [format!("{open}, arrives at 50 ms (was at 20 ms)")]
        );
        assert_eq!(
            changed(soon, never),
            [format!("{open}, never arrives (was at 20 ms)")]
        );
        assert_eq!(
            changed(never, late),
            [format!("{open}, arrives at 50 ms (was never)")]
        );
        assert_eq!(
            lines(&record(soon, "open"), &record(never, "close")),
            [
                "message - 0 ms  plc -> valve: open, arrives at 20 ms",
                "message + 0 ms  plc -> valve: close, never arrives",
            ]
        );
    }

    /// A field that is only in one recording has a line, unless the arrows show it.
    #[test]
    fn fields_say_what_changed() {
        let record = |field: Option<Option<u8>>| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.message("a", "b", "other");
            rec.message_with("a", "b", "m", &field, |s, field| {
                if let Some(value) = field {
                    s.field("x", *value);
                }
            });
            rec.finish()
        };
        let (without, with, empty) = (record(None), record(Some(Some(1))), record(Some(None)));
        let shown = |old: &Recording, new: &Recording, messages: &[usize]| {
            let visible = Visible {
                messages: messages.iter().copied().collect(),
                ..Visible::default()
            };
            let labels = TimeLabels::new(new.timebase(), new.end());
            summary(
                old,
                new,
                &diff(old, new),
                &visible,
                &labels,
                &Sides::default(),
            )
        };
        let changed = "a -> b: m at tick 0: x none → 1";
        assert_eq!(shown(&without, &with, &[]), ["field m.x: added", changed]);
        assert_eq!(shown(&without, &with, &[0]), [""; 0]);
        assert_eq!(shown(&with, &without, &[0]), [""; 0]);
        // Declared, but without a value anywhere: no arrow shows that.
        assert_eq!(shown(&without, &empty, &[]), ["field m.x: added"]);
        assert_eq!(shown(&empty, &without, &[]), ["field m.x: removed"]);
        // Only one of two messages that differ is visible.
        let mut rec = Recorder::new(Timebase::ticks());
        rec.message("a", "b", "other");
        rec.message_with("a", "b", "m", &(), |s, ()| {
            s.field("x", 1_u8);
        });
        rec.message("a", "c", "more");
        let more = rec.finish();
        assert_eq!(
            shown(&without, &more, &[0]),
            ["field m.x: added", "message + 0 ticks  a -> c: more"]
        );
    }

    #[test]
    fn messages_that_are_not_in_the_picture() {
        let record = |late: u64, to: &str| {
            let mut rec = Recorder::new(Timebase::ticks());
            for i in 0..30 {
                rec.tick(i * 10 + late);
                rec.message_with("plc", "drive", "move", &late, |s, late| {
                    s.field(if *late > 0 { "fast" } else { "slow" }, 1_u8);
                });
            }
            rec.message("plc", to, "stop");
            rec.finish()
        };
        let line = |to| {
            let (old, new) = (record(0, "drive"), record(3, to));
            let (d, labels) = (diff(&old, &new), TimeLabels::new(new.timebase(), new.end()));
            let visible = Visible {
                messages_elsewhere: (0..d.messages.len()).collect(),
                end: true,
                ..Visible::default()
            };
            summary(&old, &new, &d, &visible, &labels, &Sides::default())
        };
        let start = "also differs, not in this picture: messages";
        assert_eq!(line("drive"), [format!("{start} between plc and drive")]);
        assert_eq!(line("valve"), [start]);
    }

    #[test]
    fn what_is_not_a_signal() {
        let record = |timebase, entries: [&str; 2]| {
            let mut rec = Recorder::new(timebase);
            rec.tick(3);
            for entry in entries {
                rec.log(entry);
            }
            rec.finish()
        };
        let ticks = Timebase::ticks();
        let old = record(ticks, ["a", "b"]);
        // Log entries that differ are drawn, or listed on their own.
        assert_eq!(lines(&old, &record(ticks, ["a", "c"])), [""; 0]);
        assert_eq!(
            lines(&old, &record(ticks, ["b", "a"])),
            ["log entries reordered"]
        );
        let cycles = Timebase::cycles(std::time::Duration::from_millis(10));
        assert_eq!(
            lines(&old, &record(cycles, ["a", "b"])),
            ["timebase: tick → cycle (10ms)"]
        );
    }

    proptest! {
        /// Nothing that makes a test fail is missing, except for log entries, and there are no lines if it passes.
        #[test]
        fn every_difference_has_a_line((old, new) in pair()) {
            let (d, lines) = (diff(&old, &new), lines(&old, &new));
            prop_assert_eq!(d.is_empty(), lines.is_empty() && d.log.is_empty());
            for signal in &d.signals {
                let start = format!("{}: ", signal.path);
                prop_assert!(lines.iter().any(|l| l.starts_with(&start)), "{lines:?}");
            }
        }
    }
}
