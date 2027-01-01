//! One signal over another, see [`XyPlot`](crate::XyPlot).
//!
//! A path doesn't say when something happened. So it can look the same although the test fails, and then the signals need curves
//! over time as well: see [`Path::tells`].

use std::fmt::Write as _;
use std::ops::Range;

use super::diagram::COLORS;
use super::log::{Entry, number as circle};
use super::markers::Tone;
use super::plot::{Shown, Side, Track, YAxis};
use super::sides::Sides;
use super::svg::{CHAR, FONT, MARGIN, n, page, text};
use crate::recording::{Reader, Recording};
use crate::representation::XyBlock;
use crate::time::{Tick, merged};

pub(super) type Point = (f64, f64);

/// The largest plot, in pixels.
const WIDTH: f64 = 480.0;
const HEIGHT: f64 = 320.0;
/// With the same unit, both axes have the same scale, unless one of them is so many times longer.
const LONGEST: f64 = 6.0;
/// Points this close to a straight line, in pixels, aren't needed.
const THIN: f64 = 0.3;
/// So far are two paths apart if one can see it.
const VISIBLE: f64 = 4.0;
/// A tolerance goes so far beyond the plot.
const AROUND: f64 = 5.0;
/// A path tells a difference if it shows at least this part of it.
const PART: f64 = 0.5;
/// For how many ticks at most the distance to the other path is calculated.
const SAMPLES: usize = 1_000;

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
    main: Course,
    pub(super) lines: Vec<Line>,
    /// Between both paths, where the test fails.
    areas: Vec<Vec<Point>>,
    /// What the tolerances allow, as convex pieces.
    allowed: Vec<Vec<Point>>,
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
        let axes = [x.axis_of_path()?, y.axis_of_path()?];
        let has_same_unit = match (x.all_sides().last(), y.all_sides().last()) {
            (Some(x), Some(y)) => x.decl().unit.is_some() && x.decl().unit == y.decl().unit,
            _ => false,
        };
        let size = size_of(&axes, has_same_unit);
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
        let mut lines: Vec<Line> = (references.iter().enumerate())
            .flat_map(|(i, course)| course.lines(Some(i)))
            .collect();
        lines.extend(main.lines(None));
        let areas = if tells { main.areas() } else { Vec::new() };
        let allowed = allowed(&main, [&x, &y], &axes, size);
        Some(Self {
            x,
            y,
            axes,
            size,
            main,
            lines,
            areas,
            allowed,
            apart,
            tells,
        })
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
        !self.areas.is_empty()
    }

    pub(super) fn has_tolerance(&self) -> bool {
        !self.allowed.is_empty()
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
        points[i.checked_sub(1)?]
    }

    /// Where the new one starts, or if there is none, the accepted one.
    fn start(&self) -> Option<Point> {
        let all = self.main.new.iter().chain(&self.main.old);
        all.flatten().next().copied()
    }

    /// How wide it is as an image, without the margin on the right.
    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    pub(super) fn width(&self) -> f64 {
        let [x, _] = self.names();
        (self.left() + self.size[0] + 16.0).max(MARGIN + x.chars().count() as f64 * CHAR)
    }

    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    fn left(&self) -> f64 {
        let labels = self.axes[1].ticks.iter();
        let longest = labels.map(|(_, label)| label.chars().count()).max();
        MARGIN + longest.unwrap_or(0) as f64 * CHAR + 8.0
    }

    /// An image of its own, for a page that shows log entries elsewhere.
    pub(super) fn image(&self, sides: &Sides) -> String {
        let mut body = String::new();
        let bottom = self.svg(&mut body, 0.0, &[]);
        let styles = COLORS.to_owned() + CSS;
        page([self.width() + MARGIN, bottom], &body, &styles, None, sides)
    }

    /// Where the plot is in this image, and its size.
    pub(super) fn place(&self) -> [f64; 4] {
        [self.left(), FONT + 16.0, self.size[0], self.size[1]]
    }

    /// The signals along both axes, with the lowest and the highest number there.
    pub(super) fn along(&self) -> [(&Track<'a>, [f64; 2]); 2] {
        let ends = |axis: &YAxis| [axis.low, axis.high].map(|end| end + axis.origin());
        [
            (&self.x, ends(&self.axes[0])),
            (&self.y, ends(&self.axes[1])),
        ]
    }

    /// Draws it at `y`, and returns the y below it. The numbers of log entries are where these happened.
    pub(super) fn svg(&self, body: &mut String, y: f64, log: &[Entry]) -> f64 {
        let [width, height] = self.size;
        let [x_name, y_name] = self.names();
        let (left, top) = (self.left(), y + FONT + 16.0);
        text(body, MARGIN, y + FONT, "", y_name);
        self.grid(body, [left, top]);
        let _ = write!(body, r#"<g transform="translate({} {})">"#, n(left), n(top));
        for area in &self.areas {
            let _ = write!(body, r#"<path class="differs" d="{}"/>"#, closed(area));
        }
        if !self.allowed.is_empty() {
            let pieces = self.allowed.iter().map(|piece| closed(piece));
            let d: String = pieces.collect();
            let _ = write!(body, r#"<path class="tolerance" d="{d}"/>"#);
        }
        for line in &self.lines {
            let class = match (line.tone, line.reference.is_some()) {
                (Tone::Same, true) => "reference",
                (Tone::Same, false) => "new",
                (Tone::Gone, _) => "gone-line gone",
                (Tone::Fresh, _) => "fresh-line fresh",
            };
            let start = line.points[0];
            let _ = if line.points.iter().all(|point| *point == start) {
                let (x, y) = (n(start.0), n(start.1));
                write!(
                    body,
                    r#"<circle class="path {class}" cx="{x}" cy="{y}" r="6"/>"#
                )
            } else {
                let d = open(&line.points);
                write!(body, r#"<path class="path {class}" d="{d}"/>"#)
            };
        }
        for (tone, [x, y], angle) in self.arrows() {
            let _ = write!(
                body,
                r#"<g transform="translate({} {}) rotate({})"><path class="{}" d="M-4 -4L5 0L-4 4Z"/></g>"#,
                n(x),
                n(y),
                n(angle),
                format!("way {}", class_of(tone)).trim_end(),
            );
        }
        self.texts(body);
        for (i, entry) in log.iter().enumerate() {
            let both = match (entry.old, entry.new) {
                (old, new) if !entry.differs() => [(None, ""), (new.or(old), "blue")],
                (old, new) => [(old, "gone"), (new, "fresh")],
            };
            for (k, (tick, class)) in both.into_iter().enumerate() {
                let is_old = k == 0;
                if let Some((x, y)) = tick.and_then(|tick| self.at(tick, is_old)) {
                    circle(body, class, x, y, i + 1);
                }
            }
        }
        body.push_str("</g>");
        let below = top + height + FONT + 6.0;
        #[allow(clippy::cast_precision_loss, reason = "a few characters")]
        let name = x_name.chars().count() as f64 * CHAR;
        let x = (left + width - name).max(MARGIN);
        text(body, x, below + FONT + 4.0, "", x_name);
        below + FONT + 16.0
    }

    /// Lines at round values with their labels, and at 0.
    fn grid(&self, body: &mut String, [left, top]: [f64; 2]) {
        let [width, height] = self.size;
        let mut taken: Vec<[f64; 2]> = Vec::new();
        for (x, label) in self.labels(0) {
            #[allow(clippy::cast_precision_loss, reason = "a few characters")]
            let half = label.chars().count() as f64 * CHAR / 2.0;
            let line = format!("M{} {}V{}", n(left + x), n(top), n(top + height));
            let _ = write!(body, r#"<path class="grid" d="{line}"/>"#);
            let place = [x - half - 4.0, x + half + 4.0];
            if (taken.iter()).all(|[from, to]| place[1] <= *from || *to <= place[0]) {
                taken.push(place);
                let y = top + height + FONT + 3.0;
                text(body, left + x - half, y, "muted", &label);
            }
        }
        let mut taken: Vec<f64> = Vec::new();
        for (y, label) in self.labels(1) {
            let line = format!("M{} {}H{}", n(left), n(top + y), n(left + width));
            let _ = write!(body, r#"<path class="grid" d="{line}"/>"#);
            if taken.iter().all(|other| (other - y).abs() >= FONT) {
                taken.push(y);
                #[allow(clippy::cast_precision_loss, reason = "a few characters")]
                let own = label.chars().count() as f64 * CHAR;
                text(body, left - 8.0 - own, top + y + 4.0, "muted", &label);
            }
        }
        for (i, axis) in self.axes.iter().enumerate() {
            let zero = -axis.origin();
            if !(axis.low < zero && zero < axis.high) {
                continue;
            }
            let at = axis.fraction(zero) * self.size[i];
            let line = if i == 0 {
                format!("M{} {}V{}", n(left + at), n(top), n(top + height))
            } else {
                let y = top + height - at;
                format!("M{} {}H{}", n(left), n(y), n(left + width))
            };
            let _ = write!(body, r#"<path class="axis zero" d="{line}"/>"#);
        }
    }

    /// The directions, in two places of the path.
    fn arrows(&self) -> Vec<(Tone, [f64; 2], f64)> {
        let own = || {
            let lines = self.lines.iter().filter(|line| line.reference.is_none());
            let lines = lines.filter(|line| line.tone != Tone::Gone);
            lines.flat_map(|line| line.points.windows(2).map(|ends| (line.tone, ends)))
        };
        let length: f64 = own().map(|(_, ends)| distance(ends[0], ends[1])).sum();
        if length < 60.0 {
            return Vec::new();
        }
        let mut arrows = Vec::new();
        let mut before = 0.0;
        for (tone, ends) in own() {
            let (a, b) = (ends[0], ends[1]);
            let after = before + distance(a, b);
            for place in [length / 3.0, length * 2.0 / 3.0] {
                if before <= place && place < after {
                    let part = (place - before) / (after - before);
                    let at = [a.0 + part * (b.0 - a.0), a.1 + part * (b.1 - a.1)];
                    let angle = (b.1 - a.1).atan2(b.0 - a.0).to_degrees();
                    arrows.push((tone, at, angle));
                }
            }
            before = after;
        }
        arrows
    }

    /// Where it starts, and the names of the references: where no line goes through them.
    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    fn texts(&self, body: &mut String) {
        let mut dots: Vec<Point> = Vec::new();
        for ends in self.lines.iter().flat_map(|line| line.points.windows(2)) {
            let (a, b) = (ends[0], ends[1]);
            let steps = (distance(a, b) / 6.0).ceil().clamp(1.0, 200.0);
            let mut step = 0.0;
            while step <= steps {
                let part = step / steps;
                dots.push((a.0 + part * (b.0 - a.0), a.1 + part * (b.1 - a.1)));
                step += 1.0;
            }
        }
        let [width, height] = self.size;
        let mut write = |(x, y): Point, label: &str| {
            let chars = label.chars().count() as f64 * CHAR;
            let corners = [
                (x + 8.0, y - 8.0),
                (x + 8.0, y + FONT + 6.0),
                (x - 8.0 - chars, y - 8.0),
                (x - 8.0 - chars, y + FONT + 6.0),
            ];
            let hits = |(left, base): &Point| {
                let is_outside = *left < 0.0
                    || left + chars > width + 12.0
                    || base - FONT < 0.0
                    || *base > height;
                let is_in = |(x, y): &&Point| {
                    (left - 2.0..left + chars + 2.0).contains(x)
                        && (base - FONT..base + 3.0).contains(y)
                };
                dots.iter().filter(is_in).count() + if is_outside { 1000 } else { 0 }
            };
            let best = corners.into_iter().min_by_key(hits);
            if let Some((left, base)) = best {
                text(body, left, base, "muted", label);
                dots.extend([
                    (left + chars / 3.0, base - 4.0),
                    (left + chars / 1.5, base - 4.0),
                ]);
            }
        };
        for (i, reference) in self.y.references.iter().enumerate() {
            let lines = self.lines.iter().filter(|line| line.reference == Some(i));
            let end = lines.filter_map(|line| line.points.last()).next_back();
            if let Some(end) = end {
                write(*end, reference.name_for(&self.y));
            }
        }
        if let Some(start) = self.start() {
            write(start, "start");
            let _ = write!(
                body,
                r#"<circle class="start" cx="{}" cy="{}" r="3.5"/>"#,
                n(start.0),
                n(start.1)
            );
        }
    }
}

/// The styles of a path.
pub(super) const CSS: &str = "\
.wavesnap .path{stroke-width:1.5;stroke-linejoin:round}.wavesnap path.path.gone-line{stroke-dasharray:4 3}.wavesnap .path.reference,.wavesnap .reference{fill:none;stroke:var(--ws-muted);stroke-width:1;stroke-opacity:.7}\
.wavesnap .path.gone,.wavesnap .path.fresh{fill:none}.wavesnap .zero{stroke-opacity:.5}\
.wavesnap path.way{fill:var(--ws-data)}.wavesnap path.way.fresh{fill:var(--ws-fresh)}.wavesnap .start{fill:var(--ws-fg)}";

fn class_of(tone: Tone) -> &'static str {
    match tone {
        Tone::Same => "",
        Tone::Gone => "gone",
        Tone::Fresh => "fresh",
    }
}

fn size_of([x, y]: &[YAxis; 2], has_same_unit: bool) -> [f64; 2] {
    let (width, height) = (x.high - x.low, y.high - y.low);
    let ratio = width / height;
    let can_be_round = has_same_unit && (1.0 / LONGEST..=LONGEST).contains(&ratio);
    if !can_be_round {
        return [WIDTH, HEIGHT];
    }
    let scale = (WIDTH / width).min(HEIGHT / height);
    [width * scale, height * scale]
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
        let paths = [&self.old, &self.new].map(|points| pieces(points));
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
    fn lines(&self, reference: Option<usize>) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut add = |points: &[Option<Point>], is_wanted: bool, tone: Tone| {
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
                    lines.extend(pieces(&points[start..=end]).into_iter().map(|points| Line {
                        tone,
                        reference,
                        points,
                    }));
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
    fn areas(&self) -> Vec<Vec<Point>> {
        let area = |span: &Range<usize>| {
            let span = span.start.saturating_sub(1)..(span.end + 1).min(self.ticks.len());
            let side = |points: &[Option<Point>]| -> Vec<Point> {
                let points: Vec<Point> = points[span.clone()].iter().flatten().copied().collect();
                simplified(&points).into_iter().map(|i| points[i]).collect()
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
fn pieces(points: &[Option<Point>]) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    for run in points.chunk_by(|a, b| a.is_some() == b.is_some()) {
        let line: Vec<Point> = run.iter().flatten().copied().collect();
        let line: Vec<Point> = simplified(&line).into_iter().map(|i| line[i]).collect();
        match line[..] {
            [] => {}
            [only] => out.push(vec![only, only]),
            _ => out.push(line),
        }
    }
    out
}

/// The positions of the points that a line needs so that it looks the same.
fn simplified(points: &[Point]) -> Vec<usize> {
    /// So that it doesn't take longer for a long straight line.
    const MOST: usize = 64;
    let Some(end) = points.len().checked_sub(1) else {
        return Vec::new();
    };
    // Most points of a long recording are in the same place as the one before.
    let mut near = vec![0];
    for i in 1..end {
        if distance(points[near[near.len() - 1]], points[i]) >= THIN {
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
            |k: usize| to_line(points[near[k]], points[near[last]], points[near[i]]) < THIN;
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
        let kept: Vec<usize> = simplified(&line).into_iter().map(|i| start + i).collect();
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

fn open(points: &[Point]) -> String {
    let mut d = String::new();
    for (i, (x, y)) in points.iter().enumerate() {
        let _ = write!(d, "{}{} {}", if i == 0 { 'M' } else { 'L' }, n(*x), n(*y));
    }
    d
}

fn closed(points: &[Point]) -> String {
    open(points) + "Z"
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
    use crate::{Recorder, Timebase, View, XyPlot, diff};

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

    #[test]
    fn only_needed_points() {
        let straight: Vec<Point> = (0..500)
            .map(|i| (f64::from(i), f64::from(i) * 2.0))
            .collect();
        assert!(simplified(&straight).len() < 12);
        assert_eq!(simplified(&[]), [] as [usize; 0]);
        assert_eq!(simplified(&[(1.0, 1.0)]), [0]);
        assert_eq!(simplified(&[(0.0, 0.0), (9.0, 0.0), (9.0, 9.0)]), [0, 1, 2]);
        // Back on the same way.
        assert_eq!(simplified(&[(0.0, 0.0), (9.0, 0.0), (0.0, 0.0)]), [0, 1, 2]);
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
            if !d.signals.is_empty() {
                // Between both paths, or over time.
                let is_shown = svg.contains("class=\"differs\" d=") || svg.contains("<line class=\"axis\"");
                prop_assert!(is_shown, "{svg}");
            }
        }
    }
}
