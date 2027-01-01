//! Chapter 6: Homing Mode (`HM`, mode 6, Method 17), `0x607C` home offset, and undefined position.

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, cw, sw};
use cia402::{Axis, DriveConfig};
use common::change;
use wavesnap::{
    Edge, Interpolation, Plot, Radix, Recorder, Recording, Timebase, View, assert_snapshot, sample,
};

fn homing(switch_broken: bool) -> Recording {
    let mut axis = Axis::new(DriveConfig {
        home_switch_broken: switch_broken,
        ..DriveConfig::default()
    });
    axis.enable(Mode::Homing);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::Homing,
        target_position: 0.0,
    };
    let mut last_error = 0_u16;

    for t in 0..900 {
        // Rising edge on bit 4 starts homing (HM mode).
        rx.controlword = if (10..30).contains(&t) {
            cw::ENABLE_OP_CMD | cw::OP_BIT4
        } else {
            cw::ENABLE_OP_CMD
        };

        let tx = axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            s.field("controlword", rx.controlword);
            s.field("statusword", tx.statusword);
            s.field("switch", drive.home_switch());
            sample!(s, drive => { velocity: prec(1).unit("mm/s") });
            // `None` before homing completes -> recorded as undefined (`x`).
            s.field("position", tx.position).prec(1).unit("mm");
        });
        if tx.error_code != last_error {
            last_error = tx.error_code;
            if last_error != 0 {
                rec.log(&format!("0x603F homing error {last_error:#06x}"));
            }
        }
    }
    rec.finish()
}

fn homing_view() -> View {
    let plot = Plot::of([
        "controlword",
        "statusword",
        "switch",
        "velocity",
        "position",
    ])
    .interpolation("velocity", Interpolation::Linear)
    .interpolation("position", Interpolation::Linear)
    .marker(
        "bit 4 rises: start homing",
        Edge::bit_rise("controlword", 4),
    )
    .marker(
        "switch falls: position = 0x607C (10 mm)",
        Edge::defined("position"),
    )
    .ruler(
        "homing",
        Edge::bit_rise("controlword", 4),
        Edge::defined("position"),
    );

    View::of(plot)
        .title("Homing Method 17: seek negative switch fast, leave slowly, apply 0x607C offset")
        .explain(
            "position",
            "unknown (x) until homing attains zero (statusword bit 12)",
        )
        .explain(
            "0x1637",
            "OperationEnabled + TargetReached (bit 10) + HomingAttained (bit 12)",
        )
        .radix("controlword", Radix::Hex)
        .radix("statusword", Radix::Hex)
}

#[test]
fn homing_method_17() {
    let recording = homing(false);
    assert_snapshot("homing", &recording, &homing_view());
}

#[test]
fn homing_with_broken_switch() {
    let accepted = homing(false);
    let broken = homing(true);
    let view = View::of(
        Plot::of(["statusword", "switch", "velocity", "position"])
            .interpolation("velocity", Interpolation::Linear)
            .interpolation("position", Interpolation::Linear)
            .marker(
                "bit 13 rises: Homing Error",
                Edge::bit_rise("statusword", 13),
            ),
    )
    .title("Broken home switch: drive hits negative limit and sets bit 13")
    .radix("statusword", Radix::Hex);
    let _ = sw::OP_BIT13;
    change("ch06_broken_switch", &accepted, &broken, &view);
}
