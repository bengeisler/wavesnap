//! Draws the pictures of differences in the documentation, as a doctest can only draw a recording. On CI, it checks
//! that they are up to date.

use std::time::Duration;
use std::{env, fs};

use wavesnap::render::document_diff;
use wavesnap::{Recorder, Recording, Sequence, Timebase, View, diff, sample};

fn draw(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let diff = diff(accepted, new);
    let picture = document_diff(accepted, new, &diff, view);
    let path = format!(
        "{}/src/snapshots/diff__{name}.svg",
        env!("CARGO_MANIFEST_DIR")
    );
    if fs::read_to_string(&path).is_ok_and(|text| text == picture.text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::write(&path, picture.text).unwrap();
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

/// The table in the README is the one of the doctest.
#[test]
fn readme() {
    let root = env!("CARGO_MANIFEST_DIR");
    // The published crate isn't in the workspace, so there is none.
    let Ok(readme) = fs::read_to_string(format!("{root}/../README.md")) else {
        return;
    };
    let table = fs::read_to_string(format!("{root}/src/snapshots/doc__boiler_table.md")).unwrap();
    let (_, table) = table.split_once("| @").unwrap();
    let (table, _) = table.split_once("\n\n").unwrap();
    assert!(readme.contains(table), "{table}");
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
        &View::of(Sequence::all()),
    );
}
