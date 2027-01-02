//! One signal over another, see [`XyPlot`](crate::XyPlot).
//!
//! A path doesn't say when something happened. So it can look the same although the test fails, and then the signals need curves
//! over time as well: see [`Path::tells`].

mod marks;
mod svg;

use std::ops::Range;

pub(super) use marks::{Mark, Part};
pub(super) use svg::{Around, CSS};

use super::markers::Tone;
use super::plot::{Shown, Side, Track, YAxis};
use crate::recording::{Reader, Recording};
use crate::representation::XyBlock;
use crate::time::{Tick, merged};

pub(super) type Point = (f64, f64);

/// The largest plot, in pixels.
const WIDTH: f64 = 480.0;
const HEIGHT: f64 = 320.0;
/// With the same unit, both axes have the same scale, unless one of them is so many times longer.
const LONGEST: f64 = 6.0;
/// So far are two paths apart if one can see it.
const VISIBLE: f64 = 4.0;
/// A tolerance goes so far beyond the plot.
const AROUND: f64 = 5.0;
/// A path tells a difference if it shows at least this part of it.
const PART: f64 = 0.5;
/// For how many ticks at most the distance to the other path is calculated.
const SAMPLES: usize = 1_000;

/// How exact an image is.
#[derive(Debug, Clone, Copy)]
pub(super) struct Detail {
    /// Points this close to a straight line, in pixels, aren't needed.
    thin: f64,
    /// Whether numbers have more than one decimal.
    is_exact: bool,
}

impl Detail {
    pub(super) const IMAGE: Self = Self {
        thin: 0.3,
        is_exact: false,
    };
    /// A page can zoom.
    const PAGE: Self = Self {
        thin: 0.02,
        is_exact: true,
    };
}

/// A part of a path, in pixels from the top left corner of the plot.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub(super) tone: Tone,
    /// The position of the reference that it is.
    pub(super) reference: Option<usize>,
    pub(super) points: Vec<Point>,
}

/// Where both are at the same ticks.
struct Course {
    ticks: Vec<Tick>,
    old: Vec<Option<Point>>,
    new: Vec<Option<Point>>,
    /// Where the accepted one has its own color, and where the test fails.
    is_apart: Vec<bool>,
    fails: Vec<Range<usize>>,
}

/// One plot.
pub(super) struct Path<'a> {
    x: Track<'a>,
    /// With its references.
    y: Track<'a>,
    axes: [YAxis; 2],
    pub(super) size: [f64; 2],
    /// Whether both axes have the same scale.
    pub(super) is_round: bool,
    main: Course,
    references: Vec<Course>,
    /// As exact as in an image.
    pub(super) lines: Vec<Line>,
    /// How far the two paths are apart where the test fails, in the place where they are closest. Infinite if it doesn't fail.
    apart: f64,
    /// Whether the path shows all differences of its signals.
    pub(super) tells: bool,
}

impl<'a> Path<'a> {
    /// `track_of`: what is known of a signal. `None` if the new recording doesn't have such numbers.
    pub(super) fn new(
        block: &XyBlock,
        old: Option<&'a Recording>,
        new: &'a Recording,
        view: &Shown,
        track_of: impl Fn(&str) -> Option<Track<'a>>,
    ) -> Option<Self> {
        let (x, mut y) = (track_of(&block.x)?, track_of(&block.y)?);
        y.references = (block.references.iter())
            .filter_map(|signal| track_of(signal))
            .collect();
        let axes = [
            x.axis_of_path(block.ranges[0])?,
            y.axis_of_path(block.ranges[1])?,
        ];
        let has_same_unit = match (x.all_sides().last(), y.all_sides().last()) {
            (Some(x), Some(y)) => x.decl().unit.is_some() && x.decl().unit == y.decl().unit,
            _ => false,
        };
        let (size, is_round) = size_of(&axes, has_same_unit);
        let course = |track: &Track<'a>| {
            let sides = |path: &str| {
                let old = old.and_then(|old| Side::find(old, path, view));
                (old, Side::find(new, path, view))
            };
            let both = [sides(&x.path), sides(&track.path)];
            Course::new([&x, track], both, &axes, size)
        };
        let main = course(&y);
        let references: Vec<Course> = y.references.iter().map(course).collect();
        // If only one recording has a signal, there is nothing to compare.
        let is_in_both = |track: &Track| track.changed.is_some() || track.is_same();
        let mut tells = is_in_both(&x) && y.signals().all(is_in_both);
        let mut apart = f64::INFINITY;
        for course in references.iter().chain([&main]) {
            let (distance, is_told) = course.distance();
            apart = apart.min(distance);
            tells &= is_told;
        }
        let mut path = Self {
            x,
            y,
            axes,
            size,
            is_round,
            main,
            references,
            lines: Vec::new(),
            apart,
            tells,
        };
        path.lines = path.lines(Detail::IMAGE.thin);
        Some(path)
    }

    /// All lines, from back to front.
    fn lines(&self, thin: f64) -> Vec<Line> {
        let references = self.references.iter().enumerate();
        let mut lines: Vec<Line> = references
            .flat_map(|(i, course)| course.lines(Some(i), thin))
            .collect();
        lines.extend(self.main.lines(None, thin));
        lines
    }

    /// Between both paths, where the test fails and one sees it.
    fn areas(&self, thin: f64) -> Vec<Vec<Point>> {
        if self.tells {
            self.main.areas(thin)
        } else {
            Vec::new()
        }
    }

    /// What the tolerances allow, as convex pieces.
    fn allowed(&self, thin: f64) -> Vec<Vec<Point>> {
        allowed(&self.main, [&self.x, &self.y], &self.axes, self.size, thin)
    }

    /// The signals in it.
    pub(super) fn signals(&self) -> impl Iterator<Item = &str> {
        let y = self.y.signals().map(|track| track.path.as_str());
        y.chain([self.x.path.as_str()])
    }

    /// Whether one sees the differences if `least` pixels are visible.
    pub(super) fn is_clear(&self, least: f64) -> bool {
        self.tells && self.apart >= least
    }

    pub(super) fn has_failures(&self) -> bool {
        self.tells && !self.main.fails.is_empty()
    }

    pub(super) fn has_tolerance(&self) -> bool {
        self.x.band().is_some() || self.y.band().is_some()
    }

    /// `x` and `y` with their units.
    pub(super) fn names(&self) -> [&str; 2] {
        [&self.x.label, &self.y.label]
    }

    /// The labels of an axis in the order in which they are placed, with their distance from the left or from the top.
    pub(super) fn labels(&self, axis: usize) -> Vec<(f64, String)> {
        let labels = self.axes[axis].ticks_by_priority().into_iter();
        labels
            .map(|(position, label)| {
                let fraction = self.axes[axis].fraction(position);
                let fraction = if axis == 0 { fraction } else { 1.0 - fraction };
                (fraction * self.size[axis], label)
            })
            .collect()
    }

    /// Where the accepted or the new one is at `tick`.
    fn at(&self, tick: Tick, is_old: bool) -> Option<Point> {
        let i = self.main.ticks.partition_point(|t| *t <= tick);
        let points = if is_old {
            &self.main.old
        } else {
            &self.main.new
        };
        // There are none if its signals never have a value.
        *points.get(i.checked_sub(1)?)?
    }

    /// Where the new one starts, or if there is none, the accepted one.
    fn start(&self) -> Option<Point> {
        let all = self.main.new.iter().chain(&self.main.old);
        all.flatten().next().copied()
    }

    /// The signals along both axes, with the lowest and the highest number there.
    pub(super) fn along(&self) -> [(&Track<'a>, [f64; 2]); 2] {
        let ends = |axis: &YAxis| [axis.low, axis.high].map(|end| end + axis.origin());
        [
            (&self.x, ends(&self.axes[0])),
            (&self.y, ends(&self.axes[1])),
        ]
    }
}

