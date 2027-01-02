//! What has to be true for every test that someone writes with wavesnap.
//!
//! Other random tests start with a [`Recording`]. These start one step earlier, with what a test does: a small program runs twice,
//! with one difference. What may differ then is known without looking at how wavesnap works. So these tests also notice mistakes that
//! happen while recording, and they go all the way to the pictures.
//!
//! If someone finds a bug, think about what should always have been true, and add that here.

mod types;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use proptest::prelude::*;
use proptest::sample::{Index, subsequence};

pub use types::{ByHand, Sampled};

use crate::diff::{Change, Diff, MessageDiff, SignalDiff};
use crate::format::Snapshot;
use crate::render::{document_diff, seen};
use crate::{Edge, Recorder, Recording, Tick, Timebase, View, diff};

/// Records some fields in each cycle.
#[derive(Debug, Clone, PartialEq)]
struct Program {
    /// Their positions in [`types::all`].
    fields: Vec<usize>,
    /// Which of its values each field has in each cycle.
    cycles: Vec<Vec<usize>>,
}

/// One value is another one: in this cycle, of this field.
#[derive(Debug, Clone)]
struct Edit {
    cycle: Index,
    field: Index,
    value: Index,
}

fn edit() -> impl Strategy<Value = Edit> {
    any::<[Index; 3]>().prop_map(|[cycle, field, value]| Edit {
        cycle,
        field,
        value,
    })
}

fn program() -> impl Strategy<Value = Program> {
    program_of(|_| true)
}

fn program_of(has: fn(&types::Field) -> bool) -> impl Strategy<Value = Program> {
    let all = types::all();
    let fields: Vec<usize> = (0..all.len()).filter(|i| has(&all[*i])).collect();
    let cycles = prop::collection::vec(any::<[Index; 4]>(), 1..8);
    (subsequence(fields, 1..=4), cycles).prop_map(move |(fields, cycles)| {
        let value = |(index, field): (&Index, &usize)| index.index(all[*field].count);
        let cycle = |cycle: &[Index; 4]| cycle.iter().zip(&fields).map(value).collect();
        Program {
            cycles: cycles.iter().map(cycle).collect(),
            fields,
        }
    })
}

impl Program {
    fn with(&self, edits: &[Edit]) -> Self {
        let (mut new, all) = (self.clone(), types::all());
        for edit in edits {
            let field = edit.field.index(self.fields.len());
            let cycle = edit.cycle.index(self.cycles.len());
            new.cycles[cycle][field] = edit.value.index(all[self.fields[field]].count);
        }
        new
    }

    fn only(&self, field: usize) -> Self {
        Self {
            fields: vec![self.fields[field]],
            cycles: self.cycles.iter().map(|cycle| vec![cycle[field]]).collect(),
        }
    }

    fn without_field(&self, field: usize) -> Self {
        let mut new = self.clone();
        new.fields.remove(field);
        for cycle in &mut new.cycles {
            cycle.remove(field);
        }
        new
    }

    fn up_to(&self, cycles: usize) -> Self {
        Self {
            cycles: self.cycles[..cycles].to_vec(),
            ..self.clone()
        }
    }

    fn run(&self) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        self.record(&mut rec, 0);
        rec.finish()
    }

    /// From this tick on.
    fn record(&self, rec: &mut Recorder, from: u64) {
        let all = types::all();
        let fields: Vec<types::Record> = self.fields.iter().map(|i| (all[*i].start)(rec)).collect();
        for (t, cycle) in (from..).zip(&self.cycles) {
            rec.tick(t);
            for (record, value) in fields.iter().zip(cycle) {
                record(rec, *value);
            }
        }
    }

    /// The signals that should differ, and when.
    fn expected(&self, new: &Self) -> BTreeMap<String, BTreeSet<u64>> {
        let all = types::all();
        let mut out: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
        for (t, (old, new)) in (0..).zip(self.cycles.iter().zip(&new.cycles)) {
            for ((field, old), new) in self.fields.iter().zip(old).zip(new) {
                let field = &all[*field];
                for (i, fails) in (field.fails)(*old, *new).into_iter().enumerate() {
                    let path = if field.is_list {
                        format!("{}.{i}", field.path)
                    } else {
                        field.path.clone()
                    };
                    if fails {
                        out.entry(path).or_default().insert(t);
                    }
                }
            }
        }
        out
    }

    /// How many elements each list has at most, as each of them is a signal.
    fn lens(&self) -> BTreeMap<String, usize> {
        let all = types::all();
        let lists = self
            .fields
            .iter()
            .enumerate()
            .filter(|(_, field)| all[**field].is_list);
        let most = |i: usize, field: usize| {
            self.cycles
                .iter()
                .map(|cycle| (all[field].len)(cycle[i]))
                .max()
        };
        lists
            .map(|(i, field)| (all[*field].path.clone(), most(i, *field).unwrap_or(0)))
            .collect()
    }
}

