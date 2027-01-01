//! Close-ups below an image: places where a signal differs, but where that can't be seen well in the picture
//! of the whole recording.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::ops::Range;

use super::layout::{Axis, Column};
use super::log;
use super::markers::Marker;
use super::plot::{Picture, Side, TimeLabels, Track, column_of, start_of, ticks_of};
use super::svg::{
    CHAR, FONT, Frame, MARGIN, MIN_VISIBLE, MOST_COLUMNS, Markers, PlotSpec, draw_plot, hidden,
    hidden_in, n, plots, plots_on, signals, text, time_axis,
};
use crate::recording::Recording;
use crate::signal::SignalId;
use crate::time::Tick;
use crate::view::Look;

/// An image has at most this many, and as many again of states.
pub(super) const MOST: usize = 4;
/// Columns of a close-up.
const COLUMNS: usize = 192;
/// Between two of them, and above each row.
const GAP: f64 = 24.0;
/// How far curves have to be apart, and how wide a stretch has to be. More than in the picture itself, as
/// this is what a close-up is for.
const CLEAR: f64 = 10.0;
/// The room for a letter above a plot.
const LETTER: f64 = 2.0 * log::RADIUS + 4.0;

/// One signal, for a short time.
pub(super) struct CloseUp<'a> {
    track: &'a Track<'a>,
    letter: char,
    /// The stretch that can't be seen well.
    span: Range<Tick>,
    part: Part,
    full: Range<Tick>,
    /// Those of the signal that start or end in it.
    markers: Vec<&'a Marker>,
    /// Whether it is as wide as the image, for the names of many states.
    is_wide: bool,
    /// See [`left_of`].
    left: usize,
}

/// The recordings during the close-up.
struct Part {
    ticks: Range<Tick>,
    /// The accepted and the new one, or the only one.
    recordings: Vec<Recording>,
    spans: Vec<Range<Tick>>,
}

impl Part {
    fn new(track: &Track, ticks: Range<Tick>) -> Self {
        let spans = track.changed.map_or(&[][..], |(_, _, spans)| spans);
        let within = |span: &Range<Tick>| span.start.max(ticks.start)..span.end.min(ticks.end);
        let sides = track.all_sides();
        Part {
            recordings: sides.iter().map(|s| s.w.part(s.id, &ticks)).collect(),
            spans: spans
                .iter()
                .map(within)
                .filter(|s| s.start < s.end)
                .collect(),
            ticks,
        }
    }

    /// The same signal in the parts.
    fn track<'b>(&'b self, whole: &Track) -> Track<'b> {
        let sides: Vec<Side> = (self.recordings.iter().zip(whole.all_sides()))
            .map(|(w, side)| Side {
                w,
                id: SignalId::from_index(0),
                // It is there to see details.
                look: Look {
                    range: None,
                    ..side.look
                },
            })
            .collect();
        if let [old, new] = sides[..] {
            return whole.of_part(Vec::new(), Some((old, new, &self.spans)));
        }
        let roles = whole.sides.iter().map(|(_, role)| *role);
        whole.of_part(sides.into_iter().zip(roles).collect(), None)
    }
}

