//! Signals with [states](crate::render::states) in the terminal: a row per strip, with shaded boxes.

use super::{BLANK, Cell, Frame, Glyphs, Paint};
use crate::render::layout::Column;
use crate::render::plot::{Side, YAxis};
use crate::render::states::{Hung, Level, State, hang, states};

/// Between a name and the line of the next one.
const APART: usize = 1;

/// One or two strips.
pub(super) struct Band {
    strips: Vec<Strip>,
    /// The cells where the recordings differ.
    apart: Vec<bool>,
}

struct Strip {
    states: Vec<State>,
    /// The first and the last cell of each state, and whether its name fits in between.
    boxes: Vec<(usize, usize, bool)>,
    /// The indices of the states whose names are outside, and where.
    outside: Vec<usize>,
    hung: Hung,
    own: Paint,
}

impl Band {
    /// `sides` with the paint of what differs, the accepted one first.
    pub(super) fn new(
        frame: &Frame,
        axis: &YAxis,
        levels: &[Box<str>],
        sides: &[(Side, Paint)],
        apart: &dyn Fn(&Column) -> bool,
    ) -> Self {
        let strips = (sides.iter().enumerate())
            .map(|(i, (side, own))| {
                let other = (sides.len() == 2).then(|| sides[1 - i].0);
                let states = states(*side, other, axis, levels, &frame.columns, apart);
                Strip::new(frame, states, *own, i + 1 < sides.len())
            })
            .collect();
        let is_apart = |cell| frame.columns_in(cell).iter().any(apart);
        Self {
            strips,
            apart: (0..frame.cells).map(is_apart).collect(),
        }
    }

    /// Whether every state has a box and a name.
    pub(super) fn is_clear(&self) -> bool {
        self.strips.iter().all(|strip| {
            let starts = strip.boxes.iter().map(|(from, ..)| *from);
            strip.hung.crowds.is_empty() && starts.is_sorted_by(|a, b| a < b)
        })
    }

    pub(super) fn states(&self) -> impl Iterator<Item = &State> {
        self.strips.iter().flat_map(|strip| &strip.states)
    }

    /// Whether there are cells without a state.
    pub(super) fn has_gaps(&self, frame: &Frame) -> bool {
        self.strips.iter().any(|strip| {
            let has = |cell| {
                strip
                    .boxes
                    .iter()
                    .any(|(from, to, _)| (*from..*to).contains(&cell))
            };
            !(0..frame.cells).all(has)
        })
    }

    /// How many cells there are too few for the names outside, of `cells`.
    pub(super) fn missing(&self, cells: usize) -> usize {
        let ends = self.strips.iter().map(Strip::end);
        ends.max().unwrap_or(0).saturating_sub(cells)
    }

    /// The rows from top to bottom, and which of them are the strips.
    pub(super) fn rows(&self, frame: &Frame) -> (Vec<Vec<Cell>>, Vec<usize>) {
        let mut rows = Vec::new();
        let mut strips = Vec::new();
        for (i, strip) in self.strips.iter().enumerate() {
            let is_above = i + 1 < self.strips.len();
            let mut outside = strip.rows_outside(frame);
            if is_above {
                outside.reverse();
                rows.append(&mut outside);
            }
            strips.push(rows.len());
            rows.push(strip.row(frame, &self.apart));
            rows.append(&mut outside);
        }
        (rows, strips)
    }
}

impl Strip {
    #[allow(clippy::cast_precision_loss, reason = "a few hundred cells")]
    fn new(frame: &Frame, states: Vec<State>, own: Paint, is_above: bool) -> Self {
        let boxes: Vec<(usize, usize, bool)> = (states.iter())
            .map(|state| {
                let from = frame.cell_of(state.columns.start);
                let to = frame.cell_of(state.columns.end).max(from + 1);
                let fits = state.level.is_some() || state.name.chars().count() < to - from;
                (from, to, fits)
            })
            .collect();
        // What is the same is named once, below.
        let outside: Vec<usize> = (0..states.len())
            .filter(|&i| !boxes[i].2 && (!is_above || states[i].differs))
            .collect();
        let mut strip = Self {
            states,
            boxes,
            outside,
            hung: Hung::default(),
            own,
        };
        let places: Vec<(f64, f64)> = (strip.names())
            .map(|(at, name)| (at as f64, (at + 1 + name.chars().count() + APART) as f64))
            .collect();
        strip.hung = hang(&places);
        strip
    }

