//! Terminal drawing of a [`Picture`]: one braille plot per side, the time axis at the bottom.
//! See the [render docs](super).
//!
//! A line is `<label> [<tag>] <gutter><cells>`:
//! - **label:** the signal path (first line of a track only), at most [`MAX_LABEL`] wide.
//! - **tag:** `accepted` / `new` / `added` / `removed` in diffs; absent in plain views.
//! - **gutter:** y-axis labels (`320 ┤`, `Run ┤`), the corner of the time axis, else blank.
//! - **cells:** one char and color per column.

use std::fmt::Write as _;
use std::ops::Range;

use super::layout::{Axis, Column, Piece};
use super::log::Entry;
use super::names::Columns;
use super::plot::{
    Lane, LaneItem, Numbers, Picture, Role, Side, TimeLabels, Track, YAxis, column_in, column_of,
    nice_step, spans_apart, start_of, starts_sample, truncate, visible_span,
};
use super::{Drawing, TermOptions};
use crate::diff::Diff;
use crate::recording::Recording;
use crate::time::{Tick, Timebase};
use crate::view::{Interpolation, View};

/// Widest label column; longer labels are cut with `…`.
const MAX_LABEL: usize = 32;

/// The label of the numbers of log entries.
const LOG: &str = "log";
/// Narrowest plot area, however narrow the terminal.
const MIN_WAVE: usize = 10;
/// Discrete axes with up to this many levels get one row per level.
const ROW_PER_LEVEL: usize = 8;
/// Most rows of a discrete plot: 128 levels at their own height, more share dots.
const MAX_LEVEL_ROWS: usize = 32;
/// Most rows of an int or real plot, whatever [`TermOptions::plot_rows`] says.
const MAX_PLOT_ROWS: usize = 256;

/// The characters to draw with.
struct Glyphs {
    ellipsis: char,
    gap: char,
    differs: char,
    axis: char,
    axis_mark: char,
    axis_corner: char,
    y_mark: char,
    y_line: char,
    /// `None`: braille plots; `Some(c)`: one `c` per cell with any dot.
    plot_dot: Option<char>,
    marker: char,
    /// Ruler: start, line, end, and both ends in one column.
    ruler: [char; 4],
}

const UNICODE: Glyphs = Glyphs {
    ellipsis: '…',
    gap: '⋯',
    differs: '━',
    axis: '─',
    axis_mark: '┬',
    axis_corner: '└',
    y_mark: '┤',
    y_line: '│',
    plot_dot: None,
    marker: '▼',
    ruler: ['├', '─', '┤', '│'],
};

const ASCII: Glyphs = Glyphs {
    ellipsis: '~',
    gap: ':',
    differs: '=',
    axis: '-',
    axis_mark: '+',
    axis_corner: '+',
    y_mark: '+',
    y_line: '|',
    plot_dot: Some('*'),
    marker: 'v',
    ruler: ['|', '-', '|', '|'],
};

/// Color of a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paint {
    Plain,
    /// Axes, guides, the difference bar, and accepted values that are the same.
    Dim,
    /// Accepted values where they differ.
    Red,
    /// New values where they differ.
    Green,
}

impl Paint {
    fn code(self) -> Option<&'static str> {
        match self {
            Paint::Plain => None,
            Paint::Dim => Some("2"),
            Paint::Red => Some("31"),
            Paint::Green => Some("32"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Cell {
    ch: char,
    paint: Paint,
}

const BLANK: Cell = Cell {
    ch: ' ',
    paint: Paint::Plain,
};

/// One output line before the label, tag and gutter columns are padded.
struct Line {
    label: String,
    tag: &'static str,
    gutter: String,
    cells: Vec<Cell>,
}

impl Line {
    fn new(label: String, tag: &'static str, gutter: String, cells: Vec<Cell>) -> Self {
        Self {
            label,
            tag,
            gutter,
            cells,
        }
    }
}

/// Everything plots need to draw.
struct Frame<'a> {
    columns: Vec<Column>,
    glyphs: &'a Glyphs,
    color: bool,
    overlay: bool,
}

/// The tag and color of a one-sided track.
fn role_style(role: Role) -> (&'static str, Paint) {
    match role {
        Role::Only | Role::Same => ("", Paint::Plain),
        Role::Removed => ("removed", Paint::Red),
        Role::Added => ("added", Paint::Green),
    }
}

/// A [`YAxis`] on braille rows.
struct TermAxis {
    y: YAxis,
    rows: usize,
    /// One row per level: each level is drawn at the same height in its row, level with the
    /// `┤` mark.
    row_per_level: bool,
    /// Gutter label per row, top to bottom; placed in [`YAxis::ticks_by_priority`] order.
    labels: Vec<Option<String>>,
}

impl TermAxis {
    /// Continuous axes get `plot_rows` rows; discrete ones a row per level up to
    /// [`ROW_PER_LEVEL`] levels, else four levels per row (one braille dot row each), up to
    /// [`MAX_LEVEL_ROWS`] rows.
    fn new(y: YAxis, plot_rows: usize, ellipsis: char) -> Self {
        let (rows, row_per_level) = match y.level_count() {
            None if y.is_flat() => (1, false),
            None => (plot_rows, false),
            Some(n) if n <= ROW_PER_LEVEL => (n.max(1), true),
            Some(n) => (n.div_ceil(4).clamp(ROW_PER_LEVEL, MAX_LEVEL_ROWS), false),
        };
        let mut axis = TermAxis {
            y,
            rows,
            row_per_level,
            labels: vec![None; rows],
        };
        let ticks = axis.y.ticks_by_priority();
        for (position, text) in ticks {
            let row = axis.dot_row(position) / 4;
            if axis.labels[row].is_none() {
                axis.labels[row] = Some(truncate(&text, axis.y.label_width(), ellipsis));
            }
        }
        axis
    }

    /// Dot row, counted from the top, of an axis position.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "the result is clamped to the plot height"
    )]
    fn dot_row(&self, position: f64) -> usize {
        if self.row_per_level {
            let level = position as usize;
            return (self.rows - 1 - level.min(self.rows - 1)) * 4 + 1;
        }
        let max = (self.rows * 4 - 1) as f64;
        let from_bottom = (self.y.fraction(position) * max).round().clamp(0.0, max) as usize;
        self.rows * 4 - 1 - from_bottom
    }
}

