//! Chapter 2: The s-plane Pole-Zero plot (`Pol-Nullstellenplot`) as a custom `Representation`.

mod common;
mod diagrams;

use common::change;
use control::TransferFn;
use diagrams::PoleZeroPlot;
use wavesnap::{Recorder, Recording, Timebase, View, assert_snapshot};

/// Records a PT2 plant's poles and optional zero, plus the `zeta = 0.707` damping cone (`+-45 deg`).
fn record_pz(tf: &TransferFn) -> Recording {
    let poles = tf.poles();
    let zeros = tf.zeros();
    let mut rec = Recorder::new(Timebase::ticks());
    let cone = [(-25.0, 25.0), (0.0, 0.0), (-25.0, -25.0)];

    for (t, (cx, cy)) in (0_u64..).zip(cone) {
        rec.tick(t);
        rec.sample_with("", &(), |s, ()| {
            for (i, p) in poles.iter().enumerate() {
                s.field(&format!("p{i}.re"), p.re)
                    .prec(2)
                    .unit("1/s")
                    .tolerance(0.05);
                s.field(&format!("p{i}.im"), p.im)
                    .prec(2)
                    .unit("1/s")
                    .tolerance(0.05);
            }
            for (i, z) in zeros.iter().enumerate() {
                s.field(&format!("z{i}.re"), z.re)
                    .prec(2)
                    .unit("1/s")
                    .tolerance(0.05);
                s.field(&format!("z{i}.im"), z.im)
                    .prec(2)
                    .unit("1/s")
                    .tolerance(0.05);
            }
            s.field("zeta_07.re", cx).prec(2).unit("1/s");
            s.field("zeta_07.im", cy).prec(2).unit("1/s");
        });
    }
    rec.finish()
}

#[test]
fn s_plane_pole_zero() {
    let damped = TransferFn::pt2_with_zero(1.0, 20.0, 0.7, 15.0);
    let view = View::of(
        PoleZeroPlot::new(["p0", "p1"])
            .zeros(["z0"])
            .reference("zeta_07")
            .window([-25.0, 5.0], [-25.0, 25.0]),
    )
    .title("s-plane pole-zero plot (wn = 20 rad/s, zeta = 0.70, zero at -15)");
    let accepted = record_pz(&damped);
    assert_snapshot("s_plane_pz", &accepted, &view);

    // Lowering damping to zeta = 0.18 pushes the poles right towards the imaginary axis.
    let ringing = TransferFn::pt2_with_zero(1.0, 20.0, 0.18, 15.0);
    change("ch02_poles_shift", &accepted, &record_pz(&ringing), &view);
}

#[test]
fn unstable_right_half_plane_pole() {
    let damped = TransferFn::pt2(1.0, 20.0, 0.7);
    let unstable = TransferFn::pt2(1.0, 20.0, -0.1);
    let view = View::of(
        PoleZeroPlot::new(["p0", "p1"])
            .reference("zeta_07")
            .window([-25.0, 10.0], [-25.0, 25.0]),
    )
    .title("Negative damping pushes poles across Re(s) = 0 into instability");
    change(
        "ch02_unstable_poles",
        &record_pz(&damped),
        &record_pz(&unstable),
        &view,
    );
}
