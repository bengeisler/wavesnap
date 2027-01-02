//! Values that stand alone: each is a line from 0 up or down to a point, and nothing joins them.
//!
//! In a diff, both values are at the same place. Up to where they are equal, the line has the color of what both have. Only the rest is
//! gone or new.

use std::fmt::Write as _;

use super::{Frame, PlotSpec, Style, background, n};
use crate::render::layout::Column;
use crate::render::plot::{column_in, start_of, starts_sample};

pub(super) const STYLES: &str = "\
.wavesnap .stem{stroke-width:2}.wavesnap .tip{stroke-width:6;stroke-linecap:round;stroke-dasharray:none}";

/// Points need at least this width for each value, or else they cover each other. Lines are thin below the second one.
const ROOM_FOR_TIPS: f64 = 8.0;
const ROOM_FOR_LINES: f64 = 4.0;

/// What is drawn in one color.
struct Layer {
    class: &'static str,
    /// Where there are values, a thin line at 0, from left to right.
    base: Vec<[f64; 2]>,
    /// `[x, top, bottom]`
    lines: Vec<[f64; 3]>,
    tips: Vec<[f64; 2]>,
}

impl Layer {
    fn new(class: &'static str) -> Self {
        Self {
            class,
            base: Vec::new(),
            lines: Vec::new(),
            tips: Vec::new(),
        }
    }

    fn line(&mut self, x: f64, from: f64, to: f64) {
        let [top, bottom] = [from.min(to), from.max(to)];
        match self.lines.last_mut() {
            _ if top >= bottom => {}
            // Several in one place are one line.
            Some(last) if last[0] >= x => {
                *last = [last[0], last[1].min(top), last[2].max(bottom)];
            }
            _ => self.lines.push([x, top, bottom]),
        }
    }

    fn base(&mut self, from: f64, to: f64) {
        match self.base.last_mut() {
            Some(last) if last[1] >= from - 1e-6 => last[1] = to,
            _ => self.base.push([from, to]),
        }
    }

    fn draw(&self, body: &mut String, zero: f64, room: f64) {
        let Self { class, .. } = self;
        let base = self.base.iter();
        let base = base.map(|[from, to]| format!("M{} {}H{}", n(*from), n(zero), n(*to)));
        let base: String = base.collect();
        if !base.is_empty() {
            let class = if *class == "new" { "axis" } else { class };
            let _ = write!(body, r#"<path class="{class}" d="{base}"/>"#);
        }
        let mut path = |kind: &str, d: String| {
            if !d.is_empty() {
                let _ = write!(body, r#"<path class="{class}{kind}" d="{d}"/>"#);
            }
        };
        let lines = self.lines.iter();
        let lines = lines.map(|[x, top, bottom]| format!("M{} {}V{}", n(*x), n(*bottom), n(*top)));
        let kind = if room < ROOM_FOR_LINES { "" } else { " stem" };
        path(kind, lines.collect());
        if room >= ROOM_FOR_TIPS {
            let tips = self.tips.iter();
            let tips = tips.map(|[x, y]| format!("M{} {}h0", n(*x), n(*y)));
            path(" tip", tips.collect());
        }
    }
}

/// The width that one tick has.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn room(frame: &Frame) -> f64 {
    let columns = frame.columns;
    let is_start = |c: &Column| matches!(c, Column::Tick { first: true, .. });
    let first = columns.iter().position(is_start).unwrap_or(0);
    let rest = columns.get(first + 1..).unwrap_or_default();
    let count = (rest.iter().position(starts_sample)).unwrap_or(rest.len()) + 1;
    count as f64 * frame.column_width
}

/// Each column with a value: its index, and where the value stands.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn places<'a>(frame: &Frame<'a>) -> impl Iterator<Item = (&'a Column, f64)> + use<'a> {
    let Frame {
        columns,
        column_width,
        plot_x,
        ..
    } = *frame;
    (columns.iter().enumerate())
        .filter(|(_, column)| starts_sample(column))
        .map(move |(i, column)| {
            let x = plot_x + i as f64 * column_width;
            // Of values that are closer than a pixel, one sees only the longest line.
            let is_close = column_width < 1.0;
            (column, if is_close { x.floor() } else { x })
        })
}

