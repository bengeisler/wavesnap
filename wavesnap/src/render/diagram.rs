//! Messages as arrows between their participants, next to the cells of a [`Grid`]: as SVG, and lines for
//! the terminal.
//!
//! Everything is laid out in characters, as all text is monospaced. A label is broken between fields, and
//! the distances between participants are at least what the longest field needs. So nothing overlaps or
//! gets cut: if there isn't enough room, the picture is wider.

use std::fmt::Write as _;
use std::iter;
use std::ops::Range;

use super::TermOptions;
use super::log::{RADIUS, number};
use super::names::Columns;
use super::registers::NamedBits;
use super::sides::Sides;
use super::spans::{Place, Span, levels};
use super::svg::markers::Rect;
use super::svg::slant::{self, Classes};
use super::svg::{CHAR, FONT, MARGIN, n, page, text, wrap, wrapped};
use super::table::{ASCII_EXCEEDED, EXCEEDED, Grid, Line, Mark, Shown};
use super::way;

/// Characters an SVG image should have at most from left to right.
const SVG_CHARS: usize = 136;
/// Least distance of two participants.
const MIN_GAP: usize = 12;
/// Between a label and the lines of the participants.
const PAD: usize = 2;
/// Between two fields.
const FIELD_GAP: usize = 2;
/// Between the ends of a dotted line and the text of a log entry in it, and the least room for that.
const LOG_AROUND: usize = 3;
const MIN_LOG: usize = 20;
/// In front of an explanation in the terminal. An image has a box instead.
const EXPLAINS: &str = "↳ ";
const ASCII_EXPLAINS: &str = "^ ";
/// Width of the hook of a message to oneself.
const HOOK: usize = 4;

/// Terminal color of names of fields and the lines of participants.
const DIM: &str = "2";

/// Height of a line of a label, and of what is around it.
const LINE: f64 = 15.0;
const ABOVE: f64 = 14.0;
const BELOW: f64 = 8.0;

/// A message in a row.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Arrow {
    /// Positions of the participants.
    pub(super) from: usize,
    pub(super) to: usize,
    /// Its name, then its fields.
    pub(super) items: Vec<Item>,
    /// If it takes time: to the line of its arrival, or to an accepted one and a new one.
    pub(super) flights: Vec<Flight>,
    /// Texts of the view below it.
    pub(super) explanations: Vec<Item>,
}

/// From the line of a message to that of its arrival.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Flight {
    /// `None`: it never arrives.
    pub(super) to: Option<usize>,
    /// If both recordings have the message, but not the same arrival.
    pub(super) mark: Mark,
}

/// The end of an arrow that starts in another line.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Arrival {
    pub(super) from: usize,
    pub(super) to: usize,
    /// Of the message, for the terminal: it can't draw the arrow from one line to another one.
    pub(super) name: String,
}

impl Arrow {
    /// The lines in which it arrives.
    pub(super) fn arrivals(&self) -> impl Iterator<Item = usize> {
        self.flights.iter().filter_map(|flight| flight.to)
    }

    pub(super) fn deviates(&self) -> bool {
        let parts = self.items.iter().flat_map(|item| &item.parts);
        parts.into_iter().any(|(_, tone)| *tone == Tone::Allowed)
    }

    pub(super) fn differs(&self) -> bool {
        self.flights.len() > 1 || self.items.iter().any(Item::differs)
    }

    /// Longest item, and all in one line.
    fn widths(&self, medium: Medium) -> (usize, usize) {
        let widths = self.items.iter().map(|item| item.width(medium));
        let one_line = widths.clone().sum::<usize>() + FIELD_GAP * (self.items.len() - 1);
        (widths.max().unwrap_or(0), one_line)
    }
}

/// The name of a message, or a field with its value. Never broken into two lines.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Item {
    pub(super) parts: Vec<(String, Tone)>,
    /// If it is a number whose bits have names.
    pub(super) register: Option<NamedBits>,
}

/// What a part of an [`Item`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Name,
    Field,
    Value,
    /// An accepted value that differs.
    Old,
    /// The new one.
    New,
    /// After both: the tolerance that allows that.
    Allowed,
    /// The same, if it doesn't.
    Exceeded,
}

/// The terminal has an arrow between two values, as colors may be missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Medium {
    Terminal,
    Svg,
}

impl Item {
    pub(super) fn new(parts: Vec<(String, Tone)>) -> Self {
        Self {
            parts,
            register: None,
        }
    }

    fn differs(&self) -> bool {
        let has = |tone| self.parts.iter().any(|(_, t)| *t == tone);
        (has(Tone::Old) || has(Tone::New)) && !has(Tone::Allowed)
    }

    /// Whether two recordings with names have values that the tolerance allows.
    fn agrees(&self, sides: &Sides) -> bool {
        sides.are_named() && self.parts.iter().any(|(_, tone)| *tone == Tone::Allowed)
    }

    fn has_both(&self) -> bool {
        let has = |tone| self.parts.iter().any(|(_, t)| *t == tone);
        has(Tone::Old) && has(Tone::New)
    }

    fn width(&self, medium: Medium) -> usize {
        let parts: usize = self
            .parts
            .iter()
            .map(|(text, _)| text.chars().count())
            .sum();
        let arrow = if medium == Medium::Terminal && self.has_both() {
            2
        } else {
            0
        };
        let sign =
            if medium == Medium::Terminal && self.parts.iter().any(|(_, t)| *t == Tone::Exceeded) {
                EXCEEDED.chars().count()
            } else {
                0
            };
        parts + self.parts.len() - 1 + arrow + sign
    }
}

/// What starts in a line below an arrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Begins {
    Nothing,
    /// An explanation.
    Text,
    /// The new one, below the accepted one.
    Now,
}

/// Where the participants are, in characters from the left edge of the diagram.
#[derive(Debug)]
pub(super) struct Layout {
    lanes: Vec<usize>,
    width: usize,
    medium: Medium,
}

/// What an arrow needs between its two ends: `(least, for one line)`.
fn need(arrow: &Arrow, medium: Medium) -> (usize, usize) {
    let (longest, one_line) = arrow.widths(medium);
    let around = if arrow.from == arrow.to {
        HOOK + PAD
    } else {
        2 * PAD + 1
    };
    // Explanations have several lines if they are long.
    let explanation = arrow
        .explanations
        .iter()
        .map(|item| item.width(medium) + EXPLAINS.chars().count());
    let explanation = explanation.max().unwrap_or(0);
    let longest = longest.max(explanation.min(MIN_LOG));
    // On an arrow, some of its line should be seen as well.
    let line = if medium == Medium::Terminal { 2 } else { 0 };
    (longest + around, one_line.max(explanation) + around + line)
}

impl Layout {
    pub(super) fn width(&self) -> usize {
        self.width
    }

    /// Which of the [`lines`](Self::lines) of a message has its arrow.
    pub(super) fn arrow_line(&self, arrow: &Arrow) -> usize {
        let labels = self.label(arrow).len();
        if labels == 1 && arrow.from != arrow.to {
            0
        } else {
            labels
        }
    }

    pub(super) fn terminal(grid: &Grid, available: usize) -> Self {
        let lines: Vec<&Line> = grid.lines.iter().collect();
        Self::of(&grid.lanes, &lines, available, Medium::Terminal)
    }

    /// With room for what stands in these lines.
    fn of(names: &[String], lines: &[&Line], available: usize, medium: Medium) -> Self {
        let arrows = lines.iter().filter_map(|line| line.arrow.as_ref());
        let log = lines.iter().filter_map(|line| line.log.as_ref());
        let longest = log.map(|text| text.chars().count()).max();
        Self::new(names, arrows, longest.unwrap_or(0), available, medium)
    }

    /// `log`: how long the longest log entry is.
    fn new<'a>(
        names: &[String],
        arrows: impl Iterator<Item = &'a Arrow>,
        log: usize,
        available: usize,
        medium: Medium,
    ) -> Self {
        let half = |i: usize| names[i].chars().count().div_ceil(2);
        // The gap after each participant; the last one is for messages it sends to itself.
        let mut gaps: Vec<usize> = (0..names.len())
            .map(|i| {
                if i + 1 < names.len() {
                    MIN_GAP.max(half(i) + half(i + 1) + 2 * PAD)
                } else {
                    half(i)
                }
            })
            .collect();
        let span = |a: &Arrow| {
            let (from, to) = (a.from.min(a.to), a.from.max(a.to));
            if from == to { from..from + 1 } else { from..to }
        };
        let mut arrows: Vec<&Arrow> = arrows.collect();
        arrows.sort_by_key(|a| span(a).len());
        for arrow in &arrows {
            widen(&mut gaps[span(arrow)], need(arrow, medium).0);
        }
        let mut wanted = gaps.clone();
        for arrow in &arrows {
            widen(&mut wanted[span(arrow)], need(arrow, medium).1);
        }
        // What is left is shared among those that want more.
        let left = names.first().map_or(0, |_| half(0));
        let taken = left + gaps.iter().sum::<usize>();
        let missing: usize = wanted.iter().zip(&gaps).map(|(w, g)| w - g).sum();
        let extra = available.saturating_sub(taken).min(missing);
        for (gap, want) in gaps.iter_mut().zip(&wanted) {
            *gap += (extra * (want - *gap)).checked_div(missing).unwrap_or(0);
        }
        // A log entry goes from the first participant to the last one. It has more lines if it is longer.
        let log = log.min(available.saturating_sub(left + 2 * LOG_AROUND).max(MIN_LOG));
        let across = gaps.len().saturating_sub(1);
        if log > 0 && across > 0 {
            widen(&mut gaps[..across], log + 2 * LOG_AROUND);
        }
        let mut x = left;
        let lanes = (gaps.iter())
            .map(|gap| {
                let lane = x;
                x += gap;
                lane
            })
            .collect();
        let alone = if across == 0 && log > 0 {
            log + 2 * LOG_AROUND
        } else {
            0
        };
        Layout {
            lanes,
            width: (x + 1).max(alone),
            medium,
        }
    }

    /// Where a log entry starts and ends: at the first and the last participant.
    fn across(&self) -> (usize, usize) {
        match self.lanes.as_slice() {
            [first, .., last] => (*first, *last),
            _ => (0, self.width - 1),
        }
    }

    /// A log entry in lines, and where each starts.
    fn log_label(&self, text: &str) -> Vec<(usize, String)> {
        let (from, to) = self.across();
        let room = to - from + 1 - 2 * LOG_AROUND;
        (wrap(text, room).into_iter())
            .map(|line| (from + LOG_AROUND + (room - line.chars().count()) / 2, line))
            .collect()
    }

    /// Where the texts of an arrow start, and how much room they have.
    fn room(&self, arrow: &Arrow) -> (usize, usize) {
        let (a, b) = (self.lanes[arrow.from], self.lanes[arrow.to]);
        if arrow.from == arrow.to {
            let next = self.lanes.get(arrow.to + 1).copied();
            let end = next.unwrap_or(self.width - 1);
            (a + HOOK, end - a - HOOK - PAD + 1)
        } else {
            (a.min(b) + 1 + PAD, a.abs_diff(b) - 2 * PAD - 1)
        }
    }

    /// The explanations of an arrow in lines, and where each starts, including room for [`EXPLAINS`], and what begins there.
    fn explanations(&self, arrow: &Arrow) -> Vec<(usize, Begins, Item)> {
        let (start, room) = self.room(arrow);
        let mark = EXPLAINS.chars().count();
        let mut lines = Vec::new();
        let room_of_text = room.saturating_sub(mark).max(1);
        for item in &arrow.explanations {
            let wrapped = if item.width(self.medium) <= room_of_text {
                vec![(Begins::Text, item.clone())]
            } else {
                // Each text in lines of its own.
                let parts = item.parts.iter().enumerate();
                let lines = parts.flat_map(|(i, (text, tone))| {
                    let begins = if i == 0 { Begins::Text } else { Begins::Now };
                    let begins = iter::once(begins).chain(iter::repeat(Begins::Nothing));
                    let lines = wrap(text, room_of_text).into_iter();
                    begins.zip(lines.map(|line| Item::new(vec![(line, *tone)])))
                });
                lines.collect()
            };
            let longest = wrapped
                .iter()
                .map(|(_, line)| line.width(self.medium))
                .max();
            let indent = if arrow.from == arrow.to {
                0
            } else {
                room.saturating_sub(longest.unwrap_or(0) + mark) / 2
            };
            lines
                .extend((wrapped.into_iter()).map(|(begins, line)| (start + indent, begins, line)));
        }
        lines
    }

    /// How wide a line of a label is.
    fn width_of(&self, items: &[&Item]) -> usize {
        let items_width: usize = items.iter().map(|i| i.width(self.medium)).sum();
        items_width + FIELD_GAP * items.len().saturating_sub(1)
    }

    /// The label of an arrow in lines, and where each starts.
    fn label<'a>(&self, arrow: &'a Arrow) -> Vec<(usize, Vec<&'a Item>)> {
        let own = arrow.from == arrow.to;
        let (start, room) = self.room(arrow);
        let width = |items: &[&Item]| self.width_of(items);
        let mut lines: Vec<Vec<&Item>> = vec![Vec::new()];
        for item in &arrow.items {
            let line = lines.last_mut().expect("never empty");
            if !line.is_empty() && width(line) + FIELD_GAP + item.width(self.medium) > room {
                lines.push(vec![item]);
            } else {
                line.push(item);
            }
        }
        (lines.into_iter())
            .map(|line| {
                let indent = if own {
                    0
                } else {
                    room.saturating_sub(width(&line)) / 2
                };
                (start + indent, line)
            })
            .collect()
    }
}

/// The line of a participant, and that of an arrow with its heads, its corner and what is left open.
fn glyphs(opts: &TermOptions) -> [char; 6] {
    if opts.ascii {
        ['|', '-', '>', '<', '+', '.']
    } else {
        ['│', '─', '►', '◄', '┘', '┄']
    }
}

/// Makes `gaps` at least `needed` wide together.
fn widen(gaps: &mut [usize], needed: usize) {
    let count = gaps.len();
    let missing = needed.saturating_sub(gaps.iter().sum());
    for (i, gap) in gaps.iter_mut().enumerate() {
        *gap += missing / count + usize::from(i < missing % count);
    }
}

