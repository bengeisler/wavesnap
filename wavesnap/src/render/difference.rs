//! The difference between two recordings as a curve of its own, see [`Plot::difference`](crate::Plot::difference).
//!
//! It is made from both recordings and drawn like any signal. What is allowed comes from the signal itself, so the test
//! fails wherever the curve is outside of its band. It can also fail inside, if a short peak is missing.

use std::ops::Range;

use super::plot::{Band, Number, Shown, Side};
use crate::diff::{Change, Diff};
use crate::recording::Reader;
use crate::recording::Recording;
use crate::recording::builder::RecordingBuilder;
use crate::signal::{Kind, SignalDecl, SignalId, SignalPath};
use crate::time::{Tick, merged};
use crate::value::Value;
use crate::view::{Look, Radix, Scale, View};

/// The signals of such a recording: the difference, and the lowest and highest one that is allowed.
const SIGNALS: [&str; 3] = ["difference", "low", "high"];

/// A difference in a picture.
#[derive(Clone, Copy)]
pub(super) struct Difference<'a> {
    pub(super) low: Side<'a>,
    pub(super) high: Side<'a>,
    /// Where the test fails.
    pub(super) fails: &'a [Range<Tick>],
}

/// The differences of all signals for which a view wants them.
pub(super) struct Differences(Vec<(String, Look, Recording)>);

impl Differences {
    pub(super) fn of(old: &Recording, new: &Recording, view: &View) -> Self {
        let view = Shown::new(view, new, Some(old));
        let all = view.differences().filter_map(|path| {
            let sides = [old, new].map(|w| Side::find(w, path, &view));
            let [Some(o), Some(n)] = sides else {
                return None;
            };
            let look = Look {
                radix: Radix::Dec,
                scale: Scale::Linear,
                range: None,
                ..n.look
            };
            Some((path.to_owned(), look, between(o, n)?))
        });
        Self(all.collect())
    }

    /// Each with the path of its signal, and its curve.
    pub(super) fn tracks<'a>(
        &'a self,
        diff: &'a Diff,
    ) -> impl Iterator<Item = (&'a str, Side<'a>, Difference<'a>)> {
        self.0.iter().map(|(path, look, w)| {
            let [curve, low, high] = [0, 1, 2].map(|index| Side {
                w,
                id: SignalId::from_index(index),
                look: *look,
            });
            let changes = diff.signals.iter().find(|s| s.path.as_str() == path);
            let fails = match changes.map(|signal| &signal.change) {
                Some(Change::Changed { spans, .. }) => &spans[..],
                _ => &[],
            };
            (path.as_str(), curve, Difference { low, high, fails })
        })
    }
}

