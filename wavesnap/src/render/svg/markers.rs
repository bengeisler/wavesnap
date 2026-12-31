//! Markers and rulers in an image: a line from the curve to a bracket, and below it, a box with the text.
//!
//! The text always starts at the same place, whatever the recording is like, so it can still be read if two
//! images are laid over each other.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{CHAR, FONT, Frame, MARGIN, PAD, PlotSpec, Style, n, plot_height, text, wrap};
use crate::annotation::Stretch;
use crate::render::markers::{Marker, Run, Tone};
use crate::render::plot::{Track, column_of, start_of, ticks_of};
use crate::time::Tick;
use crate::view::Interpolation;

/// From the plot to the bracket.
const ABOVE: f64 = 8.0;
/// From the accepted bracket to the new one.
const NEXT_RUN: f64 = 9.0;
/// From the bracket to the first line of text.
const TEXT: f64 = 20.0;
/// Between lines of text.
const LINE: f64 = 16.0;
/// From the last line of text to what is below.
const BELOW: f64 = 10.0;
/// Around the text in its box.
const BOX: f64 = 6.0;
/// If ends are closer than this, there are bars instead of brackets, and no lines.
const DENSE: f64 = 6.0;
/// The least room for the lengths, in characters, so that the text breaks at the same place even if they are
/// a bit longer.
const LENGTHS: usize = 24;
/// The text has at least this room, also in characters.
const MIN_LINE: usize = 20;

pub(super) const STYLES: &str = "\
.wavesnap .explains{fill:var(--ws-data);fill-opacity:.1}.wavesnap .dot{fill:var(--ws-data)}.wavesnap .bar{fill:var(--ws-fg)}\
.wavesnap .guide.gone{stroke:var(--ws-gone)}.wavesnap .guide.fresh{stroke:var(--ws-fresh)}\
.wavesnap .ruler.gone{stroke:var(--ws-gone);stroke-dasharray:4 3}.wavesnap .ruler.fresh{stroke:var(--ws-fresh)}\
.wavesnap .ruler.tip{fill:none;stroke-dasharray:none}";