/// One line of characters with colors.
pub(super) struct Canvas(Vec<(char, &'static str)>);

impl Canvas {
    /// A name or a field from `x` on. `plain`: the color of a value that doesn't differ. Returns the column after it.
    fn put_item(
        &mut self,
        mut x: usize,
        item: &Item,
        all: Option<&'static str>,
        plain: &'static str,
        opts: &TermOptions,
    ) -> usize {
        let canvas = self;
        let [old, new] = opts.sides.colors();
        for (k, (text, tone)) in item.parts.iter().enumerate() {
            if k > 0 {
                let between = match (tone, item.has_both()) {
                    (Tone::New, true) if opts.sides.are_named() => " / ",
                    (Tone::New, true) if opts.ascii => " > ",
                    (Tone::New, true) => " → ",
                    _ => " ",
                };
                canvas.put(x, between, "");
                x += between.chars().count();
            }
            let code = all.unwrap_or(match tone {
                Tone::Name | Tone::Value => plain,
                Tone::Field | Tone::Allowed | Tone::Exceeded => DIM,
                Tone::Old | Tone::New if item.agrees(&opts.sides) => "",
                Tone::Old => old,
                Tone::New => new,
            });
            // As many characters in ASCII, as the place is reserved.
            let is_tolerance = matches!(tone, Tone::Allowed | Tone::Exceeded);
            if opts.ascii && is_tolerance {
                canvas.put(x, &text.replace('±', "~"), code);
            } else {
                canvas.put(x, text, code);
            }
            x += text.chars().count();
            if *tone == Tone::Exceeded {
                let sign = if opts.ascii { ASCII_EXCEEDED } else { EXCEEDED };
                canvas.put(x, sign, "");
                x += sign.chars().count();
            }
        }
        x
    }

    pub(super) fn empty() -> Self {
        Self(Vec::new())
    }

    fn new(layout: &Layout, lane: char) -> Self {
        let mut cells = vec![(' ', ""); layout.width];
        for &x in &layout.lanes {
            cells[x] = (lane, DIM);
        }
        Self(cells)
    }

    pub(super) fn put(&mut self, x: usize, text: &str, code: &'static str) {
        for (i, c) in text.chars().enumerate() {
            if x + i >= self.0.len() {
                self.0.resize(x + i + 1, (' ', ""));
            }
            self.0[x + i] = (c, code);
        }
    }

    pub(super) fn finish(self, color: bool) -> String {
        let end = self
            .0
            .iter()
            .rposition(|(c, _)| *c != ' ')
            .map_or(0, |i| i + 1);
        let mut out = String::new();
        let mut current = "";
        for (c, code) in &self.0[..end] {
            if color && *code != current {
                if !current.is_empty() {
                    out.push_str("\x1b[0m");
                }
                if !code.is_empty() {
                    let _ = write!(out, "\x1b[{code}m");
                }
                current = code;
            }
            out.push(*c);
        }
        if !current.is_empty() && color {
            out.push_str("\x1b[0m");
        }
        out
    }
}

impl Layout {
    /// The names of the participants above their lines.
    pub(super) fn heading(&self, names: &[String]) -> String {
        let mut canvas = Canvas(Vec::new());
        for (name, x) in names.iter().zip(&self.lanes) {
            canvas.put(x.saturating_sub(name.chars().count() / 2), name, "");
        }
        canvas.finish(false)
    }

    /// The end of an arrow from another line: dotted up to the name of the message, as the rest isn't there.
    pub(super) fn arrival(&self, arrival: &Arrival, mark: Mark, opts: &TermOptions) -> Vec<String> {
        let [between, dash, right, left, corner, dot] = glyphs(opts);
        let mut canvas = Canvas::new(self, between);
        let [old, new] = opts.sides.colors();
        let all = match mark {
            Mark::Same => None,
            Mark::Gone => Some(old),
            Mark::New => Some(new),
        };
        let (line, head) = (all.unwrap_or(DIM), all.unwrap_or(""));
        let (a, b) = (self.lanes[arrival.from], self.lanes[arrival.to]);
        let count = arrival.name.chars().count();
        if a == b {
            canvas.put(a + 1, &left.to_string(), head);
            canvas.put(a + 2, &format!("{dash}{corner}"), line);
            canvas.put(a + HOOK + 1, &arrival.name, line);
            return vec![canvas.finish(opts.color)];
        }
        let (from, to) = (a.min(b) + 1, a.max(b));
        let start = from + PAD + (to - from - 2 * PAD).saturating_sub(count) / 2;
        let dashes = |from: usize, to: usize, ch: char| ch.to_string().repeat(to - from);
        let (before, after) = if a < b { (dot, dash) } else { (dash, dot) };
        canvas.put(from, &dashes(from, start, before), line);
        canvas.put(start, &dashes(start, to, after), line);
        canvas.put(start - 1, &format!(" {} ", arrival.name), line);
        if a < b {
            canvas.put(to - 1, &right.to_string(), head);
        } else {
            canvas.put(from, &left.to_string(), head);
        }
        vec![canvas.finish(opts.color)]
    }

    /// Time passes: the lines of the participants are dotted.
    pub(super) fn pause(&self, opts: &TermOptions) -> Option<String> {
        let canvas = Canvas::new(self, if opts.ascii { ':' } else { '┊' });
        (!self.lanes.is_empty()).then(|| canvas.finish(opts.color))
    }

    /// Where the recording ends: so do the lines of the participants, if there are any.
    pub(super) fn end(&self, opts: &TermOptions) -> Vec<String> {
        if self.lanes.is_empty() {
            return Vec::new();
        }
        let canvas = Canvas::new(self, if opts.ascii { '+' } else { '┴' });
        vec![canvas.finish(opts.color)]
    }

    /// The lines of a log entry: its text in a dotted line across all participants.
    pub(super) fn log(&self, text: &str, mark: Mark, opts: &TermOptions) -> Vec<String> {
        let (lane, dot) = if opts.ascii {
            ('|', ".")
        } else {
            ('│', "┄")
        };
        let [old, new] = opts.sides.colors();
        let (dotted, code) = match mark {
            Mark::Same => (DIM, ""),
            Mark::Gone => (old, old),
            Mark::New => (new, new),
        };
        let (from, to) = self.across();
        (self.log_label(text).into_iter())
            .map(|(start, text)| {
                let mut canvas = Canvas::new(self, lane);
                canvas.put(from, &dot.repeat(to - from + 1), dotted);
                canvas.put(start - 1, &format!(" {text} "), code);
                canvas.finish(opts.color)
            })
            .collect()
    }

    /// An arrow that goes on in another line: after the label, it is dotted. If it never arrives, it ends there with a cross.
    /// `label`: where that is.
    fn start_of_arrow(
        &self,
        canvas: &mut Canvas,
        arrow: &Arrow,
        all: Option<&'static str>,
        label: Range<usize>,
        opts: &TermOptions,
    ) {
        let [_, dash, .., dot] = glyphs(opts);
        let [old, new] = opts.sides.colors();
        let lost = arrow.flights.iter().find(|flight| flight.to.is_none());
        let cross = lost.map(|flight| {
            let code = match flight.mark {
                Mark::Same => all.unwrap_or(""),
                Mark::Gone => old,
                Mark::New => new,
            };
            (if opts.ascii { "x" } else { "✕" }, code)
        });
        let line = all.unwrap_or(DIM);
        let (a, b) = (self.lanes[arrow.from], self.lanes[arrow.to]);
        let arrives = arrow.arrivals().next().is_some();
        if a == b {
            canvas.put(a + 1, &dash.to_string().repeat(2), line);
            let corner = if opts.ascii { "+" } else { "┐" };
            let (end, code) = cross.unwrap_or((corner, line));
            canvas.put(a + 3, end, code);
            return;
        }
        for x in a.min(b) + 1..a.max(b) {
            let is_after = if a < b {
                x >= label.end
            } else {
                x < label.start
            };
            let ch = match (is_after, arrives) {
                (false, _) => dash,
                (true, true) => dot,
                (true, false) => continue,
            };
            canvas.put(x, &ch.to_string(), line);
        }
        if let Some((cross, code)) = cross {
            let x = if a < b {
                label.end + 1
            } else {
                label.start - 2
            };
            canvas.put(x, cross, code);
        }
    }

    /// From one participant to the other. The line is dim, so that the text on it stands out.
    fn arrow(
        &self,
        canvas: &mut Canvas,
        arrow: &Arrow,
        all: Option<&'static str>,
        label: Range<usize>,
        opts: &TermOptions,
    ) {
        if !arrow.flights.is_empty() {
            self.start_of_arrow(canvas, arrow, all, label, opts);
            return;
        }
        let [_, dash, right, left, corner, _] = glyphs(opts);
        let (a, b) = (self.lanes[arrow.from], self.lanes[arrow.to]);
        let (line, head) = (all.unwrap_or(DIM), all.unwrap_or(""));
        if a == b {
            canvas.put(a + 1, &left.to_string(), head);
            canvas.put(a + 2, &format!("{dash}{corner}"), line);
            return;
        }
        let (from, to) = (a.min(b) + 1, a.max(b));
        canvas.put(from, &dash.to_string().repeat(to - from), line);
        if a < b {
            canvas.put(to - 1, &right.to_string(), head);
        } else {
            canvas.put(from, &left.to_string(), head);
        }
    }

    /// The lines of a message: its label on the arrow, or above it if it is longer.
    pub(super) fn lines(&self, arrow: &Arrow, mark: Mark, opts: &TermOptions) -> Vec<String> {
        let [lane, ..] = glyphs(opts);
        let [old, new] = opts.sides.colors();
        let all = match mark {
            Mark::Same => None,
            Mark::Gone => Some(old),
            Mark::New => Some(new),
        };
        let labels = self.label(arrow);
        // A label of one line stands on the arrow, otherwise it is above.
        let is_on_arrow = labels.len() == 1 && arrow.from != arrow.to;
        let mut lines = Vec::new();
        for (start, items) in labels {
            let mut canvas = Canvas::new(self, lane);
            if is_on_arrow {
                let end = start + self.width_of(&items);
                self.arrow(&mut canvas, arrow, all, start..end, opts);
            }
            let mut x = start;
            // Not through the label.
            canvas.put(x.saturating_sub(1), " ", "");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    canvas.put(x, &" ".repeat(FIELD_GAP), "");
                    x += FIELD_GAP;
                }
                x = canvas.put_item(x, item, all, "", opts);
            }
            canvas.put(x, " ", "");
            // The label may end where the line of a participant is.
            for &lane_x in &self.lanes {
                if lane_x == x {
                    canvas.put(x, &lane.to_string(), DIM);
                }
            }
            lines.push(canvas.finish(opts.color));
        }
        if !is_on_arrow {
            let mut canvas = Canvas::new(self, lane);
            let middle = usize::midpoint(self.lanes[arrow.from], self.lanes[arrow.to]);
            self.arrow(&mut canvas, arrow, all, middle..middle, opts);
            lines.push(canvas.finish(opts.color));
        }
        for (start, begins, item) in self.explanations(arrow) {
            let mark = match (begins, opts.ascii) {
                (Begins::Nothing, _) => "  ",
                (Begins::Text, false) => EXPLAINS,
                (Begins::Text, true) => ASCII_EXPLAINS,
                (Begins::Now, _) if opts.sides.are_named() => "/ ",
                (Begins::Now, false) => "→ ",
                (Begins::Now, true) => "> ",
            };
            let mut canvas = Canvas::new(self, lane);
            canvas.put(start, mark, all.unwrap_or(DIM));
            canvas.put_item(start + mark.chars().count(), &item, all, DIM, opts);
            lines.push(canvas.finish(opts.color));
        }
        lines
    }
}

/// From a message to something before it.
const BETWEEN: f64 = 18.0;

/// Between two lengths of a ruler, and what a bracket needs with the room after it.
const SVG_SPAN: (usize, usize) = (1, 7);

fn terminal_span(ascii: bool) -> (usize, usize) {
    (if ascii { 4 } else { 3 }, 5)
}

/// How many characters all brackets need in the terminal.
pub(super) fn brackets_width(spans: &[Span], ascii: bool) -> usize {
    let (between, around) = terminal_span(ascii);
    levels(spans, between, around).last().copied().unwrap_or(0)
}

/// What stands to the right of `count` lines of a diagram. `lines`: the line of each row, if it is shown. A ruler
/// has both or isn't shown.
pub(super) fn brackets(
    spans: &[Span],
    lines: &[Option<usize>],
    count: usize,
    opts: &TermOptions,
) -> Vec<String> {
    let [down, up, both, line, open, reach, single] = if opts.ascii {
        ["+", "+", "+", "|", "v", ".", "]"]
    } else {
        ["┐", "┘", "┤", "│", "▼", "┄", "]"]
    };
    let (between, around) = terminal_span(opts.ascii);
    let starts = levels(spans, between, around);
    let mut canvases: Vec<Canvas> = (0..count).map(|_| Canvas::empty()).collect();
    let shown: Vec<(&Span, usize, usize)> = (spans.iter())
        .filter_map(|span| {
            let [from, to] = span.ends.map(|end| lines[end.row()]);
            Some((span, from?, to?))
        })
        .collect();
    // From the arrows to the brackets, below everything else.
    for (span, from, to) in &shown {
        let len = starts[span.level] + 1;
        // What is between two messages has no line to one of them.
        let ends = [
            span.is_at_row[0].then_some(*from),
            (span.is_whole && span.is_at_row[1]).then_some(*to),
        ];
        for i in ends.into_iter().flatten() {
            let canvas = &mut canvases[i];
            if canvas.0.len() < len {
                canvas.put(0, &reach.repeat(len), DIM);
            }
        }
    }
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let [first, second] = opts.sides.colors();
    let (points, rulers): (Vec<_>, Vec<_>) = shown.into_iter().partition(|(s, ..)| s.is_point);
    for (span, from, to) in rulers.into_iter().chain(points) {
        let code = match span.mark {
            Mark::Same => "",
            Mark::Gone => first,
            Mark::New => second,
        };
        let x = starts[span.level] + 1;
        if span.is_point {
            let sign = if opts.ascii { "<" } else { "◂" };
            // A bracket can end there.
            let x = x + 2 * usize::from(taken.contains(&(x, from)));
            canvases[from].put(x, sign, code);
            canvases[from].put(x + 1, &format!(" {}  ", span.label), code);
            continue;
        }
        for (i, canvas) in canvases.iter_mut().enumerate().take(to + 1).skip(from) {
            let ch = match i {
                _ if i == to && from == to => {
                    if span.is_whole {
                        single
                    } else {
                        open
                    }
                }
                _ if i == from && taken.contains(&(x, i)) => both,
                _ if i == from => down,
                _ if i == to && !span.is_whole => open,
                _ if i == to && taken.contains(&(x, i)) => both,
                _ if i == to => up,
                _ => line,
            };
            canvas.put(x, ch, code);
        }
        taken.extend([(x, from), (x, to)]);
        let canvas = &mut canvases[usize::midpoint(from, to)];
        let mut x = x + 2;
        canvas.put(x - 1, &format!(" {}  ", span.label), code);
        x += span.label.chars().count() + 2;
        if let Some(old) = &span.old {
            canvas.put(x, old, first);
            x += old.chars().count();
            canvas.put(x, opts.sides.between(opts.ascii), "");
            x += between;
        }
        let code = if span.old.is_some() { second } else { code };
        canvas.put(x, &span.length, code);
    }
    canvases
        .into_iter()
        .map(|canvas| canvas.finish(opts.color))
        .collect()
}

