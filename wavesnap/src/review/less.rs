//! What a new recording checks less than the accepted one. A test can pass because of it, so nobody would
//! notice.

use crate::diff::{Change, diff};
use crate::recording::Recording;
use crate::recording::over::align;
use crate::render::{TimeLabels, largest_difference};
use crate::signal::{Deviation, Kind, SignalDecl, Tolerance};
use crate::time::Tick;
use crate::value::Value;

/// A line for each larger tolerance, signal that is no longer recorded, and for a recording that ends
/// earlier.
///
/// ```
/// use wavesnap::review::checks_less;
/// use wavesnap::{Recorder, Timebase};
///
/// let record = |temp: f64, tolerance: f64| {
///     let mut rec = Recorder::new(Timebase::ticks());
///     let t = rec.real("temp", 1);
///     rec.unit(t, "°C");
///     rec.tolerance(t, tolerance);
///     rec.set(t, temp);
///     rec.finish()
/// };
/// let accepted = record(80.0, 0.5);
/// assert_eq!(checks_less(&accepted, &record(80.0, 0.5)), [""; 0]);
/// assert_eq!(
///     checks_less(&accepted, &record(92.5, 20.0)),
///     ["tolerance of temp: ±0.5 → ±20.0 °C, which hides a difference of 12.5 °C"],
/// );
/// ```
#[must_use]
pub fn checks_less(old: &Recording, new: &Recording) -> Vec<String> {
    let labels = TimeLabels::of(old, new);
    let differs = diff(old, &as_strict_as(old, new));
    let mut lines = Vec::new();
    let hidden_by_axis = || -> String {
        // It decides what the signals are compared with.
        let passes = diff(old, new);
        let hidden: Vec<&str> = (differs.signals.iter())
            .filter(|signal| !passes.signals.iter().any(|s| s.path == signal.path))
            .map(|signal| signal.path.as_str())
            .collect();
        match &hidden[..] {
            [] => String::new(),
            paths => format!(", which hides differences of {}", paths.join(", ")),
        }
    };
    if new.time_tolerance() > old.time_tolerance() {
        let text = |w: &Recording| match w.time_tolerance() {
            0 => "none".to_owned(),
            ticks => format!("±{}", labels.length(ticks)),
        };
        let (was, is, hides) = (text(old), text(new), hidden_by_axis());
        lines.push(format!("tolerance of the time: {was} → {is}{hides}"));
    }
    let fields = new.fields().iter().map(|decl| (decl, true));
    for (decl, is_field) in new.signals().iter().map(|decl| (decl, false)).chain(fields) {
        let Some(before) = find(old, decl) else {
            continue;
        };
        let Some(tick) = looser_from(before, decl) else {
            continue;
        };
        let from = match tick {
            Tick(0) => String::new(),
            // The ticks of fields are positions of messages.
            _ if is_field => " later on".to_owned(),
            _ => format!(" from {} on", labels.point(tick)),
        };
        let path = decl.path.as_str();
        let (was, is) = (text(before, tick, false), text(decl, tick, true));
        let is_over = !is_field && new.over().is_some_and(|id| new.decl(id).path == decl.path);
        if is_over {
            let hides = hidden_by_axis();
            lines.push(format!("tolerance of {path}{from}: {was} → {is}{hides}"));
            continue;
        }
        let hidden = differs
            .signals
            .iter()
            .find(|s| s.path == decl.path && !is_field);
        let hidden = hidden.and_then(|signal| match &signal.change {
            Change::Changed { spans, .. } if !spans.is_empty() => {
                let (old, new) = align(old, new);
                largest_difference(&old, &new, path, spans)
            }
            _ => None,
        });
        let hides = hidden.map_or_else(String::new, |most| {
            format!(", which hides a difference of {most}")
        });
        lines.push(format!("tolerance of {path}{from}: {was} → {is}{hides}"));
    }
    let gone = |decl: &&SignalDecl| find(new, decl).is_none();
    for decl in old.signals().iter().chain(old.fields()).filter(gone) {
        lines.push(format!("{} is no longer recorded", decl.path));
    }
    let (old, new) = align(old, new);
    if let (gone @ 1.., Some(id)) = (new.missing_points(), new.over()) {
        let (plural, are) = if gone == 1 { ("", "is") } else { ("s", "are") };
        let path = &new.decl(id).path;
        lines.push(format!(
            "{gone} point{plural} of {path} {are} no longer recorded"
        ));
    }
    if new.end() < old.end() {
        let (was, is) = (labels.whole(old.end()), labels.whole(new.end()));
        lines.push(format!("the recording ends earlier: {was} → {is}"));
    }
    lines
}