pub(super) fn recording(w: &Recording, view: &View, opts: &TermOptions) -> Drawing {
    let picture = Picture::of_recording(w, view);
    if picture.tracks.is_empty() {
        return Drawing {
            plots: vec!["(no signals)".to_owned()],
            ..empty(&picture, opts)
        };
    }
    draw(&picture, opts)
}

pub(super) fn diff(
    old: &Recording,
    new: &Recording,
    diff: &Diff,
    view: &View,
    opts: &TermOptions,
) -> Drawing {
    let picture = Picture::of_diff(old, new, diff, view, opts.context);
    if picture.tracks.is_empty() {
        return empty(&picture, opts);
    }
    draw(&picture, opts)
}

/// A drawing with only the picture's details.
fn empty(picture: &Picture, opts: &TermOptions) -> Drawing {
    Drawing {
        title: picture.title.clone(),
        legend: Columns::new(&picture.short, opts.width).text(),
        lanes: Vec::new(),
        plots: Vec::new(),
        signals: Vec::new(),
        axis: Vec::new(),
        notes: (log_notes(picture, opts, false).into_iter())
            .chain(picture.notes(None))
            .collect(),
        plot_x: 0,
        columns: Vec::new(),
        full: picture.full.clone(),
        shown: picture.full.start..picture.full.start,
    }
}

/// Width of the label column: track and lane labels, and the time axis caption.
fn label_width(picture: &Picture) -> usize {
    let tracks = picture.tracks.iter().map(|t| &t.label);
    let lanes = picture.lanes.iter().map(|l| &l.label);
    let log = (!picture.log.is_empty()).then_some(LOG.len());
    tracks
        .chain(lanes)
        .map(|l| l.chars().count())
        .chain(log)
        .chain([picture.time_labels().caption().chars().count()])
        .max()
        .unwrap_or(0)
        .min(MAX_LABEL)
}

/// Lays out the time axis and draws all tracks and the time axis.
fn draw(picture: &Picture, opts: &TermOptions) -> Drawing {
    let glyphs = if opts.ascii { &ASCII } else { &UNICODE };
    let plot_rows = opts.plot_rows.clamp(1, MAX_PLOT_ROWS);
    let tracks = &picture.tracks;
    let y_axes: Vec<Vec<TermAxis>> = tracks
        .iter()
        .map(|t| {
            t.axes(false)
                .into_iter()
                .map(|y| TermAxis::new(y, plot_rows, glyphs.ellipsis))
                .collect()
        })
        .collect();

    let label_width = label_width(picture);
    let tag_width = tracks
        .iter()
        .flat_map(|t| t.sides.iter().map(|(_, role)| role_style(*role).0.len()))
        .chain(
            tracks
                .iter()
                .filter(|t| t.changed.is_some())
                .map(|_| "accepted".len()),
        )
        .max()
        .unwrap_or(0);
    let gutter_width = y_axes
        .iter()
        .flatten()
        .flat_map(|a| a.labels.iter().flatten())
        .map(|l| l.chars().count() + 2)
        .max()
        .unwrap_or(1);
    let plot_x = label_width + 1 + if tag_width > 0 { tag_width + 1 } else { 0 } + gutter_width;
    let wave_width = opts.width.saturating_sub(plot_x).max(MIN_WAVE);

    let axis = match &opts.range {
        Some(range) => Axis::range(picture.full.clone(), range.clone(), wave_width),
        None => Axis::new(
            picture.full.clone(),
            &picture.events(),
            picture.focus,
            wave_width,
        ),
    };
    let frame = Frame {
        columns: axis.columns(),
        glyphs,
        color: opts.color,
        overlay: opts.overlay,
    };
    let format = |line: &Line| format_line(line, label_width, tag_width, gutter_width, &frame);

    // Blank lines separate tracks, except between small ones in a plain frame.
    let separate_all = tracks
        .iter()
        .any(|t| t.changed.is_some() || t.sides.iter().any(|(_, r)| *r != Role::Only));
    let mut plots: Vec<String> = Vec::new();
    let mut signals = Vec::new();
    let mut previous_tall = false;
    for (i, (track, track_axes)) in tracks.iter().zip(&y_axes).enumerate() {
        let track_lines = track_lines(&frame, track, track_axes);
        let tall = track_lines.len() > 2;
        if i > 0 && (separate_all || tall || previous_tall) {
            plots.push(String::new());
        }
        previous_tall = tall;
        let start = plots.len();
        plots.extend(track_lines.iter().map(format));
        signals.push((track.path.clone(), start..plots.len()));
    }
    let lanes = (picture.lanes.iter().map(|l| lane_line(&frame, l)))
        .chain(log_lines(&frame, &picture.log))
        .map(|line| format(&line))
        .collect();
    let axis_lines = time_axis(&frame, &axis, picture.timebase)
        .iter()
        .map(format)
        .collect();
    let notes = window_note(&axis, &picture.spans, &picture.time_labels())
        .into_iter()
        .chain(log_notes(picture, opts, true))
        .chain(picture.notes(None))
        .collect();
    let columns = frame
        .columns
        .iter()
        .map(|c| match c {
            Column::Tick { tick, .. } => *tick..Tick(tick.0 + 1),
            Column::Gap { range, .. } => range.clone(),
        })
        .collect();
    Drawing {
        title: picture.title.clone(),
        legend: Columns::new(&picture.short, opts.width).text(),
        lanes,
        plots,
        signals,
        axis: axis_lines,
        notes,
        plot_x,
        columns,
        full: axis.full.clone(),
        shown: axis.shown(),
    }
}

