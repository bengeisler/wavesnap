//! One signal over another, see [`XyPlot`](crate::XyPlot).
//!
//! A path doesn't say when something happened. So it can look the same although the test fails, and then the signals need curves
//! over time as well: see [`Path::tells`].

mod course;
mod geometry;
mod marks;
mod names;
mod polar;
mod svg;

pub(super) use marks::{Mark, Part};
pub(super) use svg::{Around, CSS};

use super::markers::Tone;
use super::plot::{Shown, Side, Track, YAxis};
use crate::recording::Recording;
use crate::representation::{Form, XyBlock};
use crate::xy::{Symbol, turn_of};
use course::{Course, Plane, Seen, allowed};
use geometry::{distance, is_inside};

pub(super) type Point = (f64, f64);

/// The largest plot, in pixels.
const WIDTH: f64 = 480.0;
const HEIGHT: f64 = 320.0;
/// With the same unit, or if both have none, both axes have the same scale, unless one of them is so many times longer.
const LONGEST: f64 = 6.0;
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
    /// The position of what it belongs to.
    pub(super) series: usize,
    pub(super) is_reference: bool,
    pub(super) points: Vec<Point>,
}

/// A single point.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Dot {
    pub(super) tone: Tone,
    pub(super) series: usize,
    pub(super) symbol: Symbol,
    pub(super) place: Point,
    /// Whether the test fails because of it.
    fails: bool,
}

/// One signal over another.
struct Series<'a> {
    x: Track<'a>,
    y: Track<'a>,
    form: Form,
    course: Course,
    seen: Seen,
    /// What stands next to it.
    name: Option<String>,
}

