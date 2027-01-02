//! What an overview of messages has in addition to curves, see [`Extras`].

use super::{BLANK, Cell, Frame, Line, Paint, Tag};
use crate::render::TermOptions;
use crate::render::table::Mark;
use crate::render::traffic::{Extras, Lane, Part};

/// Rows of messages that aren't regular.
pub(super) fn lines(frame: &Frame, lane: &Lane) -> Vec<Line> {
    let mark = frame.glyphs.ruler[3];
    let mut rows: Vec<(usize, Vec<Cell>)> = vec![(0, vec![BLANK; frame.cells])];
    let mut differs = vec![false; frame.cells];
    for happening in &lane.happenings {
        let Some(x) = frame.cell_at(happening.tick) else {
            continue;
        };
        let paint = match happening.mark {
            Mark::Same => Paint::Text,
            Mark::Gone => Paint::Red,
            Mark::New => Paint::Green,
        };
        differs[x] |= happening.mark != Mark::Same;
        let len = happening.text.chars().count();
        // To the left of the mark if there is no room.
        let start = if x + 2 + len <= frame.cells {
            x + 2
        } else {
            x.saturating_sub(len + 1)
        };
        let is_free = |row: &(usize, _)| len == 0 || row.0 <= start.min(x);
        let row = rows.iter().position(is_free).unwrap_or(rows.len());
        if row == rows.len() {
            rows.push((0, vec![BLANK; frame.cells]));
        }
        let (taken, cells) = &mut rows[row];
        for (cell, ch) in cells[start.min(frame.cells)..]
            .iter_mut()
            .zip(happening.text.chars())
        {
            *cell = Cell { ch, paint };
        }
        cells[x] = Cell { ch: mark, paint };
        *taken = (start + len).max(x) + 2;
    }
    let mut lines: Vec<Line> = (rows.into_iter())
        .map(|(_, cells)| Line::new(String::new(), Tag::None, String::new(), cells))
        .collect();
    if differs.contains(&true) {
        let bar = Cell {
            ch: frame.glyphs.differs,
            paint: Paint::Dim,
        };
        let cell = |differs| if differs { bar } else { BLANK };
        let cells = differs.into_iter().map(cell).collect();
        lines.push(Line::new(String::new(), Tag::None, String::new(), cells));
    }
    if !lane.sub.is_empty() && lines.len() == 1 {
        lines.push(Line::empty());
    }
    lines[0].label.clone_from(&lane.label);
    if let Some(line) = lines.get_mut(1) {
        line.label.clone_from(&lane.sub);
    }
    lines
}

/// The letters of the sequence diagrams, above the curves.
pub(super) fn letters(frame: &Frame, extras: &Extras) -> Option<Line> {
    let mut cells = vec![BLANK; frame.cells];
    let mut free = 0;
    for Part { letter, tick, .. } in &extras.parts {
        let Some(x) = frame.cell_at(*tick).map(|x| x.max(free)) else {
            continue;
        };
        if let Some(cell) = cells.get_mut(x) {
            *cell = Cell {
                ch: *letter,
                paint: Paint::Text,
            };
        }
        free = x + 1;
    }
    let mut line = Line::empty();
    line.cells = cells;
    (!extras.parts.is_empty()).then_some(line)
}

/// The sequence diagrams.
pub(super) fn parts(extras: &Extras, opts: &TermOptions) -> Vec<String> {
    let opts = TermOptions {
        width: opts.width.saturating_sub(3),
        context: true,
        ..opts.clone()
    };
    let mut lines = Vec::new();
    for Part { letter, grid, .. } in &extras.parts {
        let drawing = grid.terminal(&opts);
        lines.push(String::new());
        let rows = drawing.lanes.iter().chain(&drawing.plots);
        lines.extend(rows.enumerate().map(|(i, row)| {
            let start = if i == 0 {
                format!("{letter}  ")
            } else {
                "   ".to_owned()
            };
            (start + row).trim_end().to_owned()
        }));
    }
    lines
}