/// And whether both axes have the same scale.
fn size_of([x, y]: &[YAxis; 2], has_same_unit: bool) -> ([f64; 2], bool) {
    let (width, height) = (x.high - x.low, y.high - y.low);
    let ratio = width / height;
    let can_be_round = has_same_unit && (1.0 / LONGEST..=LONGEST).contains(&ratio);
    if !can_be_round {
        return ([WIDTH, HEIGHT], false);
    }
    let scale = (WIDTH / width).min(HEIGHT / height);
    ([width * scale, height * scale], true)
}

impl Course {
    fn new(
        [x, y]: [&Track; 2],
        [xs, ys]: [(Option<Side>, Option<Side>); 2],
        axes: &[YAxis; 2],
        size: [f64; 2],
    ) -> Self {
        let fails = union([x.own_fails(), y.own_fails()].concat());
        let apart = union([x.apart(), y.apart()].concat());
        let sides = [xs.0, xs.1, ys.0, ys.1];
        let mut lists: Vec<Vec<Tick>> = sides.iter().flatten().map(Side::ticks).collect();
        let edges = fails
            .iter()
            .chain(&apart)
            .flat_map(|span| [span.start, span.end]);
        let mut edges: Vec<Tick> = edges.collect();
        edges.sort_unstable();
        lists.push(edges);
        let end = sides.iter().flatten().map(|side| side.w.end()).max();
        let ticks: Vec<Tick> = (merged(lists).into_iter())
            .filter(|tick| end.is_some_and(|end| *tick < end))
            .collect();
        let points = |x: Option<Side>, y: Option<Side>| -> Vec<Option<Point>> {
            let (Some(x), Some(y)) = (x, y) else {
                return vec![None; ticks.len()];
            };
            let readers = [x, y].map(|side| Reader::new(side.w.trace(side.id)));
            let at = |tick: &Tick| {
                let of = |i: usize, side: Side| {
                    let value = (*tick < side.w.end()).then(|| readers[i].value_at(*tick))?;
                    Some(axes[i].fraction(axes[i].position(side.decl(), value)?))
                };
                Some((of(0, x)? * size[0], (1.0 - of(1, y)?) * size[1]))
            };
            ticks.iter().map(at).collect()
        };
        let (old, new) = (points(xs.0, ys.0), points(xs.1, ys.1));
        let is_diff = xs.0.is_some() || ys.0.is_some() || !x.is_same() || !y.is_same();
        let mut spans = apart.iter().peekable();
        let is_apart = (ticks.iter().zip(old.iter().zip(&new)))
            .map(|(tick, (old, new))| {
                while spans.next_if(|span| span.end <= *tick).is_some() {}
                let is_in = spans.peek().is_some_and(|span| span.contains(tick));
                is_diff && (is_in || old.is_some() != new.is_some())
            })
            .collect();
        let place = |tick: Tick| ticks.partition_point(|t| *t < tick);
        let fails = fails.iter().map(|span| place(span.start)..place(span.end));
        let fails = fails.filter(|span| !span.is_empty()).collect();
        Self {
            ticks,
            old,
            new,
            is_apart,
            fails,
        }
    }

