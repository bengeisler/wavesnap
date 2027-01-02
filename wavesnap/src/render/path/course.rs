//! Where the accepted and the new signals of a path are at the same time.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;
use std::ops::Range;

use super::geometry::{
    clipped, clipped_area, distance, hull, is_inside, pieces, simplified, to_line,
};
use super::{Detail, Point, polar};
use crate::recording::Reader;
use crate::render::markers::Tone;
use crate::render::plot::{Side, Track, YAxis};
use crate::time::{Tick, merged};

/// So far are two paths apart if one can see it.
const VISIBLE: f64 = 4.0;
/// A tolerance goes so far beyond the plot.
const AROUND: f64 = 5.0;
/// A path tells a difference if it shows at least this part of it.
const PART: f64 = 0.5;
/// For how many ticks at most the distance to the other path is calculated.
const SAMPLES: usize = 1_000;

/// Where both are at the same ticks.
pub(super) struct Course {
    ticks: Vec<Tick>,
    old: Vec<Option<Point>>,
    new: Vec<Option<Point>>,
    /// Where the accepted one has its own color, and where the test fails.
    is_apart: Vec<bool>,
    fails: Vec<Range<usize>>,
    /// Whether each direction of a polar plot has only one place of both, so one sees each difference.
    is_once: bool,
}

/// What one sees of the places where the test fails.
#[derive(Debug, Clone, Copy)]
pub(super) struct Seen {
    /// How far the two are apart there, in the place where they are closest. Infinite if there is none.
    apart: f64,
    /// Whether this is most of how far they are apart at the same time: otherwise, one of them is only later.
    pub(super) is_told: bool,
    /// Whether some of them are outside of the window.
    is_outside: bool,
}

impl Seen {
    /// Whether one sees all of them if `least` pixels are visible.
    pub(super) fn is_clear(&self, least: f64) -> bool {
        self.is_told && !self.is_outside && self.apart >= least
    }
}

/// The plot that a path is in.
#[derive(Clone, Copy)]
pub(super) struct Plane<'a> {
    pub(super) axes: &'a [YAxis; 2],
    pub(super) size: [f64; 2],
    pub(super) has_window: bool,
    /// In a polar plot: how much a whole turn is in the unit of the angle.
    pub(super) turn: Option<f64>,
}

impl Plane<'_> {
    /// Where these positions on both axes are.
    fn place(&self, [x, y]: [f64; 2]) -> Point {
        if let Some(turn) = self.turn {
            return polar::point(
                self.angle(x, turn),
                self.axes[1].fraction(y) * polar::RADIUS,
            );
        }
        let [width, height] = self.size;
        (
            self.axes[0].fraction(x) * width,
            (1.0 - self.axes[1].fraction(y)) * height,
        )
    }

    fn angle(&self, position: f64, turn: f64) -> f64 {
        (position + self.axes[0].origin()) / turn * TAU
    }

    fn angles(&self, side: Side, turn: f64) -> Vec<f64> {
        let values = side.w.trace(side.id).changes().iter();
        let positions = values.filter_map(|(_, value)| self.axes[0].position(side.decl(), value));
        positions.map(|at| self.angle(at, turn)).collect()
    }
}

