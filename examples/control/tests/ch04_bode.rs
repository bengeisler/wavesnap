//! Chapter 4: Frequency response, the Bode plot (`BodePlot`), and stability margins (`MarginTable`).

mod common;
mod diagrams;

use common::{change, record_sweep};
use control::{TransferFn, sweep_frequency};
use diagrams::{BodePlot, MarginTable, NyquistPlot};
use wavesnap::{View, assert_snapshot};

/// Open-loop `L(s) = (kp + ki / s) * PT2(wn = 25 rad/s, zeta = 0.45) * exp(-s * dead_time)`.
fn pi_pt2_open_loop(kp: f64, ki: f64, dead_time: f64) -> TransferFn {
    let pi = TransferFn {
        num: vec![kp, ki],
        den: vec![1.0, 0.0],
        dead_time: 0.0,
    };
    let plant = TransferFn::pt2(1.0, 25.0, 0.45).with_dead_time(dead_time);
    pi.series(&plant)
}

fn sweep_loop(kp: f64, ki: f64, dead_time: f64) -> wavesnap::Recording {
    let tf = pi_pt2_open_loop(kp, ki, dead_time);
    let points = sweep_frequency(0.2, 40.0, -90.0, |w| tf.eval_jw(w));
    record_sweep(&points)
}

fn bode_and_margins_view() -> View {
    View::of(BodePlot)
        .also("margins", MarginTable)
        .also("nyquist", NyquistPlot::window([-2.2, 1.2], [-2.2, 1.2]))
        .title("Open-loop PI + PT2: Bode plot, stability margins, and Nyquist diagram")
}

#[test]
fn bode_plot_and_margins() {
    let recording = sweep_loop(0.9, 6.0, 0.015);
    assert_snapshot("bode_pi_pt2", &recording, &bode_and_margins_view());
}

#[test]
fn doubling_gain_erodes_margins() {
    let tuned = sweep_loop(0.9, 6.0, 0.015);
    let too_hot = sweep_loop(2.0, 13.0, 0.015);
    let (_, bode_only) = bode_and_margins_view().pictures().next().unwrap();
    change("ch04_bode_high_gain", &tuned, &too_hot, &bode_only);
}
