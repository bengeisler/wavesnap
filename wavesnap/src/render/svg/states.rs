//! Signals with [states](crate::render::states) in an image. The two strips of a difference are one if all states have heights:
//! what both have is gray, and only the rest has a color.

use std::fmt::Write as _;
use std::ops::Range;

use super::markers::Rect;
use super::{
    CHAR, Frame, PlotSpec, Style, Track, apart, areas, escape, n, path, plots, split, text,
};
use crate::render::layout::Column;
use crate::render::plot::{column_in, start_of};
use crate::render::sides::Sides;
use crate::render::states::{Hung, State, hang, states};

/// Height of a strip, and the room between two.
const HEIGHT: f64 = 22.0;
const BETWEEN: f64 = 4.0;
/// Of the lowest state with a height that isn't empty, and above the highest one.
pub(super) const LOW: f64 = 3.0;
const FREE: f64 = 4.0;
/// Height of a row of names outside.
const ROW: f64 = 15.0;
/// Around a name in its box, together.
const AROUND: f64 = 4.0;
/// From the line of a name to the name, and from there to the next line.
const NEXT_TO: f64 = 5.0;

/// The styles of states with a height.
pub(super) const LEVELS: &str = "\
.wavesnap .level{fill:var(--ws-data)}.wavesnap .level.gone{fill:var(--ws-gone)}.wavesnap .level.fresh{fill:var(--ws-fresh)}";

/// The styles of a strip.
pub(super) const STYLES: &str = "\
.wavesnap .to-name{fill:none;stroke:var(--ws-muted);stroke-width:1}\
.wavesnap .to-name.gone{stroke:var(--ws-gone)}.wavesnap .to-name.fresh{stroke:var(--ws-fresh)}";

/// The strips of a plot, and the names outside.
pub(in crate::render) struct Band {
    pub(super) strips: Vec<(Vec<State>, Style)>,
    /// Whether both strips are drawn as one.
    is_one: bool,
    /// Those above the first strip and below the last one, with how many rows they need.
    above: (Vec<Name>, usize),
    below: (Vec<Name>, usize),
    /// Columns where there are too many names. They are left out.
    pub(super) crowds: Vec<Range<usize>>,
    /// What the recordings are called.
    names: Sides,
}

/// A name outside of its box.
struct Name {
    /// Of the line to its box, from the start of the plot.
    x: f64,
    row: usize,
    text: String,
    class: &'static str,
}

impl Name {
    fn end(&self) -> f64 {
        self.x + NEXT_TO + width(&self.text)
    }
}

#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn width(text: &str) -> f64 {
    text.chars().count() as f64 * CHAR
}

/// The plots of a track, those with states as strips. Also the columns with too many names, if there may be
/// `crowds`; if not, such a signal is drawn as a curve.
pub(in crate::render) fn plots_on<'a>(
    track: &Track<'a>,
    columns: &[Column],
    column_width: f64,
    crowds: bool,
) -> (Vec<PlotSpec<'a>>, Vec<Range<usize>>) {
    if !track.has_states() {
        return (plots(track), Vec::new());
    }
    let mut specs = plots(track);
    let mut all = Vec::new();
    for (spec, axis) in specs.iter_mut().zip(track.state_axes(true)) {
        let has_states = |(side, _): &(super::Side, Style)| side.category().has_states();
        if !spec.curves.iter().all(has_states) {
            continue;
        }
        spec.axis = axis;
        let band = Band::new(spec, &track.levels, columns, column_width, &track.names);
        all.extend(band.crowds.iter().cloned());
        spec.band = Some(band);
    }
    if !crowds && !all.is_empty() {
        return (plots(track), Vec::new());
    }
    (specs, joined(all))
}

/// Without overlaps, from left to right.
fn joined(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| range.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => out.push(range),
        }
    }
    out
}

