//! [Arrows](crate::render::arrows) between the rows of an image.

use std::fmt::Write as _;

use super::markers::{Rect, line_around};
use super::slant::{self, Classes};
use super::{CHAR, FONT, PAD, PlotSpec, n, plot_height, text};
use crate::render::arrows::{Placed, Room, common_name, place};
use crate::render::layout::Column;
use crate::render::markers::Tone;
use crate::render::plot::{Picture, column_of};

/// Above a row with an arrow.
const GAP: f64 = 14.0;
/// How far a short arrow goes beyond its row.
const BEYOND: f64 = 9.0;
/// Size of a head.
const HEAD: f64 = 7.0;
const HALF: f64 = 4.0;

pub(super) const STYLES: &str = "\
.wavesnap .event{fill:none;stroke:var(--ws-fg);stroke-width:1.3}.wavesnap .event.gone{fill:none;stroke:var(--ws-gone);stroke-dasharray:4 3}.wavesnap.named .event.gone{stroke-dasharray:none}\
.wavesnap .event.fresh{fill:none;stroke:var(--ws-fresh)}.wavesnap .around{fill:none;stroke:var(--ws-bg);stroke-width:5}\
.wavesnap .tip{fill:var(--ws-fg)}.wavesnap .tip.gone{fill:var(--ws-gone)}.wavesnap .tip.fresh{fill:var(--ws-fresh)}";

/// The top and the bottom of a row: of all plots, of the accepted one, and of the new one.
pub(super) struct Edges {
    all: [f64; 2],
    old: [f64; 2],
    new: [f64; 2],
    /// Whether it starts with a strip, and not with curves.
    is_strip: bool,
}

impl Edges {
    /// `specs` with the y where each of them starts.
    pub(super) fn of(specs: &[PlotSpec], tops: &[f64]) -> Option<Self> {
        let edges = |spec: &PlotSpec, top: f64, is_old: bool| match &spec.band {
            Some(band) => band.edges(is_old).map(|y| top + PAD + y),
            None => [top + PAD, top + PAD + plot_height(spec)],
        };
        let all = || specs.iter().zip(tops.iter().copied());
        let (first, last) = (all().next()?, all().next_back()?);
        let [old, new] = [edges(first.0, first.1, true), edges(last.0, last.1, false)];
        Some(Self {
            all: [old[0], new[1]],
            old,
            new,
            is_strip: first.0.band.is_some(),
        })
    }

    fn get(&self, tone: Tone) -> [f64; 2] {
        match tone {
            Tone::Same => self.all,
            Tone::Gone => self.old,
            Tone::Fresh => self.new,
        }
    }

    /// From where to where a short arrow goes: from its strip to above all of them. In front of a curve, it would cover it.
    fn short(&self, tone: Tone) -> [f64; 2] {
        let [top, _] = self.all;
        let [_, bottom] = if tone == Tone::Fresh {
            self.new
        } else {
            self.old
        };
        [if self.is_strip { bottom } else { top }, top - BEYOND]
    }
}

/// All arrows of an image that there is room for.
pub(super) struct Arrows<'a> {
    pub(super) placed: Vec<Placed<'a>>,
    pub(super) hidden: usize,
    room: Room,
}

impl<'a> Arrows<'a> {
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    pub(super) fn new(
        picture: &'a Picture,
        columns: &[Column],
        column_width: f64,
        [plot_x, width]: [f64; 2],
    ) -> Self {
        let room = Room {
            least: 2.0 * HALF,
            next_to: 7.0,
            char: CHAR,
            ends: [plot_x, width - 2.0],
            edges: [plot_x, plot_x + columns.len() as f64 * column_width],
            is_short_below: false,
            has_corners: false,
        };
        let common = common_name(&picture.arrows);
        let (placed, hidden) = place(
            &picture.arrows,
            |path| picture.row_of(path),
            |tick| column_of(columns, tick).map(|i| plot_x + i as f64 * column_width),
            |arrow| {
                let is_told = arrow.from.is_none() && common.is_some();
                (!is_told).then(|| arrow.name.clone())
            },
            &room,
        );
        Self {
            placed,
            hidden,
            room,
        }
    }

    /// Room above a row, or below the last one.
    pub(super) fn gap(&self, row: usize) -> f64 {
        let has_one = (self.placed.iter()).any(|arrow| arrow.gaps(&self.room).contains(&row));
        if has_one { GAP } else { 0.0 }
    }

