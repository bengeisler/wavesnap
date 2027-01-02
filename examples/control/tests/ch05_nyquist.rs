//! Chapter 5: The Nyquist diagram (`Ortskurve`), clipped windows, and dead-time instability.

mod common;
mod diagrams;

use common::{change, record_sweep};
use control::{TransferFn, sweep_frequency};
use diagrams::{BodePlot, NyquistPlot};
use wavesnap::{View, assert_snapshot};

fn pi_pt2_sweep(dead_time_s: f64) -> wavesnap::Recording {
    let pi = TransferFn {
        num: vec![0.9, 6.0],
        den: vec![1.0, 0.0],
        dead_time: 0.0,
    };
    let plant = TransferFn::pt2(1.0, 25.0, 0.45).with_dead_time(dead_time_s);
    let open_loop = pi.series(&plant);
    let points = sweep_frequency(0.2, 40.0, -90.0, |w| open_loop.eval_jw(w));
    record_sweep(&points)
}

fn nyquist_view() -> View {
    View::of(NyquistPlot::window([-2.2, 1.2], [-2.2, 1.2]))
        .also("bode", BodePlot)
        .title("Nyquist diagram of PI + PT2 with transport dead time")
}

#[test]
fn nyquist_with_small_dead_time() {
    let safe = pi_pt2_sweep(0.015);
    assert_snapshot("nyquist_safe", &safe, &nyquist_view());
}

#[test]
fn extra_dead_time_encircles_critical_point() {
    let safe = pi_pt2_sweep(0.015);
    let delayed = pi_pt2_sweep(0.055);
    let (_, nyquist_only) = nyquist_view().pictures().next().unwrap();
    change("ch05_nyquist_dead_time", &safe, &delayed, &nyquist_only);
}