/// The signals that differ, and when. Nothing else may differ.
fn found(d: &Diff) -> BTreeMap<String, BTreeSet<u64>> {
    assert!(
        d.messages.is_empty() && d.fields.is_empty() && d.log.is_empty(),
        "{d:#?}"
    );
    assert!(d.end.is_none() && d.notes.is_empty(), "{d:#?}");
    let of_signal = |signal: &SignalDiff| match &signal.change {
        Change::Changed {
            kind: None,
            unit: None,
            spans,
        } => (
            signal.path.to_string(),
            spans
                .iter()
                .flat_map(|span| span.start.0..span.end.0)
                .collect(),
        ),
        other => panic!("{}: {other:?}", signal.path),
    };
    d.signals.iter().map(of_signal).collect()
}

/// What the file has of each tick.
fn ticks(w: &Recording) -> Vec<String> {
    let text = Snapshot::new(w.clone()).to_string();
    let text = text.split("\nend @").next().unwrap();
    text.split("\n@").skip(1).map(str::to_owned).collect()
}

fn lines(w: &Recording) -> Vec<String> {
    Snapshot::new(w.clone())
        .to_string()
        .lines()
        .map(str::to_owned)
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Whatever the type: exactly the values differ that are too far apart, and nothing else. This is the promise of wavesnap.
    #[test]
    fn exactly_what_differs_fails(old in program(), edits in prop::collection::vec(edit(), 0..4)) {
        let new = old.with(&edits);
        // Then there is also a new signal.
        prop_assume!(old.lens() == new.lens());
        let (a, b) = (old.run(), new.run());
        prop_assert_eq!(found(&diff(&a, &b)), old.expected(&new));
        // The same for two recordings of one test. An empty one can't be compared there.
        if a.ids().any(|id| !a.trace(id).changes().is_empty()) {
            prop_assert_eq!(found(&crate::runtime::difference(&a, &b)), old.expected(&new));
        }
    }

    /// One other value changes its own line, and the one where the value goes back. No other line is different.
    #[test]
    fn one_value_is_one_line(old in program(), edit in edit()) {
        let new = old.with(std::slice::from_ref(&edit));
        prop_assume!(old.lens() == new.lens());
        let field = &types::all()[old.fields[edit.field.index(old.fields.len())]];
        let t = edit.cycle.index(old.cycles.len());
        let places = [format!("@{t}"), format!("@{}", t + 1)];
        let others = |w: &Recording| {
            let mut tick = String::new();
            let mut lines = lines(w);
            lines.retain(|line| {
                if line.starts_with('@') {
                    tick.clone_from(line);
                }
                let is_value = line.starts_with(&format!("  {}", field.path));
                // A tick without values has no line.
                !(places.contains(&tick) && (is_value || line.starts_with('@')))
            });
            lines
        };
        prop_assert_eq!(others(&old.run()), others(&new.run()));
    }

    /// If the test goes on, what has been recorded so far stays as it is.
    #[test]
    fn the_past_stays(program in program(), cycles in any::<Index>()) {
        let less = program.up_to(1 + cycles.index(program.cycles.len()));
        // A list that gets longer later is a new signal.
        prop_assume!(less.lens() == program.lens());
        let (less, all) = (less.run(), program.run());
        for (decl, later) in less.signals().iter().zip(all.signals()) {
            prop_assert_eq!(&decl.path, &later.path);
            prop_assert!(decl.unit == later.unit && decl.tolerance == later.tolerance);
        }
        let (less, all) = (ticks(&less), ticks(&all));
        prop_assert_eq!(&less[..], &all[..less.len()]);
    }

    /// What else is recorded makes no difference to a signal.
    #[test]
    fn signals_are_independent(program in program(), field in any::<Index>()) {
        if program.fields.len() == 1 {
            return Ok(());
        }
        let less = program.without_field(field.index(program.fields.len())).run();
        let all = program.run();
        for id in less.ids() {
            let other = all.lookup(less.decl(id).path.as_str()).unwrap();
            prop_assert_eq!(less.decl(id), all.decl(other));
            prop_assert_eq!(less.trace(id).changes(), all.trace(other).changes());
        }
        let d = diff(&less, &all);
        prop_assert!(d.signals.iter().all(|signal| signal.change == Change::Extra));
    }

    /// The same for the fields of messages, and for when a message arrives.
    #[test]
    fn exactly_this_message_fails(
        program in program_of(|field| field.sample.is_some()),
        edit in edit(),
        delays in prop::collection::vec(prop::option::of(0..4_usize), 8),
        delay in prop::option::of(0..4_usize),
        changes_arrival in any::<bool>(),
    ) {
        let all = types::all();
        let run = |program: &Program, delays: &[Option<usize>]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let count = program.cycles.len();
            let mut sent = Vec::new();
            for t in 0..count + 4 {
                rec.tick(t as u64);
                if let Some(cycle) = program.cycles.get(t) {
                    sent.push(Some(rec.send_with("a", "b", "go", cycle, |s, cycle| {
                        for (field, value) in program.fields.iter().zip(cycle) {
                            (all[*field].sample.unwrap())(s, *value);
                        }
                    })));
                }
                for (i, sent) in sent.iter_mut().enumerate() {
                    if delays[i].is_some_and(|delay| i + delay == t) {
                        rec.arrive(sent.take().unwrap());
                    }
                }
            }
            rec.finish()
        };
        let at = edit.cycle.index(program.cycles.len());
        let (mut new, mut new_delays) = (program.clone(), delays.clone());
        if changes_arrival {
            new_delays[at] = delay;
        } else {
            new = program.with(std::slice::from_ref(&edit));
        }
        prop_assume!(program.lens() == new.lens());
        let fails = !program.expected(&new).is_empty() || delays != new_delays;
        let d = diff(&run(&program, &delays), &run(&new, &new_delays));
        prop_assert!(d.fields.is_empty() && d.signals.is_empty(), "{:#?}", d);
        let places: Vec<usize> = d.messages.iter().map(|message| match message {
            MessageDiff::Changed { expected, actual, .. } if expected == actual => *actual,
            other => panic!("{other:?}"),
        }).collect();
        prop_assert_eq!(places, if fails { vec![at] } else { vec![] });
    }

    /// With a tolerance of the time, one step may be this much later or earlier, and no more.
    #[test]
    fn a_step_can_be_a_bit_later(
        field in 0..types::all().len(),
        values in any::<[Index; 2]>(),
        later in -4..=4_i64,
        allowed in 0..4_u64,
    ) {
        let field = &types::all()[field];
        let values = values.map(|value| value.index(field.count));
        let run = |at: i64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
            rec.time_tolerance(Duration::from_millis(10 * allowed));
            let record = (field.start)(&mut rec);
            for t in 0..30 {
                rec.tick(t);
                record(&mut rec, values[usize::from(t >= at.unsigned_abs())]);
            }
            rec.finish()
        };
        // In between, one of them has the first value, and the other one the second. A percentage is one of the accepted value.
        let [old, new] = if later < 0 { [values[0], values[1]] } else { [values[1], values[0]] };
        let differs = (field.fails)(old, new).contains(&true);
        let d = diff(&run(15), &run(15 + later));
        prop_assert_eq!(!d.is_empty(), differs && later.unsigned_abs() > allowed, "{:#?}", d);
    }

    /// The time before the trigger doesn't matter.
    #[test]
    fn nobody_knows_how_long_it_waited(program in program(), wait in 0..5_u64) {
        let run = |wait: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.trigger(Edge::rise("go")).before(1);
            let go = rec.bool("go");
            for t in 0..wait + 2 {
                rec.tick(t);
                rec.set(go, false);
            }
            rec.tick(wait + 2);
            rec.set(go, true);
            program.record(&mut rec, wait + 2);
            rec.finish()
        };
        prop_assert_eq!(run(0), run(wait));
    }

    /// With time stamps, the clock can start anywhere.
    #[test]
    fn nobody_knows_the_start_of_the_clock(
        program in program(),
        gaps in prop::collection::vec(1..30_u64, 8),
        start in 0..100_000_000_u64,
    ) {
        let all = types::all();
        let run = |start: u64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(5)));
            let fields: Vec<types::Record> =
                program.fields.iter().map(|i| (all[*i].start)(&mut rec)).collect();
            let mut now = Duration::from_micros(start);
            for (cycle, gap) in program.cycles.iter().zip(&gaps) {
                rec.at(now);
                now += Duration::from_millis(*gap);
                for (record, value) in fields.iter().zip(cycle) {
                    record(&mut rec, *value);
                }
            }
            rec.finish()
        };
        prop_assert_eq!(run(0), run(start));
    }

    /// Over a signal, one more point doesn't change the others. They are durations or numbers, in any order of size.
    #[test]
    fn points_are_independent(
        points in subsequence(vec![0_u32, 7, 500, 1_000, 51_000, 1_990_000, 2_000_000], 2..6),
        more in prop::sample::select(vec![3_u32, 250, 1_500, 3_000_000]),
        is_duration in any::<bool>(),
    ) {
        let run = |points: &[u32]| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.over("x");
            let (time, number) = (is_duration.then(|| rec.duration("x")), (!is_duration).then(|| rec.real("x", 1)));
            let y = rec.int::<u32>("y");
            for (t, point) in (0..).zip(points) {
                rec.tick(t);
                match (time, number) {
                    (Some(x), _) => rec.set(x, Duration::from_micros((*point).into())),
                    (_, Some(x)) => rec.set(x, f64::from(*point) / 10.0),
                    _ => unreachable!(),
                }
                rec.set(y, *point);
            }
            rec.finish()
        };
        let mut all = points.clone();
        all.push(more);
        all.sort_unstable();
        // The number of a point can change, but not what it is.
        let of = |points: &[u32]| -> BTreeSet<String> {
            ticks(&run(points)).iter().map(|tick| tick.split_once('\n').unwrap().1.to_owned()).collect()
        };
        let (less, all) = (of(&points), of(&all));
        prop_assert!(less.is_subset(&all), "{:#?} {:#?}", less, all);
        prop_assert_eq!(less.len() + 1, all.len());
    }
}

