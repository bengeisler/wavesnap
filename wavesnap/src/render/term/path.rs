//! One signal over another in the terminal, see [`path`](crate::render::path).

use super::{ASCII, BITS, Cell, Frame, Glyphs, Line, Paint, Tag, UNICODE, format_line};
use crate::render::TermOptions;
use crate::render::markers::Tone;
use crate::render::path::{Mark, Part, Path, Point};
use crate::render::plot::truncate;
use crate::xy::Symbol;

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

fn size_of(path: &Path, has_two: bool, opts: &TermOptions) -> Size {
    let longest = path.names().map(|name| name.chars().count());
    let longest = longest.into_iter().max().unwrap_or(0);
    let label = path.labels(1).iter().map(|(_, l)| l.chars().count()).max();
    let names = [true, false].map(|is_old| opts.sides.name(is_old).chars().count() + 1);
    let tag = if has_two { names[0].max(names[1]) } else { 0 };
    let left = longest.min(MAX_NAME) + 1 + tag + label.unwrap_or(0) + 2;
    let rows = if has_two { ROWS_EACH } else { ROWS };
    Size::new(path, opts.width.saturating_sub(left), rows)
}

/// How many pixels of the image are two dots here. Less can't be seen.
pub(super) fn least(path: &Path, opts: &TermOptions) -> f64 {
    2.0 / size_of(path, is_apart(opts), opts).scale
}

