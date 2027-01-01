use std::ops::Range;
use std::time::Duration;
use std::{env, fs};

use servo::{Axis, Buttons, Setup, Step};
use wavesnap::record::Sampler;
use wavesnap::{Recorder, Recording, Timebase, View, diff, render};

/// Samples an axis in these cycles, counted from the start of a step. The operator stops the axis when it has been in
/// position for 200 ms.
pub fn record(
    setup: Setup,
    step: Step,
    cycles: Range<u64>,
    sample: impl Fn(&mut Sampler, &Axis),
) -> Recording {
    each_cycle(setup, step, cycles, |rec, axis| {
        rec.sample_with("", axis, &sample);
    })
}

/// The same, but `record` can do more than sampling.
pub fn each_cycle(
    setup: Setup,
    step: Step,
    cycles: Range<u64>,
    mut record: impl FnMut(&mut Recorder, &Axis),
) -> Recording {
    let mut axis = Axis::new(setup);
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    let (mut t, mut in_position) = (0, 0);
    while t < cycles.end {
        axis.cycle(Buttons {
            stop: in_position >= 200,
        });
        in_position += u32::from(axis.controller.step == Step::InPosition);
        if t > 0 || axis.controller.step == step {
            if cycles.contains(&t) {
                rec.tick(t - cycles.start);
                record(&mut rec, &axis);
            }
            t += 1;
        }
    }
    rec.finish()
}

/// Draws what the review shows after a change that breaks a test.
pub fn change(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let diff = diff(accepted, new);
    assert!(!diff.is_empty());
    let picture = render::document_diff(accepted, new, &diff, view);
    let path = format!("{}/changes/{name}.svg", env!("CARGO_MANIFEST_DIR"));
    if fs::read_to_string(&path).is_ok_and(|text| text == picture.text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::write(&path, picture.text).unwrap();
}