pub(super) fn draw(
    body: &mut String,
    frame: &Frame,
    spec: &PlotSpec,
    differs: impl Fn(&Column) -> bool,
    y_of: impl Fn(f64) -> f64,
) {
    let Some((side, _)) = spec.curves.first() else {
        return;
    };
    let Some(zero) = (spec.axis.position(side.decl(), &side.zero())).map(&y_of) else {
        return;
    };
    let room = room(frame);
    let y_at = |i: usize, column: &Column| {
        let (side, _) = spec.curves.get(i)?;
        let value = side.value(column)?;
        spec.axis.position(side.decl(), value).map(&y_of)
    };
    let mut same = Layer::new("new");
    let (mut gone, mut fresh) = (Layer::new("gone-line"), Layer::new("fresh-line"));
    let end = frame.plot_x + columns_width(frame);
    for (column, x) in places(frame) {
        let to = (x + width_of(frame, column, room)).min(end);
        let differs = differs(column);
        if let [(_, style)] = spec.curves[..] {
            let Some(y) = y_at(0, column) else {
                continue;
            };
            let layer = match style {
                Style::Gone => &mut gone,
                Style::Fresh => &mut fresh,
                Style::Old if differs => &mut gone,
                Style::New if differs => &mut fresh,
                _ => &mut same,
            };
            layer.add(x, to, zero, y);
            continue;
        }
        match (y_at(0, column), y_at(1, column)) {
            (None, None) => {}
            (Some(old), None) => gone.add(x, to, zero, old),
            (None, Some(new)) => fresh.add(x, to, zero, new),
            (Some(old), Some(new)) if !differs => {
                // With names, both are drawn also if the tolerance allows that they aren't the same.
                same.add(x, to, zero, old);
                same.add(x, to, zero, new);
            }
            (Some(old), Some(new)) => {
                same.base(x, to);
                // Up to where both are the same.
                let both = if (old < zero) == (new < zero) {
                    if (old - zero).abs() < (new - zero).abs() {
                        old
                    } else {
                        new
                    }
                } else {
                    zero
                };
                same.line(x, zero, both);
                for (layer, y) in [(&mut gone, old), (&mut fresh, new)] {
                    layer.line(x, both, y);
                    layer.tip(x, zero, y);
                }
            }
        }
    }
    for layer in [same, gone, fresh] {
        layer.draw(body, zero, room);
    }
}

impl Layer {
    /// A whole value.
    fn add(&mut self, x: f64, to: f64, zero: f64, y: f64) {
        self.base(x, to);
        self.line(x, zero, y);
        self.tip(x, zero, y);
    }

    fn tip(&mut self, x: f64, zero: f64, y: f64) {
        // Or else a spectrum would be full of points that say nothing.
        if (y - zero).abs() > 1e-6 && self.tips.last() != Some(&[x, y]) {
            self.tips.push([x, y]);
        }
    }
}

#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn columns_width(frame: &Frame) -> f64 {
    frame.columns.len() as f64 * frame.column_width
}

/// From the start of a value to the next one.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn width_of(frame: &Frame, column: &Column, room: f64) -> f64 {
    match column {
        Column::Gap { .. } => super::GAP_WIDTH as f64 * frame.column_width,
        Column::Tick { .. } => room,
    }
}