/// The numbers of log entries, where they were logged.
fn log_lines(frame: &Frame, log: &[Entry]) -> Vec<Line> {
    let count = frame.columns.len();
    let digits = |i: usize| (i + 1).to_string().len();
    #[allow(clippy::cast_precision_loss, reason = "a few hundred columns")]
    let numbers = Numbers::new(
        log,
        |tick| column_of(&frame.columns, tick).map(|i| i as f64),
        |i| (digits(i) + 1) as f64,
    );
    let mut rows = vec![vec![BLANK; count]; numbers.rows];
    for (row, x, i, is_old) in numbers.places {
        let paint = match (log[i].differs(), is_old) {
            (false, _) => Paint::Plain,
            (true, true) => Paint::Red,
            (true, false) => Paint::Green,
        };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a column"
        )]
        let x = (x as usize).min(count.saturating_sub(digits(i)));
        for (cell, ch) in rows[row][x..].iter_mut().zip((i + 1).to_string().chars()) {
            *cell = Cell { ch, paint };
        }
    }
    (rows.into_iter().enumerate())
        .map(|(i, cells)| {
            let label = if i == 0 { LOG } else { "" };
            Line::new(label.to_owned(), "", String::new(), cells)
        })
        .collect()
}

/// What the numbers mean. Without plots, there are none.
fn log_notes(picture: &Picture, opts: &TermOptions, with_numbers: bool) -> Vec<String> {
    let labels = picture.time_labels();
    let width = picture.log.len().to_string().len();
    (picture.log.iter().zip(1..))
        .map(|(entry, number)| {
            let text = entry.terminal(&labels, opts);
            if with_numbers {
                format!("{number:>width$}  {text}")
            } else {
                format!("{LOG}  {text}")
            }
        })
        .collect()
}

/// A marker or ruler lane: `▼` per marker, `├── 50 ms ──┤` per ruler measurement. A length that
/// doesn't fit inside goes next to the bracket, and is left out if there is no room either: a
/// cut-off number would be misread. A bracket that is open at the edge goes on outside.
fn lane_line(frame: &Frame, lane: &Lane) -> Line {
    let mut cells = vec![BLANK; frame.columns.len()];
    let [open, fill, close, single] = frame.glyphs.ruler;
    let mut lengths = Vec::new();
    for item in &lane.items {
        match item {
            LaneItem::At(tick) => {
                if let Some(i) = column_of(&frame.columns, *tick) {
                    cells[i].ch = frame.glyphs.marker;
                }
            }
            LaneItem::Span(range, length) => {
                let Some(((a, starts), (b, ends))) = visible_span(&frame.columns, range) else {
                    continue;
                };
                for cell in &mut cells[a..=b] {
                    cell.ch = fill;
                }
                if starts {
                    cells[a].ch = open;
                }
                if ends {
                    cells[b].ch = if a == b && starts { single } else { close };
                }
                lengths.push((a, b, length));
            }
        }
    }
    for (a, b, length) in lengths {
        let len = length.chars().count();
        // With a blank on each side.
        let text = format!(" {length} ");
        let inside = b.saturating_sub(a + 1);
        // Blank, or beyond the edge.
        let free = |from: usize, to: usize| {
            let to = to.min(cells.len());
            cells[from.min(to)..to].iter().all(|c| c.ch == ' ')
        };
        let from = if inside >= len + 4 {
            a + 1 + (inside - (len + 2)) / 2
        } else if b + 1 + len < cells.len() && free(b + 1, b + len + 3) {
            b + 1
        } else if a > len && free(a - len - 1, a) && (a < len + 2 || free(a - len - 2, a)) {
            a - len - 1
        } else {
            continue;
        };
        // On the left, the text starts without its first blank: there may be no column for it.
        let text = if from < a { &text[1..] } else { &text[..] };
        for (cell, ch) in cells[from..].iter_mut().zip(text.chars()) {
            cell.ch = ch;
        }
    }
    Line::new(lane.label.clone(), "", String::new(), cells)
}

/// The lines of one track; `y_axes` in the order of [`Track::axes`].
fn track_lines(frame: &Frame, track: &Track, y_axes: &[TermAxis]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut label = Some(track.label.clone());
    let mut take_label = || label.take().unwrap_or_default();
    let mut remaining = y_axes.iter();
    let mut next_axis = || remaining.next().expect("one axis per plot");

    for (side, role) in &track.sides {
        let axis = next_axis();
        let (tag, paint) = role_style(*role);
        push_rows(
            &mut lines,
            &mut take_label,
            tag,
            plot(frame, axis, *side, &track.guides, &|_| paint),
        );
        push_legend(&mut lines, frame, axis);
    }
    if let Some((old, new, spans)) = track.changed {
        let in_span = |column: &Column| column_in(column, spans);
        let spans = &spans_apart(old, new, spans);
        // Also where only one of them goes on.
        let common = old.w.end().min(new.w.end());
        let apart = |column: &Column| column_in(column, spans) || start_of(column) >= common;
        let old_paint = |column: &Column| {
            if apart(column) {
                Paint::Red
            } else {
                Paint::Dim
            }
        };
        let new_paint = |column: &Column| {
            if apart(column) {
                Paint::Green
            } else {
                Paint::Plain
            }
        };
        let old_axis = next_axis();
        if old.category() == new.category() {
            if frame.color && frame.overlay {
                let rows = overlay(frame, old_axis, old, new, &track.guides, &apart);
                push_rows(&mut lines, &mut take_label, "", rows);
            } else {
                let rows = plot(frame, old_axis, old, &track.guides, &old_paint);
                push_rows(&mut lines, &mut take_label, "accepted", rows);
                let rows = plot(frame, old_axis, new, &track.guides, &new_paint);
                push_rows(&mut lines, &mut take_label, "new", rows);
            }
            push_legend(&mut lines, frame, old_axis);
        } else {
            let new_axis = next_axis();
            let rows = plot(frame, old_axis, old, &track.guides, &old_paint);
            push_rows(&mut lines, &mut take_label, "accepted", rows);
            push_legend(&mut lines, frame, old_axis);
            let rows = plot(frame, new_axis, new, &track.guides, &new_paint);
            push_rows(&mut lines, &mut take_label, "new", rows);
            push_legend(&mut lines, frame, new_axis);
        }
        let bar: Vec<Cell> = frame
            .columns
            .iter()
            .map(|c| {
                if in_span(c) {
                    Cell {
                        ch: frame.glyphs.differs,
                        paint: Paint::Dim,
                    }
                } else {
                    BLANK
                }
            })
            .collect();
        if bar.iter().any(|c| c.ch != ' ') {
            lines.push(Line::new(String::new(), "", String::new(), bar));
        }
    }
    lines
}

