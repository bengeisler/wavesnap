//! Durations in a picture. A recording has them in nanoseconds, without a unit. Before anything is drawn, they become numbers with
//! a unit, so that the pictures don't have to know durations.
//!
//! The unit fits the longest one, as in a `.wave` file. It is the same for both recordings of a difference, and for all curves that
//! share an axis. Otherwise, one couldn't compare them.

use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::amount::{Amount, TIME_UNITS};
use crate::recording::Recording;
use crate::representation::Block;
use crate::signal::{Kind, SignalDecl};
use crate::view::View;

/// What decides how the durations on one axis are written, in nanoseconds.
#[derive(Debug, Clone, Copy, Default)]
struct Needs {
    longest: i64,
    /// Only counts if all durations are 0.
    tolerance: i64,
    /// The digits that one doesn't need to tell all of them exactly. `None`: all of them are 0.
    zeros: Option<u32>,
}

impl Needs {
    fn add(&mut self, nanos: i64) {
        if nanos != 0 {
            let zeros = (1..19)
                .take_while(|digits| nanos % 10_i64.pow(*digits) == 0)
                .count();
            let zeros = u32::try_from(zeros).expect("less than 19");
            self.zeros = Some(self.zeros.map_or(zeros, |other| other.min(zeros)));
        }
    }

    fn and(mut self, other: Self) -> Self {
        self.longest = self.longest.max(other.longest);
        self.tolerance = self.tolerance.max(other.tolerance);
        self.zeros = match (self.zeros, other.zeros) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self
    }

    /// The unit and the decimal places.
    fn unit(self) -> (&'static str, u8) {
        let longest = if self.longest > 0 {
            self.longest
        } else {
            self.tolerance
        };
        let fits = TIME_UNITS.iter().find(|(_, one)| longest >= *one);
        let (unit, one) = fits.unwrap_or(&TIME_UNITS[0]);
        let digits = one.ilog10().saturating_sub(self.zeros.unwrap_or(u32::MAX));
        (unit, u8::try_from(digits).expect("at most 9"))
    }
}

/// The signals or fields with the same path.
type Key = (bool, Box<str>);

/// The recordings of a picture, with numbers instead of durations.
pub(super) fn in_units<'a, const N: usize>(
    recordings: [&'a Recording; N],
    view: &View,
) -> [Cow<'a, Recording>; N] {
    let has_some = |w: &Recording| {
        let mut decls = w.signals().iter().chain(w.fields());
        decls.any(|decl| decl.kind == Kind::Duration)
    };
    if !recordings.iter().any(|w| has_some(w)) {
        return recordings.map(Cow::Borrowed);
    }
    let mut needs: BTreeMap<Key, Needs> = BTreeMap::new();
    for w in recordings {
        w.for_each_duration(|is_field, decl, values| {
            let needs = needs
                .entry((is_field, decl.path.as_str().into()))
                .or_default();
            for nanos in values {
                needs.longest = needs.longest.max(nanos);
                needs.add(nanos);
            }
            for (_, deviation) in decl.tolerance.changes() {
                needs.tolerance = needs.tolerance.max(deviation.units);
                needs.add(deviation.units);
            }
        });
    }
    for w in recordings {
        for block in view.lay_out(w).iter().flat_map(|row| &row.blocks) {
            together(block, &mut needs);
        }
    }
    let units: BTreeMap<Key, (&str, u8)> = (needs.into_iter())
        .map(|(key, needs)| (key, needs.unit()))
        .collect();
    recordings.map(|w| {
        Cow::Owned(w.with_durations(&|decl: &SignalDecl, is_field| {
            let (unit, prec) = units.get(&(is_field, decl.path.as_str().into()))?;
            (decl.kind == Kind::Duration).then(|| SignalDecl {
                kind: Kind::Real { prec: *prec },
                unit: Some((*unit).into()),
                was_duration: true,
                ..decl.clone()
            })
        }))
    })
}

