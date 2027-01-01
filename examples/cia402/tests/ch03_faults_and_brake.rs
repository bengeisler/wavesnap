//! Chapter 3: Fault reaction, bit-7 rising-edge fault reset, and the holding brake.

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, State, cw, sw};
use cia402::{Axis, DriveConfig};
use common::change;
use wavesnap::{
    Edge, Interpolation, Plot, Radix, Recorder, Recording, Timebase, View, assert_snapshot, sample,
};

fn fault_and_reset(hold_bit7_early: bool) -> Recording {
    let config = DriveConfig {
        pre_homed: true,
        obstacle: Some(60.0),
        ..DriveConfig::default()
    };
    let mut axis = Axis::new(config);
    axis.enable(Mode::ProfilePosition);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.trigger(Edge::becomes("state", "FaultReactionActive"))
        .before(15)
        .after(130);

    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::ProfilePosition,
        target_position: 120.0,
    };
    let mut fault_cycles = 0_u32;
    let mut last_error = 0_u16;

    for t in 0..700 {
        rx.controlword = match axis.drive.state {
            State::OperationEnabled => {
                let new_sp = if (5..20).contains(&t) { cw::OP_BIT4 } else { 0 };
                cw::ENABLE_OP_CMD | new_sp
            }
            State::FaultReactionActive => {
                if hold_bit7_early {
                    cw::FAULT_RESET
                } else {
                    cw::DISABLE_VOLTAGE
                }
            }
            State::Fault => {
                fault_cycles += 1;
                if hold_bit7_early || (20..40).contains(&fault_cycles) {
                    cw::FAULT_RESET
                } else {
                    cw::DISABLE_VOLTAGE
                }
            }
            State::SwitchOnDisabled => cw::SHUTDOWN,
            State::ReadyToSwitchOn => cw::SWITCH_ON_CMD,
            _ => cw::DISABLE_VOLTAGE,
        };

        let tx = axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("controlword", rx.controlword);
            s.field("statusword", tx.statusword);
            sample!(s, drive => {
                state,
                brake_opens,
                torque: prec(0).unit("%"),
                following_error: prec(1).unit("mm"),
            });
        });
        if tx.error_code != last_error {
            last_error = tx.error_code;
            if last_error != 0 {
                rec.log(&format!("0x603F fault {last_error:#06x}"));
            }
        }
    }
    rec.finish()
}

fn fault_view() -> View {
    let plot = Plot::of([
        "controlword",
        "statusword",
        "state",
        "brake_opens",
        "torque",
        "following_error",
    ])
    .interpolation("following_error", Interpolation::Linear)
    .marker("bit 7 rises: Fault Reset", Edge::bit_rise("controlword", 7))
    .ruler(
        "brake hold",
        Edge::fall("brake_opens"),
        Edge::below("torque", 1),
    )
    .ruler(
        "in Fault",
        Edge::bits_become("statusword", sw::FAULT_MASK.into(), sw::FAULT_BITS.into()),
        Edge::bits_become(
            "statusword",
            sw::FAULT_MASK.into(),
            sw::DISABLED_BITS.into(),
        ),
    );

    View::of(plot)
        .title("Following-error fault reaction and rising-edge reset")
        .radix("controlword", Radix::Hex)
        .radix("statusword", Radix::Hex)
}

#[test]
fn fault_reaction_and_reset() {
    let recording = fault_and_reset(false);
    assert_snapshot("fault_reset", &recording, &fault_view());
}

#[test]
fn held_bit7_does_not_reset() {
    let accepted = fault_and_reset(false);
    let stuck = fault_and_reset(true);
    change("ch03_stuck_reset", &accepted, &stuck, &fault_view());
}

fn full_lift(brake_opens_after: u32) -> Recording {
    let config = DriveConfig {
        pre_homed: true,
        brake_opens_after,
        ..DriveConfig::default()
    };
    let mut axis = Axis::new(config);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        mode: Mode::ProfilePosition,
        target_position: 150.0,
        ..RxPdo::default()
    };
    let mut enabled_at = None;

    for t in 0..800 {
        rx.controlword = match axis.drive.state {
            State::NotReadyToSwitchOn => cw::DISABLE_VOLTAGE,
            State::ReadyToSwitchOn => cw::SWITCH_ON_CMD,
            State::SwitchedOn => cw::ENABLE_OP_CMD,
            State::OperationEnabled => {
                let start = *enabled_at.get_or_insert(t);
                if (start + 10..start + 25).contains(&t) {
                    cw::ENABLE_OP_CMD | cw::OP_BIT4
                } else {
                    cw::ENABLE_OP_CMD
                }
            }
            _ => cw::SHUTDOWN,
        };
        axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            sample!(s, drive => {
                state,
                brake_opens,
                torque: prec(0).unit("%"),
            });
            s.field("position", drive.raw_position()).prec(2).unit("mm");
        });
    }
    rec.finish()
}

#[test]
fn early_brake_shows_closeup() {
    let accepted = full_lift(40);
    let early = full_lift(0);
    let view = View::of(Plot::all().interpolation("position", Interpolation::Linear))
        .title("Vertical axis: early brake release lets the load sag");
    assert_snapshot("full_lift", &accepted, &view);
    change("ch03_early_brake", &accepted, &early, &view);
}
