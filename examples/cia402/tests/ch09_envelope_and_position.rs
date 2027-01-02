//! Chapter 9: Motor torque-speed envelope (`Plot::xy`, `XyPlot`) and position-domain analysis (`over`).

mod common;

use std::time::Duration;

use cia402::od::{Mode, RxPdo, cw};
use cia402::{Axis, Drive, DriveConfig};
use common::change;
use wavesnap::{
    Edge, Interpolation, Plot, Recorder, Recording, Timebase, View, XyPlot, assert_snapshot, sample,
};

fn move_with_envelope(profile_velocity: f64, bind: Option<(f64, f64, f64)>) -> Recording {
    let mut axis = Axis::new(DriveConfig {
        pre_homed: true,
        profile_velocity,
        bind,
        ..DriveConfig::default()
    });
    axis.enable(Mode::ProfilePosition);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::ProfilePosition,
        target_position: 180.0,
    };

    for t in 0..720 {
        rx.controlword = if (10..25).contains(&t) {
            cw::ENABLE_OP_CMD | cw::OP_BIT4
        } else {
            cw::ENABLE_OP_CMD
        };
        axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            sample!(s, drive => {
                velocity: prec(1).unit("mm/s"),
                torque: prec(1).unit("%").tolerance(2.0),
            });
            s.field("torque_limit", Drive::peak_torque_limit(drive.velocity))
                .prec(1)
                .unit("%");
            s.field("position", drive.raw_position()).prec(1).unit("mm");
        });
    }
    rec.finish()
}

#[test]
fn torque_speed_envelope() {
    let recording = move_with_envelope(400.0, None);
    let xy = XyPlot::of("velocity", "torque")
        .reference("velocity", "torque_limit")
        .range_x(-50.0, 450.0)
        .range_y(-20.0, 150.0)
        .marker("cruise reached", Edge::above("velocity", 395.0))
        .ruler(
            "accelerating",
            Edge::above("velocity", 5.0),
            Edge::above("velocity", 395.0),
        );
    let combined = Plot::of(["velocity", "torque"])
        .reference("torque", "torque_limit")
        .interpolation("velocity", Interpolation::Linear)
        .interpolation("torque", Interpolation::Linear)
        .xy("velocity", "torque");

    let view = View::of(xy)
        .also("with_curves", combined)
        .title("Torque-speed operating envelope vs. datasheet limit");
    assert_snapshot("envelope", &recording, &view);
}

fn move_over_position(profile_velocity: f64, bind: Option<(f64, f64, f64)>) -> Recording {
    let mut axis = Axis::new(DriveConfig {
        pre_homed: true,
        profile_velocity,
        bind,
        ..DriveConfig::default()
    });
    axis.enable(Mode::ProfilePosition);

    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.over("position").every(2.0);
    rec.trigger(Edge::above("position", 45.0))
        .before(1)
        .until(Edge::above("position", 135.0));

    let mut rx = RxPdo {
        controlword: cw::ENABLE_OP_CMD,
        mode: Mode::ProfilePosition,
        target_position: 180.0,
    };

    for t in 0..1000 {
        rx.controlword = if (5..20).contains(&t) {
            cw::ENABLE_OP_CMD | cw::OP_BIT4
        } else {
            cw::ENABLE_OP_CMD
        };
        axis.cycle(rx);
        rec.tick(t);
        rec.sample_with("", &axis.drive, |s, drive| {
            let pos = drive.raw_position();
            s.field("position", pos).prec(1).unit("mm").tolerance(0.5);
            // Only record friction torque (subtract inertial acceleration torque) so speed changes cancel cleanly.
            s.field("torque", drive.torque)
                .prec(1)
                .unit("%")
                .tolerance(5.0);
            // Discrete zone limit that jumps at 100 mm: `hold()` prevents interpolation across the jump.
            let zone_limit = if pos < 100.0 { 60.0 } else { 80.0 };
            s.field("zone_limit", zone_limit).prec(1).unit("%").hold();
        });
    }
    rec.finish()
}

#[test]
fn mechanical_bind_over_position() {
    let clean = move_over_position(400.0, None);
    let view = View::of(
        Plot::of(["torque"])
            .reference("torque", "zone_limit")
            .interpolation("torque", Interpolation::Linear),
    )
    .title("Torque over position: a bind at 80..110 mm stands out even at another speed");
    assert_snapshot("over_position", &clean, &view);

    // Slower speed (280 mm/s) AND a mechanical bind between 80 and 110 mm.
    let bound = move_over_position(280.0, Some((80.0, 110.0, 35.0)));
    change("ch09_bind_over_position", &clean, &bound, &view);
}

/// Rotary modulo axis (0..360 deg): `modulo(360.0)` prevents wrap-around from looking like reversal.
fn rotary_turn(rpm: f64, cam_bump: bool) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    rec.over("angle").every(10.0).modulo(360.0);
    let deg_per_ms = rpm * 360.0 / 60_000.0;

    for t in 0..1200_u32 {
        let total = f64::from(t) * deg_per_ms;
        if total >= 720.0 {
            break;
        }
        let angle = total % 360.0;
        let base_torque = 20.0 + 8.0 * (angle.to_radians()).sin();
        let bump = if cam_bump && (170.0..=210.0).contains(&angle) {
            25.0
        } else {
            0.0
        };
        rec.tick(u64::from(t));
        rec.sample_with("", &(angle, base_torque + bump), |s, (a, tq)| {
            s.field("angle", *a).prec(1).unit("°").tolerance(1.0);
            s.field("torque", *tq).prec(1).unit("%").tolerance(2.0);
        });
    }
    rec.finish()
}

#[test]
fn rotary_modulo_axis() {
    let clean = rotary_turn(120.0, false);
    let view = View::of(Plot::all().interpolation("torque", Interpolation::Linear))
        .also("polar", XyPlot::polar("angle", "torque"))
        .title("Rotary axis over modulo 360°: two full turns");
    assert_snapshot("rotary_modulo", &clean, &view);

    let bumped = rotary_turn(180.0, true);
    let mut pics = view.pictures();
    let (_, linear) = pics.next().unwrap();
    let (_, polar) = pics.next().unwrap();
    change("ch09_rotary_bump", &clean, &bumped, &linear);
    change("ch09_rotary_bump_polar", &clean, &bumped, &polar);
}
