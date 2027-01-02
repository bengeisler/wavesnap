//! Terminal drawing of a [`Picture`]: one braille plot per side, the time axis at the bottom.
//! See the [render docs](super).
//!
//! A line is `<label> [<tag>] <gutter><cells>`:
//! - **label:** the signal path (first line of a track only), at most [`MAX_LABEL`] wide.
//! - **tag:** `accepted` / `new` / `added` / `removed` in diffs; absent in plain views.
//! - **gutter:** y-axis labels (`320 ┤`, `Run ┤`), the corner of the time axis, else blank.
//! - **cells:** one char and color per column.

mod arrows;
mod lanes;
mod markers;
mod path;
mod states;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::ops::Range;

use arrows::Arrows;
use markers::Rows;
use states::Band;

use super::arrows::no_room;
use super::bits::Bits;
use super::difference::Differences;
use super::layout::{Axis, Column, Piece};
use super::log::{Entry, Listed, listed};
use super::markers::{Marker, Tone};
use super::names::Columns;
use super::plot::{
    Kin, Numbers, Picture, Role, Side, TimeLabels, Track, YAxis, column_in, column_of, nice_step,
    start_of, starts_sample, ticks_of, truncate,
};
use super::sides::Sides;
use super::states::Level;
use super::summary::Visible;
use super::svg::{CHAR, Label, MOST_COLUMNS, time_labels};
use super::traffic::Lane;
use super::{Drawing, TermOptions};
use crate::diff::Diff;
use crate::recording::Recording;
use crate::recording::over::align;
use crate::time::Tick;
use crate::value::Value;
use crate::view::View;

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
/// There are at most this many close-ups.
const MAX_CLOSE_UPS: usize = 4;
/// Most rows of an int or real plot, whatever [`TermOptions::plot_rows`] says.
const MAX_PLOT_ROWS: usize = 256;

/// The characters to draw with.
struct Glyphs {
    ellipsis: char,
    gap: char,
    /// The axis where many gaps are next to each other.
    folded: char,
    differs: char,
    axis: char,
    axis_mark: char,
    axis_corner: char,
    y_mark: char,
    y_line: char,
    /// `None`: braille plots; `Some(c)`: one `c` per cell with any dot.
    plot_dot: Option<char>,
    /// Ruler: start, line, end, and both ends in one column.
    ruler: [char; 4],
    /// Where a ruler is open, on the left and on the right.
    arrows: [char; 2],
    /// For rulers that are too close to each other.
    bar: char,
    /// On a curve, where a ruler starts or ends, and from there to the ruler.
    dot: char,
    line: char,
    /// Single points: a cross, a circle and a dot.
    symbols: [char; 3],
    /// The border of a box with a state, and what it is filled with.
    state: [char; 2],
    /// States as heights, from the lowest to the highest one, and where there is none.
    heights: [char; 8],
    no_value: char,
    /// Arrows up, down and the line between.
    events: [char; 3],
    /// For those that take time: along the time, where they turn if they come from above or from below, and the end of one that
    /// never arrives.
    corners: [char; 4],
}

const UNICODE: Glyphs = Glyphs {
    ellipsis: '…',
    gap: '⋯',
    folded: '╌',
    differs: '━',
    axis: '─',
    axis_mark: '┬',
    axis_corner: '└',
    y_mark: '┤',
    y_line: '│',
    plot_dot: None,
    ruler: ['├', '─', '┤', '│'],
    arrows: ['←', '→'],
    bar: '▄',
    dot: '●',
    line: '┊',
    symbols: ['×', '○', '•'],
    state: ['│', '░'],
    heights: ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'],
    no_value: '·',
    events: ['↑', '↓', '│'],
    corners: ['─', '└', '┌', '✕'],
};

const ASCII: Glyphs = Glyphs {
    ellipsis: '~',
    gap: ':',
    folded: ':',
    differs: '=',
    axis: '-',
    axis_mark: '+',
    axis_corner: '+',
    y_mark: '+',
    y_line: '|',
    plot_dot: Some('*'),
    ruler: ['|', '-', '|', '|'],
    arrows: ['<', '>'],
    bar: '#',
    dot: 'o',
    line: ':',
    symbols: ['x', 'o', '.'],
    state: ['|', '.'],
    heights: ['_', '_', '-', '-', '=', '=', '#', '#'],
    no_value: '.',
    events: ['^', 'v', '|'],
    corners: ['-', '+', '+', 'x'],
};

/// Color of a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paint {
    Plain,
    /// Axes, references, the difference bar, and accepted values that are the same.
    Dim,
    /// Accepted values where they differ. Recordings with names have other colors.
    Red,
    /// New values where they differ.
    Green,
    /// Markers and rulers.
    Marker,
    /// Text, whose spaces aren't free.
    Text,
}

impl Paint {
    fn code(self, sides: &Sides) -> Option<&'static str> {
        let [old, new] = sides.colors();
        match self {
            Paint::Plain | Paint::Text => None,
            Paint::Dim => Some("2"),
            Paint::Red => Some(old),
            Paint::Green => Some(new),
            Paint::Marker => Some("33"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Cell {
    ch: char,
    paint: Paint,
}

impl Cell {
    fn is_free(self) -> bool {
        self.ch == ' ' && matches!(self.paint, Paint::Plain | Paint::Dim)
    }
}

const BLANK: Cell = Cell {
    ch: ' ',
    paint: Paint::Plain,
};

/// Which recording a plot is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    None,
    Old,
    New,
    /// The signal is only there.
    OnlyOld,
    OnlyNew,
}

impl Tag {
    fn text(self, sides: &Sides) -> String {
        match self {
            Tag::None => String::new(),
            Tag::Old => sides.name(true).to_owned(),
            Tag::New => sides.name(false).to_owned(),
            Tag::OnlyOld | Tag::OnlyNew if sides.are_named() => {
                sides.name(self == Tag::OnlyOld).to_owned()
            }
            Tag::OnlyOld => sides.alone(true),
            Tag::OnlyNew => sides.alone(false),
        }
    }
}

/// One output line before the label, tag and gutter columns are padded.
struct Line {
    label: String,
    tag: Tag,
    gutter: String,
    cells: Vec<Cell>,
}

impl Line {
    fn new(label: String, tag: Tag, gutter: String, cells: Vec<Cell>) -> Self {
        Self {
            label,
            tag,
            gutter,
            cells,
        }
    }

    fn empty() -> Self {
        Self::new(String::new(), Tag::None, String::new(), Vec::new())
    }
}

/// Everything plots need to draw.
#[allow(clippy::struct_excessive_bools, reason = "independent options")]
struct Frame<'a> {
    /// As many as there are cells, or more.
    columns: Vec<Column>,
    /// How many characters a plot is wide.
    cells: usize,
    glyphs: &'a Glyphs,
    color: bool,
    ascii: bool,
    overlay: bool,
    /// Whether there is room for the names of references on the right of the plots.
    has_names: bool,
    sides: Sides,
}

impl<'a> Frame<'a> {
    fn new(axis: &Axis, width: usize, glyphs: &'a Glyphs, opts: &TermOptions) -> Self {
        let columns = axis.columns();
        Frame {
            cells: columns.len().min(width),
            columns,
            glyphs,
            color: opts.color,
            ascii: opts.ascii,
            overlay: opts.overlay,
            has_names: false,
            sides: opts.sides.clone(),
        }
    }

    /// For a plot that has no time axis.
    fn without_time(cells: usize, glyphs: &'a Glyphs, opts: &TermOptions) -> Self {
        Frame {
            columns: Vec::new(),
            cells,
            glyphs,
            color: opts.color,
            ascii: opts.ascii,
            overlay: opts.overlay,
            has_names: false,
            sides: opts.sides.clone(),
        }
    }

    /// Whether cells have several columns.
    fn is_overview(&self) -> bool {
        self.columns.len() > self.cells
    }

