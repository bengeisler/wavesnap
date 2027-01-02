//! Polar plots: what goes around, and how far it is from the center.

use std::f64::consts::{PI, TAU};
use std::fmt::Write as _;

use super::course::Course;
use super::geometry::distance;
use super::{Path, Point};
use crate::render::svg::{CHAR, FONT, n, text};

/// Radius of the largest ring.
pub(super) const RADIUS: f64 = 160.0;
/// Room for the labels around it.
pub(super) const AROUND: [f64; 2] = [36.0, 20.0];
/// From the largest ring to the middle of the labels.
const TO_LABEL: [f64; 2] = [18.0, 12.0];
/// The direction in which the labels of the rings are.
const LABELS: f64 = PI / 12.0;
/// Places around the center, to find out where the test fails.
const PLACES: usize = 720;

/// Where something is: the angle counter-clockwise from the right, and the distance from the center.
pub(super) fn point(angle: f64, distance: f64) -> Point {
    (
        RADIUS + distance * angle.cos(),
        RADIUS - distance * angle.sin(),
    )
}

/// The other way around. The center has no angle.
fn angle_of((x, y): Point) -> Option<f64> {
    (distance((x, y), (RADIUS, RADIUS)) > 0.01).then(|| (RADIUS - y).atan2(x - RADIUS))
}

/// What a tolerance allows around a point: a part of a ring, with enough corners for a large angle.
pub(super) fn allowed(
    at: Point,
    angles: Option<[f64; 2]>,
    distances: Option<[f64; 2]>,
) -> Vec<Point> {
    let far = distance(at, (RADIUS, RADIUS));
    let angle = angle_of(at).unwrap_or(0.0);
    let [from, to] = angles.unwrap_or([angle; 2]);
    let [near, far] = distances.unwrap_or([far; 2]);
    let to = to.min(from + TAU);
    let steps = ((to - from) / (PI / 18.0)).ceil().clamp(1.0, 36.0);
    let mut out = Vec::new();
    let mut step = 0.0;
    while step <= steps {
        let angle = from + (to - from) * step / steps;
        out.extend([point(angle, near), point(angle, far)]);
        step += 1.0;
    }
    out
}

/// The sectors in which the test fails, each from the center to the largest ring. None of them covers another one.
pub(super) fn sectors<'c>(courses: impl Iterator<Item = &'c Course>) -> Vec<Vec<Point>> {
    let mut fails = vec![false; PLACES];
    for way in courses.flat_map(Course::ways_that_fail) {
        let angles: Vec<f64> = way.into_iter().filter_map(angle_of).collect();
        for (i, angle) in angles.iter().enumerate() {
            // The shorter way around.
            let to = angles.get(i + 1).unwrap_or(angle);
            let by = (to - angle + PI).rem_euclid(TAU) - PI;
            mark(&mut fails, *angle, by);
        }
    }
    let at = |place: usize| {
        #[allow(clippy::cast_precision_loss, reason = "a few hundred places")]
        let angle = place as f64 * TAU / PLACES as f64;
        point(angle, RADIUS)
    };
    let Some(free) = fails.iter().position(|fails| !fails) else {
        return vec![(0..PLACES).step_by(6).map(at).collect()];
    };
    fails.rotate_left(free);
    let mut out = Vec::new();
    let mut start = free;
    for run in fails.chunk_by(|a, b| a == b) {
        let end = start + run.len();
        if run[0] {
            let around = (start..end).step_by(6).chain([end]).map(at);
            out.push([(RADIUS, RADIUS)].into_iter().chain(around).collect());
        }
        start = end;
    }
    out
}

/// Marks the places that are passed on the way from an angle.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a few hundred places"
)]
fn mark(places: &mut [bool], from: f64, by: f64) {
    let count = places.len();
    let (low, high) = (from.min(from + by), from.max(from + by));
    let place = |angle: f64| angle / TAU * count as f64;
    let (first, last) = (place(low).floor(), place(high).ceil());
    let length = (last - first).max(1.0) as usize;
    let first = first.rem_euclid(count as f64) as usize;
    for i in 0..length.min(count) {
        places[(first + i) % count] = true;
    }
}

