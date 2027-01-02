//! Chapter 1: Step response, damping, and actuator saturation in the time domain.

mod common;

use std::time::Duration;

use common::{change, change_pair};
use control::Pt2Sim;
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Timebase, View, assert_agree, assert_snapshot,
};

fn step_response(zeta: f64, max_effort: Option<f64>, tolerance: Option<f64>) -> Recording {
    let mut plant = Pt2Sim::new(20.0, zeta, max_effort);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(2)));

    for t in 0..300 {
        let setpoint = if t >= 20 { 1.0 } else { 0.0 };
        plant.step(setpoint, 0.002);
        rec.tick(t);
        rec.sample_with("", &plant, |s, p| {
            s.field("setpoint", setpoint).prec(2);
            let mut y = s.field("output", p.position).prec(3);
            if let Some(tol) = tolerance {
                y = y.tolerance(tol);
            }
            drop(y);
            s.field("velocity", p.velocity).prec(1).unit("1/s");
        });
    }
    rec.finish()
}

fn step_view(title: &str) -> View {
    let plot = Plot::of(["output", "velocity"])
        .reference("output", "setpoint")
        .interpolation("output", Interpolation::Linear)
        .interpolation("velocity", Interpolation::Linear)
        .ruler(
            "rise time",
            Edge::above("setpoint", 0.5),
            Edge::above("output", 0.9),
        )
        .marker("overshoot", Edge::below("velocity", 0.0));
    View::of(plot).title(title)
}

#[test]
fn well_damped_pt2() {
    let recording = step_response(0.7, None, None);
    assert_snapshot(
        "pt2_damped",
        &recording,
        &step_view("PT2 step response (wn = 20 rad/s, zeta = 0.70)"),
    );
}

#[test]
fn underdamped_ringing() {
    let damped = step_response(0.7, None, None);
    let ringing = step_response(0.18, None, None);
    change(
        "ch01_underdamped",
        &damped,
        &ringing,
        &step_view("Lowering damping from zeta = 0.70 to 0.18 causes heavy ringing"),
    );
}

#[test]
fn linear_vs_saturated_drive() {
    let linear = step_response(0.7, None, Some(0.05));
    let generous = step_response(0.7, Some(1.2), Some(0.05));
    let view = View::of(
        Plot::of(["output"])
            .reference("output", "setpoint")
            .interpolation("output", Interpolation::Linear)
            .difference("output"),
    )
    .title("Linear model vs. actuator with effort limit");
    assert_agree(
        "linear_vs_limit",
        ("linear", &linear),
        ("limited", &generous),
        &view,
    );

    let tight = step_response(0.7, Some(0.6), Some(0.05));
    change_pair(
        "ch01_saturated",
        ("linear", &linear),
        ("saturated", &tight),
        &view,
    );
}