    fn cell_of(&self, column: usize) -> usize {
        column * self.cells / self.columns.len()
    }

    fn cell_at(&self, tick: Tick) -> Option<usize> {
        column_of(&self.columns, tick).map(|column| self.cell_of(column))
    }

    fn columns_in(&self, cell: usize) -> &[Column] {
        let from = |cell: usize| (cell * self.columns.len()).div_ceil(self.cells);
        &self.columns[from(cell)..from(cell + 1)]
    }

    /// The first and the last column of braille dots of a column.
    fn dots_of(&self, column: usize) -> (usize, usize) {
        let from = |column: usize| column * 2 * self.cells / self.columns.len();
        (
            from(column),
            from(column + 1).saturating_sub(1).max(from(column)),
        )
    }

    /// The ticks of each cell.
    fn ticks(&self) -> Vec<Range<Tick>> {
        let ends = |columns: &[Column]| {
            let last = columns.last().map(|c| ticks_of(c).end);
            Some(start_of(columns.first()?)..last?)
        };
        (0..self.cells)
            .filter_map(|cell| ends(self.columns_in(cell)))
            .collect()
    }
}

/// The tag and color of a one-sided track.
fn role_style(role: Role) -> (Tag, Paint) {
    match role {
        Role::Only | Role::Same => (Tag::None, Paint::Plain),
        Role::Removed => (Tag::OnlyOld, Paint::Red),
        Role::Added => (Tag::OnlyNew, Paint::Green),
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
    /// The same for a plot of only the accepted and of only the new recording, if their references differ: without
    /// the values that only references of the other one have.
    own_labels: Option<[Vec<Option<String>>; 2]>,
    /// What is lower is drawn here: a curve that goes up and down all the time would be an area.
    least: Option<f64>,
    /// Whether there are strips with states instead of curves.
    has_strips: bool,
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
            labels: Vec::new(),
            own_labels: None,
            least: None,
            has_strips: false,
        };
        axis.labels = axis.place_labels(ellipsis, |_| true);
        axis
    }

    /// Those at positions that `fits`, one per row.
    fn place_labels(&self, ellipsis: char, fits: impl Fn(f64) -> bool) -> Vec<Option<String>> {
        let mut labels = vec![None; self.rows];
        for (position, text) in self.y.ticks_by_priority() {
            let row = self.dot_row(position) / 4;
            if labels[row].is_none() && fits(position) {
                labels[row] = Some(truncate(&text, self.y.label_width(), ellipsis));
            }
        }
        labels
    }

    /// For each recording, if the references of the track differ.
    fn add_own_labels(&mut self, track: &Track, ellipsis: char) {
        if track.references.iter().all(Track::is_same) {
            return;
        }
        let y = &self.y;
        let positions = |is_old: bool| -> Vec<f64> {
            let references = track.references.iter().filter_map(|r| r.side(is_old));
            let own = track
                .changed
                .map(|(old, new, _)| if is_old { old } else { new });
            (references.chain(own))
                .flat_map(|side| {
                    let values = side.w.trace(side.id).changes().iter();
                    values.filter_map(move |(_, value)| y.position(side.decl(), value))
                })
                .collect()
        };
        let [old, new] = [true, false].map(positions);
        let has = |positions: &[f64], at: f64| positions.iter().any(|p| (p - at).abs() < 1e-9);
        let labels = [(&old, &new), (&new, &old)]
            .map(|(own, other)| self.place_labels(ellipsis, |at| has(own, at) || !has(other, at)));
        self.own_labels = Some(labels);
    }

    /// The axes of a track, `with_strips` if it has states.
    fn of(track: &Track, plot_rows: usize, ellipsis: char, with_strips: bool) -> Vec<Self> {
        if with_strips {
            let changed = track.changed.iter().flat_map(|(old, new, _)| {
                let is_one = old.category() == new.category();
                [Some(old), (!is_one).then_some(new)]
            });
            let sides = (track.sides.iter().map(|(side, _)| side)).chain(changed.flatten());
            return (track.state_axes(false).into_iter().zip(sides))
                .map(|(y, side)| {
                    if !side.category().has_states() {
                        return Self::new(y, plot_rows, ellipsis);
                    }
                    Self {
                        y,
                        rows: 1,
                        row_per_level: true,
                        labels: vec![None],
                        own_labels: None,
                        least: None,
                        has_strips: true,
                    }
                })
                .collect();
        }
        let is_time = track.usual.is_some();
        let sides = track.all_sides();
        let axis = |y: YAxis| {
            let mut axis = Self::new(y, plot_rows, ellipsis);
            axis.add_own_labels(track, ellipsis);
            if let (Some((usual, label)), Some(side)) = (&track.usual, sides.first()) {
                axis.least = axis.y.position(side.decl(), usual);
                if track.is_low {
                    (axis.rows, axis.row_per_level) = (1, true);
                    axis.labels = vec![Some(label.clone())];
                }
            }
            axis
        };
        track.axes(is_time).into_iter().map(axis).collect()
    }

    /// Where a value of `side` is, or none if it is undefined.
    fn dot_row_of(&self, side: Side, value: &Value) -> Option<usize> {
        let position = self.y.position(side.decl(), value)?;
        Some(self.dot_row(self.least.map_or(position, |least| position.max(least))))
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
    let bits = Bits::of(None, w, view);
    let picture = Picture::of_recording(w, view).with_bits(&bits, true);
    if picture.has_only_paths() {
        return empty(&picture, opts);
    }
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
    let (old, new) = align(old, new);
    let differences = Differences::of(&old, &new, view);
    let bits = Bits::of(Some((&old, diff)), &new, view);
    let picture = Picture::of_diff(&old, &new, diff, view, opts.context)
        .with_differences(&differences, diff)
        .with_bits(&bits, opts.context);
    if picture.tracks.is_empty() {
        return empty(&picture, opts);
    }
    draw(&picture, opts)
}

/// A drawing with only the picture's details.
fn empty(picture: &Picture, opts: &TermOptions) -> Drawing {
    let visible = Visible {
        signals: told(picture, opts),
        ..Visible::default()
    };
    Drawing {
        title: picture.title.clone(),
        legend: legend(picture, Vec::new(), opts),
        paths: paths(picture, opts),
        lanes: Vec::new(),
        plots: Vec::new(),
        signals: Vec::new(),
        axis: Vec::new(),
        close_ups: Vec::new(),
        notes: (log_notes(picture, opts, false).into_iter())
            .chain(picture.notes(&visible, true))
            .collect(),
        plot_x: 0,
        columns: Vec::new(),
        full: picture.full.clone(),
        shown: picture.full.start..picture.full.start,
    }
}

/// Which color is which, what `signs` mean, and the abbreviations.
fn legend(picture: &Picture, signs: Vec<String>, opts: &TermOptions) -> Vec<String> {
    let has_curves = !picture.tracks.is_empty() || !picture.paths.is_empty();
    // With colors, both are in the same plot.
    let is_one = opts.color && opts.overlay && has_curves;
    let key = opts.sides.key(true).filter(|_| is_one);
    (key.into_iter())
        .chain(signs)
        .chain(Columns::new(&picture.short, opts.width).text())
        .collect()
}

/// What heights and short arrows mean: a line for each list of states, with the names of its signals if there are several.
fn signs(
    picture: &Picture,
    y_axes: &[Vec<TermAxis>],
    frame: &Frame,
    arrows: &Arrows,
) -> Vec<String> {
    type List<'a> = (&'a [Box<str>], Vec<&'a str>, Vec<Level>, bool);
    let mut lists: Vec<List> = Vec::new();
    for (track, axes) in picture.tracks.iter().zip(y_axes) {
        let bands = bands(frame, track, axes);
        let states = || bands.iter().flatten().flat_map(Band::states);
        let levels: Vec<Level> = states().filter_map(|state| state.level).collect();
        if levels.is_empty() {
            continue;
        }
        let i =
            (lists.iter().position(|(names, ..)| *names == track.levels)).unwrap_or_else(|| {
                lists.push((&track.levels, Vec::new(), Vec::new(), false));
                lists.len() - 1
            });
        lists[i].1.push(&track.label);
        lists[i].2.extend(levels);
        lists[i].3 |= bands.iter().flatten().any(|band| band.has_gaps(frame));
    }
    let has_names = lists.len() > 1;
    let mut lines: Vec<String> = (lists.into_iter())
        .map(|(names, signals, mut levels, has_gaps)| {
            levels.sort_by_key(|level| std::cmp::Reverse(level.index));
            levels.dedup();
            let heading = has_names.then(|| format!("{}:", signals.join(", ")));
            let entries = levels.into_iter().map(|level| {
                let sign = states::height(level, frame.glyphs);
                format!("{sign} {}", names[level.index])
            });
            let none = has_gaps.then(|| format!("{} no value", frame.glyphs.no_value));
            let entries = heading.into_iter().chain(entries).chain(none);
            entries.collect::<Vec<_>>().join("  ")
        })
        .collect();
    if let Some(name) = arrows.common_name(picture) {
        let entry = format!("{} {name}", frame.glyphs.events[0]);
        match &mut lines[..] {
            [line] => {
                line.push_str("  ");
                line.push_str(&entry);
            }
            _ => lines.push(entry),
        }
    }
    lines
}

/// Each path with an empty line between two of them.
fn paths(picture: &Picture, opts: &TermOptions) -> Vec<String> {
    let has_rows = !picture.has_only_paths();
    let all = picture.paths.iter().enumerate();
    let lines = all.flat_map(|(i, one)| {
        let gap = (i > 0).then(String::new);
        let marks = one.marks(&picture.markers);
        gap.into_iter()
            .chain(path::lines(one, &marks, has_rows, opts))
    });
    lines.collect()
}

/// The signals whose differences one sees on a path.
fn told<'a>(picture: &'a Picture, opts: &TermOptions) -> HashSet<&'a str> {
    let least = picture.paths.iter().map(|one| path::least(one, opts));
    picture.told(least.fold(0.0, f64::max)).collect()
}