impl Band {
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    fn new(
        spec: &PlotSpec,
        levels: &[Box<str>],
        columns: &[Column],
        column_width: f64,
        names: &Sides,
    ) -> Self {
        let common = (spec.curves.iter()).map(|(side, _)| side.w.end()).min();
        let is_apart = |column: &Column| {
            let is_over = common.is_some_and(|end| start_of(column) >= end);
            spec.is_alone() || column_in(column, &spec.apart) || is_over
        };
        let strips: Vec<(Vec<State>, Style)> = (spec.curves.iter().enumerate())
            .map(|(i, (side, style))| {
                let other = (spec.curves.len() == 2).then(|| spec.curves[1 - i].0);
                let states = states(*side, other, &spec.axis, levels, columns, is_apart);
                (states, *style)
            })
            .collect();
        let mut all = strips.iter().flat_map(|(states, _)| states);
        let mut band = Band {
            strips: Vec::new(),
            is_one: strips.len() == 2 && all.all(|state| state.level.is_some()),
            above: (Vec::new(), 0),
            below: (Vec::new(), 0),
            crowds: Vec::new(),
            names: names.clone(),
        };
        let mut outside = Vec::new();
        for (i, (states, style)) in strips.iter().enumerate() {
            let is_above = i + 1 < strips.len();
            let names: Vec<(&State, f64)> = (states.iter())
                .filter(|state| !fits(state, column_width))
                // What is the same is named once, below.
                .filter(|state| !is_above || state.differs)
                .map(|state| {
                    let Range { start, end } = state.columns;
                    (state, (start + end) as f64 / 2.0 * column_width)
                })
                .collect();
            let places: Vec<(f64, f64)> = (names.iter())
                .map(|(state, x)| (*x, x + 2.0 * NEXT_TO + width(&state.name)))
                .collect();
            let hung = hang(&places);
            for crowd in &hung.crowds {
                let [first, last] = [crowd.start, crowd.end - 1].map(|i| &names[i].0.columns);
                band.crowds.push(first.start..last.end);
            }
            outside.push((names, hung, *style));
        }
        band.crowds = joined(std::mem::take(&mut band.crowds));
        let count = outside.len();
        for (i, (names, hung, style)) in outside.into_iter().enumerate() {
            let side = if i + 1 < count {
                &mut band.above
            } else {
                &mut band.below
            };
            *side = placed(&names, &hung, style, &band.crowds);
        }
        band.strips = strips;
        band
    }

    pub(super) fn height(&self) -> f64 {
        self.top() + self.height_of_strips() + rows(self.below.1)
    }

    /// Whether what both recordings have is drawn once.
    pub(super) fn is_one(&self) -> bool {
        self.is_one
    }

    /// How many strips one sees.
    pub(super) fn count(&self) -> usize {
        if self.is_one { 1 } else { self.strips.len() }
    }

    /// Where the first strip starts.
    pub(super) fn top(&self) -> f64 {
        rows(self.above.1)
    }

    #[allow(clippy::cast_precision_loss, reason = "two at most")]
    fn height_of_strips(&self) -> f64 {
        let count = self.count() as f64;
        count * HEIGHT + (count - 1.0) * BETWEEN
    }

    #[allow(clippy::cast_precision_loss, reason = "two at most")]
    fn top_of(&self, strip: usize) -> f64 {
        self.top() + strip as f64 * (HEIGHT + BETWEEN)
    }

    /// The top and the bottom of the strip that is `old` or not.
    pub(super) fn edges(&self, old: bool) -> [f64; 2] {
        let top = self.middle(old) - HEIGHT / 2.0;
        [top, top + HEIGHT]
    }

    /// The middle of the strip that is `old` or not.
    pub(super) fn middle(&self, old: bool) -> f64 {
        let strip = usize::from(!old && self.count() == 2);
        self.top_of(strip) + HEIGHT / 2.0
    }

    /// How far to the right names go, from the start of the plot.
    pub(super) fn right(&self) -> f64 {
        (self.names().map(|(name, _)| name.end())).fold(0.0, f64::max)
    }

    /// How many characters there are at the y-axis.
    pub(super) fn tag_width(&self) -> usize {
        if self.count() == 2 {
            self.names.widest()
        } else {
            0
        }
    }

    /// All names outside, with the top of their text.
    fn names(&self) -> impl Iterator<Item = (&Name, f64)> {
        let below = self.top() + self.height_of_strips();
        let above =
            (self.above.0.iter()).map(|name| (name, self.top() - 5.0 - rows_of(name) - ROW));
        above.chain((self.below.0.iter()).map(move |name| (name, below + 5.0 + rows_of(name))))
    }