/// What is on one axis needs the same unit.
fn together(block: &Block, needs: &mut BTreeMap<Key, Needs>) {
    let mut ends: Vec<Amount> = Vec::new();
    let signals: Vec<&str> = match block {
        Block::Curve(curve) => {
            ends.extend(curve.look.range.iter().flatten());
            [&curve.signal]
                .into_iter()
                .chain(&curve.references)
                .chain(&curve.shares_with)
                .map(|path| &**path)
                .collect()
        }
        // If both axes have the same unit, they have the same scale as well.
        Block::Xy(path) => {
            let ranges = path
                .ranges
                .iter()
                .flatten()
                .chain(path.window.iter().flatten());
            ends.extend(ranges.flatten());
            path.signals().collect()
        }
        Block::Bar { signal, low, high } => {
            ends.extend([low, high]);
            vec![signal]
        }
        _ => return,
    };
    let keys: Vec<Key> = (signals.into_iter())
        .map(|path| (false, path.into()))
        .filter(|key| needs.contains_key(key))
        .collect();
    let all = keys.iter().map(|key| needs[key]);
    let Some(mut all) = all.reduce(Needs::and) else {
        return;
    };
    let longest = ends.into_iter().filter_map(Amount::nanos).max();
    all.longest = all.longest.max(longest.unwrap_or(0));
    for key in keys {
        needs.insert(key, all);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::data::Value;
    use crate::diff::tests::pair;
    use crate::render::{TermOptions, document, document_diff, interactive, terminal_diff};
    use crate::view::check_range;
    use crate::{Edge, Plot, Recorder, SequenceDiagram, Table, Tick, Timebase, XyPlot, diff};

    fn us(micros: u64) -> Duration {
        Duration::from_micros(micros)
    }

    /// One value per tick.
    fn record(signals: &[(&str, &[u64])]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        for (path, values) in signals {
            let signal = rec.duration(path);
            rec.set(signal, us(values[0]));
        }
        for t in 1..signals[0].1.len() {
            rec.tick(t as u64);
            for (path, values) in signals {
                rec.sample_with("", &us(values[t]), |s, d| drop(s.field(path, *d)));
            }
        }
        rec.finish()
    }

    /// The units with the decimal places, and the numbers of the last recording.
    fn shown<const N: usize>(
        recordings: [&Recording; N],
        view: &View,
    ) -> (Vec<String>, Vec<String>) {
        let all = in_units(recordings, view);
        let w = &all[N - 1];
        let numbers = |id| {
            let changes = w.trace(id).changes().iter();
            let texts: Vec<String> = changes.map(|(_, v)| w.decl(id).format_value(v)).collect();
            texts.join(" ")
        };
        let units = w
            .signals()
            .iter()
            .map(|decl| decl.unit.as_deref().unwrap().to_owned());
        (units.collect(), w.ids().map(numbers).collect())
    }

    fn strings<const N: usize>(texts: [&str; N]) -> Vec<String> {
        texts.map(str::to_owned).to_vec()
    }

    #[test]
    fn the_unit_fits_the_longest_one() {
        let plot = View::default();
        let one = |values: &[u64]| {
            let (units, numbers) = shown([&record(&[("d", values)])], &plot);
            format!("{} {}", numbers[0], units[0])
        };
        assert_eq!(one(&[0, 50_000]), "0 50 ms");
        assert_eq!(one(&[50_001, 50_000]), "50.001 50.000 ms");
        assert_eq!(one(&[500_000, 1_990_000, 2_000_000]), "0.50 1.99 2.00 s");
        assert_eq!(one(&[90_000_000]), "90 s");
        assert_eq!(one(&[0]), "0 s");
    }

    #[test]
    fn both_recordings_have_the_same_unit() {
        let (short, long) = (record(&[("d", &[900_000])]), record(&[("d", &[1_100_000])]));
        let plot = View::default();
        assert_eq!(shown([&short], &plot), (strings(["ms"]), strings(["900"])));
        assert_eq!(
            shown([&long, &short], &plot),
            (strings(["s"]), strings(["0.9"]))
        );
    }

    /// 50 ms of a curve has to be at the same height as 50 ms of its limit.
    #[test]
    fn what_shares_an_axis_has_the_same_unit() {
        let w = record(&[("et", &[0, 50_000]), ("pt", &[1_500_000, 1_500_000])]);
        let units = |view: &View| shown([&w], view).0;
        assert_eq!(units(&View::default()), ["ms", "s"]);
        let reference = View::of(Plot::all().reference("et", "pt"));
        assert_eq!(units(&reference), ["s", "s"]);
        assert_eq!(units(&View::of(XyPlot::of("et", "pt"))), ["s", "s"]);
        let range = Plot::all().range("et", Duration::ZERO, Duration::from_secs(2));
        assert_eq!(units(&View::of(range)), ["s", "s"]);
        // Otherwise, the end of the window would be 2000 ms.
        let short = record(&[("x", &[0, 50_000]), ("y", &[0, 20_000])]);
        let path = XyPlot::of("x", "y").range_x(Duration::ZERO, Duration::from_secs(2));
        assert_eq!(shown([&short], &View::of(path)).0, ["s", "s"]);
        for view in [&reference, &View::of(XyPlot::of("et", "pt"))] {
            assert_eq!(view.check(&w), Ok(()));
        }
    }

    /// Between two numbers that the picture can write, a limit is still where it is.
    #[test]
    fn a_limit_with_more_digits() {
        let w = record(&[("et", &[10_000, 20_000, 30_000, 20_000])]);
        let ticks = |edge: Edge| {
            let plot = View::of(Plot::all().marker("here", edge));
            assert_eq!(plot.check(&w), Ok(()));
            let [shown] = in_units([&w], &plot);
            let found = |w: &Recording, edge: &Edge| {
                let trigger = crate::annotation::resolve(w, edge).unwrap();
                crate::annotation::occurrences(w, &trigger)
            };
            let rows = plot.lay_out(&shown);
            let edge = rows
                .iter()
                .flat_map(|row| &row.blocks)
                .find_map(|block| match block {
                    Block::Annotation(annotation) => match &annotation.kind {
                        crate::annotation::AnnotationKind::Marker(at) => Some(at.clone()),
                        crate::annotation::AnnotationKind::Ruler(..) => None,
                    },
                    _ => None,
                });
            let edge = edge.unwrap();
            assert_eq!(found(&shown, &edge), found(&w, &edge));
            found(&w, &edge)
                .iter()
                .map(|tick| tick.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(ticks(Edge::above("et", us(20_000))), [2]);
        assert_eq!(ticks(Edge::above("et", us(19_999))), [1]);
        assert_eq!(ticks(Edge::below("et", us(20_001))), [3]);
        assert_eq!(ticks(Edge::below("et", us(20_000))), [0_u64; 0]);
        assert_eq!(ticks(Edge::becomes("et", "20ms")), [1, 3]);
        assert_eq!(ticks(Edge::becomes("et", "20.5ms")), [0_u64; 0]);
    }

    #[test]
    fn a_number_is_no_duration() {
        let w = record(&[("et", &[0, 50_000])]);
        let error = |plot: Plot| View::of(plot).check(&w).unwrap_err();
        let needs =
            "`et` is a duration, so it needs one here, such as `Duration::from_millis(50)`, not ";
        assert_eq!(
            error(Plot::all().range("et", 0.0, 100.0)),
            format!("{needs}0")
        );
        let marker = Plot::all().marker("half", Edge::above("et", 25));
        assert_eq!(error(marker), format!("`half`: {needs}25"));
        let mut rec = Recorder::new(Timebase::ticks());
        let speed = rec.real("speed", 1);
        rec.set(speed, 1.0);
        let ends = [Duration::ZERO, us(1)].map(Amount::from);
        assert_eq!(
            check_range(&rec.finish(), "speed", ends),
            Err("`speed` isn't a duration, so it needs a number here, not 0s".to_owned())
        );
    }

    #[test]
    fn a_range_has_two_ends_of_one_type() {
        let mixed = std::panic::catch_unwind(|| {
            crate::view::valid_range([Amount::from(0.0), Amount::from(us(1))])
        });
        assert!(mixed.is_err());
    }

    /// The accepted recording had 2 s, and the new one has 1.99 s.
    #[test]
    fn only_what_differs_is_marked() {
        let old = record(&[("d", &[1_000_000, 2_000_000, 1_000_000])]);
        let new = record(&[("d", &[1_000_000, 1_990_000, 1_000_000])]);
        let d = diff(&old, &new);
        assert_eq!(d.spans_of("d"), [Tick(1)..Tick(2)]);
        let opts = TermOptions::default().width(70);
        let text = terminal_diff(&old, &new, &d, &View::of(Table::all()), &opts);
        insta::assert_snapshot!(text, @r"
          @ [tick]  for [tick]  d [s]
                 0           1   1.00
        -        1           1   2.00
        +        1           1   1.99
                 2           1   1.00
                 3           ■
        ");
        for view in [View::default(), View::of(Table::all())] {
            let picture = document_diff(&old, &new, &d, &view).text;
            assert!(!picture.contains("unit s"), "{picture}");
        }
    }

    #[test]
    fn fields_of_messages() {
        let record = |ramp: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            for ramp in [us(500_000), us(ramp)] {
                rec.message_with("plc", "valve", "open", &ramp, |s, d| {
                    drop(s.field("ramp", *d));
                });
            }
            rec.finish()
        };
        let (old, new) = (record(500_000), record(1_500_000));
        let d = diff(&old, &new);
        assert!(d.fields.is_empty() && d.messages.len() == 1);
        let opts = TermOptions::default().width(70);
        let text = terminal_diff(&old, &new, &d, &View::of(SequenceDiagram::all()), &opts);
        insta::assert_snapshot!(text, @r"
        @ [tick]  Δ [tick]   plc                         valve
        0         0           │───── open  ramp 0.5 s ────►│
        0         0           │── open  ramp 0.5 → 1.5 s ─►│
        1         1           ┴                            ┴
        ");
    }

    #[test]
    fn over_a_duration() {
        let record = |times: &[u64]| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("open").every(us(500));
            let (open, mass) = (rec.duration("open"), rec.real("mass", 1));
            for (t, time) in (0..).zip(times) {
                rec.tick(t);
                rec.set(open, us(*time));
                #[allow(clippy::cast_precision_loss, reason = "small")]
                rec.set(mass, *time as f64 / 100.0);
            }
            rec.finish()
        };
        // Other cycles, but the same points.
        let (old, new) = (record(&[0, 700, 1400, 2000]), record(&[0, 250, 1250, 2000]));
        assert!(diff(&old, &new).is_empty());
        let text = crate::format::Snapshot::new(old.clone()).to_string();
        assert!(text.contains("over: open\nevery: 500us\n"), "{text}");
        assert!(text.contains("  mass=15.0\n  open=1.5ms\n"), "{text}");
        assert_eq!(
            text.parse::<crate::format::Snapshot>()
                .unwrap()
                .recording
                .end(),
            old.end()
        );
        // With one more point, all others stay where they are.
        let longer = record(&[0, 1000, 2500]);
        let d = diff(&old, &longer);
        assert_eq!(d.spans_of("mass"), []);
        let picture = document_diff(&old, &longer, &d, &View::default()).text;
        assert!(picture.contains(">2.5</text>"), "{picture}");
    }

    #[test]
    fn a_custom_picture_gets_durations() {
        #[derive(Debug)]
        struct Own;
        impl crate::representation::Representation for Own {
            fn output(&self) -> crate::representation::Output {
                crate::representation::Output::Table
            }
            fn draw(
                &self,
                section: &crate::representation::Section,
                row: &mut crate::representation::Row,
            ) {
                assert_eq!(section.duration("d"), Some(us(50_000)));
                assert_eq!(section.real("d"), None);
                row.bar("d", Duration::ZERO, us(100_000));
            }
        }
        let picture = document(&record(&[("d", &[50_000])]), &View::of(Own)).text;
        assert!(picture.contains("d [ms]"), "{picture}");
    }

    proptest! {
        /// Nothing is rounded: one can get back what was recorded.
        #[test]
        fn nothing_is_lost((a, b) in pair()) {
            let view = View::default();
            let shown = in_units([&a, &b], &view);
            for (w, shown) in [&a, &b].into_iter().zip(&shown) {
                prop_assert_eq!(&*shown.recorded(), w);
                let has_duration = |decl: &SignalDecl| decl.kind == Kind::Duration;
                prop_assert!(!shown.signals().iter().chain(shown.fields()).any(has_duration));
                let same = |w: &Recording| (w.ids())
                    .map(|id| w.trace(id).changes().iter().map(|(t, v)| (*t, v == &Value::Undefined)).collect())
                    .collect::<Vec<Vec<_>>>();
                prop_assert_eq!(same(shown), same(w));
            }
            // The comparison says the same, whatever the unit is.
            let (exact, drawn) = (diff(&a, &b), diff(&shown[0], &shown[1]));
            let is_same_type = |path: &str| {
                let decls = [&a, &b].map(|w| w.lookup(path).map(|id| w.decl(id)));
                matches!(decls, [Some(old), Some(new)] if old.is_duration() == new.is_duration())
            };
            for signal in &exact.signals {
                let path = signal.path.as_str();
                // Otherwise, it differs everywhere, which the picture can't find out by itself.
                if !is_same_type(path) {
                    continue;
                }
                prop_assert_eq!(exact.spans_of(path), drawn.spans_of(path), "{}", path);
            }
            let _ = interactive(Some(&a), &b, &view);
        }
    }
}
