//! Chapter 4: Quick Stop (`0x6040` bit 2 active-low) and option codes (`0x605A`).

mod common;

use std::time::Duration;

use cia402::od::{Mode, QuickStopOption, RxPdo, cw};
use cia402::{Axis, DriveConfig};
use common::{change, controlword};
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Timebase, View, assert_snapshot, sample,
};

fn quick_stop(option: QuickStopOption, resume: bool) -> Recording {
    let cw_reg = controlword();
    let config = DriveConfig {
        pre_homed: true,
        quick_stop_option: option,
        ..DriveConfig::default()
    };
    let mut axis = Axis::new(config);
    axis.enable(Mode::ProfilePosition);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::ProfilePosition,
        target_position: -200.0,
    };

    for t in 0..550 {
        rx.controlword = if (5..20).contains(&t) {
            cw::ENABLE_OP_CMD | cw::OP_BIT4
        } else if (260..390).contains(&t) {
            // Bit 2 is active-low: clearing it requests Quick Stop (0x0002).
            cw::QUICK_STOP_CMD
        } else if resume && t >= 410 {
            if (420..435).contains(&t) {
                cw::ENABLE_OP_CMD | cw::OP_BIT4
            } else {
                cw::ENABLE_OP_CMD
            }
        } else if t >= 390 {
            cw::QUICK_STOP_CMD
        } else {
            cw::ENABLE_OP_CMD
        };
        if resume && t >= 415 {
            rx.target_position = -200.0;
        }

        axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("controlword", rx.controlword).bits(&cw_reg);
            sample!(s, drive => {
                state,
                brake_opens,
                velocity: prec(0).unit("mm/s"),
                demand_velocity: prec(0).unit("mm/s"),
                torque: prec(0).unit("%"),
            });
            s.field("position", drive.raw_position()).prec(1).unit("mm");
        });
    }
    rec.finish()
}

fn quick_stop_view() -> View {
    let plot = Plot::of([
        "controlword",
        "state",
        "brake_opens",
        "velocity",
        "torque",
        "position",
    ])
    .reference("velocity", "demand_velocity")
    .range("velocity", -650.0, 50.0)
    .interpolation("velocity", Interpolation::Linear)
    .interpolation("position", Interpolation::Linear)
    .marker(
        "bit 2 falls: Quick Stop",
        Edge::fall("controlword.quick_stop"),
    )
    .ruler(
        "decel",
        Edge::becomes("state", "QuickStopActive"),
        Edge::above("velocity", -1),
    );

    View::of(plot)
        .title("Quick Stop while lowering (0x605A = 2: quick-stop ramp to SwitchOnDisabled)")
}

#[test]
fn quick_stop_ramp() {
    let ramp = quick_stop(QuickStopOption::QuickStopRamp, false);
    assert_snapshot("quick_stop_ramp", &ramp, &quick_stop_view());
}

#[test]
fn quick_stop_stay_and_resume() {
    let ramp = quick_stop(QuickStopOption::QuickStopRamp, false);
    let stay = quick_stop(QuickStopOption::QuickStopStay, true);
    change("ch04_option_stay", &ramp, &stay, &quick_stop_view());
}

#[test]
fn quick_stop_coast() {
    let ramp = quick_stop(QuickStopOption::QuickStopRamp, false);
    let coast = quick_stop(QuickStopOption::Disable, false);
    change("ch04_option_coast", &ramp, &coast, &quick_stop_view());
}