    /// Where names are if the band is at `y`.
    pub(super) fn taken(&self, frame: &Frame, y: f64) -> impl Iterator<Item = Rect> {
        self.names().map(move |(name, top)| Rect {
            x: (frame.plot_x + name.x + NEXT_TO, frame.plot_x + name.end()),
            y: (y + top + 1.0, y + top + ROW),
        })
    }

    pub(super) fn draw(&self, body: &mut String, frame: &Frame, spec: &PlotSpec, y: f64) {
        let mut apart = apart(frame, spec);
        if spec.is_alone() {
            apart = vec![(frame.plot_x, f64::INFINITY)];
        }
        let fails = areas(frame, spec, |c| spec.is_failing(c));
        if self.is_one {
            let top = y + self.top();
            background(body, &fails, "differs", top);
            both_heights(body, frame, [0, 1].map(|i| &*self.strips[i].0), top);
            return;
        }
        for (i, (states, style)) in self.strips.iter().enumerate() {
            let top = y + self.top_of(i);
            let is_old = matches!(style, Style::Old | Style::Gone);
            let class = if is_old { "differs gone" } else { "differs" };
            background(body, &fails, class, top);
            if self.strips.len() == 2 {
                let (x, base) = (n(frame.plot_x - 8.0), n(top + HEIGHT / 2.0 + 4.0));
                let _ = write!(
                    body,
                    r#"<text class="muted" x="{x}" y="{base}" text-anchor="end">{}</text>"#,
                    escape(self.names.names()[i]),
                );
            }
            heights(body, frame, states, *style, &apart, top);
            boxes(body, frame, states, *style, &apart, top);
        }
        let strips = [self.top(), self.top() + self.height_of_strips()].map(|edge| y + edge);
        for (name, top) in self.names() {
            let x = frame.plot_x + name.x;
            // Up to the middle of the text, away from the strip.
            let (from, to) = if top < self.top() {
                (y + top + 3.0, strips[0])
            } else {
                (strips[1], y + top + ROW - 3.0)
            };
            let class = format!("to-name {}", name.class);
            let _ = write!(
                body,
                r#"<path class="{}" d="M{} {}V{}"/>"#,
                class.trim_end(),
                n(x),
                n(from),
                n(to),
            );
            text(
                body,
                x + NEXT_TO,
                y + top + ROW - 4.0,
                name.class,
                &name.text,
            );
        }
    }
}

/// Where the test fails.
fn background(body: &mut String, fails: &[(f64, f64)], class: &str, top: f64) {
    for (from, to) in fails {
        let _ = write!(
            body,
            r#"<rect class="{class}" x="{}" y="{}" width="{}" height="{}"/>"#,
            n(*from),
            n(top),
            n(to - from),
            n(HEIGHT),
        );
    }
}

/// Room for the names in `count` rows, with their lines.
#[allow(clippy::cast_precision_loss, reason = "a few rows")]
fn rows(count: usize) -> f64 {
    if count == 0 {
        0.0
    } else {
        count as f64 * ROW + 5.0
    }
}

#[allow(clippy::cast_precision_loss, reason = "a few rows")]
fn rows_of(name: &Name) -> f64 {
    name.row as f64 * ROW
}

#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn fits(state: &State, column_width: f64) -> bool {
    state.level.is_some()
        || width(&state.name) + AROUND <= state.columns.len() as f64 * column_width
}

/// The names that aren't in a crowd, and how many rows they need.
fn placed(
    names: &[(&State, f64)],
    hung: &Hung,
    style: Style,
    crowds: &[Range<usize>],
) -> (Vec<Name>, usize) {
    let free = (names.iter().zip(&hung.rows)).filter(|((state, _), _)| {
        let columns = &state.columns;
        !(crowds.iter()).any(|c| c.start < columns.end && columns.start < c.end)
    });
    let names: Vec<Name> = free
        .map(|((state, x), row)| Name {
            x: *x,
            row: *row,
            text: state.name.clone(),
            class: class_of(state, style),
        })
        .collect();
    let count = names.iter().map(|name| name.row + 1).max().unwrap_or(0);
    (names, count)
}

