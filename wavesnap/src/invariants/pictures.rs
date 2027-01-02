//! What pictures say about a random test: what fails looks like it, and nothing else does.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::Value as Json;

use super::program::{Edit, Program};
use super::types;
use crate::render::{TermOptions, document_diff, interactive, seen, terminal_diff};
use crate::{
    Edge, Plot, Recorder, Recording, SequenceDiagram, Symbol, Table, Timebase, View, XyPlot, diff,
};

/// The data of the page: each curve is marked in exactly the cycles that fail.
pub(super) fn the_page_marks_exactly_what_fails(old: &Program, edits: &[Edit]) {
    let new = old.with(edits);
    if old.lens() != new.lens() {
        return;
    }
    let expected = old.expected(&new);
    let (a, b) = (old.run(), new.run());
    let page = interactive(Some(&a), &b, &View::of(Plot::all()));
    let page: Json = serde_json::from_str(&page).unwrap();
    let mut marked: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    for track in page["tracks"].as_array().unwrap() {
        let fails = track["fails"].as_array().unwrap().iter();
        let ticks: BTreeSet<u64> = fails
            .flat_map(|ends| ends[0].as_u64().unwrap()..ends[1].as_u64().unwrap())
            .collect();
        let name = track["name"].as_str().unwrap();
        if b.lookup(name).is_some() {
            marked.insert(name.to_owned(), ticks);
        } else if let Some((register, _)) = name.rsplit_once('.') {
            // A bit of a register only fails where the register does.
            let of_register = expected.get(register).cloned().unwrap_or_default();
            assert!(ticks.is_subset(&of_register), "{name} at {ticks:?}");
        }
    }
    marked.retain(|_, ticks| !ticks.is_empty());
    assert_eq!(marked, expected);
}

/// Something that is different in one cycle, and that no tolerance allows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Mistake {
    /// At least 3 away.
    X(i32),
    Bool,
    Task,
    Log,
    Message,
}

/// Records the fields as signals, and sends them in messages as well. `x` and `y` always have numbers, with a tolerance of 2.
fn everything(
    program: &Program,
    points: &[(i32, i32)],
    mistake: Option<(usize, Mistake)>,
) -> Recording {
    let all = types::all();
    let mut rec = Recorder::new(Timebase::ticks());
    let (x, y, on) = (rec.int::<i32>("x"), rec.int::<i32>("y"), rec.bool("on"));
    let task = rec.enumeration("task", ["idle", "ready", "runs"]);
    rec.tolerance(x, 2);
    rec.tolerance(y, 2);
    let fields: Vec<types::Record> = (program.fields.iter())
        .map(|i| (all[*i].start)(&mut rec))
        .collect();
    for (t, (cycle, point)) in (0..).zip(program.cycles.iter().zip(points.iter().cycle())) {
        let mistake = mistake.and_then(|(at, mistake)| (at == t).then_some(mistake));
        let is = |what| mistake == Some(what);
        rec.tick(t as u64);
        rec.set(
            x,
            point.0
                + if let Some(Mistake::X(by)) = mistake {
                    by
                } else {
                    0
                },
        );
        rec.set(y, point.1);
        rec.set(on, (t % 3 == 1) != is(Mistake::Bool));
        let state = (t + usize::from(is(Mistake::Task))) % 3;
        rec.set(task, ["idle", "ready", "runs"][state]);
        if is(Mistake::Log) {
            rec.log("odd");
        }
        if is(Mistake::Message) {
            rec.message("a", "b", "odd");
        }
        for (record, value) in fields.iter().zip(cycle) {
            record(&mut rec, *value);
        }
        rec.message_with("a", "b", "go", cycle, |s, cycle| {
            for (field, value) in program.fields.iter().zip(cycle) {
                if let Some(sample) = all[*field].sample {
                    sample(s, *value);
                }
            }
        });
    }
    rec.finish()
}