/// `has_rows`: whether there are also rows over time, which have all markers and rulers.
pub(super) fn lines(
    path: &Path,
    marks: &[Mark],
    has_rows: bool,
    opts: &TermOptions,
) -> Vec<String> {
    let glyphs = if opts.ascii { &ASCII } else { &UNICODE };
    let lines = path.lines.iter().map(|line| line.tone);
    let lines = lines.chain(path.dots.iter().map(|dot| dot.tone));
    let is_diff = lines
        .chain(marks.iter().flat_map(Mark::tones))
        .any(|tone| tone != Tone::Same);
    let has_two = is_diff && is_apart(opts);
    let size = size_of(path, has_two, opts);
    let plots = if has_two {
        vec![(Tag::Old, Some(Tone::Gone)), (Tag::New, Some(Tone::Fresh))]
    } else {
        vec![(Tag::None, None)]
    };
    let [x_name, y_name] = path.names();
    let (mut out, mut rest) = (Vec::new(), Vec::new());
    for (k, (tag, only)) in plots.into_iter().enumerate() {
        let mut cells = plot(path, &size, glyphs, only);
        draw_dots(&mut cells, path, &size, glyphs, only);
        for mark in marks {
            let line = draw_mark(&mut cells, mark, &size, glyphs, only, opts);
            rest.extend(line.filter(|line| !has_rows && !rest.contains(line)));
        }
        if path.turn.is_some() {
            draw_directions(&mut cells, path, &size, opts);
        }
        let labels = y_labels(path, &size);
        for (row, (cells, label)) in cells.into_iter().zip(labels).enumerate() {
            let name = if k == 0 && row == 0 { y_name } else { "" };
            let gutter = match label {
                _ if path.turn.is_some() => String::new(),
                Some(label) => format!("{label} {}", glyphs.y_mark),
                None => glyphs.y_line.to_string(),
            };
            let tag = if row == 0 { tag } else { Tag::None };
            out.push(Line::new(name.to_owned(), tag, gutter, cells));
        }
    }
    if path.turn.is_some() {
        out.push(radius_line(path, x_name, glyphs));
    } else {
        out.extend(x_axis(path, &size, glyphs, x_name));
    }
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
    let rest = path.outside().into_iter().chain(rest);
    out.iter().map(format).chain(rest).collect()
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
            Tone::Same if line.is_reference => 3,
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
    for ends in path.largest_ring().windows(2) {
        connect(size.dots_of(ends[0]), size.dots_of(ends[1]), |x, y| {
            dots[y / 4][x / 2][3] |= BITS[y % 4][x % 2];
        });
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

/// The single points, and the names of all lines and points that have room.
fn draw_dots(
    cells: &mut [Vec<Cell>],
    path: &Path,
    size: &Size,
    glyphs: &Glyphs,
    only: Option<Tone>,
) {
    let cell_of = |point: Point| {
        let (x, y) = size.dots_of(point);
        (x / 2, y / 4)
    };
    for dot in &path.dots {
        if only.is_some_and(|only| dot.tone != only && dot.tone != Tone::Same) {
            continue;
        }
        let (x, y) = cell_of(dot.place);
        cells[y][x] = Cell {
            ch: match dot.symbol {
                Symbol::Cross => glyphs.symbols[0],
                Symbol::Circle => glyphs.symbols[1],
                Symbol::Dot => glyphs.symbols[2],
            },
            paint: match dot.tone {
                Tone::Same => Paint::Plain,
                Tone::Gone => Paint::Red,
                Tone::Fresh => Paint::Green,
            },
        };
    }
    for (name, places, _) in path.named(only) {
        let name: Vec<Cell> = (name.chars())
            .map(|ch| Cell {
                ch,
                paint: Paint::Dim,
            })
            .collect();
        write_near(cells, places.into_iter().map(cell_of), &name);
    }
}

/// Draws a marker or a ruler, and returns a line about what has no room. `only`: if the plot has only one of the recordings.
fn draw_mark(
    cells: &mut [Vec<Cell>],
    mark: &Mark,
    size: &Size,
    glyphs: &Glyphs,
    only: Option<Tone>,
    opts: &TermOptions,
) -> Option<String> {
    let is_here = |tone: Tone| tone == Tone::Same || only.is_none_or(|only| only == tone);
    let cell_of = |point: Point| {
        let (x, y) = size.dots_of(point);
        (x / 2, y / 4)
    };
    for (tone, points) in mark.stretches.iter().filter(|(tone, _)| is_here(*tone)) {
        for ends in points.windows(2) {
            connect(size.dots_of(ends[0]), size.dots_of(ends[1]), |x, y| {
                let cell = &mut cells[y / 4][x / 2];
                // What differs on the path itself keeps its color.
                if cell.ch != ' ' && matches!(cell.paint, Paint::Plain | Paint::Dim) {
                    cell.paint = paint_of(*tone);
                }
            });
        }
    }
    // Without colors, one only sees the ends of a stretch.
    let ends = mark.ends.iter().filter(|_| !opts.color);
    for (tone, place) in mark
        .places
        .iter()
        .chain(ends)
        .filter(|(tone, _)| is_here(*tone))
    {
        let (x, y) = cell_of(*place);
        cells[y][x] = Cell {
            ch: glyphs.dot,
            paint: paint_of(*tone),
        };
    }
    let has_room: Vec<bool> = (mark.texts.iter())
        .map(|text| {
            let parts: Vec<&Part> = text
                .parts
                .iter()
                .filter(|part| is_here(part.tone))
                .collect();
            let chars = written(&parts, only.is_some(), opts);
            // The other plot has it.
            if chars.is_empty() {
                return true;
            }
            let near = text.near.iter().filter(|(tone, _)| is_here(*tone));
            let near = near.map(|(_, point)| cell_of(*point));
            mark.has_few() && write_near(cells, near, &chars)
        })
        .collect();
    let rest = mark.rest(|i| !has_room[i])?;
    Some(if opts.ascii {
        rest.replace('→', "->").replace('–', "-")
    } else {
        rest
    })
}

fn paint_of(tone: Tone) -> Paint {
    match tone {
        Tone::Same => Paint::Marker,
        Tone::Gone => Paint::Red,
        Tone::Fresh => Paint::Green,
    }
}

/// The characters of a text. `is_alone`: if the other recording has its own plot.
fn written(parts: &[&Part], is_alone: bool, opts: &TermOptions) -> Vec<Cell> {
    let mut out: Vec<Cell> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let is_after_old = i > 0 && parts[i - 1].tone == Tone::Gone;
        let between = match i {
            0 => "",
            _ if is_after_old => opts.sides.between(opts.ascii),
            _ => "  ",
        };
        let text = if is_alone { &part.alone } else { &part.text };
        let paint = paint_of(part.tone);
        out.extend(between.chars().map(|ch| Cell {
            ch,
            paint: Paint::Marker,
        }));
        out.extend(text.chars().map(|ch| Cell {
            ch: if opts.ascii && ch == '–' { '-' } else { ch },
            paint,
        }));
    }
    out
}

/// Writes a text next to one of these cells, if there is room for it.
fn write_near(
    cells: &mut [Vec<Cell>],
    near: impl Iterator<Item = (usize, usize)>,
    text: &[Cell],
) -> bool {
    let count = text.len();
    let mut all = near.flat_map(|(x, y)| {
        let middle = x.saturating_sub(count / 2);
        let before = x.checked_sub(count + 1);
        [
            (Some(x), y.checked_sub(1)),
            (Some(middle), Some(y + 1)),
            (Some(middle), y.checked_sub(1)),
            (Some(x + 2), Some(y)),
            (before, Some(y)),
            (Some(x + 2), Some(y + 1)),
            (before, y.checked_sub(1)),
            (before, Some(y + 1)),
        ]
    });
    let is_free = |&(x, y): &(Option<usize>, Option<usize>)| {
        let (Some(x), Some(y)) = (x, y) else {
            return false;
        };
        let Some(row) = cells.get(y).filter(|row| x + count <= row.len()) else {
            return false;
        };
        row[x.saturating_sub(1)..(x + count + 1).min(row.len())]
            .iter()
            .all(|cell| cell.ch == ' ')
    };
    let Some((Some(x), Some(y))) = all.find(is_free) else {
        return false;
    };
    for (cell, new) in cells[y][x..].iter_mut().zip(text) {
        *cell = *new;
    }
    true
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

/// The directions at the largest ring of a polar plot, and its center, where there is room.
fn draw_directions(cells: &mut [Vec<Cell>], path: &Path, size: &Size, opts: &TermOptions) {
    let dim = |text: &str| -> Vec<Cell> {
        let text = text.chars().filter(|ch| !opts.ascii || ch.is_ascii());
        let cell = |ch| Cell {
            ch,
            paint: Paint::Dim,
        };
        text.map(cell).collect()
    };
    for (near, label) in path.directions() {
        let (x, y) = size.dots_of(near);
        write_near(cells, [(x / 2, y / 4)].into_iter(), &dim(&label));
    }
    let (x, y) = size.dots_of((path.size[0] / 2.0, path.size[1] / 2.0));
    let center = &mut cells[y / 4][x / 2];
    if center.ch == ' ' {
        *center = dim("+")[0];
    }
}

/// What is in the center of a polar plot, and at the largest ring.
fn radius_line(path: &Path, name: &str, glyphs: &Glyphs) -> Line {
    let [low, high] = path.ends()[1].map(|end| {
        if end.abs() >= 1e9 {
            return format!("{end:.1e}");
        }
        let text = format!("{end:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    });
    let text = format!("{low} in the center, {high} at the edge");
    let cell = |ch| Cell {
        ch,
        paint: Paint::Dim,
    };
    Line::new(
        truncate(name, MAX_NAME, glyphs.ellipsis),
        Tag::None,
        String::new(),
        text.chars().map(cell).collect(),
    )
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
