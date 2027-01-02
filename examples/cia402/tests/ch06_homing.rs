//! Chapter 6: Homing Mode (`HM`, mode 6, Method 17), `0x607C` home offset, and undefined position.

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, cw};
use cia402::{Axis, DriveConfig};
use common::{change, controlword, statusword};
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Timebase, View, assert_snapshot, sample,
};

fn homing(switch_broken: bool) -> Recording {
    let cw_reg = controlword().bit(4, "homing_start");
    let sw_reg = statusword()
        .bit(12, "homing_attained")
        .bit(13, "homing_error");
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
            s.field("controlword", rx.controlword).bits(&cw_reg);
            s.field("statusword", tx.statusword).bits(&sw_reg);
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
        Edge::rise("controlword.homing_start"),
    )
    .marker(
        "switch falls: position = 0x607C (10 mm)",
        Edge::defined("position"),
    )
    .ruler(
        "homing",
        Edge::rise("controlword.homing_start"),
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
                Edge::rise("statusword.homing_error"),
            ),
    )
    .title("Broken home switch: drive hits negative limit and sets bit 13");
    change("ch06_broken_switch", &accepted, &broken, &view);
}