/// The labels of the lines from the center: every 30°, in the unit of the signal.
fn labels_around(turn: f64) -> impl Iterator<Item = (f64, String)> {
    const PARTS: [&str; 12] = [
        "0", "π/6", "π/3", "π/2", "2π/3", "5π/6", "π", "7π/6", "4π/3", "3π/2", "5π/3", "11π/6",
    ];
    (0_u32..12).zip(PARTS).map(move |(i, part)| {
        let label = if turn > 7.0 {
            format!("{}°", i * 30)
        } else {
            part.to_owned()
        };
        (f64::from(i) * PI / 6.0, label)
    })
}

impl Path<'_> {
    /// The largest ring, if it is a polar plot.
    pub(in crate::render) fn largest_ring(&self) -> Vec<Point> {
        let steps = (0_u32..=72).filter(|_| self.turn.is_some());
        steps
            .map(|i| point(f64::from(i) * TAU / 72.0, RADIUS))
            .collect()
    }

    /// The four main directions, with a place for the label of each that is inside of the largest ring.
    pub(in crate::render) fn directions(&self) -> Vec<(Point, String)> {
        let Some(turn) = self.turn else {
            return Vec::new();
        };
        let labels = labels_around(turn).step_by(3);
        labels
            .map(|(angle, label)| (point(angle, 0.86 * RADIUS), label))
            .collect()
    }

    /// How far the rings are from the center, with their labels.
    fn rings(&self) -> Vec<(f64, String)> {
        let labels = self.axes[1].ticks_by_priority().into_iter();
        let far = |(position, label)| (self.axes[1].fraction(position) * RADIUS, label);
        labels.map(far).collect()
    }

    /// Where the labels of the rings are.
    pub(super) fn ring_labels(&self) -> Vec<(Point, String)> {
        let mut taken: Vec<f64> = Vec::new();
        let rings = self.rings().into_iter();
        rings
            .filter(|(far, label)| {
                let is_free = taken.iter().all(|other| (other - far).abs() >= FONT + 4.0);
                // Everyone expects 0 in the center.
                let is_known =
                    *far < 0.5 && self.axes[1].low.abs() < 1e-9 && label.parse() == Ok(0.0);
                let is_shown = is_free && !is_known;
                if is_shown {
                    taken.push(*far);
                }
                is_shown
            })
            .map(|(far, label)| (point(LABELS, far), label))
            .collect()
    }

    /// Rings at round values with their labels, and lines from the center.
    pub(super) fn polar_grid(&self, body: &mut String, [left, top]: [f64; 2], turn: f64) {
        let center = (left + RADIUS, top + RADIUS);
        let mut ring = |class: &str, far: f64| {
            let _ = write!(
                body,
                r#"<circle class="{class}" fill="none" cx="{}" cy="{}" r="{}"/>"#,
                n(center.0),
                n(center.1),
                n(far),
            );
        };
        let mut rings: Vec<f64> = self.rings().iter().map(|(far, _)| *far).collect();
        rings.push(RADIUS);
        rings.sort_by(f64::total_cmp);
        rings.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        for far in rings.into_iter().filter(|far| *far > 0.5) {
            ring("grid", far);
        }
        let axis = &self.axes[1];
        let zero = axis.fraction(-axis.origin()) * RADIUS;
        if 0.5 < zero && zero < RADIUS - 0.5 {
            ring("axis zero", zero);
        }
        for (angle, label) in labels_around(turn) {
            let (x, y) = point(angle, RADIUS);
            let _ = write!(
                body,
                r#"<path class="grid" d="M{} {}L{} {}"/>"#,
                n(center.0),
                n(center.1),
                n(left + x),
                n(top + y),
            );
            let (x, y) = (
                x + TO_LABEL[0] * angle.cos() - width_of(&label) / 2.0,
                y - TO_LABEL[1] * angle.sin() + 4.0,
            );
            text(body, left + x, top + y, "muted", &label);
        }
        for ((x, y), label) in self.ring_labels() {
            let width = width_of(&label);
            let (x, y) = (left + x - width / 2.0, top + y);
            let _ = write!(
                body,
                r#"<rect x="{}" y="{}" width="{}" height="13" fill="var(--ws-bg)" fill-opacity="0.8"/>"#,
                n(x - 1.0),
                n(y - 7.0),
                n(width + 2.0),
            );
            text(body, x, y + 4.0, "muted", &label);
        }
    }
}

