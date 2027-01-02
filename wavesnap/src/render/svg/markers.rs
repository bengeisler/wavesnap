//! Markers and rulers in an image: a line from the curve to a bracket, which has its time in it, or below it at a
//! line if it is too short.
//!
//! The name stands on the left, like that of a signal. A long one is a box with text below the brackets.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{CHAR, FONT, Frame, MARGIN, PAD, PlotSpec, Style, n, plot_height, text, wrap};
use crate::annotation::Stretch;
use crate::render::markers::{Marker, Measure, Run, Tone, places};
use crate::render::plot::{Track, column_of, start_of, ticks_of};
use crate::time::Tick;

/// From the plot to the bracket.
const ABOVE: f64 = 12.0;
/// From a bracket, or the last text below it, to the next one.
const NEXT_RUN: f64 = 20.0;
/// Of a row of times below a bracket, and from the bracket to the first one.
const ROW: f64 = 15.0;
const TO_ROWS: f64 = 5.0;
/// From the line of a time below a bracket to the time.
const NEXT_TO: f64 = 5.0;
/// Around a time in its bracket, on each side.
const AROUND: f64 = 4.0;
/// From the last bracket to the first line of a long name.
const TEXT: f64 = 24.0;
/// Between lines of text.
const LINE: f64 = 16.0;
/// To what is below.
const BELOW: f64 = 10.0;
/// Around the text in its box.
const BOX: f64 = 6.0;
/// If brackets are closer than this, there are bars instead, and no lines.
const DENSE: f64 = 6.0;
/// The text has at least this room, also in characters.
const MIN_LINE: usize = 20;

pub(super) const STYLES: &str = "\
.wavesnap .explains{fill:var(--ws-data);fill-opacity:.1}.wavesnap .dot{fill:var(--ws-data)}.wavesnap .bar{fill:var(--ws-fg)}\
.wavesnap .guide.gone{stroke:var(--ws-gone)}.wavesnap .guide.fresh{stroke:var(--ws-fresh)}\
.wavesnap .ruler.gone{stroke:var(--ws-gone);stroke-dasharray:4 3}.wavesnap .ruler.fresh{stroke:var(--ws-fresh)}\
.wavesnap .ruler.tip{fill:none;stroke-dasharray:none}";

/// Where lines must not go through.
#[derive(Debug, Clone, Copy)]
pub(in crate::render) struct Rect {
    pub(in crate::render) x: (f64, f64),
    pub(in crate::render) y: (f64, f64),
}

/// A vertical line from one y down to another, with gaps where something else is.
pub(super) fn line_around(x: f64, from: f64, to: f64, taken: &[Rect]) -> String {
    let mut ys: Vec<(f64, f64)> = (taken.iter())
        .filter(|rect| rect.x.0 - 1.0 < x && x < rect.x.1 + 1.0)
        .map(|rect| rect.y)
        .collect();
    ys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut d = String::new();
    let mut y = from;
    for (top, bottom) in ys.into_iter().chain([(to, to)]) {
        let end = top.min(to);
        if end > y {
            let _ = write!(d, "M{} {}V{}", n(x), n(y), n(end));
        }
        y = y.max(bottom);
    }
    d
}

/// A marker with its place.
struct Place<'a> {
    marker: &'a Marker,
    y: f64,
    rows: Vec<Row<'a>>,
    /// A name that is too long for the left, with the baseline of its first line.
    words: Option<(f64, Vec<String>)>,
}

/// The brackets of a recording at a height. In a diff, those of the new one that are only there: those that both
/// have are in the row of the accepted one.
struct Row<'a> {
    y: f64,
    run: &'a Run,
    pieces: Vec<(&'a Measure, Piece)>,
    times: Vec<Time<'a>>,
}

/// The time of a bracket.
struct Time<'a> {
    /// Where the text starts.
    x: f64,
    text: &'a str,
    class: &'static str,
    /// In the bracket, or else its line and its row.
    outside: Option<(f64, usize)>,
}

impl<'a> Row<'a> {
    fn new(run: &'a Run, is_second: bool, frame: &Frame, y: f64) -> Self {
        let pieces: Vec<(&Measure, Piece)> = (run.measures.iter())
            .filter(|measure| !is_second || !measure.is_shared)
            .filter_map(|measure| Some((measure, Piece::new(&measure.stretch, frame)?)))
            .collect();
        let times = if is_dense(&pieces) {
            Vec::new()
        } else {
            times(&pieces, run.tone, frame)
        };
        Self {
            y,
            run,
            pieces,
            times,
        }
    }

