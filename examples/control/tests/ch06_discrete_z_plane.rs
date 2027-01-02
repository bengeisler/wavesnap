//! Chapter 6: Discrete-time control in the `z`-plane (`|z| = 1` stability circle).

mod common;
mod diagrams;

use std::f64::consts::TAU;
use std::time::Duration;

use common::change;
use control::{Complex, poly_roots};
use diagrams::PoleZeroPlot;
use wavesnap::{Interpolation, Plot, Recorder, Recording, Timebase, View, assert_snapshot};

/// Closed-loop discrete transfer function of a PT1 plant `(1 / (1 + 0.1*s))` with a digital
/// proportional-integral loop sampled at `ts` seconds (forward-Euler discretization):
/// `G_cl` denominator `z² + a1*z + a0 = 0`, plus a controller zero at `z = 1 - ki/kp * ts`.
fn discrete_poles_and_zero(ts: f64) -> ([Complex; 2], Complex) {
    let tau = 0.10;
    let kp = 3.2;
    let ki = 18.0;
    // Plant step: y[k+1] = (1 - ts/tau)*y[k] + (ts/tau)*u[k]
    // PI step:    i[k+1] = i[k] + ki*ts*e[k],  u[k] = kp*e[k] + i[k]
    // Closed-loop characteristic polynomial in z:
    // (z - 1)*(z - (1 - a)) + a*(kp*(z - 1) + ki*ts) = 0, where a = ts/tau.
    let a = ts / tau;
    let b1 = -(2.0 - a) + a * kp;
    let b0 = (1.0 - a) - a * kp + a * ki * ts;
    let roots = poly_roots(&[1.0, b1, b0]);
    let zero = Complex::new(1.0 - (ki / kp) * ts, 0.0);
    ([roots[0], roots[1]], zero)
}

fn record_z_plane(ts: f64) -> Recording {
    let (poles, zero) = discrete_poles_and_zero(ts);
    let mut rec = Recorder::new(Timebase::ticks());
    for t in 0..=90_u32 {
        rec.tick(u64::from(t));
        let angle = TAU * f64::from(t) / 90.0;
        rec.sample_with("", &(), |s, ()| {
            for (i, p) in poles.iter().enumerate() {
                s.field(&format!("p{i}.re"), p.re).prec(3).tolerance(0.01);
                s.field(&format!("p{i}.im"), p.im).prec(3).tolerance(0.01);
            }
            s.field("z0.re", zero.re).prec(3).tolerance(0.01);
            s.field("z0.im", zero.im).prec(3).tolerance(0.01);
            s.field("unit.re", angle.cos()).prec(3);
            s.field("unit.im", angle.sin()).prec(3);
        });
    }
    rec.finish()
}

fn record_discrete_step(ts_ms: u32) -> Recording {
    let ts = f64::from(ts_ms) / 1000.0;
    let tau = 0.10;
    let (kp, ki) = (3.2, 18.0);
    let (mut y, mut integral) = (0.0_f64, 0.0_f64);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    let mut next_sample = 0_u64;

    for t in 0..=120_u64 {
        let ms = t * 10;
        let setpoint = if ms >= 50 { 1.0 } else { 0.0 };
        if ms >= next_sample {
            next_sample += u64::from(ts_ms);
            let err = setpoint - y;
            let u = kp * err + integral;
            integral += ki * ts * err;
            y += (ts / tau) * (u - y);
            y = y.clamp(-4.0, 4.0);
        }
        rec.tick(t);
        rec.sample_with("", &(setpoint, y), |s, (sp, out)| {
            s.field("setpoint", *sp).prec(2);
            s.field("output", *out).prec(3);
        });
    }
    rec.finish()
}

fn record_discrete_impulse(ts_ms: u32) -> Recording {
    let ts = f64::from(ts_ms) / 1000.0;
    let tau = 0.10;
    let (kp, ki) = (3.2, 18.0);
    let (mut y, mut integral) = (0.0_f64, 0.0_f64);
    let mut rec = Recorder::new(Timebase::ticks());
    rec.over("sample");

    for k in 0..=10_u32 {
        rec.tick(u64::from(k));
        rec.sample_with("", &(k, y), |s, (sample, h)| {
            s.field("sample", *sample);
            s.field("h", *h).prec(3).tolerance(0.02);
        });
        let input = if k == 0 { 1.0 } else { 0.0 };
        let err = input - y;
        let u = kp * err + integral;
        integral += ki * ts * err;
        y += (ts / tau) * (u - y);
        y = y.clamp(-4.0, 4.0);
    }
    rec.finish()
}

#[test]
fn z_plane_stability_and_sample_time() {
    let fast = record_z_plane(0.02);
    let view = View::of(
        PoleZeroPlot::new(["p0", "p1"])
            .zeros(["z0"])
            .reference("unit")
            .window([-1.4, 1.4], [-1.4, 1.4]),
    )
    .title("z-plane poles and zero (Ts = 20 ms vs. Ts = 60 ms)");
    assert_snapshot("z_plane_fast", &fast, &view);

    let slow = record_z_plane(0.06);
    change("ch06_z_plane_shift", &fast, &slow, &view);

    let impulse_view = View::of(Plot::of(["h"]).interpolation("h", Interpolation::Stem)).title(
        "Discrete impulse response h[k]: Ts = 20 ms decays, Ts = 60 ms alternates and grows",
    );
    let imp_fast = record_discrete_impulse(20);
    let imp_slow = record_discrete_impulse(60);
    assert_snapshot("discrete_impulse_fast", &imp_fast, &impulse_view);
    change("ch06_impulse_unstable", &imp_fast, &imp_slow, &impulse_view);

    let step_view = View::of(
        Plot::of(["output"])
            .reference("output", "setpoint")
            .interpolation("output", Interpolation::Linear),
    )
    .title("Step response: Ts = 20 ms is stable, Ts = 60 ms leaves the unit circle");
    let step_fast = record_discrete_step(20);
    let step_slow = record_discrete_step(60);
    assert_snapshot("discrete_step_fast", &step_fast, &step_view);
    change("ch06_discrete_unstable", &step_fast, &step_slow, &step_view);
}
