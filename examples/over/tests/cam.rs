//! A cam: the test compares over the angle of the master. `change` draws the picture of what goes wrong.

mod common;

use std::time::Duration;

use common::change;
use over::cam::{Machine, cam};
use wavesnap::{
    Interpolation, Plot, Recorder, Recording, Timebase, View, assert_snapshot, diff, sample,
};

fn one_turn(mut machine: Machine) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.over("master").every(2.0);
    for t in 0.. {
        rec.tick(t);
        rec.sample_with("", &machine, |s, machine| {
            sample!(s, machine => {
                master: prec(1).unit("°"),
                slave: prec(1).unit("mm").tolerance(2.0),
            });
            s.field("cam", cam(machine.master))
                .prec(1)
                .unit("mm")
                .tolerance(0.1);
        });
        if machine.master >= 360.0 {
            break;
        }
        machine.cycle();
    }
    rec.finish()
}

fn with_cam() -> View {
    let plot = Plot::of(["slave"])
        .reference("cam", "slave")
        .interpolation("slave", Interpolation::Linear)
        .interpolation("cam", Interpolation::Linear);
    View::of(plot)
}

#[test]
fn pusher() {
    let recording = one_turn(Machine::new(60.0, 5));
    assert_snapshot("pusher", &recording, &with_cam());
}

#[test]
fn twice_as_fast() {
    let accepted = one_turn(Machine::new(60.0, 5));
    // With half the delay, the pusher is where it was.
    assert!(diff(&accepted, &one_turn(Machine::new(120.0, 3))).is_empty());
    change(
        "pusher",
        &accepted,
        &one_turn(Machine::new(120.0, 10)),
        &with_cam(),
    );
}