/// One plot.
pub(super) struct Path<'a> {
    /// At least one that isn't a reference.
    series: Vec<Series<'a>>,
    axes: [YAxis; 2],
    /// What stands at both axes.
    names: [String; 2],
    pub(super) size: [f64; 2],
    /// Whether both axes have the same scale.
    pub(super) is_round: bool,
    /// Whether what is beyond the axes is cut off.
    has_window: bool,
    /// In a polar plot: how much a whole turn is in the unit of the angle.
    pub(super) turn: Option<f64>,
    /// As exact as in an image.
    pub(super) lines: Vec<Line>,
    pub(super) dots: Vec<Dot>,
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
        let lines = block.lines.iter();
        let tracks: Vec<([Track; 2], Form)> = lines
            .filter_map(|line| Some(([track_of(&line.x)?, track_of(&line.y)?], line.form)))
            .collect();
        // What isn't a reference decides how the axes look.
        let (own, references): (Vec<_>, Vec<_>) =
            (tracks.iter()).partition(|(_, form)| *form != Form::Reference);
        let all = || own.iter().chain(&references);
        let axis_of = |i: usize| {
            let tracks: Vec<&Track> = all().map(|(both, _)| &both[i]).collect();
            let window = block.window.map(|ends| ends[i]);
            // Otherwise, the distances from the center would mean nothing.
            let has_zero = block.is_polar && i == 1 && block.ranges[i].is_none();
            Track::axis_of_paths(&tracks, block.ranges[i], window, has_zero)
        };
        let (first, _) = own.first()?;
        let axes = [axis_of(0)?, axis_of(1)?];
        let unit = |track: &Track| Some(track.all_sides().last()?.decl().unit.clone());
        let turn = block.is_polar.then(|| {
            let unit = unit(&first[0]).flatten();
            turn_of(unit.as_deref()).unwrap_or(360.0)
        });
        let (size, is_round) = if block.is_polar {
            ([2.0 * polar::RADIUS; 2], true)
        } else {
            size_of(&axes, unit(&first[0]) == unit(&first[1]))
        };
        let plane = Plane {
            axes: &axes,
            size,
            has_window: block.window.is_some(),
            turn,
        };
        let (names, names_of_series) = names::of(&tracks);
        let series = tracks.into_iter().zip(names_of_series);
        let series = series.map(|(([x, y], form), name)| {
            let sides = |path: &str| {
                let old = old.and_then(|old| Side::find(old, path, view));
                (old, Side::find(new, path, view))
            };
            let both = [sides(&x.path), sides(&y.path)];
            let course = Course::new([&x, &y], both, &plane);
            // If only one recording has a signal, there is nothing to compare.
            let is_in_both = |track: &Track| track.changed.is_some() || track.is_same();
            let mut seen = course.seen(matches!(form, Form::Points(_)), size);
            seen.is_told &= is_in_both(&x) && is_in_both(&y);
            Series {
                x,
                y,
                form,
                course,
                seen,
                name,
            }
        });
        let series = series.collect();
        let mut path = Self {
            series,
            axes,
            names,
            size,
            is_round,
            has_window: block.window.is_some(),
            turn,
            lines: Vec::new(),
            dots: Vec::new(),
        };
        path.lines = path.lines(Detail::IMAGE.thin);
        path.dots = path.dots(Detail::IMAGE.thin);
        Some(path)
    }

    /// Those with a line or with points, and their positions.
    fn all_with(&self, is_wanted: impl Fn(Form) -> bool) -> Vec<(usize, &Series<'a>)> {
        let all = self.series.iter().enumerate();
        all.filter(|(_, series)| is_wanted(series.form)).collect()
    }

    /// All lines, from back to front. The first path is in front of the others.
    fn lines(&self, thin: f64) -> Vec<Line> {
        let references = self.all_with(|form| form == Form::Reference);
        let paths = self.all_with(|form| form == Form::Path);
        let all = references.into_iter().chain(paths.into_iter().rev());
        all.flat_map(|(i, series)| {
            let lines = series.course.lines(thin, self.size);
            lines.into_iter().map(move |(tone, points)| Line {
                tone,
                series: i,
                is_reference: series.form == Form::Reference,
                points,
            })
        })
        .collect()
    }

    /// All single points, from back to front.
    fn dots(&self, thin: f64) -> Vec<Dot> {
        let mut dots: Vec<Dot> = Vec::new();
        for (i, series) in self.all_with(|form| matches!(form, Form::Points(_))) {
            let Form::Points(symbol) = series.form else {
                continue;
            };
            let places = series.course.dots(thin, self.size);
            dots.extend(places.into_iter().map(|(tone, place, fails)| Dot {
                tone,
                series: i,
                symbol,
                place,
                fails: fails && series.seen.is_told,
            }));
        }
        dots.sort_by_key(|dot| match dot.tone {
            Tone::Same => 0,
            Tone::Gone => 1,
            Tone::Fresh => 2,
        });
        dots
    }

    /// From where a point was to where it is now. None if there are so many that one can't follow them.
    fn moves(&self) -> Vec<[Point; 2]> {
        const MOST: usize = 20;
        let points = self.all_with(|form| matches!(form, Form::Points(_)));
        let mut moves: Vec<[Point; 2]> = Vec::new();
        for (_, series) in points {
            for both in series.course.moves(self.size) {
                if !moves.contains(&both) {
                    moves.push(both);
                }
                if moves.len() > MOST {
                    return Vec::new();
                }
            }
        }
        moves
    }

    /// Where the test fails and one sees it: between both paths, or in a polar plot, in these directions.
    fn areas(&self, thin: f64) -> Vec<Vec<Point>> {
        let all = self.all_with(|form| form == Form::Path).into_iter();
        let told = all.filter(|(_, series)| series.seen.is_told);
        let told = told.map(|(_, series)| &series.course);
        if self.turn.is_some() {
            return polar::sectors(told);
        }
        told.flat_map(|course| course.areas(thin, self.size))
            .collect()
    }

    /// What the tolerances allow, as convex pieces.
    fn allowed(&self, thin: f64) -> Vec<Vec<Point>> {
        let own = self.all_with(|form| form != Form::Reference).into_iter();
        own.flat_map(|(_, series)| {
            let plane = Plane {
                axes: &self.axes,
                size: self.size,
                has_window: self.has_window,
                turn: self.turn,
            };
            let is_line = series.form == Form::Path;
            allowed(
                &series.course,
                [&series.x, &series.y],
                &plane,
                is_line,
                thin,
            )
        })
        .collect()
    }

    /// The signals in it. One can be there several times.
    pub(super) fn signals(&self) -> impl Iterator<Item = &str> {
        let all = self.series.iter();
        all.flat_map(|series| [series.x.path.as_str(), series.y.path.as_str()])
    }

    /// The signals whose differences one sees if `least` pixels are visible.
    pub(super) fn told(&self, least: f64) -> impl Iterator<Item = &str> {
        let clear = (self.series.iter()).filter(move |series| series.seen.is_clear(least));
        clear.flat_map(|series| [series.x.path.as_str(), series.y.path.as_str()])
    }

    /// Whether one sees all differences of a signal in it.
    pub(super) fn tells(&self, signal: &str) -> bool {
        let mut own = (self.series.iter())
            .filter(|series| series.x.path == signal || series.y.path == signal);
        own.all(|series| series.seen.is_clear(0.0))
    }

    pub(super) fn has_failures(&self) -> bool {
        let mut own = self.all_with(|form| form != Form::Reference).into_iter();
        own.any(|(_, series)| series.seen.is_told && series.course.fails_inside(self.size))
    }

    pub(super) fn has_tolerance(&self) -> bool {
        let mut own = self.all_with(|form| form != Form::Reference).into_iter();
        own.any(|(_, series)| series.x.band().is_some() || series.y.band().is_some())
    }

    /// What stands at both axes, with the units.
    pub(super) fn names(&self) -> [&str; 2] {
        [&self.names[0], &self.names[1]]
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

    /// What one doesn't see because of the window: how far each signal goes, as a line.
    pub(super) fn outside(&self) -> Option<String> {
        if !self.has_window {
            return None;
        }
        let mut all: Vec<String> = Vec::new();
        for series in &self.series {
            for (i, track) in [&series.x, &series.y].into_iter().enumerate() {
                let text = match self.axes[i].beyond(track) {
                    [None, None] => continue,
                    [Some(end), None] | [None, Some(end)] => format!("{} to {end}", track.path),
                    [Some(low), Some(high)] => format!("{} from {low} to {high}", track.path),
                };
                if !all.contains(&text) {
                    all.push(text);
                }
            }
        }
        (!all.is_empty()).then(|| format!("outside: {}", all.join(", ")))
    }

    /// Those with markers, rulers and log entries: all paths, or if there are none, the points.
    fn marked(&self) -> Vec<&Series<'a>> {
        let mut all = self.all_with(|form| form == Form::Path);
        if all.is_empty() {
            all = self.all_with(|form| form != Form::Reference);
        }
        all.into_iter().map(|(_, series)| series).collect()
    }

    /// Where the only path starts, if one sees it. Two if the accepted one starts somewhere else.
    fn starts(&self) -> Vec<(Tone, Point)> {
        let [(_, only)] = self.all_with(|form| form == Form::Path)[..] else {
            return Vec::new();
        };
        let starts = match only.course.starts() {
            [Some(old), Some(new)] if distance(old, new) >= 1.0 => {
                vec![(Tone::Gone, old), (Tone::Fresh, new)]
            }
            [old, new] => new.or(old).map(|at| (Tone::Same, at)).into_iter().collect(),
        };
        let seen = starts
            .into_iter()
            .filter(|(_, at)| is_inside(*at, self.size));
        seen.collect()
    }

    /// The lowest and the highest number of both axes.
    pub(super) fn ends(&self) -> [[f64; 2]; 2] {
        let ends = |axis: &YAxis| [axis.low, axis.high].map(|end| end + axis.origin());
        [ends(&self.axes[0]), ends(&self.axes[1])]
    }

    /// Both signals of each path and of all points, and whether it is a path.
    pub(super) fn along(&self) -> Vec<([&Track<'a>; 2], bool)> {
        let own = self.all_with(|form| form != Form::Reference).into_iter();
        own.map(|(_, series)| ([&series.x, &series.y], series.form == Form::Path))
            .collect()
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

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::time::Duration;

    use proptest::prelude::*;

    use super::geometry::{distance, simplified};
    use super::*;
    use crate::render::{
        TermOptions, document, document_diff, interactive, terminal, terminal_diff,
    };
    use crate::representation::{Cut, Output, Representation, Row, Section};
    use crate::time::Tick;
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
            .reference("speed", "torque_limit")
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

    /// Both parts of several complex numbers, one row per tick.
    fn complex(names: &[&str], rows: &[Vec<(f64, f64)>]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let mut signal = |path: String| {
            let signal = rec.real(&path, 2);
            rec.tolerance(signal, 0.05);
            signal
        };
        let signals: Vec<_> = (names.iter())
            .map(|name| (signal(format!("{name}.re")), signal(format!("{name}.im"))))
            .collect();
        for (t, row) in (0..).zip(rows) {
            rec.tick(t);
            for (signal, value) in signals.iter().zip(row) {
                rec.set(signal.0, value.0);
                rec.set(signal.1, value.1);
            }
        }
        rec.finish()
    }

    fn count(svg: &str, class: &str) -> usize {
        svg.matches(&format!("class=\"{class}\"")).count()
    }

    /// Two paths that start together, a zero, and a limit.
    fn branches(to: f64) -> Recording {
        let rows = (0..=50).map(|t| {
            let part = f64::from(t) / 50.0;
            vec![
                (-part, to * part),
                (-part, -to * part),
                (-1.5, 0.0),
                (-2.0 * part, 2.0),
            ]
        });
        complex(&["p0", "p1", "z", "limit"], &rows.collect::<Vec<_>>())
    }

    fn of_branches() -> XyPlot {
        XyPlot::of("p0.re", "p0.im")
            .path("p1.re", "p1.im")
            .points("z.re", "z.im", Symbol::Circle)
            .reference("limit.re", "limit.im")
    }

    #[test]
    fn several_in_one_plot() {
        let w = branches(1.0);
        let marked = of_branches().marker("half", Edge::above("p0.im", 0.5));
        let svg = document(&w, &View::of(marked.clone())).text;
        let counts = ["path new", "path reference", "symbol", "way", "ring"];
        assert_eq!(
            counts.map(|class| count(&svg, class)),
            [2, 1, 1, 2, 2],
            "{svg}"
        );
        // The axes have the common part of the names.
        for text in [">re<", ">im<", ">p0<", ">p1<", ">z<", ">limit<", ">half<"] {
            assert!(svg.contains(text), "{text}: {svg}");
        }
        assert!(
            !svg.contains(">start<") && !svg.contains("outside"),
            "{svg}"
        );
        insta::assert_snapshot!(terminal(&w, &View::of(marked), &plain()));
        // Only one of the paths goes elsewhere.
        let mut rows = Vec::new();
        for t in 0..=50 {
            let part = f64::from(t) / 50.0;
            rows.push(vec![
                (-part, part),
                (-part, -1.5 * part),
                (-1.5, 0.0),
                (-2.0 * part, 2.0),
            ]);
        }
        let new = complex(&["p0", "p1", "z", "limit"], &rows);
        let svg = document_diff(&w, &new, &diff(&w, &new), &View::of(of_branches())).text;
        assert_eq!(count(&svg, "path fresh-line fresh"), 1, "{svg}");
        assert!(svg.contains("class=\"differs\" d="), "{svg}");
        assert!(!svg.contains("p0.im: differs"), "{svg}");
        // The marker is at the same time, but only on one of them in the same place.
        let marked = View::of(of_branches().marker("half", Edge::above("p0.im", 0.5)));
        let svg = document_diff(&w, &new, &diff(&w, &new), &marked).text;
        let rings = ["ring", "ring gone", "ring fresh"];
        assert_eq!(rings.map(|class| count(&svg, class)), [1, 1, 1], "{svg}");
    }

    #[test]
    fn names_of_the_axes() {
        let w = complex(
            &["a", "b"],
            &[vec![(0.0, 1.0), (2.0, 3.0)], vec![(1.0, 2.0), (4.0, 4.0)]],
        );
        let of = |plot: XyPlot| {
            let svg = document(&w, &View::of(plot)).text;
            let texts = svg
                .split("</text>")
                .filter_map(|part| part.rsplit_once('>'));
            let texts = texts.map(|(_, text)| text.to_owned());
            let is_name = |text: &String| text.starts_with(|c: char| c.is_ascii_lowercase());
            let texts = texts
                .filter(|text| is_name(text) && !text.contains("shown") && !text.contains("data"));
            texts.collect::<Vec<String>>()
        };
        assert_eq!(of(XyPlot::of("a.re", "a.im")), ["a.im", "start", "a.re"]);
        assert_eq!(
            of(XyPlot::of("a.re", "a.im").path("b.re", "b.im")),
            ["im", "a", "b", "re"]
        );
        // They have the same x.
        assert_eq!(
            of(XyPlot::of("a.re", "a.im").path("a.re", "b.im")),
            ["a.im, b.im", "a.im", "b.im", "a.re"]
        );
        assert_eq!(
            of(XyPlot::of("a.re", "a.im").reference("a.re", "b.im")),
            ["a.im", "b.im", "start", "a.re"]
        );
    }

    /// In a difference, one sees from where to where a point moved.
    #[test]
    fn points() {
        let of = |p: (f64, f64), z: (f64, f64)| complex(&["p", "z"], &[vec![p, z]]);
        let view = View::of(XyPlot::points_of("p.re", "p.im", Symbol::Cross).points(
            "z.re",
            "z.im",
            Symbol::Circle,
        ));
        let old = of((0.5, 0.5), (-0.5, -0.5));
        let svg = document(&old, &view).text;
        let counts = |svg: &str| {
            let classes = ["symbol", "symbol gone", "symbol fresh", "differs", "move"];
            classes.map(|class| {
                count(svg, class) - usize::from(class == "differs" && svg.contains(">fails<"))
            })
        };
        assert_eq!(counts(&svg), [2, 0, 0, 0, 0], "{svg}");
        let new = of((0.9, 0.5), (-0.5, -0.5));
        let changed = |new: &Recording| document_diff(&old, new, &diff(&old, new), &view).text;
        let svg = changed(&new);
        assert_eq!(counts(&svg), [1, 1, 1, 1, 1], "{svg}");
        assert!(!svg.contains("p.re: differs"), "{svg}");
        let text = terminal_diff(&old, &new, &diff(&old, &new), &view, &plain());
        insta::assert_snapshot!(text);
        // Within the tolerance, the test doesn't fail.
        let svg = changed(&of((0.54, 0.5), (-0.5, -0.5)));
        assert_eq!(counts(&svg), [1, 1, 1, 0, 0], "{svg}");
        // If one hardly sees it, a curve shows it.
        let far = |y: f64| complex(&["p", "z"], &[vec![(0.0, y), (900.0, 900.0)]]);
        let svg = document_diff(&far(0.0), &far(1.0), &diff(&far(0.0), &far(1.0)), &view).text;
        assert!(svg.contains("p.im"), "{svg}");
    }

    /// From far away to 0, and so far beside the way.
    fn from_far(aside: impl Fn(f64) -> f64) -> Recording {
        let rows = (0..=100).map(|t| {
            let y = -f64::from(100 - t) / 10.0;
            vec![(aside(y), y), (-1.0, 0.0)]
        });
        complex(&["l", "critical"], &rows.collect::<Vec<_>>())
    }

    #[test]
    fn a_window() {
        let plot = || {
            XyPlot::of("l.re", "l.im")
                .points("critical.re", "critical.im", Symbol::Cross)
                .window([-2.0, 2.0], [-2.0, 2.0])
        };
        let view = || View::of(plot());
        let old = from_far(|_| 0.0);
        let svg = document(&old, &view()).text;
        assert!(svg.contains(">outside: l.im to -10.00<"), "{svg}");
        // The plot is 320 pixels high, and the path comes from its lower end.
        assert!(
            svg.contains("class=\"path new\" d=\"M160 320L160 160\""),
            "{svg}"
        );
        assert!(terminal(&old, &view(), &plain()).contains("outside: l.im to -10.00"));
        let changed = |new: &Recording| {
            let d = diff(&old, new);
            let text = terminal_diff(&old, new, &d, &view(), &plain());
            (document_diff(&old, new, &d, &view()).text, text)
        };
        // One sees all of it.
        let (svg, text) = changed(&from_far(|y| if y > -1.5 { 1.0 } else { 0.0 }));
        assert!(svg.contains("class=\"differs\" d="), "{svg}");
        assert!(
            !svg.contains("l.re: differs") && !text.contains("l.re: differs"),
            "{text}"
        );
        assert!(count(&svg, "fresh-line") < 2, "no curves: {svg}");
        // One sees a part, or nothing of it. Then there are curves.
        for from in [-5.0, -3.0] {
            let is_off = move |y: f64| y > -6.0 && y < from + 2.0;
            let (svg, text) = changed(&from_far(|y| if is_off(y) { 1.0 } else { 0.0 }));
            assert!(
                svg.contains(">l.re<") && text.contains('━'),
                "{from}: {text}"
            );
        }
        // What happens outside has a line.
        let marked = |label: &str, at: f64| {
            let plot = plot().marker(label, Edge::above("l.im", at));
            document(&old, &View::of(plot)).text
        };
        assert!(marked("far", -5.0).contains(">far: outside<"));
        assert!(!marked("near", -1.0).contains("near: outside"));
        let ruler = plot().ruler("way", Edge::above("l.im", -5.0), Edge::above("l.im", -1.0));
        let svg = document(&old, &View::of(ruler)).text;
        assert!(svg.contains("class=\"stretch\" d=\"M160 320"), "{svg}");
    }

    #[test]
    fn what_does_not_fit_in_a_plot() {
        let w = from_far(|_| 0.0);
        let check = |plot: XyPlot| View::of(plot).check(&w).unwrap_err();
        let plot = || XyPlot::of("l.re", "l.im").window([0.0, 1.0], [0.0, 1.0]);
        assert!(check(plot().range_x(0.0, 1.0)).contains("window"));
        assert!(check(plot().path("l.re", "nothing")).contains("`nothing`"));
        let same = || drop(plot().window([1.0, 1.0], [0.0, 1.0]));
        assert!(std::panic::catch_unwind(same).is_err());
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
        assert!(svg.len() < 6200, "{}", svg.len());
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
        let view = View::of(XyPlot::of("speed", "torque").reference("speed", "most"));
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
        assert!(sizes(&svg)[0].1 > 500.0);
    }

    /// Large ones need more than one row.
    #[test]
    fn next_to_each_other() {
        let drawn = |size: [f64; 2], count: usize| {
            let plot = [["x", "y"], ["y", "x"], ["x", "x"]].iter().take(count);
            let plot = plot.fold(Plot::of(["x"]), |plot, [x, y]| plot.xy(x, y));
            let svg = document(&ellipse(size, |part| part), &View::of(plot)).text;
            let moved = svg.matches(r#"<g transform="translate("#).count();
            (svg.matches(">start<").count(), moved, sizes(&svg)[0].1)
        };
        let (wide, narrow) = ([40.0, 26.0], [10.0, 40.0]);
        let (paths, moved, one) = drawn(wide, 1);
        assert_eq!((paths, moved), (1, 0));
        let (paths, moved, two) = drawn(wide, 2);
        assert_eq!((paths, moved), (2, 1));
        assert!(two < one + 20.0);
        let (paths, moved, three) = drawn(wide, 3);
        assert_eq!((paths, moved), (3, 1));
        assert!(three > two + 300.0);
        let (paths, moved, _) = drawn(narrow, 3);
        assert_eq!((paths, moved), (3, 2));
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
            form in 0..5,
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
            // The same with other forms, and if a part is cut off.
            let paths = || XyPlot::of("x", "y").path("y", "x").reference("x", "x");
            let dots = || XyPlot::points_of("x", "y", Symbol::Dot);
            let window = |plot: XyPlot| plot.window([-4.0, 3.5], [-6.0, 2.0]);
            let plot = match form {
                0 => paths(),
                1 => dots(),
                2 => window(paths()),
                3 => window(dots()),
                _ => window(XyPlot::of("x", "y")),
            };
            let marked = plot.marker("m", Edge::change("y")).ruler("r", Edge::change("x"), Edge::change("y"));
            let own = View::of(marked);
            let drawn = document_diff(&old, &new, &d, &own).text;
            prop_assert!(!drawn.contains("NaN"), "{drawn}");
            let is_shown = drawn.contains("class=\"differs\" d=")
                || drawn.contains("class=\"differs\" x=\"-9\"")
                || drawn.contains("<line class=\"axis\"");
            prop_assert!(is_shown || d.signals.is_empty(), "{drawn}");
            let text = terminal_diff(&old, &new, &d, &own, &plain());
            prop_assert!(d.signals.is_empty() || text.contains("accepted"), "{text}");
            let _ = interactive(Some(&old), &new, &own);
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
