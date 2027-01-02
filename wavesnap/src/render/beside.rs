//! What stands next to the rows of a table: rulers as brackets, and markers. A bracket covers the rows that it measures. They
//! don't say how long it takes, so the time is a text.

use std::fmt::Write as _;

use super::TermOptions;
use super::diagram::{Canvas, Pair, pair};
use super::plot::TimeLabels;
use super::sides::Sides;
use super::svg::{CHAR, FONT, MARGIN, n, text};
use super::table::{Mark, html_text};
use crate::annotation::{Annotation, AnnotationKind, Stretch};
use crate::recording::Recording;
use crate::time::Tick;

/// What is free after a text in the terminal.
const GAP: usize = 3;

/// A marker or a measurement of a ruler in one recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    /// The position of its annotation.
    index: usize,
    label: Box<str>,
    is_point: bool,
    /// The first and the last row that it covers.
    rows: [usize; 2],
    /// Whether it starts after the beginning of its first row, and ends before the end of its last one.
    within: [bool; 2],
    /// One, or if several are within the same row, all of them.
    stretches: Vec<Stretch>,
}

/// The markers and rulers in `w`, whose rows begin at `starts`.
pub(super) fn find(annotations: &[Annotation], w: &Recording, starts: &[Tick]) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();
    if starts.is_empty() {
        return found;
    }
    for (index, annotation) in annotations.iter().enumerate() {
        let is_point = matches!(annotation.kind, AnnotationKind::Marker(_));
        for stretch in stretches(w, annotation) {
            let row_of = |tick: Tick| starts.partition_point(|start| *start <= tick).max(1) - 1;
            let first = row_of(stretch.ticks.start);
            let end = stretch.ticks.end;
            let (last, ends_within) = match row_of(end) {
                last if !stretch.ends || is_point => (last, false),
                // It ends where a row begins, so this row doesn't belong to it.
                last if last > first && starts[last] == end => (last - 1, false),
                last => (last, true),
            };
            let new = Found {
                index,
                label: annotation.label.clone(),
                is_point,
                rows: [first, last],
                within: [starts[first] != stretch.ticks.start, ends_within],
                stretches: vec![stretch],
            };
            match found.last_mut() {
                Some(before) if before.is_in_same_row(&new) => {
                    before.stretches.extend(new.stretches);
                }
                _ => found.push(new),
            }
        }
    }
    found
}

/// All occurrences of a marker or ruler.
pub(super) fn stretches(w: &Recording, annotation: &Annotation) -> Vec<Stretch> {
    annotation.stretches(w, str::to_owned).unwrap_or_default()
}

/// The labels of those that weren't found.
pub(super) fn without<'a>(
    annotations: &'a [Annotation],
    found: &[Found],
) -> impl Iterator<Item = &'a str> {
    let all = annotations.iter().enumerate();
    all.filter(|(i, _)| !found.iter().any(|f| f.index == *i))
        .map(|(_, annotation)| &*annotation.label)
}

impl Found {
    /// The same at the lines that its rows have in a picture.
    pub(super) fn at(self, line_of: impl Fn(usize) -> Option<usize>) -> Option<Self> {
        let [first, last] = self.rows.map(line_of);
        Some(Self {
            rows: [first?, last?],
            ..self
        })
    }

    fn is_in_same_row(&self, next: &Self) -> bool {
        let is_whole = |found: &Self| found.stretches.iter().all(Stretch::is_whole);
        let [first, last] = self.rows;
        self.index == next.index
            && first == last
            && self.rows == next.rows
            && is_whole(self)
            && is_whole(next)
    }

    /// How long each one is.
    fn lengths(&self) -> impl Iterator<Item = u64> {
        let ticks = self.stretches.iter().map(|stretch| &stretch.ticks);
        ticks.map(|ticks| ticks.end.0 - ticks.start.0)
    }

    /// Whether it goes on before the start of the recording, and after its end.
    fn is_open(&self) -> [bool; 2] {
        [
            !self.stretches[0].starts,
            !self.stretches[self.stretches.len() - 1].ends,
        ]
    }