/// `new`, but with tolerances that are nowhere larger than those of `old`: what fails then, failed before.
pub(crate) fn as_strict_as(old: &Recording, new: &Recording) -> Recording {
    let time = new.time_tolerance().min(old.time_tolerance());
    new.with_tolerances(time, |decl| match find(old, decl) {
        Some(before) => strictest(before, decl),
        None => decl.tolerance.clone(),
    })
}

/// `old`, but with the tolerances of `new`.
pub(crate) fn with_tolerances_of(old: &Recording, new: &Recording) -> Recording {
    old.with_tolerances(new.time_tolerance(), |decl| {
        find(new, decl).map_or_else(|| decl.tolerance.clone(), |d| d.tolerance.clone())
    })
}

/// The signal or field of the same name.
fn find<'a>(w: &'a Recording, decl: &SignalDecl) -> Option<&'a SignalDecl> {
    let is_it = |d: &&SignalDecl| d.path == decl.path;
    w.signals().iter().chain(w.fields()).find(is_it)
}

/// The tolerance of `old` at `tick`, in units of the last decimal of `new`. Rounded down.
fn converted(old: &SignalDecl, new: &SignalDecl, tick: Tick) -> Deviation {
    let deviation = old.tolerance.at(tick);
    Deviation {
        units: units(old, new, deviation.units),
        ..deviation
    }
}

fn units(old: &SignalDecl, new: &SignalDecl, units: i64) -> i64 {
    let (Some(from), Some(to)) = (old.kind.decimals(), new.kind.decimals()) else {
        return units;
    };
    let factor = |digits: u8| 10_i64.saturating_pow(u32::from(digits));
    if to >= from {
        units.saturating_mul(factor(to - from))
    } else {
        units / factor(from - to)
    }
}

/// All ticks where one of them changes.
fn ticks(old: &SignalDecl, new: &SignalDecl) -> Vec<Tick> {
    let changes = |decl: &SignalDecl| decl.tolerance.changes().to_vec();
    let mut ticks: Vec<Tick> = (changes(old).into_iter().chain(changes(new)))
        .map(|(tick, _)| tick)
        .collect();
    ticks.sort_unstable();
    ticks
}

/// The first tick where `new` allows more.
fn looser_from(old: &SignalDecl, new: &SignalDecl) -> Option<Tick> {
    let ticks = ticks(old, new).into_iter();
    ticks
        .into_iter()
        .find(|&tick| allows_more(new.tolerance.at(tick), converted(old, new, tick)))
}

/// Whether `a` allows more than `b`, at least of some values.
fn allows_more(a: Deviation, b: Deviation) -> bool {
    a.units > b.units || a.hundredths > b.hundredths
}

/// The tolerance of `new` where it allows nothing more, else that of `old`.
fn strictest(old: &SignalDecl, new: &SignalDecl) -> Tolerance {
    let mut tolerance = Tolerance::default();
    for tick in ticks(old, new) {
        let (was, is) = (converted(old, new, tick), new.tolerance.at(tick));
        tolerance.set_from(tick, if allows_more(is, was) { was } else { is });
    }
    tolerance
}