/// Where lines must not go through.
pub(super) struct Rect {
    pub(super) x: (f64, f64),
    pub(super) y: (f64, f64),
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

/// The text of a marker.
struct Words {
    lines: Vec<String>,
    /// How long it is, next to the box, with classes.
    lengths: Vec<(&'static str, String)>,
}

impl Words {
    fn new(marker: &Marker, frame: &Frame) -> Self {
        let is_same = marker
            .runs
            .windows(2)
            .all(|pair| pair[0].length == pair[1].length);
        let shown = if is_same { 1 } else { marker.runs.len() };
        let lengths: Vec<(&str, String)> = (marker.runs.iter().take(shown))
            .map(|run| {
                let class = match run.tone {
                    _ if is_same && marker.runs.len() > 1 => "",
                    Tone::Same => "",
                    Tone::Gone => "gone struck",
                    Tone::Fresh => "fresh",
                };
                (class, run.length.clone())
            })
            .filter(|(_, length)| !length.is_empty())
            .collect();
        let taken: usize = lengths.iter().map(|(_, length)| chars(length) + 2).sum();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "about a hundred characters"
        )]
        let room = ((frame.width - MARGIN - frame.plot_x - 2.0 * BOX) / CHAR).max(0.0) as usize;
        let room = room.saturating_sub(taken.max(LENGTHS)).max(MIN_LINE);
        Self {
            lines: wrap(&marker.label, room),
            lengths,
        }
    }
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
        let mut sides = self.spec.curves.iter().filter(|(side, style)| {
            let is_old = matches!(style, Style::Old | Style::Gone);
            side.decl().path.as_str() == path && is_old == (tone == Tone::Gone)
        });
        let (side, _) = sides.next()?;
        let is_linear = side.look.interpolation == Interpolation::Linear;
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
    placed: Vec<(&'a Marker, Words, f64)>,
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
    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    pub(in crate::render) fn place(&mut self, marker: &'a Marker, frame: &Frame, y: f64) -> f64 {
        let words = Words::new(marker, frame);
        let base = first_line(marker, y);
        let last = base + (words.lines.len() - 1) as f64 * LINE;
        let x = frame.plot_x;
        let to = x + box_width(&words);
        self.taken.push(Rect {
            x: (x, to),
            y: (base - FONT - 1.0, last + BOX),
        });
        let lengths: usize = words
            .lengths
            .iter()
            .map(|(_, length)| chars(length) + 2)
            .sum();
        if lengths > 0 {
            self.taken.push(Rect {
                x: (to, to + lengths as f64 * CHAR),
                y: (base - FONT, base + 4.0),
            });
        }
        self.placed.push((marker, words, y));
        last + BELOW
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
        for (marker, words, y) in &self.placed {
            for (run, i) in marker.runs.iter().zip(0_u8..) {
                self.draw_run(
                    body,
                    frame,
                    marker,
                    run,
                    y + ABOVE + f64::from(i) * NEXT_RUN,
                    bottom,
                );
            }
            let base = first_line(marker, *y);
            let x = frame.plot_x;
            let _ = write!(
                body,
                r#"<rect class="explains" x="{}" y="{}" width="{}" height="{}" rx="3"/>"#,
                n(x),
                n(base - FONT - 1.0),
                n(box_width(words)),
                n((words.lines.len() - 1) as f64 * LINE + FONT + 1.0 + BOX),
            );
            for (i, line) in words.lines.iter().enumerate() {
                text(body, x + BOX, base + i as f64 * LINE, "", line);
            }
            let mut x = x + box_width(words) + 10.0;
            for (class, length) in &words.lengths {
                text(body, x, base, class, length);
                x += (chars(length) + 1) as f64 * CHAR + 4.0;
            }
        }
    }

    /// The brackets of a run at `y`, with lines to its curves.
    fn draw_run(
        &self,
        body: &mut String,
        frame: &Frame,
        marker: &Marker,
        run: &Run,
        y: f64,
        bottom: f64,
    ) {
        let class = class(run.tone);
        let pieces: Vec<(&Stretch, Piece)> = (run.stretches.iter())
            .filter_map(|stretch| Some((stretch, Piece::new(stretch, frame)?)))
            .collect();
        if is_dense(&pieces) {
            for (tenths, d) in bars(&pieces, y) {
                let opacity = match tenths {
                    10 => String::new(),
                    _ => format!(r#" fill-opacity=".{tenths}""#),
                };
                let _ = write!(body, r#"<path class="bar{class}"{opacity} d="{d}"/>"#);
            }
            return;
        }
        let (mut lines, mut brackets, mut tips, mut dots) =
            (String::new(), String::new(), String::new(), String::new());
        for (stretch, piece) in &pieces {
            if piece.x[1] > piece.x[0] {
                let _ = write!(brackets, "M{} {}H{}", n(piece.x[0]), n(y), n(piece.x[1]));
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
                        let dot = self.dot(marker, run.tone, stretch, end);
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

/// The baseline of the first line of text of a marker at `y`.
fn first_line(marker: &Marker, y: f64) -> f64 {
    let is_two = marker.runs.len() > 1;
    y + ABOVE + TEXT + if is_two { NEXT_RUN } else { 0.0 }
}

#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn box_width(words: &Words) -> f64 {
    let longest = words.lines.iter().map(|line| chars(line)).max();
    longest.unwrap_or(0) as f64 * CHAR + 2.0 * BOX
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

/// Whether brackets would be hard to tell apart.
fn is_dense(pieces: &[(&Stretch, Piece)]) -> bool {
    let mut ends: Vec<(Tick, f64)> = (pieces.iter())
        .flat_map(|(s, piece)| [(s.ticks.start, piece.x[0]), (s.ticks.end, piece.x[1])])
        .collect();
    ends.dedup_by_key(|(tick, _)| *tick);
    pieces.len() > 1 && ends.windows(2).any(|pair| pair[1].1 - pair[0].1 < DENSE)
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
        let start = texts(&svg, |t| t == "a long way up")[0].0 - BOX;
        assert_eq!(texts(&svg, |t| t == "40 ticks").len(), 1);
        let [from, y, to] = bracket[..] else {
            panic!("{bracket:?}")
        };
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
        assert_eq!(texts(&svg, |t| t == "100× 1 tick").len(), 1);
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
        assert_eq!(
            (
                paths(&svg, "guide gone").len(),
                paths(&svg, "guide fresh").len()
            ),
            (1, 1)
        );
        assert!(
            svg.contains(r#"<text class="gone struck""#) && svg.contains(r#"<text class="fresh""#)
        );
        // Below 5, both are the same, and so is one that starts later, but is as long.
        let svg = image_of_diff(
            &ramp(30),
            &ramp(20),
            Plot::of(["level"]).marker("up", Edge::above("level", 5)),
        );
        assert_eq!(
            (
                paths(&svg, "ruler tip").len(),
                paths(&svg, "ruler gone tip").len()
            ),
            (1, 0)
        );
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