/// Styles of values and log entries that differ.
pub(super) const COLORS: &str = "\
.wavesnap .strong{font-weight:600}.wavesnap .gone{fill:var(--ws-gone)}.wavesnap .struck{text-decoration:line-through}\
.wavesnap .fresh{fill:var(--ws-fresh)}.wavesnap .area{fill-opacity:.12}\
.wavesnap .blue{fill:var(--ws-data)}.wavesnap .log-line{stroke-opacity:.45}.wavesnap .number{fill:var(--ws-bg);stroke:var(--ws-fg);stroke-width:1}\
.wavesnap .number.blue{stroke:var(--ws-data)}.wavesnap .number.gone{stroke:var(--ws-gone)}.wavesnap .number.fresh{stroke:var(--ws-fresh)}";

/// Styles of arrows, and of what is around them.
const CSS: &str = "\
.wavesnap .explains{fill:var(--ws-data);fill-opacity:.1}\
.wavesnap .lane{stroke:var(--ws-muted);stroke-width:1;stroke-opacity:.45}\
.wavesnap .log{fill:none;stroke:var(--ws-muted);stroke-width:1;stroke-dasharray:2 3}\
.wavesnap .log.gone{stroke:var(--ws-gone);fill:none}.wavesnap .log.fresh{stroke:var(--ws-fresh);fill:none}\
.wavesnap .end{stroke:var(--ws-muted);stroke-width:2}.wavesnap .box{fill:none;stroke:var(--ws-muted);stroke-width:1}\
.wavesnap .arrow{fill:none;stroke:var(--ws-fg);stroke-width:1}.wavesnap .head{fill:var(--ws-fg)}\
.wavesnap .arrow.gone{stroke:var(--ws-gone);stroke-dasharray:4 3;fill:none}.wavesnap .head.gone{fill:var(--ws-gone)}\
.wavesnap .arrow.fresh{stroke:var(--ws-fresh);fill:none}.wavesnap .head.fresh{fill:var(--ws-fresh)}\
.wavesnap .ruler.gone{fill:none;stroke:var(--ws-gone);stroke-dasharray:4 3}.wavesnap .ruler.fresh{fill:none;stroke:var(--ws-fresh)}\
.wavesnap .reach{fill:none;stroke:var(--ws-muted);stroke-width:1;stroke-dasharray:1 3}";

/// Style of markers. Most images have none.
const MOMENT_CSS: &str = "\
.wavesnap path.moment{fill:none;stroke:var(--ws-blue);stroke-width:1.5}.wavesnap text.moment{fill:var(--ws-blue)}\
.wavesnap path.moment.gone{stroke:var(--ws-gone)}.wavesnap path.moment.fresh{stroke:var(--ws-fresh)}\
.wavesnap text.moment.gone{fill:var(--ws-gone)}.wavesnap text.moment.fresh{fill:var(--ws-fresh)}";

/// Style of the band in place of rows that are left out. Most images have none.
const FOLD_CSS: &str = ".wavesnap .fold{fill:var(--ws-muted);fill-opacity:.1}";

/// Style of bars. Most images have none.
const BAR_CSS: &str = ".wavesnap .track{fill:var(--ws-grid)}.wavesnap .bar{fill:var(--ws-same)}";

/// The text of a cell. If it starts with a bar, that one is drawn.
pub(super) fn value(body: &mut String, x: f64, y: f64, class: &str, content: &str) {
    let Some((full, rest)) = super::table::bar_of(content) else {
        text(body, x, y, class, content);
        return;
    };
    let own = class.split(' ').next().filter(|class| !class.is_empty());
    for (class, count) in [("track", super::table::BAR), (own.unwrap_or("bar"), full)] {
        if count > 0 {
            #[allow(clippy::cast_precision_loss, reason = "a few characters")]
            let width = count as f64 * CHAR;
            let _ = write!(
                body,
                r#"<rect class="{class}" x="{}" y="{}" width="{}" height="8"/>"#,
                n(x),
                n(y - 8.0),
                n(width),
            );
        }
    }
    #[allow(clippy::cast_precision_loss, reason = "a few characters")]
    let after = x + (super::table::BAR + 1) as f64 * CHAR;
    text(body, after, y, class, rest);
}

/// The style of bars, if an image has any.
pub(super) fn bar_style(body: &str) -> &'static str {
    if body.contains(r#"<rect class="track""#) {
        BAR_CSS
    } else {
        ""
    }
}

/// Where the columns and the participants of a diagram are.
struct Places {
    /// Where each column of cells starts, in characters.
    columns: Vec<usize>,
    /// Where the participants start.
    left: usize,
    layout: Layout,
    /// Where each level of rulers starts, from the end of the layout, and the end of the last one.
    levels: Vec<usize>,
    /// The rows that are left out.
    folds: Vec<Range<usize>>,
    /// Whether numbers say what their bits are, for the web page.
    with_bits: bool,
}

impl Places {
    /// `indent`: free on the left, in characters. `most`: how wide it should be at most.
    fn new(grid: &Grid, indent: usize, most: usize, folds: Vec<Range<usize>>) -> Self {
        let chars = |s: &str| s.chars().count();
        let mut lines = Vec::new();
        let mut next = 0;
        for fold in &folds {
            lines.extend(&grid.lines[next..fold.start]);
            next = fold.end;
        }
        lines.extend(&grid.lines[next..]);
        let mut columns = Vec::new();
        // Rows that are gone or new have a sign in front, as in any diff.
        let sign = grid.sides.sign(Mark::Same).chars().count();
        let mut left = indent + if grid.has_signs() { sign } else { 0 };
        let mut c = 0;
        for heading in &grid.headings {
            let start = left;
            for _ in 0..heading.columns {
                let widest = lines.iter().map(|line| width_of(&line.cells[c])).max();
                columns.push(left);
                left += widest.unwrap_or(0) + 3;
                c += 1;
            }
            left = left.max(start + chars(&heading.text) + 3);
        }
        let levels = levels(&grid.spans, SVG_SPAN.0, SVG_SPAN.1);
        let layout = Layout::of(
            &grid.lanes,
            &lines,
            most.saturating_sub(left + levels.last().copied().unwrap_or(0)),
            Medium::Svg,
        );
        Self {
            columns,
            left,
            layout,
            levels,
            folds,
            with_bits: false,
        }
    }

    fn width(&self) -> usize {
        self.left + self.layout.width + self.levels.last().copied().unwrap_or(0)
    }
}

/// The SVG image of a grid with messages.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn svg(grid: &Grid) -> String {
    let places = Places::new(grid, 0, SVG_CHARS, grid.folds());
    let legend = Columns::new(&grid.short, SVG_CHARS);
    let key = if grid.is_diff {
        key_width(&grid.sides)
    } else {
        0
    };
    let width_chars = places.width().max(legend.width).max(key).max(60);
    let width = 2.0 * MARGIN + width_chars as f64 * CHAR;

    let mut body = String::new();
    let mut y = MARGIN;
    if let Some(title) = &grid.title {
        for line in wrap(title, width_chars) {
            text(&mut body, MARGIN, y + FONT, "", &line);
            y += FONT + 8.0;
        }
    }
    y = legend_svg(&mut body, &legend, y);
    if grid.is_diff {
        y += FONT;
        colors(&mut body, y, grid.has_failures(), &grid.sides);
        y += 8.0;
    }
    y = rows(&mut body, grid, &places, y + 22.0, width);
    y += 4.0;
    for note in &grid.notes {
        y = wrapped(&mut body, MARGIN, y, width, 4.0, note);
    }
    let mut styles = styles(grid.has_markers());
    if !places.folds.is_empty() {
        styles.push_str(FOLD_CSS);
    }
    styles.push_str(bar_style(&body));
    page(
        [width, y + MARGIN],
        &body,
        &styles,
        grid.mark.as_deref(),
        &grid.sides,
    )
}

/// A diagram in pieces, for a page that can show more or fewer of its rows.
pub(super) struct Pieces {
    /// The image with the headings, but without rows.
    pub(super) shell: String,
    pub(super) width: f64,
    /// Where the first row starts.
    pub(super) top: f64,
    /// Where the lines of the participants are.
    pub(super) lanes: Vec<f64>,
    pub(super) rows: Vec<Piece>,
    /// The arrows from one row to another.
    pub(super) flights: Vec<Slant>,
    pub(super) rulers: Vec<Ruler>,
}

/// A row that starts at y = 0.
pub(super) struct Piece {
    pub(super) height: f64,
    /// Where its arrow is.
    pub(super) base: f64,
    /// Where arrows from other rows must not go through.
    pub(super) taken: Vec<Rect>,
    pub(super) svg: String,
}

/// The bracket of a [`Span`], which the page draws from one row to another.
pub(super) struct Ruler {
    pub(super) ends: [Place; 2],
    /// A marker is complete in `label`.
    pub(super) is_point: bool,
    pub(super) is_whole: bool,
    pub(super) class: &'static str,
    /// Where the dotted lines start that go to it, and whether it starts there.
    pub(super) reached: Vec<(f64, bool)>,
    pub(super) x: f64,
    /// Its text, as if it were at y = 0.
    pub(super) label: String,
}

/// All rows of a diagram, without what the page writes itself.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn pieces(grid: &Grid) -> Pieces {
    let places = Places {
        with_bits: true,
        ..Places::new(grid, 0, SVG_CHARS, Vec::new())
    };
    let width = 2.0 * MARGIN + places.width() as f64 * CHAR;
    let mut body = String::new();
    let lane_x = headings(&mut body, grid, &places, 22.0);
    let end_of = |(row, is_start): (usize, bool)| (end_of(grid, &places, &lane_x, row), is_start);
    let ruler = |span: &Span| {
        let x = ruler_x(&places, span);
        let mut label = String::new();
        if span.is_point {
            marker(&mut label, grid, &places, span, (&lane_x, x));
        } else {
            ruler_label(&mut label, grid, span, [x, 0.0]);
        }
        Ruler {
            ends: span.ends,
            is_point: span.is_point,
            is_whole: span.is_whole,
            class: ruler_class(span),
            reached: reached(span).map(end_of).collect(),
            x,
            label,
        }
    };
    let takes_time = grid.lines.iter().any(Line::takes_time);
    let mut rows: Vec<Piece> = (grid.lines.iter())
        .map(|line| {
            let (mut svg, mut drawn) = (String::new(), vec![0.0; lane_x.len()]);
            let at = (&lane_x[..], &mut drawn[..]);
            let (base, height) = row(&mut svg, grid, line, &places, at, 0.0, width);
            // If the page hides what is gone or new, the lines of the participants go on behind it.
            let class = match line.mark {
                Mark::Same => None,
                Mark::Gone => Some("gone"),
                Mark::New => Some("fresh"),
            };
            for (x, from) in lane_x.iter().zip(&drawn) {
                if let Some(class) = class.filter(|_| *from > 0.0) {
                    let (x, height) = (n(*x), n(height));
                    let _ = write!(
                        svg,
                        r#"<path class="lane without-{class}" d="M{x} 0V{height}"/>"#
                    );
                }
                lane(&mut svg, *x, *from, height);
            }
            let taken = if takes_time {
                texts_of(line, &places, left_of(&places, &lane_x), 0.0)
            } else {
                Vec::new()
            };
            Piece {
                height,
                base,
                taken,
                svg,
            }
        })
        .collect();
    if let Some(last) = rows.last_mut() {
        if grid.lines.last().is_some_and(|line| line.is_end) {
            last.base = last.height;
            for x in &lane_x {
                end_of_lane(&mut last.svg, *x, last.height);
            }
            last.height += 8.0;
        } else {
            for x in &lane_x {
                lane(&mut last.svg, *x, last.height, last.height + 12.0);
            }
            last.height += 12.0;
        }
    }
    Pieces {
        shell: page(
            [width, 0.0],
            &body,
            &(styles(true) + BAR_CSS),
            None,
            &grid.sides,
        ),
        width,
        top: 28.0,
        flights: flights(grid, &lane_x),
        rulers: grid.spans.iter().map(ruler).collect(),
        rows,
        lanes: lane_x,
    }
}

/// The styles of a diagram, `with_markers` or without.
pub(super) fn styles(with_markers: bool) -> String {
    let markers = if with_markers { MOMENT_CSS } else { "" };
    format!("{COLORS}{CSS}{markers}")
}

/// Parts of a diagram with their letters from `y` on, next to each other if two are at most `width` wide.
/// Returns the y below them, and how wide the image has to be.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn parts<'a>(
    body: &mut String,
    parts: impl Iterator<Item = (char, &'a Grid)>,
    mut y: f64,
    width: f64,
) -> (f64, f64) {
    // Between the letter and the first column.
    const INDENT: usize = 3;
    let half = (width - 2.0 * MARGIN) / 2.0;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a few hundred characters"
    )]
    let most = ((half / CHAR) as usize).saturating_sub(4);
    let mut all = width;
    // Up to where a row is taken, and how low it reaches.
    let (mut x, mut bottom) = (0.0, y);
    for (letter, grid) in parts {
        let places = Places::new(grid, INDENT, most, Vec::new());
        let own = 2.0 * MARGIN + places.width() as f64 * CHAR;
        if x > 0.0 && x + own > width {
            (x, y) = (0.0, bottom);
        }
        let mut content = String::new();
        let top = 40.0;
        number(&mut content, "", MARGIN + RADIUS, top - 4.0, letter);
        let end = rows(&mut content, grid, &places, top, own);
        let _ = write!(
            body,
            r#"<g transform="translate({} {})">{content}</g>"#,
            n(x),
            n(y),
        );
        bottom = f64::max(bottom, y + end);
        all = all.max(x + own);
        x += own.max(half + MARGIN);
    }
    (bottom, all)
}