#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn width_of(text: &str) -> f64 {
    text.chars().count() as f64 * CHAR
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::render::{
        TermOptions, document, document_diff, interactive, terminal, terminal_diff,
    };
    use crate::{Edge, Recorder, Recording, Symbol, Timebase, View, XyPlot, diff};

    /// Angles and distances, one each tick.
    fn record(unit: &str, points: impl IntoIterator<Item = (f64, f64)>) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let (angle, far) = (rec.real("angle", 3), rec.real("far", 2));
        rec.unit(angle, unit);
        rec.unit(far, "mm");
        rec.tolerance(far, 0.5);
        for (t, point) in (0..).zip(points) {
            rec.tick(t);
            rec.set(angle, point.0);
            rec.set(far, point.1);
        }
        rec.finish()
    }

    /// Once around in steps of 5°.
    fn around(far: impl Fn(u32) -> f64) -> Recording {
        record("deg", (0..=72).map(|i| (f64::from(5 * i), far(5 * i))))
    }

    fn view() -> View {
        View::of(XyPlot::polar("angle", "far"))
    }

    fn plain() -> TermOptions {
        TermOptions::default().width(80)
    }

    /// The places that are marked on the way from one angle to another one, both in degrees.
    fn marked(from: f64, by: f64) -> Vec<usize> {
        let mut places = vec![false; 8];
        mark(&mut places, from.to_radians(), by.to_radians());
        (0..8).filter(|i| places[*i]).collect()
    }

    #[test]
    fn places_around_the_center() {
        assert_eq!(marked(50.0, 20.0), [1]);
        assert_eq!(marked(50.0, 50.0), [1, 2]);
        assert_eq!(marked(100.0, -50.0), [1, 2]);
        assert_eq!(marked(350.0, 20.0), [0, 7]);
        assert_eq!(marked(-10.0, 0.0), [7]);
        assert_eq!(marked(10.0, 720.0).len(), 8);
    }

    #[test]
    fn a_large_tolerance_of_the_angle_follows_the_ring() {
        let at = point(0.0, 100.0);
        assert_eq!(allowed(at, None, Some([90.0, 110.0])).len(), 4);
        let around = allowed(at, Some([-PI / 2.0, PI / 2.0]), None);
        assert!(around.len() > 30);
        let far = |at: &Point| (distance(*at, (RADIUS, RADIUS)) - 100.0).abs();
        assert!(around.iter().all(|at| far(at) < 1e-9));
    }

    #[test]
    fn in_the_terminal() {
        let old = around(|_| 8.0);
        insta::assert_snapshot!(terminal(&old, &view(), &plain()));
        let new = around(|angle| if (40..=80).contains(&angle) { 5.0 } else { 8.0 });
        let d = diff(&old, &new);
        insta::assert_snapshot!(terminal_diff(&old, &new, &d, &view(), &plain()));
        let text = terminal(&new, &view(), &plain().ascii(true));
        assert!(text.is_ascii(), "{text}");
    }

    /// The test fails in the directions of the dent, and nowhere else.
    #[test]
    fn where_it_fails() {
        let old = around(|_| 8.0);
        let dent = |angles: std::ops::RangeInclusive<u32>| {
            around(move |angle| if angles.contains(&angle) { 5.0 } else { 8.0 })
        };
        let count = |new: &Recording| {
            let svg = document_diff(&old, new, &diff(&old, new), &view()).text;
            assert!(!svg.contains("<line class=\"axis\""), "no curves: {svg}");
            svg.matches("class=\"differs\" d=").count()
        };
        assert_eq!(count(&dent(40..=80)), 1);
        // On both sides of 0°.
        assert_eq!(count(&dent(0..=10)), 1);
        assert_eq!(count(&around(|_| 7.0)), 1);
        // Within the tolerance.
        assert_eq!(count(&around(|_| 7.8)), 0);
    }

    /// A laser scanner sees something at another place. Its edges are in the direction of the scanner.
    #[test]
    fn edges_in_the_direction_of_the_center() {
        let see = |from: u32| {
            around(move |angle| {
                if (from..from + 30).contains(&angle) {
                    2.0
                } else {
                    8.0
                }
            })
        };
        let (old, new) = (see(40), see(50));
        let svg = document_diff(&old, &new, &diff(&old, &new), &view()).text;
        assert!(!svg.contains("<line class=\"axis\""), "{svg}");
        assert_eq!(svg.matches("class=\"differs\" d=").count(), 2, "{svg}");
        // Two turns that are swapped look the same.
        let turns = |far: [f64; 2]| {
            let angle = |i| f64::from(5 * i);
            record(
                "deg",
                (0..144).map(|i| (angle(i), if i < 72 { far[0] } else { far[1] })),
            )
        };
        let (old, new) = (turns([4.0, 8.0]), turns([8.0, 4.0]));
        let svg = document_diff(&old, &new, &diff(&old, &new), &view()).text;
        assert!(svg.contains("<line class=\"axis\""), "{svg}");
    }

    /// The same in degrees and rad, several turns, and negative numbers.
    #[test]
    fn angles_and_distances() {
        let line = |recording: &Recording| {
            let svg = document(recording, &view()).text;
            let (_, rest) = svg.split_once("class=\"path new\" d=\"").unwrap();
            rest.split('"').next().unwrap().to_owned()
        };
        let degrees = around(|angle| f64::from(angle) / 30.0);
        let turned = record(
            "°",
            (0..=72).map(|i| (f64::from(5 * i) - 720.0, f64::from(i) / 6.0)),
        );
        assert_eq!(line(&degrees), line(&turned));
        let rad = record("rad", [(0.0, 1.0), (1.5, 1.0), (3.0, 1.0)]);
        let svg = document(&rad, &view()).text;
        assert!(svg.contains(">π/2<") && !svg.contains(">90°<"), "{svg}");
        assert!(line(&rad).starts_with("M320 160"), "{svg}");
        // The ring of 0 is somewhere between.
        let gain = around(|angle| f64::from(angle) / 30.0 - 6.0);
        let svg = document(&gain, &view()).text;
        assert!(svg.contains("class=\"axis zero\""), "{svg}");
        let text = terminal(&gain, &view(), &plain());
        assert!(text.contains("-10 in the center"), "{text}");
    }

    #[test]
    fn what_is_not_possible() {
        let recording = record("mm", [(0.0, 1.0)]);
        let error = view().check(&recording).unwrap_err();
        assert_eq!(
            error,
            "the angle of a polar plot needs the unit `deg`, `°` or `rad`, `angle` has `mm`"
        );
        let recording = around(|_| 1.0);
        let plot = || XyPlot::polar("angle", "far");
        let check = |plot: XyPlot| View::of(plot).check(&recording);
        assert!(check(plot().range_x(0.0, 90.0)).is_err());
        assert!(check(plot().window([0.0, 1.0], [0.0, 1.0])).is_err());
        assert!(check(plot().range_y(-5.0, 90.0)).is_ok());
        assert!(check(plot().path("far", "far")).is_err());
    }

    proptest! {
        #[test]
        fn no_difference_is_hidden(
            old in prop::collection::vec((-40..40_i32, -9..9_i32), 1..20),
            changes in prop::collection::vec((0..20_usize, -40..40_i32, -9..9_i32), 0..4),
            has_points in any::<bool>(),
        ) {
            let mut new = old.clone();
            for (i, angle, far) in changes {
                let i = i % new.len();
                new[i] = (angle, far);
            }
            let of = |points: &[(i32, i32)]| {
                let points = points.iter().map(|(angle, far)| (f64::from(20 * angle), f64::from(*far)));
                record("deg", points)
            };
            let (old, new) = (of(&old), of(&new));
            let d = diff(&old, &new);
            let mut plot = XyPlot::polar("angle", "far").marker("m", Edge::change("far"));
            if has_points {
                plot = plot.points("angle", "far", Symbol::Circle);
            }
            let view = View::of(plot);
            let svg = document_diff(&old, &new, &d, &view).text;
            prop_assert!(!svg.contains("NaN"), "{svg}");
            let is_shown = ["class=\"differs\" d=", "class=\"differs\" x=\"-9\"", "<line class=\"axis\""]
                .iter()
                .any(|sign| svg.contains(sign));
            prop_assert!(is_shown || d.signals.is_empty(), "{svg}");
            let text = terminal_diff(&old, &new, &d, &view, &plain());
            prop_assert!(d.signals.is_empty() || text.contains("accepted"), "{text}");
            let page = interactive(Some(&old), &new, &view);
            prop_assert!(page.contains("\"turn\":360"), "{page}");
        }
    }
}