impl<'a> CloseUp<'a> {
    /// The first hidden place of each signal, in the order of time, for as many as there is room for.
    pub(super) fn all(
        tracks: &'a [(&'a Track<'a>, Vec<PlotSpec>)],
        markers: &'a [Marker],
        wide: Vec<Self>,
        frame: &Frame,
        shown: &Range<Tick>,
        full: &Range<Tick>,
    ) -> Vec<Self> {
        // A reference can be in several plots, but has one close-up. At the same place of a plot, there is room for
        // one letter.
        let (mut seen, mut without) = (HashSet::new(), HashSet::new());
        let mut hidden: Vec<(&Track, Range<Tick>)> = (tracks.iter())
            // The signal itself has one already.
            .filter(|(track, _)| track.difference.is_none())
            .flat_map(|plots| {
                let mut of_plot: Vec<(&Track, Range<Tick>)> = Vec::new();
                for (track, specs, height) in signals(plots) {
                    let span = hidden_in(&specs, height, frame, shown, MIN_VISIBLE);
                    let is_taken = |span: &Range<Tick>| {
                        (of_plot.iter()).any(|(_, o)| o.start < span.end && span.start < o.end)
                    };
                    match span {
                        Some(span) if is_taken(&span) => {
                            without.insert(track.path.as_str());
                        }
                        span => of_plot.extend(span.map(|span| (track, span))),
                    }
                }
                of_plot
            })
            .collect();
        hidden.retain(|(track, _)| {
            let path = track.path.as_str();
            !without.contains(path) && seen.insert(path)
        });
        hidden.sort_by_key(|(_, span)| span.start);
        let is_in = |track: &Track, span: &Range<Tick>, other: &Self| {
            let ticks = &other.span;
            other.is_of(track) && ticks.start <= span.start && span.end <= ticks.end
        };
        hidden.retain(|(track, span)| !wide.iter().any(|other| is_in(track, span, other)));
        let clear = hidden.into_iter().filter_map(|(track, span)| {
            let left = left_of(track);
            Some((
                track,
                left,
                best((track, left), &span, frame.width, full)?,
                span,
            ))
        });
        let mut all: Vec<Self> = clear
            .take(MOST)
            .map(|(track, left, part, span)| CloseUp {
                left,
                markers: Vec::new(),
                track,
                letter: ' ',
                span,
                part,
                full: full.clone(),
                is_wide: false,
            })
            .collect();
        all.extend(wide);
        // From left to right, like the numbers of log entries: what comes first may be the cause.
        all.sort_by_key(|close_up| close_up.span.start);
        for (close_up, letter) in all.iter_mut().zip('A'..) {
            close_up.letter = letter;
            let (track, ticks) = (close_up.track, &close_up.part.ticks);
            close_up.markers = (markers.iter())
                .filter(|marker| marker.is_below(track))
                .filter(|marker| marker.ticks().any(|tick| ticks.contains(&tick)))
                .collect();
        }
        all
    }

    /// Of the `crowds` of a track, i.e. columns where states have too many names. `None` if they need more than
    /// `most` close-ups.
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    pub(super) fn of_crowds(
        picture: &Picture,
        track: &'a Track<'a>,
        crowds: &[Range<usize>],
        columns: &[Column],
        column_width: f64,
        most: usize,
    ) -> Option<Vec<Self>> {
        // The image is at least that wide.
        let width = columns.len() as f64 * column_width + 2.0 * MARGIN;
        let left = left_of(track);
        let mut all = Vec::new();
        for crowd in crowds {
            let from = start_of(columns.get(crowd.start)?).0;
            let to = ticks_of(columns.get(crowd.end - 1)?).end.0;
            let parts = (1..=most as u64).find_map(|count| {
                let at = |i: u64| Tick(from + (to - from) * i / count);
                let parts = (0..count).map(|i| Part::new(track, at(i)..at(i + 1)));
                let is_clear = |part: Part| {
                    let axis = Axis::range(
                        picture.full.clone(),
                        part.ticks.clone(),
                        COLUMNS,
                        MOST_COLUMNS,
                    );
                    let columns = axis.columns();
                    let frame = frame_of(left, &columns, width);
                    let of_part = part.track(track);
                    let (specs, crowds) = plots_on(&of_part, &columns, frame.column_width, true);
                    let is_clear = crowds.is_empty() && axis.shown() == part.ticks;
                    drop(specs);
                    is_clear.then_some(part)
                };
                parts.map(is_clear).collect::<Option<Vec<Part>>>()
            })?;
            all.extend(parts.into_iter().map(|part| CloseUp {
                left,
                track,
                letter: ' ',
                span: part.ticks.clone(),
                part,
                full: picture.full.clone(),
                markers: Vec::new(),
                is_wide: true,
            }));
        }
        (all.len() <= most).then_some(all)
    }

    pub(super) fn is_of(&self, track: &Track) -> bool {
        self.track.path == track.path
    }