/// `new` minus `old` for as long as both go on. `None` if they have different types.
fn between(old: Side, new: Side) -> Option<Recording> {
    let band = Band::around(old, new);
    let prec = old.decl().kind.decimals()?.max(new.decl().kind.decimals()?);
    let kind = match (&old.decl().kind, &new.decl().kind) {
        (Kind::Real { .. }, Kind::Real { .. }) => Kind::Real { prec },
        (Kind::Int { .. }, Kind::Int { .. }) => Kind::Int {
            signed: true,
            bits: 128,
        },
        _ => return None,
    };
    let value = |units: Option<i128>| match (units, &kind) {
        (Some(units), Kind::Real { .. }) => {
            i64::try_from(units).map_or(Value::Undefined, Value::Real)
        }
        (Some(units), _) => Value::Int(units),
        (None, _) => Value::Undefined,
    };
    let mut builder = RecordingBuilder::new(new.w.timebase());
    let ids = SIGNALS.map(|name| {
        let mut decl = SignalDecl::new(SignalPath::new(name).expect("valid"), kind.clone());
        decl.unit.clone_from(&new.decl().unit);
        builder.declare(decl).expect("each name is new")
    });
    let end = old.w.end().min(new.w.end());
    let steps = band.steps();
    let changes = steps.iter().map(|(tick, _)| *tick).collect();
    let ticks = merged(vec![changes, new.ticks()]).into_iter();
    let (mut next, mut allowed) = (steps.iter().peekable(), None);
    let readers = [old, new].map(|side| (side, Reader::new(side.w.trace(side.id))));
    for tick in ticks.filter(|tick| *tick < end) {
        let units = |(side, reader): &(Side, Reader)| {
            Number::of(side.decl(), reader.value_at(tick))?.units_at(prec)
        };
        let from = units(&readers[0]);
        let minus = |units: Option<i128>| {
            value(
                units
                    .zip(from)
                    .and_then(|(units, from)| units.checked_sub(from)),
            )
        };
        while let Some((_, ends)) = next.next_if(|(start, _)| *start <= tick) {
            allowed = *ends;
        }
        let [low, high] = match allowed {
            Some(ends) => ends.map(|end| end.units_at(prec)),
            None => [None, None],
        };
        builder.advance(tick).expect("one after the other");
        for (id, units) in ids.into_iter().zip([units(&readers[1]), low, high]) {
            builder.set(id, minus(units)).expect("of this type");
        }
    }
    Some(builder.finish(end).expect("nothing is later"))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::diff::tests::{pair, with_tolerance};
    use crate::recording::over::align;
    use crate::render::{TermOptions, document_diff, interactive, terminal_diff};
    use crate::signal::Deviation;
    use crate::{Interpolation, Plot, Recorder, Timebase, diff};

    /// A level that rises from 10 to 30 at tick `start`, with `more` added.
    fn step(start: u64, more: f64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let (level, count) = (rec.real("level", 1), rec.int::<u8>("count"));
        rec.unit(level, "l");
        rec.tolerance(level, 1.0);
        rec.time_tolerance(Duration::from_millis(2));
        for t in 0..40 {
            rec.tick(t);
            rec.set(level, if t < start { 10.0 } else { 30.0 } + more);
            rec.set(count, 7);
        }
        rec.finish()
    }

    fn view() -> View {
        View::of(Plot::all().difference("level"))
    }

    fn drawn(old: &Recording, new: &Recording, view: &View) -> String {
        document_diff(old, new, &diff(old, new), view).text
    }

    /// The step is 2 ticks too late, which is fine. So the difference of 20 is as well.
    #[test]
    fn it_fails_exactly_where_the_signal_does() {
        let named = view().comparing(["a", "b"], Vec::new());
        let svg = drawn(&step(10, 0.0), &step(12, 0.5), &named);
        assert!(svg.contains(">Δ level [l]</text>"), "{svg}");
        assert!(!svg.contains("\"differs") && !svg.contains("\"fresh-line"));
        let svg = drawn(&step(10, 0.0), &step(13, 0.5), &named);
        let (signal, difference) = svg.split_once("Δ level").unwrap();
        let areas = |svg: &str| svg.matches("<rect class=\"differs").count();
        assert_eq!(
            (areas(signal), areas(difference)),
            (1 + 1, 1),
            "one is in the legend"
        );
        let areas: Vec<&str> = svg.split("<rect class=\"differs").skip(2).collect();
        assert_eq!(areas.len(), 2);
        let x_and_width = |area: &str| {
            let parts = ["x=", "width="].map(|name| {
                let rest = area.split_once(&format!("{name}\"")).unwrap().1;
                rest.split_once('"').unwrap().0.to_owned()
            });
            parts.join(" ")
        };
        assert_eq!(x_and_width(areas[0]), x_and_width(areas[1]));
    }

    #[test]
    fn in_all_pictures_of_two_recordings() {
        let (old, new) = (step(10, 0.0), step(10, -1.5));
        let d = diff(&old, &new);
        let opts = TermOptions::default().width(50).plot_rows(2);
        let text = terminal_diff(&old, &new, &d, &view(), &opts);
        let plot = text.split_once("Δ level [l]").unwrap().1;
        assert!(plot.contains("-1.5 ┤") && plot.contains("━━"), "{text}");
        let json = interactive(Some(&old), &new, &view());
        assert!(json.contains(r#""name":"Δ level""#) && json.contains(r#""isDifference":true"#));
        // There is nothing to compare one recording with, and nothing to see without the signal.
        assert!(!interactive(None, &new, &view()).contains('Δ'));
        let other = View::of(Plot::of(["count"]).difference("count"));
        assert!(!terminal_diff(&old, &new, &d, &other, &opts).contains('Δ'));
    }

    /// Whole numbers can be lower than 0 then, and values can be missing.
    #[test]
    fn of_any_numbers() {
        let record = |values: [Option<u8>; 4]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let n = rec.int::<u8>("n");
            for (t, value) in (0..).zip(values) {
                rec.tick(t);
                match value {
                    Some(value) => rec.set(n, value),
                    None => rec.set_undefined(n),
                }
            }
            rec.finish()
        };
        let (old, new) = (
            record([Some(200), None, Some(3), Some(3)]),
            record([Some(0), Some(1), None, Some(255)]),
        );
        let linear = Plot::all().interpolation("n", Interpolation::Linear);
        let svg = drawn(&old, &new, &View::of(linear.difference("n")));
        let plot = svg.split_once(">Δ n</text>").unwrap().1;
        assert!(
            plot.contains(">-200</text>") && plot.contains(">0</text>"),
            "{plot}"
        );
    }

    proptest! {
        /// A curve outside of its band always fails. The other way round, a test can also fail because a short peak is missing.
        #[test]
        fn outside_of_the_band_fails((old, new) in pair(), ticks in 0_u64..4, units in 0_i64..30, hundredths in 0_u16..3000) {
            let new = with_tolerance(&new, ticks, Deviation { units, hundredths });
            let d = diff(&old, &new);
            let (old, new) = align(&old, &new);
            for decl in new.signals() {
                let path = decl.path.as_str();
                let view = View::of(Plot::of([path]).difference(path));
                let differences = Differences::of(&old, &new, &view);
                for (_, curve, Difference { low, high, fails }) in differences.tracks(&d) {
                    for tick in (0..curve.w.end().0.min(40)).map(Tick) {
                        let at = |side: Side| Number::of(side.decl(), side.value_at(tick)?)?.units_at(side.decl().kind.decimals()?);
                        if let (Some(x), Some(low), Some(high)) = (at(curve), at(low), at(high)) {
                            let is_outside = x < low || x > high;
                            prop_assert!(!is_outside || fails.iter().any(|f| f.contains(&tick)), "{path} at {tick}");
                        }
                    }
                }
            }
        }
    }
}
