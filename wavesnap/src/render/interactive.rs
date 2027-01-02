//! What `cargo wavesnap report` needs to draw a recording, or the differences between two, on a page where one can
//! zoom and read values.
//!
//! The page doesn't know recordings. It gets rows with y-axes, positions and texts, made from the same
//! [`Picture`] as the image and the terminal, and only decides which part of the time it shows. Diagrams and tables
//! are complete, without the title and the legend, as the page has these for all kinds.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::ops::Range;

use super::arrows::Arrow;
use super::beside;
use super::diagram;
use super::difference::Differences;
use super::log::Entry;
use super::markers::{Marker, Tone};
use super::path::Path;
use super::plot::{Band, Category, Kin, Picture, Side, Track, YAxis};
use super::spans::Place;
use super::states::Level;
use super::summary::{ELSEWHERE, Visible, not_in_picture};
use super::svg::markers::Rect;
use super::table::{Grid, Mark};
use super::traffic::{Extras, Traffic};
use super::x_axis::XAxis;
use super::{Kind, plot, registers};
use crate::SequenceDiagram;
use crate::diff::Diff;
use crate::recording::Recording;
use crate::recording::over::align;
use crate::register::{Part, Register, What, bits};
use crate::signal::Kind as SignalKind;
use crate::signal::SignalDecl;
use crate::table::LogTable;
use crate::time::Tick;
use crate::value::Value;
use crate::view::{Plot, Radix, Scale, View};

pub(super) fn recording(w: &Recording, view: &View) -> String {
    if let Some(traffic) = Traffic::of(None, w, view) {
        return curves((&traffic.picture(true), &registers(&[w], view)), view, None);
    }
    match Kind::of(view, &[w]) {
        Kind::Curves => curves((&Picture::of_recording(w, view), NONE), view, None),
        kind => {
            let all = Grid::of_recording(w, view);
            grid((&all, &registers(&[w], view)), kind, view, None)
        }
    }
}

pub(super) fn diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> String {
    let elsewhere = |paths: Vec<&str>, others| elsewhere((old, new, diff), view, &paths, others);
    if let Some(traffic) = Traffic::of(Some((old, diff)), new, view) {
        let hidden = elsewhere(not_in_picture(new, diff, &HashSet::new()), [false; 2]);
        let registers = registers(&[old, new], view);
        return curves((&traffic.picture(true), &registers), view, hidden);
    }
    match Kind::of(view, &[old, new]) {
        Kind::Curves => {
            let (old, new) = align(old, new);
            let differences = Differences::of(&old, &new, view);
            let picture = Picture::of_diff(&old, &new, diff, view, true);
            let arrows = picture.arrows.iter().filter(|a| a.difference.is_some());
            let has_others = (0..diff.messages.len())
                .any(|i| !arrows.clone().any(|arrow| arrow.difference == Some(i)));
            let hidden = elsewhere(picture.elsewhere(), [has_others, false]);
            let picture = picture.with_differences(&differences, diff);
            curves((&picture, NONE), view, hidden)
        }
        kind => {
            let all = Grid::of_diff(old.original(), new.original(), diff, view);
            let hidden = {
                let paths = all.elsewhere.iter().map(String::as_str).collect();
                elsewhere(paths, [all.has_messages_elsewhere, all.has_log_elsewhere])
            };
            grid((&all, &registers(&[old, new], view)), kind, view, hidden)
        }
    }
}

/// Pictures of what differs, but isn't in the picture itself: the curves of signals, a diagram of the messages, and a table of
/// the log. The page shows them if one asks for it.
fn elsewhere(
    (old, new, diff): (&Recording, &Recording, &Diff),
    view: &View,
    paths: &[&str],
    [has_messages, has_log]: [bool; 2],
) -> Option<String> {
    let signals = (!paths.is_empty()).then(|| {
        let view = view.only(Plot::of(paths));
        let (old, new) = align(old, new);
        // A plot adds all signals that differ.
        let mut diff = diff.clone();
        diff.signals
            .retain(|signal| paths.contains(&signal.path.as_str()));
        let picture = Picture::of_diff(&old, &new, &diff, &view, false);
        curves((&picture, NONE), &view, None)
    });
    let messages = has_messages.then(|| {
        // The log has its own place.
        let (old, new) = (old.original().without_log(), new.original().without_log());
        let mut diff = diff.clone();
        diff.signals.clear();
        diff.log.clear();
        self::diff(&old, &new, &diff, &view.only(SequenceDiagram::all()))
    });
    let log = has_log.then(|| {
        let mut diff = diff.clone();
        diff.signals.clear();
        diff.messages.clear();
        self::diff(old, new, &diff, &view.only(LogTable))
    });
    let pictures: Vec<String> = signals.into_iter().chain(messages).chain(log).collect();
    (!pictures.is_empty()).then(|| list(pictures))
}

/// A JSON object.
struct Object(Vec<String>);

impl Object {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn with(mut self, name: &str, json: impl AsRef<str>) -> Self {
        self.0.push(format!("{}:{}", string(name), json.as_ref()));
        self
    }

    fn end(&self) -> String {
        format!("{{{}}}", self.0.join(","))
    }
}

