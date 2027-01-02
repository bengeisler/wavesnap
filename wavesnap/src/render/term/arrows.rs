//! [Arrows](crate::render::arrows) between the rows of a terminal drawing. Their heads and names are in lines between the rows.

use super::{BLANK, Cell, Frame, Line, Paint};
use crate::render::arrows::{Placed, Room, common_name, place};
use crate::render::markers::Tone;
use crate::render::plot::Picture;
use crate::render::table::Mark;

pub(super) struct Arrows<'a> {
    pub(super) placed: Vec<Placed<'a>>,
    pub(super) hidden: usize,
    room: Room,
}

fn paint(tone: Tone) -> Paint {
    match tone {
        Tone::Same => Paint::Plain,
        Tone::Gone => Paint::Red,
        Tone::Fresh => Paint::Green,
    }
}

impl<'a> Arrows<'a> {
    #[allow(clippy::cast_precision_loss, reason = "a few hundred cells")]
    pub(super) fn new(picture: &'a Picture, frame: &Frame) -> Self {
        let room = Room {
            least: 1.0,
            next_to: 2.0,
            char: 1.0,
            ends: [0.0, frame.cells as f64],
            is_short_below: true,
        };
        let common = common_name(&picture.arrows);
        let (placed, hidden) = place(
            &picture.arrows,
            |path| picture.row_of(path),
            |tick| frame.cell_at(tick).map(|cell| cell as f64),
            |arrow| {
                let sign = match arrow.tone {
                    _ if frame.color => String::new(),
                    Tone::Same => String::new(),
                    Tone::Gone => picture.sides.before(Mark::Gone),
                    Tone::Fresh => picture.sides.before(Mark::New),
                };
                let is_told = arrow.from.is_none() && common.is_some() && sign.is_empty();
                (!is_told).then(|| format!("{sign}{}", arrow.name))
            },
            &room,
        );
        Self {
            placed,
            hidden,
            room,
        }
    }

    /// The name of all short arrows, if it is the same.
    pub(super) fn common_name(&self, picture: &'a Picture) -> Option<&'a str> {
        let is_short = self.placed.iter().any(|arrow| arrow.from.is_none());
        common_name(&picture.arrows).filter(|_| is_short)
    }

    /// The line above a row, or below the last one.
    pub(super) fn line(&self, frame: &Frame, gap: usize) -> Option<Line> {
        let [up, down, through] = frame.glyphs.events;
        let mut line = Line::empty();
        for placed in &self.placed {
            if !placed.gaps(&self.room).contains(&gap) {
                continue;
            }
            line.cells.resize(frame.cells, BLANK);
            let paint = paint(placed.arrow.tone);
            let is_head = placed.last_gap(&self.room) == gap;
            let ch = match placed.from {
                _ if !is_head => through,
                Some(from) if from < placed.to => down,
                _ => up,
            };
            line.cells[cell(placed.x)] = Cell { ch, paint };
            let Some((start, name)) = placed.name.as_ref().filter(|_| is_head) else {
                continue;
            };
            for (cell, ch) in line.cells[cell(*start)..].iter_mut().zip(name.chars()) {
                // Nothing goes through its spaces.
                let paint = if ch == ' ' { Paint::Text } else { paint };
                *cell = Cell { ch, paint };
            }
        }
        (!line.cells.is_empty()).then_some(line)
    }

    /// Draws those that go through the lines of a row.
    pub(super) fn go_through(&self, frame: &Frame, row: usize, lines: &mut [Line]) {
        for placed in &self.placed {
            let Some(from) = placed.from else { continue };
            if row <= from.min(placed.to) || row >= from.max(placed.to) {
                continue;
            }
            for line in &mut *lines {
                if line.cells.len() < frame.cells {
                    line.cells.resize(frame.cells, BLANK);
                }
                line.cells[cell(placed.x)] = Cell {
                    ch: frame.glyphs.events[2],
                    paint: paint(placed.arrow.tone),
                };
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a cell"
)]
fn cell(x: f64) -> usize {
    x as usize
}