/// Width of the label column: track labels, and the time axis caption.
fn label_width(picture: &Picture) -> usize {
    let tracks = picture.tracks.iter().flat_map(Track::label_lines);
    let lanes = picture.extras.iter().flat_map(|extras| &extras.lanes);
    let log = (!picture.log.is_empty()).then_some(LOG.len());
    let names = picture
        .markers
        .iter()
        .filter(|marker| marker.has_short_name());
    tracks
        .chain(lanes.flat_map(|lane| [lane.label.clone(), lane.sub.clone()]))
        .chain(names.map(|marker| marker.label.clone()))
        .map(|l| l.chars().count())
        .chain(log)
        .chain([picture.time_labels().caption().chars().count()])
        .max()
        .unwrap_or(0)
        .min(MAX_LABEL)
}

/// Lays out the time axis and draws all tracks and the time axis.
pub(super) fn draw(picture: &Picture, opts: &TermOptions) -> Drawing {
    let glyphs = if opts.ascii { &ASCII } else { &UNICODE };
    let Layout {
        y_axes,
        label_width,
        tag_width,
        gutter_width,
        plot_x,
        wave_width,
        has_names,
    } = Layout::new(picture, opts, glyphs);
    let axis = axis_of(picture, opts, wave_width);
    let frame_of = |axis: &Axis| Frame {
        has_names,
        ..Frame::new(axis, wave_width, glyphs, opts)
    };
    let frame = frame_of(&axis);
    let format = |line: &Line| format_line(line, label_width, tag_width, gutter_width, &frame);

    let close_ups = close_ups(picture, &frame, &axis, opts);
    let arrows = Arrows::new(picture, &frame);
    let (mut rows, signals) = all_tracks(picture, &y_axes, &frame, &close_ups, &arrows);
    let mut signals_seen = visible(picture, &y_axes, &frame, &axis.shown(), &close_ups);
    signals_seen.extend(told(picture, opts));
    let visible = Visible {
        signals: signals_seen,
        messages: super::arrows::seen(&arrows.placed, &picture.arrows),
        ..Visible::default()
    };
    let mut above = Vec::new();
    for marker in picture.markers.iter().filter(|m| m.track.is_none()) {
        for (i, run) in marker.runs.iter().enumerate() {
            let (lines, ends) = markers::rows(&frame, marker, run, i == 0);
            above.extend(lines);
            rows.connect_above(&frame, marker, run, &ends);
        }
    }
    rows.add_log(&frame, &picture.placed_log());
    above.extend(
        picture
            .extras
            .iter()
            .find_map(|extras| lanes::letters(&frame, extras)),
    );
    above.extend(log_lines(&frame, &picture.placed_log()));
    let mut close_up_lines = Vec::new();
    for close_up in &close_ups {
        let axis = close_up.axis(picture, wave_width);
        let frame = frame_of(&axis);
        let lines = close_up.lines(picture, &frame, &y_axes[close_up.track]);
        let axis = time_axis(&frame, &axis, &picture.time_labels());
        close_up_lines.extend(lines.iter().chain(&axis).map(format));
    }
    if let Some(extras) = &picture.extras {
        close_up_lines.extend(lanes::parts(extras, opts));
    }
    let axis_lines = time_axis(&frame, &axis, &picture.time_labels())
        .iter()
        .map(format)
        .collect();
    let notes = window_note(&axis, &picture.spans, &picture.time_labels())
        .into_iter()
        .chain(log_notes(picture, opts, true))
        .chain(no_room(arrows.hidden))
        .chain(picture.notes(&visible, true))
        .collect();
    Drawing {
        title: picture.title.clone(),
        legend: legend(picture, signs(picture, &y_axes, &frame, &arrows), opts),
        paths: {
            let mut paths = paths(picture, opts);
            // Before the curves.
            paths.extend((!paths.is_empty()).then(String::new));
            paths
        },
        lanes: above.iter().map(format).collect(),
        plots: rows.lines.iter().map(format).collect(),
        signals,
        axis: axis_lines,
        close_ups: close_up_lines,
        notes,
        plot_x,
        columns: frame.ticks(),
        full: axis.full.clone(),
        shown: axis.shown(),
    }
}

/// The y-axes, and how wide the columns of a drawing are.
struct Layout {
    y_axes: Vec<Vec<TermAxis>>,
    label_width: usize,
    tag_width: usize,
    gutter_width: usize,
    /// Where the plots start, and how wide they are.
    plot_x: usize,
    wave_width: usize,
    /// Whether the names of references are on the right of them.
    has_names: bool,
}

impl Layout {
    /// With strips for all signals whose states have enough room. If only the names at the right end don't fit,
    /// the plots are narrower.
    fn new(picture: &Picture, opts: &TermOptions, glyphs: &Glyphs) -> Self {
        const ATTEMPTS: usize = 3;
        let mut with_strips: Vec<bool> = (picture.tracks.iter())
            .map(|track| track.has_states() && track.usual.is_none())
            .collect();
        let names = names_width(picture);
        let has_names = names > 0 && names <= opts.width / 4;
        let least = if has_names { names } else { 0 };
        let (mut free, mut attempts) = (least, 0);
        loop {
            let layout = Self {
                has_names,
                ..Self::with(picture, opts, glyphs, &with_strips, free)
            };
            let axis = axis_of(picture, opts, layout.wave_width);
            let frame = Frame::new(&axis, layout.wave_width, glyphs, opts);
            let is_last = attempts == ATTEMPTS || layout.wave_width == MIN_WAVE;
            let close_ups = close_ups(picture, &frame, &axis, opts);
            let mut missing = 0;
            let mut has_all = true;
            for (i, track) in picture.tracks.iter().enumerate() {
                if !with_strips[i] {
                    continue;
                }
                let bands =
                    |frame: &Frame| bands(frame, track, &layout.y_axes[i]).into_iter().flatten();
                let too_long = |bands: Band, frame: &Frame| {
                    let missing = bands.missing(frame.cells + free);
                    bands.is_clear().then_some(missing)
                };
                let mut in_plot = bands(&frame).map(|band| too_long(band, &frame));
                let most = in_plot.try_fold(0, |a, b| Some(a.max(b?)));
                let is_close_clear = close_ups.iter().filter(|c| c.track == i).all(|close_up| {
                    let axis = close_up.axis(picture, layout.wave_width);
                    let frame = Frame::new(&axis, layout.wave_width, glyphs, opts);
                    bands(&frame).all(|band| too_long(band, &frame) == Some(0))
                });
                match most {
                    Some(most) if is_close_clear && (most == 0 || !is_last) => {
                        missing = missing.max(most);
                    }
                    _ => {
                        with_strips[i] = false;
                        has_all = false;
                    }
                }
            }
            if !has_all {
                (free, attempts) = (least, 0);
            } else if missing > 0 {
                free += missing;
                attempts += 1;
            } else {
                return layout;
            }
        }
    }