/// The headings on the baseline `y`. Returns where the lines of the participants are.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn headings(body: &mut String, grid: &Grid, places: &Places, y: f64) -> Vec<f64> {
    let x_of = |chars: usize| MARGIN + chars as f64 * CHAR;
    let mut columns = places.columns.iter();
    for heading in &grid.headings {
        if let Some(x) = columns.next() {
            text(body, x_of(*x), y, "muted", &heading.text);
        }
        columns.by_ref().take(heading.columns - 1).for_each(drop);
    }
    let lanes = places.layout.lanes.iter();
    let lane_x: Vec<f64> = lanes.map(|x| x_of(places.left + x)).collect();
    for (name, x) in grid.lanes.iter().zip(&lane_x) {
        let half = name.chars().count() as f64 * CHAR / 2.0;
        let _ = write!(
            body,
            r#"<rect class="box" x="{}" y="{}" width="{}" height="20"/>"#,
            n(x - half - 6.0),
            n(y - 14.0),
            n(2.0 * half + 12.0)
        );
        text(body, x - half, y, "", name);
    }
    lane_x
}

/// The headings on the baseline `y`, and the rows below them, up to `width`. Returns the y below them.
fn rows(body: &mut String, grid: &Grid, places: &Places, mut y: f64, width: f64) -> f64 {
    let lane_x = headings(body, grid, places, y);
    y += 6.0;
    // Up to where the line of each participant is drawn. It leaves out labels.
    let mut drawn = vec![y; lane_x.len()];
    // The arrow of each row.
    let mut bases = Vec::new();
    // Where arrows to other rows must not go through.
    let takes_time = grid.lines.iter().any(Line::takes_time);
    let mut taken = Vec::new();
    let mut folds = places.folds.iter().peekable();
    for (i, line) in grid.lines.iter().enumerate() {
        if let Some(fold) = folds.peek().filter(|fold| fold.contains(&i)) {
            if fold.start == i {
                let what = format!("⋯ {} {}", fold.len(), grid.what_is_in(fold));
                y = fold_svg(body, &what, (&lane_x, &mut drawn), y, width);
            }
            bases.push(None);
            if fold.end == i + 1 {
                folds.next();
            }
            continue;
        }
        if takes_time {
            taken.extend(texts_of(line, places, left_of(places, &lane_x), y));
        }
        let base;
        (base, y) = row(body, grid, line, places, (&lane_x, &mut drawn), y, width);
        bases.push(Some(base));
    }
    let has_end = grid.lines.last().is_some_and(|line| line.is_end);
    if !has_end {
        y += 12.0;
    }
    if has_end && let Some(base) = bases.last_mut() {
        *base = Some(y);
    }
    for flight in flights(grid, &lane_x) {
        let [Some(from), to] = [Some(flight.row), flight.to].map(|row| bases[row?]) else {
            continue;
        };
        if flight.to.is_none() || to.is_some() {
            flight_svg(body, &flight, from, to, &taken);
        }
    }
    spans_svg(body, grid, places, &lane_x, &bases);
    for (x, from) in lane_x.iter().zip(&drawn) {
        lane(body, *x, *from, y);
        if has_end {
            end_of_lane(body, *x, y);
        }
    }
    if has_end { y + 8.0 } else { y }
}

/// An arrow from a row to another one.
pub(super) struct Slant {
    pub(super) row: usize,
    /// The row in which it arrives. `None`: it never does.
    pub(super) to: Option<usize>,
    /// Where the lines of both participants are.
    pub(super) x: [f64; 2],
    pub(super) class: &'static str,
}

/// The arrows of all messages that take time.
fn flights(grid: &Grid, lane_x: &[f64]) -> Vec<Slant> {
    let class = |mark| match mark {
        Mark::Same => "",
        Mark::Gone => "gone",
        Mark::New => "fresh",
    };
    let of_line = |(row, line): (usize, &Line)| {
        let arrow = line.arrow.as_ref()?;
        let all = class(line.mark);
        let slants = arrow.flights.iter().map(move |flight| Slant {
            row,
            to: flight.to,
            x: [lane_x[arrow.from], lane_x[arrow.to]],
            class: if all.is_empty() {
                class(flight.mark)
            } else {
                all
            },
        });
        Some(slants.collect::<Vec<_>>())
    };
    let lines = grid.lines.iter().enumerate();
    lines.filter_map(of_line).flatten().collect()
}

/// Draws an arrow from one row to another one, or to a cross.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn flight_svg(body: &mut String, flight: &Slant, from: f64, to: Option<f64>, taken: &[Rect]) {
    let class = flight.class;
    let (line, head) = (format!("arrow {class}"), format!("head {class}"));
    let classes = Classes {
        line: line.trim_end(),
        head: head.trim_end(),
    };
    let [a, b] = flight.x;
    if a.total_cmp(&b).is_ne() {
        if let Some(to) = to {
            slant::arrow(body, &classes, [a, from], [b, to], taken);
        } else {
            let cross = [a + LOST_AT * (b - a), from + LOST];
            slant::lost(body, &classes, [a, from], cross, taken);
        }
        return;
    }
    // To oneself: a hook.
    let x = a + (HOOK - 1) as f64 * CHAR;
    let _ = write!(
        body,
        r#"<path class="{}" d="M{} {}H{}"/>"#,
        classes.line,
        n(a),
        n(from),
        n(x)
    );
    match to {
        Some(to) => {
            let down = slant::line([x, from], [x, to], taken);
            let _ = write!(body, r#"<path class="{}" d="{down}"/>"#, classes.line);
            slant::arrow(body, &classes, [x, to], [a, to], &[]);
        }
        None => slant::lost(body, &classes, [x, from], [x, from + LOST], &[]),
    }
}

/// Where the diagram starts, as its columns are in characters.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn left_of(places: &Places, lane_x: &[f64]) -> f64 {
    let first = places.layout.lanes.first().copied().unwrap_or(0);
    lane_x
        .first()
        .map_or(0.0, |x| x - MARGIN - first as f64 * CHAR)
}

/// Where the texts of a row at `y` are, next to the lines of the participants.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn texts_of(line: &Line, places: &Places, left: f64, y: f64) -> Vec<Rect> {
    let layout = &places.layout;
    let rect = |start: usize, count: usize, baseline: f64| {
        let x = left + MARGIN + start as f64 * CHAR;
        Rect {
            x: (x, x + count as f64 * CHAR),
            y: (baseline - FONT, baseline + 4.0),
        }
    };
    if let Some(text) = &line.log {
        let lines = layout.log_label(text).into_iter().zip(0_u8..);
        let first = y + ABOVE + BELOW + 4.0;
        return lines
            .map(|((start, text), i)| {
                rect(start, text.chars().count(), first + f64::from(i) * LINE)
            })
            .collect();
    }
    let Some(arrow) = &line.arrow else {
        return Vec::new();
    };
    let mut baseline = y + ABOVE;
    let mut all: Vec<Rect> = (layout.label(arrow).into_iter())
        .map(|(start, items)| {
            baseline += LINE;
            rect(start, layout.width_of(&items), baseline)
        })
        .collect();
    let explanations = layout.explanations(arrow);
    let first = baseline + BELOW + depth(arrow) + 5.0;
    all.extend(
        explanations
            .iter()
            .zip(1_u8..)
            .map(|((start, _, item), i)| {
                let count = item.width(layout.medium) + 2;
                rect(*start, count, first + f64::from(i) * LINE)
            }),
    );
    all
}

/// How far an arrow goes down that never arrives, and after which part of its way.
pub(super) const LOST: f64 = 16.0;
pub(super) const LOST_AT: f64 = 0.55;

/// The room that a cross needs below the line of its message.
fn depth(arrow: &Arrow) -> f64 {
    let is_lost = arrow.flights.iter().any(|flight| flight.to.is_none());
    if is_lost { LOST } else { 0.0 }
}

/// Where the recording ends, so do the lines of the participants.
fn end_of_lane(body: &mut String, x: f64, y: f64) {
    let (left, right) = (n(x - 7.0), n(x + 7.0));
    let _ = write!(body, r#"<path class="end" d="M{left} {}H{right}"/>"#, n(y));
}

/// How high the band is that stands for rows that are left out, and the room above it.
const FOLD_HEIGHT: f64 = 24.0;
const ABOVE_FOLD: f64 = 12.0;

/// The band in place of rows that are left out. Returns the y below it.
fn fold_svg(
    body: &mut String,
    what: &str,
    (lane_x, drawn): (&[f64], &mut [f64]),
    y: f64,
    width: f64,
) -> f64 {
    let top = y + ABOVE_FOLD;
    let bottom = top + FOLD_HEIGHT;
    for (x, from) in lane_x.iter().zip(drawn) {
        lane(body, *x, *from, top);
        *from = bottom;
    }
    let _ = write!(
        body,
        r#"<rect class="fold" x="4" y="{}" width="{}" height="{}"/>"#,
        n(top),
        n(width - 8.0),
        n(FOLD_HEIGHT),
    );
    text(body, MARGIN, top + 16.0, "muted", what);
    bottom
}

/// The rulers to the right of the arrows, whose rows are at `bases`. One with an end that isn't shown is left out.
fn spans_svg(
    body: &mut String,
    grid: &Grid,
    places: &Places,
    lane_x: &[f64],
    bases: &[Option<f64>],
) {
    for span in &grid.spans {
        let [Some(from), Some(to)] = span.ends.map(|end| height_of(end, bases)) else {
            continue;
        };
        let x = ruler_x(places, span);
        if span.is_point {
            let _ = write!(body, r#"<g transform="translate(0 {})">"#, n(from));
            marker(body, grid, places, span, (lane_x, x));
            body.push_str("</g>");
            continue;
        }
        for (row, is_start) in reached(span) {
            let end = end_of(grid, places, lane_x, row);
            let y = if is_start { from } else { to };
            let _ = write!(
                body,
                r#"<path class="reach" d="M{} {}H{}"/>"#,
                n(end),
                n(y),
                n(x - 8.0),
            );
        }
        let class = match ruler_class(span) {
            "" => String::new(),
            class => format!(" {class}"),
        };
        // An open end has an arrow, as in curves.
        let last = if span.is_whole {
            format!("H{}", n(x - 6.0))
        } else {
            format!(
                "M{} {}L{} {}L{} {}",
                n(x - 4.0),
                n(to - 7.0),
                n(x),
                n(to),
                n(x + 4.0),
                n(to - 7.0)
            )
        };
        let _ = write!(
            body,
            r#"<path class="ruler{class}" d="M{} {}H{}V{}{last}"/>"#,
            n(x - 6.0),
            n(from),
            n(x),
            n(to),
        );
        ruler_label(body, grid, span, [x, f64::midpoint(from, to) + 4.0]);
    }
}

#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn ruler_x(places: &Places, span: &Span) -> f64 {
    let chars = places.left + places.layout.width + places.levels[span.level];
    MARGIN + chars as f64 * CHAR + 20.0
}

fn ruler_class(span: &Span) -> &'static str {
    match span.mark {
        Mark::Same => "",
        Mark::Gone => "gone",
        Mark::New => "fresh",
    }
}

/// The rows from which a dotted line goes to the ruler, and whether it starts there.
fn reached(span: &Span) -> impl Iterator<Item = (usize, bool)> {
    let ends = span.ends.into_iter().zip([true, false]);
    ends.filter_map(|(end, is_start)| match end {
        Place::Row(row) if span.is_whole || is_start => Some((row, is_start)),
        _ => None,
    })
}

/// How high a place is, if its row is at `bases`.
fn height_of(place: Place, bases: &[Option<f64>]) -> Option<f64> {
    let base = bases[place.row()]?;
    Some(match place {
        Place::Row(_) => base,
        Place::Before(_) => base - BETWEEN,
        Place::After(row) => match bases.get(row + 1) {
            Some(Some(next)) => f64::midpoint(base, *next),
            _ => base + BETWEEN / 2.0,
        },
    })
}

/// A marker at y = 0: a line from the cells to its name, but not through the messages.
fn marker(
    body: &mut String,
    grid: &Grid,
    places: &Places,
    span: &Span,
    (lane_x, x): (&[f64], f64),
) {
    let class = ruler_class(span);
    if let Place::Row(row) = span.ends[0] {
        // It happens together with the message.
        let from = end_of(grid, places, lane_x, row);
        let _ = write!(body, r#"<path class="reach" d="M{} 0H{}"/>"#, n(from), n(x));
        text(
            body,
            x + 8.0,
            4.0,
            format!("moment {class}").trim_end(),
            "◂",
        );
        text(body, x + 22.0, 4.0, class, &span.label);
        return;
    }
    let (first, last) = (lane_x.first(), lane_x.last());
    let mut d = String::new();
    if let Some(first) = first.filter(|_| !places.columns.is_empty()) {
        let _ = write!(d, "M{} 0H{}", n(MARGIN), n(first - 8.0));
    }
    if let Some(last) = last {
        let _ = write!(d, "M{} 0H{}", n(last + 8.0), n(x));
    }
    let _ = write!(
        body,
        r#"<path class="{}" d="{d}"/>"#,
        format!("moment {class}").trim_end()
    );
    text(
        body,
        x + 8.0,
        4.0,
        format!("moment {class}").trim_end(),
        "◂",
    );
    text(body, x + 22.0, 4.0, class, &span.label);
}

/// Where a dotted line to a ruler can start in a row.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn end_of(grid: &Grid, places: &Places, lane_x: &[f64], row: usize) -> f64 {
    let arrow = grid.lines[row].arrow.as_ref();
    let end = arrow.map_or_else(
        || MARGIN + (places.left + places.layout.width) as f64 * CHAR,
        |arrow| lane_x[arrow.from.max(arrow.to)],
    );
    end + 6.0
}