    /// The names outside with the cells of their lines.
    fn names(&self) -> impl Iterator<Item = (usize, &str)> {
        self.outside.iter().map(|&i| {
            let (from, to, _) = self.boxes[i];
            (usize::midpoint(from, to), self.states[i].name.as_str())
        })
    }

    /// The cell after the longest name.
    fn end(&self) -> usize {
        let ends = self.names().map(|(at, name)| at + 2 + name.chars().count());
        ends.max().unwrap_or(0)
    }

    fn paint(&self, is_own: bool, otherwise: Paint) -> Paint {
        if is_own { self.own } else { otherwise }
    }

    fn row(&self, frame: &Frame, apart: &[bool]) -> Vec<Cell> {
        let [border, fill] = frame.glyphs.state;
        let mut cells = vec![BLANK; frame.cells];
        if self.states.iter().any(|state| state.level.is_some()) {
            // The lowest state is empty as well.
            cells.fill(Cell {
                ch: frame.glyphs.no_value,
                paint: Paint::Dim,
            });
        }
        for (i, (state, &(from, to, fits))) in self.states.iter().zip(&self.boxes).enumerate() {
            if let Some(level) = state.level {
                let same = if self.own == Paint::Plain {
                    Paint::Plain
                } else {
                    Paint::Dim
                };
                let ch = height(level, frame.glyphs);
                for (cell, at) in cells[from..to].iter_mut().zip(from..) {
                    let paint = self.paint(apart[at], same);
                    *cell = Cell { ch, paint };
                }
                continue;
            }
            for (cell, at) in cells[from..to].iter_mut().zip(from..) {
                *cell = Cell {
                    ch: fill,
                    paint: self.paint(apart[at], Paint::Dim),
                };
            }
            cells[from] = Cell {
                ch: border,
                paint: self.paint(!state.is_shared, Paint::Dim),
            };
            // Another state has its own border.
            let is_last = self.boxes.get(i + 1).is_none_or(|(next, ..)| *next > to);
            if let Some(cell) = cells.get_mut(to).filter(|_| is_last) {
                *cell = Cell {
                    ch: border,
                    paint: self.paint(apart[to - 1], Paint::Dim),
                };
            }
            if fits {
                let paint = self.paint(state.differs, Paint::Text);
                let room = to - from - 1;
                let pad = if state.name.chars().count() + 2 <= room {
                    " "
                } else {
                    ""
                };
                let text = format!("{pad}{}{pad}", state.name);
                let at = from + 1 + (room - text.chars().count()) / 2;
                for (cell, ch) in cells[at..].iter_mut().zip(text.chars()) {
                    let paint = if ch == ' ' { Paint::Text } else { paint };
                    *cell = Cell { ch, paint };
                }
            }
            // The lowest level has no border of its own, and nothing else would show where the box ends.
            let next = self.states.get(i + 1).and_then(|state| state.level);
            let is_open = !is_last && next.is_some_and(|level| level.index == 0);
            if is_open && to - from > 1 && [' ', fill].contains(&cells[to - 1].ch) {
                cells[to - 1] = Cell {
                    ch: border,
                    paint: self.paint(apart[to - 1], Paint::Dim),
                };
            }
        }
        cells
    }

    /// The rows of names from the strip outwards. A crowd is left out.
    fn rows_outside(&self, frame: &Frame) -> Vec<Vec<Cell>> {
        let mut rows = vec![vec![BLANK; frame.cells.max(self.end())]; self.hung.depth()];
        for (n, (at, name)) in self.names().enumerate() {
            if self.hung.crowds.iter().any(|crowd| crowd.contains(&n)) {
                continue;
            }
            let paint = self.paint(self.states[self.outside[n]].differs, Paint::Text);
            for row in &mut rows[..=self.hung.rows[n]] {
                row[at] = Cell {
                    ch: frame.glyphs.state[0],
                    paint,
                };
            }
            let row = &mut rows[self.hung.rows[n]];
            for (cell, ch) in row[at + 1..].iter_mut().zip(format!(" {name}").chars()) {
                let paint = if ch == ' ' { Paint::Text } else { paint };
                *cell = Cell { ch, paint };
            }
        }
        rows
    }
}

