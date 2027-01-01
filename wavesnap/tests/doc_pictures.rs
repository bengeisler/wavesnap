//! Draws the pictures of differences in the documentation, as a doctest can only draw a recording. On CI, it checks
//! that they are up to date.

use std::time::Duration;
use std::{env, fs};

use wavesnap::render::{Document, document_diff};
use wavesnap::review::draw_pair;
use wavesnap::{Recorder, Recording, SequenceDiagram, Timebase, View, diff, sample};

fn draw(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let diff = diff(accepted, new);
    write(name, &document_diff(accepted, new, &diff, view));
}

fn write(name: &str, picture: &Document) {
    let path = format!(
        "{}/src/snapshots/diff__{name}.svg",
        env!("CARGO_MANIFEST_DIR")
    );
    if fs::read_to_string(&path).is_ok_and(|text| text == picture.text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::write(&path, &picture.text).unwrap();
}

/// The boiler on the first page, which turns off at 65 °C.
#[test]
fn boiler() {
    struct Boiler {
        heater: bool,
        temperature: f64,
    }
    let run = |off: f64| {
        let mut boiler = Boiler {
            heater: false,
            temperature: 62.0,
        };
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
        for t in 0..180 {
            if boiler.temperature < 60.0 {
                boiler.heater = true;
            } else if boiler.temperature > off {
                boiler.heater = false;
            }
            boiler.temperature += if boiler.heater { 0.2 } else { -0.1 };
            rec.tick(t);
            rec.sample_with("", &boiler, |s, boiler| {
                sample!(s, boiler => { heater, temperature: prec(1).unit("°C") });
            });
        }
        rec.finish()
    };
    let view = View::default().title("The heater keeps the water between 60 and 65 °C");
    draw("boiler", &run(65.0), &run(67.0), &view);
}

/// The tank of `assert_agree`, which is empty after 40 s, and its simulation after 45 s.
#[test]
fn tank() {
    let record = |rows: &[(f64, f64)]| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
        rec.sample_rows(
            rows,
            |row| Duration::from_secs_f64(row.0),
            |s, row| {
                s.field("level", row.1).prec(1).unit("l").tolerance(4.0);
            },
        );
        rec.finish()
    };
    let measured = [
        (0.0, 100.9),
        (3.1, 84.2),
        (6.0, 73.5),
        (9.2, 58.4),
        (12.1, 49.3),
        (15.0, 38.2),
        (18.2, 30.8),
        (21.1, 21.9),
        (24.0, 17.1),
        (27.1, 9.8),
        (30.0, 6.6),
    ];
    let level = |t: f64| 100.0 * (1.0 - t / 45.0).powi(2);
    let simulated: Vec<(f64, f64)> = (0..=30).map(f64::from).map(|t| (t, level(t))).collect();
    let (measured, simulated) = (record(&measured), record(&simulated));
    let picture = draw_pair(
        ("measured", &measured),
        ("simulated", &simulated),
        &View::default(),
    );
    write("tank", &picture);
}

/// A pressure that settles at another value.
#[test]
fn tolerance() {
    let run = |to: f64| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
        let pressure = rec.real("pressure", 3);
        rec.unit(pressure, "bar");
        rec.tolerance(pressure, 0.2);
        for t in 0..60_u32 {
            rec.tick(t.into());
            rec.set(pressure, to * (1.0 - (-f64::from(t) / 12.0).exp()));
        }
        rec.finish()
    };
    draw("tolerance", &run(1.5), &run(1.8), &View::default());
}

/// A speed that may differ by 5 %, or by 20 rpm if that is more.
#[test]
fn tolerance_percent() {
    let run = |to: f64| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
        let speed = rec.real("speed", 0);
        rec.unit(speed, "rpm");
        rec.tolerance(speed, 20.0);
        rec.tolerance_percent(speed, 5.0);
        for t in 0..60_u32 {
            rec.tick(t.into());
            rec.set(speed, to * f64::from(t.saturating_sub(5).min(40)) / 40.0);
        }
        rec.finish()
    };
    draw(
        "tolerance_percent",
        &run(1500.0),
        &run(1620.0),
        &View::default(),
    );
}

/// A command that has to be repeated.
#[test]
fn sequence() {
    let run = |opened: u64, is_retried: bool| {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        rec.tick(30);
        rec.message("plc", "valve", "open");
        if is_retried {
            rec.tick(60);
            rec.message("plc", "valve", "open");
        }
        rec.tick(opened);
        rec.message("valve", "plc", "opened");
        rec.tick(opened + 2);
        rec.message("plc", "pump", "start");
        rec.finish()
    };
    draw(
        "sequence",
        &run(50, false),
        &run(80, true),
        &View::of(SequenceDiagram::all()),
    );
}