    /// The signal, if this is the only place where it differs.
    pub(super) fn says_it_all(&self) -> Option<&'a str> {
        let (_, _, spans) = self.track.changed?;
        (spans.len() == 1 && !self.is_wide).then_some(self.track.path.as_str())
    }

    /// Puts the letter where the place is, above a plot at `y`. Returns how much lower the plot has to be.
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    pub(super) fn mark(&self, body: &mut String, frame: &Frame, y: f64) -> f64 {
        let x_of = |tick| {
            let column = column_of(frame.columns, tick)?;
            Some(frame.plot_x + column as f64 * frame.column_width)
        };
        let Some(from) = x_of(self.span.start) else {
            return 0.0;
        };
        let end = frame.plot_x + frame.columns.len() as f64 * frame.column_width;
        let to = x_of(self.span.end).unwrap_or(if self.is_wide { end } else { from });
        if self.is_wide {
            let y = y + LETTER;
            let _ = write!(
                body,
                r#"<path class="ruler" d="M{} {}V{}H{}V{}"/>"#,
                n(from + 1.0),
                n(y + 4.0),
                n(y),
                n(to - 1.0),
                n(y + 4.0),
            );
            log::number(
                body,
                "",
                f64::midpoint(from, to),
                y - LETTER / 2.0,
                self.letter,
            );
            return LETTER + 2.0;
        }
        // In the middle of a narrow stretch, at the start of a wide one.
        let x = from + ((to - from) / 2.0).clamp(0.0, log::RADIUS);
        log::number(body, "", x, y + LETTER / 2.0, self.letter);
        LETTER
    }

    /// Draws it at the top left of `body`, `width` wide. Returns its height, and its width: the names of states can go further to
    /// the right.
    fn draw(&self, body: &mut String, labels: &TimeLabels, width: f64) -> [f64; 2] {
        let track = self.part.track(self.track);
        log::number(
            body,
            "",
            MARGIN + log::RADIUS,
            log::RADIUS + 1.0,
            self.letter,
        );
        let y = log::RADIUS + 1.0 + FONT * 0.35;
        text(body, MARGIN + 24.0, y, "", &self.track.label);
        let most = if self.is_wide { MOST_COLUMNS } else { COLUMNS };
        let axis = Axis::range(self.full.clone(), self.part.ticks.clone(), COLUMNS, most);
        let columns = axis.columns();
        let frame = frame_of(self.left, &columns, width);
        let (specs, _) = plots_on(&track, &columns, frame.column_width, false);
        let mut y = y + 10.0;
        let mut markers = Markers::new();
        for spec in &specs {
            let top = y;
            y = draw_plot(body, &frame, spec, None, y);
            markers.add_plot(&track, spec, &frame, top, y);
        }
        for marker in &self.markers {
            y = markers.place(marker, &frame, y);
        }
        markers.draw(body, &frame, y);
        let names_end = specs.iter().map(PlotSpec::names_end).fold(0.0, f64::max);
        [
            time_axis(body, &axis, &frame, y, labels, labels.short_caption()),
            width.max(frame.plot_x + names_end + MARGIN),
        ]
    }
}

/// How many characters there are to the left of the plots of a close-up.
fn left_of(track: &Track) -> usize {
    let chars = |s: &str| s.chars().count();
    // Whether states are strips depends on how wide the plot is. So there is room for both.
    let specs = plots(track);
    let ticks = (specs.iter().map(PlotSpec::label_width))
        .chain(track.has_states().then(|| track.names.widest()));
    let captions = specs
        .iter()
        .filter_map(|spec| spec.caption.as_deref())
        .map(chars)
        .max();
    // The unit of time also stands on the left.
    ticks.max().unwrap_or(0).max(5) + captions.map_or(0, |c| c + 1)
}

/// Where the plots of a close-up go.
#[allow(clippy::cast_precision_loss, reason = "a few hundred columns")]
fn frame_of(left: usize, columns: &[Column], width: f64) -> Frame<'_> {
    let plot_x = MARGIN + (left + 2) as f64 * CHAR;
    Frame {
        columns,
        column_width: (width - MARGIN - plot_x) / columns.len().max(1) as f64,
        plot_x,
        width,
    }
}

/// How wide one of two next to each other is.
fn half(width: f64) -> f64 {
    (width - GAP) / 2.0
}