impl Course {
    pub(super) fn new(
        [x, y]: [&Track; 2],
        [xs, ys]: [(Option<Side>, Option<Side>); 2],
        plane: &Plane,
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
                    plane.axes[i].position(side.decl(), value)
                };
                Some(plane.place([of(0, x)?, of(1, y)?]))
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
        let index = |tick: Tick| ticks.partition_point(|t| *t < tick);
        let fails = fails.iter().map(|span| index(span.start)..index(span.end));
        let fails = fails.filter(|span| !span.is_empty()).collect();
        Self {
            ticks,
            old,
            new,
            is_apart,
            fails,
            is_once: plane.turn.is_some_and(|turn| {
                let angles = xs.1.or(xs.0).map(|side| plane.angles(side, turn));
                x.is_same() && angles.is_some_and(|angles| goes_around_once(&angles))
            }),
        }
    }

    /// Where the accepted and the new one start.
    pub(super) fn starts(&self) -> [Option<Point>; 2] {
        [&self.old, &self.new].map(|points| points.iter().flatten().next().copied())
    }

    /// Where the accepted or the new one is at `tick`.
    pub(super) fn at(&self, tick: Tick, is_old: bool) -> Option<Point> {
        let i = self.ticks.partition_point(|t| *t <= tick);
        let points = if is_old { &self.old } else { &self.new };
        // There are none if its signals never have a value.
        *points.get(i.checked_sub(1)?)?
    }

    /// The places between two ticks.
    pub(super) fn stretch(&self, ticks: &Range<Tick>, is_old: bool) -> Vec<Point> {
        let points = if is_old { &self.old } else { &self.new };
        let from = self.ticks.partition_point(|t| *t <= ticks.start).max(1) - 1;
        let to = self.ticks.partition_point(|t| *t <= ticks.end);
        // There are none if its signals never have a value.
        let points = points.get(from..to.max(from + 1)).unwrap_or_default();
        points.iter().flatten().copied().collect()
    }

    /// Whether the test fails somewhere in the plot.
    pub(super) fn fails_inside(&self, size: [f64; 2]) -> bool {
        let mut all = self.fails.iter().flat_map(Range::clone);
        all.any(|i| {
            let mut both = [self.old[i], self.new[i]].into_iter().flatten();
            both.any(|point| is_inside(point, size))
        })
    }

    /// `is_points`: whether there are no lines between the places.
    pub(super) fn seen(&self, is_points: bool, size: [f64; 2]) -> Seen {
        let none = Seen {
            apart: f64::INFINITY,
            is_told: true,
            is_outside: false,
        };
        if self.fails.is_empty() {
            return none;
        }
        let both = [&self.old, &self.new].map(|points| {
            let thin = Detail::IMAGE.thin;
            if is_points {
                let places = distinct(points.iter().flatten().copied(), thin);
                places.into_iter().map(|place| vec![place; 2]).collect()
            } else {
                pieces(points, thin)
            }
        });
        let mut seen = none;
        let count = (SAMPLES / self.fails.len()).clamp(4, 40);
        for span in &self.fails {
            let all = span.clone().map(|i| self.old[i].zip(self.new[i]));
            let Some(mut all) = all.collect::<Option<Vec<(Point, Point)>>>() else {
                // Something isn't there at all.
                return Seen {
                    apart: 0.0,
                    is_told: false,
                    is_outside: false,
                };
            };
            let before = all.len();
            all.retain(|(old, new)| is_inside(*old, size) && is_inside(*new, size));
            seen.is_outside |= all.len() < before;
            let Some(farthest) = (all.iter().copied())
                .max_by(|a, b| distance(a.0, a.1).total_cmp(&distance(b.0, b.1)))
            else {
                continue;
            };
            let most = distance(farthest.0, farthest.1);
            if self.is_once {
                seen.apart = seen.apart.min(most);
                seen.is_told &= most >= VISIBLE;
                continue;
            }
            let samples = (all.iter().copied()).step_by(all.len().div_ceil(count));
            let off = samples
                .chain([farthest])
                .map(|(old, new)| to_lines(&both[0], new).max(to_lines(&both[1], old)));
            let off = off.fold(0.0, f64::max);
            seen.apart = seen.apart.min(off);
            seen.is_told &= off >= VISIBLE && off >= PART * most;
        }
        seen
    }

    /// What is drawn as a line, from back to front.
    pub(super) fn lines(&self, thin: f64, size: [f64; 2]) -> Vec<(Tone, Vec<Point>)> {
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
                    let pieces = pieces(&points[start..=end], thin).into_iter();
                    let pieces = pieces.flat_map(|points| clipped(points, size));
                    lines.extend(pieces.map(|points| (tone, points)));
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

    /// What is drawn as points, each place once, and whether the test fails there.
    pub(super) fn dots(&self, thin: f64, size: [f64; 2]) -> Vec<(Tone, Point, bool)> {
        let mut fails = vec![false; self.ticks.len()];
        for i in self.fails.iter().flat_map(Range::clone) {
            fails[i] = true;
        }
        let mut known: HashMap<(Tone, Key), usize> = HashMap::new();
        let mut out: Vec<(Tone, Point, bool)> = Vec::new();
        for (i, is_apart) in self.is_apart.iter().enumerate() {
            let (old, new) = (self.old[i], self.new[i]);
            let both = if *is_apart {
                // It fails where the new one is, unless there is none.
                [
                    (Tone::Gone, old, fails[i] && new.is_none()),
                    (Tone::Fresh, new, fails[i]),
                ]
            } else {
                [(Tone::Same, new, false), (Tone::Same, None, false)]
            };
            for (tone, place, fails) in both {
                let Some(place) = place.filter(|place| is_inside(*place, size)) else {
                    continue;
                };
                match known.entry((tone, key(place, thin))) {
                    Entry::Occupied(at) => out[*at.get()].2 |= fails,
                    Entry::Vacant(free) => {
                        free.insert(out.len());
                        out.push((tone, place, fails));
                    }
                }
            }
        }
        out
    }

    /// From where a point was to where it is, if both are in the plot.
    pub(super) fn moves(&self, size: [f64; 2]) -> impl Iterator<Item = [Point; 2]> {
        let all = self.is_apart.iter().zip(self.old.iter().zip(&self.new));
        all.filter(|(is_apart, _)| **is_apart)
            .filter_map(|(_, (old, new))| Some([(*old)?, (*new)?]))
            .filter(move |ends| ends.iter().all(|end| is_inside(*end, size)))
    }

    /// The way of the accepted and of the new one where the test fails, up to the points next to it.
    pub(super) fn ways_that_fail(&self) -> impl Iterator<Item = Vec<Point>> {
        self.fails.iter().flat_map(|span| {
            let span = span.start.saturating_sub(1)..(span.end + 1).min(self.ticks.len());
            let way =
                |points: &[Option<Point>]| points[span.clone()].iter().flatten().copied().collect();
            [way(&self.old), way(&self.new)]
        })
    }

    /// Between both paths where the test fails.
    pub(super) fn areas(&self, thin: f64, size: [f64; 2]) -> Vec<Vec<Point>> {
        let area = |span: &Range<usize>| {
            let span = span.start.saturating_sub(1)..(span.end + 1).min(self.ticks.len());
            let way = |points: &[Option<Point>]| -> Vec<Point> {
                let points: Vec<Point> = points[span.clone()].iter().flatten().copied().collect();
                simplified(&points, thin)
                    .into_iter()
                    .map(|i| points[i])
                    .collect()
            };
            let (mut all, new) = (way(&self.old), way(&self.new));
            all.extend(new.into_iter().rev());
            clipped_area(all, size)
        };
        let areas = self.fails.iter().map(area);
        areas.filter(|area| !area.is_empty()).collect()
    }
}