fn views() -> Vec<View> {
    let change = || (Edge::change("x"), Edge::change("y"));
    let plot = Plot::all()
        .levels("on", ["1", "0"])
        .levels("task", ["runs", "ready", "idle"])
        .reference("x", "y")
        .difference("y")
        .marker("m", Edge::change("x"))
        .ruler("r", change().0, change().1);
    let paths = XyPlot::of("x", "y").path("y", "x").reference("x", "x");
    let points = XyPlot::points_of("x", "y", Symbol::Dot).marker("m", Edge::change("x"));
    vec![
        View::of(plot),
        View::of(Plot::all().together(["x", "y"])),
        View::of(Table::all()),
        View::of(SequenceDiagram::all()),
        View::of(paths),
        View::of(points),
        View::of(XyPlot::of("x", "y").window([-3, 3], [-3, 3])),
        View::of(XyPlot::polar("x", "y")),
    ]
}

/// Above what fails but is left out.
const ELSEWHERE: &str = "also differs, not in this picture";

/// What says that the test fails: in the image, in the terminal and on the page. Each picture has to be there without panicking.
fn signs(a: &Recording, b: &Recording, view: &View) -> [Vec<String>; 3] {
    let d = diff(a, b);
    let lines = |text: &str| -> Vec<String> {
        let is_within = |line: &str| line.contains(": differs within the tolerance");
        let lines = text.lines().flat_map(|line| line.split("</text>"));
        let fails = lines.filter(|line| line.contains(": differs ") && !is_within(line));
        fails.map(str::to_owned).collect()
    };
    let has = |text: &str, signs: &[&str]| -> Vec<String> {
        let found = signs.iter().filter(|sign| text.contains(**sign));
        found
            .map(|sign| (*sign).to_owned())
            .chain(lines(text))
            .collect()
    };

    let drawn = [
        "class=\"differs",
        "class=\"fails",
        "class=\"area ",
        ELSEWHERE,
    ];
    let image = document_diff(a, b, &d, view).text;
    // The legend comes first, and only explains the mark if there is one.
    let (legend, image) = image.split_once(">fails</text>").unwrap_or(("", &image));
    assert!(legend.is_empty() || !d.is_empty(), "{legend}");
    let options = TermOptions::default();
    let wide = options.clone().width(200).context(true);
    let text = [options, wide].map(|options| terminal_diff(a, b, &d, view, &options));
    let mut in_text = has(&text.concat(), &["✗", "━", ELSEWHERE]);
    // Next to an axis, an arrow is between two participants.
    let lines = text.iter().flat_map(|text| text.lines());
    for line in lines.filter(|line| !line.contains('┤')) {
        // A row or a log entry of one recording, or two values without a tolerance: nothing else could be meant.
        // Not the center of a polar plot, where something is drawn before it.
        let is_drawn = |c: char| matches!(c, '\u{2500}'..='\u{257f}' | '\u{2800}'..='\u{28ff}');
        let start = format!(" {}", line.split(is_drawn).next().unwrap_or_default());
        let is_alone = [" - ", " + "].iter().any(|sign| start.contains(sign));
        if is_alone || line.matches(" → ").count() > line.matches("(±").count() {
            in_text.push(line.to_owned());
        }
    }
    let page = interactive(Some(a), b, view).replace("\\\"", "\"");
    let mut on_page = has(
        &page,
        &[
            &drawn[..],
            &["\"fails\":[[", ",\"+\"]", "<div class=\"fresh\">"],
        ]
        .concat(),
    );
    if page.matches("<ins>").count() > page.matches("(±").count() {
        on_page.push("<ins>".to_owned());
    }
    [has(image, &drawn), in_text, on_page]
}

