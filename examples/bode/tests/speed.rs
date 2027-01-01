//! The tests and the Bode plot of the README. `change` draws the pictures of what goes wrong.

mod common;

use std::time::Duration;

use bode::{Axis, Controller, Notch};
use common::{change, measure};
use wavesnap::render::{TermOptions, terminal};
use wavesnap::{
    Edge, Interpolation, Output, Plot, Recorder, Recording, Representation, Row, Section, Timebase,
    View, assert_snapshot, sample,
};

const README: &str = include_str!("../README.md");

/// All code in the README is from here.
#[test]
fn readme() {
    let words = |text: &str| text.split_whitespace().collect::<String>();
    let all = words(include_str!("speed.rs"));
    for block in README.split("```rust\n").skip(1) {
        let (code, _) = block.split_once("```").unwrap();
        assert!(all.contains(&words(code)), "{code}");
    }
    let recording = frequency_response(MS_2, MS_2);
    let text = terminal(&recording, &View::of(Bode), &TermOptions::default());
    let (_, excerpt) = README.split_once("```text\n").unwrap();
    let (excerpt, _) = excerpt.split_once("```").unwrap();
    assert!(text.contains(excerpt.trim_end()), "{text}");
}

const MS_1: Duration = Duration::from_millis(1);
const MS_2: Duration = Duration::from_millis(2);

/// The filter should have the same cycle as the controller.
fn controller(cycle: Duration, cycle_of_filter: Duration) -> Controller {
    Controller::new(cycle, Notch::new(80.0, cycle_of_filter))
}

/// The speed after the setpoint has jumped from 0 to 10 rad/s.
fn step_response(cycle: Duration, cycle_of_filter: Duration) -> Recording {
    let mut controller = controller(cycle, cycle_of_filter);
    let mut axis = Axis::default();
    let mut rec = Recorder::new(Timebase::cycles(MS_1));
    let speed = rec.real("speed", 1);
    rec.unit(speed, "rad/s");
    for t in 0..150 {
        rec.tick(t);
        rec.set(speed, axis.speed);
        if u128::from(t).is_multiple_of(cycle.as_millis()) {
            axis.run(controller.call(10.0 - axis.speed), cycle);
        }
    }
    rec.finish()
}

fn smooth() -> View {
    View::of(Plot::all().interpolation("speed", Interpolation::Linear))
}

#[test]
fn step() {
    assert_snapshot("step", &step_response(MS_2, MS_2), &smooth());
}

fn frequency_response(cycle: Duration, cycle_of_filter: Duration) -> Recording {
    let responses = measure(&controller(cycle, cycle_of_filter), cycle);
    let mut rec = Recorder::new(Timebase::ticks());
    for (t, response) in (0..).zip(&responses) {
        rec.tick(t);
        rec.sample_with("", response, |s, response| {
            sample!(s, response => {
                frequency: prec(2).unit("Hz"),
                gain: prec(1).unit("dB").tolerance(0.5),
                phase: prec(0).unit("°").tolerance(5.0),
            });
            s.field("gain_limit", 0).unit("dB");
            s.field("phase_limit", -180).unit("°");
        });
    }
    rec.finish()
}

#[test]
fn plain() {
    let recording = frequency_response(MS_2, MS_2);
    assert_snapshot("plain", &recording, &View::default());
}

/// Gain and phase over the frequency.
#[derive(Debug)]
struct Bode;

impl Representation for Bode {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.axis("frequency");
        row.curve("gain")
            .interpolation(Interpolation::Linear)
            .reference("gain_limit");
        row.marker("gain falls below 0 dB", Edge::below("gain", 0.0));
        row.curve("phase")
            .interpolation(Interpolation::Linear)
            .reference("phase_limit");
        row.marker("phase falls below -180°", Edge::below("phase", -180.0));
    }
}

#[test]
fn bode() {
    let recording = frequency_response(MS_2, MS_2);
    assert_snapshot("bode", &recording, &View::of(Bode));
}

#[test]
fn faster_cycle_with_old_filter() {
    let (accepted, new) = (step_response(MS_2, MS_2), step_response(MS_1, MS_2));
    change("step", &accepted, &new, &smooth());
    let (accepted, new) = (
        frequency_response(MS_2, MS_2),
        frequency_response(MS_1, MS_2),
    );
    change("bode", &accepted, &new, &View::of(Bode));
}
