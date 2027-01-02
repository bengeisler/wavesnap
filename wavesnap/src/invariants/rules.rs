//! The rules. Each one runs a test twice, with one difference, and panics if something else differs than what should.

use std::collections::BTreeSet;
use std::time::Duration;

use super::program::{Edit, Program, found, lines, ticks};
use super::types;
use crate::diff::{Change, MessageDiff};
use crate::{Edge, Recorder, Recording, Timebase, diff};

/// Whatever the type: exactly the values differ that are too far apart, and nothing else. This is the promise of wavesnap.
pub(super) fn exactly_what_differs_fails(old: &Program, edits: &[Edit]) {
    let new = old.with(edits);
    // Then there is also a new signal.
    if old.lens() != new.lens() {
        return;
    }
    let (a, b) = (old.run(), new.run());
    assert_eq!(found(&diff(&a, &b)), old.expected(&new));
    // The same for two recordings of one test. An empty one can't be compared there.
    if a.ids().any(|id| !a.trace(id).changes().is_empty()) {
        assert_eq!(
            found(&crate::runtime::difference(&a, &b)),
            old.expected(&new)
        );
    }
}

/// One other value changes its own line, and the one where the value goes back. No other line is different.
pub(super) fn one_value_is_one_line(old: &Program, edit: &Edit) {
    let new = old.with(std::slice::from_ref(edit));
    if old.lens() != new.lens() {
        return;
    }
    let field = &types::all()[old.fields[edit.field % old.fields.len()]];
    let t = edit.cycle % old.cycles.len();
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
    assert_eq!(others(&old.run()), others(&new.run()));
}

/// If the test goes on, what has been recorded so far stays as it is.
pub(super) fn the_past_stays(program: &Program, cycles: usize) {
    let less = program.up_to(1 + cycles % program.cycles.len());
    // A list that gets longer later is a new signal.
    if less.lens() != program.lens() {
        return;
    }
    let (less, all) = (less.run(), program.run());
    for (decl, later) in less.signals().iter().zip(all.signals()) {
        assert_eq!(&decl.path, &later.path);
        assert!(decl.unit == later.unit && decl.tolerance == later.tolerance);
    }
    let (less, all) = (ticks(&less), ticks(&all));
    assert_eq!(&less[..], &all[..less.len()]);
}

/// What else is recorded makes no difference to a signal.
pub(super) fn signals_are_independent(program: &Program, field: usize) {
    if program.fields.len() == 1 {
        return;
    }
    let less = program.without_field(field % program.fields.len()).run();
    let all = program.run();
    for id in less.ids() {
        let other = all.lookup(less.decl(id).path.as_str()).unwrap();
        assert_eq!(less.decl(id), all.decl(other));
        assert_eq!(less.trace(id).changes(), all.trace(other).changes());
    }
    let d = diff(&less, &all);
    assert!(
        d.signals
            .iter()
            .all(|signal| signal.change == Change::Extra)
    );
}

/// The same for the fields of messages, and for when a message arrives.
pub(super) fn exactly_this_message_fails(
    program: &Program,
    edit: &Edit,
    delays: &[Option<usize>; 8],
    delay: Option<usize>,
    changes_arrival: bool,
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
    let at = edit.cycle % program.cycles.len();
    let (mut new, mut new_delays) = (program.clone(), *delays);
    if changes_arrival {
        new_delays[at] = delay;
    } else {
        new = program.with(std::slice::from_ref(edit));
    }
    if program.lens() != new.lens() {
        return;
    }
    let fails = !program.expected(&new).is_empty() || *delays != new_delays;
    let d = diff(&run(program, delays), &run(&new, &new_delays));
    assert!(d.fields.is_empty() && d.signals.is_empty(), "{d:#?}");
    let places: Vec<usize> = d
        .messages
        .iter()
        .map(|message| match message {
            MessageDiff::Changed {
                expected, actual, ..
            } if expected == actual => *actual,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(places, if fails { vec![at] } else { vec![] });
}

/// With a tolerance of the time, one step may be this much later or earlier, and no more.
pub(super) fn a_step_can_be_a_bit_later(
    field: usize,
    values: [usize; 2],
    later: i64,
    allowed: u64,
) {
    let all = types::all();
    let field = &all[field % all.len()];
    let values = values.map(|value| value % field.count);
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
    let [old, new] = if later < 0 {
        [values[0], values[1]]
    } else {
        [values[1], values[0]]
    };
    let differs = (field.fails)(old, new).contains(&true);
    let d = diff(&run(15), &run(15 + later));
    assert_eq!(
        !d.is_empty(),
        differs && later.unsigned_abs() > allowed,
        "{d:#?}"
    );
}

/// The time before the trigger doesn't matter.
pub(super) fn nobody_knows_how_long_it_waited(program: &Program, wait: u64) {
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
    assert_eq!(run(0), run(wait));
}

/// With time stamps, the clock can start anywhere.
pub(super) fn nobody_knows_the_start_of_the_clock(program: &Program, gaps: &[u64; 8], start: u64) {
    let all = types::all();
    let run = |start: u64| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(5)));
        let fields: Vec<types::Record> = program
            .fields
            .iter()
            .map(|i| (all[*i].start)(&mut rec))
            .collect();
        let mut now = Duration::from_micros(start);
        for (cycle, gap) in program.cycles.iter().zip(gaps) {
            rec.at(now);
            now += Duration::from_millis(*gap);
            for (record, value) in fields.iter().zip(cycle) {
                record(&mut rec, *value);
            }
        }
        rec.finish()
    };
    assert_eq!(run(0), run(start));
}

/// Over a signal, one more point doesn't change the others. They are durations or numbers, in any order of size.
pub(super) fn points_are_independent(points: &[u32], more: u32, is_duration: bool) {
    let run = |points: &[u32]| {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x");
        let (time, number) = (
            is_duration.then(|| rec.duration("x")),
            (!is_duration).then(|| rec.real("x", 1)),
        );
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
    let mut all = points.to_vec();
    all.push(more);
    all.sort_unstable();
    // The number of a point can change, but not what it is.
    let of = |points: &[u32]| -> BTreeSet<String> {
        ticks(&run(points))
            .iter()
            .map(|tick| tick.split_once('\n').unwrap().1.to_owned())
            .collect()
    };
    let (less, all) = (of(points), of(&all));
    assert!(less.is_subset(&all), "{less:#?} {all:#?}");
    assert_eq!(less.len() + 1, all.len());
}