fn string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list(items: impl IntoIterator<Item = String>) -> String {
    let mut out = String::from("[");
    for item in items {
        out.push_str(&item);
        out.push(',');
    }
    end_of_list(out)
}

fn end_of_list(mut out: String) -> String {
    if out.ends_with(',') {
        out.pop();
    }
    out.push(']');
    out
}

/// The same for very many numbers. `None` is `null`.
fn numbers(numbers: impl IntoIterator<Item = Option<f64>>) -> String {
    let mut out = String::from("[");
    for x in numbers {
        let _ = match x.filter(|x| x.is_finite()) {
            Some(x) => write!(out, "{x},"),
            None => write!(out, "null,"),
        };
    }
    end_of_list(out)
}

/// Ticks in order, as distances from the one before. `[distance, count]` stands for several of the same: most signals change at
/// each tick, or never.
fn ticks(ticks: impl IntoIterator<Item = Tick>) -> String {
    let mut out = String::from("[");
    let mut write = |distance: u64, count: u64| {
        let _ = match count {
            0 => Ok(()),
            1 => write!(out, "{distance},"),
            _ => write!(out, "[{distance},{count}],"),
        };
    };
    let (mut before, mut run) = (0, (0, 0));
    for Tick(tick) in ticks {
        let distance = tick - before;
        before = tick;
        if run.1 > 0 && run.0 == distance {
            run.1 += 1;
        } else {
            write(run.0, run.1);
            run = (distance, 1);
        }
    }
    write(run.0, run.1);
    end_of_list(out)
}

fn optional(json: Option<String>) -> String {
    json.unwrap_or_else(|| "null".to_owned())
}

/// Not a number and infinity don't exist in JSON.
fn number(x: f64) -> String {
    if x.is_finite() {
        x.to_string()
    } else {
        "null".to_owned()
    }
}

fn ranges<'a>(ranges: impl IntoIterator<Item = &'a Range<Tick>>) -> String {
    list((ranges.into_iter()).map(|r| format!("[{},{}]", r.start.0, r.end.0)))
}

fn sign(mark: Mark) -> &'static str {
    match mark {
        Mark::Same => "\" \"",
        Mark::Gone => "\"-\"",
        Mark::New => "\"+\"",
    }
}

/// What all kinds have. Terms of the legend stay on their own, as they often explain values.
fn head(
    title: Option<&str>,
    short: &[(String, String)],
    view: &View,
    notes: &[String],
    elsewhere: Option<String>,
) -> Object {
    let pair = |term: &str, text: &str| list([string(term), string(text)]);
    let short = list(short.iter().map(|(term, text)| pair(term, text)));
    let terms = list(view.legend.iter().map(|(term, text)| pair(term, text)));
    // The page has the legend already.
    let legend: Vec<String> = plot::legend(view).collect();
    // The line about signals that aren't in the picture belongs to their curves.
    let (line, notes): (Vec<&String>, Vec<&String>) = (notes.iter())
        .filter(|note| !legend.contains(note))
        .partition(|note| elsewhere.is_some() && note.starts_with(ELSEWHERE));
    let elsewhere = elsewhere.map(|pictures| {
        let text = line.first().map_or("", |line| line.as_str());
        let object = Object::new().with("text", string(text));
        object.with("pictures", pictures).end()
    });
    let names = view
        .names
        .as_ref()
        .map(|names| list(names.iter().map(|name| string(name))));
    Object::new()
        .with("names", optional(names))
        .with("title", optional(title.map(string)))
        .with("legend", list([short, terms]))
        .with("notes", list(notes.into_iter().map(|note| string(note))))
        .with("elsewhere", optional(elsewhere))
}

fn grid(
    (grid, registers): (&Grid, &str),
    kind: Kind,
    view: &View,
    elsewhere: Option<String>,
) -> String {
    let (name, content) = match kind {
        Kind::Text => ("table", table(grid, registers)),
        _ => ("diagram", diagram(grid, registers)),
    };
    head(
        grid.title.as_deref(),
        &grid.short,
        view,
        &grid.notes,
        elsewhere,
    )
    .with("kind", string(name))
    .with("content", content)
    .end()
}

/// What the picture leaves out, which the page can show in steps: from one row to another.
fn folds(grid: &Grid) -> String {
    list(grid.folds().iter().map(|fold| {
        let what = string(&grid.what_is_in(fold));
        format!("[{},{},{what}]", fold.start, fold.end)
    }))
}

/// No [`registers`].
const NONE: &str = "{}";

/// What the bits of the signals and fields mean, by the keys that the numbers have.
fn registers(recordings: &[&Recording], view: &View) -> String {
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    for w in recordings {
        let signals = w.signals().iter().map(|decl| (decl, false));
        for (decl, is_field) in signals.chain(w.fields().iter().map(|decl| (decl, true))) {
            if let Some(register) = &decl.register {
                let radix = if is_field {
                    view.radix_of_field(decl)
                } else {
                    view.radix_of(decl)
                };
                let key = registers::key(&decl.path, is_field);
                all.insert(key, register_of(decl, register, radix));
            }
        }
    }
    let all = all.iter();
    all.fold(Object::new(), |object, (key, parts)| {
        object.with(key, parts)
    })
    .end()
}

