//! Markers and rulers on a path: a marker is a place, and a ruler the stretch between two events, with its time.

use super::{Detail, Path, Point, distance, to_line};
use crate::render::markers::{Marker, Measure, Tone};

/// Two stretches this close to each other, in pixels, are in the same place.
const NEAR: f64 = 3.0;
/// The distance of the points of a stretch that are compared, and how many of them there are at most.
const STEP: f64 = 3.0;
const MOST_POINTS: usize = 4_000;
/// So many times of a ruler are on the path at most. The others are in a line below.
const MOST_TEXTS: usize = 12;
const MOST_LISTED: usize = 20;

/// A marker or a ruler.
pub(in crate::render) struct Mark {
    label: String,
    /// Where a marker is, in the order of time.
    pub(in crate::render) places: Vec<(Tone, Point)>,
    /// The stretches of a ruler: what both have in common, and what only one has.
    pub(in crate::render) stretches: Vec<(Tone, Vec<Point>)>,
    /// The first and the last place of each measurement.
    pub(in crate::render) ends: Vec<(Tone, Point)>,
    pub(in crate::render) texts: Vec<Text>,
}

/// What is next to a mark.
pub(in crate::render) struct Text {
    /// Where there could be room for it, the best place first, and which recording is there.
    pub(in crate::render) near: Vec<(Tone, Point)>,
    pub(in crate::render) parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::render) struct Part {
    /// Which recording it is from.
    pub(in crate::render) tone: Tone,
    pub(in crate::render) text: String,
    /// If there is nothing of the other recording next to it: with the unit.
    pub(in crate::render) alone: String,
}

impl Part {
    fn new(tone: Tone, text: &str) -> Self {
        Self {
            tone,
            text: text.to_owned(),
            alone: text.to_owned(),
        }
    }
}

/// An occurrence, and whether it is from the accepted recording.
type One<'m> = (Tone, &'m Measure, bool);

/// All occurrences: what both have once, then pairs of an accepted and a new one, if there are as many.
fn occurrences(marker: &Marker) -> Vec<Vec<One<'_>>> {
    let of = |tone: Tone| {
        let runs = marker.runs.iter().filter(move |run| run.tone == tone);
        runs.flat_map(|run| &run.measures)
    };
    let (gone, fresh): (Vec<&Measure>, Vec<&Measure>) =
        (of(Tone::Gone).collect(), of(Tone::Fresh).collect());
    let same = of(Tone::Same).map(|m| vec![(Tone::Same, m, false)]);
    let mut all: Vec<Vec<One>> = same.collect();
    if gone.len() == fresh.len() {
        all.extend(gone.into_iter().zip(fresh).map(|(old, new)| {
            if old.is_shared && old.stretch == new.stretch {
                vec![(Tone::Same, new, false)]
            } else {
                vec![(Tone::Gone, old, true), (Tone::Fresh, new, false)]
            }
        }));
    } else {
        let tone = |m: &Measure, own| if m.is_shared { Tone::Same } else { own };
        let gone = gone.into_iter().filter(|m| !m.is_shared);
        all.extend(gone.map(|m| vec![(Tone::Gone, m, true)]));
        all.extend((fresh.into_iter()).map(|m| vec![(tone(m, Tone::Fresh), m, false)]));
    }
    all.sort_by_key(|each| each[0].1.stretch.ticks.start);
    all
}

impl Path<'_> {
    /// The markers and rulers that occur, as they are on the path.
    pub(in crate::render) fn marks(&self, markers: &[Marker]) -> Vec<Mark> {
        let marks = markers.iter().map(|marker| self.mark(marker));
        marks
            .filter(|mark| !(mark.places.is_empty() && mark.ends.is_empty()))
            .collect()
    }

    fn mark(&self, marker: &Marker) -> Mark {
        let all = occurrences(marker);
        // If only one recording has it at all, its name has that color.
        let is_all = |tone| all.iter().flatten().all(|(own, ..)| *own == tone);
        let tone = [Tone::Gone, Tone::Fresh]
            .into_iter()
            .find(|tone| is_all(*tone));
        let name = Part::new(tone.unwrap_or(Tone::Same), &marker.label);
        let mut mark = Mark {
            label: marker.label.clone(),
            places: Vec::new(),
            stretches: Vec::new(),
            ends: Vec::new(),
            texts: Vec::new(),
        };
        if marker.is_point {
            let places = all.iter().flat_map(|each| each.iter().rev());
            let places = places.filter_map(|(tone, measure, is_old)| {
                Some((*tone, self.at(measure.stretch.ticks.start, *is_old)?))
            });
            mark.places = places.collect();
            if !mark.places.is_empty() {
                mark.texts.push(Text {
                    near: mark.places.clone(),
                    parts: vec![name],
                });
            }
            return mark;
        }
        let mut stretches = Vec::new();
        for (i, each) in all.iter().enumerate() {
            let (mut near, mut parts) = (Vec::new(), Vec::new());
            for (tone, measure, is_old) in each {
                let stretch = self.stretch(&measure.stretch.ticks, *is_old);
                let ends = [stretch.first(), stretch.last()].into_iter().flatten();
                mark.ends.extend(ends.map(|end| (*tone, *end)));
                // Next to the new one, if there is one.
                let own = middle(&stretch).into_iter().map(|place| (*tone, place));
                near.splice(0..0, own);
                // The unit is written once.
                let is_first = *is_old && each.len() == 2;
                parts.push(Part {
                    alone: measure.time.clone(),
                    ..Part::new(
                        *tone,
                        if is_first {
                            &measure.number
                        } else {
                            &measure.time
                        },
                    )
                });
                stretches.push((*tone, stretch));
            }
            if let [old, new] = &mut parts[..]
                && old.alone == new.alone
            {
                new.tone = Tone::Same;
                parts.remove(0);
            }
            parts.splice(0..0, (i == 0).then(|| name.clone()));
            mark.texts.push(Text { near, parts });
        }
        mark.stretches = parted(&stretches);
        mark
    }

    /// The points between two events.
    fn stretch(&self, ticks: &std::ops::Range<crate::Tick>, is_old: bool) -> Vec<Point> {
        let course = &self.main;
        let points = if is_old { &course.old } else { &course.new };
        let from = course.ticks.partition_point(|t| *t <= ticks.start).max(1) - 1;
        let to = course.ticks.partition_point(|t| *t <= ticks.end);
        // There are none if its signals never have a value.
        let points = points.get(from..to.max(from + 1)).unwrap_or_default();
        let points: Vec<Point> = points.iter().flatten().copied().collect();
        let kept = super::simplified(&points, Detail::IMAGE.thin).into_iter();
        kept.map(|i| points[i]).collect()
    }
}

