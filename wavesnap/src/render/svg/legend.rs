//! What an image says above its plots: what colors, heights and short arrows mean. It only has what is in the picture and has
//! no name there, and each entry looks as it does in the picture.

use std::fmt::Write as _;
use std::iter;

use super::arrows::{self, Arrows, arrow};
use super::states::{self, LOW};
use super::{CHAR, FONT, MARGIN, PAD, Path, PlotSpec, Plots, n, text};
use crate::render::arrows::common_name;
use crate::render::log::Entry as LogEntry;
use crate::render::markers::Tone;
use crate::render::plot::Picture;
use crate::render::states::Level;

/// The width of what stands in front of a text, and from there to the text.
const WIDTH: f64 = 20.0;
const TO_TEXT: f64 = 6.0;
/// The height of a state with the highest level.
const HEIGHT: f64 = 12.0;

enum Sign {
    Line(&'static str),
    Area(&'static str),
    /// An area of each recording.
    Areas,
    Height(Level),
    Arrow,
    /// Only a name for those that follow.
    None,
}

impl Sign {
    fn width(&self) -> f64 {
        match self {
            Sign::Arrow => 8.0 + TO_TEXT,
            Sign::None => 0.0,
            _ => WIDTH + TO_TEXT,
        }
    }

    fn draw(&self, body: &mut String, x: f64, y: f64) {
        let bottom = y + FONT - 1.0;
        let _ = match self {
            Sign::Line(class) => {
                let (mid, to) = (n(y + FONT * 0.45), n(x + WIDTH));
                write!(body, r#"<path class="{class}" d="M{} {mid}H{to}"/>"#, n(x))
            }
            Sign::Area(class) => write!(
                body,
                r#"<rect class="{class}" x="{}" y="{}" width="{WIDTH}" height="{FONT}"/>"#,
                n(x),
                n(y),
            ),
            Sign::Areas => {
                for (class, x) in [("differs gone", x), ("differs", x + WIDTH / 2.0)] {
                    let _ = write!(
                        body,
                        r#"<rect class="{class}" x="{}" y="{}" width="{}" height="{FONT}"/>"#,
                        n(x),
                        n(y),
                        n(WIDTH / 2.0),
                    );
                }
                Ok(())
            }
            Sign::Height(level) => {
                let height = level.height(LOW, HEIGHT);
                let to = n(x + WIDTH);
                let _ = write!(
                    body,
                    r#"<path class="grid" d="M{} {}H{to}"/>"#,
                    n(x),
                    n(bottom - 0.5),
                );
                if height > 0.0 {
                    write!(
                        body,
                        r#"<path class="level" d="M{x} {}H{to}V{}H{x}Z"/>"#,
                        n(bottom - height),
                        n(bottom),
                        x = n(x),
                    )
                } else {
                    Ok(())
                }
            }
            Sign::Arrow => {
                arrow(body, x + 4.0, [bottom, y - 2.0], Tone::Same, false, &[]);
                Ok(())
            }
            Sign::None => Ok(()),
        };
    }
}

type Entry = (Sign, String);

/// Lines of entries.
pub(super) struct Legend {
    lines: Vec<Vec<Entry>>,
    has_heights: bool,
    has_arrows: bool,
}

impl Legend {
    /// `has_two`: recordings.
    pub(super) fn new(picture: &Picture, tracks: &[Plots], arrows: &Arrows, has_two: bool) -> Self {
        let mut lines = heights(tracks);
        let has_heights = !lines.is_empty();
        let mut others = Vec::new();
        let is_short = arrows.placed.iter().any(|arrow| arrow.from.is_none());
        if let Some(name) = common_name(&picture.arrows).filter(|_| is_short) {
            others.push((Sign::Arrow, name.to_owned()));
        }
        if has_two {
            others.extend(colors(picture, tracks));
        }
        match &mut lines[..] {
            [line] => line.extend(others),
            _ if others.is_empty() => {}
            _ => lines.push(others),
        }
        Self {
            lines,
            has_heights,
            has_arrows: !arrows.placed.is_empty(),
        }
    }

    pub(super) fn styles(&self) -> String {
        let heights = if self.has_heights { states::LEVELS } else { "" };
        let arrows = if self.has_arrows { arrows::STYLES } else { "" };
        format!("{heights}{arrows}")
    }

    /// Returns the y below it.
    #[allow(clippy::cast_precision_loss, reason = "short words")]
    pub(super) fn draw(&self, body: &mut String, [start, y]: [f64; 2], width: f64) -> f64 {
        let mut y = y;
        for line in &self.lines {
            let mut x = start;
            for (sign, meaning) in line {
                let chars = meaning.chars().count() as f64;
                if x + sign.width() + chars * CHAR > width - MARGIN && x > start {
                    (x, y) = (start, y + FONT + PAD);
                }
                sign.draw(body, x, y);
                text(body, x + sign.width(), y + FONT * 0.8, "muted", meaning);
                x += sign.width() + (chars + 1.0) * CHAR + 12.0;
            }
            y += FONT + PAD;
        }
        y
    }
}

/// The heights of states, a line for each list of them. Of several, each has the names of its signals in front.
fn heights(tracks: &[Plots]) -> Vec<Vec<Entry>> {
    type List<'a> = (&'a [Box<str>], Vec<&'a str>, Vec<Level>);
    let mut lists: Vec<List> = Vec::new();
    for (track, specs) in tracks {
        let strips = specs.iter().filter_map(|spec| spec.band.as_ref());
        let states = strips.flat_map(|band| band.strips.iter().flat_map(|(states, _)| states));
        let levels: Vec<Level> = states.filter_map(|state| state.level).collect();
        if levels.is_empty() {
            continue;
        }
        let i = (lists
            .iter()
            .position(|(names, ..)| **names == *track.levels))
        .unwrap_or_else(|| {
            lists.push((&track.levels, Vec::new(), Vec::new()));
            lists.len() - 1
        });
        lists[i].1.push(&track.label);
        lists[i].2.extend(levels);
    }
    let has_names = lists.len() > 1;
    (lists.into_iter())
        .map(|(names, signals, mut levels)| {
            levels.sort_by_key(|level| std::cmp::Reverse(level.index));
            levels.dedup();
            let heading = has_names.then(|| (Sign::None, signals.join(", ")));
            let entries = (levels.into_iter())
                .map(|level| (Sign::Height(level), names[level.index].to_string()));
            heading.into_iter().chain(entries).collect()
        })
        .collect()
}

/// What the colors of two recordings mean.
fn colors(picture: &Picture, tracks: &[Plots]) -> Vec<Entry> {
    let sides = &picture.sides;
    let specs = || tracks.iter().flat_map(|(_, specs)| specs);
    let has_curves = specs().any(|spec| spec.band.is_none()) || !picture.paths.is_empty();
    // Of heights in one strip, the areas have the colors.
    let has_areas = specs().any(|spec| matches!(&spec.band, Some(band) if band.is_one()));
    // Each of two strips has its name and its color.
    let has_names = specs().any(|spec| matches!(&spec.band, Some(band) if band.count() == 2));
    let fails = specs().any(|spec| {
        let mut all = iter::once(spec).chain(&spec.references);
        all.any(|spec| !spec.fails.is_empty() || spec.rest.is_some() || spec.is_alone())
    }) || picture.log.iter().any(LogEntry::differs)
        || picture.paths.iter().any(Path::has_failures);
    let [old, new] = sides.names();
    let (same, tolerance) = if sides.are_named() {
        ("both agree", "tolerance")
    } else {
        ("unchanged", "accepted ± tolerance")
    };
    let mut entries = Vec::new();
    if sides.are_named() && !fails {
        entries.push((Sign::Line("new"), format!("{old} and {new} agree")));
    } else if has_curves || !has_names && !has_areas {
        let lines = [("gone-line", old), ("fresh-line", new), ("new", same)];
        entries.extend(lines.map(|(class, text)| (Sign::Line(class), text.to_owned())));
    } else if has_areas {
        let areas = [("level gone", old), ("level fresh", new), ("level", same)];
        entries.extend(areas.map(|(class, text)| (Sign::Area(class), text.to_owned())));
    }
    if fails {
        let sign = if has_curves || !has_names || sides.are_named() {
            Sign::Area("differs")
        } else {
            Sign::Areas
        };
        entries.push((sign, sides.fails().to_owned()));
    }
    let has_tolerance =
        specs().any(PlotSpec::has_tolerance) || picture.paths.iter().any(Path::has_tolerance);
    if has_tolerance {
        entries.push((Sign::Area("tolerance"), tolerance.to_owned()));
    }
    entries
}
