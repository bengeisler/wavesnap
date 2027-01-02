//! Chapter 7: One bug in four views (2-mass elastic resonance + mis-tuned digital notch filter).

mod common;
mod diagrams;

use std::f64::consts::TAU;
use std::time::Duration;

use common::{change, record_sweep};
use control::{NotchFilter, TwoMassDrive, sweep_frequency};
use diagrams::{BodePlot, NyquistPlot, PoleZeroPlot};
use wavesnap::{Interpolation, Plot, Recorder, Recording, Timebase, View, assert_snapshot};

fn make_drive(ctrl_dt: f64, filter_design_dt: f64) -> TwoMassDrive {
    let notch = NotchFilter::new(80.0, filter_design_dt, 0.10, 1.0);
    TwoMassDrive::new(ctrl_dt, Some(notch), 1)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "fixed ms cycles"
)]
fn record_step(ctrl_dt: f64, filter_design_dt: f64) -> Recording {
    let mut drive = make_drive(ctrl_dt, filter_design_dt);
    let ctrl_ms = (ctrl_dt * 1000.0).round() as u64;
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));

    for t in 0..160_u64 {
        let setpoint = if t >= 10 { 10.0 } else { 0.0 };
        if t.is_multiple_of(ctrl_ms) {
            drive.step(setpoint);
        }
        rec.tick(t);
        rec.sample_with("", &drive, |s, d| {
            s.field("setpoint", setpoint).prec(1).unit("rad/s");
            s.field("motor_speed", d.motor_speed).prec(2).unit("rad/s");
            s.field("load_speed", d.load_speed).prec(2).unit("rad/s");
            s.field("torque", d.torque).prec(2).unit("Nm");
        });
    }
    rec.finish()
}

fn record_open_loop(ctrl_dt: f64, filter_design_dt: f64) -> Recording {
    let drive = make_drive(ctrl_dt, filter_design_dt);
    let points = sweep_frequency(1.0, 220.0, -90.0, |w| drive.open_loop_jw(w));
    record_sweep(&points)
}

fn record_notch_z(filter_design_dt: f64) -> Recording {
    let notch = NotchFilter::new(80.0, filter_design_dt, 0.10, 1.0);
    let poles = notch.poles();
    let zeros = notch.zeros();

    let mut rec = Recorder::new(Timebase::ticks());
    for t in 0..=90_u32 {
        rec.tick(u64::from(t));
        let angle = TAU * f64::from(t) / 90.0;
        rec.sample_with("", &(), |s, ()| {
            for (i, p) in poles.iter().enumerate() {
                s.field(&format!("p{i}.re"), p.re).prec(3).tolerance(0.01);
                s.field(&format!("p{i}.im"), p.im).prec(3).tolerance(0.01);
            }
            for (i, z) in zeros.iter().enumerate() {
                s.field(&format!("z{i}.re"), z.re).prec(3).tolerance(0.01);
                s.field(&format!("z{i}.im"), z.im).prec(3).tolerance(0.01);
            }
            s.field("unit.re", angle.cos()).prec(3);
            s.field("unit.im", angle.sin()).prec(3);
        });
    }
    rec.finish()
}

#[test]
fn one_bug_in_four_views() {
    // Accepted: 1 ms controller with an 80 Hz notch filter designed for 1 ms.
    // Bug: notch filter was left configured for 2 ms -> filters 160 Hz instead of 80 Hz!
    let step_ok = record_step(0.001, 0.001);
    let step_bug = record_step(0.001, 0.002);
    let step_view = View::of(
        Plot::of(["motor_speed", "load_speed", "torque"])
            .together(["motor_speed", "load_speed"])
            .reference("motor_speed", "setpoint")
            .interpolation("motor_speed", Interpolation::Linear)
            .interpolation("load_speed", Interpolation::Linear)
            .interpolation("torque", Interpolation::Linear),
    )
    .title("Two-mass elastic drive: 1 ms cycle with an 80 Hz notch filter");
    assert_snapshot("two_mass_step", &step_ok, &step_view);
    change("ch07_step", &step_ok, &step_bug, &step_view);

    let freq_ok = record_open_loop(0.001, 0.001);
    let freq_bug = record_open_loop(0.001, 0.002);
    let freq_view = View::of(BodePlot)
        .also("nyquist", NyquistPlot::window([-2.2, 1.2], [-2.2, 1.2]))
        .title("Two-mass drive open loop: Bode plot and Nyquist diagram");
    assert_snapshot("two_mass_freq", &freq_ok, &freq_view);

    let mut pics = freq_view.pictures();
    let (_, bode_only) = pics.next().unwrap();
    let (_, nyquist_only) = pics.next().unwrap();
    change("ch07_bode", &freq_ok, &freq_bug, &bode_only);
    change("ch07_nyquist", &freq_ok, &freq_bug, &nyquist_only);

    let z_ok = record_notch_z(0.001);
    let z_bug = record_notch_z(0.002);
    let z_view = View::of(
        PoleZeroPlot::new(["p0", "p1"])
            .zeros(["z0", "z1"])
            .reference("unit")
            .window([-1.2, 1.2], [-1.2, 1.2]),
    )
    .title("Notch filter in the z-plane (1 ms cycle): 80 Hz vs. stale 2 ms design (160 Hz)");
    assert_snapshot("notch_z_plane", &z_ok, &z_view);
    change("ch07_notch_z_plane", &z_ok, &z_bug, &z_view);
}