/// `none`, `±0.5` or `±0.5 °C`.
fn text(decl: &SignalDecl, tick: Tick, with_unit: bool) -> String {
    let deviation = decl.tolerance.at(tick);
    if deviation.is_zero() {
        return "none".to_owned();
    }
    let percent = deviation
        .percent_text()
        .map(|percent| format!("±{percent}"));
    let units = deviation.units;
    if let Some(percent) = percent.clone().filter(|_| units == 0) {
        return percent;
    }
    let value = match decl.kind {
        Kind::Real { .. } => Value::Real(units),
        _ => Value::of_units(&decl.kind, units.into()),
    };
    let unit = decl.unit.as_deref().filter(|_| with_unit);
    let unit = unit.map_or_else(String::new, |unit| format!(" {unit}"));
    let percent = percent.map_or_else(String::new, |percent| format!(" or {percent}"));
    format!("±{}{unit}{percent}", decl.format_value(&value))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{Recorder, Timebase};

    /// `x` is `value` for 10 ticks of 1 s, with these tolerances from these ticks on.
    fn record(value: f64, prec: u8, tolerances: &[(u64, f64)]) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
        let x = rec.real("x", prec);
        for t in 0..10 {
            rec.tick(t);
            for (_, tolerance) in tolerances.iter().filter(|(from, _)| *from == t) {
                rec.tolerance(x, *tolerance);
            }
            rec.set(x, value);
        }
        rec.finish()
    }

    #[test]
    fn larger_tolerances() {
        let less = |old: &[(u64, f64)], new: &[(u64, f64)]| {
            checks_less(&record(1.0, 1, old), &record(1.0, 1, new))
        };
        assert_eq!(less(&[], &[(0, 0.5)]), ["tolerance of x: none → ±0.5"]);
        assert_eq!(less(&[(0, 0.5)], &[(0, 0.5)]), [""; 0]);
        assert_eq!(less(&[(0, 0.5)], &[]), [""; 0], "stricter");
        assert_eq!(
            less(&[(0, 0.5)], &[(0, 0.5), (4, 2.0)]),
            ["tolerance of x from 4 s on: ±0.5 → ±2.0"]
        );
        // Later on it was allowed before, but not from the start.
        assert_eq!(
            less(&[(4, 2.0)], &[(0, 2.0)]),
            ["tolerance of x: none → ±2.0"]
        );
        assert_eq!(less(&[(0, 2.0)], &[(0, 1.0), (4, 2.0)]), [""; 0]);
    }

    /// `y` rises from 0 to 10 at `edge`, over these positions.
    fn over(positions: std::ops::Range<u8>, edge: u8, reach: u8) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x");
        let (x, y) = (rec.int::<u8>("x"), rec.int::<u8>("y"));
        rec.unit(x, "mm");
        rec.tolerance(x, reach);
        for (t, position) in (0..).zip(positions) {
            rec.tick(t);
            rec.set(x, position);
            rec.set(y, if position < edge { 0 } else { 10 });
        }
        rec.finish()
    }

    #[test]
    fn percentages() {
        let record = |value: f64, tolerance: f64, percent: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let x = rec.real("x", 1);
            rec.unit(x, "l");
            rec.tolerance(x, tolerance);
            rec.tolerance_percent(x, percent);
            rec.set(x, value);
            rec.finish()
        };
        let old = record(100.0, 0.5, 2.0);
        let less = |new: &Recording| checks_less(&old, new);
        assert_eq!(less(&record(100.0, 0.5, 1.5)), [""; 0]);
        assert_eq!(
            less(&record(104.0, 0.5, 5.0)),
            ["tolerance of x: ±0.5 or ±2% → ±0.5 l or ±5%, which hides a difference of 4.0 l"]
        );
        // What one of them allows more decides. Then the old tolerance shows what is hidden.
        let mixed = record(102.0, 3.0, 0.0);
        assert_eq!(less(&mixed), ["tolerance of x: ±0.5 or ±2% → ±3.0 l"]);
        assert!(diff(&old, &as_strict_as(&old, &mixed)).is_empty());
    }

    #[test]
    fn tolerances_along_the_axis() {
        let accepted = over(0..9, 4, 0);
        assert_eq!(
            checks_less(&accepted, &over(0..9, 4, 2)),
            ["tolerance of x: none → ±2 mm"]
        );
        assert_eq!(
            checks_less(&accepted, &over(0..9, 5, 2)),
            ["tolerance of x: none → ±2 mm, which hides differences of y"]
        );
    }

    #[test]
    fn fewer_points() {
        let accepted = over(0..9, 4, 0);
        assert_eq!(
            checks_less(&accepted, &over(0..5, 4, 0)),
            ["the recording ends earlier: 8 mm → 4 mm"]
        );
        assert_eq!(
            checks_less(&accepted, &over(2..9, 4, 0)),
            ["2 points of x are no longer recorded"]
        );
        assert_eq!(checks_less(&over(2..9, 4, 0), &accepted), [""; 0]);
    }

    /// Only what the new tolerance hides counts, not what fails anyway.
    #[test]
    fn hidden_differences() {
        let less = |value: f64, new: f64| {
            checks_less(&record(1.0, 1, &[(0, 0.5)]), &record(value, 1, &[(0, new)]))
        };
        assert_eq!(
            less(1.5, 2.0),
            ["tolerance of x: ±0.5 → ±2.0"],
            "it was allowed before"
        );
        assert_eq!(
            less(1.6, 2.0),
            ["tolerance of x: ±0.5 → ±2.0, which hides a difference of 0.6"]
        );
        assert_eq!(less(1.6, 0.5), [""; 0], "it fails");
    }

    /// Another signal may differ as well; that isn't what the tolerance hides.
    #[test]
    fn differences_of_others() {
        let record = |a: f64, tolerance: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (x, y) = (rec.real("x", 1), rec.real("y", 1));
            rec.tolerance(y, tolerance);
            rec.set(x, a);
            rec.set(y, 1.0);
            rec.finish()
        };
        assert_eq!(
            checks_less(&record(1.0, 0.5), &record(3.0, 2.0)),
            ["tolerance of y: ±0.5 → ±2.0"]
        );
    }

    /// The ticks of fields are positions of messages, which say nothing as a time.
    #[test]
    fn fields_later_on() {
        let record = |second: f64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
            for (t, tolerance) in [(0, 1.0), (5, second)] {
                rec.tick(t);
                rec.message_with("a", "b", "set", &7_u8, |s, v| {
                    s.field("value", *v).tolerance(tolerance);
                });
            }
            rec.finish()
        };
        assert_eq!(
            checks_less(&record(1.0), &record(3.0)),
            ["tolerance of set.value later on: ±1 → ±3"]
        );
    }

    #[test]
    fn other_decimals() {
        let less = |old: u8, new: u8, tolerance: f64| {
            checks_less(
                &record(1.0, old, &[(0, 0.5)]),
                &record(1.0, new, &[(0, tolerance)]),
            )
        };
        assert_eq!(less(1, 3, 0.5), [""; 0]);
        assert_eq!(less(1, 3, 0.501), ["tolerance of x: ±0.5 → ±0.501"]);
        assert_eq!(less(3, 1, 0.5), [""; 0]);
        assert_eq!(less(3, 1, 0.6), ["tolerance of x: ±0.500 → ±0.6"]);
    }

    #[test]
    fn signals_and_time() {
        let record = |end: u64, with_level: bool, tolerance: u8| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
            let on = rec.bool("on");
            rec.set(on, true);
            if with_level {
                let level = rec.int::<u8>("level");
                rec.set(level, 3);
            }
            rec.message_with("a", "b", "set", &7_u8, |s, v| {
                s.field("value", *v).tolerance(f64::from(tolerance));
                if with_level {
                    s.field("mode", 1_u8);
                }
            });
            rec.tick(end - 1);
            rec.finish()
        };
        let old = record(120, true, 1);
        assert_eq!(checks_less(&old, &record(120, true, 1)), [""; 0]);
        assert_eq!(checks_less(&old, &record(130, true, 0)), [""; 0]);
        assert_eq!(
            checks_less(&old, &record(40, false, 3)),
            [
                "tolerance of set.value: ±1 → ±3",
                "level is no longer recorded",
                "set.mode is no longer recorded",
                "the recording ends earlier: 120 s → 40 s",
            ]
        );
        assert_eq!(checks_less(&record(40, false, 3), &old), [""; 0]);
    }
}
