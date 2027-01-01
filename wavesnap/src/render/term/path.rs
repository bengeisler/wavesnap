//! One signal over another in the terminal, see [`path`](crate::render::path).

use super::{ASCII, BITS, Cell, Frame, Glyphs, Line, Paint, Tag, UNICODE, format_line};
use crate::render::TermOptions;
use crate::render::markers::Tone;
use crate::render::path::{Path, Point};
use crate::render::plot::truncate;

/// The most characters and rows.
const CELLS: usize = 60;
const ROWS: usize = 16;
/// The same if the accepted and the new one have a plot each.
const ROWS_EACH: usize = 12;
const MAX_NAME: usize = 24;

/// How large it is in the terminal.
struct Size {
    cells: usize,
    rows: usize,
    /// Dots for a pixel of the image. A dot is as wide as it is high.
    scale: f64,
}

impl Size {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a few characters"
    )]
    fn new(path: &Path, width: usize, rows: usize) -> Self {
        let [x, y] = path.size;
        let cells = width.clamp(10, CELLS);
        let scale = ((cells * 2 - 1) as f64 / x).min((rows * 4 - 1) as f64 / y);
        Self {
            cells: ((x * scale).ceil() as usize + 1).div_ceil(2),
            rows: ((y * scale).ceil() as usize + 1).div_ceil(4),
            scale,
        }
    }

    /// The dot at a distance from the left or the top.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "never negative, and a few characters"
    )]
    fn dot(&self, pixels: f64, count: usize) -> usize {
        ((pixels * self.scale).round().max(0.0) as usize).min(count - 1)
    }

    fn dots_of(&self, (x, y): Point) -> (usize, usize) {
        (self.dot(x, self.cells * 2), self.dot(y, self.rows * 4))
    }
}

/// Whether the accepted and the new one have a plot each, as there are no colors.
fn is_apart(opts: &TermOptions) -> bool {
    !(opts.color && opts.overlay)
}

fn size_of(path: &Path, opts: &TermOptions) -> Size {
    let has_two = is_apart(opts) && path.lines.iter().any(|line| line.tone != Tone::Same);
    let [_, name] = path.names();
    let label = path.labels(1).iter().map(|(_, l)| l.chars().count()).max();
    let names = [true, false].map(|is_old| opts.sides.name(is_old).chars().count() + 1);
    let tag = if has_two { names[0].max(names[1]) } else { 0 };
    let left = name.chars().count().min(MAX_NAME) + 1 + tag + label.unwrap_or(0) + 2;
    let rows = if has_two { ROWS_EACH } else { ROWS };
    Size::new(path, opts.width.saturating_sub(left), rows)
}

/// How many pixels of the image are two dots here. Less can't be seen.
pub(super) fn least(path: &Path, opts: &TermOptions) -> f64 {
    2.0 / size_of(path, opts).scale
}

pub(super) fn lines(path: &Path, opts: &TermOptions) -> Vec<String> {
    let glyphs = if opts.ascii { &ASCII } else { &UNICODE };
    let size = size_of(path, opts);
    let has = |tone| path.lines.iter().any(|line| line.tone == tone);
    let is_diff = has(Tone::Gone) || has(Tone::Fresh);
    let plots = if is_diff && is_apart(opts) {
        vec![(Tag::Old, Some(Tone::Gone)), (Tag::New, Some(Tone::Fresh))]
    } else {
        vec![(Tag::None, None)]
    };
    let [x_name, y_name] = path.names();
    let mut out = Vec::new();
    for (k, (tag, only)) in plots.into_iter().enumerate() {
        let cells = plot(path, &size, glyphs, only);
        let labels = y_labels(path, &size);
        for (row, (cells, label)) in cells.into_iter().zip(labels).enumerate() {
            let name = if k == 0 && row == 0 { y_name } else { "" };
            let gutter = match label {
                Some(label) => format!("{label} {}", glyphs.y_mark),
                None => glyphs.y_line.to_string(),
            };
            let tag = if row == 0 { tag } else { Tag::None };
            out.push(Line::new(name.to_owned(), tag, gutter, cells));
        }
    }
    out.extend(x_axis(path, &size, glyphs, x_name));
    let chars = |text: &str| text.chars().count();
    let names = out.iter().map(|line| chars(&line.label)).max();
    let tags = out.iter().map(|line| chars(&line.tag.text(&opts.sides)));
    let widths = [
        names.unwrap_or(0).min(MAX_NAME),
        tags.max().unwrap_or(0),
        out.iter()
            .map(|line| chars(&line.gutter))
            .max()
            .unwrap_or(0),
    ];
    let frame = Frame::without_time(size.cells, glyphs, opts);
    let format = |line: &Line| format_line(line, widths[0], widths[1], widths[2], &frame);
    out.iter().map(format).collect()
}