/// What the page needs to write a number with all of its bits, and its parts.
///
/// The states come first, as they tell the most: `["state", [["111", "39", "Operation enabled"]]]`, with the mask and the value. Then
/// `[3, "fault"]` or `[8, 9, "mode"]`, in the order of the bits.
fn register_of(decl: &SignalDecl, register: &Register, radix: Radix) -> String {
    let SignalKind::Int { bits, signed } = decl.kind else {
        unreachable!("only whole numbers have bits")
    };
    let mut parts: Vec<&Part> = register.parts().iter().collect();
    parts.sort_by_key(|part| match part.what {
        What::States(_) => None,
        What::Bit(bit) => Some(bit),
        What::Field(first, _) => Some(first),
    });
    let json = parts.into_iter().map(|part| {
        let name = string(&part.name);
        match &part.what {
            What::Bit(bit) => format!("[{bit},{name}]"),
            What::Field(first, last) => format!("[{first},{last},{name}]"),
            What::States(states) => {
                let states = states.iter().map(|state| {
                    let (mask, value, name) = (state.mask, state.value, string(&state.name));
                    format!("[\"{mask}\",\"{value}\",{name}]")
                });
                format!("[{name},{}]", list(states))
            }
        }
    });
    // A number in binary already has all of its bits in the box.
    let radix = if radix == Radix::Dec { "dec" } else { "hex" };
    Object::new()
        .with("name", string(decl.path.as_str()))
        .with("bits", bits.to_string())
        .with("isSigned", signed.to_string())
        .with("radix", string(radix))
        .with("parts", list(json))
        .end()
}

fn table(grid: &Grid, registers: &str) -> String {
    let beside = grid.beside.iter().map(|beside| {
        let [first, last] = beside.rows;
        let html = string(&beside.html());
        format!("[{first},{last},{},{html}]", beside.level)
    });
    Object::new()
        .with("headings", string(&grid.html_headings()))
        .with(
            "columns",
            (grid.width() + usize::from(grid.has_signs())).to_string(),
        )
        .with("rows", list(grid.html_rows().iter().map(|row| string(row))))
        .with("folds", folds(grid))
        .with("levels", beside::levels(&grid.beside).to_string())
        .with("registers", registers)
        .with("beside", list(beside))
        .end()
}

/// Each row starts at y = 0, and the page puts it where it belongs.
fn diagram(grid: &Grid, registers: &str) -> String {
    let pieces = diagram::pieces(grid);
    let rows = pieces.rows.iter().map(|row| {
        let (height, base) = (number(row.height), number(row.base));
        let taken = row
            .taken
            .iter()
            .map(|Rect { x, y }| numbers([x.0, x.1, y.0, y.1].map(Some)));
        format!("[{height},{base},{},{}]", string(&row.svg), list(taken))
    });
    let flights = pieces.flights.iter().map(|flight| {
        Object::new()
            .with("from", flight.row.to_string())
            .with("to", optional(flight.to.map(|row| row.to_string())))
            .with("x", numbers(flight.x.map(Some)))
            .with("class", string(flight.class))
            .end()
    });
    let rulers = pieces.rulers.iter().map(|ruler| {
        Object::new()
            .with(
                "ends",
                list(ruler.ends.map(|end| match end {
                    Place::Row(row) => format!("[{row},0]"),
                    Place::Before(row) => format!("[{row},-1]"),
                    Place::After(row) => format!("[{row},1]"),
                })),
            )
            .with("isPoint", ruler.is_point.to_string())
            .with("whole", ruler.is_whole.to_string())
            .with("class", string(ruler.class))
            .with(
                "reached",
                list((ruler.reached.iter()).map(|(x, is_start)| format!("[{x},{is_start}]"))),
            )
            .with("x", number(ruler.x))
            .with("label", string(&ruler.label))
            .end()
    });
    Object::new()
        .with("shell", string(&pieces.shell))
        .with("width", number(pieces.width))
        .with("top", number(pieces.top))
        .with("lanes", numbers(pieces.lanes.iter().map(|x| Some(*x))))
        .with("rows", list(rows))
        .with("flights", list(flights))
        .with("rulers", list(rulers))
        .with("registers", registers)
        .with("folds", folds(grid))
        .end()
}