/// Whether these angles go at most once around, in one direction.
fn goes_around_once(angles: &[f64]) -> bool {
    let is_forward = angles.windows(2).all(|ends| ends[0] < ends[1]);
    let is_back = angles.windows(2).all(|ends| ends[0] > ends[1]);
    let (Some(first), Some(last)) = (angles.first(), angles.last()) else {
        return false;
    };
    (is_forward || is_back) && (last - first).abs() <= TAU + 1e-6
}

/// Two places with the same key look the same.
type Key = (i64, i64);

#[allow(
    clippy::cast_possible_truncation,
    reason = "a place in a plot, or far away from it"
)]
fn key((x, y): Point, thin: f64) -> Key {
    ((x / thin).round() as i64, (y / thin).round() as i64)
}

/// Each place once.
fn distinct(places: impl Iterator<Item = Point>, thin: f64) -> Vec<Point> {
    let mut known = HashSet::new();
    places.filter(|at| known.insert(key(*at, thin))).collect()
}

/// How far a point is from the closest of these lines.
fn to_lines(lines: &[Vec<Point>], point: Point) -> f64 {
    let ends = lines.iter().flat_map(|line| line.windows(2));
    ends.fold(f64::INFINITY, |least, ends| {
        let (a, b) = (ends[0], ends[1]);
        // Most are far away.
        let is_far = |p: f64, a: f64, b: f64| p < a.min(b) - least || p > a.max(b) + least;
        if is_far(point.0, a.0, b.0) || is_far(point.1, a.1, b.1) {
            return least;
        }
        least.min(to_line(point, a, b))
    })
}

