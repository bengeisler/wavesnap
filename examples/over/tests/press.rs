//! A press: the test compares over the position. `change` draws the pictures of what goes wrong.

mod common;

use std::time::Duration;

use common::change;
use over::press::Press;
use wavesnap::{Recorder, Recording, Timebase, View, assert_snapshot, diff, sample};

/// All code in the README is from the three tests.
#[test]
fn readme() {
    let words = |text: &str| text.split_whitespace().collect::<String>();
    let tests = [
        include_str!("press.rs"),
        include_str!("cam.rs"),
        include_str!("bode.rs"),
    ];
    let all = words(&tests.concat());
    for block in include_str!("../README.md").split("```rust\n").skip(1) {
        let (code, _) = block.split_once("```").unwrap();
        assert!(all.contains(&words(code)), "{code}");
    }
}

const MS: Duration = Duration::from_millis(1);

fn over_time(mut press: Press) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(MS));
    for t in 0.. {
        rec.tick(t);
        rec.sample_with("", &press, |s, press| {
            sample!(s, press => {
                position: prec(1).unit("mm").tolerance(0.2),
                force: prec(1).unit("kN").tolerance(0.5),
            });
        });
        if press.is_done() {
            break;
        }
        press.cycle();
    }
    rec.finish()
}

fn stroke(mut press: Press) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(MS));
    rec.over("position").every(0.5);
    for t in 0.. {
        rec.tick(t);
        rec.sample_with("", &press, |s, press| {
            sample!(s, press => {
                position: prec(1).unit("mm").tolerance(0.2),
                force: prec(1).unit("kN").tolerance(0.5),
            });
        });
        if press.is_done() {
            break;
        }
        press.cycle();
    }
    rec.finish()
}

#[test]
fn press() {
    let recording = stroke(Press::new(1000, 38.0));
    assert_snapshot("press", &recording, &View::default());
}

#[test]
fn only_the_part_matters() {
    let accepted = stroke(Press::new(1000, 38.0));
    let passes = |way, contact| diff(&accepted, &stroke(Press::new(way, contact))).is_empty();
    // Faster or slower.
    assert!(passes(800, 38.0) && passes(3000, 38.0));
    // A little higher or lower.
    assert!(passes(800, 37.8) && passes(800, 38.2));
    assert!(!passes(1000, 37.0) && !passes(1000, 39.0));
}

/// The force is only there between 20.1 and 20.4 mm, and the next points are at 20.0 and 20.5 mm.
#[test]
fn something_in_the_way() {
    let mut press = Press::new(1000, 38.0);
    press.obstacle = Some(20.1..20.4);
    let accepted = stroke(Press::new(1000, 38.0));
    change("obstacle", &accepted, &stroke(press), &View::default());
}

#[test]
fn faster_with_a_higher_part() {
    let (accepted, new) = (Press::new(1000, 38.0), Press::new(800, 36.0));
    let times = (over_time(accepted.clone()), over_time(new.clone()));
    change("press_time", &times.0, &times.1, &View::default());
    change("press", &stroke(accepted), &stroke(new), &View::default());
}