/// `registers`: those of the messages, if there are diagrams of them.
fn curves(
    (picture, registers): (&Picture, &str),
    view: &View,
    elsewhere: Option<String>,
) -> String {
    let labels = picture.time_labels();
    let sides = |track: &Track| match track.changed {
        Some((old, new, _)) => [Some(old.w.end()), Some(new.w.end())],
        None => [None, None],
    };
    // Without a changed signal, both may still end at different times.
    let along = picture.paths.iter().flat_map(Path::along);
    let along = along.flat_map(|(both, _)| both);
    let all = picture.tracks.iter().chain(along);
    let ends = all.map(sides).find(|ends| ends[0].is_some());
    let ends = ends.unwrap_or([None, Some(picture.full.end)]);
    let signals = picture.tracks.iter().flat_map(Track::signals);
    let signals: Vec<&str> = signals.map(|t| t.path.as_str()).collect();
    let visible = Visible {
        signals: signals.into_iter().chain(picture.told(0.0)).collect(),
        messages: picture.arrows.iter().filter_map(|a| a.difference).collect(),
        ..Visible::default()
    };
    let (tick, digits) = labels.of_a_tick();
    // The rows of such signals say so.
    let says_so = |note: &String| {
        let of = |is_old| note.strip_suffix(&format!(": {}", picture.sides.alone(is_old)));
        of(true)
            .or(of(false))
            .is_some_and(|path| visible.signals.contains(path))
    };
    let mut notes = picture.notes(&visible, false);
    notes.retain(|note| !says_so(note));
    head(
        picture.title.as_deref(),
        &picture.short,
        view,
        &notes,
        elsewhere,
    )
    .with("kind", string("curves"))
    .with(
        "unit",
        string(match &labels.axis {
            Some(axis) => axis.unit.as_deref().unwrap_or_default(),
            None => labels.unit(),
        }),
    )
    .with("tick", number(tick))
    .with("zero", picture.zero().to_string())
    .with("digits", digits.to_string())
    .with("axis", optional(labels.axis.as_deref().map(x_axis)))
    .with(
        "ends",
        list(ends.map(|end| optional(end.map(|end| end.0.to_string())))),
    )
    .with("full", picture.full.end.0.to_string())
    .with("tracks", list(picture.tracks.iter().map(track)))
    .with(
        "paths",
        list(picture.paths.iter().map(|p| path(p, picture))),
    )
    .with("log", list(picture.placed_log().iter().flat_map(entry)))
    .with(
        "markers",
        list(picture.markers.iter().map(|m| marker(m, &picture.tracks))),
    )
    .with(
        "arrows",
        list(picture.arrows.iter().map(|a| arrow(a, picture))),
    )
    .with("lanes", optional(picture.extras.as_ref().map(lanes)))
    .with(
        "parts",
        optional(picture.extras.as_ref().map(|extras| {
            list(extras.parts.iter().map(|part| {
                let labels = picture.log_labels();
                Object::new()
                    .with("title", string(&labels.stretch(&part.ticks)))
                    .with("content", diagram(&part.grid, registers))
                    .end()
            }))
        })),
    )
    .end()
}

/// An image, and what the page needs to find a place in it.
fn path(path: &Path, picture: &Picture) -> String {
    let marks = path.marks(&picture.markers);
    let has_rows = !picture.tracks.is_empty() || !picture.log.is_empty();
    let series = |([x, y], is_path): ([&Track; 2], bool)| {
        Object::new()
            .with("x", track(x))
            .with("y", track(y))
            .with("isPath", is_path.to_string())
            .end()
    };
    let ends = path.ends().map(|ends| numbers(ends.map(Some)));
    Object::new()
        .with(
            "image",
            string(&path.image(&marks, has_rows, &picture.sides)),
        )
        .with("place", numbers(path.place().map(Some)))
        .with("ends", list(ends))
        .with("series", list(path.along().into_iter().map(series)))
        .with("isRound", path.is_round.to_string())
        .with("turn", optional(path.turn.map(|turn| turn.to_string())))
        .end()
}

/// A message between two rows: when, from which one to which one, its name, whose it is, and when it arrives.
fn arrow(arrow: &Arrow, picture: &Picture) -> String {
    let row = |path: &str| picture.row_of(path).map(|i| i.to_string());
    let sign = match arrow.tone {
        Tone::Same => " ",
        Tone::Gone => "-",
        Tone::Fresh => "+",
    };
    list([
        arrow.tick.0.to_string(),
        optional(arrow.from.as_deref().and_then(row)),
        optional(row(&arrow.to)),
        string(&arrow.name),
        string(sign),
        optional(arrow.arrived.map(|tick| tick.0.to_string())),
    ])
}

/// The values along the x-axis, and sets of ticks that can label it.
fn x_axis(axis: &XAxis) -> String {
    Object::new()
        .with("name", string(&axis.name))
        .with("t", ticks(axis.values.iter().map(|(tick, _)| *tick)))
        .with(
            "text",
            list(axis.values.iter().map(|(_, text)| string(text))),
        )
        .with(
            "rounds",
            list((axis.rounds.iter()).map(|set| ticks(set.iter().copied()))),
        )
        .end()
}

/// An entry of the log: once if it is the same, else the accepted and the new one.
fn entry(entry: &Entry) -> Vec<String> {
    let at =
        |tick: Tick, sign: &str| list([tick.0.to_string(), string(&entry.text), sign.to_owned()]);
    if entry.differs() {
        let old = entry.old.map(|tick| at(tick, "\"-\""));
        old.into_iter()
            .chain(entry.new.map(|tick| at(tick, "\"+\"")))
            .collect()
    } else {
        entry
            .new
            .or(entry.old)
            .map(|tick| at(tick, "\" \""))
            .into_iter()
            .collect()
    }
}