    /// The same, but counted in the time.
    fn in_time(&self) -> Self {
        let mut found = self.clone();
        found.stretches.iter_mut().for_each(|s| s.unit = None);
        found
    }

    /// How long it takes, with and without the unit. A single marker has no time.
    fn times(&self, labels: &TimeLabels) -> [String; 2] {
        let count = self.stretches.len();
        if let [stretch] = self.stretches.as_slice() {
            return if self.is_point {
                [String::new(), String::new()]
            } else {
                labels.between(stretch)
            };
        }
        if self.is_point || labels.axis.is_some() {
            return [format!("{count}×"), format!("{count}×")];
        }
        let all: Vec<[String; 2]> = (self.stretches.iter())
            .map(|stretch| labels.between(stretch))
            .collect();
        if self.stretches[0].unit.is_some() && all.iter().all(|times| *times == all[0]) {
            return all[0].each_ref().map(|time| format!("{count}× {time}"));
        }
        let (least, most) = (self.lengths().min(), self.lengths().max());
        let [least, most] = [least, most].map(|ticks| ticks.unwrap_or(0));
        let most = [labels.length(most), labels.amount(most)];
        let least = labels.amount(least);
        let is_same = least == most[1];
        most.map(|most| {
            if is_same {
                format!("{count}× {most}")
            } else {
                format!("{count}× {least}–{most}")
            }
        })
    }

    /// Whether the time may be like this if `expected` is right.
    fn is_near(&self, expected: &Self, tolerance: u64) -> bool {
        self.stretches.len() == expected.stretches.len()
            && self.is_open() == expected.is_open()
            && (self.lengths().zip(expected.lengths())).all(|(a, b)| a.abs_diff(b) <= tolerance)
    }

    fn is_same(&self, other: &Self) -> bool {
        self.index == other.index && self.label == other.label && self.rows[0] == other.rows[0]
    }
}

/// A bracket or a marker of the picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Beside {
    label: Box<str>,
    is_point: bool,
    /// The first and the last line of the table that it covers.
    pub(super) rows: [usize; 2],
    within: [bool; 2],
    is_open: [bool; 2],
    /// Which recording has it.
    mark: Mark,
    /// The accepted time, if it is another one.
    old: Option<String>,
    /// Whether the times differ by more than the tolerances allow.
    fails: bool,
    time: String,
    /// Those on the same level don't overlap. The first level is next to the table.
    pub(super) level: usize,
}

/// What two recordings have to be like, so that a time is the same.
pub(super) struct Allowed<'a> {
    pub(super) ticks: u64,
    /// Whether a signal of the annotation at this position differs by more than its tolerance.
    pub(super) differs: &'a dyn Fn(usize) -> bool,
    /// If they have names, what is allowed isn't worth showing.
    pub(super) sides: &'a Sides,
}

/// What a recording has next to its table.
pub(super) fn beside(found: &[Found], labels: &TimeLabels) -> Vec<Beside> {
    let all = found.iter().map(|f| Beside::new(f, labels, Mark::Same));
    with_levels(all.collect())
}

/// The same for an accepted and a new one.
pub(super) fn beside_both(
    (old, old_labels): (&[Found], &TimeLabels),
    (new, labels): (&[Found], &TimeLabels),
    allowed: &Allowed,
) -> Vec<Beside> {
    let mut old: Vec<&Found> = old.iter().collect();
    let mut all: Vec<Beside> = Vec::new();
    for found in new {
        let Some(i) = old.iter().position(|other| other.is_same(found)) else {
            all.push(Beside::new(found, labels, Mark::New).signed(allowed.sides));
            continue;
        };
        let accepted = old.remove(i);
        let fails = (allowed.differs)(found.index) && !found.is_near(accepted, allowed.ticks);
        // Here, one doesn't see that a bracket is longer, so the same unit isn't enough.
        let is_hidden = !accepted.lengths().eq(found.lengths())
            && accepted.times(old_labels) == found.times(labels);
        let (accepted, found) = if is_hidden {
            (&accepted.in_time(), &found.in_time())
        } else {
            (accepted, found)
        };
        let mut beside = Beside::new(found, labels, Mark::Same);
        let ([with_unit, number], new) = (accepted.times(old_labels), found.times(labels));
        if with_unit != new[0] && (fails || !allowed.sides.are_named()) {
            // The unit is written once.
            let has_same_unit = old_labels.unit() == labels.unit();
            beside.old = Some(if has_same_unit { number } else { with_unit });
            beside.fails = fails;
        }
        all.push(beside);
    }
    let gone = old.into_iter();
    all.extend(gone.map(|f| Beside::new(f, old_labels, Mark::Gone).signed(allowed.sides)));
    with_levels(all)
}