/// What stands next to the ruler at `x`.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn ruler_label(body: &mut String, grid: &Grid, span: &Span, [x, y]: [f64; 2]) {
    let class = ruler_class(span);
    let chars = |text: &str| text.chars().count() as f64 * CHAR;
    let _ = write!(
        body,
        r#"<rect class="{}" x="{}" y="{}" width="{}" height="19" rx="3"/>"#,
        format!("explains {class}").trim_end(),
        n(x + 8.0),
        n(y - FONT - 1.0),
        n(chars(&span.label) + 12.0),
    );
    text(body, x + 14.0, y, class, &span.label);
    let x = x + 14.0 + chars(&span.label) + 16.0;
    match &span.old {
        Some(old) => {
            let fails = Pair::of(span.fails, &grid.sides);
            pair(body, [x, y], [old, &span.length], None, fails);
        }
        None => text(body, x, y, class, &span.length),
    }
}

/// The explanations of abbreviations. Returns the y below them.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn legend_svg(body: &mut String, legend: &Columns, mut y: f64) -> f64 {
    for line in &legend.lines {
        y += FONT + 4.0;
        for place in line {
            let x_of = |chars: usize| MARGIN + chars as f64 * CHAR;
            text(body, x_of(place.x), y - 2.0, "", &place.short);
            text(
                body,
                x_of(place.meaning_x),
                y - 2.0,
                "muted",
                &place.meaning,
            );
        }
    }
    if legend.lines.is_empty() { y } else { y + 8.0 }
}

fn lane(body: &mut String, x: f64, from: f64, to: f64) {
    let _ = write!(
        body,
        r#"<path class="lane" d="M{} {}V{}"/>"#,
        n(x),
        n(from),
        n(to)
    );
}

/// The background of what is `gone` or `fresh`.
fn area(body: &mut String, class: &str, x: f64, y: f64, width: f64, height: f64) {
    let _ = write!(
        body,
        r#"<rect class="area {class}" x="{}" y="{}" width="{}" height="{}"/>"#,
        n(x),
        n(y),
        n(width),
        n(height)
    );
}

/// The background of a text of `count` characters on the baseline `y`.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn wash(body: &mut String, class: &str, x: f64, y: f64, count: usize) {
    area(
        body,
        class,
        x - 3.0,
        y - 11.0,
        count as f64 * CHAR + 6.0,
        15.0,
    );
}

/// How many characters [`colors`] needs: `0 accepted   1 new   0 1 fails`.
pub(super) fn key_width(sides: &Sides) -> usize {
    let names = sides.names();
    names
        .iter()
        .map(|name| name.chars().count() + 5)
        .sum::<usize>()
        + 12
}

/// What the colors mean, on the baseline `y`.
#[allow(clippy::cast_precision_loss, reason = "short words")]
pub(super) fn colors(body: &mut String, y: f64, something_fails: bool, sides: &Sides) {
    let mut x = MARGIN;
    let [old, new] = sides.names();
    for (class, sample, meaning) in [("gone struck", "0", old), ("fresh strong", "1", new)] {
        text(body, x, y, class, sample);
        text(body, x + 2.0 * CHAR, y, "muted", meaning);
        x += (meaning.chars().count() + 5) as f64 * CHAR;
    }
    if something_fails {
        pair(body, [x, y], ["0", "1"], None, Pair::Fails);
        text(body, x + 4.0 * CHAR, y, "muted", sides.fails());
    }
}

/// How many characters a cell needs.
pub(super) fn width_of(cell: &Shown) -> usize {
    let chars = |s: &str| s.chars().count();
    match cell {
        // The log has rows of its own here.
        Shown::Nothing | Shown::Log(_) => 0,
        Shown::Way { .. } => way::CHARS,
        Shown::Same(cell) => chars(&cell.text),
        Shown::Differs {
            old,
            new,
            tolerance,
            ..
        } => {
            let tolerance = tolerance.as_ref().map_or(0, |t| 1 + chars(t));
            chars(old) + 1 + chars(new) + tolerance
        }
    }
}

/// How two values that aren't the same are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pair {
    /// The test fails because of them, so they have a background.
    Fails,
    /// The tolerance allows it.
    Differs,
    /// The same for two recordings with names: they agree.
    Agrees,
}

impl Pair {
    pub(super) fn of(fails: bool, sides: &Sides) -> Self {
        match (fails, sides.are_named()) {
            (true, _) => Self::Fails,
            (false, false) => Self::Differs,
            (false, true) => Self::Agrees,
        }
    }
}

/// The accepted and the new value of a cell, and the tolerance.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn pair(
    body: &mut String,
    [x, y]: [f64; 2],
    [old, new]: [&str; 2],
    tolerance: Option<&str>,
    how: Pair,
) {
    let count = |s: &str| s.chars().count();
    let after = |x: f64, s: &str| x + (count(s) + 1) as f64 * CHAR;
    let new_x = after(x, old);
    if how == Pair::Fails {
        wash(body, "gone", x, y, count(old));
        wash(body, "fresh", new_x, y, count(new));
    }
    let [old_class, new_class] = match how {
        Pair::Agrees => ["blue"; 2],
        Pair::Fails | Pair::Differs => ["gone struck", "fresh strong"],
    };
    value(body, x, y, old_class, old);
    value(body, new_x, y, new_class, new);
    if let Some(tolerance) = tolerance {
        text(body, after(new_x, new), y, "muted", tolerance);
    }
}

/// The name and the fields of a message, in lines below `baseline`.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn label_svg(
    body: &mut String,
    labels: &[(usize, Vec<&Item>)],
    all: Option<&'static str>,
    (sides, with_bits): (&Sides, bool),
    (lane_x, drawn): (&[f64], &mut [f64]),
    [left, mut baseline]: [f64; 2],
) {
    let x_of = |chars: usize| left + MARGIN + chars as f64 * CHAR;
    for (start, items) in labels {
        baseline += LINE;
        let mut x = x_of(*start);
        let line_start = x;
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                x += FIELD_GAP as f64 * CHAR;
            }
            let register = item.register.as_ref().filter(|_| with_bits);
            for (k, (part, tone)) in item.parts.iter().enumerate() {
                if k > 0 {
                    x += CHAR;
                }
                // After the name of the field.
                if k == 1 {
                    open_register(body, register);
                }
                let class = match (tone, all) {
                    (Tone::Old | Tone::New, None) if item.agrees(sides) => "blue",
                    (Tone::Name, Some("gone")) => "gone strong",
                    (Tone::Name, Some(_)) | (Tone::New, None) => "fresh strong",
                    (_, Some(class)) => class,
                    (Tone::Name, None) => "strong",
                    (Tone::Field | Tone::Allowed | Tone::Exceeded, None) => "muted",
                    (Tone::Value, None) => "",
                    (Tone::Old, None) => "gone struck",
                };
                if let (Tone::Old | Tone::New, None, true) = (tone, all, item.differs()) {
                    let class = if *tone == Tone::Old { "gone" } else { "fresh" };
                    wash(body, class, x, baseline, part.chars().count());
                }
                text(body, x, baseline, class, part);
                x += part.chars().count() as f64 * CHAR;
            }
            close_register(body, register);
        }
        // Lines that the label covers end above it.
        for (lane_at, from) in lane_x.iter().zip(drawn.iter_mut()) {
            if *lane_at > line_start - 3.0 && *lane_at < x + 3.0 {
                let above = baseline - FONT;
                if above > *from {
                    lane(body, *lane_at, *from, above);
                }
                *from = baseline + 4.0;
            }
        }
    }
}

/// A group around a number whose bits have names.
fn open_register(body: &mut String, register: Option<&NamedBits>) {
    if let Some(register) = register {
        let _ = write!(body, "<g{}>", register.attribute());
    }
}

fn close_register(body: &mut String, register: Option<&NamedBits>) {
    if register.is_some() {
        body.push_str("</g>");
    }
}

/// The explanations of the arrow at `base`, in a box below it.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn explanations_svg(
    body: &mut String,
    lines: &[(usize, Begins, Item)],
    (all, fails): (Option<&'static str>, bool),
    (lane_x, drawn): (&[f64], &mut [f64]),
    left: f64,
    base: f64,
) {
    // The room for the mark, which is only in the terminal, is half on each side.
    let x_of = |chars: usize| left + MARGIN + (chars + 1) as f64 * CHAR;
    let from = lines.iter().map(|line| line.0).min().unwrap_or(0);
    let to = lines
        .iter()
        .map(|line| line.0 + line.2.width(Medium::Svg))
        .max();
    let (from, to) = (x_of(from) - 6.0, x_of(to.unwrap_or(0)) + 6.0);
    let (top, height) = (base + 6.0, lines.len() as f64 * LINE + 4.0);
    let _ = write!(
        body,
        r#"<rect class="{}" x="{}" y="{}" width="{}" height="{}" rx="3"/>"#,
        format!("explains {}", all.unwrap_or_default()).trim_end(),
        n(from),
        n(top),
        n(to - from),
        n(height),
    );
    for (i, (start, _, item)) in lines.iter().enumerate() {
        let y = top + 1.0 + (i + 1) as f64 * LINE - 2.0;
        let mut x = x_of(*start);
        for (content, tone) in &item.parts {
            let (side, class) = match tone {
                Tone::Old => (Some("gone"), "gone struck"),
                Tone::New => (Some("fresh"), "fresh strong explained"),
                _ => (None, ""),
            };
            let count = content.chars().count();
            if let Some(side) = side.filter(|_| fails && all.is_none()) {
                wash(body, side, x, y, count);
            }
            text(body, x, y, all.unwrap_or(class), content);
            x += (count + 1) as f64 * CHAR;
        }
    }
    for (lane_at, drawn_to) in lane_x.iter().zip(drawn.iter_mut()) {
        if from - 1.0 < *lane_at && *lane_at < to + 1.0 {
            if top > *drawn_to {
                lane(body, *lane_at, *drawn_to, top);
            }
            *drawn_to = top + height;
        }
    }
}

/// The lines of a log entry, the last one at `base`: text in a dotted line, which hides the lines of the
/// participants behind the text.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn log_svg(
    body: &mut String,
    layout: &Layout,
    lines: &[(usize, String)],
    all: Option<&'static str>,
    (lane_x, drawn): (&[f64], &mut [f64]),
    left: f64,
    base: f64,
) {
    let class = all.unwrap_or("");
    let x_of = |chars: usize| left + MARGIN + chars as f64 * CHAR;
    let (from, to) = layout.across();
    for (i, (start, content)) in lines.iter().enumerate() {
        let y = base - (lines.len() - 1 - i) as f64 * LINE;
        let (x, end) = (x_of(*start), x_of(start + content.chars().count()));
        for (a, b) in [(x_of(from) - CHAR, x - CHAR), (end + CHAR, x_of(to) + CHAR)] {
            let _ = write!(
                body,
                r#"<path class="log {class}" d="M{} {}H{}"/>"#,
                n(a),
                n(y),
                n(b)
            );
        }
        text(body, x, y + 4.0, class, content);
        for (lane_at, from) in lane_x.iter().zip(drawn.iter_mut()) {
            if *lane_at > x - 3.0 && *lane_at < end + 3.0 {
                let above = y + 4.0 - FONT;
                if above > *from {
                    lane(body, *lane_at, *from, above);
                }
                *from = y + 8.0;
            }
        }
    }
}