    /// How far the two paths are apart where it's the least, of all places where the test fails. And whether this is most of
    /// how far they are apart at the same time: otherwise, one of them is only later.
    fn distance(&self) -> (f64, bool) {
        let paths = [&self.old, &self.new].map(|points| pieces(points, Detail::IMAGE.thin));
        let to = |path: &[Vec<Point>], point: Point| {
            let ends = path.iter().flat_map(|line| line.windows(2));
            ends.fold(f64::INFINITY, |least, ends| {
                let (a, b) = (ends[0], ends[1]);
                // Most are far away.
                let is_far = |p: f64, a: f64, b: f64| p < a.min(b) - least || p > a.max(b) + least;
                if is_far(point.0, a.0, b.0) || is_far(point.1, a.1, b.1) {
                    return least;
                }
                least.min(to_line(point, a, b))
            })
        };
        let (mut least, mut tells) = (f64::INFINITY, true);
        let count = (SAMPLES / self.fails.len().max(1)).clamp(4, 40);
        for span in &self.fails {
            let both = span.clone().map(|i| self.old[i].zip(self.new[i]));
            let Some(both) = both.collect::<Option<Vec<(Point, Point)>>>() else {
                // Something isn't there at all.
                return (0.0, false);
            };
            let farthest = (0..both.len())
                .max_by(|a, b| {
                    let far = |i: usize| distance(both[i].0, both[i].1);
                    far(*a).total_cmp(&far(*b))
                })
                .unwrap_or(0);
            let samples = (0..both.len()).step_by(both.len().div_ceil(count));
            let off = samples.chain([farthest]).map(|i| {
                let (old, new) = both[i];
                to(&paths[0], new).max(to(&paths[1], old))
            });
            let off = off.fold(0.0, f64::max);
            least = least.min(off);
            tells &= off >= VISIBLE && off >= PART * distance(both[farthest].0, both[farthest].1);
        }
        (least, tells)
    }

    /// What is drawn, from back to front.
    fn lines(&self, reference: Option<usize>, thin: f64) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut add =
            |points: &[Option<Point>], is_wanted: bool, tone: Tone| {
                // A line to or from a point that is apart has its color as well.
                let mut apart: Vec<bool> = (self.is_apart.windows(2))
                    .map(|ends| ends[0] || ends[1])
                    .collect();
                if let [only] = self.is_apart[..] {
                    apart.push(only);
                }
                let mut start = 0;
                for run in apart.chunk_by(|a, b| a == b) {
                    let end = (start + run.len()).min(points.len() - 1);
                    if run[0] == is_wanted {
                        lines.extend(pieces(&points[start..=end], thin).into_iter().map(
                            |points| Line {
                                tone,
                                reference,
                                points,
                            },
                        ));
                    }
                    start = end;
                }
            };
        add(&self.new, false, Tone::Same);
        add(&self.new, true, Tone::Fresh);
        // If both are in the same place, one sees the new one between the dashes.
        add(&self.old, true, Tone::Gone);
        lines
    }

    /// Between both paths where the test fails.
    fn areas(&self, thin: f64) -> Vec<Vec<Point>> {
        let area = |span: &Range<usize>| {
            let span = span.start.saturating_sub(1)..(span.end + 1).min(self.ticks.len());
            let side = |points: &[Option<Point>]| -> Vec<Point> {
                let points: Vec<Point> = points[span.clone()].iter().flatten().copied().collect();
                simplified(&points, thin)
                    .into_iter()
                    .map(|i| points[i])
                    .collect()
            };
            let (mut all, new) = (side(&self.old), side(&self.new));
            all.extend(new.into_iter().rev());
            all
        };
        self.fails.iter().map(area).collect()
    }
}

/// The lines of a path, without points that aren't needed. Each has at least two points, but they can be the same if nothing
/// moves.
fn pieces(points: &[Option<Point>], thin: f64) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    for run in points.chunk_by(|a, b| a.is_some() == b.is_some()) {
        let line: Vec<Point> = run.iter().flatten().copied().collect();
        let line: Vec<Point> = simplified(&line, thin)
            .into_iter()
            .map(|i| line[i])
            .collect();
        match line[..] {
            [] => {}
            [only] => out.push(vec![only, only]),
            _ => out.push(line),
        }
    }
    out
}

/// The positions of the points that a line needs so that it looks the same.
fn simplified(points: &[Point], thin: f64) -> Vec<usize> {
    /// So that it doesn't take longer for a long straight line.
    const MOST: usize = 64;
    let Some(end) = points.len().checked_sub(1) else {
        return Vec::new();
    };
    // Most points of a long recording are in the same place as the one before.
    let mut near = vec![0];
    for i in 1..end {
        if distance(points[near[near.len() - 1]], points[i]) >= thin {
            near.push(i);
        }
    }
    if end > 0 {
        near.push(end);
    }
    let mut kept = vec![0];
    let mut last = 0;
    for i in 2..near.len() {
        let is_near =
            |k: usize| to_line(points[near[k]], points[near[last]], points[near[i]]) < thin;
        if i - last > MOST || !(last + 1..i).all(is_near) {
            last = i - 1;
            kept.push(near[last]);
        }
    }
    if end > 0 {
        kept.push(end);
    }
    kept
}

