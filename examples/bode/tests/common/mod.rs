use std::f64::consts::TAU;
use std::time::Duration;
use std::{env, fs};

use bode::{Axis, Controller};
use wavesnap::{Recording, View, diff, render};

/// How controller and axis together react to one frequency.
pub struct Response {
    /// In Hz.
    pub frequency: f64,
    /// How strongly, in dB.
    pub gain: f64,
    /// How late, in degrees of a period. Negative, because it is late.
    pub phase: f64,
}

/// Measures the response from 1 to 200 Hz. A decade has 20 frequencies, the steps of the series R20. Each one is larger than
/// the last by about the same factor.
pub fn measure(controller: &Controller, cycle: Duration) -> Vec<Response> {
    const STEPS: [f64; 20] = [
        1.0, 1.12, 1.25, 1.4, 1.6, 1.8, 2.0, 2.24, 2.5, 2.8, 3.15, 3.55, 4.0, 4.5, 5.0, 5.6, 6.3,
        7.1, 8.0, 9.0,
    ];
    let decades = [1.0, 10.0, 100.0].into_iter();
    let frequencies = decades.flat_map(|decade| STEPS.map(|step| step * decade));
    let mut last = -140.0;
    frequencies
        .take_while(|frequency| *frequency <= 200.0)
        .map(|frequency| {
            let (gain, phase) = measure_at(frequency, controller.clone(), cycle);
            // 190° late is the same as 170° early. What is closer to the last one is right.
            let turns: f64 = ((phase - last) / 360.0_f64).round();
            last = phase - 360.0 * turns;
            Response {
                frequency,
                gain,
                phase: last,
            }
        })
        .collect()
}

/// Sends a sine through controller and axis, and compares it with the speed that comes out.
#[allow(clippy::cast_precision_loss, reason = "a few thousand samples")]
fn measure_at(frequency: f64, mut controller: Controller, cycle: Duration) -> (f64, f64) {
    // In s. Until then, the axis has settled.
    const START: f64 = 5.0;
    let periods = (2.0 * frequency).ceil();
    let end = START + periods / frequency;
    let mut axis = Axis::default();
    let mut samples = Vec::new();
    let mut time = 0.0;
    while time < end {
        let angle = TAU * frequency * time;
        if time >= START {
            samples.push((angle, axis.speed));
        }
        axis.run(controller.call(angle.sin()), cycle);
        time += cycle.as_secs_f64();
    }
    let count = samples.len() as f64;
    let mean = samples.iter().map(|(_, speed)| speed).sum::<f64>() / count;
    let part = |wave: fn(f64) -> f64| {
        let products = samples.iter().map(|(a, speed)| (speed - mean) * wave(*a));
        2.0 * products.sum::<f64>() / count
    };
    let (in_time, late) = (part(f64::sin), part(f64::cos));
    let gain = 20.0 * in_time.hypot(late).log10();
    (gain, late.atan2(in_time).to_degrees())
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