    /// `free`: how many cells are left on the right.
    fn with(
        picture: &Picture,
        opts: &TermOptions,
        glyphs: &Glyphs,
        with_strips: &[bool],
        free: usize,
    ) -> Self {
        let plot_rows = opts.plot_rows.clamp(1, MAX_PLOT_ROWS);
        let tracks = &picture.tracks;
        let y_axes: Vec<Vec<TermAxis>> = (tracks.iter().zip(with_strips))
            .map(|(track, strips)| TermAxis::of(track, plot_rows, glyphs.ellipsis, *strips))
            .collect();
        let label_width = label_width(picture);
        // A marker can differ even if no signal has both recordings.
        let runs = picture.markers.iter().flat_map(|marker| &marker.runs);
        let of_markers = runs.filter(|run| run.tone != Tone::Same);
        let tag_width = tracks
            .iter()
            .flat_map(|t| t.sides.iter().map(|(_, role)| role_style(*role).0))
            .map(|tag| tag.text(&opts.sides).chars().count())
            .chain(
                tracks
                    .iter()
                    .filter(|t| t.changed.is_some())
                    .map(|_| opts.sides.widest()),
            )
            .chain(of_markers.map(|_| opts.sides.widest()))
            .max()
            .unwrap_or(0);
        let gutter_width = y_axes
            .iter()
            .flatten()
            .flat_map(|a| a.own_labels.iter().flatten().chain([&a.labels]))
            .flat_map(|labels| labels.iter().flatten())
            .map(|l| l.chars().count() + 2)
            .max()
            .unwrap_or(1);
        let plot_x = label_width + 1 + if tag_width > 0 { tag_width + 1 } else { 0 } + gutter_width;
        Self {
            y_axes,
            label_width,
            tag_width,
            gutter_width,
            plot_x,
            wave_width: opts.width.saturating_sub(plot_x + free).max(MIN_WAVE),
            has_names: false,
        }
    }
}

/// How wide the names of references are, with the space before them.
fn names_width(picture: &Picture) -> usize {
    let names = (picture.tracks.iter()).flat_map(|track| {
        let references = track.references.iter().map(|r| r.name_for(track));
        references.chain(track.own_name())
    });
    names
        .map(|name| name.chars().count() + 1)
        .max()
        .unwrap_or(0)
}

/// The strips of a track, for each of its axes that has them.
fn bands(frame: &Frame, track: &Track, y_axes: &[TermAxis]) -> Vec<Option<Band>> {
    if !y_axes.iter().any(|axis| axis.has_strips) {
        return y_axes.iter().map(|_| None).collect();
    }
    let band = |axis: &TermAxis, sides: &[(Side, Paint)], apart: &dyn Fn(&Column) -> bool| {
        (axis.has_strips).then(|| Band::new(frame, &axis.y, &track.levels, sides, apart))
    };
    let mut out = Vec::new();
    for ((side, role), axis) in track.sides.iter().zip(y_axes) {
        let is_alone = matches!(role, Role::Removed | Role::Added);
        out.push(band(axis, &[(*side, role_style(*role).1)], &|_| is_alone));
    }
    if let Some((old, new, spans)) = track.changed {
        let common = old.w.end().min(new.w.end());
        let apart = |column: &Column| column_in(column, spans) || start_of(column) >= common;
        let [old, new] = [(old, Paint::Red), (new, Paint::Green)];
        match &y_axes[out.len()..] {
            [both] => out.push(band(both, &[old, new], &apart)),
            axes => out.extend(
                axes.iter()
                    .zip([old, new])
                    .map(|(axis, side)| band(axis, &[side], &apart)),
            ),
        }
    }
    out
}

fn axis_of(picture: &Picture, opts: &TermOptions, width: usize) -> Axis {
    let full = picture.full.clone();
    match &opts.range {
        Some(range) => Axis::range(full, range.clone(), width, MOST_COLUMNS),
        None if picture.is_dense() => Axis::range(full.clone(), full, width, usize::MAX),
        None => Axis::overview(full, &picture.events(), picture.focus, width, MOST_COLUMNS),
    }
}

/// The tracks one below the other, with the lines of each signal.
fn all_tracks<'a>(
    picture: &Picture<'a>,
    y_axes: &'a [Vec<TermAxis>],
    frame: &Frame,
    close_ups: &[CloseUp],
    arrows: &Arrows,
) -> (Rows<'a>, Vec<(String, Range<usize>)>) {
    let tracks = &picture.tracks;
    // Blank lines separate tracks, except between small ones in a plain frame.
    let separate_all = tracks
        .iter()
        .any(|t| t.changed.is_some() || t.sides.iter().any(|(_, r)| *r != Role::Only));
    let mut rows = Rows::default();
    let mut signals = Vec::new();
    let mut previous_tall = false;
    for (i, (track, track_axes)) in tracks.iter().zip(y_axes).enumerate() {
        if let Some(extras) = picture.extras.as_ref().filter(|extras| extras.after == i) {
            add_lanes(&mut rows, frame, &extras.lanes);
        }
        let letter = (close_ups.iter())
            .find(|c| c.track == i)
            .and_then(|c| c.letter_line(frame));
        let markers: Vec<&Marker> = picture
            .markers
            .iter()
            .filter(|m| m.is_below(track))
            .collect();
        let mut of_track = Rows::default();
        let first = track_lines(&mut of_track, frame, track, track_axes, &markers);
        for (line, label) in of_track.lines[first..].iter_mut().zip(track.label_lines()) {
            line.label = label;
        }
        let tall = of_track.lines.len() > 2;
        let is_apart = separate_all || tall || previous_tall;
        match arrows.line(frame, i) {
            Some(line) => rows.lines.push(line),
            None if i > 0 && is_apart && track.usual.is_none() => rows.lines.push(Line::empty()),
            None => {}
        }
        previous_tall = tall;
        let start = rows.lines.len();
        rows.lines.extend(letter);
        let first = rows.lines.len();
        arrows.go_through(frame, i, &mut of_track.lines);
        rows.lines.append(&mut of_track.lines);
        rows.plots
            .extend(of_track.plots.into_iter().map(|mut plot| {
                plot.row += first;
                plot
            }));
        let name = if picture.is_dense() {
            track.label_lines().join(" ")
        } else {
            track.path.clone()
        };
        signals.push((name, start..rows.lines.len()));
    }
    if let Some(extras) = picture
        .extras
        .as_ref()
        .filter(|extras| extras.after == tracks.len())
    {
        add_lanes(&mut rows, frame, &extras.lanes);
    }
    rows.lines.extend(arrows.line(frame, tracks.len()));
    (rows, signals)
}

/// Below the time between messages.
fn add_lanes(rows: &mut Rows, frame: &Frame, lanes: &[Lane]) {
    for lane in lanes {
        rows.lines.push(Line::empty());
        rows.lines.extend(lanes::lines(frame, lane));
    }
}