fn track(track: &Track) -> String {
    let axes = if track.has_states() {
        track.state_axes(true)
    } else {
        track.axes(true)
    };
    let mut sides: Vec<(&str, Side)> =
        (track.sides.iter().map(|(s, r)| (name_of(*r), *s))).collect();
    let mut spans: &[Range<Tick>] = track.difference.map_or(&[], |d| d.fails);
    if let Some((old, new, differ)) = track.changed {
        sides.extend([("old", old), ("new", new)]);
        spans = differ;
    }
    let decl = sides[0].1.decl();
    // An abbreviated name has its unit in the legend only, but here is room for it.
    let own = decl.unit.as_deref().map(plot::quoted);
    let heading = track.heading();
    let label = heading.strip_suffix(']');
    let (name, unit) = match label.and_then(|label| label.rsplit_once(" [")) {
        Some((name, unit)) => (name, Some(unit)),
        None => (heading, own.as_deref()),
    };
    let mut out = Object::new()
        .with("name", string(name))
        .with("unit", optional(unit.map(string)))
        .with("sub", optional(track.sub.as_deref().map(string)))
        .with(
            "axes",
            list(
                axes.iter()
                    .zip(axes_of(&sides, axes.len()))
                    .map(|(a, s)| axis(a, s)),
            ),
        )
        .with("fails", ranges(&[spans, track.rest.as_slice()].concat()))
        .with(
            "heights",
            list(track.levels.iter().map(|state| string(state))),
        );
    let last = axes.len() - 1;
    // Only a number in a box is there as a text.
    let is_word = (sides.iter()).all(|(_, side)| side.category().has_states());
    let register = track.register.as_ref().filter(|_| is_word);
    if let Some(register) = register {
        let side = sides[sides.len() - 1].1;
        out = out.with(
            "register",
            register_of(side.decl(), register, side.look.radix),
        );
    }
    for (i, (name, side)) in sides.iter().enumerate() {
        let mut json = curve(*side, &axes[i.min(last)], i.min(last));
        if register.is_some() {
            let changes = side.w.trace(side.id).changes().iter();
            let bits = changes.map(|(_, value)| bits(&side.decl().kind, value));
            let bits = bits.map(|bits| optional(bits.map(|bits| format!("\"{bits}\""))));
            json = json.with("bits", list(bits));
        }
        if !track.levels.is_empty() {
            let changes = side.w.trace(side.id).changes().iter();
            let levels = changes.map(|(_, value)| Level::of(*side, value, &track.levels));
            let levels = levels.map(|level| optional(level.map(|level| level.index.to_string())));
            json = json.with("heights", list(levels));
        }
        out = out.with(name, json.end());
    }
    if let Some(allowed) = track.band().filter(|_| axes.len() == 1) {
        out = out.with("band", band(&allowed, &axes[0]));
    }
    if track.difference.is_some() {
        out = out.with("isDifference", "true");
    }
    if let Some(name) = track.own_name() {
        out = out
            .with("ownName", string(name))
            .with("place", track.place.to_string());
    }
    let references = (track.references.iter()).map(|r| reference(r, track, &axes[last]));
    out.with("references", list(references)).end()
}

/// A reference has the axis of its `target`.
fn reference(track: &Track, target: &Track, axis: &YAxis) -> String {
    let kin = match track.kin {
        Kin::Reference => "reference",
        Kin::Peer => "peer",
        Kin::Behind => "behind",
    };
    let mut out = Object::new()
        .with("name", string(track.name_for(target)))
        .with("kin", string(kin));
    if let Some((old, new, spans)) = track.changed {
        out = out
            .with("fails", ranges(&[spans, track.rest.as_slice()].concat()))
            .with("old", curve(old, axis, 0).end())
            .with("new", curve(new, axis, 0).end());
        if let Some(allowed) = track.band() {
            out = out.with("band", band(&allowed, axis));
        }
        return out.end();
    }
    out = out.with("fails", ranges(&[]));
    if track.kin == Kin::Behind {
        for (name, is_old) in [("old", true), ("new", false)] {
            if let Some(side) = track.side(is_old) {
                out = out.with(name, curve(side, axis, 0).end());
            }
        }
        return out.end();
    }
    for (side, role) in &track.sides {
        out = out.with(name_of(*role), curve(*side, axis, 0).end());
    }
    out.end()
}

fn name_of(role: plot::Role) -> &'static str {
    match role {
        plot::Role::Removed => "old",
        plot::Role::Added => "new",
        plot::Role::Only | plot::Role::Same => "both",
    }
}

/// The side whose numbers an axis has.
fn axes_of<'a>(sides: &[(&str, Side<'a>)], count: usize) -> Vec<Side<'a>> {
    let sides = sides.iter().map(|(_, side)| *side);
    if count == 1 {
        sides.rev().take(1).collect()
    } else {
        sides.collect()
    }
}

/// Decimal numbers on a linear axis have `digits`: the page can write them itself, for as few or many values as it
/// has room for.
fn axis(axis: &YAxis, side: Side) -> String {
    let ticks = axis
        .ticks
        .iter()
        .map(|(at, label)| list([number(*at), string(label)]));
    let mut out = Object::new()
        .with("low", number(axis.low))
        .with("high", number(axis.high))
        .with("levels", (side.category() != Category::Number).to_string())
        .with("states", side.category().has_states().to_string())
        .with("ticks", list(ticks))
        .with("isFixed", side.look.range.is_some().to_string())
        .with("notes", list(axis.legend.iter().map(|line| string(line))));
    if let Some(digits) = plain_digits(side) {
        out = out
            .with("digits", digits.to_string())
            .with("origin", number(axis.origin()));
    }
    out.end()
}