/// The class of a name.
fn class_of(state: &State, style: Style) -> &'static str {
    match style {
        _ if !state.differs => "",
        Style::Old | Style::Gone => "gone",
        Style::New | Style::Fresh => "fresh",
        Style::Only => "",
    }
}

/// The states of a strip that have a height: areas on a thin line.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn heights(
    body: &mut String,
    frame: &Frame,
    states: &[State],
    style: Style,
    apart: &[(f64, f64)],
    top: f64,
) {
    let x_of = |column: usize| frame.plot_x + column as f64 * frame.column_width;
    let bottom = top + HEIGHT;
    let mut base: Vec<Vec<(f64, f64)>> = Vec::new();
    let (mut same, mut own) = (String::new(), String::new());
    for state in states {
        let Some(level) = state.level else { continue };
        let [from, to] = [state.columns.start, state.columns.end].map(x_of);
        match base.last_mut() {
            Some(line) if line[1].0 >= from => line[1].0 = to,
            _ => base.push(vec![(from, bottom - 0.5), (to, bottom - 0.5)]),
        }
        let height = level.height(LOW, HEIGHT - FREE);
        if height == 0.0 {
            continue;
        }
        let area = |out: &mut String, from: f64, to: f64| {
            if from < to {
                let (x, y) = (n(from), n(bottom - height));
                let _ = write!(out, "M{x} {y}H{}V{}H{x}Z", n(to), n(bottom));
            }
        };
        let mut at = from;
        for (start, end) in apart.iter().filter(|(a, b)| *a < to && *b > from) {
            area(&mut same, at, start.max(at));
            area(&mut own, start.max(at), end.min(to));
            at = end.min(to);
        }
        area(&mut same, at, to);
    }
    if !base.is_empty() {
        let _ = write!(body, r#"<path class="grid" d="{}"/>"#, path(&base));
    }
    let class = match style {
        Style::Old | Style::Gone => "level gone",
        Style::New | Style::Fresh => "level fresh",
        Style::Only => "level",
    };
    for (class, d) in [("level", same), (class, own)] {
        if !d.is_empty() {
            let _ = write!(body, r#"<path class="{class}" d="{d}"/>"#);
        }
    }
}

/// The states of both recordings in one strip, if all have a height: gray up to where both are, and above that in the
/// color of the higher one.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn both_heights(body: &mut String, frame: &Frame, both: [&[State]; 2], top: f64) {
    let bottom = top + HEIGHT;
    let ends = |state: &State| [state.columns.start, state.columns.end];
    let mut cuts: Vec<usize> = both.iter().flat_map(|s| s.iter().flat_map(ends)).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut areas = [const { String::new() }; 3];
    let mut lines = [const { Vec::<Vec<(f64, f64)>>::new() }; 3];
    for cut in cuts.windows(2) {
        let [from, to] = [cut[0], cut[1]].map(|c| frame.plot_x + c as f64 * frame.column_width);
        let height_of = |states: &[State]| {
            let next = states.partition_point(|state| state.columns.end <= cut[0]);
            let state = states.get(next).filter(|s| s.columns.start <= cut[0])?;
            Some(state.level?.height(LOW, HEIGHT - FREE))
        };
        let (old, new) = (height_of(both[0]), height_of(both[1]));
        // Also the lowest state has a line, and no value has none.
        let whose = match (old, new) {
            (Some(_), Some(_)) => 0,
            (Some(_), None) => 1,
            (None, Some(_)) => 2,
            (None, None) => continue,
        };
        match lines[whose].last_mut() {
            Some(line) if line[1].0 >= from => line[1].0 = to,
            _ => lines[whose].push(vec![(from, bottom - 0.5), (to, bottom - 0.5)]),
        }
        let (old, new) = (old.unwrap_or(0.0), new.unwrap_or(0.0));
        let shared = old.min(new);
        for (out, [low, high]) in
            areas
                .iter_mut()
                .zip([[0.0, shared], [shared, old], [shared, new]])
        {
            if low < high {
                let (x, y) = (n(from), n(bottom - high));
                let _ = write!(out, "M{x} {y}H{}V{}H{x}Z", n(to), n(bottom - low));
            }
        }
    }
    for (class, lines) in ["grid", "gone-line", "fresh-line"].into_iter().zip(&lines) {
        if !lines.is_empty() {
            let _ = write!(body, r#"<path class="{class}" d="{}"/>"#, path(lines));
        }
    }
    for (class, d) in ["level", "level gone", "level fresh"]
        .into_iter()
        .zip(areas)
    {
        if !d.is_empty() {
            let _ = write!(body, r#"<path class="{class}" d="{d}"/>"#);
        }
    }
}

/// The boxes of a strip with the names that fit. Their lines have the color of what they are part of, like curves.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn boxes(
    body: &mut String,
    frame: &Frame,
    states: &[State],
    style: Style,
    apart: &[(f64, f64)],
    top: f64,
) {
    let x_of = |column: usize| frame.plot_x + column as f64 * frame.column_width;
    let bottom = top + HEIGHT;
    let mut sides = Vec::new();
    let mut runs: Vec<Range<usize>> = Vec::new();
    let with_names = || states.iter().filter(|state| state.level.is_none());
    for state in with_names() {
        let Range { start, end } = state.columns;
        let x = x_of(start);
        let is_apart = apart.iter().any(|(from, to)| *from <= x && x < *to);
        sides.push((x, state.is_shared && !is_apart));
        match runs.last_mut() {
            Some(run) if run.end == start => run.end = end,
            _ => runs.push(start..end),
        }
    }
    // Where another state follows, that one has the line.
    for run in &runs {
        let x = x_of(run.end);
        let is_apart = apart.iter().any(|(from, to)| *from < x && x <= *to);
        sides.push((x, !is_apart));
    }
    let edges: Vec<Vec<(f64, f64)>> = (runs.iter())
        .flat_map(|run| [top, bottom].map(|y| vec![(x_of(run.start), y), (x_of(run.end), y)]))
        .collect();
    let (differs, same) = split(&edges, apart);
    let line = |x: f64| vec![(x, top), (x, bottom)];
    let of = |shared: bool| {
        let sides = sides
            .iter()
            .filter(move |(_, is_shared)| *is_shared == shared);
        sides.map(|(x, _)| line(*x))
    };
    let (is_shared, is_own): (Vec<_>, Vec<_>) = (of(true).collect(), of(false).collect());
    let own = match style {
        Style::Old | Style::Gone => "gone-line",
        Style::New | Style::Fresh => "fresh-line",
        Style::Only => "new",
    };
    for (class, lines) in [
        ("new", [same, is_shared].concat()),
        (own, [differs, is_own].concat()),
    ] {
        if !lines.is_empty() {
            let _ = write!(body, r#"<path class="{class}" d="{}"/>"#, path(&lines));
        }
    }
    for state in with_names().filter(|state| fits(state, frame.column_width)) {
        let Range { start, end } = state.columns;
        let x = f64::midpoint(x_of(start), x_of(end)) - width(&state.name) / 2.0;
        text(
            body,
            x,
            bottom - HEIGHT / 2.0 + 4.0,
            class_of(state, style),
            &state.name,
        );
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use crate::render::states::tests::{levels, machine, record};

    use crate::render::{
        TermOptions, document, document_diff, interactive, terminal, terminal_diff,
    };
    use crate::{Plot, Recorder, Recording, Timebase, View, diff};

    fn diff_svg(old: &Recording, new: &Recording) -> String {
        diff_with(old, new, &View::default())
    }

    fn diff_with(old: &Recording, new: &Recording, view: &View) -> String {
        document_diff(old, new, &diff(old, new), view).text
    }

    /// Texts with their classes and whether they are in the middle of a strip or outside, by their y.
    fn texts<'a>(svg: &'a str, name: &str) -> Vec<(&'a str, f64)> {
        let end = format!(">{name}</text>");
        svg.split("<text")
            .filter_map(|text| Some(text.split_at(text.find(&end)?).0))
            .map(|text| {
                let class = text
                    .split_once("class=\"")
                    .map_or("", |(_, rest)| rest.split_once('"').unwrap().0);
                let y = text.split_once(" y=\"").unwrap().1;
                (class, y.split_once('"').unwrap().0.parse().unwrap())
            })
            .collect()
    }

    #[test]
    fn a_strip_for_each_recording() {
        let svg = diff_svg(&machine(8), &machine(11));
        // What is the same is named in both strips, or once below.
        let [accepted, new] = texts(&svg, "Idle")[..] else {
            panic!("{svg}")
        };
        assert_eq!((accepted.0, new.0), ("", ""));
        assert!(accepted.1 < new.1);
        let [holding] = texts(&svg, "Holding")[..] else {
            panic!("{svg}")
        };
        assert!(holding.0.is_empty() && holding.1 > new.1, "{holding:?}");
        // What isn't is outside on its own side.
        let [gone, fresh] = texts(&svg, "Unholding")[..] else {
            panic!("{svg}")
        };
        assert_eq!((gone.0, fresh.0), ("gone", "fresh"));
        assert!(gone.1 < accepted.1 && fresh.1 > new.1);
        // Two stretches differ, each with a background in both strips, and the legend has both. It doesn't repeat the names.
        assert_eq!(svg.matches("<rect class=\"differs gone\"").count(), 2 + 1);
        assert!(!svg.contains(">unchanged<"));
        assert_eq!(svg.matches("<rect class=\"differs\"").count(), 2 + 1);
        assert_eq!(svg.matches("text-anchor=\"end\">accepted<").count(), 1);

        let svg = document(&machine(8), &View::default()).text;
        assert_eq!(texts(&svg, "Execute").len(), 2);
        assert!(!svg.contains("text-anchor=\"end\""), "no y-axis: {svg}");
    }

    #[test]
    fn there_is_no_box_without_a_value() {
        let lines = |svg: &str| -> Vec<String> {
            let (_, d) = svg.split_once("<path class=\"new\" d=\"").unwrap();
            let d = d.split_once('"').unwrap().0;
            d.split('M').skip(1).map(str::to_owned).collect()
        };
        let whole = document(&record(&[("a", 5), ("b", 5)]), &View::default()).text;
        // The top and the bottom, and three sides.
        assert_eq!(lines(&whole).len(), 2 + 3, "{whole}");
        let gap = document(&record(&[("a", 5), ("?", 2), ("b", 3)]), &View::default()).text;
        assert_eq!(lines(&gap).len(), 4 + 4, "{gap}");
    }

    #[test]
    fn a_signal_of_one_recording_has_one_color() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("on");
        rec.tick(9);
        let without = rec.finish();
        let svg = diff_svg(&machine(8), &without);
        assert!(
            !texts(&svg, "Execute")
                .iter()
                .any(|(class, _)| *class != "gone")
        );
        assert!(svg.contains("<path class=\"gone-line\"") && svg.contains(">removed<"));
        let svg = diff_svg(&without, &machine(8));
        assert!(
            !texts(&svg, "Holding")
                .iter()
                .any(|(class, _)| *class != "fresh")
        );
    }

    /// A row of short steps between two long ones.
    fn steps(short: u64) -> Recording {
        let names: Vec<String> = (1..=20).map(|i| format!("step_{i}")).collect();
        let mut states = vec![("Idle", 100)];
        states.extend(names.iter().map(|name| (name.as_str(), short)));
        states.push(("Done", 300 - 20 * short));
        with_clock(&record(&states))
    }

    /// Something changes all the time, so that no time is folded.
    fn with_clock(w: &Recording) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let text = rec.text("state");
        let clock = rec.bool("clock");
        let id = w.lookup("state").unwrap();
        for tick in 0..w.end().0 {
            rec.tick(tick);
            rec.set(
                text,
                &w.decl(id).format_value(w.value_at(id, crate::Tick(tick))),
            );
            rec.set(clock, tick % 2 == 0);
        }
        rec.finish()
    }

    #[test]
    fn many_short_states_have_a_close_up() {
        let svg = document(&steps(5), &View::default()).text;
        for i in 1..=20 {
            assert_eq!(
                texts(&svg, &format!("step_{i}")).len(),
                1,
                "step_{i}: {svg}"
            );
        }
        let (_, close_up) = svg.split_once("<g transform").unwrap();
        assert!(close_up.contains(">\"step_1\"<") || close_up.contains(">step_1<"));
        assert!(!close_up.contains(">Idle<"));
        // The letter above the bracket, and at the close-up.
        assert_eq!(texts(&svg, "A").len(), 2);

        // The accepted and the new one are in the same.
        let svg = diff_svg(&steps(5), &steps(4));
        assert!(
            texts(&svg, "step_20")
                .iter()
                .any(|(class, _)| *class == "gone")
        );
        assert!(
            texts(&svg, "step_20")
                .iter()
                .any(|(class, _)| *class == "fresh")
        );
    }

    #[test]
    fn far_too_many_states_are_a_curve() {
        let mut rec = Recorder::new(Timebase::ticks());
        let labels = ["one", "two", "three"];
        let state = rec.enumeration("state", labels);
        for (t, label) in (0..5000).zip(labels.iter().cycle()) {
            rec.tick(t);
            rec.set(state, label);
        }
        let svg = document(&rec.finish(), &View::default()).text;
        assert!(svg.contains("text-anchor=\"end\">three<") && texts(&svg, "A").is_empty());
    }

    #[test]
    fn rulers_point_at_the_strips() {
        let ruler = Plot::all().ruler(
            "on hold",
            crate::Edge::becomes("state", "Held"),
            crate::Edge::change("state"),
        );
        let (old, new, view) = (machine(8), machine(11), View::of(ruler));
        let svg = document_diff(&old, &new, &diff(&old, &new), &view).text;
        let dots: Vec<&str> = svg.split("<circle class=\"dot ").skip(1).collect();
        let y = |dot: &&str| {
            dot.split_once("cy=\"")
                .unwrap()
                .1
                .split_once('"')
                .unwrap()
                .0
                .to_owned()
        };
        assert_eq!(dots.len(), 4);
        assert!(
            y(&dots[0]) == y(&dots[1]) && y(&dots[2]) == y(&dots[3]) && y(&dots[0]) != y(&dots[2])
        );
    }

    #[test]
    fn long_texts_are_numbered() {
        let long = "a text that is much too long to stand next to a box";
        let mut rec = Recorder::new(Timebase::ticks());
        let text = rec.text("text");
        rec.set(text, long);
        rec.tick(9);
        rec.set(text, "short");
        let w = rec.finish();
        let svg = document(&w, &View::default()).text;
        assert!(
            svg.contains(">#0<") && svg.contains(&format!("#0 &quot;{long}&quot;")),
            "{svg}"
        );
        let json: serde_json::Value =
            serde_json::from_str(&interactive(None, &w, &View::default())).unwrap();
        let track = &json["tracks"][0];
        assert_eq!(track["both"]["names"], serde_json::json!(["#0", "#1"]));
        assert_eq!(track["axes"][0]["states"], true);
    }

    proptest! {
        /// Whatever the lengths, every state has its name in all pictures.
        #[test]
        fn every_state_has_a_name(
            (a, b) in (
                proptest::collection::vec((0_usize..6, 1_u64..40), 1..12),
                proptest::collection::vec((0_usize..6, 1_u64..40), 1..12),
            ),
        ) {
            const NAMES: [&str; 6] = ["A1", "Bus", "Coast", "Descend", "Emergency", "FlyingShears"];
            let of = |states: &[(usize, u64)]| {
                record(&states.iter().map(|(i, ticks)| (NAMES[*i], *ticks)).collect::<Vec<_>>())
            };
            let (old, new) = (of(&a), of(&b));
            let (view, opts) = (View::default(), TermOptions::default().width(100));
            let named = |text: &str, states: &[(usize, u64)]| {
                states.iter().all(|(i, _)| text.contains(NAMES[*i]))
            };
            prop_assert!(named(&document(&old, &view).text, &a));
            prop_assert!(named(&terminal(&old, &view, &opts), &a));
            let d = diff(&old, &new);
            if !d.signals.is_empty() {
                let svg = document_diff(&old, &new, &d, &view).text;
                prop_assert!(named(&svg, &a) && named(&svg, &b), "{}", svg);
                let text = terminal_diff(&old, &new, &d, &view, &opts);
                prop_assert!(named(&text, &a) && named(&text, &b), "{}", text);
            }
        }
    }

    /// Heights are in the legend, as their names aren't in the picture. Boxes with names aren't.
    #[test]
    fn only_heights_are_in_the_legend() {
        let task = |ready: u64| record(&[("waits", 9), ("ready", ready), ("runs", 30 - ready)]);
        let svg = document(&task(9), &levels()).text;
        for name in ["waits", "ready", "runs"] {
            assert_eq!(texts(&svg, name).len(), 1, "{svg}");
        }
        // One in the legend, one in the plot; a state without a height has none.
        assert_eq!(svg.matches("class=\"level").count(), 2 + 1, "{svg}");
        let svg = document(&task(0), &levels()).text;
        assert!(texts(&svg, "ready").is_empty(), "{svg}");
        let svg = document(&task(9), &View::default()).text;
        assert!(!svg.contains("class=\"muted\">runs"), "{svg}");
        let svg = diff_with(&task(9), &task(12), &levels());
        // It runs later, and is never higher than before.
        for (class, count) in [("level gone", 2), ("level fresh", 1)] {
            let found = svg.matches(&format!("class=\"{class}\"")).count();
            assert_eq!(found, count, "{class}: {svg}");
        }
        assert_eq!(texts(&svg, "fails").len(), 1);
    }

    /// What both have is there once. No value isn't the same as the lowest state.
    #[test]
    fn heights_of_both_are_in_one_strip() {
        let old = record(&[("waits", 10), ("ready", 10), ("runs", 10)]);
        let new = record(&[("?", 10), ("runs", 10), ("runs", 10)]);
        let svg = diff_with(&old, &new, &levels());
        // The legend comes first.
        let (_, plot) = svg.split_once(">fails<").unwrap();
        let drawn = |class: &str| {
            let (_, rest) = plot.split_once(&format!("class=\"{class}\" d=\""))?;
            Some(rest.split_once('"')?.0)
        };
        assert_eq!(drawn("level").unwrap().matches('M').count(), 2, "{svg}");
        // The new one has no line where it has no value, and is only higher in the middle.
        assert_eq!(drawn("gone-line").unwrap().matches('M').count(), 1);
        assert_eq!(drawn("level fresh").unwrap().matches('M').count(), 1);
        assert_eq!((drawn("fresh-line"), drawn("level gone")), (None, None));
        // A state without a height needs a strip for its name.
        let old = record(&[("waits", 20), ("fault", 10)]);
        let svg = diff_with(&old, &new, &levels());
        assert!(svg.contains("class=\"differs gone\""), "{svg}");
    }

    /// A bool is a curve, or has two heights. Which one is the lower one is up to the view.
    #[test]
    fn bools_with_heights() {
        let run = |on: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let pump = rec.bool("pump");
            for t in 0..30 {
                rec.tick(t);
                rec.set(pump, (5..on).contains(&t));
            }
            rec.finish()
        };
        let with = |states| View::of(Plot::all().levels("pump", states));
        let areas = |svg: &str, class: &str| svg.matches(&format!("class=\"{class}\"")).count();
        let (old, new) = (run(15), run(18));
        let svg = document(&old, &View::default()).text;
        assert_eq!(areas(&svg, "level"), 0);
        // One in the legend, and one for all stretches.
        let svg = document(&old, &with(["0", "1"])).text;
        assert_eq!(areas(&svg, "level"), 2, "{svg}");
        assert_ne!(svg, document(&old, &with(["1", "0"])).text);
        let svg = diff_with(&old, &new, &with(["0", "1"]));
        assert_eq!(
            [areas(&svg, "level gone"), areas(&svg, "level fresh")],
            [1, 2]
        );
        let svg = diff_with(&old, &new, &with(["1", "0"]));
        assert_eq!(
            [areas(&svg, "level gone"), areas(&svg, "level fresh")],
            [2, 1]
        );
        let options = TermOptions::default().width(50);
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &with(["0", "1"]), &options);
        let lines: Vec<&str> = text.lines().take(4).collect();
        assert_eq!(
            lines,
            [
                "█ 1    0",
                "pump accepted       ██████████",
                "     new            █████████████",
                "                              ━━━",
            ]
        );
        let page = interactive(Some(&old), &new, &with(["0", "1"]));
        assert!(page.contains(r#""heights":["0","1"]"#), "{page}");
        assert!(page.contains(r#""heights":[0,1,0]"#), "{page}");
    }
}