/// Short ones are next to the table, so that no line goes through a bracket if they are in longer ones.
fn with_levels(mut all: Vec<Beside>) -> Vec<Beside> {
    all.sort_by_key(|b| (b.rows[1] - b.rows[0], b.rows[0]));
    for i in 0..all.len() {
        let [first, last] = all[i].rows;
        let is_free = |level: &usize| {
            let mut on_level = all[..i].iter().filter(|other| other.level == *level);
            on_level.all(|other| other.rows[1] < first || last < other.rows[0])
        };
        let level = (0..i).find(is_free).unwrap_or(i);
        all[i].level = level;
    }
    all
}

pub(super) fn levels(all: &[Beside]) -> usize {
    all.iter().map(|b| b.level + 1).max().unwrap_or(0)
}

impl Beside {
    fn new(found: &Found, labels: &TimeLabels, mark: Mark) -> Self {
        let [time, _] = found.times(labels);
        Self {
            label: found.label.clone(),
            is_point: found.is_point,
            rows: found.rows,
            within: found.within,
            is_open: found.is_open(),
            mark,
            old: None,
            fails: false,
            time,
            level: 0,
        }
    }

    /// With a sign in front, as colors alone don't reach everyone.
    fn signed(self, sides: &Sides) -> Self {
        let label = format!("{}{}", sides.before(self.mark), self.label);
        Self {
            label: label.into(),
            ..self
        }
    }

    pub(super) fn differs(&self) -> bool {
        self.mark != Mark::Same || self.old.is_some()
    }