/// What the tolerance allows: a box around each accepted value that isn't the same in both, or around each value of a difference.
pub(super) fn tolerance(
    body: &mut String,
    frame: &Frame,
    spec: &PlotSpec,
    y_of: impl Fn(f64) -> f64,
) {
    let Some(allowed) = &spec.tolerance else {
        return;
    };
    let room = room(frame);
    let end = frame.plot_x + columns_width(frame);
    for (column, x) in places(frame) {
        if !spec.is_difference && !column_in(column, &spec.apart) {
            continue;
        }
        if let Some((low, high)) = spec.axis.tolerated(allowed, start_of(column)) {
            let (top, bottom) = (y_of(high), y_of(low));
            let ends = [x - room * 0.36, x + room * 0.36].map(|x| x.clamp(frame.plot_x, end));
            background(body, "tolerance", ends, [top, bottom - top]);
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use crate::render::{TermOptions, document, document_diff, document_pair, terminal_diff};
    use crate::{Interpolation, Plot, Recorder, Recording, Timebase, View, diff};

    fn values(values: &[Option<i32>], tolerance: i32) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let signal = rec.int::<i32>("a");
        if tolerance > 0 {
            rec.tolerance(signal, tolerance);
        }
        for (t, value) in values.iter().enumerate() {
            rec.tick(t as u64);
            match value {
                Some(value) => rec.set(signal, *value),
                None => rec.set_undefined(signal),
            }
        }
        rec.finish()
    }

    fn view() -> View {
        View::of(Plot::all().interpolation("a", Interpolation::Stem))
    }

    /// How many lines each class has in a difference: what is the same, gone and new.
    fn stems(old: i32, new: i32) -> [usize; 3] {
        let [old, new] = [old, new].map(|value| values(&[Some(0), Some(value), Some(0)], 0));
        let svg = document_diff(&old, &new, &diff(&old, &new), &view()).text;
        ["new", "gone-line", "fresh-line"].map(|class| {
            let (_, path) = svg
                .split_once(&format!(r#"class="{class} stem" d=""#))
                .unwrap_or_default();
            path.split('"')
                .next()
                .unwrap_or_default()
                .matches('M')
                .count()
        })
    }

    #[test]
    fn only_what_differs_has_a_color() {
        assert_eq!(stems(5, 5), [1, 0, 0]);
        assert_eq!(stems(5, 8), [1, 0, 1]);
        assert_eq!(stems(8, 5), [1, 1, 0]);
        assert_eq!(stems(-8, -5), [1, 1, 0]);
        assert_eq!(stems(5, -5), [0, 1, 1]);
        assert_eq!(stems(0, 5), [0, 0, 1]);
        assert_eq!(stems(5, 0), [0, 1, 0]);
    }

    #[test]
    fn the_axis_has_a_zero() {
        let svg = document(&values(&[Some(7), Some(9)], 0), &view()).text;
        assert!(svg.contains(">0</text>"), "{svg}");
        // Also if the view wants another part.
        let plot = Plot::all().interpolation("a", Interpolation::Stem);
        let view = View::of(plot.range("a", 5.0, 10.0));
        let svg = document(&values(&[Some(7), Some(9)], 0), &view).text;
        assert!(svg.contains(">0</text>"), "{svg}");
    }

    #[test]
    fn a_tolerance_is_only_around_what_differs() {
        let (old, new) = (
            values(&[Some(100), Some(20)], 5),
            values(&[Some(100), Some(22)], 5),
        );
        let svg = document_diff(&old, &new, &diff(&old, &new), &view()).text;
        let boxes = svg.matches(r#"<rect class="tolerance" x="#).count();
        // One is in the legend.
        assert_eq!(boxes, 2, "{svg}");
        // So the axis doesn't go up to 105.
        assert!(
            !svg.contains(">110</text>") && !svg.contains(">150</text>"),
            "{svg}"
        );
    }

    #[test]
    fn with_names_both_have_their_color() {
        let (a, b) = (values(&[Some(5)], 0), values(&[Some(8)], 0));
        let svg = document_pair(("measured", &a), ("simulated", &b), &view()).text;
        for class in [
            "new stem",
            "fresh-line stem",
            "gone-line tip",
            "fresh-line tip",
        ] {
            assert!(
                svg.contains(&format!(r#"class="{class}""#)),
                "{class}: {svg}"
            );
        }
    }

    #[test]
    fn in_the_terminal_what_is_gone_is_red() {
        let opts = TermOptions::default().width(60).color(true);
        let lines = |old, new| {
            let [old, new] = [old, new].map(|v| values(&[Some(0), Some(v), Some(0), Some(80)], 0));
            terminal_diff(&old, &new, &diff(&old, &new), &view(), &opts)
        };
        let (red, green) = ("\u{1b}[31m", "\u{1b}[32m");
        let falls = lines(80, 5);
        assert!(falls.contains(red) && !falls.contains(green), "{falls}");
        let rises = lines(5, 80);
        assert!(rises.contains(green) && !rises.contains(red), "{rises}");
    }

    proptest! {
        /// A different value is there, however small it is next to the others.
        #[test]
        fn what_differs_is_drawn_or_named(
            old in prop::collection::vec(prop::option::of(-50..50), 1..40),
            at in any::<prop::sample::Index>(),
            value in -50..50,
        ) {
            let mut new = old.clone();
            let at = at.index(new.len());
            prop_assume!(new[at] != Some(value));
            new[at] = Some(value);
            let (old, new) = (values(&old, 0), values(&new, 0));
            let svg = document_diff(&old, &new, &diff(&old, &new), &view()).text;
            prop_assert!(svg.contains(r#"<rect class="differs"#), "{}", svg);
            prop_assert!(svg.contains("gone-line") || svg.contains("fresh-line"), "{}", svg);
        }
    }
}