/// A row at `y`; returns the y of its arrow, and the y below it.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn row(
    body: &mut String,
    grid: &Grid,
    line: &Line,
    places: &Places,
    (lane_x, drawn): (&[f64], &mut [f64]),
    y: f64,
    width: f64,
) -> (f64, f64) {
    let (layout, columns) = (&places.layout, &places.columns);
    let x_of = |chars: usize| MARGIN + chars as f64 * CHAR;
    let labels = line.arrow.as_ref().map(|arrow| layout.label(arrow));
    let log = line.log.as_ref().map(|text| layout.log_label(text));
    let count = match (&labels, &log) {
        (Some(labels), _) => labels.len(),
        // The last line is as high as the times.
        (None, Some(lines)) => lines.len() - 1,
        (None, None) => usize::from(!line.is_end && line.arrival.is_none()),
    };
    let base = y + ABOVE + count as f64 * LINE + BELOW;
    let explanations = (line.arrow.as_ref()).map_or_else(Vec::new, |a| layout.explanations(a));
    let depth = line.arrow.as_ref().map_or(0.0, depth);
    let below = if explanations.is_empty() {
        depth
    } else {
        depth + explanations.len() as f64 * LINE + 12.0
    };
    let all = match line.mark {
        Mark::Same => None,
        Mark::Gone => Some("gone"),
        Mark::New => Some("fresh"),
    };
    if let Some(class) = all {
        area(
            body,
            class,
            4.0,
            y + 9.0,
            width - 8.0,
            base + below - y - 1.0,
        );
        text(
            body,
            MARGIN,
            base + 4.0,
            class,
            grid.sides.sign(line.mark).trim_end(),
        );
    }
    for (cell, x) in line.cells.iter().zip(columns) {
        let x = x_of(*x);
        let register = cell.register().filter(|_| places.with_bits);
        open_register(body, register);
        match cell {
            Shown::Nothing | Shown::Log(_) => {}
            Shown::Way { old, new, .. } => {
                let class = match (all, old) {
                    (Some("gone"), _) => "gone-line",
                    (Some(_), _) | (None, Some(_)) => "fresh-line",
                    (None, None) => "new",
                };
                for (way, class) in [(old, "gone-line"), (new, class)] {
                    if let Some(way) = way {
                        let d = way.path([x, base - 10.0], [way::CHARS as f64 * CHAR, 14.0]);
                        let _ = write!(body, r#"<path class="{class}" d="{d}"/>"#);
                    }
                }
            }
            Shown::Same(cell) => {
                let is_muted = cell.is_start() || line.arrival.is_some();
                let class = if is_muted { "muted" } else { "" };
                value(body, x, base + 4.0, all.unwrap_or(class), &cell.text);
            }
            Shown::Differs {
                old,
                new,
                tolerance,
                fails,
                ..
            } => pair(
                body,
                [x, base + 4.0],
                [old, new],
                tolerance.as_deref(),
                Pair::of(*fails, &grid.sides),
            ),
        }
        close_register(body, register);
    }
    let left = left_of(places, lane_x);
    if let Some(lines) = log {
        log_svg(body, layout, &lines, all, (lane_x, drawn), left, base);
        return (base, base);
    }
    let (Some(arrow), Some(labels)) = (&line.arrow, labels) else {
        return (base, base);
    };
    let at = [left, y + ABOVE];
    let how = (&grid.sides, places.with_bits);
    label_svg(body, &labels, all, how, (lane_x, drawn), at);
    // One that arrives in another row is drawn when that one has its place.
    if arrow.flights.is_empty() {
        let [from, to] = [arrow.from, arrow.to].map(|lane| lane_x[lane]);
        arrow_svg(body, from, to, base, all.unwrap_or(""));
    }
    if !explanations.is_empty() {
        let from = base + depth;
        let how = (all, arrow.differs());
        explanations_svg(body, &explanations, how, (lane_x, drawn), left, from);
    }
    (base, base + below)
}

#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn arrow_svg(body: &mut String, from: f64, to: f64, y: f64, class: &str) {
    let class = if class.is_empty() {
        String::new()
    } else {
        format!(" {class}")
    };
    let hook = (HOOK - 1) as f64 * CHAR;
    let (d, back) = if from.total_cmp(&to).is_eq() {
        (
            format!(
                "M{} {}H{}V{}H{}",
                n(from),
                n(y - 10.0),
                n(from + hook),
                n(y),
                n(to + 1.0)
            ),
            8.0,
        )
    } else {
        let back = if from < to { -8.0 } else { 8.0 };
        (
            format!("M{} {}H{}", n(from), n(y), n(to + back / 8.0)),
            back,
        )
    };
    let _ = write!(
        body,
        r#"<path class="arrow{class}" d="{d}"/><path class="head{class}" d="M{} {}L{} {}V{}Z"/>"#,
        n(to),
        n(y),
        n(to + back),
        n(y - 4.0),
        n(y + 4.0),
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::super::summary::ELSEWHERE;
    use super::*;
    use crate::diff::tests::pair;
    use crate::representation::{Cut, Output, Representation, Row, Section};
    use crate::{Edge, Radix, Recorder, Recording, SequenceDiagram, Timebase, View, diff};

    /// A valve that is opened: `ramp` in ms, `opened` in cycles of 10 ms.
    fn valve(ramp: u16, opened: u64, last: &str) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        rec.tick(30);
        rec.message_with("plc", "valve", "open", &ramp, |s, ramp| {
            s.field("position", 80_u8).unit("%");
            s.field("ramp", *ramp).unit("ms");
        });
        rec.tick(opened);
        rec.message("valve", "plc", "opened");
        rec.message("valve", "valve", "tick");
        rec.tick(opened + 50);
        rec.message("valve", "plc", last);
        rec.tick(200);
        rec.finish()
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn a_change_in_the_terminal() {
        let (old, new) = (valve(500, 90, "closed"), valve(700, 110, "fault"));
        let view = View::of(SequenceDiagram::of(["plc", "valve"]));
        let opts = TermOptions::default().width(80);
        let text = crate::render::terminal_diff(&old, &new, &diff(&old, &new), &view, &opts);
        assert_eq!(
            lines(&text),
            [
                "  @ [ms]  Δ [ms]      plc                                         valve",
                "  300     300          │── open  position 80 %  ramp 500 → 700 ms ─►│",
                "  1100    600 → 800    │◄───────────────── opened ──────────────────│",
                "  1100    0            │                                            │   tick",
                "                       │                                            │◄─┘",
                "- 1400    500          │◄───────────────── closed ──────────────────│",
                "+ 1600    500          │◄───────────────── fault ───────────────────│",
                "  2010    610 → 410    ┴                                            ┴",
            ]
        );
    }

    /// The radix of a field is that of its path, or else of its name.
    #[test]
    fn fields_have_a_radix() {
        let mut rec = Recorder::new(Timebase::ticks());
        for name in ["a", "b"] {
            rec.message_with("x", "y", name, &(), |s, ()| {
                s.field("word", 255_u8);
            });
        }
        let w = rec.finish();
        let text = |view: View| crate::render::terminal(&w, &view, &TermOptions::default());
        let both = text(View::of(SequenceDiagram::all()).radix("word", Radix::Hex));
        assert_eq!(both.matches("word 0xff").count(), 2, "{both}");
        let one = View::of(SequenceDiagram::all())
            .radix("word", Radix::Hex)
            .radix("b.word", Radix::Bin);
        let one = text(one);
        assert!(
            one.contains("a  word 0xff") && one.contains("b  word 0b1111_1111"),
            "{one}"
        );
    }

    /// Without a message, there is no row for the end, so it has a line.
    #[test]
    fn a_recording_without_messages_still_has_an_end() {
        let ends_at = |tick| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.tick(tick);
            rec.finish()
        };
        let (old, new) = (ends_at(3), ends_at(5));
        let view = View::of(SequenceDiagram::all());
        let opts = TermOptions::default();
        let text = crate::render::terminal_diff(&old, &new, &diff(&old, &new), &view, &opts);
        assert_eq!(text, "end: 4 ticks → 6 ticks\n");
    }

    #[test]
    fn a_narrow_terminal_breaks_labels() {
        let view = View::of(SequenceDiagram::all());
        let opts = TermOptions::default().width(40).ascii(true).color(true);
        let text = crate::render::terminal(&valve(500, 90, "closed"), &view, &opts);
        let plain = text.replace("\x1b[2m", "").replace("\x1b[0m", "");
        assert_eq!(
            lines(&plain)[..5],
            [
                "@ [ms]  dt [ms]   plc              valve",
                "300     300        |      open       |",
                "                   |  position 80 %  |",
                "                   |   ramp 500 ms   |",
                "                   |---------------->|",
            ]
        );
    }

    /// Messages that take time: each arrival has a row.
    fn fieldbus(target_at: u64, is_lost: bool) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let mut on_way = Vec::new();
        for t in 0..14 {
            rec.tick(t);
            for (_, message) in on_way.extract_if(.., |(at, _)| *at == t) {
                rec.arrive(message);
            }
            match t {
                0 => on_way.push((target_at, rec.send("plc", "drive", "target"))),
                2 => on_way.push((3, rec.send("drive", "plc", "actual"))),
                7 => on_way.push((9, rec.send("plc", "plc", "check"))),
                10 => {
                    let at = if is_lost { u64::MAX } else { 11 };
                    on_way.push((at, rec.send("plc", "drive", "heartbeat")));
                }
                _ => {}
            }
        }
        rec.finish()
    }

    #[test]
    fn messages_that_take_time() {
        let (old, new) = (fieldbus(4, false), fieldbus(8, true));
        let view = View::of(SequenceDiagram::all().ruler("answer", "target", "actual"));
        let opts = TermOptions::default().width(70);
        let d = diff(&old, &new);
        insta::assert_snapshot!(crate::render::terminal(&old, &view, &opts), @r"
        @ [ms]  Δ [ms]   plc            drive
        0       0         │─── target ┄┄┄┄│    ┄┐ answer  2 ms
        2       2         │┄┄┄ actual ────│    ┄┘
        3       1         │◄── actual ┄┄┄┄│
        4       4         │┄┄┄ target ───►│
        7       5         │   check       │
                          │──┐            │
        9       2         │◄─┘ check      │
        10      3         │── heartbeat ┄┄│
        11      1         │┄┄ heartbeat ─►│
        14      4         ┴               ┴
        ");
        insta::assert_snapshot!(crate::render::terminal_diff(&old, &new, &d, &view, &opts), @r"
          @ [ms]  Δ [ms]   plc            drive
          0       0         │─── target ┄┄┄┄│    ┄┐ answer  2 ms
          2       2         │┄┄┄ actual ────│    ┄┘
          3       1         │◄── actual ┄┄┄┄│
        - 4       4         │┄┄┄ target ───►│
          7       5         │   check       │
                            │──┐            │
        + 8       8         │┄┄┄ target ───►│
          9       2         │◄─┘ check      │
          10      3         │── heartbeat ✕┄│
        - 11      1         │┄┄ heartbeat ─►│
          14      4         ┴               ┴
        ");
        insta::assert_snapshot!(
            "fieldbus_diff.svg",
            crate::render::document_diff(&old, &new, &d, &view).text
        );
    }

    /// Within the tolerance of the time, an arrival is the same.
    #[test]
    fn arrivals_have_the_tolerance_of_the_time() {
        let record = |arrives: u64, tolerance: u64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
            rec.time_tolerance(Duration::from_millis(tolerance));
            let sent = rec.send("a", "b", "go");
            rec.tick(arrives);
            rec.arrive(sent);
            rec.tick(20);
            rec.finish()
        };
        assert_eq!(diff(&record(5, 1), &record(6, 1)).messages.len(), 0);
        assert_eq!(diff(&record(5, 1), &record(7, 1)).messages.len(), 1);
        assert_eq!(diff(&record(5, 0), &record(6, 0)).messages.len(), 1);
    }

    /// Only what is near a difference, and the page gets the rest as well.
    #[test]
    fn unchanged_messages_are_left_out() {
        let record = |odd: Option<u32>| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
            for part in 0..20_u32 {
                let target = 100 + part + u32::from(odd == Some(part)) * 50;
                rec.tick(u64::from(part) * 20);
                rec.message_with("plc", "drive", "move", &target, |s, mm| {
                    s.field("target", *mm).unit("mm");
                });
                rec.tick(u64::from(part) * 20 + 15);
                rec.message("drive", "plc", "in_position");
            }
            rec.finish()
        };
        let sequence = SequenceDiagram::all().ruler("positioning", "move", "in_position");
        let (old, new, view) = (record(None), record(Some(8)), View::of(sequence));
        let grid = Grid::of_diff(&old, &new, &diff(&old, &new), &view);
        assert_eq!(grid.folds(), [0..14, 19..40]);
        insta::assert_snapshot!("unchanged_messages.svg", grid.svg());
        let pieces = pieces(&grid);
        assert_eq!((pieces.rows.len(), pieces.rulers.len()), (41, 20));
        assert!(pieces.rows[0].svg.contains(">100 mm</text>"));
    }

    #[test]
    fn a_change_as_an_image() {
        let (old, new) = (valve(500, 90, "closed"), valve(700, 110, "fault"));
        let view = View::of(SequenceDiagram::all())
            .title("Open the valve")
            .abbreviate("position", "s");
        let picture = crate::render::document_diff(&old, &new, &diff(&old, &new), &view);
        assert_eq!(picture.extension, "svg");
        insta::assert_snapshot!("valve_diff.svg", picture.text);
    }

    /// Widths are shared as evenly as possible, and what is left goes to those with longer labels.
    #[test]
    fn participants_are_as_far_apart_as_needed() {
        let item = |width: usize| Item::new(vec![("x".repeat(width), Tone::Value)]);
        let arrow = |from, to, widths: &[usize]| Arrow {
            explanations: Vec::new(),
            from,
            to,
            items: widths.iter().map(|w| item(*w)).collect(),
            flights: Vec::new(),
        };
        let names = |count: usize| vec!["ab".to_owned(); count];
        let lanes = |arrows: &[Arrow], count, available| {
            let layout = Layout::new(&names(count), arrows.iter(), 0, available, Medium::Terminal);
            (layout.lanes, layout.width)
        };
        assert_eq!(lanes(&[], 3, 100), (vec![1, 13, 25], 27));
        // The longest field, 5 around it, in one gap or shared by two.
        assert_eq!(lanes(&[arrow(0, 1, &[20, 4])], 3, 0), (vec![1, 26, 38], 40));
        assert_eq!(lanes(&[arrow(2, 0, &[26])], 3, 0), (vec![1, 17, 32], 34));
        // One line needs 20 + 2 + 4 + 5, and 2 of the arrow; there is room for 3 more than the least.
        let two = [arrow(0, 1, &[20, 4])];
        assert_eq!(lanes(&two, 2, 100).0, [1, 34]);
        assert_eq!(lanes(&two, 2, 30).0, [1, 29]);
        // A message to oneself needs room on the right: a hook of 4, and 2 after the text.
        assert_eq!(lanes(&[arrow(1, 1, &[7, 7])], 2, 0), (vec![1, 13], 27));
        let layout = Layout::new(
            &names(2),
            [arrow(1, 1, &[7, 7])].iter(),
            0,
            0,
            Medium::Terminal,
        );
        let own = arrow(1, 1, &[7, 7]);
        let label = layout.label(&own);
        assert_eq!(
            label.iter().map(|(x, l)| (*x, l.len())).collect::<Vec<_>>(),
            [(17, 1), (17, 1)]
        );
        let one = arrow(0, 0, &[3, 3]);
        let layout = Layout::new(&names(2), [&one].into_iter(), 0, 100, Medium::Terminal);
        assert_eq!(layout.label(&one).len(), 1);
    }

    #[test]
    fn colors_are_only_written_where_they_change() {
        let mut canvas = Canvas(Vec::new());
        canvas.put(0, "ab", "");
        canvas.put(2, "cd", "31");
        canvas.put(4, "e", "32");
        canvas.put(5, "f  ", "");
        assert_eq!(canvas.finish(true), "ab\x1b[31mcd\x1b[0m\x1b[32me\x1b[0mf");
        let mut canvas = Canvas(Vec::new());
        canvas.put(1, "x", "32");
        assert_eq!(canvas.finish(true), " \x1b[32mx\x1b[0m");
        let mut canvas = Canvas(Vec::new());
        canvas.put(0, "x", "32");
        assert_eq!(canvas.finish(false), "x");
    }

    /// Only a value that differs has both, and an arrow between them in the terminal.
    #[test]
    fn values_that_differ_have_an_arrow_in_the_terminal() {
        let item =
            |tones: &[Tone]| Item::new(tones.iter().map(|t| ("ab".to_owned(), *t)).collect());
        let widths = |item: Item| (item.width(Medium::Svg), item.width(Medium::Terminal));
        assert_eq!(widths(item(&[Tone::Field, Tone::Old, Tone::New])), (8, 10));
        let exceeded = [Tone::Field, Tone::Old, Tone::New, Tone::Exceeded];
        assert_eq!(widths(item(&exceeded)), (11, 15));
        // One of two recordings may lack the field.
        assert!(
            item(&[Tone::Field, Tone::New]).differs() && item(&[Tone::Field, Tone::Old]).differs()
        );
        assert!(!item(&[Tone::Old, Tone::New, Tone::Allowed]).differs());
        assert_eq!(widths(item(&[Tone::Field, Tone::Old])), (5, 5));
        assert_eq!(widths(item(&[Tone::Field, Tone::New])), (5, 5));
        let (old, new) = (valve(500, 90, "closed"), valve(700, 90, "closed"));
        let view = View::of(SequenceDiagram::all());
        let opts = TermOptions::default().ascii(true);
        let text = crate::render::terminal_diff(&old, &new, &diff(&old, &new), &view, &opts);
        assert!(text.contains("ramp 500 > 700 ms"), "{text}");
    }

    /// The attribute `name` of an element.
    fn attribute(element: &str, name: &str) -> f64 {
        let (_, rest) = element.split_once(&format!(" {name}=\"")).unwrap();
        rest.split_once('"').unwrap().0.parse().unwrap()
    }

    /// Texts with their left and right ends and their baselines.
    fn texts(svg: &str) -> Vec<(f64, f64, f64, String)> {
        svg.split("<text")
            .skip(1)
            .map(|t| {
                let (attributes, rest) = t.split_once('>').unwrap();
                let content = rest.split_once("</text>").unwrap().0;
                let content = content.replace("&lt;", "<").replace("&gt;", ">");
                let content = content.replace("&quot;", "\"").replace("&amp;", "&");
                let x = attribute(attributes, "x");
                #[allow(clippy::cast_precision_loss, reason = "short texts")]
                let right = x + content.chars().count() as f64 * CHAR;
                (x, right, attribute(attributes, "y"), content)
            })
            .collect()
    }

    /// Text and backgrounds next to each other, in characters from the left edge: `(x, count, text)`, with
    /// an empty text for a background.
    fn along(svg: &str, contains: &str) -> Vec<(f64, f64, String)> {
        let chars = |x: f64| (x * 100.0).round() / 100.0;
        let all = texts(svg);
        let y = all.iter().find(|t| t.3 == contains).unwrap().2;
        let mut out: Vec<(f64, f64, String)> = (all.into_iter())
            .filter(|t| (t.2 - y).abs() < 0.1)
            .map(|t| (chars((t.0 - MARGIN) / CHAR), chars((t.1 - t.0) / CHAR), t.3))
            .collect();
        for area in svg.split("<rect class=\"area ").skip(1) {
            if (attribute(area, "y") + 11.0 - y).abs() < 0.1 {
                let x = attribute(area, "x") + 3.0 - MARGIN;
                let width = attribute(area, "width") - 6.0;
                out.push((chars(x / CHAR), chars(width / CHAR), String::new()));
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Two values, the tolerance after them, and a background behind the values if it is exceeded.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one picture with everything in it")]
    fn values_and_their_tolerance_are_next_to_each_other() {
        /// The level next to the messages.
        #[derive(Debug)]
        struct WithLevel;
        impl Representation for WithLevel {
            fn output(&self) -> Output {
                Output::Drawing
            }
            fn sections(&self, recording: &Recording) -> Vec<Cut> {
                recording.cuts_at_messages()
            }
            fn draw(&self, section: &Section, row: &mut Row) {
                row.value("level");
                row.value("on");
                for (index, _) in section.messages() {
                    row.arrow(index);
                }
            }
        }
        let record = |level: u8, on: bool, position: u8, code: u8| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (l, lamp) = (rec.int::<u8>("level"), rec.bool("on"));
            rec.tolerance(l, 2);
            rec.set(l, level);
            rec.set(lamp, on);
            rec.message_with("a", "b", "open", &position, |s, p| {
                s.field("position", *p).tolerance(2);
                s.field("code", code);
            });
            rec.finish()
        };
        let old = record(50, true, 80, 7);
        let line = |new: &Recording| {
            let svg =
                crate::render::document_diff(&old, new, &diff(&old, new), &View::of(WithLevel));
            let line = along(&svg.text, "position");
            let cells = along(&svg.text, "50");
            let start = line[0].0;
            let label: Vec<_> = (line.into_iter())
                .map(|(x, count, text)| ((x - start).round(), count.round(), text))
                .collect();
            (cells, label, svg.text.contains(">fails<"))
        };
        let own = |parts: &[(f64, f64, &str)]| -> Vec<(f64, f64, String)> {
            let owned = |(x, n, text): &(f64, f64, &str)| (*x, *n, (*text).to_owned());
            parts.iter().map(owned).collect()
        };
        let (cells, label, fails) = line(&record(51, true, 82, 7));
        assert_eq!(
            cells,
            own(&[
                (0.0, 2.0, "50"),
                (3.0, 2.0, "51"),
                (6.0, 4.0, "(±2)"),
                (13.0, 1.0, "1")
            ])
        );
        let same = [
            (0.0, 4.0, "open"),
            (6.0, 8.0, "position"),
            (15.0, 2.0, "80"),
        ];
        let code = (27.0, 4.0, "code");
        let after = [
            (18.0, 2.0, "82"),
            (21.0, 4.0, "(±2)"),
            code,
            (32.0, 1.0, "7"),
        ];
        assert_eq!(label, own(&[same.as_slice(), &after].concat()));
        assert!(!fails);
        let (cells, label, fails) = line(&record(53, false, 83, 8));
        let marked = |x, count| (x, count, "");
        let level = [
            (0.0, 2.0, "50"),
            marked(0.0, 2.0),
            (3.0, 2.0, "53"),
            marked(3.0, 2.0),
            (6.0, 4.0, "(±2)"),
        ];
        let on = [
            (13.0, 1.0, "1"),
            marked(13.0, 1.0),
            (15.0, 1.0, "0"),
            marked(15.0, 1.0),
        ];
        assert_eq!(cells, own(&[level.as_slice(), &on].concat()));
        let position = [
            marked(15.0, 2.0),
            (18.0, 2.0, "83"),
            marked(18.0, 2.0),
            (21.0, 4.0, "(±2)"),
        ];
        let code = [
            code,
            (32.0, 1.0, "7"),
            marked(32.0, 1.0),
            (34.0, 1.0, "8"),
            marked(34.0, 1.0),
        ];
        assert_eq!(label, own(&[same.as_slice(), &position, &code].concat()));
        assert!(fails);
    }

    #[test]
    fn images_have_a_mark() {
        let svg =
            crate::render::document(&valve(500, 90, "closed"), &View::of(SequenceDiagram::all()))
                .text;
        assert!(svg.contains(">data "), "{svg}");
    }

    /// Texts of the view stand below the messages with the value.
    #[test]
    fn explanations_stand_below_their_arrows() {
        let record = |reason: u8, again: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.message("a", "b", "start");
            for _ in 0..=u8::from(again) {
                rec.message_with("c", "a", "refused", &reason, |s, r| {
                    s.field("reason", *r);
                });
            }
            rec.message_with("b", "b", "wait", &true, |s, long| {
                s.field("long", *long);
            });
            rec.finish()
        };
        let sequence = SequenceDiagram::of(["a", "b", "c"])
            .explain(
                "refused.reason",
                7,
                "The guard door has been open for a while, so nothing moves",
            )
            .explain("refused.reason", 8, "Another reason")
            .explain("wait.long", 1, "For a minute");
        let view = View::of(sequence);
        let w = record(7, true);
        assert_eq!(view.check(&w), Ok(()));
        let opts = TermOptions::default().width(50);
        let text = |ascii: bool| crate::render::terminal(&w, &view, &opts.clone().ascii(ascii));
        assert_eq!(
            text(false).lines().collect::<Vec<_>>(),
            [
                "@ [tick]  Δ [tick]   a           b                   c",
                "0         0          │── start ─►│                   │",
                "0         0          │◄───── refused  reason 7 ──────│",
                "                     │   ↳ The guard door has been   │",
                "                     │     open for a while, so      │",
                "                     │     nothing moves             │",
                "0         0          │◄───── refused  reason 7 ──────│",
                "                     │   ↳ The guard door has been   │",
                "                     │     open for a while, so      │",
                "                     │     nothing moves             │",
                "0         0          │           │   wait  long 1    │",
                "                     │           │◄─┘                │",
                "                     │           │   ↳ For a minute  │",
                "1         1          ┴           ┴                   ┴",
            ]
        );
        assert!(text(true).contains("  ^ The guard door"), "{}", text(true));
        // Of a message that differs, both are explained; one that is gone keeps its text.
        let changed = |new: &Recording| {
            let d = diff(&w, new);
            crate::render::terminal_diff(&w, new, &d, &view, &TermOptions::default().context(true))
        };
        let other = changed(&record(8, true));
        assert_eq!(other.matches("Another reason").count(), 2, "{other}");
        assert_eq!(other.matches("The guard door").count(), 2, "{other}");
        assert_eq!(other.matches("→ Another reason").count(), 2, "{other}");
        assert_eq!(
            changed(&record(7, false)).matches("The guard door").count(),
            2
        );
        // Another text is no difference.
        assert!(diff(&w, &record(7, true)).is_empty());
    }

    /// A request with a response after so many ticks, if at all, and something else in between.
    fn answered(after: Option<u64>) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        rec.message("plc", "safety", "request");
        rec.tick(1);
        rec.message("plc", "drive", "speed");
        if let Some(after) = after {
            rec.tick(after);
            rec.message("safety", "plc", "granted");
        }
        rec.tick(20);
        rec.finish()
    }

    /// Messages with the state of the drive next to them, and events of signals.
    #[derive(Debug)]
    struct Drive;

    impl Representation for Drive {
        fn output(&self) -> Output {
            Output::Drawing
        }

        fn sections(&self, recording: &Recording) -> Vec<Cut> {
            recording.cuts_at_messages()
        }

        fn draw(&self, section: &Section, row: &mut Row) {
            for (i, _) in section.messages() {
                row.start();
                row.value("state");
                row.arrow(i);
            }
            row.marker("the brake opens", Edge::rise("brake"));
            row.marker("ready", Edge::becomes("state", "ready"));
            row.ruler("ramp", Edge::becomes("state", "ready"), Edge::rise("brake"));
            row.marker("it jams", Edge::fall("brake"));
        }
    }

    /// `brake`: when it opens. There are messages at 2, 6, 10 and 14.
    fn drive(brake: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let (state, open) = (rec.text("state"), rec.bool("brake"));
        for t in 0..18 {
            rec.tick(t);
            rec.set(state, if t < 6 { "off" } else { "ready" });
            rec.set(open, t >= brake);
            if t % 4 == 2 {
                rec.message("plc", "drive", "status");
            }
        }
        rec.finish()
    }

    #[test]
    fn events_of_signals_between_messages() {
        let (old, new) = (drive(8), drive(12));
        let view = View::of(Drive);
        assert_eq!(view.check(&old), Ok(()));
        let opts = TermOptions::default().width(90);
        insta::assert_snapshot!(crate::render::terminal(&old, &view, &opts));
        let svg = crate::render::document(&old, &view).text;
        // One between two messages has a line, one at a message a dotted line to it, and the ruler as well.
        assert_eq!(svg.matches("<path class=\"moment\"").count(), 1, "{svg}");
        assert_eq!(svg.matches("<path class=\"reach\"").count(), 2, "{svg}");
        assert!(svg.contains(">not found: it jams<"), "{svg}");

        let d = diff(&old, &new);
        let text = crate::render::terminal_diff(&old, &new, &d, &view, &opts);
        assert!(text.contains("ramp  2 → 6 ms"), "{text}");
        assert_eq!(text.matches("the brake opens").count(), 2, "{text}");
        let svg = crate::render::document_diff(&old, &new, &d, &view).text;
        for class in ["moment gone", "moment fresh"] {
            assert_eq!(
                svg.matches(&format!("<path class=\"{class}\"")).count(),
                1,
                "{svg}"
            );
        }
        // Before the first and after the last message.
        for brake in [0, 1, 17] {
            let w = drive(brake);
            assert!(crate::render::document(&w, &view).text.contains("</svg>"));
            let _ = crate::render::terminal(&w, &view, &opts.clone().ascii(true));
        }
    }

    #[test]
    fn rulers_between_messages() {
        let view = View::of(
            SequenceDiagram::all()
                .ruler("enable", "request", "granted")
                .ruler("stop", "stop", "stopped"),
        );
        let (old, late, never) = (answered(Some(5)), answered(Some(9)), answered(None));
        let opts = TermOptions::default().width(80);
        let text = |new: &Recording| {
            let text = crate::render::terminal_diff(&old, new, &diff(&old, new), &view, &opts);
            let lines = text
                .lines()
                .filter(|line| line.contains("enable") || line.contains("stop"));
            lines
                .map(|l| l.rsplit('│').next().unwrap().trim().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(text(&late), ["enable  50 → 90 ms"]);
        assert_eq!(text(&never), ["enable  50 → at least 210 ms"]);
        // One that starts nowhere is named until it is accepted.
        let alone = crate::render::terminal(&old, &view, &opts);
        assert!(alone.contains("not found: stop"), "{alone}");

        let svg =
            |new: &Recording| crate::render::document_diff(&old, new, &diff(&old, new), &view).text;
        let of = |svg: &str, name: &str| texts(svg).into_iter().find(|t| t.3 == name).unwrap();
        let svg_of_late = svg(&late);
        let (label, before, after) = (
            of(&svg_of_late, "enable"),
            // The first one is the time since the message before.
            texts(&svg_of_late)
                .into_iter()
                .rfind(|t| t.3 == "50")
                .unwrap(),
            of(&svg_of_late, "90 ms"),
        );
        assert!(label.1 < before.0 && before.1 < after.0);
        // In the middle, right of all participants.
        let (request, granted) = (of(&svg_of_late, "request"), of(&svg_of_late, "granted"));
        assert!(request.2 < label.2 && label.2 < granted.2 + LINE);
        assert!(label.0 > of(&svg_of_late, "drive").1);
        let brackets = |svg: &str| svg.matches("<path class=\"ruler\"").count();
        assert_eq!((brackets(&svg_of_late), brackets(&svg(&never))), (1, 1));
        // What the test measures decides nothing.
        assert_eq!(view.check(&never), Ok(()));
    }

    /// From each message to the next one of the other kind, unless the first one is sent again before.
    #[test]
    fn rulers_start_again() {
        let mut rec = Recorder::new(Timebase::ticks());
        for (tick, name) in (0..).zip(["ask", "ask", "tell", "tell", "ask", "end", "tell"]) {
            rec.tick(tick * tick);
            rec.message("a", "b", name);
        }
        rec.message("b", "c", "tell");
        let w = rec.finish();
        let lengths = |sequence: SequenceDiagram| {
            let text = crate::render::terminal(&w, &View::of(sequence), &TermOptions::default());
            let texts = text.lines().filter_map(|line| line.split_once("it  "));
            texts
                .map(|(_, length)| length.trim_end_matches(['│', ' ']).to_owned())
                .collect::<Vec<_>>()
        };
        let all = SequenceDiagram::all;
        assert_eq!(
            lengths(all().ruler("it", "ask", "tell")),
            ["3 ticks", "20 ticks"]
        );
        // The time from one to the next, for as long as there is another one.
        assert_eq!(
            lengths(all().ruler("it", "ask", "ask")),
            ["1 tick", "15 ticks"]
        );
        assert_eq!(
            lengths(all().ruler("it", "end", "ask")),
            ["at least 12 ticks"]
        );
        // Messages of others don't count.
        let of = SequenceDiagram::of(["b", "c"]);
        assert_eq!(lengths(of.clone().ruler("it", "ask", "tell")), [""; 0]);
        assert_eq!(lengths(of.ruler("it", "tell", "end")), ["at least 1 tick"]);
    }

    #[test]
    fn spans_need_a_message() {
        #[derive(Debug)]
        struct Measured(usize, Option<usize>);
        impl Representation for Measured {
            fn output(&self) -> Output {
                Output::Drawing
            }
            fn draw(&self, section: &Section, row: &mut Row) {
                for (i, _) in section.messages() {
                    row.arrow(i);
                }
                row.span("time", self.0, self.1);
            }
        }
        let w = answered(Some(5));
        let check = |from, to| View::of(Measured(from, to)).check(&w);
        assert_eq!((check(0, None), check(0, Some(2))), (Ok(()), Ok(())));
        let none = |i| Err(format!("`time`: there is no message {i}"));
        assert_eq!((check(3, None), check(0, Some(3))), (none(3), none(3)));
        // Without a row for the end, an open one goes nowhere.
        let text = |view| crate::render::terminal(&w, &view, &TermOptions::default().width(80));
        assert!(text(View::of(Measured(0, Some(2)))).contains("time  50 ms"));
        assert!(!text(View::of(Measured(0, None))).contains("time"));
    }

    #[test]
    fn explanations_need_a_field() {
        let w = valve(500, 90, "closed");
        let error = |field: &str, value: &str| {
            View::of(SequenceDiagram::all().explain(field, value, "why")).check(&w)
        };
        assert_eq!(error("open.position", "80"), Ok(()));
        assert_eq!(error("open.position", "81"), Ok(()), "never");
        let none = |field: &str| Err(format!("`why`: there is no field `{field}` in a message"));
        assert_eq!(error("open.speed", "80"), none("open.speed"));
        assert_eq!(error("position", "80"), none("position"));
        assert_eq!(
            error("open.position", "wide"),
            Err("`why`: `wide` is not a value of `open.position`, which is int".to_owned())
        );
        let row = |i: usize| {
            #[derive(Debug)]
            struct Explained(usize);
            impl Representation for Explained {
                fn output(&self) -> Output {
                    Output::Drawing
                }
                fn draw(&self, _: &Section, row: &mut Row) {
                    row.explain(self.0, "why");
                }
            }
            View::of(Explained(i)).check(&w)
        };
        assert_eq!(row(0), Ok(()));
        assert_eq!(row(99), Err("there is no message 99".to_owned()));
    }

    /// The box is around the text, below the arrow, and hides the lines of participants.
    #[test]
    fn explanations_have_a_box() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.message("a", "b", "start");
        rec.message_with("c", "a", "refused", &7_u8, |s, r| {
            s.field("reason", *r);
        });
        rec.message("a", "b", "stop");
        let long = "many words ".repeat(20);
        let view = View::of(SequenceDiagram::all().explain("refused.reason", 7, long.trim_end()));
        let svg = crate::render::document(&rec.finish(), &view).text;
        let element = svg.split("<rect class=\"explains\"").nth(1).unwrap();
        let [x, y, width, height] =
            ["x", "y", "width", "height"].map(|name| attribute(element, name));
        let lines: Vec<_> = texts(&svg)
            .into_iter()
            .filter(|t| t.3.contains("many"))
            .collect();
        assert!(lines.len() >= 2, "{svg}");
        for (i, (left, right, baseline, _)) in (0_u8..).zip(&lines) {
            assert!(x < *left && *right < x + width, "{left} {right}");
            assert!((baseline - (y + LINE * f64::from(i + 1) - 1.0)).abs() < 0.2);
        }
        let longest = lines.iter().map(|t| t.1 - t.0).fold(0.0, f64::max);
        assert!((width - longest - 12.0).abs() < 0.3, "{width} {longest}");
        let count = f64::from(u8::try_from(lines.len()).unwrap());
        assert!((height - LINE * count - 4.0).abs() < 0.2);
        // The next message is further down than the box.
        let place = |name: &str| texts(&svg).into_iter().find(|t| t.3 == name).unwrap().2;
        assert!(place("refused") < y && y + height < place("stop") - FONT);
        // It is as long as others, except for the box.
        assert!(
            (place("stop") - place("refused") - LINE - ABOVE - BELOW - height - 8.0).abs() < 0.3
        );
    }

    /// The dotted line of a log entry goes from the first to the last participant, except for the text.
    #[test]
    fn log_entries_go_across_all_participants() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.message("a", "b", "m");
        rec.log("short");
        rec.message("b", "c", "m");
        rec.log("many words ".repeat(20).trim_end());
        let svg = crate::render::document(&rec.finish(), &View::of(SequenceDiagram::all())).text;
        let boxes = svg.split("<rect class=\"box\"").skip(1);
        let lanes: Vec<f64> = boxes
            .map(|b| attribute(b, "x") + attribute(b, "width") / 2.0)
            .collect();
        // From, y, to.
        let number = |text: &str| text.parse::<f64>().unwrap();
        let dotted: Vec<(f64, f64, f64)> = (svg.split("<path class=\"log \" d=\"M").skip(1))
            .map(|d| d.split_once('"').unwrap().0)
            .map(|d| {
                let (x, rest) = d.split_once(' ').unwrap();
                let (y, end) = rest.split_once('H').unwrap();
                (number(x), number(y), number(end))
            })
            .collect();
        let near = |a: f64, b: f64| (a - b).abs() < 0.2;
        let mut count = 0;
        for pair in dotted.chunks(2) {
            let [left, right] = pair else {
                panic!("{dotted:?}")
            };
            assert!(
                near(left.0, lanes[0] - CHAR) && near(right.2, lanes[2] + CHAR),
                "{pair:?}"
            );
            assert!(near(left.1, right.1), "{pair:?}");
            let text = (texts(&svg).into_iter())
                .find(|t| near(t.2, left.1 + 4.0) && t.0 > lanes[0])
                .unwrap();
            assert!(
                near(left.2, text.0 - CHAR) && near(right.0, text.1 + CHAR),
                "{pair:?} {text:?}"
            );
            // In the middle.
            assert!(
                (text.0 + text.1 - lanes[0] - lanes[2]).abs() < 2.1 * CHAR,
                "{text:?}"
            );
            count += 1;
        }
        assert!(count >= 3, "the long one has several");
        let below = dotted[4].1 - dotted[2].1;
        assert!(near(below, LINE), "{below}");
        // The time is next to the last line.
        let last = dotted.last().unwrap().1;
        assert!(
            texts(&svg)
                .iter()
                .any(|t| near(t.2, last + 4.0) && t.0 < lanes[0])
        );
    }

    /// Long names and values, everything abbreviated or nothing.
    fn long(lens: &[(usize, usize, usize)], short: bool) -> (Recording, View) {
        let mut rec = Recorder::new(Timebase::ticks());
        let mut names = Vec::new();
        for (i, (from, to, fields)) in lens.iter().enumerate() {
            let name = |k: usize| format!("{}{k}", "participant_".repeat(1 + k % 3));
            let message = format!("message_{i}");
            rec.tick(i as u64);
            rec.message_with(&name(*from), &name(*to), &message, &(), |s, ()| {
                for f in 0..*fields {
                    s.field(&format!("quite_a_long_field_{f}"), 1000 * f)
                        .unit("mm");
                }
            });
            if fields % 2 == 1 {
                rec.log(
                    "a long log entry with many words "
                        .repeat(1 + 2 * fields)
                        .trim_end(),
                );
                rec.log("short");
            }
            names.extend([name(*from), name(*to), message]);
            names.extend((0..*fields).map(|f| format!("quite_a_long_field_{f}")));
        }
        names.sort();
        names.dedup();
        let why = "an explanation of some length ".repeat(1 + lens.len());
        let mut sequence = SequenceDiagram::all();
        for (i, (.., fields)) in lens.iter().enumerate().filter(|(_, l)| l.2 % 3 == 1) {
            let value = 1000 * (fields - 1);
            let field = format!("message_{i}.quite_a_long_field_{}", fields - 1);
            sequence = sequence.explain(&field, value, why.trim_end());
        }
        let last = format!("message_{}", lens.len() - 1);
        sequence = sequence
            .ruler("from the first to the last message", "message_0", &last)
            .ruler("step", "message_1", "message_2")
            .ruler("a response that never comes", "message_0", "nothing");
        let mut view = View::of(sequence).title(&"A title ".repeat(30));
        if short {
            for (i, name) in names.iter().enumerate() {
                view = view.abbreviate(name, &format!("a{i}"));
            }
        }
        (rec.finish(), view)
    }

    proptest! {
        /// No text leaves the image or runs into another one, however long and many they are.
        #[test]
        fn nothing_overflows(
            lens in prop::collection::vec((0..5usize, 0..5usize, 0..7usize), 1..6),
            short in any::<bool>(),
        ) {
            let (w, view) = long(&lens, short);
            prop_assert_eq!(view.check(&w), Ok(()));
            let svg = crate::render::document(&w, &view).text;
            let (width, height) = (attribute(&svg, "width"), attribute(&svg, "height"));
            let mut texts = texts(&svg);
            for (left, right, y, text) in &texts {
                prop_assert!(*left >= 0.0 && *right <= width && *y <= height, "{text}: {right} of {width}");
            }
            texts.sort_by(|a, b| (a.2, a.0).partial_cmp(&(b.2, b.0)).unwrap());
            for pair in texts.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                prop_assert!(a.2 < b.2 || a.1 <= b.0 + 0.5, "{} runs into {}", a.3, b.3);
            }
            // Participants are next to each other.
            let boxes = svg.split("<rect class=\"box\"").skip(1);
            let lanes: Vec<f64> = boxes
                .map(|b| attribute(b, "x") + attribute(b, "width") / 2.0)
                .collect();
            let _ = crate::render::terminal(&w, &view, &TermOptions::default().width(20));
            prop_assert!(lanes.windows(2).all(|l| l[0] < l[1]));
            // Their lines are interrupted exactly where a label is.
            let covers = |x: f64, from: f64, to: f64| {
                texts.iter().any(|(left, right, y, _)| {
                    *left < x && x < *right && from < *y && y - FONT * 0.6 < to
                })
            };
            for x in lanes {
                let segments: Vec<(f64, f64)> = (svg.split("<path class=\"lane\" d=\"M").skip(1))
                    .map(|p| p.split_once('"').unwrap().0)
                    .filter_map(|d| {
                        let (at, rest) = d.split_once(' ')?;
                        let (from, to) = rest.split_once('V')?;
                        let number = |s: &str| s.parse::<f64>().unwrap();
                        ((number(at) - x).abs() < 0.2).then(|| (number(from), number(to)))
                    })
                    .collect();
                prop_assert!(!segments.is_empty());
                for (from, to) in &segments {
                    prop_assert!(from < to && !covers(x, *from, *to), "{x}: {from} to {to}");
                }
                for pair in segments.windows(2) {
                    let (end, start) = (pair[0].1, pair[1].0);
                    prop_assert!(end < start);
                    // Also between two words of it.
                    let near = texts.iter().any(|(left, _, y, _)| {
                        let same_line = |t: &&(f64, f64, f64, String)| (t.2 - y).abs() < 0.1;
                        let right = texts.iter().filter(same_line).map(|t| t.1);
                        let right = right.fold(0.0, f64::max);
                        left - 4.0 < x && x < right + 4.0 && end < *y && *y < start
                    });
                    prop_assert!(near, "{x}: nothing between {end} and {start}");
                }
            }
        }

        /// Of random messages, no difference goes unnoticed: it has a line below, or is an arrow.
        #[test]
        fn no_difference_is_hidden((old, new) in pair(), all in any::<bool>()) {
            let view = View::of(if all { SequenceDiagram::all() } else { SequenceDiagram::of(["plc", "valve"]) });
            let d = diff(&old, &new);
            let grid = Grid::of_diff(&old, &new, &d, &view);
            let marked = grid.lines.iter().any(Line::differs);
            let visible = |w: &Recording, i: usize| {
                let m = &w.messages()[i];
                all || [&m.from, &m.to].iter().all(|p| ["plc", "valve"].contains(&&***p))
            };
            for m in &d.messages {
                let shown = match m {
                    diff::MessageDiff::Missing(i) => visible(&old, *i),
                    diff::MessageDiff::Extra(j) | diff::MessageDiff::Changed { actual: j, .. } => {
                        visible(&new, *j)
                    }
                };
                prop_assert!(!shown || marked);
                let is_named = |n: &String| n.starts_with(ELSEWHERE) && n.contains("messages");
                prop_assert!(shown || grid.notes.iter().any(is_named));
            }
            // Every entry has a row, and what differs is marked.
            prop_assert!(!grid.has_log_elsewhere || !marked);
            prop_assert!(d.log.is_empty() || marked || grid.has_log_elsewhere);
            let silent = !marked && grid.notes.is_empty();
            prop_assert_eq!(d.is_empty(), silent);
            let _ = grid.svg();
            let _ = grid.terminal(&TermOptions::default().width(30));
        }
    }
}
