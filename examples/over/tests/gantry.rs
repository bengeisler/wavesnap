//! A gantry: the test compares over the distance along the path.

mod common;

use std::time::Duration;

use common::change;
use over::gantry::Gantry;
use wavesnap::record::Sampler;
use wavesnap::{Recorder, Recording, Timebase, View, XyPlot, assert_snapshot, diff, sample};

const MS: Duration = Duration::from_millis(1);

/// The distance says where it is, no matter when.
fn bead(blending: f64) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(MS));
    rec.over("distance").every(1.0);
    record(rec, blending, |s, gantry| {
        sample!(s, gantry => {
            distance: prec(1).unit("mm"),
            x: prec(1).unit("mm").tolerance(0.5),
            y: prec(1).unit("mm").tolerance(0.5),
        });
    })
}

fn over_time(blending: f64) -> Recording {
    let rec = Recorder::new(Timebase::cycles(MS));
    record(rec, blending, |s, gantry| {
        sample!(s, gantry => {
            x: prec(1).unit("mm").tolerance(0.5),
            y: prec(1).unit("mm").tolerance(0.5),
        });
    })
}

fn record(mut rec: Recorder, blending: f64, sample: fn(&mut Sampler, &Gantry)) -> Recording {
    let mut gantry = Gantry::new(blending);
    for t in 0.. {
        rec.tick(t);
        rec.sample_with("", &gantry, sample);
        if gantry.is_done() {
            break;
        }
        gantry.cycle();
    }
    rec.finish()
}

#[test]
fn gantry() {
    let view = View::of(XyPlot::of("x", "y"));
    assert_snapshot("gantry", &bead(1.0), &view);
}

#[test]
fn faster_around_the_corners() {
    let view = View::of(XyPlot::of("x", "y"));
    // It is faster, but one can't see it in the bead.
    assert!(diff(&bead(1.0), &bead(1.5)).is_empty());
    change("gantry", &bead(1.0), &bead(20.0), &view);
    change("gantry_time", &over_time(1.0), &over_time(1.5), &view);
}