/// What the tolerances allow around the accepted path: a box around each point, and what is between two boxes.
///
/// `is_line`: whether it is a path, and not single points.
pub(super) fn allowed(
    course: &Course,
    tracks: [&Track; 2],
    plane: &Plane,
    is_line: bool,
    thin: f64,
) -> Vec<Vec<Point>> {
    let (axes, size) = (plane.axes, plane.size);
    let bands = tracks.map(Track::band);
    if bands.iter().all(Option::is_none) {
        return Vec::new();
    }
    let corners = |i: usize| -> Option<Vec<Point>> {
        let (x, y) = course.old[i]?;
        if let Some(turn) = plane.turn {
            let [angles, distances] = [0, 1].map(|axis| {
                let (low, high) = axes[axis].tolerated(bands[axis].as_ref()?, course.ticks[i])?;
                Some([low, high])
            });
            let angles = angles.map(|ends| ends.map(|end| plane.angle(end, turn)));
            let distances = distances.map(|ends| {
                let far = |end| axes[1].fraction(end) * polar::RADIUS;
                ends.map(|end| far(end).clamp(0.0, polar::RADIUS + AROUND))
            });
            return Some(polar::allowed((x, y), angles, distances));
        }
        let ends = |axis: usize, at: f64| {
            let band = bands[axis].as_ref();
            let ends = band.and_then(|band| axes[axis].tolerated(band, course.ticks[i]));
            ends.map_or([at, at], |(low, high)| {
                let of = |position| {
                    let fraction = axes[axis].fraction(position);
                    let at = size[axis] * if axis == 0 { fraction } else { 1.0 - fraction };
                    if plane.has_window {
                        at
                    } else {
                        // The axis has no room for the tolerance.
                        at.clamp(-AROUND, size[axis] + AROUND)
                    }
                };
                [of(low), of(high)]
            })
        };
        let ([left, right], [bottom, top]) = (ends(0, x), ends(1, y));
        Some(vec![
            (left, top),
            (right, top),
            (right, bottom),
            (left, bottom),
        ])
    };
    let mut out = Vec::new();
    let mut start = 0;
    for run in course.old.chunk_by(|a, b| a.is_some() == b.is_some()) {
        let line: Vec<Point> = run.iter().flatten().copied().collect();
        let kept: Vec<usize> = simplified(&line, thin)
            .into_iter()
            .map(|i| start + i)
            .collect();
        let boxes: Vec<Vec<Point>> = (kept.into_iter().take(line.len()))
            .filter_map(corners)
            .collect();
        match boxes.as_slice() {
            [only] => out.push(hull(only.clone())),
            _ if !is_line => out.extend(boxes.iter().map(|one| hull(one.clone()))),
            _ => out.extend(boxes.windows(2).map(|ends| hull(ends.concat()))),
        }
        start += run.len();
    }
    if plane.has_window {
        let inside = out.into_iter().map(|piece| clipped_area(piece, size));
        out = inside.filter(|piece| !piece.is_empty()).collect();
    }
    out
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
