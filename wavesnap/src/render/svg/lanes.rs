//! What an overview of messages has in addition to curves: rows of messages that aren't regular, and the
//! letters of the sequence diagrams below it.

use std::fmt::Write as _;

use super::{CHAR, FONT, Frame, MARGIN, PAD, n, text};
use crate::render::log::{self, RADIUS};
use crate::render::plot::column_of;
use crate::render::table::Mark;
use crate::render::traffic::Lane;
use crate::time::Tick;

/// Height of a mark, and from one row of texts to the next.
const MARK: f64 = 14.0;
const ROW: f64 = 17.0;

/// Draws them from `y` on. Returns the y below them.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn draw(body: &mut String, frame: &Frame, lanes: &[Lane], mut y: f64) -> f64 {
    let right = frame.width - MARGIN;
    for lane in lanes {
        y += PAD;
        text(body, MARGIN, y + FONT * 0.9, "", &lane.label);
        if !lane.sub.is_empty() {
            text(body, MARGIN, y + FONT * 2.1, "muted", &lane.sub);
        }
        // Up to where each row is taken.
        let mut rows: Vec<f64> = vec![0.0];
        let mut marks = [String::new(), String::new(), String::new()];
        let mut texts = String::new();
        for happening in &lane.happenings {
            let Some(x) = x_of(frame, happening.tick) else {
                continue;
            };
            let width = happening.text.chars().count() as f64 * CHAR;
            // To the left of the mark if there is no room.
            let start = if x + 5.0 + width > right {
                x - 5.0 - width
            } else {
                x + 5.0
            };
            let (from, to) = (start.min(x), (start + width).max(x));
            let is_free = |end: &f64| happening.text.is_empty() || *end <= from;
            let row = rows.iter().position(is_free).unwrap_or(rows.len());
            if row == rows.len() {
                rows.push(0.0);
            }
            rows[row] = to + CHAR;
            let top = y + row as f64 * ROW;
            let (kind, class) = match happening.mark {
                Mark::Same => (0, ""),
                Mark::Gone => (1, "gone"),
                Mark::New => (2, "fresh"),
            };
            if happening.mark != Mark::Same {
                let _ = write!(
                    texts,
                    r#"<rect class="differs" x="{}" y="{}" width="{}" height="{}"/>"#,
                    n(from - 3.0),
                    n(top - 1.0),
                    n(to - from + 6.0),
                    n(MARK + 2.0),
                );
            }
            let _ = write!(marks[kind], "M{} {}v{}", n(x), n(top), n(MARK));
            if !happening.text.is_empty() {
                text(&mut texts, start, top + 11.0, class, &happening.text);
            }
        }
        body.push_str(&texts);
        for (d, class) in marks.iter().zip(["new", "gone-line", "fresh-line"]) {
            if !d.is_empty() {
                let _ = write!(body, r#"<path class="{class}" d="{d}"/>"#);
            }
        }
        let sub = if lane.sub.is_empty() { 0.0 } else { FONT };
        y += (rows.len() as f64 * ROW).max(ROW + sub) + PAD;
    }
    y
}

/// The letters of places, from left to right. None covers another.
pub(super) fn letters<'a>(
    body: &mut String,
    frame: &Frame,
    places: impl Iterator<Item = (&'a char, &'a Tick)>,
    y: f64,
) {
    let mut free = f64::NEG_INFINITY;
    for (letter, tick) in places {
        let Some(x) = x_of(frame, *tick) else {
            continue;
        };
        let x = x.max(free);
        log::number(body, "", x, y, letter);
        free = x + 2.0 * RADIUS + 1.0;
    }
}

#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn x_of(frame: &Frame, tick: Tick) -> Option<f64> {
    let column = column_of(frame.columns, tick)?;
    Some(frame.plot_x + column as f64 * frame.column_width)
}
