//! The values of a signal along the x-axis, instead of the time: see [`Recorder::over`](crate::Recorder::over).

use super::plot::{quoted, same_type};
use super::svg::{CHAR, Label};
use crate::recording::Recording;
use crate::signal::SignalDecl;
use crate::time::Tick;
use crate::value::{Value, format_fixed};

/// What stands along the x-axis.
#[derive(Debug)]
pub(crate) struct XAxis {
    /// The name of the signal.
    pub(super) name: String,
    pub(super) unit: Option<String>,
    /// From each of these ticks on, the signal has this value.
    pub(super) values: Vec<(Tick, String)>,
    /// The same as numbers, in units of the last of these decimals.
    numbers: Vec<(Tick, i128)>,
    decimals: u8,
    /// Ticks with round values, in several sets. Each set can label an axis on its own.
    pub(super) rounds: Vec<Vec<Tick>>,
}

impl XAxis {
    /// `None` if `new` is recorded over time. `heading` is the name that a signal has in the picture, with its unit.
    pub(crate) fn of(
        old: Option<&Recording>,
        new: &Recording,
        heading: impl Fn(&SignalDecl) -> String,
    ) -> Option<Self> {
        let id = new.over()?;
        let decl = new.decl(id);
        let heading = heading(decl);
        let name = heading.split(" [").next().unwrap_or_default().to_owned();
        let mut changes: Vec<(Tick, &Value)> = (new.trace(id).changes().iter())
            .map(|(t, v)| (*t, v))
            .collect();
        // Where only the accepted recording goes on, its values.
        let longer = old.filter(|old| old.end() > new.end());
        if let Some((old, old_id)) =
            longer.and_then(|old| Some((old, old.lookup(decl.path.as_str())?)))
            && same_type(old.decl(old_id), decl)
        {
            let rest = old.trace(old_id).changes();
            changes.push((new.end(), old.value_at(old_id, new.end())));
            changes.extend(
                (rest.iter())
                    .filter(|(t, _)| *t > new.end())
                    .map(|(t, v)| (*t, v)),
            );
        }
        let numbers: Vec<(Tick, i128)> = (changes.iter())
            .filter_map(|(tick, value)| match value {
                Value::Int(i) => Some((*tick, *i)),
                Value::Real(units) => Some((*tick, i128::from(*units))),
                _ => None,
            })
            .collect();
        Some(Self {
            name,
            unit: decl.unit.as_deref().map(quoted),
            values: (changes.iter())
                .map(|(tick, value)| (*tick, without_zeros(decl.format_value(value))))
                .collect(),
            rounds: rounds(&numbers),
            numbers,
            decimals: decl.kind.decimals().unwrap_or(0),
        })
    }

    /// How far the value goes between two ticks, there and back.
    pub(super) fn way(&self, ticks: &std::ops::Range<Tick>) -> String {
        let after = |tick: Tick| self.numbers.partition_point(|(t, _)| *t <= tick);
        let first = after(ticks.start).saturating_sub(1);
        let passed = &self.numbers[first..after(ticks.end).max(first)];
        let way = passed
            .windows(2)
            .map(|pair| pair[0].1.saturating_sub(pair[1].1).saturating_abs());
        let way = way.fold(0_i128, i128::saturating_add);
        without_zeros(match i64::try_from(way) {
            Ok(way) => format_fixed(way, self.decimals),
            Err(_) => way.to_string(),
        })
    }

    /// The value at `tick`, or the last one.
    pub(super) fn label(&self, tick: Tick) -> &str {
        let after = self.values.partition_point(|(t, _)| *t <= tick);
        self.values
            .get(after.saturating_sub(1))
            .map_or("", |(_, text)| text)
    }

    /// `frequency [Hz]`.
    pub(super) fn heading(&self) -> String {
        match &self.unit {
            Some(unit) => format!("{} [{unit}]", self.name),
            None => self.name.clone(),
        }
    }

    /// `text` of a value with the unit, or else with the name of the signal.
    pub(super) fn with_unit(&self, text: &str) -> String {
        match &self.unit {
            Some(unit) => format!("{text} {unit}"),
            None => format!("{} {text}", self.name),
        }
    }