/// A place where a signal differs, but that is too narrow in the plots.
struct CloseUp {
    /// Index of the track.
    track: usize,
    letter: char,
    span: Range<Tick>,
}

/// Whether a stretch isn't shown, or starts and ends in the same cell.
fn is_narrow(frame: &Frame, shown: &Range<Tick>, span: &Range<Tick>) -> bool {
    let is_outside = span.start < shown.start || span.end > shown.end;
    is_outside || frame.is_overview() && frame.cell_at(span.start) == frame.cell_at(span.end)
}

/// The signals that need no line below the plots, as one can see all of their differences: in the plots, or if there is only one,
/// in a close-up.
fn visible<'a>(
    picture: &'a Picture,
    y_axes: &[Vec<TermAxis>],
    frame: &Frame,
    shown: &Range<Tick>,
    close_ups: &[CloseUp],
) -> HashSet<&'a str> {
    let mut signals = HashSet::new();
    for (i, (track, axes)) in picture.tracks.iter().zip(y_axes).enumerate() {
        let is_close_up = |fails: &[Range<Tick>]| {
            let own = close_ups.iter().find(|close_up| close_up.track == i);
            own.is_some_and(|close_up| fails.len() == 1 && fails[0] == close_up.span)
        };
        for signal in track.signals() {
            let Some((old, new, fails)) = signal.changed.filter(|(.., fails)| !fails.is_empty())
            else {
                continue;
            };
            let is_wide = is_close_up(fails) || !fails.iter().any(|s| is_narrow(frame, shown, s));
            if is_wide
                && axes
                    .last()
                    .is_some_and(|axis| are_far_apart(frame, axis, old, new, fails))
            {
                signals.insert(signal.path.as_str());
            }
        }
    }
    signals
}

/// Whether two curves are at least two dots apart somewhere in each place where they differ, or only one of them is there.
fn are_far_apart(
    frame: &Frame,
    axis: &TermAxis,
    old: Side,
    new: Side,
    fails: &[Range<Tick>],
) -> bool {
    if old.category() != new.category() || old.category().has_states() {
        return true;
    }
    let row = |side: Side, column: &Column| axis.dot_row_of(side, side.value(column)?);
    let is_far = |column: &Column| match (row(old, column), row(new, column)) {
        (Some(a), Some(b)) => a.abs_diff(b) >= 2,
        (a, b) => a.is_some() != b.is_some(),
    };
    let differs = |column: &Column| column_in(column, fails);
    let places = frame.columns.chunk_by(|a, b| differs(a) == differs(b));
    places
        .filter(|place| differs(&place[0]))
        .all(|place| place.iter().any(is_far))
}

/// The first such place of each signal, in the order of time.
fn close_ups(picture: &Picture, frame: &Frame, axis: &Axis, opts: &TermOptions) -> Vec<CloseUp> {
    if !opts.close_ups || opts.range.is_some() || picture.is_dense() {
        return Vec::new();
    }
    let shown = axis.shown();
    let is_hidden = |span: &&Range<Tick>| is_narrow(frame, &shown, span);
    let mut hidden: Vec<(usize, Range<Tick>)> = (picture.tracks.iter().enumerate())
        .filter_map(|(i, track)| Some((i, track.fails().iter().find(is_hidden)?.clone())))
        .collect();
    hidden.sort_by_key(|(_, span)| span.start);
    (hidden.into_iter().zip('A'..).take(MAX_CLOSE_UPS))
        .map(|((track, span), letter)| CloseUp {
            track,
            letter,
            span,
        })
        .collect()
}

impl CloseUp {
    /// The place with some time before and after it.
    fn around(&self) -> Range<Tick> {
        let Range { start, end } = self.span;
        let more = ((end.0 - start.0) / 2).max(4);
        Tick(start.0.saturating_sub(more))..Tick(end.0.saturating_add(more))
    }

    fn axis(&self, picture: &Picture, width: usize) -> Axis {
        Axis::range(picture.full.clone(), self.around(), width, MOST_COLUMNS)
    }

    /// The letter where the place is, if it is shown.
    fn letter_line(&self, frame: &Frame) -> Option<Line> {
        let mut line = Line::empty();
        line.cells = vec![BLANK; frame.cells];
        line.cells[frame.cell_at(self.span.start)?] = Cell {
            ch: self.letter,
            paint: Paint::Text,
        };
        Some(line)
    }

    /// The letter, then the signal with those of its markers that start or end here.
    fn lines(&self, picture: &Picture, frame: &Frame, axes: &[TermAxis]) -> Vec<Line> {
        let track = &picture.tracks[self.track];
        let ticks = self.around();
        let markers: Vec<&Marker> = (picture.markers.iter())
            .filter(|marker| marker.is_below(track))
            .filter(|marker| marker.ticks().any(|tick| ticks.contains(&tick)))
            .collect();
        let mut letter = Line::empty();
        letter.label = self.letter.to_string();
        let mut rows = Rows::default();
        track_lines(&mut rows, frame, track, axes, &markers);
        [Line::empty(), letter]
            .into_iter()
            .chain(rows.lines)
            .collect()
    }
}

/// The numbers of log entries, where they were logged.
fn log_lines(frame: &Frame, log: &[Entry]) -> Vec<Line> {
    let count = frame.cells;
    let digits = |i: usize| (i + 1).to_string().len();
    #[allow(clippy::cast_precision_loss, reason = "a few hundred columns")]
    let numbers = Numbers::new(
        log,
        |tick| frame.cell_at(tick).map(|i| i as f64),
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
            Line::new(label.to_owned(), Tag::None, String::new(), cells)
        })
        .collect()
}

/// What the numbers mean. Without plots, there are none.
fn log_notes(picture: &Picture, opts: &TermOptions, with_numbers: bool) -> Vec<String> {
    let labels = picture.log_labels();
    let width = picture.log.len().to_string().len();
    let gap = if opts.ascii { ":" } else { "⋯" };
    (listed(&picture.log, &labels, &picture.sides, opts.context).into_iter())
        .map(|line| {
            let i = match line {
                Listed::Entry(i) => i,
                Listed::Others(what) => return format!("{gap:>width$}  {what}"),
            };
            let (text, number) = (picture.log[i].terminal(&labels, opts), i + 1);
            if with_numbers {
                format!("{number:>width$}  {text}")
            } else {
                format!("{LOG}  {text}")
            }
        })
        .collect()
}