/// What the tolerances allow around the accepted path: a box around each point, and what is between two boxes.
fn allowed(
    course: &Course,
    tracks: [&Track; 2],
    axes: &[YAxis; 2],
    size: [f64; 2],
    thin: f64,
) -> Vec<Vec<Point>> {
    let bands = tracks.map(Track::band);
    if bands.iter().all(Option::is_none) {
        return Vec::new();
    }
    let corners = |i: usize| -> Option<[Point; 4]> {
        let (x, y) = course.old[i]?;
        let ends = |axis: usize, at: f64| {
            let band = bands[axis].as_ref();
            let ends = band.and_then(|band| axes[axis].tolerated(band, course.ticks[i]));
            ends.map_or([at, at], |(low, high)| {
                let of = |position| {
                    let fraction = axes[axis].fraction(position);
                    let at = size[axis] * if axis == 0 { fraction } else { 1.0 - fraction };
                    // The axis has no room for the tolerance.
                    at.clamp(-AROUND, size[axis] + AROUND)
                };
                [of(low), of(high)]
            })
        };
        let ([left, right], [bottom, top]) = (ends(0, x), ends(1, y));
        Some([(left, top), (right, top), (right, bottom), (left, bottom)])
    };
    let mut out = Vec::new();
    let mut start = 0;
    for run in course.old.chunk_by(|a, b| a.is_some() == b.is_some()) {
        let line: Vec<Point> = run.iter().flatten().copied().collect();
        let kept: Vec<usize> = simplified(&line, thin)
            .into_iter()
            .map(|i| start + i)
            .collect();
        let boxes: Vec<[Point; 4]> = (kept.into_iter().take(line.len()))
            .filter_map(corners)
            .collect();
        match boxes.as_slice() {
            [only] => out.push(hull(only.to_vec())),
            _ => out.extend(boxes.windows(2).map(|ends| hull(ends.concat()))),
        }
        start += run.len();
    }
    out
}

/// The corners of the smallest convex area around these points, always the same way around.
fn hull(mut points: Vec<Point>) -> Vec<Point> {
    points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    points.dedup();
    let turns =
        |a: Point, b: Point, c: Point| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0) > 0.0;
    let half = |points: &mut dyn Iterator<Item = Point>| {
        let mut half: Vec<Point> = Vec::new();
        for point in points {
            while let [.., a, b] = half[..]
                && !turns(a, b, point)
            {
                half.pop();
            }
            half.push(point);
        }
        half.pop();
        half
    };
    let mut out = half(&mut points.iter().copied());
    out.extend(half(&mut points.iter().rev().copied()));
    out
}

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// How far a point is from the line between two others.
fn to_line(point: Point, a: Point, b: Point) -> f64 {
    let (x, y) = (b.0 - a.0, b.1 - a.1);
    let length = x * x + y * y;
    if length <= 0.0 {
        return distance(point, a);
    }
    let part = ((point.0 - a.0) * x + (point.1 - a.1) * y) / length;
    let part = part.clamp(0.0, 1.0);
    distance(point, (a.0 + part * x, a.1 + part * y))
}