    /// The baseline of the last text.
    #[allow(clippy::cast_precision_loss, reason = "a few rows")]
    fn bottom(&self) -> f64 {
        let rows = self.times.iter().filter_map(|time| time.outside);
        let count = rows.map(|(_, row)| row + 1).max().unwrap_or(0);
        self.y
            + if count == 0 {
                0.0
            } else {
                TO_ROWS + count as f64 * ROW
            }
    }

    /// The baseline of a time.
    #[allow(clippy::cast_precision_loss, reason = "a few rows")]
    fn base(&self, time: &Time) -> f64 {
        match time.outside {
            None => self.y + 4.0,
            Some((_, row)) => self.y + TO_ROWS + (row + 1) as f64 * ROW - 2.0,
        }
    }
}

/// The class of what a recording has, or both of them.
fn class_of(measure: &Measure, tone: Tone) -> &'static str {
    match tone {
        _ if measure.is_shared => "",
        Tone::Same => "",
        Tone::Gone => "gone",
        Tone::Fresh => "fresh",
    }
}

/// The times of these brackets: in them if they are long enough, with the unit if there is room for it. Others are
/// below, unless there are too many.
fn times<'a>(pieces: &[(&'a Measure, Piece)], tone: Tone, frame: &Frame) -> Vec<Time<'a>> {
    let mut inside = Vec::new();
    let mut others = Vec::new();
    for (measure, piece) in pieces
        .iter()
        .filter(|(measure, _)| !measure.time.is_empty())
    {
        let [from, to] = piece.x;
        let middle = f64::midpoint(from, to);
        let class = class_of(measure, tone);
        let fitting = [&measure.time, &measure.number];
        let fitting = fitting
            .into_iter()
            .find(|text| width(text) + 2.0 * AROUND + 4.0 <= to - from);
        match fitting {
            Some(text) => inside.push(Time {
                x: middle - width(text) / 2.0,
                text,
                class,
                outside: None,
            }),
            None => others.push((middle, *measure, class)),
        }
    }
    let bounds = [frame.plot_x, frame.width - 2.0];
    let of = |text: fn(&Measure) -> &str| {
        let texts: Vec<(f64, f64)> = (others.iter())
            .map(|(x, measure, _)| (*x, NEXT_TO + width(text(measure)) + 3.0))
            .collect();
        let found = places(&texts, bounds);
        let times = (others.iter().zip(found)).filter_map(|((x, measure, class), place)| {
            let (row, is_left) = place?;
            let text = text(measure);
            Some(Time {
                x: if is_left {
                    x - NEXT_TO - width(text)
                } else {
                    x + NEXT_TO
                },
                text,
                class,
                outside: Some((*x, row)),
            })
        });
        times.collect::<Vec<_>>()
    };
    let with_unit = of(|measure| &measure.time);
    let without = of(|measure| &measure.number);
    inside.extend(if with_unit.len() < without.len() {
        without
    } else {
        with_unit
    });
    inside
}

#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn width(text: &str) -> f64 {
    chars(text) as f64 * CHAR
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// The class of a run, with a space in front.
fn class(tone: Tone) -> &'static str {
    match tone {
        Tone::Same => "",
        Tone::Gone => " gone",
        Tone::Fresh => " fresh",
    }
}

/// A plot, and where it is.
pub(super) struct Placed<'a> {
    spec: &'a PlotSpec<'a>,
    /// The signal of its track.
    track: &'a str,
    y: f64,
}

impl Placed<'_> {
    /// Where the curve of `path` is at `tick`, or at `instead` if it has straight lines.
    fn on_curve(&self, path: &str, tone: Tone, tick: Tick, instead: Tick) -> Option<f64> {
        let references = self.spec.references.iter().flat_map(|r| &r.curves);
        let mut sides = (self.spec.curves.iter().chain(references)).filter(|(side, style)| {
            let is_old = matches!(style, Style::Old | Style::Gone);
            side.decl().path.as_str() == path && is_old == (tone == Tone::Gone)
        });
        let (side, _) = sides.next()?;
        let is_linear = side.look.is_linear();
        let value = side.value_at(if is_linear { instead } else { tick })?;
        if let Some(band) = &self.spec.band {
            return Some(self.y + PAD + band.middle(tone == Tone::Gone));
        }
        let position = self.spec.axis.position(side.decl(), value)?;
        let height = plot_height(self.spec);
        Some(self.y + PAD + (1.0 - self.spec.axis.fraction(position)) * height)
    }

    /// The text below the plot.
    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    fn legend(&self, frame: &Frame, bottom: f64) -> Option<Rect> {
        let longest = self
            .spec
            .axis
            .legend
            .iter()
            .map(|entry| chars(entry))
            .max()?;
        let top = self.y + plot_height(self.spec) + 2.0 * PAD;
        Some(Rect {
            x: (frame.plot_x, frame.plot_x + longest as f64 * CHAR),
            y: (top, bottom),
        })
    }
}