    /// The sign in front of the text in the line at `row`, in a text.
    fn sign(&self, row: usize, ascii: bool) -> &'static str {
        let [down, up, line, single, before, after, marker] = if ascii {
            ["+", "+", "|", "]", "^", "v", "<"]
        } else {
            ["┐", "┘", "│", "]", "▲", "▼", "◂"]
        };
        let [first, last] = self.rows;
        match self.is_open {
            _ if self.is_point => marker,
            [_, true] if row == last => after,
            [true, _] if row == first => before,
            _ if first == last => single,
            _ if row == first => down,
            _ if row == last => up,
            _ => line,
        }
    }

    /// How many characters it needs in the terminal.
    fn width(&self, between: usize) -> usize {
        let chars = |text: &str| text.chars().count();
        let old = self.old.as_ref().map_or(0, |old| chars(old) + between);
        let time = if self.time.is_empty() {
            0
        } else {
            2 + old + chars(&self.time)
        };
        2 + chars(&self.label) + time
    }

    /// A cell of an HTML table that is as tall as all rows of the bracket.
    pub(super) fn html(&self) -> String {
        let flag = |is_it: bool, class: &'static str| if is_it { class } else { "" };
        let classes = [
            "beside",
            if self.is_point { "marker" } else { "ruler" },
            flag(self.within[0], "starts-within"),
            flag(self.within[1], "ends-within"),
            flag(self.is_open[0], "open-start"),
            flag(self.is_open[1], "open-end"),
            match self.mark {
                Mark::Same => "",
                Mark::Gone => "gone",
                Mark::New => "fresh",
            },
        ];
        let classes: Vec<&str> = classes.into_iter().filter(|c| !c.is_empty()).collect();
        let (class, label) = (classes.join(" "), html_text(&self.label));
        let mut out = format!("<td class=\"{class}\"><i></i><div><b>{label}</b>");
        let time = html_text(&self.time);
        let _ = match &self.old {
            Some(old) => {
                let fails = flag(self.fails, " class=\"fails\"");
                let old = html_text(old);
                write!(
                    out,
                    " <span{fails}><del>{old}</del> <ins>{time}</ins></span>"
                )
            }
            None if time.is_empty() => Ok(()),
            None => write!(out, " {time}"),
        };
        out + "</div></td>"
    }

    fn class(&self) -> &'static str {
        match self.mark {
            Mark::Same => "",
            Mark::Gone => "gone",
            Mark::New => "fresh",
        }
    }

    /// How wide it is in an image.
    fn svg_width(&self) -> f64 {
        let time = if self.time.is_empty() {
            0.0
        } else {
            let old = self.old.as_ref().map_or(0.0, |old| chars(old) + CHAR);
            BETWEEN + old + chars(&self.time)
        };
        BRACKET[0] + BRACKET[2] + chars(&self.label) + time + 6.0
    }

    /// Draws it at `x`, between the top of its first row and the bottom of its last one.
    fn svg(&self, body: &mut String, x: f64, [top, bottom]: [f64; 2], sides: &Sides) {
        // The text of a row stands here.
        const BASE: f64 = 17.0;
        let class = self.class();
        if self.is_point {
            let sign = format!("moment {class}");
            text(body, x, top + BASE, sign.trim_end(), "◂");
            text(body, x + 14.0, top + BASE, class, &self.label);
            return;
        }
        let is_one = self.rows[0] == self.rows[1];
        let inset = if is_one && self.within == [true; 2] {
            8.0
        } else {
            12.0
        };
        let y = [
            top + if self.within[0] { inset } else { 4.0 },
            bottom - if self.within[1] { inset } else { 4.0 },
        ];
        let right = x + BRACKET[1];
        let [x_text, from, to] = [n(x), n(y[0]), n(y[1])];
        // An open end has an arrow, as in curves.
        let arrow = |y: f64, by: f64| {
            let (left, far, base) = (n(right - 4.0), n(right + 4.0), n(y + by));
            format!("M{left} {base}L{} {}L{far} {base}", n(right), n(y))
        };
        let start = if self.is_open[0] {
            format!("{}M{} {from}", arrow(y[0], 7.0), n(right))
        } else {
            format!("M{x_text} {from}H{}", n(right))
        };
        let end = if self.is_open[1] {
            arrow(y[1], -7.0)
        } else {
            format!("H{x_text}")
        };
        let ruler = format!("ruler {class}");
        let ruler = ruler.trim_end();
        let _ = write!(body, r#"<path class="{ruler}" d="{start}V{to}{end}"/>"#);
        let base = f64::midpoint(top, bottom) + FONT * 0.35;
        let x = x + BRACKET[2];
        // The line of a marker can go through here.
        let width = self.svg_width() - BRACKET[0] - BRACKET[2] + 12.0;
        for (class, width) in [
            ("behind".to_owned(), width),
            (
                format!("explains beside {class}"),
                chars(&self.label) + 12.0,
            ),
        ] {
            let (x, y, width, class) = (n(x), n(base - 14.0), n(width), class.trim_end());
            let _ = write!(
                body,
                r#"<rect class="{class}" x="{x}" y="{y}" width="{width}" height="19" rx="3"/>"#
            );
        }
        text(body, x + 6.0, base, class, &self.label);
        let x = x + 6.0 + chars(&self.label) + BETWEEN;
        match &self.old {
            Some(old) => {
                let how = Pair::of(self.fails, sides);
                pair(body, [x, base], [old, &self.time], None, how);
            }
            None => text(body, x, base, class, &self.time),
        }
    }
}