/// The decimals of numbers that the page can write from their position. Not those in boxes, as these are names.
fn plain_digits(side: Side) -> Option<u8> {
    // Up to here, a float has all digits.
    const EXACT: u64 = 1 << 53;
    if side.category().has_states() {
        return None;
    }
    let is_exact = side
        .w
        .trace(side.id)
        .changes()
        .iter()
        .all(|(_, value)| match value {
            Value::Int(i) => i.unsigned_abs() < u128::from(EXACT),
            Value::Real(units) => units.unsigned_abs() < EXACT,
            _ => true,
        });
    let is_plain = side.look.scale == Scale::Linear && side.look.radix == Radix::Dec;
    match side.decl().kind {
        SignalKind::Int { .. } | SignalKind::Real { .. } if is_exact && is_plain => {
            side.decl().kind.decimals()
        }
        _ => None,
    }
}

/// The changes of a signal: ticks, positions, and texts unless the page can write them.
fn curve(side: Side, axis: &YAxis, index: usize) -> Object {
    let changes = side.w.trace(side.id).changes();
    let at = |value: &Value| axis.position(side.decl(), value);
    let mut out = Object::new()
        .with("axis", index.to_string())
        .with("end", side.w.end().0.to_string())
        .with("linear", side.look.is_linear().to_string())
        .with("t", ticks(changes.iter().map(|(tick, _)| *tick)))
        .with("y", numbers(changes.iter().map(|(_, value)| at(value))));
    if let Some(zero) = at(&side.zero()).filter(|_| side.has_stems()) {
        out = out.with("zero", number(zero));
    }
    if plain_digits(side).is_none() {
        out = out.with(
            "text",
            list(changes.iter().map(|(_, value)| string(&side.text(value)))),
        );
    }
    // Long texts have a short name.
    let name = |value: &Value| axis.name(side.decl(), value);
    if (changes.iter()).any(|(_, value)| name(value).is_some_and(|name| name != side.text(value))) {
        let names = changes.iter().map(|(_, value)| name(value));
        out = out.with(
            "names",
            list(names.map(|n| optional(n.map(|n| string(&n))))),
        );
    }
    out
}

/// What the tolerance allows around the accepted curve: from each of the ticks on, the lowest and highest position.
fn band(allowed: &Band, axis: &YAxis) -> String {
    let places = |is_low: bool| {
        numbers(allowed.steps().iter().map(|(_, ends)| {
            let (low, high) = axis.places((*ends)?);
            Some(if is_low { low } else { high })
        }))
    };
    Object::new()
        .with("t", ticks(allowed.steps().iter().map(|(tick, _)| *tick)))
        .with("low", places(true))
        .with("high", places(false))
        .end()
}

fn marker(marker: &Marker, tracks: &[Track]) -> String {
    let track = tracks.iter().position(|track| marker.is_below(track));
    let runs = marker.runs.iter().map(|run| {
        let stretches = run.measures.iter().map(|m| {
            let (from, to) = (m.stretch.ticks.start.0, m.stretch.ticks.end.0);
            let texts = format!("{},{}", string(&m.time), string(&m.number));
            let (starts, ends) = (m.stretch.starts, m.stretch.ends);
            format!("[{from},{to},{starts},{ends},{texts},{}]", m.is_shared)
        });
        Object::new()
            .with(
                "sign",
                match run.tone {
                    Tone::Same => "\" \"",
                    Tone::Gone => "\"-\"",
                    Tone::Fresh => "\"+\"",
                },
            )
            .with("stretches", list(stretches))
            .end()
    });
    Object::new()
        .with("label", string(&marker.label))
        .with("track", optional(track.map(|i| i.to_string())))
        .with("point", marker.is_point.to_string())
        .with("runs", list(runs))
        .end()
}

/// What happens between cyclic messages, below the first `after` tracks.
fn lanes(extras: &Extras) -> String {
    let rows = extras.lanes.iter().map(|lane| {
        let happenings = (lane.happenings.iter()).map(|h| {
            list([
                h.tick.0.to_string(),
                string(&h.text),
                sign(h.mark).to_owned(),
            ])
        });
        Object::new()
            .with("name", string(&lane.label))
            .with("sub", string(&lane.sub))
            .with("happenings", list(happenings))
            .end()
    });
    Object::new()
        .with("after", extras.after.to_string())
        .with("rows", list(rows))
        .end()
}

#[cfg(test)]
mod tests {
    use super::ticks;
    use crate::time::Tick;
    use std::time::Duration;

    use proptest::prelude::*;
    use serde_json::{Value as Json, json};

    use crate::diff::tests::pair;
    use crate::recording::arbitrary::with_registers;
    use crate::render::document_diff;
    use crate::render::interactive;
    use crate::{
        Edge, Plot, Radix, Recorder, Recording, Register, Scale, SequenceDiagram, Table, Timebase,
        View,
    };

    #[test]
    fn ticks_as_distances() {
        let text = |list: &[u64]| ticks(list.iter().copied().map(Tick));
        assert_eq!(text(&[]), "[]");
        assert_eq!(text(&[7]), "[7]");
        assert_eq!(text(&[0, 1, 2, 3, 9, 20, 31]), "[0,[1,3],6,[11,2]]");
    }