/// All markers of an image with their places, which are known before those of the curves below.
pub(in crate::render) struct Markers<'a> {
    placed: Vec<Place<'a>>,
    plots: Vec<Placed<'a>>,
    pub(super) taken: Vec<Rect>,
}

impl<'a> Markers<'a> {
    pub(in crate::render) fn new() -> Self {
        Self {
            placed: Vec::new(),
            plots: Vec::new(),
            taken: Vec::new(),
        }
    }

    /// Puts a marker at `y`. Returns the y below it.
    pub(in crate::render) fn place(&mut self, marker: &'a Marker, frame: &Frame, y: f64) -> f64 {
        let mut rows: Vec<Row> = Vec::new();
        for run in &marker.runs {
            let next = rows.last().map_or(y + ABOVE, |row| row.bottom() + NEXT_RUN);
            let row = Row::new(run, !rows.is_empty(), frame, next);
            // It has nothing that the accepted one doesn't have.
            if rows.is_empty()
                || run.measures.iter().any(|m| !m.is_shared)
                || run.measures.is_empty()
            {
                rows.push(row);
            }
        }
        for row in &rows {
            self.taken.extend(row.times.iter().map(|time| Rect {
                x: (time.x - 1.0, time.x + width(time.text) + 1.0),
                y: (row.base(time) - FONT, row.base(time) + 3.0),
            }));
        }
        let last = rows.last().map_or(y, Row::bottom);
        let has_room = MARGIN + width(&marker.label) + CHAR <= frame.plot_x;
        let words = (!marker.has_short_name() || !has_room).then(|| {
            let base = last + TEXT;
            (base, wrap(&marker.label, room(frame)))
        });
        let mut below = last + BELOW;
        if let Some((base, lines)) = &words {
            #[allow(clippy::cast_precision_loss, reason = "a few lines")]
            let end = base + (lines.len() - 1) as f64 * LINE;
            self.taken.push(Rect {
                x: (frame.plot_x, frame.plot_x + box_width(lines)),
                y: (base - FONT - 1.0, end + BOX),
            });
            below = end + BELOW;
        }
        self.placed.push(Place {
            marker,
            y,
            rows,
            words,
        });
        below
    }

    /// A plot from `y` to `bottom`, including the text below it.
    pub(in crate::render) fn add_plot(
        &mut self,
        track: &'a Track,
        spec: &'a PlotSpec<'a>,
        frame: &Frame,
        y: f64,
        bottom: f64,
    ) {
        let plot = Placed {
            spec,
            track: &track.path,
            y,
        };
        self.taken.extend(plot.legend(frame, bottom + 4.0));
        if let Some(band) = &spec.band {
            self.taken.extend(band.taken(frame, y + PAD));
        }
        self.plots.push(plot);
    }

    /// `bottom`: of all plots.
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    pub(in crate::render) fn draw(&self, body: &mut String, frame: &Frame, bottom: f64) {
        for place in &self.placed {
            for row in &place.rows {
                self.draw_row(body, frame, place.marker, row, bottom);
            }
            match &place.words {
                None => text(
                    body,
                    MARGIN,
                    place.y + ABOVE + 4.0,
                    "muted",
                    &place.marker.label,
                ),
                Some((base, lines)) => {
                    let _ = write!(
                        body,
                        r#"<rect class="explains" x="{}" y="{}" width="{}" height="{}" rx="3"/>"#,
                        n(frame.plot_x),
                        n(base - FONT - 1.0),
                        n(box_width(lines)),
                        n((lines.len() - 1) as f64 * LINE + FONT + 1.0 + BOX),
                    );
                    for (i, line) in lines.iter().enumerate() {
                        text(body, frame.plot_x + BOX, base + i as f64 * LINE, "", line);
                    }
                }
            }
        }
    }