/// Appends `(gutter, cells)` rows; the label goes on the first line of the track, the tag on
/// the first row of this plot.
fn push_rows(
    lines: &mut Vec<Line>,
    label: &mut impl FnMut() -> String,
    tag: &'static str,
    rows: Vec<(String, Vec<Cell>)>,
) {
    for (i, (gutter, cells)) in rows.into_iter().enumerate() {
        let tag = if i == 0 { tag } else { "" };
        lines.push(Line::new(label(), tag, gutter, cells));
    }
}

/// The text legend below a plot: one line per `#n` entry, cut to the plot width.
fn push_legend(lines: &mut Vec<Line>, frame: &Frame, axis: &TermAxis) {
    for entry in &axis.y.legend {
        let text = truncate(entry, frame.columns.len(), frame.glyphs.ellipsis);
        let cells = text
            .chars()
            .map(|ch| Cell {
                ch,
                paint: Paint::Plain,
            })
            .collect();
        lines.push(Line::new(String::new(), "", String::new(), cells));
    }
}

/// Dots of one side as braille bits per cell, `[row][column]`. Sample-and-hold: horizontal
/// runs, vertical lines at changes; or [linear](linear_canvas). Undefined values and ticks after
/// the end have no dots.
fn canvas(frame: &Frame, axis: &TermAxis, side: Side) -> Vec<Vec<u8>> {
    let mut cells = vec![vec![0u8; frame.columns.len()]; axis.rows];
    let mut set = |x: usize, y: usize| cells[y / 4][x / 2] |= BITS[y % 4][x % 2];
    if side.look.interpolation == Interpolation::Linear {
        linear_canvas(frame, axis, side, &mut set);
        return cells;
    }
    let mut previous: Option<usize> = None;
    for (col, column) in frame.columns.iter().enumerate() {
        let y = side
            .value(column)
            .and_then(|v| axis.y.position(side.decl(), v))
            .map(|p| axis.dot_row(p));
        for dx in 0..2 {
            let x = col * 2 + dx;
            if let Some(y) = y {
                set(x, y);
                if let Some(p) = previous {
                    for between in p.min(y)..=p.max(y) {
                        set(x, between);
                    }
                }
            }
            previous = y;
        }
    }
    cells
}

/// Braille dot bits by dot row (within a cell) and dot column.
const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// Straight lines between the samples, each at the first dot of its tick; the last sample of a
/// run (before undefined values or the end) holds to the end of its tick. `set(x, y)` sets one
/// dot.
fn linear_canvas(frame: &Frame, axis: &TermAxis, side: Side, set: &mut impl FnMut(usize, usize)) {
    // The run's last sample, and the last dot column of the run so far.
    let mut run: Option<((usize, usize), usize)> = None;
    let hold = |set: &mut dyn FnMut(usize, usize), run: Option<((usize, usize), usize)>| {
        if let Some(((x, y), end)) = run {
            for x in x..=end {
                set(x, y);
            }
        }
    };
    for (col, column) in frame.columns.iter().enumerate() {
        let Some(y) = side
            .value(column)
            .and_then(|v| axis.y.position(side.decl(), v))
            .map(|p| axis.dot_row(p))
        else {
            hold(set, run.take());
            continue;
        };
        let x = col * 2;
        run = match run {
            Some((sample, _)) if !starts_sample(column) => Some((sample, x + 1)),
            Some((sample, _)) => {
                line(set, sample, (x, y));
                Some(((x, y), x + 1))
            }
            None => Some(((x, y), x + 1)),
        };
    }
    hold(set, run);
}

/// The dots from `a` to `b` (`a.0 < b.0`), without gaps on steep slopes.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "dot coordinates are small"
)]
fn line(set: &mut impl FnMut(usize, usize), a: (usize, usize), b: (usize, usize)) {
    let y_at = |x: usize| {
        let t = (x - a.0) as f64 / (b.0 - a.0) as f64;
        (a.1 as f64 + t * (b.1 as f64 - a.1 as f64)).round() as usize
    };
    let mut last = a.1;
    for x in a.0..=b.0 {
        let y = y_at(x);
        for between in last.min(y)..=last.max(y) {
            set(x, between);
        }
        last = y;
    }
}