    /// The labels for an axis: of the sets that fit, the one that leaves no large part without a label. `None` if there is
    /// none with two labels.
    pub(super) fn labels(&self, ticks: &[Label]) -> Option<Vec<Label>> {
        let (left, right) = (ticks.first()?.from, ticks.last()?.from);
        let mut best: Option<(f64, Vec<Label>)> = None;
        for set in &self.rounds {
            let labels: Vec<Label> = (ticks.iter().copied())
                .filter(|label| set.binary_search(&label.tick).is_ok())
                .collect();
            let fits = labels
                .windows(2)
                .all(|pair| pair[0].to + CHAR <= pair[1].from);
            if labels.len() < 2 || !fits {
                continue;
            }
            let places = [left]
                .into_iter()
                .chain(labels.iter().map(|l| l.from))
                .chain([right]);
            let places: Vec<f64> = places.collect();
            let largest = places
                .windows(2)
                .map(|pair| pair[1] - pair[0])
                .fold(0.0, f64::max);
            if best.as_ref().is_none_or(|(other, _)| largest < *other) {
                best = Some((largest, labels));
            }
        }
        best.map(|(_, labels)| labels)
    }
}

/// `2.50` is `2.5`.
fn without_zeros(text: String) -> String {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// Sets of ticks: 1, 10, 100, …, then also 2 and 5, and all with a single digit. Then the multiples of 1, 2, 5, 10, and so
/// on.
fn rounds(numbers: &[(Tick, i128)]) -> Vec<Vec<Tick>> {
    let digit = |x: i128| {
        let mut x = x.unsigned_abs();
        while x >= 10 && x.is_multiple_of(10) {
            x /= 10;
        }
        x
    };
    let select = |is_round: &dyn Fn(i128) -> bool| -> Vec<Tick> {
        (numbers.iter())
            .filter(|(_, x)| is_round(*x))
            .map(|(tick, _)| *tick)
            .collect()
    };
    let mut sets = vec![
        select(&|x| digit(x) <= 1),
        select(&|x| [0, 1, 2, 5].contains(&digit(x))),
        select(&|x| digit(x) < 10),
    ];
    let most = numbers
        .iter()
        .map(|(_, x)| x.unsigned_abs())
        .max()
        .unwrap_or(0);
    let mut power: u128 = 1;
    while power <= most {
        for step in [1, 2, 5].map(|m| power.saturating_mul(m)) {
            sets.push(select(&|x| x.unsigned_abs().is_multiple_of(step)));
        }
        power = power.saturating_mul(10);
        if power == u128::MAX {
            break;
        }
    }
    sets.retain(|set| set.len() > 1);
    sets.dedup();
    sets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{TermOptions, document, document_diff, terminal, terminal_diff};
    use crate::representation::{Output, Representation, Row, Section};
    use crate::{Edge, Interpolation, Recorder, Timebase, View, diff};

    /// `y` over `x`, and how long `y` is above 5.
    #[derive(Debug)]
    struct Over;

    impl Representation for Over {
        fn output(&self) -> Output {
            Output::Drawing
        }

        fn draw(&self, _: &Section, row: &mut Row) {
            row.curve("y").interpolation(Interpolation::Linear);
            row.ruler("high", Edge::above("y", 5), Edge::below("y", 5));
        }
    }

    fn recording(points: &[(f64, i32)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x");
        let (x, y) = (rec.real("x", 2), rec.int::<i32>("y"));
        rec.unit(x, "Hz");
        for (t, point) in (0..).zip(points) {
            rec.tick(t);
            rec.set(x, point.0);
            rec.set(y, point.1);
        }
        rec.finish()
    }

    /// The values that label an axis on which each tick is `width` wide.
    fn labels(values: &[i128], width: f64) -> Option<Vec<i128>> {
        let numbers: Vec<(Tick, i128)> = (0..).map(Tick).zip(values.iter().copied()).collect();
        let axis = XAxis {
            name: String::new(),
            unit: None,
            values: Vec::new(),
            rounds: rounds(&numbers),
            numbers,
            decimals: 0,
        };
        let mut at = 0.0;
        let ticks = (0..).map(Tick).zip(values).map(|(tick, value)| {
            let from = at;
            at += width;
            let to = from + f64::from(u32::try_from(value.to_string().len()).unwrap() + 1) * CHAR;
            Label { from, to, tick }
        });
        let ticks: Vec<Label> = ticks.collect();
        let value = |label: &Label| values[usize::try_from(label.tick.0).unwrap()];
        axis.labels(&ticks)
            .map(|labels| labels.iter().map(value).collect())
    }

    #[test]
    fn round_values_label_the_axis() {
        let decade = [10, 12, 16, 20, 25, 31, 40, 50, 63, 80];
        let scale = |by: i128| decade.map(|x| x * by);
        let logarithmic = [scale(1), scale(10), scale(100)].concat();
        let narrow = labels(&logarithmic, 6.0);
        assert_eq!(narrow.unwrap(), [10, 100, 1000]);
        let wide = labels(&logarithmic, 16.0);
        assert_eq!(wide.unwrap(), [10, 20, 50, 100, 200, 500, 1000, 2000, 5000]);

        let linear: Vec<i128> = (-20..=20).collect();
        assert_eq!(labels(&linear, 4.0).unwrap(), [-20, -10, 0, 10, 20]);
        assert_eq!(
            labels(&linear, 8.0).unwrap(),
            [-20, -15, -10, -5, 0, 5, 10, 15, 20]
        );

        // None is round.
        assert_eq!(labels(&[33], 16.0), None);
        assert_eq!(
            labels(&[i128::MIN, i128::MAX], 400.0),
            Some(vec![i128::MIN, i128::MAX])
        );
    }

    #[test]
    fn values_instead_of_the_time() {
        let w = recording(&[(1.0, 0), (2.5, 8), (5.0, 9), (10.0, 1), (20.0, 0)]);
        let plain = TermOptions::default();
        let text = terminal(&w, &View::of(Over), &plain);
        assert!(text.contains("\nx [Hz]"), "{text}");
        assert!(text.contains("2.5–10 Hz"), "{text}");
        let svg = document(&w, &View::of(Over)).text;
        assert!(
            svg.contains(">x [Hz]<") && svg.contains(">2.5–10 Hz<"),
            "{svg}"
        );
        for picture in [text, svg] {
            assert!(
                !picture.contains("tick") && !picture.contains("not shown"),
                "{picture}"
            );
        }

        let new = recording(&[(1.0, 0), (2.5, 8), (5.0, 7), (10.0, 2)]);
        let text = terminal_diff(&w, &new, &diff(&w, &new), &View::of(Over), &plain);
        assert!(text.contains("y: differs 5–10 Hz"), "{text}");
        assert!(text.contains("end: 20 Hz → 10 Hz"), "{text}");
        // The accepted recording goes on.
        let axis = text
            .lines()
            .find(|line| line.starts_with("x [Hz]"))
            .unwrap();
        assert!(axis.contains("20"), "{text}");
    }

    /// Points that only one recording has are a line of text, and the curves are where they belong.
    #[test]
    fn other_points_are_seen() {
        let old = recording(&[(1.0, 0), (2.0, 8), (5.0, 9)]);
        let new = recording(&[(1.0, 0), (3.0, 8), (5.0, 9)]);
        let diff = diff(&old, &new);
        let svg = document_diff(&old, &new, &diff, &View::of(Over)).text;
        assert!(svg.contains("x: 1 point missing, 1 point extra"), "{svg}");
        let text = terminal_diff(&old, &new, &diff, &View::of(Over), &TermOptions::default());
        assert!(text.contains("x: 1 point missing, 1 point extra"), "{text}");
        let axis = text
            .lines()
            .find(|line| line.starts_with("x [Hz]"))
            .unwrap();
        for value in ["1", "2", "3", "5"] {
            assert!(axis.contains(value), "{text}");
        }
    }

    /// The first two columns are where a row starts, and how far it goes.
    #[test]
    fn tables_over_a_signal() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x").every(1.0);
        let x = rec.real("x", 1);
        rec.unit(x, "mm");
        let step = rec.text("step");
        for t in 0..=10_u8 {
            rec.tick(t.into());
            rec.set(x, f64::from(if t < 6 { 2 * t } else { 20 - 2 * t }));
            rec.set(step, if t < 2 { "a" } else { "b" });
        }
        let view = View::of(crate::Table::of(["step"]));
        let text = document(&rec.finish(), &view).text;
        assert!(text.contains("@ \\[mm\\] | for \\[mm\\]"), "{text}");
        assert!(
            text.contains("| 0 | 4 | a |") && text.contains("| 4 | 16 | b |"),
            "{text}"
        );
    }
}