impl Mark {
    pub(in crate::render) fn tones(&self) -> impl Iterator<Item = Tone> {
        let all = self.places.iter().chain(&self.ends);
        all.map(|(tone, _)| *tone)
    }

    /// What had no room on the path, as a line below it. `is_missing`: whether the text at this position is.
    pub(in crate::render) fn rest(&self, is_missing: impl Fn(usize) -> bool) -> Option<String> {
        let missing = self
            .texts
            .iter()
            .enumerate()
            .filter(|(i, _)| is_missing(*i));
        let texts: Vec<String> = missing
            .map(|(_, text)| {
                let times = text.parts.iter().filter(|part| part.text != self.label);
                let times: Vec<&str> = times.map(|part| part.text.as_str()).collect();
                times.join(" → ")
            })
            .collect();
        let count = texts.len();
        let mut shown: Vec<String> = texts.into_iter().take(MOST_LISTED).collect();
        shown.retain(|text| !text.is_empty());
        if count > MOST_LISTED {
            shown.push(format!("and {} more", count - MOST_LISTED));
        }
        match (count, shown.is_empty()) {
            (0, _) => None,
            (_, true) => Some(self.label.clone()),
            _ => Some(format!("{}: {}", self.label, shown.join(", "))),
        }
    }

    /// Whether a text is tried at all: many of them are easier to read in a line.
    pub(in crate::render) fn has_few(&self) -> bool {
        self.texts.len() <= MOST_TEXTS
    }
}

/// Places for a text next to a stretch: in the middle, then closer to its ends.
fn middle(points: &[Point]) -> Vec<Point> {
    let length: f64 = points.windows(2).map(|e| distance(e[0], e[1])).sum();
    let at = |part: f64| {
        let mut left = length * part;
        for ends in points.windows(2) {
            let own = distance(ends[0], ends[1]);
            if left <= own && own > 0.0 {
                return Some(between(ends[0], ends[1], left / own));
            }
            left -= own;
        }
        points.last().copied()
    };
    [0.5, 0.35, 0.65, 0.2, 0.8, 0.0, 1.0]
        .into_iter()
        .filter_map(at)
        .collect()
}

fn between(a: Point, b: Point, part: f64) -> Point {
    (a.0 + part * (b.0 - a.0), a.1 + part * (b.1 - a.1))
}

/// Of stretches that only one recording has, what both have in common is the same.
fn parted(stretches: &[(Tone, Vec<Point>)]) -> Vec<(Tone, Vec<Point>)> {
    let of = |tone: Tone| -> Vec<&Vec<Point>> {
        let own = stretches.iter().filter(|(own, _)| *own == tone);
        own.map(|(_, points)| points).collect()
    };
    let (gone, fresh) = (of(Tone::Gone), of(Tone::Fresh));
    let mut out: Vec<(Tone, Vec<Point>)> = (of(Tone::Same).into_iter())
        .map(|points| (Tone::Same, points.clone()))
        .collect();
    for (tone, own, others) in [(Tone::Fresh, &fresh, &gone), (Tone::Gone, &gone, &fresh)] {
        for points in own {
            let points = dense(points);
            let is_common = |point: &Point| {
                let ends = others.iter().flat_map(|other| other.windows(2));
                let mut ends = ends.map(|ends| to_line(*point, ends[0], ends[1]));
                ends.any(|distance| distance <= NEAR)
            };
            let common: Vec<bool> = points.iter().map(is_common).collect();
            let mut start = 0;
            for run in common.chunk_by(|a, b| a == b) {
                let end = (start + run.len()).min(points.len() - 1);
                let part = points[start..=end].to_vec();
                match (run[0], tone) {
                    // The new one has it already.
                    (true, Tone::Gone) => {}
                    (true, _) => out.push((Tone::Same, part)),
                    (false, tone) => out.push((tone, part)),
                }
                start += run.len();
            }
        }
    }
    out
}

/// The same line with points that aren't far apart.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a few thousand points"
)]
fn dense(points: &[Point]) -> Vec<Point> {
    let length: f64 = points.windows(2).map(|e| distance(e[0], e[1])).sum();
    let step = STEP.max(length / MOST_POINTS as f64);
    let mut out: Vec<Point> = points.first().copied().into_iter().collect();
    for ends in points.windows(2) {
        let count = (distance(ends[0], ends[1]) / step).ceil().max(1.0) as usize;
        let parts = (1..=count).map(|i| between(ends[0], ends[1], i as f64 / count as f64));
        out.extend(parts);
    }
    out
}
