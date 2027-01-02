//! Compares the measurement of a drive with its simulation.

use std::time::Duration;
use std::{env, fs};

use simulation::{Motor, Row, simulate};
use wavesnap::render::document_pair;
use wavesnap::{Edge, Plot, Recorder, Recording, Timebase, View, assert_agree, sample};

/// All code in the README is from this file.
#[test]
fn readme() {
    let words = |text: &str| text.split_whitespace().collect::<String>();
    let all = words(include_str!("drive.rs"));
    for block in include_str!("../README.md").split("```rust\n").skip(1) {
        let (code, _) = block.split_once("```").unwrap();
        assert!(all.contains(&words(code)), "{code}");
    }
}

fn from_csv(path: &str) -> Vec<Row> {
    let mut reader = csv::Reader::from_path(path).unwrap();
    reader.deserialize().map(Result::unwrap).collect()
}

fn from_json_lines(path: &str) -> Vec<Row> {
    let text = fs::read_to_string(path).unwrap();
    let rows = text.lines().map(serde_json::from_str);
    rows.map(Result::unwrap).collect()
}

fn record(rows: &[Row]) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(2)));
    rec.trigger(Edge::above("setpoint", 150))
        .before(25)
        .after(300);
    rec.time_tolerance(Duration::from_millis(4));
    rec.sample_rows(
        rows,
        |row| Duration::from_secs_f64(row.time),
        |s, row| {
            sample!(s, row => {
                state,
                setpoint: prec(0).unit("rpm").tolerance(20.0),
                speed: prec(0).unit("rpm").tolerance(20.0).tolerance_percent(2.0),
                torque: prec(2).unit("Nm").tolerance(0.4),
            });
        },
    );
    rec.finish()
}

fn view() -> View {
    let plot = Plot::of(["state", "speed", "torque"])
        .reference("speed", "setpoint")
        .difference("torque");
    View::of(plot)
}

#[test]
fn start() {
    let measured = record(&from_csv("data/start.csv"));
    let simulated = record(&simulate(Motor::default()));
    assert_agree(
        "start",
        ("measured", &measured),
        ("simulated", &simulated),
        &view(),
    );
}

#[test]
fn both_files_have_the_same_measurement() {
    let csv = record(&from_csv("data/start.csv"));
    assert_eq!(csv, record(&from_json_lines("data/start.jsonl")));
}

/// Draws what one sees if the simulation doesn't know about the friction.
#[test]
fn without_friction() {
    let measured = record(&from_csv("data/start.csv"));
    let simulated = record(&simulate(Motor { friction: 0.0 }));
    let picture = document_pair(("measured", &measured), ("simulated", &simulated), &view());
    let path = "changes/without_friction.svg";
    if fs::read_to_string(path).is_ok_and(|text| text == picture.text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::write(path, picture.text).unwrap();
}