    /// The brackets of a row, with lines to their curves, and their times.
    fn draw_row(&self, body: &mut String, frame: &Frame, marker: &Marker, row: &Row, bottom: f64) {
        let tone = row.run.tone;
        if row.run.measures.is_empty() {
            let class = class(tone).trim_start();
            text(body, frame.plot_x, row.y + 4.0, class, "never");
        }
        if is_dense(&row.pieces) {
            for is_shared in [true, false] {
                let own: Vec<(&Stretch, Piece)> = (row.pieces.iter())
                    .filter(|(measure, _)| measure.is_shared == is_shared)
                    .map(|(measure, piece)| (&measure.stretch, *piece))
                    .collect();
                let class = if is_shared { "" } else { class(tone) };
                for (tenths, d) in bars(&own, row.y) {
                    let opacity = match tenths {
                        10 => String::new(),
                        _ => format!(r#" fill-opacity=".{tenths}""#),
                    };
                    let _ = write!(body, r#"<path class="bar{class}"{opacity} d="{d}"/>"#);
                }
            }
            return;
        }
        for is_shared in [true, false] {
            self.draw_brackets(body, marker, row, is_shared, bottom);
        }
        for time in &row.times {
            let base = row.base(time);
            if let Some((x, _)) = time.outside {
                let class = format!("to-name {}", time.class);
                let (from, to) = (n(row.y + 1.0), n(base));
                let _ = write!(
                    body,
                    r#"<path class="{}" d="M{} {from}V{to}"/>"#,
                    class.trim_end(),
                    n(x),
                );
            }
            text(body, time.x, base, time.class, time.text);
        }
    }

    /// Those brackets of a row that both recordings have, or only one.
    fn draw_brackets(
        &self,
        body: &mut String,
        marker: &Marker,
        row: &Row,
        is_shared: bool,
        bottom: f64,
    ) {
        let (y, tone) = (row.y, row.run.tone);
        let class = if is_shared { "" } else { class(tone) };
        let (mut lines, mut brackets, mut tips, mut dots) =
            (String::new(), String::new(), String::new(), String::new());
        for (measure, piece) in row.pieces.iter().filter(|(m, _)| m.is_shared == is_shared) {
            let stretch = &measure.stretch;
            let [from, to] = piece.x;
            // The time interrupts it.
            let inside = row.times.iter().filter(|time| time.outside.is_none());
            let mut start = from;
            for time in inside.filter(|time| from < time.x && time.x < to) {
                let _ = write!(brackets, "M{} {}H{}", n(from), n(y), n(time.x - AROUND));
                start = time.x + width(time.text) + AROUND;
            }
            if to > start {
                let _ = write!(brackets, "M{} {}H{}", n(start), n(y), n(to));
            }
            for (end, toward) in [(0, 1.0), (1, -1.0)] {
                if end == 1 && marker.is_point {
                    continue;
                }
                let x = piece.x[end];
                match piece.ends[end] {
                    End::Beyond => {}
                    End::Open => {
                        let from = n(x + toward * 7.0);
                        let _ = write!(
                            tips,
                            "M{from} {}L{} {}L{from} {}",
                            n(y - 4.0),
                            n(x),
                            n(y),
                            n(y + 4.0)
                        );
                    }
                    End::Here => {
                        let _ = write!(tips, "M{} {}V{}", n(x), n(y - 4.0), n(y + 4.0));
                        let dot = self.dot(marker, tone, stretch, end);
                        if let Some(dot) = dot {
                            let _ = write!(
                                dots,
                                r#"<circle class="dot{class}" cx="{}" cy="{}" r="2.5"/>"#,
                                n(x),
                                n(dot),
                            );
                        }
                        let (from, to) = if marker.track.is_some() {
                            (dot.unwrap_or_else(|| self.top_of(marker)), y)
                        } else {
                            (y, dot.unwrap_or(bottom))
                        };
                        lines.push_str(&line_around(x, from, to, &self.taken));
                    }
                }
            }
        }
        for (name, d) in [("guide", lines), ("ruler", brackets)] {
            if !d.is_empty() {
                let _ = write!(body, r#"<path class="{name}{class}" d="{d}"/>"#);
            }
        }
        if !tips.is_empty() {
            let _ = write!(body, r#"<path class="ruler{class} tip" d="{tips}"/>"#);
        }
        body.push_str(&dots);
    }

    fn dot(&self, marker: &Marker, tone: Tone, stretch: &Stretch, end: usize) -> Option<f64> {
        let tick = marker.tick_at(stretch, end);
        let edge = [stretch.ticks.start, stretch.ticks.end][end];
        let path = &marker.paths[end];
        (self.plots_of(marker)).find_map(|plot| plot.on_curve(path, tone, tick, edge))
    }

    /// The plots that a marker can point at: those of its track, if it has one.
    fn plots_of(&self, marker: &Marker) -> impl Iterator<Item = &Placed<'a>> {
        let track = marker.track.as_deref();
        (self.plots.iter()).filter(move |plot| track.is_none_or(|track| plot.track == track))
    }

    /// Where the plots of its track start.
    fn top_of(&self, marker: &Marker) -> f64 {
        self.plots_of(marker)
            .next()
            .map_or(0.0, |plot| plot.y + PAD)
    }
}

/// How many characters a line of a long name has.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "about a hundred characters"
)]
fn room(frame: &Frame) -> usize {
    let room = ((frame.width - MARGIN - frame.plot_x - 2.0 * BOX) / CHAR).max(0.0) as usize;
    room.max(MIN_LINE)
}

fn box_width(lines: &[String]) -> f64 {
    lines.iter().map(|line| width(line)).fold(0.0, f64::max) + 2.0 * BOX
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Here,
    /// It goes on before or after the recording.
    Open,
    /// It isn't in the part that is shown.
    Beyond,
}

/// Where a stretch is in an image.
#[derive(Clone, Copy)]
struct Piece {
    x: [f64; 2],
    ends: [End; 2],
}

impl Piece {
    /// `None` if nothing of it is shown.
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    fn new(stretch: &Stretch, frame: &Frame) -> Option<Self> {
        let columns = frame.columns;
        let shown = start_of(columns.first()?)..ticks_of(columns.last()?).end;
        let ticks = &stretch.ticks;
        if ticks.end < shown.start || ticks.start >= shown.end {
            return None;
        }
        let x_of = |column: usize| frame.plot_x + column as f64 * frame.column_width;
        let end = |tick: Tick, is_end: bool, edge: Tick, other: usize| {
            let x = x_of(column_of(columns, tick).unwrap_or(other));
            let is_shown = shown.contains(&tick) || tick == edge;
            match (is_shown, is_end) {
                (true, true) => (x, End::Here),
                (true, false) => (x, End::Open),
                (false, _) => (x, End::Beyond),
            }
        };
        let (from, start) = end(ticks.start, stretch.starts, shown.start, 0);
        let (to, end) = end(ticks.end, stretch.ends, shown.end, columns.len());
        Some(Self {
            x: [from, to],
            ends: [start, end],
        })
    }
}

/// Whether brackets would be hard to tell apart, as they are next to each other. One may start where another ends.
fn is_dense(pieces: &[(&Measure, Piece)]) -> bool {
    pieces.windows(2).any(|pair| {
        let [(a, before), (b, after)] = [&pair[0], &pair[1]];
        let is_same = a.stretch.ticks.end == b.stretch.ticks.start;
        !is_same && after.x[0] - before.x[1] < DENSE
    })
}

/// A bar for each stretch. Those next to each other keep their width, however narrow. If they can't be told
/// apart, they are one, and as transparent as there is time between them. The key is the opacity in tenths.
fn bars(pieces: &[(&Stretch, Piece)], y: f64) -> BTreeMap<u8, String> {
    // From, to, and how much of it is covered.
    let mut bars: Vec<(f64, f64, f64)> = Vec::new();
    for (i, (_, piece)) in pieces.iter().enumerate() {
        let [from, to] = piece.x;
        let next = pieces
            .get(i + 1)
            .map_or(f64::INFINITY, |(_, next)| next.x[0]);
        let is_alone = next - from > 3.0 && bars.last().is_none_or(|bar| from - bar.1 > 2.0);
        let to = if is_alone { to.max(from + 1.0) } else { to };
        match bars.last_mut() {
            Some(bar) if from - bar.1 < 0.2 => {
                bar.2 += to - from;
                bar.1 = to;
            }
            _ => bars.push((from, to, to - from)),
        }
    }
    let mut paths: BTreeMap<u8, String> = BTreeMap::new();
    for (from, to, covered) in bars {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "from 1 to 10"
        )]
        let tenths = (covered / (to - from).max(0.1) * 10.0)
            .round()
            .clamp(1.0, 10.0) as u8;
        let (top, bottom) = (n(y - 2.5), n(y + 2.5));
        let to = to.max(from + 0.1);
        let d = paths.entry(tenths).or_default();
        let _ = write!(d, "M{} {top}H{}V{bottom}H{}Z", n(from), n(to), n(from));
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::svg;
    use crate::{Edge, Plot, Recorder, Recording, Timebase, View};