/// The lines of one track; `y_axes` in the order of [`Track::axes`]. Returns the one with its label.
fn track_lines<'a>(
    out: &mut Rows<'a>,
    frame: &Frame,
    track: &Track<'a>,
    y_axes: &'a [TermAxis],
    markers: &[&Marker],
) -> usize {
    let mut label = Some(track.heading().to_owned());
    let mut take_label = || label.take().unwrap_or_default();
    let mut first = 0;
    let mut bands = bands(frame, track, y_axes).into_iter();
    let mut next_band = || bands.next().flatten();
    // Those below all plots.
    let mut tones = vec![Tone::Same, Tone::Gone, Tone::Fresh];
    let mut remaining = y_axes.iter();
    let mut next_axis = || remaining.next().expect("one axis per plot");

    for (side, role) in &track.sides {
        let axis = next_axis();
        let (tag, paint) = role_style(*role);
        if let Some(band) = next_band() {
            let side = (*side, *role == Role::Removed, tag);
            first = push_band(out, frame, &band, axis, track, &[side], &mut take_label);
        } else {
            let fails = track.difference.map_or(&[][..], |d| d.fails);
            let is_failing = |column: &Column| column_in(column, fails);
            let painted = painted(&is_failing, Paint::Green, paint);
            let side = (*side, *role == Role::Removed, tag);
            one_plot(out, frame, axis, track, side, &painted, &mut take_label);
            out.lines.extend(failing(frame, &is_failing));
        }
        push_legend(&mut out.lines, frame, axis);
    }
    if let Some((old, new, _)) = track.changed {
        let one_axis = old.category() == new.category();
        let fails = track.fails();
        let rest = track.rest.as_slice();
        let in_span = |column: &Column| column_in(column, &fails) || column_in(column, rest);
        let spans = &track.apart();
        // Also where only one of them goes on.
        let common = old.w.end().min(new.w.end());
        let apart = |column: &Column| column_in(column, spans) || start_of(column) >= common;
        let is_one = one_axis && track.agrees() && fails.is_empty();
        let old_axis = next_axis();
        let mut band = next_band();
        let last_axis = if let (Some(band), true) = (&band, one_axis) {
            let sides = [(old, true, Tag::Old), (new, false, Tag::New)];
            first = push_band(out, frame, band, old_axis, track, &sides, &mut take_label);
            old_axis
        } else if one_axis && frame.color && frame.overlay {
            out.add_plot(old_axis, old, track, true);
            out.add_plot(old_axis, new, track, false);
            let references = References::new(frame, old_axis, track, &[true, false]);
            let rows = overlay(frame, old_axis, old, new, &references, &apart);
            push_rows(&mut out.lines, &mut take_label, Tag::None, rows);
            references.push_names(out);
            old_axis
        } else if is_one {
            // What agrees needs only one plot.
            let side = (new, false, Tag::None);
            one_plot(
                out,
                frame,
                old_axis,
                track,
                side,
                &|_| Paint::Plain,
                &mut take_label,
            );
            old_axis
        } else {
            if let Some(band) = band.take() {
                let side = (old, true, Tag::Old);
                first = push_band(out, frame, &band, old_axis, track, &[side], &mut take_label);
            } else {
                let painted = painted(&apart, Paint::Red, Paint::Dim);
                let side = (old, true, Tag::Old);
                one_plot(out, frame, old_axis, track, side, &painted, &mut take_label);
            }
            let new_axis = if one_axis { old_axis } else { next_axis() };
            if !one_axis {
                push_legend(&mut out.lines, frame, old_axis);
            }
            out.add_markers(frame, markers, &[Tone::Gone], false);
            tones.retain(|tone| *tone != Tone::Gone);
            if let Some(band) = next_band() {
                let side = (new, false, Tag::New);
                push_band(out, frame, &band, new_axis, track, &[side], &mut take_label);
            } else {
                let painted = painted(&apart, Paint::Green, Paint::Plain);
                let side = (new, false, Tag::New);
                one_plot(out, frame, new_axis, track, side, &painted, &mut take_label);
            }
            new_axis
        };
        push_legend(&mut out.lines, frame, last_axis);
        out.lines.extend(failing(frame, &in_span));
    }
    let is_one_plot = track.changed.is_some() && tones.contains(&Tone::Gone);
    out.add_markers(frame, markers, &tones, is_one_plot);
    first
}

/// `own` in columns where `is_apart`, and otherwise `same`.
fn painted(
    is_apart: &dyn Fn(&Column) -> bool,
    own: Paint,
    same: Paint,
) -> impl Fn(&[Column]) -> Paint {
    move |columns| {
        if columns.iter().any(is_apart) {
            own
        } else {
            same
        }
    }
}

/// Appends the plot of one side, given with whether it is the accepted one, and its tag.
fn one_plot<'a>(
    out: &mut Rows<'a>,
    frame: &Frame,
    axis: &'a TermAxis,
    track: &Track<'a>,
    (side, is_old, tag): (Side<'a>, bool, Tag),
    paint: &dyn Fn(&[Column]) -> Paint,
    label: &mut impl FnMut() -> String,
) {
    out.add_plot(axis, side, track, is_old);
    let references = References::new(frame, axis, track, &[is_old]);
    let rows = plot(frame, axis, side, &references, paint);
    push_rows(&mut out.lines, label, tag, rows);
    references.push_names(out);
}

/// A line below the columns that fail, if there are any.
fn failing(frame: &Frame, fails: &dyn Fn(&Column) -> bool) -> Option<Line> {
    let bar = Cell {
        ch: frame.glyphs.differs,
        paint: Paint::Dim,
    };
    let is_failing = |cell| frame.columns_in(cell).iter().any(fails);
    let cells: Vec<Cell> = (0..frame.cells)
        .map(|cell| if is_failing(cell) { bar } else { BLANK })
        .collect();
    let is_empty = cells.iter().all(|cell| cell.ch == ' ');
    (!is_empty).then(|| Line {
        cells,
        ..Line::empty()
    })
}

