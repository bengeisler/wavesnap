//! Chapter 3: Root Locus (`Wurzelortskurve`) over controller gain `K`.

mod common;
mod diagrams;

use common::change;
use control::{TransferFn, match_branches};
use diagrams::RootLocus;
use wavesnap::{Recorder, Recording, Timebase, View, assert_snapshot};

/// Sweeps closed-loop poles of `L(s) = K * num(s) / (s * (s + 4) * (s + 20))` over gain `K`.
fn record_root_locus(zero_at: Option<f64>) -> Recording {
    // Open-loop denominator: s(s + 4)(s + 20) = s^3 + 24s^2 + 80s.
    let num = match zero_at {
        Some(z) => vec![1.0, z],
        None => vec![12.0],
    };
    let tf = TransferFn {
        num,
        den: vec![1.0, 24.0, 80.0, 0.0],
        dead_time: 0.0,
    };

    let mut rec = Recorder::new(Timebase::ticks());
    rec.over("K");
    let mut prev = tf.closed_loop_poles(0.0);

    for t in 0..=240_u32 {
        // Cubic spacing gives fine steps near K = 0 and reaches high gains smoothly.
        let k = (f64::from(t) / 240.0).powi(3) * 260.0;
        let poles = match_branches(&prev, &tf.closed_loop_poles(k));
        prev.clone_from(&poles);

        rec.tick(u64::from(t));
        rec.sample_with("", &poles, |s, poles| {
            s.field("K", k).prec(2);
            for (i, p) in poles.iter().enumerate() {
                s.field(&format!("p{i}.re"), p.re)
                    .prec(2)
                    .unit("1/s")
                    .tolerance(0.08);
                s.field(&format!("p{i}.im"), p.im)
                    .prec(2)
                    .unit("1/s")
                    .tolerance(0.08);
            }
            if let Some(z) = zero_at {
                s.field("zero.re", -z).prec(2).unit("1/s");
                s.field("zero.im", 0.0).prec(2).unit("1/s");
            }
        });
    }
    rec.finish()
}

#[test]
fn root_locus_with_pd_zero() {
    let with_zero = record_root_locus(Some(12.0));
    let view = View::of(
        RootLocus::new(["p0", "p1", "p2"])
            .zeros(["zero"])
            .mark_gain(20.0)
            .mark_gain(120.0)
            .window([-28.0, 6.0], [-20.0, 20.0]),
    )
    .title("Root locus with a D-zero at -12: all branches stay in the left half-plane");
    assert_snapshot("root_locus", &with_zero, &view);
}

#[test]
fn root_locus_without_zero_goes_unstable() {
    let with_zero = record_root_locus(Some(12.0));
    let pure_p = record_root_locus(None);
    let view = View::of(
        RootLocus::new(["p0", "p1", "p2"])
            .mark_gain(160.0)
            .window([-28.0, 6.0], [-20.0, 20.0]),
    )
    .title("Without the D-zero, two branches cross Re(s) = 0 into instability");
    change("ch03_root_locus_unstable", &with_zero, &pure_p, &view);
}