    fn parse(old: Option<&Recording>, new: &Recording, view: &View) -> Json {
        let text = interactive(old, new, view);
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
    }

    /// 10 ms per cycle: `on` from `start` to 8, `level` rises by 0.5.
    fn tank(start: u64, tolerance: f64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let on = rec.bool("on");
        let level = rec.real("tank.level", 1);
        rec.unit(level, "l");
        rec.tolerance(level, tolerance);
        for t in 0..10 {
            rec.tick(t);
            if t == start {
                rec.log("filling");
            }
            rec.set(on, (start..8).contains(&t));
            rec.set(level, if t < start { 2.0 } else { 2.5 });
        }
        rec.finish()
    }

    #[test]
    fn a_changed_signal() {
        let view = View::of(Plot::all().ruler("full", Edge::rise("on"), Edge::fall("on")))
            .title("A \"tank\"")
            .abbreviate("tank.level", "L")
            .explain("0", "closed");
        let json = parse(Some(&tank(2, 0.5)), &tank(4, 0.5), &view);
        assert_eq!(json["title"], "A \"tank\"");
        assert_eq!(
            json["legend"],
            json!([[["L", "tank.level [l]"]], [["0", "closed"]]])
        );
        assert_eq!(json["notes"], json!([]));
        let time = ["unit", "tick", "digits", "ends", "full"].map(|name| json[name].clone());
        assert_eq!(json!(time), json!(["ms", 10, 0, [10, 10], 10]));
        let on = &json["tracks"][0];
        assert_eq!((&on["name"], &on["unit"]), (&json!("on"), &Json::Null));
        assert_eq!(on["fails"], json!([[2, 4]]));
        assert_eq!(
            on["old"],
            json!({"axis": 0, "end": 10, "linear": false, "t": [0, 2, 6], "y": [0, 1, 0], "text": ["0", "1", "0"]})
        );
        assert_eq!(on["new"]["t"], json!([0, [4, 2]]), "at 0, 4 and 8");
        assert_eq!(on["axes"][0]["ticks"], json!([[0, "0"], [1, "1"]]));
        // Within its tolerance, so nothing fails.
        let level = &json["tracks"][1];
        assert_eq!((&level["name"], &level["unit"]), (&json!("L"), &json!("l")));
        assert_eq!(level["fails"], json!([]));
        assert_eq!(level["axes"][0]["digits"], 1);
        let origin = level["axes"][0]["origin"].as_f64().unwrap();
        let at = |end: &str| level["band"][end][0].as_f64().unwrap() + origin;
        assert_eq!((at("low"), at("high")), (1.5, 2.5));
        assert_eq!(level["old"]["text"], Json::Null, "the page writes numbers");
        assert_eq!(
            json["log"],
            json!([[2, "filling", "-"], [4, "filling", "+"]])
        );
        let runs = &json["markers"][0]["runs"];
        assert_eq!(json["markers"][0]["track"], 0);
        assert_eq!(
            runs[0],
            json!({"sign": "-", "stretches": [[2, 8, true, true, "60 ms", "60", false]]})
        );
        assert_eq!(runs[1]["stretches"][0][4], "40 ms");
    }

    #[test]
    fn numbers_in_boxes_have_texts() {
        let mut rec = Recorder::new(Timebase::ticks());
        let word = rec.int::<u8>("word");
        for (tick, value) in [(0, 1), (1, 2)] {
            rec.tick(tick);
            rec.set(word, value);
        }
        let w = rec.finish();
        let in_hex = View::default().radix("word", Radix::Hex);
        let text = |view| parse(None, &w, view)["tracks"][0]["both"]["text"].clone();
        assert_eq!(text(&in_hex), json!(["0x01", "0x02"]));
        assert_eq!(text(&View::default()), Json::Null);
    }

    /// The page gets what the bits mean, and next to each number what its bits are. Images only have the number.
    #[test]
    fn registers_of_numbers() {
        let status = Register::new()
            .bit(3, "fault")
            .field(8..=9, "mode")
            .bit(0, "ready")
            .states("state", [(0x6F, 0x27, "On")]);
        let run = |value: u16| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (on, word) = (rec.bool("on"), rec.int::<u16>("word"));
            rec.bits(word, &status);
            for (tick, value) in [(0, 1), (5, value)] {
                rec.tick(tick);
                // So the rows of the table belong to each other.
                rec.set(on, tick > 0);
                rec.set(word, value);
                rec.message_with("drive", "plc", "status", &value, |s, value| {
                    s.field("word", *value).bits(&status);
                });
            }
            rec.finish()
        };
        let (old, new) = (run(0x0237), run(0x0218));
        let show = |view: View| {
            let image = document_diff(&old, &new, &crate::diff(&old, &new), &view).text;
            assert!(!image.contains("data-bits"));
            parse(Some(&old), &new, &view)
        };
        let modes = json!(["state", [["111", "39", "On"]]]);
        let parts = json!([modes, [0, "ready"], [3, "fault"], [8, 9, "mode"]]);
        let register = |name: &str| json!({"name": name, "bits": 16, "isSigned": false, "radix": "hex", "parts": parts});

