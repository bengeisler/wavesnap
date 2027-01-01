//! Signals that are drawn in the plot of another one, to compare it with them.

use wavesnap::render::{TermOptions, document, document_diff, terminal, terminal_diff};
use wavesnap::{Plot, Recorder, Recording, Timebase, View, diff};

/// Signals with their value at each tick.
fn record(signals: &[(&str, &dyn Fn(u64) -> i32)], end: u64) -> Recording {
    let mut rec = Recorder::new(Timebase::ticks());
    let handles: Vec<_> = signals
        .iter()
        .map(|(name, _)| rec.int::<i32>(name))
        .collect();
    for t in 0..end {
        rec.tick(t);
        for (handle, (_, value)) in handles.iter().zip(signals) {
            rec.set(*handle, value(t));
        }
    }
    rec.finish()
}

/// A level that rises to its setpoint.
fn tank(level: i32, setpoint: i32) -> Recording {
    let rising = move |t: u64| (i32::try_from(t).unwrap() * 2).min(level);
    record(&[("level", &rising), ("setpoint", &|_| setpoint)], 10)
}

fn view() -> View {
    View::of(Plot::of(["level"]).reference("setpoint", "level"))
}

fn image(old: &Recording, new: &Recording, view: &View) -> String {
    document_diff(old, new, &diff(old, new), view).text
}

/// The class and y of each text with this content.
fn texts<'a>(svg: &'a str, content: &str) -> Vec<(&'a str, f64)> {
    let find = |element: &'a str| {
        let (attributes, rest) = element.split_once('>')?;
        rest.starts_with(&format!("{content}</text>"))
            .then_some(())?;
        let of = |name: &str| Some(attributes.split_once(name)?.1.split_once('"')?.0);
        Some((
            of("class=\"").unwrap_or_default(),
            of(" y=\"")?.parse().ok()?,
        ))
    };
    svg.split("<text").filter_map(find).collect()
}

fn classes<'a>(svg: &'a str, content: &str) -> Vec<&'a str> {
    texts(svg, content)
        .iter()
        .map(|(class, _)| *class)
        .collect()
}

#[test]
fn the_name_is_at_the_end_of_the_line() {
    let options = TermOptions::default().width(40);
    let text = terminal(&tank(8, 10), &view(), &options);
    let first = text.lines().next().unwrap();
    assert!(first.ends_with(" setpoint"), "{text}");
    assert!(
        text.lines().all(|line| line.chars().count() <= 40),
        "{text}"
    );
    assert_eq!(
        classes(&document(&tank(8, 10), &view()).text, "setpoint"),
        ["muted"]
    );
}

#[test]
fn names_go_below_if_there_is_no_room() {
    let names = ["a_rather_long_name_of_a_setpoint", "limit"];
    let w = record(
        &[("level", &|_| 1), (names[0], &|_| 5), (names[1], &|_| 9)],
        5,
    );
    let plot = names.iter().fold(Plot::of(["level"]), |plot, name| {
        plot.reference(name, "level")
    });
    let text = terminal(&w, &View::of(plot), &TermOptions::default().width(60));
    assert!(
        text.contains(&format!("references: {}, {}", names[1], names[0])),
        "{text}"
    );
}

/// The accepted level belongs to the accepted setpoint.
#[test]
fn each_recording_has_its_own() {
    let (old, new) = (tank(10, 10), tank(6, 6));
    let svg = image(&old, &new, &view());
    assert_eq!(classes(&svg, "setpoint"), ["gone", "fresh"], "{svg}");

    let options = TermOptions::default().width(50);
    let text = terminal_diff(&old, &new, &diff(&old, &new), &view(), &options);
    let (accepted, rest) = text.split_once(" new ").unwrap();
    let row = |plot: &str| plot.lines().position(|line| line.ends_with(" setpoint"));
    assert_eq!((row(accepted), row(rest)), (Some(0), Some(1)), "{text}");
}