/// Dots of guide lines on a number axis: dotted (left dot column of each cell only), so they
/// stay distinct from curves without colors. Empty on other axes.
fn guide_dots(frame: &Frame, axis: &TermAxis, guides: &[Side]) -> Vec<Vec<u8>> {
    const LEFT: u8 = 0x01 | 0x02 | 0x04 | 0x40;
    let mut dots = vec![vec![0u8; frame.columns.len()]; axis.rows];
    if axis.y.level_count().is_some() {
        return dots;
    }
    for guide in guides {
        for (row, cells) in canvas(frame, axis, *guide).into_iter().enumerate() {
            for (col, bits) in cells.into_iter().enumerate() {
                dots[row][col] |= bits & LEFT;
            }
        }
    }
    dots
}

/// One side's plot, over its track's guides (dim where the curve leaves a cell empty).
fn plot(
    frame: &Frame,
    axis: &TermAxis,
    side: Side,
    guides: &[Side],
    paint: &dyn Fn(&Column) -> Paint,
) -> Vec<(String, Vec<Cell>)> {
    let dots = canvas(frame, axis, side);
    let guide = guide_dots(frame, axis, guides);
    plot_rows(frame, axis, |row, col| match dots[row][col] {
        0 => (guide[row][col], Paint::Dim),
        bits => (bits | guide[row][col], paint(&frame.columns[col])),
    })
}

/// Accepted and new in one plot: new on top; in differing columns new is red, and accepted is
/// dim where new leaves a cell empty.
fn overlay(
    frame: &Frame,
    axis: &TermAxis,
    old: Side,
    new: Side,
    guides: &[Side],
    apart: &dyn Fn(&Column) -> bool,
) -> Vec<(String, Vec<Cell>)> {
    let old_dots = canvas(frame, axis, old);
    let new_dots = canvas(frame, axis, new);
    let guide = guide_dots(frame, axis, guides);
    plot_rows(frame, axis, |row, col| {
        let (o, n) = (old_dots[row][col], new_dots[row][col]);
        match (o, n, apart(&frame.columns[col])) {
            (0, 0, _) => (guide[row][col], Paint::Dim),
            (_, 0, true) => (o, Paint::Red),
            (_, 0, false) => (o | guide[row][col], Paint::Dim),
            (_, _, true) => (n, Paint::Green),
            (_, _, false) => (n, Paint::Plain),
        }
    })
}

/// Plot rows with the axis labels in the gutter; `cell(row, column)` gives bits and paint.
fn plot_rows(
    frame: &Frame,
    axis: &TermAxis,
    cell: impl Fn(usize, usize) -> (u8, Paint),
) -> Vec<(String, Vec<Cell>)> {
    let g = frame.glyphs;
    (0..axis.rows)
        .map(|row| {
            let gutter = match &axis.labels[row] {
                Some(label) => format!("{label} {}", g.y_mark),
                None => g.y_line.to_string(),
            };
            let cells = (0..frame.columns.len())
                .map(|col| {
                    let (bits, paint) = cell(row, col);
                    let ch = match (bits, g.plot_dot) {
                        (0, _) => ' ',
                        (_, Some(dot)) => dot,
                        (bits, None) => {
                            char::from_u32(0x2800 + u32::from(bits)).expect("braille block")
                        }
                    };
                    Cell { ch, paint }
                })
                .collect();
            (gutter, cells)
        })
        .collect()
}

/// Two lines: `└──┬────┬──` and the tick numbers below, at round steps.
fn time_axis(frame: &Frame, axis: &Axis, timebase: Timebase) -> Vec<Line> {
    let g = frame.glyphs;
    let columns = &frame.columns;
    let labels = TimeLabels::new(timebase, axis.full.end);
    let digits = labels.label(axis.full.end).len() as u64;
    let step = nice_step((digits + 2).div_ceil(axis.scale as u64));
    let piece_starts: Vec<Tick> = axis
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Ticks(r) => Some(r.start),
            Piece::Gap(_) => None,
        })
        .collect();

    let mut marks = vec![
        Cell {
            ch: g.axis,
            paint: Paint::Dim,
        };
        columns.len()
    ];
    let mut numbers = vec![BLANK; columns.len()];
    let mut free = 0;
    for (i, column) in columns.iter().enumerate() {
        match column {
            Column::Gap { index: 1, .. } => marks[i].ch = g.gap,
            Column::Tick { tick, first: true }
                if i >= free && (tick.0 % step == 0 || piece_starts.contains(tick)) =>
            {
                let text = labels.label(*tick);
                if i + text.len() > columns.len() {
                    continue; // a cut-off number would be misread
                }
                marks[i].ch = g.axis_mark;
                for (j, ch) in text.chars().enumerate() {
                    if let Some(cell) = numbers.get_mut(i + j) {
                        cell.ch = ch;
                    }
                }
                free = i + text.len() + 1;
            }
            _ => {}
        }
    }
    vec![
        Line::new(String::new(), "", g.axis_corner.to_string(), marks),
        Line::new(labels.caption(), "", String::new(), numbers),
    ]
}

/// A line with padded label, tag and gutter columns; colors as ANSI codes if enabled. No
/// trailing spaces.
fn format_line(
    line: &Line,
    label_width: usize,
    tag_width: usize,
    gutter_width: usize,
    frame: &Frame,
) -> String {
    let mut label: String = line.label.chars().take(label_width).collect();
    if line.label.chars().count() > label_width {
        label.pop();
        label.push(frame.glyphs.ellipsis);
    }
    let mut text = format!("{label:<label_width$} ");
    if tag_width > 0 {
        write!(text, "{:<tag_width$} ", line.tag).expect("writing to a String");
    }
    write!(text, "{:>gutter_width$}", line.gutter).expect("writing to a String");
    let last = line
        .cells
        .iter()
        .rposition(|c| c.ch != ' ')
        .map_or(0, |i| i + 1);
    let mut current: Option<&str> = None;
    for cell in &line.cells[..last] {
        let code = if frame.color && cell.ch != ' ' {
            cell.paint.code()
        } else {
            None
        };
        if code != current {
            if current.is_some() {
                text.push_str("\x1b[0m");
            }
            if let Some(code) = code {
                write!(text, "\x1b[{code}m").expect("writing to a String");
            }
            current = code;
        }
        text.push(cell.ch);
    }
    if current.is_some() {
        text.push_str("\x1b[0m");
    }
    text.trim_end().to_owned()
}