proptest! {
    /// The same in the pictures: what fails is there or has a line that names it, and nothing else looks like it fails.
    #[test]
    fn pictures_show_exactly_what_fails(old in program(), edits in prop::collection::vec(edit(), 1..3)) {
        let new = old.with(&edits);
        prop_assume!(old.lens() == new.lens());
        let expected = old.expected(&new);
        let (a, b) = (old.run(), new.run());
        let d = diff(&a, &b);
        let (columns, has_own_row) = seen::failing_columns(&a, &b, &d);
        let (time, signals): (BTreeSet<&str>, BTreeSet<&str>) =
            columns.iter().map(String::as_str).partition(|column| ["@", "for"].contains(column));
        for column in &signals {
            prop_assert!(expected.contains_key(*column), "`{}` in the table", column);
        }
        // A row that is only in one of them, or at another time, shows it as well.
        let moves = has_own_row || !time.is_empty();
        prop_assert!(!moves || a != b);
        for path in expected.keys() {
            prop_assert!(moves || signals.contains(path.as_str()), "`{}` in the table", path);
        }
        // Each field as a curve of its own.
        for field in 0..old.fields.len() {
            let (old, new) = (old.only(field), new.only(field));
            let expected: Vec<String> = old.expected(&new).into_keys().collect();
            let (a, b) = (old.run(), new.run());
            let svg = document_diff(&a, &b, &diff(&a, &b), &View::default()).text;
            if expected.is_empty() {
                prop_assert!(!svg.contains("class=\"differs"), "{}", svg);
            }
            // Of several signals, one can't tell which curve is which.
            if let [path] = &expected[..] {
                let has_states = b.decl(b.lookup(path).unwrap()).kind.decimals().is_none();
                prop_assert!(seen::shows(&svg, path, path, has_states), "`{}` in {}", path, svg);
            }
        }
    }
}

/// The list has all types, but each test also has to do something with them.
#[test]
fn the_tests_see_every_type() {
    let all = types::all();
    assert!(all.len() > 40);
    let paths: BTreeSet<&str> = all.iter().map(|field| field.path.as_str()).collect();
    assert_eq!(paths.len(), all.len(), "each has its own path");
    for field in &all {
        // Each field has a value that fails, so nothing is compared with itself only.
        let values = || 0..field.count;
        let has_failure =
            values().any(|old| values().any(|new| (field.fails)(old, new).contains(&true)));
        assert!(has_failure, "{}", field.path);
        let mut rec = Recorder::new(Timebase::ticks());
        let record = (field.start)(&mut rec);
        record(&mut rec, 1);
        let w = rec.finish();
        assert!(
            w.signals()[0].path.as_str().starts_with(&field.path),
            "{}",
            field.path
        );
        assert_eq!(w.end(), Tick(1));
    }
}