/// What a state with this height is filled with.
pub(super) fn height(level: Level, glyphs: &Glyphs) -> char {
    let heights = glyphs.heights;
    match (level.index, level.count - 1) {
        (0, _) => ' ',
        (i, most) if i == most => heights[7],
        (i, most) => heights[7 * (i - 1) / (most - 1)],
    }
}

#[cfg(test)]
mod tests {
    use crate::render::states::tests::{levels, machine, record};
    use crate::render::{TermOptions, terminal, terminal_diff};
    use crate::{View, diff};

    fn plots(text: &str) -> Vec<&str> {
        let end = text.lines().position(|line| line.contains('└')).unwrap();
        text.lines().take(end).collect()
    }

    #[test]
    fn strips() {
        let opts = TermOptions::default().width(90);
        let text = terminal(&machine(8), &View::default(), &opts);
        assert_eq!(
            plots(&text),
            [
                "state  │Idle│░░░│░░░ Execute ░░░│░│ Held ░│░│░░░ Execute ░░░│ Complete ░",
                "              │ Starting         │ Holding │ Unholding",
            ]
        );
        let (old, new) = (machine(8), machine(11));
        let text = terminal_diff(&old, &new, &diff(&old, &new), &View::default(), &opts);
        assert_eq!(
            plots(&text),
            [
                "                                                    │ Unholding",
                "state accepted  │Idle│░░░│░░░ Execute ░░░│░│ Held ░│░│░░░ Execute ░░░│ Complete ░",
                "      new       │Idle│░░░│░░░ Execute ░░░│░│░░ Held ░░│░│░░░ Execute ░░░│Complete",
                "                       │ Starting         │ Holding    │ Unholding",
                "                                                   ━━━━━             ━━━",
            ]
        );
    }

    /// If there is no room for the names, or for all boxes, a row of each state has them.
    #[test]
    fn a_curve_without_room() {
        let steps = ["step1", "step2", "step3", "step4", "step5", "step6"].map(|name| (name, 2));
        let w = record(&[&[("Idle", 10)], steps.as_slice(), &[("Done", 10)]].concat());
        let text = terminal(&w, &View::default(), &TermOptions::default().width(60));
        assert!(text.contains("step3 ┤") && !text.contains('░'), "{text}");
        let text = terminal(&w, &View::default(), &TermOptions::default().width(300));
        assert!(!text.contains("step3 ┤") && text.contains('░'), "{text}");
    }

    #[test]
    fn ascii_boxes() {
        let w = record(&[("Idle", 5), ("?", 2), ("Run", 5)]);
        let opts = TermOptions::default().width(60).ascii(true);
        assert_eq!(
            terminal(&w, &View::default(), &opts).lines().next(),
            Some("state  |...... Idle .......|       |....... Run .......")
        );
    }

    #[test]
    fn heights() {
        let task = |ready: u64| {
            let end = 20 - ready;
            record(&[
                ("?", 4),
                ("waits", 4),
                ("ready", ready),
                ("runs", end),
                ("fault", 9),
                ("waits", 5),
            ])
        };
        let options = TermOptions::default().width(54);
        let text = |ascii| terminal(&task(5), &levels(), &options.clone().ascii(ascii));
        assert_eq!(
            plots(&text(false)),
            [
                "█ runs  ▁ ready    waits  · no value",
                "state  ····    ▁▁▁▁▁███████████████│ fault │",
            ]
        );
        assert!(
            text(true).starts_with("# runs  _ ready    waits  . no value\n"),
            "{}",
            text(true)
        );
        let (old, new) = (task(5), task(8));
        let text = terminal_diff(&old, &new, &diff(&old, &new), &levels(), &options);
        assert_eq!(
            plots(&text),
            [
                "█ runs  ▁ ready    waits  · no value",
                "state accepted  ····    ▁▁▁▁▁████████│░░░│",
                "      new       ····    ▁▁▁▁▁▁▁▁█████│░░░│",
                "                                       │ fault",
                "                             ━━━",
            ]
        );
    }
}