/// All of these, in order and joined.
fn union(mut spans: Vec<Range<Tick>>) -> Vec<Range<Tick>> {
    spans.sort_by_key(|span| span.start);
    let mut out: Vec<Range<Tick>> = Vec::new();
    for span in spans {
        match out.last_mut() {
            Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
            _ => out.push(span),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::render::{
        TermOptions, document, document_diff, interactive, terminal, terminal_diff,
    };
    use crate::representation::{Cut, Output, Representation, Row, Section};
    use crate::{Edge, Plot, Recorder, Timebase, View, XyPlot, diff};

    /// A path, one point per ms. Both signals may be off by 0.5 mm.
    fn record(points: impl IntoIterator<Item = (f64, f64)>) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let (x, y) = (rec.real("x", 2), rec.real("y", 2));
        for signal in [x, y] {
            rec.unit(signal, "mm");
            rec.tolerance(signal, 0.5);
        }
        for (t, point) in (0..).zip(points) {
            rec.tick(t);
            rec.set(x, point.0);
            rec.set(y, point.1);
        }
        rec.finish()
    }

    /// Once around, and `way(part)` says how far it is then.
    fn ellipse([width, height]: [f64; 2], way: impl Fn(f64) -> f64) -> Recording {
        record((0..=360).map(|t| {
            let angle = TAU * way(f64::from(t) / 360.0);
            (width * angle.cos(), height * angle.sin())
        }))
    }

    fn view() -> View {
        View::of(XyPlot::of("x", "y"))
    }

    fn plain() -> TermOptions {
        TermOptions::default().width(80)
    }

    fn sizes(svg: &str) -> Vec<(f64, f64)> {
        let number = |text: &str, name: &str| -> f64 {
            let (_, rest) = text.split_once(&format!("{name}=\"")).unwrap();
            rest.split('"').next().unwrap().parse().unwrap()
        };
        let root = svg.split('>').next().unwrap();
        vec![(number(root, " width"), number(root, " height"))]
    }

    /// A motor gets faster and slower again, so the limit ends where it starts: at the edge, where there is little room.
    #[test]
    fn the_name_of_a_reference_is_not_on_its_line() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (speed, torque) = (rec.real("speed", 1), rec.real("torque", 1));
        let limit = rec.real("torque_limit", 1);
        for t in 0..=200_u32 {
            let now = 400.0 - 4.0 * (f64::from(t) - 100.0).abs();
            rec.tick(t.into());
            rec.set(speed, now);
            rec.set(torque, if t < 100 { 36.0 } else { 24.0 });
            rec.set(limit, 140.0 - now * 0.12);
        }
        let plot = XyPlot::of("speed", "torque")
            .reference("torque_limit")
            .range_x(-50.0, 450.0)
            .range_y(-20.0, 150.0);
        let svg = document(&rec.finish(), &View::of(plot)).text;
        let numbers = |text: &str| -> Vec<f64> {
            let parts = text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'));
            parts.filter_map(|part| part.parse().ok()).collect()
        };
        let (before, _) = svg.split_once(">torque_limit</text>").unwrap();
        let (_, at) = before.rsplit_once("translate(").unwrap();
        let (place, text) = at.split_once(')').unwrap();
        let (place, text) = (numbers(place), numbers(text));
        let (x, base) = (place[0] + text[0], place[1] + text[1]);
        let (_, line) = svg
            .split_once("<path class=\"path reference\" d=\"")
            .unwrap();
        let line = numbers(line.split('"').next().unwrap());
        for ends in line.as_chunks::<2>().0.windows(2) {
            for step in 0..=50 {
                let part = f64::from(step) / 50.0;
                let at = |k: usize| ends[0][k] + part * (ends[1][k] - ends[0][k]);
                let is_in =
                    (x..x + 12.0 * 7.2).contains(&at(0)) && (base - 9.0..base).contains(&at(1));
                assert!(!is_in, "{x} {base}: {} {}", at(0), at(1));
            }
        }
    }

    #[test]
    fn what_a_recording_shows() {
        let w = ellipse([40.0, 20.0], |part| part);
        let svg = document(&w, &view()).text;
        assert_eq!(svg.matches("class=\"path new\"").count(), 1, "{svg}");
        for text in [">x [mm]<", ">y [mm]<", ">start<", ">not shown: time<"] {
            assert!(svg.contains(text), "{text}");
        }
        assert!(!svg.contains("ms (1ms/cycle)"), "no axis of the time");
        // Few points are enough for a smooth curve.
        assert!(svg.len() < 6000, "{}", svg.len());
        insta::assert_snapshot!(terminal(&w, &view(), &plain()));
    }

    /// With the same unit, a circle is round. An axis that is much longer than the other one has all the room.
    #[test]
    fn scales() {
        let size = |w: &Recording| {
            let svg = document(w, &view()).text;
            let (_, d) = svg.split_once("class=\"path new\" d=\"M").unwrap();
            let d = d.split('"').next().unwrap();
            let points = d.split('L').map(|point| point.split_once(' ').unwrap());
            let (xs, ys): (Vec<f64>, Vec<f64>) = points
                .map(|(x, y)| (x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap()))
                .unzip();
            let extent = |all: &[f64]| {
                all.iter().copied().fold(f64::MIN, f64::max)
                    - all.iter().copied().fold(f64::MAX, f64::min)
            };
            (extent(&xs), extent(&ys))
        };
        let (width, height) = size(&ellipse([40.0, 40.0], |part| part));
        assert!((width - height).abs() < 1.0, "{width} {height}");
        let (width, height) = size(&ellipse([40.0, 1.0], |part| part));
        assert!(width > 200.0 && height > 200.0, "{width} {height}");
    }

    #[test]
    fn another_path() {
        let (old, new) = (
            ellipse([40.0, 20.0], |part| part),
            ellipse([40.0, 25.0], |part| part),
        );
        let d = diff(&old, &new);
        let svg = document_diff(&old, &new, &d, &view()).text;
        for class in [
            "path gone-line gone",
            "path fresh-line fresh",
            "differs",
            "tolerance",
        ] {
            assert!(
                svg.contains(&format!("class=\"{class}\"")),
                "{class}: {svg}"
            );
        }
        assert!(
            !svg.contains("ms (1ms/cycle)") && !svg.contains("y: differs"),
            "{svg}"
        );
        let text = terminal_diff(&old, &new, &d, &view(), &plain());
        assert!(text.contains("accepted") && text.contains("new "), "{text}");
        assert!(!text.contains("differs"), "{text}");
        let one = terminal_diff(&old, &new, &d, &view(), &plain().color(true));
        assert!(
            one.contains("\x1b[31m") && one.contains("\x1b[32m"),
            "{one}"
        );
        assert!(one.lines().count() < text.lines().count());
        // Hardly visible in the terminal, so there is a line.
        let new = ellipse([40.0, 20.7], |part| part);
        let text = terminal_diff(&old, &new, &diff(&old, &new), &view(), &plain());
        assert!(text.contains("y: differs"), "{text}");
    }

    /// The path is the same, but something happens later: only curves over time can show this.
    #[test]
    fn the_same_path_at_another_time() {
        let old = ellipse([40.0, 20.0], |part| part);
        let late = ellipse([40.0, 20.0], |part| part.powf(1.3));
        let d = diff(&old, &late);
        assert!(!d.is_empty());
        let svg = document_diff(&old, &late, &d, &view()).text;
        assert!(svg.contains("ms (1ms/cycle)"), "{svg}");
        assert!(
            !svg.contains("class=\"differs\" d="),
            "nothing between both paths"
        );
        let text = terminal_diff(&old, &late, &d, &view(), &plain());
        assert!(
            text.contains("ms (1ms/cycle)") && text.contains('━'),
            "{text}"
        );
        // Also if one sees another difference on the path.
        let both = ellipse([40.0, 21.5], |part| part.powf(1.3));
        let svg = document_diff(&old, &both, &diff(&old, &both), &view()).text;
        assert!(svg.contains("ms (1ms/cycle)"), "{svg}");
        // If only the path matters, a test can record over the way along it.
        let over = |w: &Recording| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
            rec.over("way").every(1.0);
            let (way, x, y) = (rec.real("way", 1), rec.real("x", 2), rec.real("y", 2));
            rec.tolerance(x, 0.5);
            rec.tolerance(y, 0.5);
            let [x_of, y_of] = ["x", "y"].map(|path| w.lookup(path).unwrap());
            let (mut at, mut last) = (0.0, None);
            for t in 0..w.end().0 {
                let [now_x, now_y] = [x_of, y_of].map(|id| {
                    let value = w.decl(id).format_value(w.value_at(id, Tick(t)));
                    value.parse::<f64>().unwrap()
                });
                at += last.map_or(0.0, |last| distance(last, (now_x, now_y)));
                last = Some((now_x, now_y));
                rec.tick(t);
                rec.set(way, at);
                rec.set(x, now_x);
                rec.set(y, now_y);
            }
            rec.finish()
        };
        assert_eq!(diff(&over(&old), &over(&late)).signals, []);
        let svg = document(&over(&old), &view()).text;
        assert!(svg.contains(">not shown: way<"), "{svg}");
    }

    #[test]
    fn references_and_log() {
        let motor = |limit: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (speed, torque) = (rec.real("speed", 0), rec.real("torque", 0));
            let most = rec.real("most", 0);
            for t in 0..100_u32 {
                rec.tick(t.into());
                rec.set(speed, f64::from(t) * 30.0);
                rec.set(torque, 50.0);
                rec.set(most, limit - f64::from(t) / 5.0);
                if t == 50 {
                    rec.log("field weakening");
                }
            }
            rec.finish()
        };
        let view = View::of(XyPlot::of("speed", "torque").reference("most"));
        let (old, new) = (motor(100.0), motor(80.0));
        let svg = document(&old, &view).text;
        assert!(
            svg.contains("class=\"path reference\"") && svg.contains(">most<"),
            "{svg}"
        );
        // Its number is on the path and below it.
        assert_eq!(svg.matches("class=\"number blue\"").count(), 2, "{svg}");
        assert!(!svg.contains("not shown: time, most"));
        let svg = document_diff(&old, &new, &diff(&old, &new), &view).text;
        assert_eq!(
            svg.matches("class=\"path fresh-line fresh\"").count(),
            1,
            "{svg}"
        );
        assert!(!svg.contains("most: differs"), "{svg}");
        let error = View::of(XyPlot::of("speed", "state"))
            .check(&old)
            .unwrap_err();
        assert_eq!(error, "there is no signal `state`");
    }

    /// A signal that only one recording has, or that isn't a number any more.
    #[test]
    fn without_a_signal() {
        let old = ellipse([40.0, 20.0], |part| part);
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let x = rec.real("x", 2);
        rec.unit(x, "mm");
        rec.set(x, 40.0);
        rec.tick(20);
        rec.set(x, 20.0);
        let only_x = rec.finish();
        for (old, new) in [(&old, &only_x), (&only_x, &old)] {
            let d = diff(old, new);
            let svg = document_diff(old, new, &d, &view()).text;
            assert!(svg.contains("removed") || svg.contains("added"), "{svg}");
            let text = terminal_diff(old, new, &d, &view(), &plain());
            assert!(text.contains("removed") || text.contains("added"), "{text}");
        }
    }

    /// With a range, the axes don't depend on the values, unless these are beyond it.
    #[test]
    fn ranges() {
        let w = ellipse([40.0, 20.0], |part| part);
        let labels = |plot: XyPlot| {
            let svg = document(&w, &View::of(plot)).text;
            let (_, rest) = svg.split_once("class=\"scale\"").unwrap();
            let (scale, _) = rest.split_once("</g>").unwrap();
            let texts = scale
                .split("</text>")
                .filter_map(|text| text.rsplit_once('>'));
            let mut numbers: Vec<&str> = (texts.map(|(_, text)| text))
                .filter(|text| text.parse::<f64>().is_ok())
                .collect();
            numbers.sort_by(|a, b| {
                let [a, b] = [a, b].map(|text| text.parse::<f64>().unwrap());
                a.total_cmp(&b)
            });
            [numbers[0].to_owned(), numbers[numbers.len() - 1].to_owned()]
        };
        let plot = || XyPlot::of("x", "y");
        assert_eq!(labels(plot()), ["-40.00", "40.00"]);
        assert_eq!(labels(plot().range_x(-100.0, 100.0)), ["-100.00", "100.00"]);
        assert_eq!(labels(plot().range_y(-30.0, 90.0)), ["-40.00", "90.00"]);
        // The values go down to -20.
        assert_eq!(labels(plot().range_y(-10.0, 90.0)), ["-50.00", "90.00"]);
        let error = View::of(plot().range_x(0.0, 0.001)).check(&w).unwrap_err();
        assert!(error.contains("is too small for `x`"), "{error}");
    }

    /// A path above the curves of a plot, with its references and its ranges.
    #[test]
    fn part_of_a_plot() {
        let w = ellipse([40.0, 20.0], |part| part);
        let plot = Plot::of(["y"]).xy("x", "y").range("y", 0.0, 90.0);
        let svg = document(&w, &View::of(plot)).text;
        assert!(
            svg.contains("class=\"scale\"") && svg.contains("ms (1ms/cycle)"),
            "{svg}"
        );
        assert!(
            svg.matches(">90.00<").count() == 2,
            "both have the range: {svg}"
        );
        assert!(!svg.contains("not shown"), "{svg}");
    }

    /// A path and a curve in one picture.
    #[test]
    fn next_to_curves() {
        #[derive(Debug)]
        struct Both;
        impl Representation for Both {
            fn output(&self) -> Output {
                Output::Drawing
            }

            fn sections(&self, _: &Recording) -> Vec<Cut> {
                Vec::new()
            }

            fn draw(&self, _: &Section, row: &mut Row) {
                row.curve("x");
                row.xy("x", "y");
                row.xy("y", "x");
            }
        }
        let w = ellipse([40.0, 20.0], |part| part);
        assert_eq!(View::of(Both).check(&w), Ok(()));
        let svg = document(&w, &View::of(Both)).text;
        assert_eq!(svg.matches(">start<").count(), 2, "{svg}");
        assert!(
            svg.contains("ms (1ms/cycle)") && !svg.contains("not shown"),
            "{svg}"
        );
        assert!(sizes(&svg)[0].1 > 800.0);
    }

    /// An axis that doesn't move at all is a point.
    #[test]
    fn a_path_without_a_way() {
        let (old, new) = (
            ellipse([40.0, 20.0], |part| part),
            record([(0.0, 0.0); 361]),
        );
        for (old, new) in [(&old, &new), (&new, &old)] {
            let svg = document_diff(old, new, &diff(old, new), &view()).text;
            assert!(svg.contains("<circle class=\"path "), "{svg}");
        }
        let svg = document(&new, &view()).text;
        assert!(svg.contains("<circle class=\"path new\""), "{svg}");
        assert!(terminal(&new, &view(), &plain()).contains('┤'));
    }

    /// Right, up, and back to the left, 1 mm per ms. The valve is open during these ticks.
    fn bead(open: &[[u32; 2]]) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let (x, y, valve) = (rec.real("x", 1), rec.real("y", 1), rec.bool("valve"));
        for signal in [x, y] {
            rec.unit(signal, "mm");
        }
        for t in 0..=260_u32 {
            let way = f64::from(t);
            rec.tick(t.into());
            rec.set(x, way.min(100.0).min(260.0 - way));
            rec.set(y, (way - 100.0).clamp(0.0, 60.0));
            rec.set(
                valve,
                open.iter().any(|[from, to]| (*from..*to).contains(&t)),
            );
        }
        rec.finish()
    }

    fn sealing() -> View {
        let plot = XyPlot::of("x", "y")
            .ruler("sealing", Edge::rise("valve"), Edge::fall("valve"))
            .marker("it opens", Edge::rise("valve"))
            .marker("it jams", Edge::above("x", 500.0));
        View::of(plot)
    }

    #[test]
    fn a_marker_and_a_ruler() {
        let w = bead(&[[20, 220]]);
        let svg = document(&w, &sealing()).text;
        let has = |part: &str| assert!(svg.contains(part), "{part}: {svg}");
        // Around both corners.
        has("class=\"stretch\" d=\"M");
        assert_eq!(svg.matches("class=\"ring\"").count(), 1, "{svg}");
        for text in [
            ">sealing<",
            ">200 ms<",
            ">it opens<",
            ">not found: it jams<",
        ] {
            has(text);
        }
        insta::assert_snapshot!(terminal(&w, &sealing(), &plain()));
        // With colors, the stretch is one without ends.
        let text = terminal(&w, &sealing(), &plain().color(true));
        assert!(text.contains("\x1b[33m"), "{text}");
        assert_eq!(text.matches('●').count(), 1, "{text}");
    }

    /// What both have in common is the same, also if one is earlier.
    #[test]
    fn a_ruler_in_a_difference() {
        let (old, new) = (bead(&[[20, 220]]), bead(&[[60, 220]]));
        let d = diff(&old, &new);
        let svg = document_diff(&old, &new, &d, &sealing()).text;
        for class in [
            "stretch",
            "stretch gone",
            "ring gone",
            "ring fresh",
            "gone struck",
        ] {
            assert_eq!(
                svg.matches(&format!("class=\"{class}\"")).count(),
                1,
                "{class}: {svg}"
            );
        }
        assert!(
            !svg.contains("stretch fresh") && !svg.contains("not found"),
            "{svg}"
        );
        let text = terminal_diff(&old, &new, &d, &sealing(), &plain().color(true));
        assert!(text.contains("\x1b[31m200\x1b[0m"), "{text}");
        assert!(text.contains("\x1b[32m160\x1b[0m"), "{text}");
        // Without colors, each has its own plot and its own time.
        let text = terminal_diff(&old, &new, &d, &sealing(), &plain());
        assert!(
            text.contains("sealing  200 ms") && text.contains("sealing  160 ms"),
            "{text}"
        );
        // Only in one of them.
        let none = bead(&[]);
        let svg = document_diff(&old, &none, &diff(&old, &none), &sealing()).text;
        assert!(
            svg.contains("class=\"gone struck\"") && svg.contains("ring gone"),
            "{svg}"
        );
        assert!(!svg.contains("class=\"stretch\""), "{svg}");
    }

    /// Times without room are in a line below, unless there are rows with them.
    #[test]
    fn many_measurements() {
        let open: Vec<[u32; 2]> = (0..25).map(|i| [i * 10 + 2, i * 10 + 7]).collect();
        let w = bead(&open);
        let listed = format!("sealing: {}and 5 more", "5 ms, ".repeat(20));
        let text = terminal(&w, &sealing(), &plain());
        assert!(text.contains(&listed), "{text}");
        let svg = document(&w, &sealing()).text;
        assert!(
            svg.contains(">sealing: 5 ms,") && svg.contains("and 5 more<"),
            "{svg}"
        );
        assert_eq!(svg.matches("class=\"ring\"").count(), 25);
        let new = bead(&open[1..]);
        let text = terminal_diff(&w, &new, &diff(&w, &new), &sealing(), &plain());
        assert!(!text.contains("sealing: 5 ms"), "{text}");
    }

    #[test]
    fn only_needed_points() {
        let straight: Vec<Point> = (0..500)
            .map(|i| (f64::from(i), f64::from(i) * 2.0))
            .collect();
        assert!(simplified(&straight, 0.3).len() < 12);
        assert_eq!(simplified(&[], 0.3), [] as [usize; 0]);
        assert_eq!(simplified(&[(1.0, 1.0)], 0.3), [0]);
        assert_eq!(
            simplified(&[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)], 0.3),
            [0, 1, 2]
        );
        // Back on the same way.
        assert_eq!(
            simplified(&[(0.0, 0.0), (9.0, 0.0), (0.0, 0.0)], 0.3),
            [0, 1, 2]
        );
    }

    proptest! {
        /// A difference is on the path, or there are curves over time. And nothing panics.
        #[test]
        fn no_difference_is_hidden(
            old in prop::collection::vec((-9..9_i32, -9..9_i32), 1..30),
            changes in prop::collection::vec((0..30_usize, -9..9_i32, -9..9_i32), 0..4),
            late in 0..4_usize,
        ) {
            let mut new = old.clone();
            for (i, x, y) in changes {
                let i = i % new.len();
                new[i] = (x, y);
            }
            new.splice(0..0, vec![old[0]; late]);
            let of = |points: &[(i32, i32)]| {
                record(points.iter().map(|(x, y)| (f64::from(*x), f64::from(*y))))
            };
            let (old, new) = (of(&old), of(&new));
            let d = diff(&old, &new);
            let svg = document_diff(&old, &new, &d, &view()).text;
            for options in [plain(), plain().ascii(true), plain().color(true)] {
                let text = terminal_diff(&old, &new, &d, &view(), &options);
                if !d.signals.is_empty() {
                    let signs = ["accepted", "\x1b[32m", "differs"];
                    prop_assert!(signs.iter().any(|sign| text.contains(sign)), "{text}");
                }
            }
            let has_path = interactive(Some(&old), &new, &view()).contains("\"paths\":[{");
            prop_assert!(has_path);
            // Anything can have a marker and a ruler.
            let marked = XyPlot::of("x", "y")
                .ruler("r", Edge::change("x"), Edge::change("y"))
                .ruler("s", Edge::above("x", 0.0), Edge::below("x", 0.0))
                .marker("m", Edge::change("y"));
            let marked = View::of(marked);
            let svg_of_marks = document_diff(&old, &new, &d, &marked).text;
            prop_assert!(!svg_of_marks.contains("NaN"), "{svg_of_marks}");
            for options in [plain(), plain().ascii(true), plain().color(true).width(20)] {
                let _ = terminal_diff(&old, &new, &d, &marked, &options);
                let _ = terminal(&new, &marked, &options);
            }
            if !d.signals.is_empty() {
                // Between both paths, or over time.
                let is_shown = svg.contains("class=\"differs\" d=") || svg.contains("<line class=\"axis\"");
                prop_assert!(is_shown, "{svg}");
            }
        }
    }

    /// Its signals never have a value, in one of the recordings or in both, but the marker and the ruler occur.
    #[test]
    fn a_ruler_without_a_path() {
        let record = |has_value: bool, from: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (x, on) = (rec.int::<u64>("x"), rec.bool("on"));
            for t in 0..6 {
                rec.tick(t);
                if has_value {
                    rec.set(x, t);
                }
                rec.set(on, (from..5).contains(&t));
            }
            rec.finish()
        };
        let plot = XyPlot::of("x", "x").marker("m", Edge::rise("on")).ruler(
            "r",
            Edge::rise("on"),
            Edge::fall("on"),
        );
        let view = View::of(plot);
        for (before, after) in [(false, false), (false, true), (true, false)] {
            let (old, new) = (record(before, 3), record(after, 2));
            let d = diff(&old, &new);
            let text = document_diff(&old, &new, &d, &view).text;
            assert!(text.contains(">on<"), "{text}");
            assert_ne!(terminal(&new, &view, &TermOptions::default()), "");
        }
    }

    /// The name of the x-axis needs room as well, and can be the longer one.
    #[test]
    fn a_long_name_of_the_x_axis() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (x, y) = (rec.int::<u8>("the_position"), rec.int::<u8>("y"));
        for t in 0..9 {
            rec.tick(t.into());
            rec.set(x, 10 * t);
            rec.set(y, t * t);
        }
        let view = View::of(XyPlot::of("the_position", "y"));
        let text = terminal(&rec.finish(), &view, &TermOptions::default().width(50));
        let widest = text.lines().map(|line| line.chars().count()).max();
        assert!(widest <= Some(50), "{widest:?}\n{text}");
    }
}
