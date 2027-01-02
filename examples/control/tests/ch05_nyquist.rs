//! Chapter 5: The Nyquist diagram (`Ortskurve`), clipped windows, and dead-time instability.

mod common;
mod diagrams;

use common::{change, record_sweep};
use control::{TransferFn, sweep_frequency};
use diagrams::{BodePlot, NyquistPlot};
use wavesnap::representation::{Output, Representation, Row, Section};
use wavesnap::{Recorder, Recording, Timebase, View, assert_snapshot};

fn pi_pt2_sweep(dead_time_s: f64) -> Recording {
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

fn pt2_polar_sweep(zeta: f64) -> Recording {
    let plant = TransferFn::pt2(1.0, 25.0, zeta);
    let points = sweep_frequency(0.5, 40.0, 0.0, |w| plant.eval_jw(w));
    let mut rec = Recorder::new(Timebase::ticks());
    rec.over("frequency");
    for (i, pt) in points.iter().enumerate() {
        rec.tick(i as u64);
        let mag = pt.re.hypot(pt.im);
        rec.sample_with("", pt, |s, pt| {
            s.field("frequency", pt.frequency).prec(2).unit("Hz");
            s.field("phase", pt.phase_deg)
                .prec(1)
                .unit("°")
                .tolerance(3.0);
            s.field("magnitude", mag).prec(3).tolerance(0.05);
            s.field("G.re", pt.re).prec(3).tolerance(0.05);
            s.field("G.im", pt.im).prec(3).tolerance(0.05);
        });
    }
    rec.finish()
}

/// Shows the same PT2 frequency response side by side: polar `(phase, magnitude)` and Cartesian `(Re, Im)`.
#[derive(Debug)]
struct PolarAndCartesian;

impl Representation for PolarAndCartesian {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        row.polar("phase", "magnitude");
        row.xy("G.re", "G.im");
    }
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

#[test]
fn polar_pt2_frequency_response() {
    let damped = pt2_polar_sweep(0.45);
    let resonant = pt2_polar_sweep(0.22);
    let view = View::of(PolarAndCartesian)
        .title("PT2 frequency response: polar (phase, magnitude) beside Cartesian (Re, Im)");
    assert_snapshot("pt2_polar", &damped, &view);
    change("ch05_pt2_polar_resonance", &damped, &resonant, &view);
}