        let track = &show(View::default())["tracks"][1];
        assert_eq!(track["register"], register("word"));
        assert_eq!(track["old"]["bits"], json!(["1", "567"]));
        assert_eq!(track["new"]["bits"], json!(["1", "536"]));

        let pictures = [
            (View::of(Table::all()), "s:word"),
            (View::of(SequenceDiagram::all()), "f:status.word"),
        ];
        for (view, key) in pictures {
            let content = show(view)["content"].clone();
            let registers =
                json!({"s:word": register("word"), "f:status.word": register("status.word")});
            assert_eq!(content["registers"], registers);
            let rows = content["rows"].to_string();
            for values in ["1", "567 536"] {
                let bits = format!(r#"data-bits=\"{key} {values}\""#);
                assert!(rows.contains(&bits), "{bits} is not in {rows}");
            }
        }
    }

    #[test]
    fn a_longer_recording_fails_at_its_end() {
        let run = |ticks: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let on = rec.bool("on");
            for tick in 0..ticks {
                rec.tick(tick);
                rec.set(on, true);
            }
            rec.finish()
        };
        let json = parse(Some(&run(4)), &run(6), &View::default());
        let on = &json["tracks"][0];
        assert_eq!(on["fails"], json!([[4, 6]]));
        assert_eq!([&on["old"]["end"], &on["new"]["end"]], [4, 6]);
        let json = parse(Some(&run(4)), &run(4), &View::default());
        assert_eq!(json["tracks"][0]["both"]["end"], 4);
    }

    #[test]
    fn one_recording() {
        let json = parse(None, &tank(2, 0.0), &View::default());
        assert_eq!(json["ends"], json!([null, 10]));
        assert_eq!(json["tracks"][0]["both"]["t"], json!([0, 2, 6]));
        assert_eq!(json["log"], json!([[2, "filling", " "]]));
    }

    /// Numbers that the page can't write itself come with their texts.
    #[test]
    fn numbers_with_texts() {
        let mut rec = Recorder::new(Timebase::ticks());
        let word = rec.int::<u16>("word");
        let big = rec.int::<u64>("big");
        let small = rec.real("small", 3);
        rec.set(word, 255);
        rec.set(big, u64::MAX);
        rec.set(small, 0.001);
        rec.tick(3);
        rec.set(small, 100.0);
        let view = View::of(Plot::all().scale("small", Scale::SymLog)).radix("word", Radix::Hex);
        let json = parse(None, &rec.finish(), &view);
        let text = |i: usize| json["tracks"][i]["both"]["text"][0].clone();
        assert_eq!(
            [text(0), text(1), text(2)],
            ["0x00ff", "18446744073709551615", "0.001"]
        );
        assert_eq!(json["tracks"][0]["axes"][0]["digits"], Json::Null);
    }

    #[test]
    fn diagrams_and_tables() {
        let record = |ok: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.message("plc", "valve", "open");
            if ok {
                rec.message("valve", "plc", "opened");
            }
            rec.finish()
        };
        let view = View::of(SequenceDiagram::all())
            .title("Opening")
            .abbreviate("valve", "V1");
        let json = parse(Some(&record(true)), &record(false), &view);
        assert_eq!(
            (&json["kind"], &json["title"]),
            (&json!("diagram"), &json!("Opening"))
        );
        assert_eq!(json["legend"][0], json!([["V1", "valve"]]));
        let svg = json["content"].to_string();
        assert!(svg.contains(">open</text>") && svg.contains("arrow gone"));
        // The page has all this for every kind of picture.
        for once in ["Opening", ">valve<", "accepted"] {
            assert!(!svg.contains(once), "{once}: {svg}");
        }
        let json = parse(
            Some(&tank(2, 0.0)),
            &tank(4, 0.0),
            &View::of(Table::of(["on"])),
        );
        assert_eq!(json["kind"], "table");
        let table = &json["content"];
        let headings = table["headings"].as_str().unwrap();
        assert!(
            headings.ends_with("<th>on</th><th>log</th></tr>\n"),
            "{headings}"
        );
        assert_eq!(table["folds"], json!([]));
        assert!(table["rows"][0].as_str().unwrap().starts_with("<tr>"));
        // What the table leaves out has curves of its own.
        assert_eq!(json["notes"], json!([]));
        let elsewhere = &json["elsewhere"];
        assert_eq!(
            elsewhere["text"],
            "also differs, not in this picture: tank.level"
        );
        let tracks = elsewhere["pictures"][0]["tracks"].as_array().unwrap();
        let names: Vec<&Json> = tracks.iter().map(|track| &track["name"]).collect();
        assert_eq!(names, ["tank.level"]);
        assert_eq!(tracks[0]["fails"], json!([[2, 4]]));
    }

    proptest! {
        #[test]
        fn always_valid((old, new) in pair()) {
            let (old, new) = (with_registers(&old), with_registers(&new));
            for view in [View::default(), View::of(Table::of(new.signals().iter().map(|s| s.path.as_str()))), View::of(SequenceDiagram::all())] {
                parse(Some(&old), &new, &view);
                parse(None, &new, &view);
            }
        }
    }
}