/// If the test passes, no picture looks like it fails, although the tolerance allows some other values.
pub(super) fn what_passes_looks_like_it(
    old: &Program,
    edits: &[Edit],
    points: &[(i32, i32)],
    moves: &[(i32, i32)],
) {
    let new = old.with_allowed(edits);
    let others: Vec<(i32, i32)> = (points.iter().zip(moves.iter().cycle()))
        .map(|(point, by)| (point.0 + by.0, point.1 + by.1))
        .collect();
    let (a, b) = (
        everything(old, points, None),
        everything(&new, &others, None),
    );
    assert!(diff(&a, &b).is_empty());
    for (i, view) in views().iter().enumerate() {
        let signs = signs(&a, &b, view);
        assert!(signs.iter().all(Vec::is_empty), "view {i}: {signs:?}");
    }
}

/// The other way round: if one thing is different, each picture says so.
pub(super) fn what_fails_looks_like_it(
    program: &Program,
    points: &[(i32, i32)],
    at: usize,
    mistake: Mistake,
) {
    let at = at % program.cycles.len();
    let a = everything(program, points, None);
    let b = everything(program, points, Some((at, mistake)));
    for (i, view) in views().iter().enumerate() {
        let signs = signs(&a, &b, view);
        let [image, text, page] = &signs;
        // In the terminal, a path has no mark where the test fails.
        let has_text = !text.is_empty() || i >= 4;
        assert!(
            !image.is_empty() && has_text && !page.is_empty(),
            "view {i}: {signs:?}"
        );
    }
}

/// A master asks a drive every 10 ms and gets its speed: too many messages for an arrow each.
fn cyclic(count: u32, lost: &[u32], speed: impl Fn(u32) -> i32) -> Recording {
    let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    for i in (0..count).filter(|i| !lost.contains(i)) {
        rec.tick(u64::from(i) * 10);
        rec.message("plc", "drive", "ask");
        rec.tick(u64::from(i) * 10 + 2);
        rec.message_with("drive", "plc", "actual", &speed(i), |s, speed| {
            s.field("speed", *speed).unit("rpm").tolerance(2);
        });
    }
    rec.tick(u64::from(count) * 10);
    rec.finish()
}

/// Of many messages, a lost one or a wrong value is seen, and what the tolerance allows doesn't look like it.
pub(super) fn of_many_messages_too(lost: &[u32], at: u32, by: i32, is_lost: bool) {
    const COUNT: u32 = 60;
    let speed = |i: u32| i32::try_from(i / 7 * 5).unwrap();
    let view = View::of(SequenceDiagram::all());
    let old = cyclic(COUNT, lost, speed);
    let allowed = cyclic(COUNT, lost, |i| {
        speed(i) + i32::try_from(i % 5).unwrap() - 2
    });
    let signs_of_allowed = signs(&old, &allowed, &view);
    assert!(
        signs_of_allowed.iter().all(Vec::is_empty),
        "{signs_of_allowed:?}"
    );
    if lost.contains(&at) {
        return;
    }
    let new = if is_lost {
        cyclic(COUNT, &[lost, &[at]].concat(), speed)
    } else {
        cyclic(COUNT, lost, |i| speed(i) + if i == at { by } else { 0 })
    };
    let signs = signs(&old, &new, &view);
    assert!(!signs.iter().any(Vec::is_empty), "{signs:?}");
}

/// In a sequence diagram, exactly this message is marked.
pub(super) fn exactly_this_message_is_marked(program: &Program, edits: &[Edit]) {
    let new = program.with(edits);
    if program.lens() != new.lens() {
        return;
    }
    let (a, b) = (
        everything(program, &[(0, 0)], None),
        everything(&new, &[(0, 0)], None),
    );
    // Only what a message can have.
    let all = types::all();
    let is_sampled = |path: &str| {
        let mut fields = program.fields.iter().map(|i| &all[*i]);
        fields.any(|field| field.sample.is_some() && path.starts_with(&field.path))
    };
    let expected = program.expected(&new);
    let expected = expected.iter().filter(|(path, _)| is_sampled(path));
    let expected: BTreeSet<u64> = expected
        .flat_map(|(_, ticks)| ticks.iter().copied())
        .collect();
    let d = diff(&a, &b);
    assert_eq!(seen::failing_messages(&a, &b, &d), expected);
}