    /// Draws them, and returns where their names are.
    pub(super) fn draw(
        &self,
        body: &mut String,
        rows: &[Option<Edges>],
        taken: &[Rect],
    ) -> Vec<Rect> {
        let (mut around, mut lines) = (String::new(), String::new());
        let mut names = Vec::new();
        for placed in &self.placed {
            let (tone, x) = (placed.arrow.tone, placed.x);
            let Some(target) = &rows[placed.to] else {
                continue;
            };
            let [top, bottom] = target.get(tone);
            let source = placed.from.and_then(|i| Some((i, rows[i].as_ref()?)));
            // From where to where, and the baseline of the name, which is never on a strip.
            let (ends, base) = match source {
                Some((i, from)) if i > placed.to => {
                    let ends = [from.get(tone)[0], bottom + 1.0];
                    (ends, target.all[1] + GAP + PAD - 2.0)
                }
                Some((_, from)) => ([from.get(tone)[1], top - 1.0], target.all[0] - 6.0),
                None => (target.short(tone), target.all[0] - 2.0),
            };
            if placed.is_lost || placed.end - x > 0.05 {
                let next = source.and_then(|(i, _)| {
                    let next = if i > placed.to { i - 1 } else { i + 1 };
                    rows[next].as_ref().filter(|_| placed.is_lost)
                });
                let (ends, base) = match next {
                    Some(next) if ends[1] < ends[0] => {
                        let middle = f64::midpoint(ends[0], next.all[1]);
                        ([ends[0], middle], next.all[1] + GAP + PAD - 2.0)
                    }
                    Some(next) => {
                        let middle = f64::midpoint(ends[0], next.all[0]);
                        ([ends[0], middle], next.all[0] - 6.0)
                    }
                    None if placed.is_lost => ([ends[1]; 2], base),
                    None => (ends, base),
                };
                let [from, to] = [[x, ends[0]], [placed.end, ends[1]]];
                let line = slant::line(from, to, taken);
                let _ = write!(around, r#"<path class="around" d="{line}"/>"#);
                slanted(&mut lines, [from, to], placed, taken);
                names.extend(name(&mut lines, placed, base));
                continue;
            }
            // Nothing is between its own strip and a short arrow, except if that is the lower one.
            if source.is_some() || (target.is_strip && tone == Tone::Fresh) {
                let end = if source.is_some() {
                    ends[0]
                } else {
                    target.new[0]
                };
                let line = line_around(x, end.min(ends[1]), end.max(ends[1]), taken);
                let _ = write!(around, r#"<path class="around" d="{line}"/>"#);
            }
            arrow(&mut lines, x, ends, tone, source.is_some(), taken);
            names.extend(name(&mut lines, placed, base));
        }
        body.push_str(&around);
        body.push_str(&lines);
        names
    }
}

/// The name of an arrow on its baseline. Returns where it is.
#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn name(body: &mut String, placed: &Placed, base: f64) -> Option<Rect> {
    let (start, name) = placed.name.as_ref()?;
    let class = class_of(placed.arrow.tone).trim_start();
    text(body, *start, base, class, name);
    let end = start + name.chars().count() as f64 * CHAR;
    Some(Rect {
        x: (*start, end),
        y: (base - FONT, base + 3.0),
    })
}

/// An arrow of a message that takes time, or the cross of one that never arrives.
fn slanted(body: &mut String, [from, to]: [[f64; 2]; 2], placed: &Placed, taken: &[Rect]) {
    let tone = placed.arrow.tone;
    let (line, head) = (
        format!("event{}", class_of(tone)),
        format!("tip{}", class_of(tone)),
    );
    let classes = Classes {
        line: &line,
        head: &head,
    };
    if placed.is_lost {
        slant::lost(body, &classes, from, to, taken);
    } else {
        slant::arrow(body, &classes, from, to, taken);
    }
    // One from outside is only a cross.
    if placed.from.is_some() {
        let _ = write!(
            body,
            r#"<circle class="{head}" cx="{}" cy="{}" r="3"/>"#,
            n(from[0]),
            n(from[1]),
        );
    }
}

fn class_of(tone: Tone) -> &'static str {
    match tone {
        Tone::Same => "",
        Tone::Gone => " gone",
        Tone::Fresh => " fresh",
    }
}

/// An arrow up or down. One that `has_start` has a dot there.
pub(super) fn arrow(
    body: &mut String,
    x: f64,
    [from, to]: [f64; 2],
    tone: Tone,
    has_start: bool,
    taken: &[Rect],
) {
    let class = class_of(tone);
    let neck = if to < from { to + HEAD } else { to - HEAD };
    let line = line_around(x, from.min(neck), from.max(neck), taken);
    let _ = write!(body, r#"<path class="event{class}" d="{line}"/>"#);
    let _ = write!(
        body,
        r#"<path class="tip{class}" d="M{} {}L{} {}H{}Z"/>"#,
        n(x),
        n(to),
        n(x - HALF),
        n(neck),
        n(x + HALF),
    );
    if has_start {
        let _ = write!(
            body,
            r#"<circle class="tip{class}" cx="{}" cy="{}" r="3"/>"#,
            n(x),
            n(from),
        );
    }
}