/// Between the table and a bracket, how wide that one is, and from there to its text.
const BRACKET: [f64; 3] = [14.0, 8.0, 18.0];
/// Between two levels.
const BETWEEN: f64 = 16.0;

#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn chars(text: &str) -> f64 {
    text.chars().count() as f64 * CHAR
}

/// Where each level starts in an image, from the end of the table, and the end of the last one.
fn starts(all: &[Beside]) -> Vec<f64> {
    let mut starts = vec![0.0];
    for level in 0..levels(all) {
        let on_level = all.iter().filter(|beside| beside.level == level);
        let widest = on_level.map(Beside::svg_width).fold(0.0, f64::max);
        starts.push(starts[level] + widest + BETWEEN);
    }
    starts
}

/// How much room all of them need next to a table in an image.
pub(super) fn svg_width(all: &[Beside]) -> f64 {
    starts(all).last().copied().unwrap_or(0.0)
}

/// Draws them next to a table that ends at `left`. `heights`: the top and the bottom of each line, if it is shown. Only what has
/// both of its ends there is shown.
pub(super) fn svg(
    body: &mut String,
    all: &[Beside],
    heights: &[Option<[f64; 2]>],
    left: f64,
    sides: &Sides,
) {
    let starts = starts(all);
    let places = |beside: &Beside| {
        let [first, last] = beside.rows.map(|row| heights[row]);
        Some((left + starts[beside.level], [first?[0], last?[1]]))
    };
    // Below all texts.
    for beside in all
        .iter()
        .filter(|beside| beside.is_point && !beside.within[0])
    {
        if let Some((x, [top, _])) = places(beside) {
            let class = format!("moment {}", beside.class());
            let (class, top) = (class.trim_end(), n(top));
            let (from, to) = (n(MARGIN), n(x + BRACKET[0]));
            let _ = write!(body, r#"<path class="{class}" d="M{from} {top}H{to}"/>"#);
        }
    }
    for beside in all {
        if let Some((x, ends)) = places(beside) {
            beside.svg(body, x + BRACKET[0], ends, sides);
        }
    }
}

/// What stands to the right of `count` lines in the terminal. `lines`: the first and the last one of each row, if it is shown.
pub(super) fn terminal(
    all: &[Beside],
    lines: &[Option<[usize; 2]>],
    count: usize,
    opts: &TermOptions,
) -> Vec<String> {
    let between = opts.sides.between(opts.ascii);
    let mut starts = vec![0];
    for level in 0..levels(all) {
        let on_level = all.iter().filter(|b| b.level == level);
        let widest = on_level.map(|b| b.width(between.chars().count())).max();
        starts.push(starts[level] + widest.unwrap_or(0) + GAP);
    }
    let mut canvases: Vec<Canvas> = (0..count).map(|_| Canvas::empty()).collect();
    let [first_color, second_color] = opts.sides.colors();
    for beside in all {
        let [Some([from, _]), Some([start, to])] = beside.rows.map(|row| lines[row]) else {
            continue;
        };
        // A row can have several lines. Something in one row is only in the first one.
        let to = if beside.rows[0] == beside.rows[1] {
            start
        } else {
            to
        };
        let code = match beside.mark {
            Mark::Same => "",
            Mark::Gone => first_color,
            Mark::New => second_color,
        };
        let x = starts[beside.level];
        for (i, canvas) in canvases.iter_mut().enumerate().take(to + 1).skip(from) {
            let [first, last] = beside.rows;
            let row = match i {
                _ if i == from => first,
                _ if i == to => last,
                // Neither of them.
                _ => usize::MAX,
            };
            canvas.put(x, beside.sign(row, opts.ascii), code);
        }
        let canvas = &mut canvases[usize::midpoint(from, to)];
        let mut x = x + 2;
        let plain = |text: &str| {
            if opts.ascii {
                text.replace('×', "x").replace('–', "-")
            } else {
                text.to_owned()
            }
        };
        canvas.put(x, &beside.label, code);
        x += beside.label.chars().count() + 2;
        if let Some(old) = &beside.old {
            canvas.put(x, &plain(old), first_color);
            x += old.chars().count();
            canvas.put(x, between, "");
            x += between.chars().count();
        }
        let code = if beside.old.is_some() {
            second_color
        } else {
            code
        };
        canvas.put(x, &plain(&beside.time), code);
    }
    (canvases.into_iter())
        .map(|canvas| canvas.finish(opts.color))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::render::{document, document_diff, interactive, terminal, terminal_diff};
    use crate::{Edge, Recorder, Table, Timebase, View, diff};

    /// An axis that finds its zero position, in cycles of 1 ms. A lamp isn't in the table, and blinks while it moves.
    fn axis(find: u64, last: &str) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let (step, lamp) = (rec.text("step"), rec.bool("lamp"));
        let mut t = 0;
        for (name, length) in [("on", 20), ("find", find), ("leave", 30), ("move", 60)] {
            for i in 0..length {
                rec.tick(t);
                rec.set(step, name);
                rec.set(lamp, name == "move" && i % 20 >= 15);
                t += 1;
            }
        }
        rec.tick(t);
        rec.set(step, last);
        rec.set(lamp, false);
        rec.tick(t + 9);
        rec.finish()
    }

    fn is(step: &str) -> Edge {
        Edge::becomes("step", step)
    }

    fn homing() -> Table {
        Table::of(["step"])
            .ruler("homing", is("find"), is("move"))
            .marker("at zero", is("move"))
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().filter(|line| !line.is_empty()).collect()
    }

    #[test]
    fn a_bracket_covers_its_rows() {
        let (w, view) = (axis(50, "stop"), View::of(homing()));
        let opts = TermOptions::default();
        assert_eq!(
            lines(&terminal(&w, &view, &opts)),
            [
                "@ [ms]  for [ms]  step",
                "     0        20  on",
                "    20        50  find     ┐ homing  80 ms",
                "    70        30  leave    ┘",
                "   100        60  move     ◂ at zero",
                "   160        10  stop",
                "   170         ■",
                "not shown: lamp",
            ]
        );
        let ascii = terminal(&w, &view, &opts.ascii(true));
        assert!(ascii.contains("leave    +\n") && ascii.contains("move     < at zero\n"));
        let image = document(&w, &view).text;
        for part in [
            ">homing<",
            ">80 ms<",
            ">at zero<",
            r#"<path class="moment""#,
        ] {
            assert!(image.contains(part), "{part}: {image}");
        }
    }

    #[test]
    fn another_time() {
        let (old, new, view) = (axis(50, "stop"), axis(70, "stop"), View::of(homing()));
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default());
        assert!(text.contains("find     ┐ homing  80 → 100 ms\n"), "{text}");
        assert!(text.contains("◂ at zero\n"), "the same event: {text}");
        let svg = document_diff(&old, &new, &d, &view).text;
        for part in [
            "class=\"ruler\"",
            ">homing<",
            "class=\"gone struck\"",
            ">80<",
            ">100 ms<",
            "<path class=\"moment\"",
        ] {
            assert!(svg.contains(part), "{part}: {svg}");
        }
        // The page has the same.
        let json = interactive(Some(&old), &new, &view);
        let bracket =
            "<b>homing</b> <span class=\\\"fails\\\"><del>80</del> <ins>100 ms</ins></span>";
        assert!(json.contains(bracket), "{json}");
    }

    /// Without colors, one still sees which recording has it.
    #[test]
    fn only_in_one_recording() {
        let (old, new) = (axis(50, "stop"), axis(50, "fault"));
        let table = Table::of(["step"])
            .marker("in position", is("stop"))
            .marker("call the service", is("fault"))
            .ruler("the way", is("move"), is("stop"));
        let text = terminal_diff(
            &old,
            &new,
            &diff(&old, &new),
            &View::of(table),
            &TermOptions::default(),
        );
        for part in [
            "◂ - in position",
            "◂ + call the service",
            "│ the way  60 → at least 70 ms\n",
            " ▼\n",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!text.contains("not found"), "{text}");
    }

    /// The signals of a ruler don't need a column, so it can start in the middle of a row, and be there several times.
    #[test]
    fn within_a_row() {
        let w = axis(50, "stop");
        let found = |annotation: AnnotationKind| {
            let label = "a".into();
            let all = [Annotation::new(label, annotation)];
            let found = find(&all, &w, &[0, 20, 70, 100, 160].map(Tick));
            let labels = TimeLabels::new(w.timebase(), w.end());
            let of = |f: &Found| (f.rows, f.within, f.is_open(), f.times(&labels)[0].clone());
            found.iter().map(of).collect::<Vec<_>>()
        };
        let ruler = |from, to| found(AnnotationKind::Ruler(from, to));
        let (on, off) = (Edge::rise("lamp"), Edge::fall("lamp"));
        let no = [false; 2];
        // At 115, 135 and 155, each time for 5 ms. The last one ends where the next row begins.
        assert_eq!(
            ruler(on.clone(), off.clone()),
            [([3, 3], [true, true], no, "3× 5 ms".to_owned())]
        );
        assert_eq!(
            ruler(is("find"), on.clone()),
            [([1, 3], [false, true], no, "95 ms".to_owned())]
        );
        assert_eq!(
            ruler(on.clone(), is("nowhere")),
            [(
                [3, 4],
                [true, false],
                [false, true],
                "at least 15 ms".to_owned()
            )]
        );
        assert_eq!(
            ruler(is("on"), is("find")),
            [([0, 0], no, [true, false], "at least 20 ms".to_owned())]
        );
        assert_eq!(
            found(AnnotationKind::Marker(on)),
            [([3, 3], [true, false], no, "3×".to_owned())]
        );
        assert_eq!(ruler(is("nowhere"), off), []);
    }

    /// Nothing else says that a bracket is longer, so it isn't enough that both are as long as `pt`.
    #[test]
    fn counted_in_a_signal() {
        let run = |pt: u16, delay: u16| {
            let period = Duration::from_millis(10);
            let mut rec = Recorder::new(Timebase::cycles(period));
            let (step, preset) = (
                rec.enumeration("step", ["Wait", "Run"]),
                rec.int::<u16>("pt"),
            );
            rec.unit(preset, "ms");
            rec.set(preset, pt);
            for t in 0..20_u16 {
                rec.tick(t.into());
                let is_waiting = 10 * t < delay || 10 * t >= 100 && 10 * t < 100 + delay;
                rec.set(step, if is_waiting { "Wait" } else { "Run" });
            }
            rec.finish()
        };
        let [from, to] = ["Wait", "Run"].map(|name| Edge::becomes("step", name));
        let view = View::of(Table::of(["step"]).ruler_in("pt", "wait", from, to));
        let text = terminal(&run(50, 50), &view, &TermOptions::default());
        assert!(text.contains("] wait  pt\n"), "{text}");
        let both = |old: Recording, new: Recording| {
            let d = diff(&old, &new);
            terminal_diff(&old, &new, &d, &view, &TermOptions::default())
        };
        let text = both(run(50, 50), run(50, 60));
        assert!(text.contains("pt → pt + 10 ms"), "{text}");
        let text = both(run(50, 50), run(70, 70));
        assert!(text.contains("50 → 70 ms"), "{text}");
    }

    #[test]
    fn one_that_never_happens() {
        let (w, view) = (
            axis(50, "stop"),
            View::of(homing().ruler("fault", is("fault"), is("on"))),
        );
        let text = terminal(&w, &view, &TermOptions::default());
        assert!(text.contains("\nnot found: fault"), "{text}");
        // That was accepted, so a difference is about something else.
        let new = axis(70, "stop");
        let text = terminal_diff(&w, &new, &diff(&w, &new), &view, &TermOptions::default());
        assert!(text.contains("homing") && !text.contains("fault"), "{text}");
    }

    /// The accepted recording has the ends of a bracket in rows that don't differ.
    #[test]
    fn what_differs_is_not_left_out() {
        let record = |late: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (n, lamp) = (rec.int::<u64>("n"), rec.bool("lamp"));
            for t in 0..400 {
                rec.tick(t);
                rec.set(n, t / 10);
                rec.set(lamp, (55..305 + late).contains(&t));
            }
            rec.finish()
        };
        let (old, new) = (record(0), record(2));
        let table = Table::of(["n"]).ruler("lamp", Edge::rise("lamp"), Edge::fall("lamp"));
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &View::of(table), &TermOptions::default());
        assert!(text.contains("lamp  250 → 252 ticks"), "{text}");
        assert!(text.contains('┐') && text.contains('┘'), "{text}");
        assert!(text.contains("24 unchanged rows"), "{text}");
    }

    /// What a tolerance allows isn't marked as a failure, and isn't shown at all for two recordings with names.
    #[test]
    fn what_a_tolerance_allows() {
        let record = |shift: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (step, x) = (rec.text("step"), rec.real("x", 1));
            rec.tolerance(x, 5.0);
            for t in 0..100_u32 {
                rec.tick(t.into());
                rec.set(step, if t < 50 { "up" } else { "stay" });
                rec.set(x, f64::from(t) + shift);
            }
            rec.finish()
        };
        let (old, new) = (record(0.0), record(3.0));
        let view = || {
            let rest = Table::of(["step"]).ruler("rest", Edge::above("x", 20.0), is("stay"));
            View::of(rest)
        };
        let d = diff(&old, &new);
        assert!(d.is_empty());
        let svg = document_diff(&old, &new, &d, &view()).text;
        assert!(svg.contains(">29<") && svg.contains(">32 ticks<"), "{svg}");
        assert!(!svg.contains("class=\"area"), "nothing fails: {svg}");
        let pair = view().comparing(["simulated", "measured"], Vec::new());
        let text = terminal_diff(&old, &new, &d, &pair, &TermOptions::default());
        assert!(text.contains("rest  32 ticks"), "{text}");
    }

    proptest! {
        /// Wherever something happens: brackets on the same level don't touch each other, and each measurement is there.
        #[test]
        fn brackets_have_their_own_place(
            steps in prop::collection::vec((1..4_u64, 0..3_u8, any::<bool>()), 1..30),
        ) {
            let mut rec = Recorder::new(Timebase::ticks());
            let (n, on) = (rec.int::<u8>("n"), rec.bool("on"));
            let (mut t, mut starts) = (0, vec![Tick(0)]);
            let mut before = None;
            for (length, value, is_on) in steps {
                rec.tick(t);
                rec.set(n, value);
                rec.set(on, is_on);
                if before.is_some_and(|before| before != value) {
                    starts.push(Tick(t));
                }
                before = Some(value);
                t += length;
            }
            rec.tick(t);
            let w = rec.finish();
            let one = Edge::becomes("n", 1);
            let kinds = [
                AnnotationKind::Ruler(one.clone(), Edge::fall("on")),
                AnnotationKind::Ruler(Edge::rise("on"), Edge::fall("on")),
                AnnotationKind::Ruler(Edge::change("on"), Edge::change("on")),
                AnnotationKind::Marker(one),
                AnnotationKind::Marker(Edge::change("on")),
            ];
            let all = kinds.map(|kind| Annotation::new("a".into(), kind));
            let found = find(&all, &w, &starts);
            let count: usize = found.iter().map(|f| f.stretches.len()).sum();
            prop_assert_eq!(count, all.iter().map(|a| stretches(&w, a).len()).sum::<usize>());
            let shown = beside(&found, &TimeLabels::new(w.timebase(), w.end()));
            for (i, a) in shown.iter().enumerate() {
                prop_assert!(a.rows[0] <= a.rows[1] && a.rows[1] < starts.len());
                for b in shown[..i].iter().filter(|b| b.level == a.level) {
                    prop_assert!(a.rows[1] < b.rows[0] || b.rows[1] < a.rows[0]);
                }
            }
        }
    }
}