/// The longest part in which the start of `span` can be seen clearly, with some time before it.
fn best(
    (track, left): (&Track, usize),
    span: &Range<Tick>,
    width: f64,
    full: &Range<Tick>,
) -> Option<Part> {
    let length = span.end.0 - span.start.0;
    let around = |before: u64, after: u64| {
        let start = span.start.0.saturating_sub(before).max(full.start.0);
        Tick(start)..Tick(span.start.0.saturating_add(after).min(full.end.0))
    };
    let lead = (length / 2).max(4);
    let whole = (length <= 50).then(|| around(lead, length + lead));
    let starts = [200, 100, 50, 25, 12].map(|ticks| around(ticks / 4, ticks - ticks / 4));
    whole.into_iter().chain(starts).find_map(|ticks| {
        let part = Part::new(track, ticks);
        let axis = Axis::range(full.clone(), part.ticks.clone(), COLUMNS, COLUMNS);
        let columns = axis.columns();
        let frame = frame_of(left, &columns, half(width));
        let track = part.track(track);
        let (specs, _) = plots_on(&track, &columns, frame.column_width, false);
        // Others in it needn't be clear.
        let first = hidden(&specs, &frame, &axis.shown(), CLEAR);
        let is_clear = first.is_none_or(|hidden| hidden.start > span.start);
        drop(specs);
        is_clear.then_some(part)
    })
}