/// The dots of all lines, or if there is a plot for each recording, of one of them.
fn plot(path: &Path, size: &Size, glyphs: &Glyphs, only: Option<Tone>) -> Vec<Vec<Cell>> {
    // Same, gone, fresh, and references.
    let mut dots = vec![vec![[0_u8; 4]; size.cells]; size.rows];
    for line in &path.lines {
        if only.is_some_and(|only| line.tone != only && line.tone != Tone::Same) {
            continue;
        }
        let layer = match line.tone {
            Tone::Same if line.reference.is_some() => 3,
            Tone::Same => 0,
            Tone::Gone => 1,
            Tone::Fresh => 2,
        };
        for ends in line.points.windows(2) {
            connect(size.dots_of(ends[0]), size.dots_of(ends[1]), |x, y| {
                dots[y / 4][x / 2][layer] |= BITS[y % 4][x % 2];
            });
        }
    }
    let cell = |[same, gone, fresh, reference]: [u8; 4]| {
        let (bits, paint) = match (fresh, gone, same) {
            (0, 0, 0) => (reference, Paint::Dim),
            (0, _, 0) => (gone, Paint::Red),
            (0, _, _) => (same, Paint::Plain),
            _ => (fresh | same, Paint::Green),
        };
        let ch = match (bits, glyphs.plot_dot) {
            (0, _) => ' ',
            (_, Some(dot)) => dot,
            (bits, None) => char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' '),
        };
        Cell { ch, paint }
    };
    (dots.into_iter())
        .map(|row| row.into_iter().map(cell).collect())
        .collect()
}

/// Calls `set` for each dot from `a` to `b`.
fn connect(a: (usize, usize), b: (usize, usize), mut set: impl FnMut(usize, usize)) {
    let steps = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1));
    // Rounded to the nearest one.
    let at = |from: usize, to: usize, step: usize| {
        (from * (steps - step) * 2 + to * step * 2 + steps) / (steps * 2).max(1)
    };
    if steps == 0 {
        set(a.0, a.1);
    }
    for step in (0..=steps).filter(|_| steps > 0) {
        set(at(a.0, b.0, step), at(a.1, b.1, step));
    }
}

/// For each row, its label.
fn y_labels(path: &Path, size: &Size) -> Vec<Option<String>> {
    let mut labels = vec![None; size.rows];
    for (y, label) in path.labels(1) {
        labels[size.dot(y, size.rows * 4) / 4].get_or_insert(label);
    }
    labels
}

/// Two lines: the marks, and the numbers below them.
fn x_axis(path: &Path, size: &Size, glyphs: &Glyphs, name: &str) -> [Line; 2] {
    let mut marks = vec![glyphs.axis; size.cells];
    let mut texts = vec![' '; size.cells];
    let mut taken = vec![false; size.cells + 2];
    for (x, label) in path.labels(0) {
        let at = size.dot(x, size.cells * 2) / 2;
        let count = label.chars().count();
        // In the middle below its mark, but within the plot if that is possible.
        let start = at.saturating_sub(count / 2);
        let start = start.min(size.cells.saturating_sub(count));
        let end = (start + count).min(size.cells);
        if taken[start..=end].iter().any(|is_taken| *is_taken) {
            continue;
        }
        marks[at] = glyphs.axis_mark;
        taken[start.saturating_sub(1)..=end].fill(true);
        for (i, c) in (start..end).zip(label.chars()) {
            texts[i] = c;
        }
    }
    let cells = |chars: Vec<char>, paint| chars.into_iter().map(|ch| Cell { ch, paint }).collect();
    let corner = glyphs.axis_corner.to_string();
    [
        Line::new(String::new(), Tag::None, corner, cells(marks, Paint::Dim)),
        Line::new(
            truncate(name, MAX_NAME, glyphs.ellipsis),
            Tag::None,
            String::new(),
            cells(texts, Paint::Dim),
        ),
    ]
}
