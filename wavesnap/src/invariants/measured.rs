//! A measurement gives the same recording, no matter when one looked.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::{Edge, Recorder, Recording, Timebase};

/// What happens from one time on, in milliseconds.
#[derive(Debug, Clone)]
pub(super) struct Step {
    /// How long it takes until the next step.
    pub(super) long: u64,
    /// By how many tenths the position changes in each millisecond.
    pub(super) speed: i64,
    pub(super) valve: bool,
    pub(super) mode: u8,
    /// Something is written down, and a message is sent that arrives after so many steps.
    pub(super) says: Option<usize>,
}

/// Where a recording starts or ends.
#[derive(Debug, Clone, Copy)]
pub(super) enum Event {
    /// The position gets past this number of tenths.
    Position(i64),
    Valve,
}

/// What one records of it.
#[derive(Debug, Clone)]
pub(super) struct Setup {
    pub(super) period: u64,
    /// The recording starts when the position rises or the valve opens, and ends when it falls or the valve closes.
    pub(super) start: Option<Event>,
    pub(super) until: Option<Event>,
    pub(super) before: u64,
    pub(super) after: Option<u64>,
    /// Over the position, with a point every so many tenths.
    pub(super) over: Option<u32>,
}

/// For so long, nothing happens before and after it, so there are always enough cycles.
const REST: u64 = 1_000;

/// At these times, one looks once more. All values are exact there, so one doesn't learn anything.
pub(super) fn one_more_look_changes_nothing(steps: &[Step], setup: &Setup, more: &[u64]) {
    let rest = |like: &Step| Step {
        long: REST,
        speed: 0,
        says: None,
        ..like.clone()
    };
    let (first, last) = (rest(&steps[0]), rest(&steps[steps.len() - 1]));
    let steps: Vec<Step> = [&[first][..], steps, &[last.clone(), last]].concat();
    if !happens(&steps, setup) {
        return;
    }
    let total: u64 = steps[..steps.len() - 1].iter().map(|step| step.long).sum();
    let more: Vec<u64> = more.iter().map(|time| time % total).collect();
    // Without a point, there is no recording, whenever one looked.
    let run = |more: &[u64]| {
        std::panic::catch_unwind(|| record(&steps, setup, more))
            .map_err(|e| e.downcast_ref::<String>().cloned())
    };
    assert_eq!(run(&[]), run(&more));
}

/// Whether the trigger occurs, and there are enough points.
fn happens(steps: &[Step], setup: &Setup) -> bool {
    let mut x = 0;
    let mut starts = setup.start.is_none();
    for pair in steps.windows(2) {
        let next = x + pair[0].speed * i64::try_from(pair[0].long).unwrap();
        starts |= match setup.start {
            Some(Event::Position(limit)) => x <= limit && limit < next,
            Some(Event::Valve) => !pair[0].valve && pair[1].valve,
            None => false,
        };
        x = next;
    }
    starts
}

fn record(steps: &[Step], setup: &Setup, looks: &[u64]) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(setup.period)));
    if let Some(step) = setup.over {
        rec.over("x").every(f64::from(step) / 10.0);
    }
    #[allow(clippy::cast_precision_loss, reason = "small numbers")]
    let real = |tenths: i64| tenths as f64 / 10.0;
    if let Some(start) = setup.start {
        let edge = match start {
            Event::Position(limit) => Edge::above("x", real(limit)),
            Event::Valve => Edge::rise("valve"),
        };
        let mut trigger = rec.trigger(edge);
        if let Some(until) = setup.until {
            let edge = match until {
                Event::Position(limit) => Edge::below("x", real(limit)),
                Event::Valve => Edge::fall("valve"),
            };
            trigger = trigger.until(edge);
        }
        trigger = trigger.before(setup.before);
        if let Some(after) = setup.after {
            trigger.after(after);
        }
    }
    let (x, time) = (rec.real("x", 1), rec.duration("time"));
    let (valve, mode, held) = (
        rec.bool("valve"),
        rec.int::<u8>("mode"),
        rec.real("held", 1),
    );
    rec.hold(held);
    let mut begin = 0;
    let mut position = 0;
    let mut sent = BTreeMap::new();
    // At the last one, there is nothing after it.
    for (i, step) in steps.iter().enumerate() {
        let end = begin + step.long;
        let mut times: Vec<u64> = (looks.iter().copied())
            .filter(|time| begin < *time && *time < end && i + 1 < steps.len())
            .collect();
        times.push(begin);
        times.sort_unstable();
        times.dedup();
        for now in times {
            rec.at(Duration::from_millis(now));
            let here = position + step.speed * i64::try_from(now - begin).unwrap();
            rec.set(x, real(here));
            rec.set(
                time,
                Duration::from_micros(u64::try_from(1_000_000 + here).unwrap()),
            );
            rec.set(valve, step.valve);
            rec.set(mode, step.mode);
            rec.set(held, f64::from(step.mode) / 2.0);
            if now > begin {
                continue;
            }
            for message in sent.remove(&i).into_iter().flatten() {
                rec.arrive(message);
            }
            if let Some(later) = step.says {
                rec.log(&format!("step {i}"));
                let message = rec.send("a", "b", "go");
                sent.entry(i + 1 + later)
                    .or_insert_with(Vec::new)
                    .push(message);
            }
        }
        position += step.speed * i64::try_from(step.long).unwrap();
        begin = end;
    }
    rec.finish()
}