/// All close-ups below `y`, two in a row, except for wide ones. Returns the y below them, and how wide the image has to be.
pub(super) fn draw(
    body: &mut String,
    close_ups: &[CloseUp],
    labels: &TimeLabels,
    mut y: f64,
    width: f64,
) -> (f64, f64) {
    let mut widest = width;
    let mut rest = close_ups;
    while let Some(first) = rest.first() {
        let is_pair = rest.len() > 1 && !first.is_wide && !rest[1].is_wide;
        let (row, others) = rest.split_at(if is_pair { 2 } else { 1 });
        rest = others;
        y += GAP;
        let (mut height, mut x) = (0.0_f64, 0.0);
        for close_up in row {
            let mut content = String::new();
            let width = if close_up.is_wide { width } else { half(width) };
            let [own_height, own_width] = close_up.draw(&mut content, labels, width);
            height = height.max(own_height);
            let _ = write!(
                body,
                r#"<g transform="translate({} {})">{content}</g>"#,
                n(x),
                n(y),
            );
            widest = widest.max(x + own_width);
            x += own_width + GAP;
        }
        y += height;
    }
    (y, widest)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::render::document_diff;
    use crate::{Plot, Recorder, Timebase, View, diff};

    /// `names` for 30 s in cycles of 10 ms: a slow ramp up to 100, with `by` added in `ticks`.
    fn record(names: &[&str], ticks: &Range<u64>, by: f64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let signals: Vec<_> = names.iter().map(|name| rec.real(name, 1)).collect();
        for t in 0..3000_u32 {
            rec.tick(t.into());
            for signal in &signals {
                let more = if ticks.contains(&t.into()) { by } else { 0.0 };
                rec.set(*signal, f64::from(t) / 30.0 + more);
            }
        }
        rec.finish()
    }

    fn image(names: &[&str], ticks: &Range<u64>, by: f64) -> String {
        let (old, new) = (record(names, &(0..0), 0.0), record(names, ticks, by));
        document_diff(&old, &new, &diff(&old, &new), &View::default()).text
    }

    /// The close-ups in an image.
    fn parts(svg: &str) -> Vec<&str> {
        svg.split("<g transform").skip(1).collect()
    }

    /// The labels of its time axis.
    fn times(part: &str) -> Vec<f64> {
        let labels = part.split("class=\"axis\"").skip(2);
        labels
            .map(|l| {
                l.split("</text>")
                    .next()
                    .unwrap()
                    .rsplit_once('>')
                    .unwrap()
                    .1
            })
            .map(|l| l.parse().unwrap())
            .collect()
    }

    /// The last state is short, and so its name goes further to the right than its box.
    #[test]
    fn no_name_is_cut_off() {
        let record = || {
            let mut rec = Recorder::new(Timebase::ticks());
            let state = rec.enumeration("state", ["Ready", "SwitchedOn", "SwitchOnDisabled"]);
            for t in 0..140 {
                rec.tick(t);
                let name = match t % 14 {
                    0..10 => "Ready",
                    10..12 => "SwitchOnDisabled",
                    _ => "SwitchedOn",
                };
                rec.set(state, name);
            }
            rec.finish()
        };
        let svg = crate::render::document(&record(), &View::default()).text;
        let number = |text: &str, name: &str| -> f64 {
            let (_, rest) = text.split_once(&format!(" {name}=\"")).unwrap();
            rest.split('"').next().unwrap().parse().unwrap()
        };
        let width = number(&svg, "width");
        let parts = parts(&svg);
        assert!(!parts.is_empty(), "{svg}");
        let names = parts.iter().flat_map(|part| part.split("<text").skip(1));
        let mut ends = Vec::new();
        for name in names.filter(|name| name.contains(">SwitchedOn<")) {
            // `text-anchor` is only for names in their boxes.
            if !name.contains("text-anchor") {
                ends.push(number(name, "x") + 10.0 * CHAR);
            }
        }
        assert!(
            !ends.is_empty() && ends.iter().all(|end| *end <= width),
            "{ends:?} {width}"
        );
    }

    #[test]
    fn a_short_difference_is_wide() {
        let svg = image(&["p"], &(1500..1501), 50.0);
        let [part] = parts(&svg)[..] else {
            panic!("{svg}")
        };
        let times = times(part);
        // 4 ticks before and after it.
        assert_eq!(
            (times[0], times[times.len() - 1]),
            (14.96, 15.04),
            "{times:?}"
        );
        for class in ["gone-line", "fresh-line", "differs"] {
            assert_eq!(
                part.matches(&format!("class=\"{class}\"")).count(),
                1,
                "{class}"
            );
        }
        assert!(
            part.contains(">A</text>") && part.contains(">p</text>") && part.contains(">s</text>")
        );
        // It is named above as well, and there is no line about it.
        assert_eq!(svg.matches(">A</text>").count(), 2);
        assert!(!svg.contains("differs 15") && !svg.contains("showing"));
    }

    /// The curves rise by 20 during the difference, which is 0.2.
    #[test]
    fn of_a_long_difference_the_start_is_shown() {
        let svg = image(&["p"], &(1500..2100), 0.2);
        let [part] = parts(&svg)[..] else {
            panic!("{svg}")
        };
        let times = times(part);
        let (first, last) = (times[0], times[times.len() - 1]);
        assert!(
            (14.8..15.0).contains(&first) && (15.0..15.8).contains(&last),
            "{times:?}"
        );
        assert!(!svg.contains("differs 15"));
    }

    #[test]
    fn what_can_be_seen_has_none() {
        assert_eq!(parts(&image(&["p"], &(1500..2100), 20.0)), [""; 0]);
        assert_eq!(parts(&image(&["p"], &(0..0), 0.0)), [""; 0]);
    }

    #[test]
    fn at_most_four_two_in_a_row() {
        let svg = image(&["a", "b", "c", "d", "e"], &(1500..1501), 50.0);
        let parts = parts(&svg);
        assert_eq!(parts.len(), 4);
        let place = |part: &str| -> (f64, f64) {
            let (_, place) = part.split_once("translate(").unwrap();
            let (x, y) = place.split_once(')').unwrap().0.split_once(' ').unwrap();
            (x.parse().unwrap(), y.parse().unwrap())
        };
        let places: Vec<(f64, f64)> = parts.iter().map(|p| place(p)).collect();
        let near = |a: f64, b: f64| (a - b).abs() < 0.2;
        assert!(
            near(places[0].0, 0.0) && near(places[2].0, 0.0),
            "{places:?}"
        );
        assert!(near(places[0].1, places[1].1) && near(places[2].1, places[3].1));
        let (_, width) = svg.split_once(" width=\"").unwrap();
        let width: f64 = width.split_once('"').unwrap().0.parse().unwrap();
        assert!(
            near(places[1].0, (width - GAP) / 2.0 + GAP),
            "{places:?} {width}"
        );
        // Below the time axis, and each row below the times of the one before.
        let lowest = |part: &str| -> f64 {
            let all = part.split(" y=\"").skip(1);
            let all = all.map(|y| y.split_once('"').unwrap().0.parse().unwrap());
            all.fold(0.0, f64::max)
        };
        assert!(
            near(places[2].1 - places[0].1, lowest(parts[0]) + GAP),
            "{places:?}"
        );
        let (picture, _) = svg.split_once("<g transform").unwrap();
        assert!(near(places[0].1, lowest(picture) + GAP), "{places:?}");
        // All of it is in the image.
        let (_, height) = svg.split_once(" height=\"").unwrap();
        let height: f64 = height.split_once('"').unwrap().0.parse().unwrap();
        assert!(places[3].1 + lowest(parts[3]) < height);
        // The last one has a line instead.
        for (name, line) in [("a", false), ("d", false), ("e", true)] {
            assert_eq!(
                svg.contains(&format!(">{name}: differs 15–15.01 s")),
                line,
                "{name}"
            );
        }
    }

    /// The letter stands above the place, and moves the plot down.
    #[test]
    fn letters_are_where_the_places_are() {
        let marked = |ticks: Range<u64>, by: f64| {
            let svg = image(&["p"], &ticks, by);
            let number = |element: &str, name: &str| -> f64 {
                let (_, rest) = element.split_once(&format!(" {name}=\"")).unwrap();
                rest.split_once('"').unwrap().0.parse().unwrap()
            };
            let circle = svg.split("<circle").nth(1).unwrap();
            let gray = svg.split("class=\"differs\"").nth(2).unwrap();
            let gray = format!(" {gray}");
            let (x, from) = (number(circle, "cx"), number(&gray, "x"));
            let (y, top) = (number(circle, "cy"), number(&gray, "y"));
            (x - from, number(&gray, "width"), top - y)
        };
        let (x, width, above) = marked(1500..1501, 50.0);
        assert!((x - width / 2.0).abs() < 0.2, "{x} {width}");
        assert!((above - log::RADIUS - 2.0).abs() < 0.2, "{above}");
        let (x, width, above) = marked(1500..2100, 0.2);
        assert!(
            (x - log::RADIUS).abs() < 0.2 && width > 100.0 && above > log::RADIUS,
            "{x}"
        );
    }

    /// A quarter of the time before the difference, and as long as it can be seen clearly.
    #[test]
    fn how_long_a_close_up_is() {
        let ticks = |span: Range<u64>, by: f64| {
            let (old, new) = (record(&["p"], &(0..0), 0.0), record(&["p"], &span, by));
            let spans = [Tick(span.start)..Tick(span.end)];
            let look = Look::default();
            let id = SignalId::from_index(0);
            let side = |w| Side { w, id, look };
            let track = Track::between("p", side(&old), side(&new), &spans);
            let part = best(
                (&track, left_of(&track)),
                &spans[0],
                1000.0,
                &(Tick(0)..Tick(3000)),
            );
            part.map(|part| (part.ticks.start.0, part.ticks.end.0))
        };
        // All of a short one, with half of its length around it, but at least 4 ticks.
        assert_eq!(ticks(1500..1520, 50.0), Some((1490, 1530)));
        assert_eq!(ticks(1500..1501, 50.0), Some((1496, 1505)));
        assert_eq!(ticks(1500..1550, 50.0), Some((1475, 1575)));
        // The start of a longer one.
        assert_eq!(ticks(1500..1551, 50.0), Some((1450, 1650)));
        assert_eq!(ticks(1500..2100, 0.8), Some((1475, 1575)));
        assert_eq!(ticks(1500..2100, 0.4), Some((1488, 1538)));
        assert_eq!(ticks(1500..2100, 0.2), Some((1494, 1519)));
        // At the ends, there is less.
        assert_eq!(ticks(2..3, 50.0), Some((0, 7)));
        assert_eq!(ticks(2998..3000, 50.0), Some((2994, 3000)));
    }

    /// Everything stands below the letter and the name, and inside of its half of the image.
    #[test]
    fn a_close_up_has_its_place() {
        let svg = image(&["p", "q"], &(1500..1501), 50.0);
        let near = |a: f64, b: f64| (a - b).abs() < 0.2;
        let number = |element: &str, name: &str| -> f64 {
            let (_, rest) = element.split_once(&format!(" {name}=\"")).unwrap();
            rest.split_once('"').unwrap().0.parse().unwrap()
        };
        let width = half(number(&svg, "width"));
        for part in parts(&svg) {
            let circle = part.split("<circle").nth(1).unwrap();
            let (x, y) = (number(circle, "cx"), number(circle, "cy"));
            assert!(
                near(x, MARGIN + log::RADIUS) && near(y, log::RADIUS + 1.0),
                "{x} {y}"
            );
            // The letter, then the name next to it.
            let texts: Vec<&str> = part.split("<text").skip(1).collect();
            let name = texts[1];
            assert!(near(number(name, "x"), MARGIN + 24.0) && near(number(name, "y"), y + 4.2));
            let gray = format!(" {}", part.split("class=\"differs\"").nth(1).unwrap());
            assert!(near(number(&gray, "y"), y + 14.2), "{gray}");
            // `20.0` and a gap of one, or the unit of time.
            let grid = format!(" {}", part.split("class=\"grid\"").nth(1).unwrap());
            let left = MARGIN + 7.0 * CHAR;
            assert!(near(number(&grid, "x1"), left), "{grid} {left}");
            assert!(near(number(&grid, "x2"), width - MARGIN), "{grid} {width}");
            for text in &texts[2..] {
                assert!(
                    number(text, "y") > y + 14.0 && number(text, "x") >= MARGIN - 0.1,
                    "{text}"
                );
            }
        }
        for letter in ["A", "B"] {
            assert_eq!(
                svg.matches(&format!(">{letter}</text>")).count(),
                2,
                "{letter}"
            );
        }
        // Each letter is above the plot of its signal.
        let circles: Vec<f64> = (svg.split("<circle").skip(1).take(2))
            .map(|c| number(c, "cy"))
            .collect();
        let label = |name: &str| {
            let (before, _) = svg.split_once(&format!(">{name}</text>")).unwrap();
            number(before.rsplit_once("<text").unwrap().1, "y")
        };
        let (p, q) = (label("p"), label("q"));
        assert!(
            circles[0] < p && p < circles[1] && circles[1] < q,
            "{circles:?} {p} {q}"
        );
        assert!(near(p - circles[0], q - circles[1]), "{circles:?} {p} {q}");
    }

    /// Letters follow the time, not the order of the signals.
    #[test]
    fn letters_go_from_left_to_right() {
        let record = |faults: [u64; 5]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let names = ["a", "b", "c", "d", "e"];
            let signals = names.map(|name| rec.bool(name));
            for t in 0..3000 {
                rec.tick(t);
                for (signal, fault) in signals.iter().zip(faults) {
                    // So busy that nothing is folded.
                    rec.set(*signal, t.is_multiple_of(2) != (t == fault));
                }
            }
            rec.finish()
        };
        let (old, new) = (record([9999; 5]), record([2500, 100, 2000, 100, 1500]));
        let svg = document_diff(&old, &new, &diff(&old, &new), &View::default()).text;
        let named: Vec<(&str, &str)> = (parts(&svg).into_iter())
            .map(|part| {
                let mut texts = part.split("</text>").map(|t| t.rsplit_once('>').unwrap().1);
                (texts.next().unwrap(), texts.next().unwrap())
            })
            .collect();
        // At the same time, from top to bottom. The last one has no room.
        assert_eq!(named, [("A", "b"), ("B", "d"), ("C", "e"), ("D", "c")]);
        assert!(svg.contains(">a: differs tick 2500<"));
    }

    /// Captions stand on the left of the values.
    #[test]
    fn captions_have_room() {
        let (mut old, mut new) = (
            Recorder::new(Timebase::ticks()),
            Recorder::new(Timebase::ticks()),
        );
        let (p, q) = (old.int::<u8>("p"), new.bool("p"));
        old.set(p, 1);
        new.set(q, true);
        let (old, new) = (old.finish(), new.finish());
        let look = Look::default();
        let id = SignalId::from_index(0);
        let side = |w| Side { w, id, look };
        let spans = [Tick(0)..Tick(1)];
        let left = |old, new| {
            let track = Track::between("p", old, new, &spans);
            ((frame_of(left_of(&track), &[], 500.0).plot_x - MARGIN) / CHAR).round()
        };
        assert!((left(side(&old), side(&old)) - 7.0).abs() < 0.1);
        assert!(
            (left(side(&old), side(&new)) - 16.0).abs() < 0.1,
            "`accepted `"
        );
    }

    /// Kinds that can't share a plot have one each, with a caption.
    #[test]
    fn captions_and_references() {
        let mut old = Recorder::new(Timebase::ticks());
        let p = old.int::<u8>("p");
        let mut new = Recorder::new(Timebase::ticks());
        let q = new.bool("p");
        for t in 0..2000_u16 {
            old.tick(t.into());
            new.tick(t.into());
            old.set(p, u8::try_from(t % 200).unwrap());
            new.set(q, t % 3 == 0);
        }
        let (old, new) = (old.finish(), new.finish());
        let svg = document_diff(&old, &new, &diff(&old, &new), &View::of(Plot::all())).text;
        assert!(
            svg.contains(">accepted</text>") && svg.contains("p: kind"),
            "{svg}"
        );
    }
}