/// "showing 20–60 ms of 0–900 ms", plus differing regions after the window; `None` if every
/// tick is shown.
fn window_note(axis: &Axis, spans: &[Range<Tick>], labels: &TimeLabels) -> Option<String> {
    if !axis.is_windowed() {
        return None;
    }
    let shown = axis.shown();
    let mut note = labels.part(&shown, &axis.full);
    let mut sorted: Vec<Range<Tick>> = spans.to_vec();
    sorted.sort_by_key(|s| s.start);
    let mut regions: Vec<Range<Tick>> = Vec::new();
    for s in sorted {
        match regions.last_mut() {
            Some(last) if s.start <= last.end => last.end = last.end.max(s.end),
            _ => regions.push(s),
        }
    }
    let after = regions.iter().filter(|r| r.start >= shown.end).count();
    if after > 0 {
        let plural = if after == 1 { "" } else { "s" };
        write!(
            note,
            "; {after} more differing region{plural} from {} on",
            labels.point(shown.end)
        )
        .expect("writing to a String");
    }
    Some(note)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::diff::diff as compute_diff;
    use crate::recording::arbitrary;
    use crate::{Edge, Plot, Recorder, Scale};

    /// The drawings as text, as [`crate::render::terminal`] prints them.
    fn recording(w: &Recording, opts: &TermOptions) -> String {
        super::recording(w, &View::default(), opts).to_string()
    }

    fn diff(old: &Recording, new: &Recording, d: &Diff, opts: &TermOptions) -> String {
        super::diff(old, new, d, &View::default(), opts).to_string()
    }

    fn opts(width: usize) -> TermOptions {
        TermOptions {
            width,
            ..TermOptions::default()
        }
    }

    /// A pump: off until `start`, then on, level ramping up, pressure 1.5; a fault text at
    /// `fault`.
    fn pump(start: u64, fault: Option<u64>, end: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let on = rec.bool("pump.on");
        let level = rec.int::<u16>("pump.level");
        let pressure = rec.real("pump.pressure", 2);
        let state = rec.enumeration("pump.state", ["Idle", "Starting", "Run"]);
        let note = rec.text("pump.note");
        rec.unit(pressure, "bar");
        for t in 0..end {
            rec.tick(t);
            let running = t >= start;
            rec.set(on, running);
            let ramp = if running { (t - start).min(8) } else { 0 };
            rec.set(level, u16::try_from(ramp).unwrap() * 40);
            rec.set(pressure, if running { 1.5 } else { 0.0 });
            let s = match t.checked_sub(start) {
                None => "Idle",
                Some(0..=1) => "Starting",
                Some(_) => "Run",
            };
            rec.set(state, s);
            if Some(t) == fault {
                rec.set(note, "dry run");
            }
        }
        rec.finish()
    }

    #[test]
    fn recording_fits() {
        insta::assert_snapshot!(recording(&pump(3, Some(6), 16), &opts(80)));
    }

    #[test]
    fn recording_ascii() {
        let o = TermOptions {
            ascii: true,
            ..opts(80)
        };
        insta::assert_snapshot!(recording(&pump(3, Some(6), 16), &o));
    }

    #[test]
    fn quiet_stretches_fold() {
        insta::assert_snapshot!(recording(&pump(500, Some(2000), 5000), &opts(80)));
    }

    #[test]
    fn symlog() {
        let mut rec = Recorder::new(Timebase::ticks());
        let lin = rec.int::<u32>("flow.linear");
        let log = rec.int::<u32>("flow.symlog");
        for (t, v) in (0u64..).zip([0u32, 1, 10, 100, 1000, 10_000, 100_000]) {
            rec.tick(t * 3);
            rec.set(lin, v);
            rec.set(log, v);
        }
        rec.tick(23);
        let view = View::of(Plot::all().scale("flow.symlog", Scale::SymLog));
        insta::assert_snapshot!(super::recording(&rec.finish(), &view, &opts(60)));
    }

    #[test]
    fn diff_stacked_without_colors() {
        let old = pump(3, None, 16);
        let new = pump(5, Some(8), 18);
        insta::assert_snapshot!(diff(&old, &new, &compute_diff(&old, &new), &opts(80)));
    }

    #[test]
    fn diff_overlay_with_colors() {
        let old = pump(3, None, 12);
        let new = pump(5, None, 12);
        let o = TermOptions {
            color: true,
            ..opts(70)
        };
        let text = diff(&old, &new, &compute_diff(&old, &new), &o);
        // Colors made visible: [d]im, [r]ed, [/] reset.
        let visible = text
            .replace("\x1b[2m", "[d]")
            .replace("\x1b[31m", "[r]")
            .replace("\x1b[0m", "[/]");
        insta::assert_snapshot!(visible);
    }

    #[test]
    fn diff_kind_change_and_removed_signal() {
        let mut rec = Recorder::new(Timebase::ticks());
        let a = rec.int::<u8>("a");
        rec.bool("gone");
        rec.set(a, 7);
        rec.tick(3);
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let a = rec.int::<u16>("a");
        rec.set(a, 7);
        rec.tick(1);
        rec.set(a, 300);
        rec.tick(3);
        let new = rec.finish();
        insta::assert_snapshot!(diff(&old, &new, &compute_diff(&old, &new), &opts(60)));
    }

    #[test]
    fn busy_diff_is_windowed() {
        // A clock that is one tick late from tick 200 on, plus a glitch at 300: changes on
        // every tick, so nothing folds and a window around the first difference is shown.
        let make = |late: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let clk = rec.bool("clk");
            let q = rec.bool("q");
            for t in 0..400 {
                rec.tick(t);
                let shifted = if late && t >= 200 { t + 1 } else { t };
                rec.set(clk, shifted % 2 == 1);
                rec.set(q, late && t == 300);
            }
            rec.finish()
        };
        let (old, new) = (make(false), make(true));
        insta::assert_snapshot!(diff(&old, &new, &compute_diff(&old, &new), &opts(60)));
    }

    #[test]
    fn context_shows_unchanged_signals_in_order() {
        let make = |start: u64, with_gone: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let a = rec.bool("a");
            if with_gone {
                rec.bool("gone");
            }
            let b = rec.bool("b");
            let c = rec.bool("c");
            for t in 0..6 {
                rec.tick(t);
                rec.set(a, false);
                rec.set(b, t >= start);
                rec.set(c, true);
            }
            rec.finish()
        };
        let (old, new) = (make(2, true), make(3, false));
        let d = compute_diff(&old, &new);
        let paths = |o: &TermOptions| -> Vec<String> {
            super::diff(&old, &new, &d, &View::default(), o)
                .signals
                .into_iter()
                .map(|(p, _)| p)
                .collect()
        };
        assert_eq!(paths(&opts(60)), ["gone", "b"]);
        let with_context = TermOptions {
            context: true,
            ..opts(60)
        };
        assert_eq!(paths(&with_context), ["a", "gone", "b", "c"]);
    }

    #[test]
    fn range_zooms_in() {
        let w = pump(3, None, 100);
        let o = TermOptions {
            range: Some(Tick(2)..Tick(6)),
            ..opts(60)
        };
        let drawing = super::recording(&w, &View::default(), &o);
        assert_eq!(drawing.shown, Tick(2)..Tick(6));
        assert_eq!(drawing.columns.len() % 4, 0);
        let per_tick = drawing.columns.len() / 4;
        assert!(per_tick > 4, "deeper than the fit-all scale: {per_tick}");
        assert!(drawing.notes[0].starts_with("showing 20–60 ms of 0–1000 ms"));
    }

    #[test]
    fn overlay_can_be_switched_off() {
        let (old, new) = (pump(3, None, 12), pump(5, None, 12));
        let d = compute_diff(&old, &new);
        let o = TermOptions {
            color: true,
            ..opts(70)
        };
        let tags = |o: &TermOptions| diff(&old, &new, &d, o).matches(" accepted ").count();
        let overlaid = tags(&o);
        let stacked = tags(&TermOptions {
            overlay: false,
            ..o
        });
        assert!(stacked > overlaid, "{stacked} > {overlaid}");
    }

    #[test]
    fn long_labels_are_cut() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("plant.section_one.pump_station.main_pump.running");
        let text = recording(&rec.finish(), &opts(60));
        assert!(
            text.starts_with("plant.section_one.pump_station.… "),
            "{text}"
        );
    }

    #[test]
    fn braille_linear() {
        // 0 at tick 0, 3 at tick 1, then 3; 1 row (4 dot rows) high.
        let mut rec = Recorder::new(Timebase::ticks());
        let n = rec.int::<u8>("n");
        rec.set(n, 0);
        rec.tick(1);
        rec.set(n, 3);
        let o = TermOptions {
            plot_rows: 1,
            ..opts(20)
        };
        let view = View::of(Plot::all().interpolation("n", Interpolation::Linear));
        let text = super::recording(&rec.finish(), &view, &o).to_string();
        let plot = text.lines().next().unwrap();
        // A slope over tick 0 instead of the staircase's vertical line, then flat on top.
        assert!(plot.ends_with("⣀⡤⠴⠚⠉⠉⠉⠉"), "{plot:?}");
    }

    #[test]
    fn braille_staircase() {
        // 0 at tick 0, 3 at tick 1; 1 row (4 dot rows) high.
        let mut rec = Recorder::new(Timebase::ticks());
        let n = rec.int::<u8>("n");
        rec.set(n, 0);
        rec.tick(1);
        rec.set(n, 3);
        let o = TermOptions {
            plot_rows: 1,
            ..opts(20)
        };
        let text = recording(&rec.finish(), &o);
        let plot = text.lines().next().unwrap();
        // tick 0 on the bottom dot row (⣀), tick 1: a vertical line in the left dot column,
        // then the top dot row (⡏ then ⠉).
        assert!(plot.ends_with("⣀⣀⣀⣀⡏⠉⠉⠉"), "{plot:?}");
    }

    #[test]
    fn long_y_labels_go_scientific() {
        let mut rec = Recorder::new(Timebase::ticks());
        let big = rec.int::<i128>("big");
        rec.set(big, i128::MIN);
        rec.tick(1);
        rec.set(big, 12_345);
        let text = recording(&rec.finish(), &opts(60));
        let labels: Vec<_> = text
            .lines()
            .filter_map(|l| l.split_once(" ┤"))
            .map(|(g, _)| g.trim().rsplit(' ').next().unwrap().to_owned())
            .collect();
        assert_eq!(labels, ["12345", "-5.0e37", "-1.0e38", "-1.7e38"]);
    }

    #[test]
    fn many_levels_share_rows() {
        let mut rec = Recorder::new(Timebase::ticks());
        let names: Vec<String> = (0..20).map(|i| format!("S{i}")).collect();
        let state = rec.enumeration("state", &names);
        let w = rec.finish();
        let side = Side::new(
            &w,
            state.id(),
            &super::super::plot::Shown::new(&View::default(), &w, None),
        );
        let axis = TermAxis::new(YAxis::new(&[side]), 4, '…');
        assert_eq!(axis.rows, 8);
        let positions: std::collections::HashSet<usize> =
            (0..20).map(|i| axis.dot_row(f64::from(i))).collect();
        assert_eq!(positions.len(), 20, "every level has its own dot row");
    }

    #[test]
    fn ruler_lengths_are_whole_or_left_out() {
        // Pulses of 3 cycles (30 ms), `period` apart.
        let draw_ruler = |ends: u64, period: u64, range: Option<Range<Tick>>| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
            let on = rec.bool("on");
            for t in 0..ends {
                rec.tick(t);
                rec.set(on, t % period >= period - 4 && t % period < period - 1);
            }
            let o = TermOptions { range, ..opts(40) };
            let view = View::of(Plot::all().ruler("r", Edge::rise("on"), Edge::fall("on")));
            super::recording(&rec.finish(), &view, &o).lanes[0].clone()
        };
        for ends in 20..34 {
            let line = draw_ruler(ends, 20, None);
            assert!(
                !line.contains("30") || line.contains("30 ms"),
                "{ends}: {line:?}"
            );
        }
        let close = draw_ruler(30, 5, None);
        assert!(!close.contains('3'), "no room between them: {close:?}");
        // The end at tick 19 is not shown: the bracket is open, the length on the left.
        let cut = draw_ruler(40, 20, Some(Tick(0)..Tick(18)));
        assert!(cut.ends_with("30 ms ├─"), "{cut:?}");
    }

    #[test]
    fn many_levels_are_limited() {
        let mut rec = Recorder::new(Timebase::ticks());
        let note = rec.text("note");
        for t in 0..5000 {
            rec.tick(t);
            rec.set(note, &format!("a rather long message {t}"));
        }
        let drawing = super::recording(&rec.finish(), &View::default(), &opts(80));
        assert!(drawing.plots.len() < 80, "{} lines", drawing.plots.len());
    }

    #[test]
    fn ascii_cuts_labels_with_ascii() {
        let mut rec = Recorder::new(Timebase::ticks());
        let state = rec.enumeration("state", ["WaitingForTheOperator"]);
        rec.set(state, "WaitingForTheOperator");
        let o = TermOptions {
            ascii: true,
            ..opts(60)
        };
        let text = recording(&rec.finish(), &o);
        assert!(
            text.is_ascii() && text.contains("WaitingForTheOp~ +"),
            "{text}"
        );
    }

    #[test]
    fn huge_options_are_clamped() {
        let o = TermOptions {
            plot_rows: usize::MAX,
            ..opts(80)
        };
        let drawing = super::recording(&pump(3, None, 16), &View::default(), &o);
        assert!(drawing.plots.len() < 1000);
    }

    #[test]
    fn control_characters_from_files_never_reach_the_terminal() {
        // Snapshot files may contain them, escaped; the parser accepts them.
        let file = "---\nversion: 1\ntime-unit: tick\n---\n\
             signal n int u8 unit=\"a\\nb\"\n\
             signal state enum\n\n\
             @0\n  n=1\n  state=\"Not\\nReady\\u{1b}[2J\"\n@1\n  n=2\nend @2\n";
        let w = file
            .parse::<crate::format::Snapshot>()
            .unwrap_or_else(|e| panic!("{e}"))
            .recording;
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("n");
        let other = rec.finish();
        let d = compute_diff(&w, &other);
        for drawing in [
            super::recording(&w, &View::default(), &opts(80)),
            super::recording(&w, &View::of(Plot::of(["n"])), &opts(80)),
            super::diff(&w, &other, &d, &View::default(), &opts(80)),
        ] {
            let lines = (drawing.title.iter())
                .chain(&drawing.lanes)
                .chain(&drawing.plots)
                .chain(&drawing.axis)
                .chain(&drawing.notes);
            for line in lines {
                assert!(!line.contains(char::is_control), "{line:?}");
            }
        }
        let id = w.lookup("state").unwrap();
        let shown = w.decl(id).format_value(w.value_at(id, Tick(0)));
        assert_eq!(shown, "Not Ready\u{fffd}[2J");
    }

    fn strip_ansi(line: &str) -> String {
        let mut out = String::new();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    proptest! {
        /// Every line fits the width and no line ends in a space. Detail lines below the
        /// drawing (notes) may be longer.
        #[test]
        fn lines_fit(
            (a, view) in arbitrary::recording_and_view(),
            b in arbitrary::recording(),
            width in 70usize..140,
            ascii in any::<bool>(),
            color in any::<bool>(),
        ) {
            let o = TermOptions { width, color, ascii, plot_rows: 3, ..TermOptions::default() };
            let d = compute_diff(&a, &b);
            for drawing in [super::recording(&a, &view, &o), super::diff(&a, &b, &d, &view, &o)] {
                // Signal ranges are in order and inside the plot lines; columns match lines.
                let mut end = 0;
                for (_, lines) in &drawing.signals {
                    prop_assert!(lines.start >= end && lines.end <= drawing.plots.len());
                    end = lines.end;
                }
                for line in drawing.plots.iter().filter(|_| !drawing.columns.is_empty()) {
                    let plain = strip_ansi(line);
                    prop_assert!(plain.chars().count() <= drawing.plot_x + drawing.columns.len(), "{:?}", plain);
                }
            }
            for drawing in [super::recording(&a, &view, &o), super::diff(&a, &b, &d, &view, &o)] {
                let text = drawing.to_string();
                let title = drawing.title.as_ref().map_or(0, |_| 1);
                for line in text.lines().skip(title) {
                    prop_assert!(!line.ends_with(' '), "{:?}", line);
                    let plain = strip_ansi(line);
                    let is_detail = plain.contains(": ") || plain.starts_with("showing");
                    if !is_detail {
                        prop_assert!(
                            plain.chars().count() <= width,
                            "{} > {}: {:?}", plain.chars().count(), width, plain
                        );
                    }
                }
            }
        }
    }
}