/// 21 and 19 are in the same row, and its label is the setpoint that is drawn there.
#[test]
fn the_axis_has_the_values_of_its_own_reference() {
    let (old, new) = (tank(18, 21), tank(18, 19));
    let options = TermOptions::default().width(50);
    let text = terminal_diff(&old, &new, &diff(&old, &new), &view(), &options);
    let labels: Vec<&str> = (text.lines())
        .filter(|line| line.ends_with(" setpoint"))
        .filter_map(|line| line.split_once(" ┤")?.0.split_whitespace().last())
        .collect();
    assert_eq!(labels, ["21", "19"], "{text}");
}

/// A setpoint without the value says little, so the value is there even if it is the same.
#[test]
fn a_reference_that_differs_is_shown_with_its_signal() {
    let (old, new) = (tank(6, 10), tank(6, 8));
    let svg = image(&old, &new, &view());
    assert_eq!(classes(&svg, "level").len(), 1, "{svg}");
    assert_eq!(classes(&svg, "setpoint"), ["gone", "fresh"]);
    // It isn't drawn a second time, and nothing else has to be said.
    assert!(!svg.contains("setpoint: differs"), "{svg}");
    assert!(svg.contains("class=\"differs\""));
}

#[test]
fn a_reference_of_one_recording_only() {
    let rising = |t: u64| i32::try_from(2 * t).unwrap().min(6);
    let (with, without) = (tank(6, 10), record(&[("level", &rising)], 10));
    let names = |old, new| classes(&image(old, new, &view()), "setpoint").join(" ");
    assert_eq!(names(&without, &with), "fresh");
    assert_eq!(names(&with, &without), "gone");
}

/// Such as the same limit for all zones of an oven.
#[test]
fn a_reference_in_several_plots() {
    let slow = |t: u64| i32::try_from(t / 30).unwrap();
    let run = |limit: i32, glitch: i32| {
        let at = move |t: u64| limit + if t == 500 { glitch } else { 0 };
        record(
            &[("zone_1", &slow), ("zone_2", &slow), ("limit", &at)],
            3000,
        )
    };
    let plot = Plot::of(["zone_1", "zone_2"])
        .reference("limit", "zone_1")
        .reference("limit", "zone_2");
    let view = View::of(plot);
    assert_eq!(
        classes(&document(&run(50, 0), &view).text, "limit"),
        ["muted"; 2]
    );
    let svg = image(&run(50, 0), &run(70, 0), &view);
    assert_eq!(classes(&svg, "limit"), ["fresh", "gone", "fresh", "gone"]);
    // One close-up, with its letter above both plots.
    let svg = image(&run(50, 0), &run(50, -40), &view);
    assert_eq!(
        (
            svg.matches("<g transform").count(),
            classes(&svg, "A").len()
        ),
        (1, 3),
        "{svg}"
    );
}

#[test]
fn names_do_not_cover_each_other() {
    let w = record(
        &[
            ("level", &|t| i32::from(t > 2)),
            ("a", &|_| 1),
            ("b", &|_| 1),
            ("c", &|_| 1),
        ],
        10,
    );
    let plot = ["a", "b", "c"]
        .iter()
        .fold(Plot::of(["level"]), |plot, name| {
            plot.reference(name, "level")
        });
    let svg = document(&w, &View::of(plot)).text;
    let ys: Vec<f64> = ["a", "b", "c"]
        .iter()
        .flat_map(|name| texts(&svg, name))
        .map(|(_, y)| y)
        .collect();
    assert_eq!(ys.len(), 3);
    assert!(
        ys.windows(2).all(|pair| pair[1] - pair[0] >= 12.0),
        "{ys:?}"
    );
}

/// Each place has one letter, and what has none is named below the plot.
#[test]
fn close_ups_of_a_signal_and_its_reference() {
    let at = |tick: u64, by: i32| {
        move |t: u64| i32::try_from(t / 30).unwrap() + if t == tick { by } else { 0 }
    };
    let run = |level: u64, setpoint: u64, by: i32| {
        record(
            &[("level", &at(level, by)), ("setpoint", &at(setpoint, by))],
            3000,
        )
    };
    let close_ups = |level, setpoint| {
        let svg = image(&run(level, setpoint, 0), &run(level, setpoint, 50), &view());
        let named = svg.contains("setpoint: differs");
        (svg.matches("<g transform").count(), named)
    };
    assert_eq!(close_ups(500, 2000), (2, false));
    assert_eq!(close_ups(500, 500), (1, true));
}
