//! Tries the [rules](super::rules) with random programs.

use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::sample::{Index, subsequence};

use super::exact::{self, Path};
use super::measured::{self, Event, Setup, Step};
use super::pictures::{self, Mistake};
use super::program::{Edit, Program};
use super::{fuzz, rules, types};
use crate::render::{document_diff, seen};
use crate::{Recorder, Tick, Timebase, View, diff};

fn edit() -> impl Strategy<Value = Edit> {
    any::<[Index; 3]>().prop_map(|all| {
        let [cycle, field, value] = all.map(|index| index.index(1 << 20));
        Edit {
            cycle,
            field,
            value,
        }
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

/// Steps of both sizes, so there are also several of them in one cycle, and several cycles in one of them.
fn path(far: u32) -> impl Strategy<Value = Path> {
    let step = (
        prop_oneof![0..20_u32, 0..far],
        prop_oneof![0..5_u32, 0..5_000_u32],
    );
    (prop::collection::vec(step, 1..7), any::<bool>())
        .prop_map(|(steps, falls)| Path::new(&steps, falls))
}

/// Of the fields with a tolerance, most of the others don't allow anything.
fn with_tolerance() -> impl Strategy<Value = Program> {
    program_of(|field| {
        let mut pairs = (0..field.count).flat_map(|old| (0..old).map(move |new| (old, new)));
        pairs.any(|(old, new)| !(field.fails)(old, new).contains(&true))
    })
}

fn step() -> impl Strategy<Value = Step> {
    let says = prop::option::weighted(0.3, 0..3_usize);
    (1..40_u64, -4..=4_i64, any::<bool>(), 0..3_u8, says).prop_map(
        |(long, speed, valve, mode, says)| Step {
            long,
            speed,
            valve,
            mode,
            says,
        },
    )
}

fn setup() -> impl Strategy<Value = Setup> {
    let limit = || {
        let event = prop_oneof![
            (-100..100_i64).prop_map(Event::Position),
            Just(Event::Valve)
        ];
        prop::option::of(event)
    };
    let after = prop::option::of(0..4_u64);
    let over = prop::option::of(prop_oneof![1..8_u32, 1..60_u32]);
    (1..20_u64, limit(), limit(), 0..3_u64, after, over).prop_map(
        |(period, start, until, before, after, over)| Setup {
            period,
            start,
            until,
            before,
            after,
            over,
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// So its code still works when someone needs it.
    #[test]
    fn a_fuzzer_finds_nothing(data in prop::collection::vec(any::<u8>(), 0..120)) {
        fuzz::check(&data);
    }

    #[test]
    fn exactly_what_differs_fails(old in program(), edits in prop::collection::vec(edit(), 0..4)) {
        rules::exactly_what_differs_fails(&old, &edits);
    }

    #[test]
    fn one_value_is_one_line(old in program(), edit in edit()) {
        rules::one_value_is_one_line(&old, &edit);
    }

    #[test]
    fn the_past_stays(program in program(), cycles in 0..8_usize) {
        rules::the_past_stays(&program, cycles);
    }

    #[test]
    fn signals_are_independent(program in program(), field in 0..4_usize) {
        rules::signals_are_independent(&program, field);
    }

    #[test]
    fn exactly_this_message_fails(
        program in program_of(|field| field.sample.is_some()),
        edit in edit(),
        delays in prop::array::uniform8(prop::option::of(0..4_usize)),
        delay in prop::option::of(0..4_usize),
        changes_arrival in any::<bool>(),
    ) {
        rules::exactly_this_message_fails(&program, &edit, &delays, delay, changes_arrival);
    }

    #[test]
    fn a_step_can_be_a_bit_later(
        field in 0..types::all().len(),
        values in any::<[Index; 2]>(),
        later in -4..=4_i64,
        allowed in 0..4_u64,
    ) {
        let values = values.map(|value| value.index(1 << 20));
        rules::a_step_can_be_a_bit_later(field, values, later, allowed);
    }

    #[test]
    fn nobody_knows_how_long_it_waited(program in program(), wait in 0..5_u64) {
        rules::nobody_knows_how_long_it_waited(&program, wait);
    }

    #[test]
    fn nobody_knows_the_start_of_the_clock(
        program in program(),
        gaps in prop::array::uniform8(1..30_u64),
        start in 0..100_000_000_u64,
    ) {
        rules::nobody_knows_the_start_of_the_clock(&program, &gaps, start);
    }

    #[test]
    fn points_are_independent(
        points in subsequence(vec![0_u32, 7, 500, 1_000, 51_000, 1_990_000, 2_000_000], 2..6),
        more in prop::sample::select(vec![3_u32, 250, 1_500, 3_000_000]),
        is_duration in any::<bool>(),
    ) {
        rules::points_are_independent(&points, more, is_duration);
    }

    #[test]
    fn values_at_time_stamps_are_exact(
        path in path(4_000),
        period in prop_oneof![1..50_u64, 1..1_000_u64],
        trigger in prop::option::of(0..2_000_i128),
    ) {
        exact::time_stamps(&path, period, trigger);
    }

    #[test]
    fn values_over_a_signal_are_exact(
        path in path(900),
        step in prop_oneof![0..9_u32, 0..400_u32],
        is_back in any::<bool>(),
        is_duration in any::<bool>(),
        piece in prop::option::of(any::<[u32; 2]>()),
    ) {
        exact::over_a_signal(&path, step, is_back, is_duration, piece);
    }

    #[test]
    fn one_more_look_changes_nothing(
        steps in prop::collection::vec(step(), 2..8),
        setup in setup(),
        more in prop::collection::vec(0..3_000_u64, 1..6),
        near in prop::collection::vec(0..200_u64, 0..6),
    ) {
        // Also some while it moves.
        let more: Vec<u64> = more.into_iter().chain(near.iter().map(|time| 1_000 + time)).collect();
        measured::one_more_look_changes_nothing(&steps, &setup, &more);
    }

    #[test]
    fn tolerances_are_exact(
        old in prop_oneof![-100..100_i32, any::<i32>()],
        apart in prop_oneof![-20..20_i32, -2_000_000..2_000_000],
        percent in 0..=10_000_u16,
        allowed in 0..30_u16,
    ) {
        exact::tolerance(old, old.saturating_add(apart), percent, allowed);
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

proptest! {
    // Each case draws many pictures.
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn the_page_marks_exactly_what_fails(old in program(), edits in prop::collection::vec(edit(), 0..4)) {
        pictures::the_page_marks_exactly_what_fails(&old, &edits);
    }

    #[test]
    fn what_passes_looks_like_it(
        old in with_tolerance(),
        edits in prop::collection::vec(edit(), 0..6),
        points in prop::collection::vec((-9..9_i32, -9..9_i32), 8),
        moves in prop::collection::vec((-2..=2_i32, -2..=2_i32), 1..4),
    ) {
        pictures::what_passes_looks_like_it(&old, &edits, &points, &moves);
    }

    #[test]
    fn what_fails_looks_like_it(
        program in program(),
        points in prop::collection::vec((-9..9_i32, -9..9_i32), 8),
        at in 0..8_usize,
        mistake in prop_oneof![
            prop_oneof![-20..=-3_i32, 3..20_i32].prop_map(Mistake::X),
            prop::sample::select(vec![Mistake::Bool, Mistake::Task, Mistake::Log, Mistake::Message]),
        ],
    ) {
        pictures::what_fails_looks_like_it(&program, &points, at, mistake);
    }

    #[test]
    fn of_many_messages_too(
        lost in prop::collection::vec(0..60_u32, 0..3),
        at in 0..60_u32,
        by in prop_oneof![-20..=-3_i32, 3..20_i32],
        is_lost: bool,
    ) {
        pictures::of_many_messages_too(&lost, at, by, is_lost);
    }

    #[test]
    fn exactly_this_message_is_marked(old in program(), edits in prop::collection::vec(edit(), 0..3)) {
        pictures::exactly_this_message_is_marked(&old, &edits);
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
