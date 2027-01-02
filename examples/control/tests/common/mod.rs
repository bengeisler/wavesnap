#![allow(dead_code)]

use std::f64::consts::TAU;
use std::{env, fs};

use control::FreqPoint;
use wavesnap::{Recorder, Recording, Timebase, View, diff, render};

/// Writes a diff SVG into `changes/{name}.svg` (or checks staleness on CI).
pub fn change(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let d = diff(accepted, new);
    assert!(!d.is_empty(), "expected a difference for `{name}`");
    let picture = render::document_diff(accepted, new, &d, view);
    write_change(name, picture.extension, &picture.text);
}

/// Writes an `assert_agree` pair SVG into `changes/{name}.svg`.
pub fn change_pair(
    name: &str,
    expected: (&str, &Recording),
    actual: (&str, &Recording),
    view: &View,
) {
    let picture = render::document_pair(expected, actual, view);
    write_change(name, picture.extension, &picture.text);
}

fn write_change(name: &str, ext: &str, text: &str) {
    let path = format!("{}/changes/{name}.{ext}", env!("CARGO_MANIFEST_DIR"));
    if fs::read_to_string(&path).is_ok_and(|existing| existing == text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::create_dir_all(format!("{}/changes", env!("CARGO_MANIFEST_DIR"))).unwrap();
    fs::write(&path, text).unwrap();
}

/// Records one frequency sweep with both Bode (`gain`, `phase`) and Nyquist (`L.re`, `L.im`,
/// `unit`, `crit`) signals so one snapshot can show both diagrams via `View::also`.
#[allow(clippy::cast_precision_loss, reason = "a few hundred sweep points")]
pub fn record_sweep(points: &[FreqPoint]) -> Recording {
    let mut rec = Recorder::new(Timebase::ticks());
    rec.over("frequency");
    let n = points.len().saturating_sub(1).max(1) as f64;
    for (i, pt) in points.iter().enumerate() {
        rec.tick(i as u64);
        let theta = TAU * (i as f64) / n;
        rec.sample_with("", pt, |s, pt| {
            s.field("frequency", pt.frequency).prec(2).unit("Hz");
            s.field("gain", pt.gain_db)
                .prec(1)
                .unit("dB")
                .tolerance(0.4);
            s.field("phase", pt.phase_deg)
                .prec(0)
                .unit("°")
                .tolerance(4.0);
            s.field("gain_limit", 0).unit("dB");
            s.field("phase_limit", -180).unit("°");
            s.field("L.re", pt.re).prec(3).tolerance(0.03);
            s.field("L.im", pt.im).prec(3).tolerance(0.03);
            s.field("unit.re", theta.cos()).prec(3);
            s.field("unit.im", theta.sin()).prec(3);
            s.field("crit.re", -1.0).prec(3);
            s.field("crit.im", 0.0).prec(3);
        });
    }
    rec.finish()
}
