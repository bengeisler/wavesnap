//! Draws a path as an image.
//!
//! What has a place on the path, but doesn't get larger with it, such as a name, is in a group at that place. So the web page can
//! zoom.

use std::fmt::Write as _;

use super::geometry::{distance, is_inside};
use super::marks::{Mark, Part};
use super::{Detail, Dot, Path, Point, polar};
use crate::render::diagram::COLORS;
use crate::render::log::{Entry, number as circle};
use crate::render::markers::Tone;
use crate::render::sides::Sides;
use crate::render::svg::{CHAR, FONT, MARGIN, n, page, text, wrapped};
use crate::representation::Form;
use crate::xy::Symbol;

/// What an image shows in addition to the path itself.
pub(in crate::render) struct Around<'m> {
    pub(in crate::render) marks: &'m [Mark],
    pub(in crate::render) log: &'m [Entry],
    /// Whether there are also rows over time, which have all markers and rulers.
    pub(in crate::render) has_rows: bool,
}

/// From a polar plot to the name of the angle.
const TO_NAME: f64 = 8.0;

impl Path<'_> {
    /// How wide it is as an image, without the margin on the right.
    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    pub(in crate::render) fn width(&self) -> f64 {
        let [x, _] = self.names();
        if self.turn.is_some() {
            return self.left() + self.size[0] + TO_NAME + chars(x) + 4.0;
        }
        (self.left() + self.size[0] + 16.0).max(MARGIN + chars(x))
    }

    fn left(&self) -> f64 {
        if self.turn.is_some() {
            return MARGIN + polar::AROUND[0];
        }
        let labels = self.axes[1].ticks.iter();
        let widest = labels.map(|(_, label)| chars(label)).fold(0.0, f64::max);
        MARGIN + widest + 8.0
    }

    /// An image of its own, for a page that shows log entries elsewhere, and that can zoom.
    pub(in crate::render) fn image(&self, marks: &[Mark], has_rows: bool, sides: &Sides) -> String {
        let mut body = String::new();
        let around = Around {
            marks,
            log: &[],
            has_rows,
        };
        let width = self.width() + MARGIN;
        let bottom = self.svg(&mut body, [0.0, width], &around, Detail::PAGE);
        let styles = COLORS.to_owned() + CSS;
        page([width, bottom + 6.0], &body, &styles, None, sides)
    }

    /// What is above the plot.
    fn above(&self) -> f64 {
        let labels = self.turn.map_or(0.0, |_| polar::AROUND[1]);
        FONT + 16.0 + labels
    }

    /// Where the plot is in this image, and its size.
    pub(in crate::render) fn place(&self) -> [f64; 4] {
        [self.left(), self.above(), self.size[0], self.size[1]]
    }

    /// Draws it at `y` in an image of this `width`, and returns the y below it.
    pub(in crate::render) fn svg(
        &self,
        body: &mut String,
        [y, whole]: [f64; 2],
        around: &Around,
        detail: Detail,
    ) -> f64 {
        let [width, height] = self.size;
        let [x_name, y_name] = self.names();
        let (left, top) = (self.left(), y + self.above());
        text(body, MARGIN, y + FONT, "", y_name);
        body.push_str(r#"<g class="scale">"#);
        match self.turn {
            Some(turn) => self.polar_grid(body, [left, top], turn),
            None => self.grid(body, [left, top]),
        }
        let _ = write!(
            body,
            r#"</g><g class="plot" transform="translate({} {})">"#,
            n(left),
            n(top)
        );
        for area in self.areas(detail.thin) {
            let _ = write!(
                body,
                r#"<path class="differs" d="{}"/>"#,
                detail.closed(&area)
            );
        }
        let allowed = self.allowed(detail.thin);
        if !allowed.is_empty() {
            let d: String = allowed.iter().map(|piece| detail.closed(piece)).collect();
            let _ = write!(body, r#"<path class="tolerance" d="{d}"/>"#);
        }
        for (tone, points) in around.marks.iter().flat_map(|mark| &mark.stretches) {
            let class = with_tone("stretch", *tone);
            let d = detail.open(points);
            let _ = write!(body, r#"<path class="{class}" d="{d}"/>"#);
        }
        self.draw_lines(body, detail);
        let dots = self.dots(detail.thin);
        self.draw_dots(body, &dots, detail);
        let rest = self.texts(body, around, detail);
        body.push_str("</g>");
        let below = if self.turn.is_some() {
            // Below the label on the right.
            let x = left + width + TO_NAME;
            text(body, x, top + height / 2.0 + 22.0, "", x_name);
            top + height + polar::AROUND[1] + 8.0
        } else {
            let below = top + height + FONT + 6.0;
            let x = (left + width - chars(x_name)).max(MARGIN);
            text(body, x, below + FONT + 4.0, "", x_name);
            below + FONT + 16.0
        };
        let rest = self.outside().into_iter().chain(rest);
        rest.fold(below, |y, line| wrapped(body, MARGIN, y, whole, 4.0, &line))
    }

    fn draw_lines(&self, body: &mut String, detail: Detail) {
        for line in self.lines(detail.thin) {
            let class = match (line.tone, line.is_reference) {
                (Tone::Same, true) => "reference",
                (Tone::Same, false) => "new",
                (Tone::Gone, _) => "gone-line gone",
                (Tone::Fresh, _) => "fresh-line fresh",
            };
            let start = line.points[0];
            if line.points.iter().all(|point| *point == start) {
                let circle = format!(r#"<circle class="path {class}" r="6"/>"#);
                detail.at(body, start, &circle);
            } else {
                let d = detail.open(&line.points);
                let _ = write!(body, r#"<path class="path {class}" d="{d}"/>"#);
            }
        }
        for (tone, place, angle) in self.arrows() {
            let class = with_tone("way", tone);
            // The group has the direction, as a page moves what is new.
            let arrow = format!(
                r#"<g transform="rotate({})"><path class="{class}" d="M-4 -4L5 0L-4 4Z"/></g>"#,
                n(angle)
            );
            detail.at(body, place, &arrow);
        }
    }

    /// The single points: first how they moved, then where the test fails, then the symbols.
    fn draw_dots(&self, body: &mut String, dots: &[Dot], detail: Detail) {
        /// From the middle of a symbol to the line.
        const GAP: f64 = 8.0;
        for [a, b] in self.moves() {
            let length = distance(a, b);
            if length > 2.0 * GAP {
                let part = GAP / length;
                let at = |from: Point, to: Point| {
                    (
                        from.0 + part * (to.0 - from.0),
                        from.1 + part * (to.1 - from.1),
                    )
                };
                let d = detail.open(&[at(a, b), at(b, a)]);
                let _ = write!(body, r#"<path class="move" d="{d}"/>"#);
            }
        }
        for dot in dots.iter().filter(|dot| dot.fails) {
            let class = with_tone("differs", dot.tone).replace(" fresh", "");
            let rect = format!(r#"<rect class="{class}" x="-9" y="-9" width="18" height="18"/>"#);
            detail.at(body, dot.place, &rect);
        }
        for dot in dots {
            let class = with_tone("symbol", dot.tone);
            let symbol = match dot.symbol {
                Symbol::Cross => {
                    format!(r#"<path class="{class}" d="M-4.5 -4.5L4.5 4.5M-4.5 4.5L4.5 -4.5"/>"#)
                }
                Symbol::Circle => format!(r#"<circle class="{class}" r="4.5"/>"#),
                Symbol::Dot => format!(r#"<circle class="{class} full" r="2"/>"#),
            };
            detail.at(body, dot.place, &symbol);
        }
    }

    /// Lines at round values with their labels, and at 0.
    fn grid(&self, body: &mut String, [left, top]: [f64; 2]) {
        let [width, height] = self.size;
        let mut taken: Vec<[f64; 2]> = Vec::new();
        for (x, label) in self.labels(0) {
            let half = chars(&label) / 2.0;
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
                text(
                    body,
                    left - 8.0 - chars(&label),
                    top + y + 4.0,
                    "muted",
                    &label,
                );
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

    /// The directions: in two places if there is only one path, which aren't the same ones if it comes back the same way. Otherwise
    /// in one place of each.
    fn arrows(&self) -> Vec<(Tone, Point, f64)> {
        let paths = self.all_with(|form| form == Form::Path);
        let parts: &[f64] = if paths.len() == 1 {
            &[0.3, 0.65]
        } else {
            &[0.6]
        };
        let arrows = paths.iter().flat_map(|(i, _)| self.arrows_of(*i, parts));
        arrows.collect()
    }

    fn arrows_of(&self, series: usize, parts: &[f64]) -> Vec<(Tone, Point, f64)> {
        let own = || {
            let lines = self.lines.iter().filter(|line| line.series == series);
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
            for place in parts.iter().map(|part| part * length) {
                if before <= place && place < after {
                    let part = (place - before) / (after - before);
                    let at = (a.0 + part * (b.0 - a.0), a.1 + part * (b.1 - a.1));
                    arrows.push((tone, at, (b.1 - a.1).atan2(b.0 - a.0).to_degrees()));
                }
            }
            before = after;
        }
        arrows
    }

    /// Where there could be room for the name of a line or of points, the best place first.
    fn places_of_name(&self, series: usize, only: Option<Tone>) -> Vec<Point> {
        let is_here = |tone: Tone| tone == Tone::Same || only.is_none_or(|only| only == tone);
        let mut lines = self.lines.iter().filter(|line| is_here(line.tone));
        if let Some(line) = lines.rfind(|line| line.series == series) {
            let last = line.points.len().saturating_sub(1);
            // At its end, or where there is more room.
            let places = [4, 0, 3, 1, 2].map(|k| line.points.get(last * k / 4).copied());
            return places.into_iter().flatten().collect();
        }
        let mut dots = self.dots.iter().filter(|dot| is_here(dot.tone));
        let dot = dots.rfind(|dot| dot.series == series);
        dot.map(|dot| dot.place).into_iter().collect()
    }

    /// The names of all lines and points that one sees, and whether it is a line. `only`: if only one of the recordings is there.
    pub(in crate::render) fn named(
        &self,
        only: Option<Tone>,
    ) -> impl Iterator<Item = (&str, Vec<Point>, bool)> {
        let all = self.series.iter().enumerate();
        all.filter_map(move |(i, series)| {
            let places = self.places_of_name(i, only);
            let is_line = !matches!(series.form, Form::Points(_));
            (!places.is_empty()).then_some((series.name.as_deref()?, places, is_line))
        })
    }

    /// The names of all lines, where the path starts, and markers, rulers and log entries. Returns lines about what has no room.
    fn texts(&self, body: &mut String, around: &Around, detail: Detail) -> Vec<String> {
        let mut room = Room::new(self);
        for (name, places, is_line) in self.named(None) {
            room.write(body, &places, name, is_line, detail);
        }
        let starts = self.starts();
        for place in around.marks.iter().flat_map(|mark| &mark.places) {
            room.dots.push(place.1);
        }
        // One name is enough if they are close to each other.
        let is_far = |ends: &[(Tone, Point)]| distance(ends[0].1, ends[1].1) >= 24.0;
        let from = usize::from(!starts.windows(2).all(is_far));
        for (_, start) in &starts[from..] {
            room.write(body, &[*start], "start", true, detail);
        }
        for (tone, start) in starts {
            let class = with_tone("start", tone);
            detail.at(
                body,
                start,
                &format!(r#"<circle class="{class}" r="3.5"/>"#),
            );
        }
        let mut rest = Vec::new();
        for mark in around.marks {
            let gone = mark.places.iter().filter(|(tone, _)| *tone == Tone::Gone);
            let others = mark.places.iter().filter(|(tone, _)| *tone != Tone::Gone);
            for (tone, place) in gone.chain(others) {
                let class = with_tone("ring", *tone);
                // If both are in the same place, one sees the accepted one around the new one.
                let r = if *tone == Tone::Gone { 6 } else { 4 };
                detail.at(
                    body,
                    *place,
                    &format!(r#"<circle class="{class}" r="{r}"/>"#),
                );
            }
            let has_room: Vec<bool> = (mark.texts.iter())
                .map(|text| {
                    mark.has_few() && room.write_parts(body, &text.near, &text.parts, detail)
                })
                .collect();
            rest.extend(mark.rest(|i| !has_room[i]).filter(|_| !around.has_rows));
        }
        // One of the paths is enough.
        let first = self.marked().into_iter().next();
        for (i, entry) in around.log.iter().enumerate() {
            let both = match (entry.old, entry.new) {
                (old, new) if !entry.differs() => [(None, ""), (new.or(old), "blue")],
                (old, new) => [(old, "gone"), (new, "fresh")],
            };
            for (k, (tick, class)) in both.into_iter().enumerate() {
                let place = tick.and_then(|tick| first?.course.at(tick, k == 0));
                if let Some(place) = place.filter(|at| is_inside(*at, self.size)) {
                    let mut number = String::new();
                    circle(&mut number, class, 0.0, 0.0, i + 1);
                    detail.at(body, place, &number);
                }
            }
        }
        rest
    }
}

/// Where there is room for texts: no line goes through them.
struct Room {
    /// Points of all lines and texts.
    dots: Vec<Point>,
    size: [f64; 2],
}

impl Room {
    fn new(path: &Path) -> Self {
        let mut dots: Vec<Point> = Vec::new();
        let lines = path.lines.iter().flat_map(|line| line.points.windows(2));
        let lines = lines.map(|ends| [ends[0], ends[1]]);
        for [a, b] in lines.chain(path.moves()) {
            let steps = (distance(a, b) / 6.0).ceil().clamp(1.0, 200.0);
            let mut step = 0.0;
            while step <= steps {
                let part = step / steps;
                dots.push((a.0 + part * (b.0 - a.0), a.1 + part * (b.1 - a.1)));
                step += 1.0;
            }
        }
        for dot in &path.dots {
            let (x, y) = dot.place;
            dots.extend([(x - 4.0, y), (x, y), (x + 4.0, y)]);
        }
        if path.turn.is_some() {
            let labels = path.ring_labels().into_iter();
            dots.extend(labels.map(|((x, y), _)| (x, y + 2.0)));
        }
        Self {
            dots,
            size: path.size,
        }
    }

    /// How many points are in a text that starts at `left` and stands on `base`. Very many if it isn't in the plot.
    fn hits(&self, (left, base): Point, width: f64) -> usize {
        let [right, bottom] = self.size;
        let is_outside = left < 0.0 || left + width > right + 12.0 || base < FONT || base > bottom;
        let is_in = |(x, y): &&Point| {
            (left - 2.0..left + width + 2.0).contains(x) && (base - FONT..base + 3.0).contains(y)
        };
        self.dots.iter().filter(is_in).count() + if is_outside { 1000 } else { 0 }
    }

    fn take(&mut self, (left, base): Point, width: f64) {
        let mut x = left;
        while x < left + width {
            self.dots.push((x, base - 4.0));
            x += 6.0;
        }
        self.dots.push((left + width, base - 4.0));
    }

    /// Writes a text next to the first of these places where it covers the least. If it isn't `needed`, only where it covers
    /// nothing.
    fn write(
        &mut self,
        body: &mut String,
        places: &[Point],
        label: &str,
        is_needed: bool,
        detail: Detail,
    ) {
        let width = chars(label);
        let corners = |&(x, y): &Point| {
            [
                (x + 8.0, y - 8.0),
                (x + 8.0, y + FONT + 6.0),
                (x - 8.0 - width, y - 8.0),
                (x - 8.0 - width, y + FONT + 6.0),
            ]
            .map(|corner| ((x, y), corner))
        };
        let best =
            (places.iter().flat_map(corners)).min_by_key(|(_, corner)| self.hits(*corner, width));
        let best = best.filter(|(_, corner)| is_needed || self.hits(*corner, width) == 0);
        if let Some((place, corner)) = best {
            let (x, y) = place;
            let mut own = String::new();
            text(&mut own, corner.0 - x, corner.1 - y, "muted", label);
            detail.at(body, place, &own);
            // So that two names don't look like one.
            self.take((corner.0 - CHAR, corner.1), width + 2.0 * CHAR);
        }
    }

    /// Writes a text near one of these places, if there is room for it.
    fn write_parts(
        &mut self,
        body: &mut String,
        near: &[(Tone, Point)],
        parts: &[Part],
        detail: Detail,
    ) -> bool {
        let widths: f64 = parts.iter().map(|part| chars(&part.text) + CHAR).sum();
        let width = widths - CHAR;
        let around = |(x, y): Point| {
            let middle = x - width / 2.0;
            [
                (x + 8.0, y - 9.0),
                (middle, y + FONT + 7.0),
                (middle, y - 9.0),
                (x + 10.0, y + 4.0),
                (x - 10.0 - width, y + 4.0),
                (x + 8.0, y + FONT + 7.0),
                (x - 8.0 - width, y - 9.0),
                (x - 8.0 - width, y + FONT + 7.0),
            ]
        };
        let mut all = near
            .iter()
            .flat_map(|(_, place)| around(*place).map(|at| (*place, at)));
        let Some((place, at)) = all.find(|(_, at)| self.hits(*at, width) == 0) else {
            return false;
        };
        let (mut own, mut x) = (String::new(), at.0 - place.0);
        for part in parts {
            let class = match part.tone {
                Tone::Same => "",
                Tone::Gone => "gone struck",
                Tone::Fresh => "fresh",
            };
            text(&mut own, x, at.1 - place.1, class, &part.text);
            x += chars(&part.text) + CHAR;
        }
        detail.at(body, place, &own);
        self.take(at, width);
        true
    }
}

impl Detail {
    /// Something at a place, which stays as large as it is.
    fn at(self, body: &mut String, (x, y): Point, what: &str) {
        let (x, y) = (self.number(x), self.number(y));
        let _ = write!(
            body,
            r#"<g class="at" transform="translate({x} {y})">{what}</g>"#
        );
    }

    fn number(self, x: f64) -> String {
        if self.is_exact {
            let text = format!("{x:.3}");
            let text = text.trim_end_matches('0').trim_end_matches('.');
            if text == "-0" { "0" } else { text }.to_owned()
        } else {
            n(x)
        }
    }

    fn open(self, points: &[Point]) -> String {
        let mut d = String::new();
        for (i, (x, y)) in points.iter().enumerate() {
            let sign = if i == 0 { 'M' } else { 'L' };
            let _ = write!(d, "{sign}{} {}", self.number(*x), self.number(*y));
        }
        d
    }

    fn closed(self, points: &[Point]) -> String {
        self.open(points) + "Z"
    }
}

#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn chars(text: &str) -> f64 {
    text.chars().count() as f64 * CHAR
}

fn with_tone(class: &str, tone: Tone) -> String {
    match tone {
        Tone::Same => class.to_owned(),
        Tone::Gone => format!("{class} gone"),
        Tone::Fresh => format!("{class} fresh"),
    }
}

/// The styles of a path.
pub(in crate::render) const CSS: &str = "\
.wavesnap .symbol{fill:none;stroke:var(--ws-data);stroke-width:1.7}.wavesnap .symbol.gone{fill:none;stroke:var(--ws-gone)}\
.wavesnap .symbol.fresh{fill:none;stroke:var(--ws-fresh)}.wavesnap .symbol.full{fill:var(--ws-data);stroke:none}\
.wavesnap .symbol.full.gone{fill:var(--ws-gone)}.wavesnap .symbol.full.fresh{fill:var(--ws-fresh)}\
.wavesnap .move{fill:none;stroke:var(--ws-muted);stroke-width:1}\
.wavesnap .path{stroke-width:1.5;stroke-linejoin:round}.wavesnap path.path.gone-line{stroke-dasharray:4 3}.wavesnap .path.reference,.wavesnap .reference{fill:none;stroke:var(--ws-muted);stroke-width:1;stroke-opacity:.7}\
.wavesnap .path.gone,.wavesnap .path.fresh{fill:none}.wavesnap .zero{stroke-opacity:.5}\
.wavesnap path.way{fill:var(--ws-data)}.wavesnap path.way.fresh{fill:var(--ws-fresh)}.wavesnap .start{fill:var(--ws-fg);stroke:none}\
.wavesnap .start.gone{fill:var(--ws-gone)}.wavesnap .start.fresh{fill:var(--ws-fresh)}\
.wavesnap .stretch{fill:none;stroke:var(--ws-fg);stroke-width:9;stroke-opacity:.2;stroke-linejoin:round}\
.wavesnap .stretch.gone{fill:none;stroke:var(--ws-gone);stroke-opacity:.3}.wavesnap .stretch.fresh{fill:none;stroke:var(--ws-fresh);stroke-opacity:.3}\
.wavesnap .ring{fill:var(--ws-bg);stroke:var(--ws-fg);stroke-width:2}.wavesnap .ring.gone{fill:var(--ws-bg);stroke:var(--ws-gone)}\
.wavesnap .ring.fresh{fill:var(--ws-bg);stroke:var(--ws-fresh)}";
