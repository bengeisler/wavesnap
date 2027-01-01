//! A Bode plot: the test compares over the frequency. `change` draws the pictures of what goes wrong.

mod common;

use std::f64::consts::TAU;
use std::time::Duration;

use common::change;
use over::belt::{Axis, Controller, Notch};
use wavesnap::render::{TermOptions, terminal};
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Timebase, View, assert_snapshot, sample,
};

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
    rec.over("frequency");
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

fn bode_plot() -> View {
    let plot = Plot::of(["gain", "phase"])
        .interpolation("gain", Interpolation::Linear)
        .interpolation("phase", Interpolation::Linear)
        .reference("gain_limit", "gain")
        .reference("phase_limit", "phase")
        .marker("gain falls below 0 dB", Edge::below("gain", 0.0))
        .marker("phase falls below -180°", Edge::below("phase", -180.0));
    View::of(plot)
}

#[test]
fn bode() {
    let recording = frequency_response(MS_2, MS_2);
    assert_snapshot("bode", &recording, &bode_plot());
    let text = terminal(&recording, &bode_plot(), &TermOptions::default());
    let readme = include_str!("../README.md");
    assert!(readme.contains(text.trim_end()), "{text}");
}

#[test]
fn faster_cycle_with_old_filter() {
    let (accepted, new) = (step_response(MS_2, MS_2), step_response(MS_1, MS_2));
    change("step", &accepted, &new, &smooth());
    let (accepted, new) = (
        frequency_response(MS_2, MS_2),
        frequency_response(MS_1, MS_2),
    );
    change("bode", &accepted, &new, &bode_plot());
}

/// How controller and axis together react to one frequency.
struct Response {
    /// In Hz.
    frequency: f64,
    /// How strongly, in dB.
    gain: f64,
    /// How late, in degrees of a period. Negative, because it is late.
    phase: f64,
}

/// Measures the response from 1 to 200 Hz. A decade has 20 frequencies, the steps of the series R20. Each one is larger than
/// the last by about the same factor.
fn measure(controller: &Controller, cycle: Duration) -> Vec<Response> {
    const STEPS: [f64; 20] = [
        1.0, 1.12, 1.25, 1.4, 1.6, 1.8, 2.0, 2.24, 2.5, 2.8, 3.15, 3.55, 4.0, 4.5, 5.0, 5.6, 6.3,
        7.1, 8.0, 9.0,
    ];
    let decades = [1.0, 10.0, 100.0].into_iter();
    let frequencies = decades.flat_map(|decade| STEPS.map(|step| step * decade));
    let mut last = -140.0;
    frequencies
        .take_while(|frequency| *frequency <= 200.0)
        .map(|frequency| {
            let (gain, phase) = measure_at(frequency, controller.clone(), cycle);
            // 190° late is the same as 170° early. What is closer to the last one is right.
            let turns: f64 = ((phase - last) / 360.0_f64).round();
            last = phase - 360.0 * turns;
            Response {
                frequency,
                gain,
                phase: last,
            }
        })
        .collect()
}

/// Sends a sine through controller and axis, and compares it with the speed that comes out.
#[allow(clippy::cast_precision_loss, reason = "a few thousand samples")]
fn measure_at(frequency: f64, mut controller: Controller, cycle: Duration) -> (f64, f64) {
    // In s. Until then, the axis has settled.
    const START: f64 = 5.0;
    let periods = (2.0 * frequency).ceil();
    let end = START + periods / frequency;
    let mut axis = Axis::default();
    let mut samples = Vec::new();
    let mut time = 0.0;
    while time < end {
        let angle = TAU * frequency * time;
        if time >= START {
            samples.push((angle, axis.speed));
        }
        axis.run(controller.call(angle.sin()), cycle);
        time += cycle.as_secs_f64();
    }
    let count = samples.len() as f64;
    let mean = samples.iter().map(|(_, speed)| speed).sum::<f64>() / count;
    let part = |wave: fn(f64) -> f64| {
        let products = samples.iter().map(|(a, speed)| (speed - mean) * wave(*a));
        2.0 * products.sum::<f64>() / count
    };
    let (in_time, late) = (part(f64::sin), part(f64::cos));
    let gain = 20.0 * in_time.hypot(late).log10();
    (gain, late.atan2(in_time).to_degrees())
}