/// Appends the strips of `sides`, each with whether it is the accepted one, and its tag. Returns the first strip.
fn push_band<'a>(
    out: &mut Rows<'a>,
    frame: &Frame,
    band: &Band,
    axis: &'a TermAxis,
    track: &Track<'a>,
    sides: &[(Side<'a>, bool, Tag)],
    label: &mut impl FnMut() -> String,
) -> usize {
    let start = out.lines.len();
    let (rows, strips) = band.rows(frame);
    let lines = rows.into_iter().map(|cells| Line {
        cells,
        ..Line::empty()
    });
    out.lines.extend(lines);
    for (&(side, is_old, tag), strip) in sides.iter().zip(&strips) {
        out.add_plot_at(start + strip, axis, side, track, is_old);
        out.lines[start + strip].tag = tag;
    }
    let first = start + strips.first().copied().unwrap_or(0);
    out.lines[first].label = label();
    first
}

/// Appends `(gutter, cells)` rows; the label goes on the first line of the track, the tag on
/// the first row of this plot.
fn push_rows(
    lines: &mut Vec<Line>,
    label: &mut impl FnMut() -> String,
    tag: Tag,
    rows: Vec<(String, Vec<Cell>)>,
) {
    for (i, (gutter, cells)) in rows.into_iter().enumerate() {
        let tag = if i == 0 { tag } else { Tag::None };
        lines.push(Line::new(label(), tag, gutter, cells));
    }
}

/// The text legend below a plot: one line per `#n` entry, cut to the plot width.
fn push_legend(lines: &mut Vec<Line>, frame: &Frame, axis: &TermAxis) {
    for entry in &axis.y.legend {
        let text = truncate(entry, frame.cells, frame.glyphs.ellipsis);
        let cells = text
            .chars()
            .map(|ch| Cell {
                ch,
                paint: Paint::Text,
            })
            .collect();
        lines.push(Line::new(String::new(), Tag::None, String::new(), cells));
    }
}

/// Dots of one side as braille bits per cell, `[row][column]`. Sample-and-hold: horizontal
/// runs, vertical lines at changes; or [linear](linear_canvas). Undefined values and ticks after
/// the end have no dots.
fn canvas(frame: &Frame, axis: &TermAxis, side: Side) -> Vec<Vec<u8>> {
    let mut cells = vec![vec![0u8; frame.cells]; axis.rows];
    let mut set = |x: usize, y: usize| cells[y / 4][x / 2] |= BITS[y % 4][x % 2];
    if side.look.is_linear() {
        linear_canvas(frame, axis, side, &mut set);
        return cells;
    }
    if side.has_stems() {
        stem_canvas(frame, axis, side, &mut set);
        return cells;
    }
    let mut previous: Option<usize> = None;
    for (col, column) in frame.columns.iter().enumerate() {
        let y = side.value(column).and_then(|v| axis.dot_row_of(side, v));
        let (from, to) = frame.dots_of(col);
        for x in from..=to {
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
        let Some(y) = side.value(column).and_then(|v| axis.dot_row_of(side, v)) else {
            hold(set, run.take());
            continue;
        };
        let (x, end) = frame.dots_of(col);
        run = match run {
            Some((sample, _)) if !starts_sample(column) => Some((sample, end)),
            Some((sample, _)) => {
                line(set, sample, (x, y));
                Some(((x, y), end))
            }
            None => Some(((x, y), end)),
        };
    }
    hold(set, run);
}

/// Each value alone: a line from 0, which has dots as far as there are values.
fn stem_canvas(frame: &Frame, axis: &TermAxis, side: Side, set: &mut impl FnMut(usize, usize)) {
    let Some(zero) = axis.dot_row_of(side, &side.zero()) else {
        return;
    };
    for (col, column) in frame.columns.iter().enumerate() {
        let Some(y) = side.value(column).and_then(|v| axis.dot_row_of(side, v)) else {
            continue;
        };
        let (from, to) = frame.dots_of(col);
        for x in from..=to {
            set(x, zero);
        }
        if starts_sample(column) {
            for y in y.min(zero)..=y.max(zero) {
                set(from, y);
            }
        }
    }
}

/// The dots from `a` to `b` (`a.0 <= b.0`), without gaps on steep slopes.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "dot coordinates are small"
)]
fn line(set: &mut impl FnMut(usize, usize), a: (usize, usize), b: (usize, usize)) {
    let y_at = |x: usize| {
        if a.0 == b.0 {
            return b.1;
        }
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

/// The lines of references in one plot, and their names.
struct References {
    /// By row and cell: the dots and their color.
    dots: Vec<Vec<(u8, Paint)>>,
    /// The rows with names at their ends, from top to bottom.
    names: Vec<(usize, String, Paint)>,
    has_room: bool,
    /// What they are together, if there is no room.
    what: &'static str,
    rows: usize,
    cells: usize,
    /// Of the y-axis.
    labels: Vec<Option<String>>,
}

impl References {
    /// Those of the accepted recording, of the new one or of both: `from` has whether it is the accepted one.
    /// They are dotted (left dot column of each cell only), so they stay distinct from curves without colors.
    fn new(frame: &Frame, axis: &TermAxis, track: &Track, from: &[bool]) -> Self {
        const LEFT: u8 = 0x01 | 0x02 | 0x04 | 0x40;
        let mut out = References {
            dots: vec![vec![(0, Paint::Dim); frame.cells]; axis.rows],
            names: Vec::new(),
            has_room: frame.has_names,
            what: if track.has_peers() {
                "curves"
            } else {
                "references"
            },
            rows: axis.rows,
            cells: frame.cells,
            labels: match (&axis.own_labels, from) {
                (Some([old, _]), [true]) => old.clone(),
                (Some([_, new]), [false]) => new.clone(),
                _ => axis.labels.clone(),
            },
        };
        if axis.y.level_count().is_some() {
            return out;
        }
        let own = track.has_peers().then_some(track);
        for reference in track.references.iter().chain(own) {
            // Those of the track itself are drawn over the others.
            let is_own = std::ptr::eq(reference, track);
            let is_like = is_own || reference.kin == Kin::Peer;
            let (drawn, same) = match reference.kin {
                _ if is_own => (0, Paint::Plain),
                Kin::Peer => (0xff, Paint::Plain),
                Kin::Reference | Kin::Behind => (LEFT, Paint::Dim),
            };
            let apart = reference.changed.map(|_| reference.apart());
            let is_apart = |column: &Column| match &apart {
                Some(apart) => column_in(column, apart),
                None => (reference.sides.iter())
                    .any(|(_, role)| matches!(role, Role::Removed | Role::Added)),
            };
            let name = reference.name_for(track);
            let mut last: Option<f64> = None;
            // If only one of them goes on, the other one doesn't end there.
            let sides = from.iter().filter_map(|is_old| reference.side(*is_old));
            let end = sides.map(|side| side.w.end()).max();
            let is_longer = reference
                .changed
                .is_some_and(|(old, new, _)| old.w.end() != new.w.end());
            let is_behind = reference.kin == Kin::Behind && from.len() > 1;
            for &is_old in from {
                // In one plot, the new one is enough.
                if is_old && is_behind {
                    continue;
                }
                let Some(side) = reference.side(is_old) else {
                    continue;
                };
                let own = if is_old { Paint::Red } else { Paint::Green };
                for (row, cells) in canvas(frame, axis, side).into_iter().enumerate() {
                    for (cell, bits) in cells.into_iter().enumerate() {
                        let dot = &mut out.dots[row][cell];
                        if bits & drawn == 0 {
                            continue;
                        }
                        dot.0 |= bits & drawn;
                        if frame.columns_in(cell).iter().any(is_apart) {
                            dot.1 = own;
                        } else if is_like && dot.1 == Paint::Dim {
                            dot.1 = same;
                        }
                    }
                }
                if Some(side.w.end()) != end {
                    continue;
                }
                let at = |column: &Column| {
                    let value = side.value(column)?;
                    Some((
                        axis.y.position(side.decl(), value)?,
                        axis.dot_row_of(side, value)?,
                    ))
                };
                let Some((position, row)) = frame.columns.iter().rev().find_map(at) else {
                    continue;
                };
                // Both end at the same value.
                if last == Some(position) {
                    if let Some(name) = out.names.last_mut() {
                        name.2 = same;
                    }
                    continue;
                }
                last = Some(position);
                let is_same = if reference.changed.is_some() {
                    is_longer && apart.as_ref().is_some_and(Vec::is_empty)
                } else {
                    reference.side(true).is_some() == reference.side(false).is_some()
                };
                let paint = if is_same { same } else { own };
                out.names.push((row, name.to_owned(), paint));
            }
        }
        out.names.sort_by_key(|(row, ..)| *row);
        for name in &mut out.names {
            name.0 /= 4;
        }
        out
    }

    /// Writes the names at the ends of the last rows, one in each, or in a line below them if there is no room.
    fn push_names(self, out: &mut Rows) {
        if self.names.is_empty() {
            return;
        }
        if !self.has_room || self.names.len() > self.rows {
            let names: Vec<String> = self.names.into_iter().map(|(_, name, _)| name).collect();
            let text = format!("{}: {}", self.what, names.join(", "));
            let cells = text.chars().map(|ch| Cell {
                ch,
                paint: Paint::Text,
            });
            out.lines.push(Line {
                cells: cells.collect(),
                ..Line::empty()
            });
            return;
        }
        let mut places: Vec<usize> = Vec::new();
        for (row, ..) in &self.names {
            places.push(places.last().map_or(*row, |last| (*row).max(last + 1)));
        }
        let mut free = self.rows;
        for place in places.iter_mut().rev() {
            *place = (*place).min(free - 1);
            free = *place;
        }
        let first = out.lines.len() - self.rows;
        for ((_, name, paint), place) in self.names.into_iter().zip(places) {
            let cells = &mut out.lines[first + place].cells;
            cells.resize(self.cells + 1, BLANK);
            cells.extend(name.chars().map(|ch| Cell { ch, paint }));
        }
    }
}

/// One side's plot, over its track's references (dim where the curve leaves a cell empty).
fn plot(
    frame: &Frame,
    axis: &TermAxis,
    side: Side,
    references: &References,
    paint: &dyn Fn(&[Column]) -> Paint,
) -> Vec<(String, Vec<Cell>)> {
    let dots = canvas(frame, axis, side);
    plot_rows(frame, &references.labels, |row, col| match dots[row][col] {
        0 => references.dots[row][col],
        bits => (
            bits | references.dots[row][col].0,
            paint(frame.columns_in(col)),
        ),
    })
}

/// Accepted and new in one plot: new on top; in differing columns new is red, and accepted is
/// dim where new leaves a cell empty.
fn overlay(
    frame: &Frame,
    axis: &TermAxis,
    old: Side,
    new: Side,
    references: &References,
    apart: &dyn Fn(&Column) -> bool,
) -> Vec<(String, Vec<Cell>)> {
    let old_dots = canvas(frame, axis, old);
    let new_dots = canvas(frame, axis, new);
    plot_rows(frame, &references.labels, |row, col| {
        let (o, n) = (old_dots[row][col], new_dots[row][col]);
        match (o, n, frame.columns_in(col).iter().any(apart)) {
            (0, 0, _) => references.dots[row][col],
            // Stems are the same up to where the shorter one ends.
            _ if o == n && new.has_stems() => (n, Paint::Plain),
            (_, _, true) if o | n == o && new.has_stems() => (o, Paint::Red),
            (_, 0, true) => (o, Paint::Red),
            (_, 0, false) => (o | references.dots[row][col].0, Paint::Dim),
            (_, _, true) => (n, Paint::Green),
            (_, _, false) => (n, Paint::Plain),
        }
    })
}

/// Plot rows with the axis labels in the gutter; `cell(row, column)` gives bits and paint.
fn plot_rows(
    frame: &Frame,
    labels: &[Option<String>],
    cell: impl Fn(usize, usize) -> (u8, Paint),
) -> Vec<(String, Vec<Cell>)> {
    let g = frame.glyphs;
    (labels.iter().enumerate())
        .map(|(row, label)| {
            let gutter = match label {
                Some(label) => format!("{label} {}", g.y_mark),
                None => g.y_line.to_string(),
            };
            let cells = (0..frame.cells)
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
fn time_axis(frame: &Frame, axis: &Axis, labels: &TimeLabels) -> Vec<Line> {
    let g = frame.glyphs;
    let columns = &frame.columns;
    let digits = labels
        .label(axis.full.end)
        .len()
        .max(labels.label(axis.full.start).len()) as u64;
    // Ticks per cell can be more or less than one.
    let (count, cells) = (columns.len() as u64, frame.cells.max(1) as u64);
    let step = nice_step(
        ((digits + 2) * count)
            .div_ceil(cells * axis.scale as u64)
            .max(1),
    );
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
        frame.cells
    ];
    let mut numbers = vec![BLANK; frame.cells];
    if frame.is_overview() {
        let is_folded = |cell: usize| {
            let mut columns = frame.columns_in(cell).iter();
            columns.any(|c| matches!(c, Column::Gap { index: 1, .. }))
        };
        let folded: Vec<bool> = (0..frame.cells).map(is_folded).collect();
        for (cell, mark) in marks
            .iter_mut()
            .enumerate()
            .filter(|(cell, _)| folded[*cell])
        {
            let near = [cell.checked_sub(1), Some(cell + 1)];
            let is_alone = !(near.into_iter().flatten()).any(|i| folded.get(i) == Some(&true));
            mark.ch = if is_alone { g.gap } else { g.folded };
        }
    }
    let is_placed = frame.is_overview() || labels.axis.is_some();
    if is_placed {
        for (cell, tick) in overview_labels(frame, labels, &piece_starts, step) {
            marks[cell].ch = g.axis_mark;
            for (number, ch) in numbers[cell..].iter_mut().zip(labels.label(tick).chars()) {
                number.ch = ch;
            }
        }
    }
    let mut free = 0;
    for (i, column) in columns.iter().enumerate().filter(|_| !frame.is_overview()) {
        match column {
            Column::Gap { index: 1, .. } => marks[i].ch = g.gap,
            Column::Tick { tick, first: true }
                if !is_placed
                    && i >= free
                    && (labels.distance(*tick).is_multiple_of(step)
                        || piece_starts.contains(tick)) =>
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
        Line::new(String::new(), Tag::None, g.axis_corner.to_string(), marks),
        Line::new(labels.caption(), Tag::None, String::new(), numbers),
    ]
}

/// Labels of a time axis where cells have several columns: the same as in an image that is as wide.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a few hundred cells"
)]
fn overview_labels(
    frame: &Frame,
    labels: &TimeLabels,
    starts: &[Tick],
    step: u64,
) -> Vec<(usize, Tick)> {
    let ticks: Vec<Label> = (frame.columns.iter().enumerate())
        .filter_map(|(i, column)| match column {
            Column::Tick { tick, first: true } => Some((frame.cell_of(i), *tick)),
            _ => None,
        })
        .map(|(cell, tick)| (cell, tick, labels.label(tick).len()))
        .filter(|(cell, _, len)| cell + len <= frame.cells)
        .map(|(cell, tick, len)| Label {
            from: cell as f64 * CHAR,
            to: (cell + len + 1) as f64 * CHAR,
            tick,
        })
        .collect();
    let round = labels.axis.as_ref().and_then(|axis| axis.labels(&ticks));
    round
        .unwrap_or_else(|| time_labels(&ticks, starts, step, labels))
        .into_iter()
        .map(|label| ((label.from / CHAR).round() as usize, label.tick))
        .collect()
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
    let own = if frame.ascii {
        line.label.replace('Δ', "dt").replace('→', "->")
    } else {
        line.label.clone()
    };
    let mut label: String = own.chars().take(label_width).collect();
    if own.chars().count() > label_width {
        label.pop();
        label.push(frame.glyphs.ellipsis);
    }
    let mut text = format!("{label:<label_width$} ");
    if tag_width > 0 {
        write!(text, "{:<tag_width$} ", line.tag.text(&frame.sides)).expect("writing to a String");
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
            cell.paint.code(&frame.sides)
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
    use crate::{Plot, Recorder, Scale, Timebase};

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

    /// A line below says what one can't see.
    #[test]
    fn what_cannot_be_seen_has_a_line() {
        let record = |by: f64, places: &[u64]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (x, busy) = (rec.real("x", 1), rec.bool("busy"));
            for t in 0..2000 {
                rec.tick(t);
                rec.set(busy, t % 2 == 0);
                let is_there = places
                    .iter()
                    .any(|place| (*place..place + 400).contains(&t));
                // Twice as high, so that the axis is the same.
                let base = if t < 20 { 200.0 } else { 100.0 };
                rec.set(x, if is_there { base + by } else { base });
            }
            rec.finish()
        };
        let notes = |by, places: &[u64]| {
            let (old, new) = (record(0.0, &[]), record(by, places));
            let text = diff(&old, &new, &compute_diff(&old, &new), &opts(80));
            let lines = text.lines().filter(|line| line.starts_with("x: "));
            lines.map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(notes(80.0, &[300, 1200]), [""; 0]);
        assert_eq!(
            notes(0.1, &[300]),
            ["x: differs ticks 300–699 (by at most 0.1)"]
        );
    }

    #[test]
    fn busy_diff_is_an_overview() {
        // A clock that is one tick late from tick 200 on, plus a glitch at 300: changes on
        // every tick, so nothing folds and a cell has several ticks.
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
        let view = View::of(Plot::all().interpolation("n", crate::Interpolation::Linear));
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
        let positions: HashSet<usize> = (0..20).map(|i| axis.dot_row(f64::from(i))).collect();
        assert_eq!(positions.len(), 20, "every level has its own dot row");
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
        // Too many for a strip.
        let labels = ["1", "2", "3", "4", "5"].map(|i| format!("WaitingForTheOperator{i}"));
        let state = rec.enumeration("state", &labels);
        for (t, label) in (0..).zip(&labels) {
            rec.tick(t);
            rec.set(state, label);
        }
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
                // Names of states may be to the right of the plots.
                for line in drawing.plots.iter().filter(|_| !drawing.columns.is_empty()) {
                    let plain = strip_ansi(line);
                    prop_assert!(plain.chars().count() <= width, "{:?}", plain);
                }
            }
            let all = view.pictures().flat_map(|(_, view)| {
                [crate::render::draw(&a, &view, &o), crate::render::draw_diff(&a, &b, &d, &view, &o)]
            });
            for drawing in all {
                let text = drawing.to_string();
                let title = drawing.title.as_ref().map_or(0, |_| 1);
                for line in text.lines().skip(title) {
                    prop_assert!(!line.ends_with(' '), "{:?}", line);
                    let plain = strip_ansi(line);
                    let is_detail = plain.contains(": ") || plain.starts_with("showing");
                    // A sequence diagram is as wide as it has to be.
                    if !is_detail && !drawing.columns.is_empty() {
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