    /// `level` goes up by 1 per tick from tick 10 until it is `top`, and down again. `clock` changes all the
    /// time, so that nothing is folded.
    fn ramp(top: u32) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let (level, clock) = (rec.real("level", 1), rec.bool("clock"));
        for t in 0..100_u32 {
            rec.tick(t.into());
            let up = t.saturating_sub(10);
            rec.set(level, f64::from(up.min((2 * top).saturating_sub(up))));
            rec.set(clock, t % 2 == 1);
        }
        rec.finish()
    }

    fn high(label: &str, limit: u32) -> Plot {
        Plot::of(["level", "clock"]).ruler(
            label,
            Edge::above("level", limit),
            Edge::below("level", limit),
        )
    }

    fn image(w: &Recording, plot: Plot) -> String {
        svg::recording(w, &View::of(plot))
    }

    fn image_of_diff(old: &Recording, new: &Recording, plot: Plot) -> String {
        svg::diff(old, new, &crate::diff(old, new), &View::of(plot))
    }

    /// The path data of the elements with this class.
    fn paths<'a>(svg: &'a str, class: &str) -> Vec<&'a str> {
        let start = format!("<path class=\"{class}\" d=\"");
        let parts = svg.split(start.as_str()).skip(1);
        parts.map(|part| part.split_once('"').unwrap().0).collect()
    }

    /// `(x, y, text)`, of texts that `is_wanted`.
    fn texts(svg: &str, is_wanted: impl Fn(&str) -> bool) -> Vec<(f64, f64, String)> {
        let parts = svg
            .split("<text")
            .skip(1)
            .map(|part| part.split_once("</text>").unwrap().0);
        parts
            .filter_map(|part| {
                let (start, content) = part.split_once('>').unwrap();
                let number = |name: &str| {
                    let (_, rest) = start.split_once(&format!(" {name}=\"")).unwrap();
                    rest.split_once('"').unwrap().0.parse().unwrap()
                };
                is_wanted(content).then(|| (number("x"), number("y"), content.to_owned()))
            })
            .collect()
    }

    fn numbers(d: &str) -> Vec<f64> {
        let parts = d.split(|c: char| !c.is_ascii_digit() && c != '.');
        parts.filter_map(|s| s.parse().ok()).collect()
    }

    #[test]
    fn lines_go_around_what_is_in_the_way() {
        let rect = |x, y| Rect { x, y };
        let taken = [
            rect((0.0, 50.0), (30.0, 40.0)),
            rect((0.0, 50.0), (10.0, 20.0)),
            rect((60.0, 90.0), (15.0, 25.0)),
        ];
        assert_eq!(
            line_around(25.0, 0.0, 100.0, &taken),
            "M25 0V10M25 20V30M25 40V100"
        );
        assert_eq!(line_around(55.0, 0.0, 100.0, &taken), "M55 0V100");
        // It starts or ends in one.
        assert_eq!(line_around(5.0, 15.0, 35.0, &taken), "M5 20V30");
        assert_eq!(line_around(5.0, 12.0, 18.0, &taken), "");
        assert_eq!(
            line_around(5.0, 50.0, 18.0, &taken),
            "",
            "the wrong way round"
        );
    }

    /// Above 10 from tick 21 to 40 and below from 51 on: `level` is 30 at tick 40.
    #[test]
    fn from_the_curve_to_the_bracket() {
        let svg = image(&ramp(30), high("a long way up", 10));
        // 8 px per tick from x = 122.
        let bracket = numbers(paths(&svg, "ruler")[0]);
        let start = numbers(svg.split_once("<line class=\"grid\"").unwrap().1)[1];
        let name = &texts(&svg, |t| t == "a long way up")[0];
        assert!((name.0 - MARGIN).abs() < 0.1 && (name.1 - 4.0 - bracket[1]).abs() < 0.2);
        // The time interrupts it in the middle.
        let [from, y, left, right, _, to] = bracket[..] else {
            panic!("{bracket:?}")
        };
        let time = &texts(&svg, |t| t == "40 ticks")[0];
        assert!((time.0 - AROUND - left).abs() < 0.2 && (time.1 - 4.0 - y).abs() < 0.2);
        assert!((right - left - width("40 ticks") - 2.0 * AROUND).abs() < 0.2);
        assert!((f64::midpoint(left, right) - f64::midpoint(from, to)).abs() < 0.2);
        assert!((from - start - 21.0 * 8.0).abs() < 0.2, "{from} {start}");
        assert!((to - from - 40.0 * 8.0).abs() < 0.2);
        // Each line is from its dot down to the bracket.
        let lines = numbers(paths(&svg, "guide")[0]);
        let dots: Vec<f64> = (svg.split("<circle class=\"dot\"").skip(1))
            .flat_map(|dot| numbers(dot.split_once(" r=").unwrap().0))
            .collect();
        assert_eq!(lines.len(), 6, "{lines:?}");
        assert_eq!([lines[0], lines[1], lines[3], lines[4]], dots[..]);
        assert_eq!([lines[2], lines[5]], [y, y]);
        // It starts with 11 and ends with 10.
        assert!(dots[1] < dots[3], "{dots:?}");
    }

    /// The text is at the same place, however long it is above the limit.
    #[test]
    fn text_stays_where_it_is() {
        let long = "many words ".repeat(20);
        let place = |top| {
            texts(&image(&ramp(top), high(long.trim_end(), 10)), |t| {
                t.contains("many")
            })
        };
        assert!(place(30).len() > 1, "{:?}", place(30));
        assert_eq!(place(30), place(12));
        assert_eq!(place(30), place(10), "never");
    }

    #[test]
    fn long_text_stays_inside_the_image() {
        let long = "many words ".repeat(40);
        for svg in [
            image(&ramp(30), high(long.trim_end(), 10)),
            image_of_diff(&ramp(30), &ramp(20), high(long.trim_end(), 10)),
        ] {
            let width = numbers(svg.split_once(" width=").unwrap().1)[0];
            let own = |t: &str| t.contains("many") || t.contains("ticks");
            for (x, _, text) in texts(&svg, own) {
                #[allow(clippy::cast_precision_loss, reason = "short texts")]
                let right = x + chars(&text) as f64 * CHAR;
                assert!(right <= width - MARGIN, "{text}: {right} of {width}");
            }
        }
    }

    #[test]
    fn open_ends_have_arrows() {
        let ends = |edge: fn(&str, u32) -> Edge, other: fn(&str, u32) -> Edge, limit| {
            let plot = Plot::of(["level"]).ruler("x", edge("level", limit), other("level", limit));
            let svg = image(&ramp(60), plot);
            let tips = paths(&svg, "ruler tip")[0].to_owned();
            (tips.matches('V').count(), tips.matches('L').count() / 2)
        };
        assert_eq!(ends(Edge::above, Edge::below, 50), (2, 0));
        assert_eq!(ends(Edge::above, Edge::below, 5), (1, 1), "still above");
        assert_eq!(ends(Edge::below, Edge::above, 5), (1, 1), "below at first");
        assert_eq!(ends(Edge::below, Edge::above, 100), (0, 2), "always");
    }

    /// `clock` is on for one tick of 8 px; closer than 6 px, there are bars.
    #[test]
    fn dense_rulers_are_bars() {
        let blinking = |length: u32| {
            let mut rec = Recorder::new(Timebase::ticks());
            let on = rec.bool("on");
            for t in 0..length {
                rec.tick(t.into());
                rec.set(on, t % 2 == 1);
            }
            let plot = Plot::all().ruler("on", Edge::rise("on"), Edge::fall("on"));
            image(&rec.finish(), plot)
        };
        let svg = blinking(101);
        assert_eq!(
            (paths(&svg, "bar").len(), paths(&svg, "guide").len()),
            (0, 1)
        );
        let svg = blinking(201);
        assert_eq!(
            (paths(&svg, "bar").len(), paths(&svg, "guide").len()),
            (1, 0)
        );
        assert!(!svg.contains("<circle"));
        assert_eq!(paths(&svg, "bar")[0].matches('M').count(), 100);
        assert!(
            texts(&svg, |t| t.contains("tick")).len() <= 1,
            "only at the axis"
        );
        // Half as gray, not black.
        let svg = blinking(10_001);
        assert_eq!(
            svg.matches(r#"<path class="bar" fill-opacity=".5" d="M"#)
                .count(),
            1
        );
        assert_eq!(paths(&svg, "bar"), [""; 0]);
    }

    #[test]
    fn bars_are_visible() {
        let whole = |from, to| {
            let stretch = Box::leak(Box::new(Stretch::point(Tick(0))));
            let ends = [End::Here; 2];
            (
                &*stretch,
                Piece {
                    x: [from, to],
                    ends,
                },
            )
        };
        // Alone it is widened, but not next to others.
        let of = |pieces: &[(&Stretch, Piece)]| -> Vec<(u8, String)> {
            bars(pieces, 10.0).into_iter().collect()
        };
        let path = |d: &str| vec![(10, d.to_owned())];
        assert_eq!(of(&[whole(5.0, 5.2)]), path("M5 7.5H6V12.5H5Z"));
        let near = of(&[whole(5.0, 5.2), whole(6.0, 6.5), whole(6.5, 7.0)]);
        assert_eq!(near, path("M5 7.5H5.2V12.5H5ZM6 7.5H7V12.5H6Z"));
        // One that is 0.3 of 0.6 px.
        let one = of(&[whole(5.0, 5.1), whole(5.25, 5.35), whole(5.5, 5.6)]);
        assert_eq!(one, [(5, "M5 7.5H5.6V12.5H5Z".to_owned())]);
    }

    #[test]
    fn accepted_and_new_have_a_bracket_each() {
        let svg = image_of_diff(&ramp(30), &ramp(20), high("high", 10));
        let y = |class| numbers(paths(&svg, class)[0])[1];
        assert!((y("ruler fresh") - y("ruler gone") - NEXT_RUN).abs() < 0.2);
        let count = |class| paths(&svg, class).len();
        assert_eq!((count("guide gone"), count("guide fresh")), (1, 1));
        assert!(svg.contains(r#"<text class="gone""#) && svg.contains(r#"<text class="fresh""#));
        // Below 5, both are the same, and so is one that starts later, but is as long.
        let svg = image_of_diff(
            &ramp(30),
            &ramp(20),
            Plot::of(["level"]).marker("up", Edge::above("level", 5)),
        );
        let count = |class| paths(&svg, class).len();
        assert_eq!((count("ruler tip"), count("ruler gone tip")), (1, 0));
    }

    /// `on` is on for so many ticks, one time after the other.
    fn pulses(lengths: &[u64]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let (on, clock) = (rec.bool("on"), rec.bool("clock"));
        let mut ends = Vec::new();
        for length in lengths {
            let start = ends.last().map_or(0, |(_, end)| *end) + 10;
            ends.push((start, start + length));
        }
        for t in 0..170 {
            rec.tick(t);
            rec.set(on, ends.iter().any(|(from, to)| (*from..*to).contains(&t)));
            rec.set(clock, t % 2 == 0);
        }
        rec.finish()
    }

    fn on() -> Plot {
        Plot::of(["on", "clock"]).ruler("on", Edge::rise("on"), Edge::fall("on"))
    }

    #[test]
    fn what_both_have_is_drawn_once() {
        let (old, new) = (pulses(&[20, 30, 40]), pulses(&[20, 25, 45]));
        let svg = image_of_diff(&old, &new, on());
        let of = |time: &str| texts(&svg, |t| t == time);
        let y = |time: &str| of(time)[0].1;
        assert_eq!(of("20 ticks").len(), 1, "{svg}");
        assert_eq!(y("20 ticks"), y("30 ticks"));
        assert_eq!(y("30 ticks"), y("40 ticks"));
        assert!((y("25 ticks") - y("30 ticks") - NEXT_RUN).abs() < 0.1);
        assert_eq!(y("25 ticks"), y("45 ticks"));
        // One that is gone needs no row of the new ones.
        let svg = image_of_diff(&pulses(&[20, 30]), &pulses(&[20]), on());
        assert!(svg.contains(r#"<path class="ruler gone""#));
        assert!(!svg.contains("ruler fresh") && !svg.contains(">never<"));
    }

    /// Every time is shown, in its bracket or below it, however short that is.
    #[test]
    fn short_ones_have_their_times_below() {
        let lengths = [41, 3, 7, 6, 2, 26, 4];
        let svg = image(&pulses(&lengths), on());
        let bracket = numbers(paths(&svg, "ruler")[0])[1];
        let place = |length: u64| {
            let is_it = |t: &str| t == length.to_string() || t == format!("{length} ticks");
            let found = texts(&svg, is_it);
            assert_eq!(found.len(), 1, "{length}: {svg}");
            found[0].1 > bracket + 5.0
        };
        assert_eq!(
            lengths.map(place),
            [false, true, false, false, true, false, false]
        );
        assert_eq!(paths(&svg, "to-name").len(), 2);
    }

    /// A ruler between two signals is above the plots, with a line to the curve of each.
    #[test]
    fn rulers_between_signals_are_above() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (start, valve, motor) = (rec.bool("start"), rec.bool("valve"), rec.bool("motor"));
        for t in 0..50 {
            rec.tick(t);
            rec.set(start, t >= 10);
            rec.set(valve, t >= 20);
            rec.set(motor, t >= 30);
        }
        let w = rec.finish();
        let ruler = |plot: Plot| plot.ruler("delay", Edge::rise("start"), Edge::rise("motor"));
        let svg = image(&w, ruler(Plot::all()));
        let label = |name: &str| texts(&svg, |t| t == name)[0].1;
        assert!(label("delay") < label("start"));
        let dots: Vec<f64> = (svg.split("cy=\"").skip(1))
            .map(|dot| numbers(dot)[0])
            .collect();
        assert!(
            label("start") - dots[0] < 20.0 && dots[0] < label("valve"),
            "{dots:?}"
        );
        assert!((label("motor") - dots[1]).abs() < 20.0, "{dots:?}");
        // If the signals aren't shown, the lines go through all plots.
        let svg = image(&w, ruler(Plot::of(["valve"])));
        assert!(!svg.contains("<circle"));
        let axis = numbers(svg.split_once("<line class=\"axis\"").unwrap().1)[3];
        assert!((numbers(paths(&svg, "guide")[0]).last().unwrap() - axis).abs() < 0.2);
    }

    /// A close-up has the markers that start or end in it.
    #[test]
    fn markers_in_close_ups() {
        let record = |spike: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let level = rec.int::<u16>("level");
            for t in 0..9000_u16 {
                rec.tick(t.into());
                let is_spike = spike && (4200..4203).contains(&t);
                rec.set(level, if is_spike { 900 } else { (t % 1000).min(500) });
            }
            rec.finish()
        };
        let plot = Plot::all()
            .ruler(
                "spike",
                Edge::above("level", 800),
                Edge::below("level", 800),
            )
            .ruler("full", Edge::becomes("level", 500), Edge::change("level"));
        let svg = image_of_diff(&record(false), &record(true), plot);
        let count = |label: &str| texts(&svg, |t| t == label).len();
        assert_eq!((count("spike"), count("full")), (2, 1), "{svg}");
    }
}
