//! Very many messages, such as cyclic telegrams: an overview over time, and sequence diagrams of what is
//! unusual.
//!
//! The overview is a [`Picture`] of recordings that are made from the messages: a curve for the time since
//! the last message of a kind, which has a peak where one is missing, and one for each field. So both
//! renderers and pictures of differences work as for any other signal. The sequence diagrams are
//! [parts](Grid::part) of the whole one.

use std::collections::HashSet;
use std::ops::Range;

use super::names::Names;
use super::plot::{Picture, TimeLabels, last_lines, nice_step, value_text};
use super::sides::Sides;
use super::summary::{Visible, not_in_picture, summary};
use super::svg::MAX_LABEL;
use super::table::{Grid, Mark, Side, Window};
use super::{Document, Drawing, TermOptions, svg, term};
use crate::diff::{Diff, LogDiff, MessageDiff, field_tolerance};
use crate::recording::Recording;
use crate::recording::builder::RecordingBuilder;
use crate::review::mark;
use crate::signal::{Deviation, Kind, SignalDecl, SignalId, SignalPath};
use crate::time::Tick;
use crate::value::Value;
use crate::view::{Interpolation, Plot, Radix, View};

/// Up to so many messages have an arrow each.
const FEW: usize = 100;
/// So many of a kind are often. The others are written down.
const OFTEN: usize = 20;
/// The recordings of the overview have at most this many ticks. If there are more, several are one.
const MOST_TICKS: u64 = 100_000;
/// Rows at both ends of a sequence diagram, if there are too many.
const ROWS_AT_ENDS: usize = 6;
const MAX_ROWS: usize = 20;
/// What takes less than this part of the recording is easily missed.
const MIN_SHARE: u64 = 200;
/// Of the log entries in it, so many are shown in any case.
const MAX_LOG: usize = 3;

/// Messages with the same name between the same participants.
struct Flow {
    from: Box<str>,
    to: Box<str>,
    name: Box<str>,
    /// Positions in the accepted and in the new recording.
    messages: [Vec<usize>; 2],
    /// The usual time from one to the next, if there is one.
    usual: Option<u64>,
    /// Whether any of them doesn't arrive at once.
    takes_time: bool,
}

impl Flow {
    fn is_often(&self) -> bool {
        self.messages.iter().any(|messages| messages.len() >= OFTEN)
    }

    fn pair(&self) -> [Box<str>; 2] {
        pair(&self.from, &self.to)
    }
}

/// Two participants, whoever sends.
fn pair(a: &str, b: &str) -> [Box<str>; 2] {
    if a <= b {
        [a.into(), b.into()]
    } else {
        [b.into(), a.into()]
    }
}

/// The usual distance, if three of four are at most half of it away from it.
fn usual(ticks: &[u64]) -> Option<u64> {
    if ticks.len() < OFTEN {
        return None;
    }
    let mut gaps: Vec<u64> = ticks.windows(2).map(|pair| pair[1] - pair[0]).collect();
    gaps.sort_unstable();
    let usual = gaps[gaps.len() / 2];
    let near = gaps
        .iter()
        .filter(|gap| gap.abs_diff(usual) * 2 <= usual)
        .count();
    (usual > 0 && near * 4 >= gaps.len() * 3).then_some(usual)
}

/// Where something is unusual.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    ticks: Range<u64>,
    /// Who is concerned.
    pairs: Vec<[Box<str>; 2]>,
    /// The usual time between messages there.
    usual: u64,
}

impl Place {
    /// With some messages before and after it.
    fn around(&self) -> Range<u64> {
        let from = self.ticks.start.saturating_sub(self.usual * 8 / 5);
        from..self.ticks.end.saturating_add(self.usual * 7 / 5 + 1)
    }

    fn len(&self) -> u64 {
        self.ticks.end - self.ticks.start
    }
}

/// Something that happened, above the time axis.
pub(super) struct Happening {
    pub(super) tick: Tick,
    pub(super) mark: Mark,
    /// Empty for messages that occur often.
    pub(super) text: String,
}

/// A row of them.
pub(super) struct Lane {
    pub(super) label: String,
    pub(super) sub: String,
    pub(super) happenings: Vec<Happening>,
}

/// A part of the sequence diagram.
pub(super) struct Part {
    pub(super) letter: char,
    /// Where the letter stands on the axis of the overview.
    pub(super) tick: Tick,
    /// Which ticks of the recording it shows.
    pub(super) ticks: Range<Tick>,
    pub(super) grid: Grid,
}

/// What the overview has in addition to curves.
pub(super) struct Extras {
    /// They stand below so many tracks.
    pub(super) after: usize,
    pub(super) lanes: Vec<Lane>,
    /// The sequence diagrams of where something is unusual.
    pub(super) parts: Vec<Part>,
    /// How many ticks of the recording are one of the overview.
    pub(super) step: u64,
}

pub(super) struct Traffic<'a> {
    old: Option<(&'a Recording, &'a Diff)>,
    new: &'a Recording,
    view: &'a View,
    sides: Vec<Side<'a>>,
    flows: Vec<Flow>,
    step: u64,
    /// The recordings with the curves, the accepted one first, and how they differ.
    curves: Vec<Recording>,
    diff: Option<Diff>,
    /// Shows all curves that say something.
    plot: View,
}

impl<'a> Traffic<'a> {
    /// `None` if there are few messages, or none with a usual cycle: then each has its arrow.
    pub(super) fn of(
        old: Option<(&'a Recording, &'a Diff)>,
        new: &'a Recording,
        view: &'a View,
    ) -> Option<Self> {
        let recordings: Vec<&Recording> =
            old.map(|(old, _)| old).into_iter().chain([new]).collect();
        if recordings.iter().all(|w| w.messages().len() <= FEW) {
            return None;
        }
        if super::Kind::of(view, &recordings) != super::Kind::Diagram {
            return None;
        }
        let end = recordings.iter().map(|w| w.end()).max()?;
        let sides: Vec<Side> = (recordings.iter())
            .map(|w| Side::new(w, view, end).with_arrivals(&recordings))
            .collect();
        if sides.iter().any(|side| !side.has_only_messages()) {
            return None;
        }
        let mut flows = flows(&sides);
        let count = |k: usize| -> usize { flows.iter().map(|flow| flow.messages[k].len()).sum() };
        flows.iter().find(|flow| flow.usual.is_some())?;
        if count(0).max(count(1)) <= FEW {
            return None;
        }
        // Those with a curve first, each group in the order in which they occur.
        flows.sort_by_key(|flow| flow.usual.is_none());
        // Round, so that the times on the axis are as well.
        let step = nice_step(end.0.div_ceil(MOST_TICKS));
        let lengths = lengths(new, &flows);
        let first = usize::from(old.is_none());
        let curves: Vec<Recording> = (recordings.iter().zip(first..))
            .map(|(w, k)| curves(w, &flows, k, &lengths, step, end))
            .collect();
        let diff = old.map(|_| crate::diff(&curves[0], &curves[1]));
        let plot = plot(&curves, &flows, view, &recordings);
        Some(Self {
            old,
            new,
            view,
            sides,
            flows,
            step,
            curves,
            diff,
            plot,
        })
    }

    pub(super) fn image(&self) -> Document {
        // If the recordings have names, one also wants to see what agrees.
        let picture = self.picture(self.view.names.is_some());
        let is_alone = self.old.is_none();
        let mark = is_alone.then(|| mark(self.new));
        Document::new("svg", svg::draw(&picture, mark.as_deref()))
    }

    pub(super) fn terminal(&self, opts: &TermOptions) -> Drawing {
        let picture = self.picture(opts.context);
        let scaled = |ticks: &Range<Tick>, by: fn(u64, u64) -> u64| {
            Tick(by(ticks.start.0, self.step))..Tick(by(ticks.end.0, self.step))
        };
        let inner = TermOptions {
            range: (opts.range.as_ref()).map(|range| scaled(range, |tick, step| tick / step)),
            ..opts.clone()
        };
        let mut drawing = term::draw(&picture, &inner);
        let end = self.end();
        let whole = |ticks: &Range<Tick>| {
            let ticks = scaled(ticks, u64::saturating_mul);
            ticks.start.min(end)..ticks.end.min(end)
        };
        drawing.columns = drawing.columns.iter().map(whole).collect();
        drawing.full = whole(&drawing.full);
        drawing.shown = whole(&drawing.shown);
        drawing
    }

    fn end(&self) -> Tick {
        let old = self.old.map_or(Tick(0), |(old, _)| old.end());
        old.max(self.new.end())
    }

    /// `context`: with the curves that are the same in both.
    pub(super) fn picture(&self, context: bool) -> Picture<'_> {
        let (Some((old, diff)), Some(curves)) = (self.old, &self.diff) else {
            let mut picture = Picture::of_recording(&self.curves[0], &self.plot);
            self.finish(&mut picture, None, true);
            return picture;
        };
        let mut picture =
            Picture::of_diff(&self.curves[0], &self.curves[1], curves, &self.plot, true);
        self.finish(&mut picture, Some((old, diff)), context);
        picture
    }

    /// Gives the tracks their names, and adds everything that isn't a curve.
    fn finish(&self, picture: &mut Picture, old: Option<(&Recording, &Diff)>, context: bool) {
        let recordings = old
            .map(|(old, _)| old)
            .into_iter()
            .chain([self.new])
            .collect();
        let names = Names::new(self.view, recordings);
        let unit = lengths(self.new, &self.flows);
        let is_same = |track: &super::plot::Track| {
            old.is_some() && (track.changed.is_none() || track.agrees())
        };
        // The time between messages is always shown: it says what the others are about.
        (picture.tracks).retain(|track| context || !is_same(track) || is_gap(&track.path));
        for track in &mut picture.tracks {
            let Some((flow, source)) = self.source(&track.path) else {
                continue;
            };
            let who = format!("{} → {}", names.short(&flow.from), names.short(&flow.to));
            let several = (self.flows.iter()).filter(|f| f.name == flow.name && f.is_often());
            let name = names.short(&flow.name);
            match source {
                Source::Field(decl) => {
                    track.label = names.signal(decl);
                    track.sub = (several.count() > 1).then_some(who);
                }
                Source::Way => {
                    track.label = format!("{name} on its way [{}]", unit.labels.unit());
                    track.sub = Some(who);
                }
                Source::Gap => {
                    track.label = format!("{name} Δ [{}]", unit.labels.unit());
                    track.sub = Some(who);
                    let usual = flow.usual.unwrap_or(1);
                    let length = usual.max(self.step);
                    track.usual = Some((unit.value(length), unit.labels.amount(length)));
                    let width = track.label.chars().count()
                        + 1
                        + track.sub.iter().map(|s| s.chars().count()).sum::<usize>();
                    let has_changed = track.changed.is_some() && !track.agrees();
                    let is_usual = !has_changed && self.gaps(flow).is_empty();
                    track.is_low = is_usual && width <= MAX_LABEL;
                }
            }
        }
        let after = picture
            .tracks
            .iter()
            .filter(|track| is_gap(&track.path))
            .count();
        let extras = Extras {
            after,
            lanes: self.lanes(old, &names),
            parts: self.parts(old),
            step: self.step,
        };
        let notes = self.notes(old);
        let title = self.view.title.as_deref().map(str::to_owned);
        picture.show_messages(title, names.legend(), notes, extras);
        picture.show_log(old, self.new);
    }

    fn recordings(&self) -> Vec<&'a Recording> {
        let old = self.old.map(|(old, _)| old);
        old.into_iter().chain([self.new]).collect()
    }

    /// The messages a curve is made from, and what it shows of them.
    fn source(&self, path: &str) -> Option<(&Flow, Source<'a>)> {
        let (flow, rest) = path.strip_prefix('f')?.split_once('.')?;
        let flow = &self.flows[flow.parse::<usize>().ok()?];
        match rest {
            GAP => return Some((flow, Source::Gap)),
            WAY => return Some((flow, Source::Way)),
            _ => {}
        }
        let field = |w: &&'a Recording| {
            w.fields()
                .iter()
                .find(|d| field_path(d) == rest && is_of(d, flow))
        };
        let mut recordings = self.recordings().into_iter().rev();
        Some((flow, Source::Field(recordings.find_map(|w| field(&w))?)))
    }

    /// Where a message is missing, in any of the recordings: from the last one before to the next one, or to
    /// the end.
    fn gaps(&self, flow: &Flow) -> Vec<Range<u64>> {
        let Some(usual) = flow.usual else {
            return Vec::new();
        };
        let mut gaps = Vec::new();
        for (k, w) in self.recordings().into_iter().enumerate() {
            let messages = &flow.messages[k + usize::from(self.old.is_none())];
            let ticks = messages.iter().map(|&i| w.messages()[i].tick.0);
            let ends = ticks.clone().skip(1).chain([w.end().0]);
            let long = ticks
                .zip(ends)
                .filter(|(from, to)| (to - from) * 2 > usual * 3);
            gaps.extend(long.map(|(from, to)| from..to));
        }
        gaps.sort_by_key(|gap| (gap.start, gap.end));
        gaps.dedup();
        gaps
    }

    /// The first and the longest gap, and in a diff, only those where something differs, and the first
    /// difference.
    fn places(&self, old: Option<(&Recording, &Diff)>) -> Vec<Place> {
        let mut all: Vec<Place> = (self.flows.iter())
            .flat_map(|flow| {
                self.gaps(flow).into_iter().map(|ticks| Place {
                    ticks,
                    pairs: vec![flow.pair()],
                    usual: flow.usual.unwrap_or(1),
                })
            })
            .collect();
        all.sort_by_key(|place| place.ticks.start);
        let mut places: Vec<Place> = Vec::new();
        for place in all {
            match places.last_mut() {
                Some(last) if place.ticks.start <= last.ticks.end + 2 * last.usual => {
                    last.ticks.end = last.ticks.end.max(place.ticks.end);
                    let new = place
                        .pairs
                        .into_iter()
                        .filter(|pair| !last.pairs.contains(pair));
                    let new: Vec<_> = new.collect();
                    last.pairs.extend(new);
                }
                _ => places.push(place),
            }
        }
        let differences = old.map_or_else(Vec::new, |(old, diff)| differences(old, self.new, diff));
        let first = differences.iter().min_by_key(|(tick, _)| *tick);
        if let Some((tick, who)) = first {
            let differs =
                |place: &Place| differences.iter().any(|(t, _)| place.around().contains(t));
            places.retain(differs);
            if !places.iter().any(|place| place.around().contains(tick)) {
                let usual = self.flows.iter().filter_map(|flow| flow.usual).min();
                places.push(Place {
                    ticks: *tick..*tick,
                    pairs: who.clone().into_iter().collect(),
                    usual: usual.unwrap_or(1),
                });
                places.sort_by_key(|place| place.ticks.start);
            }
        }
        let longest = (0..places.len()).rev().max_by_key(|&i| places[i].len());
        let is_first = |place: &Place| first.is_some_and(|(tick, _)| place.around().contains(tick));
        let mut i = 0..;
        places.retain(|place| {
            let i = i.next().expect("endless");
            i == 0 || Some(i) == longest || is_first(place)
        });
        places
    }

    fn parts(&self, old: Option<(&Recording, &Diff)>) -> Vec<Part> {
        let differences = old.map_or_else(Vec::new, |(old, diff)| differences(old, self.new, diff));
        (self.places(old).into_iter().zip('A'..))
            .map(|(place, letter)| {
                let window = self.window(&place, &differences);
                let tick = Tick(u64::midpoint(place.ticks.start, place.ticks.end) / self.step);
                let around = place.around();
                Part {
                    letter,
                    tick,
                    ticks: Tick(around.start)..Tick(around.end.min(self.end().0)),
                    grid: Grid::part(&self.sides, &window, self.view),
                }
            })
            .collect()
    }

    /// Which rows of the whole diagram are shown for a place: if there are too many, those at both ends, and
    /// around log entries and the first difference.
    fn window(&self, place: &Place, differences: &[(u64, Option<[Box<str>; 2]>)]) -> Window {
        let around = place.around();
        let mut window = Window {
            ticks: vec![around.clone()],
            pairs: place.pairs.clone(),
            usual: place.usual,
            lengths: lengths(self.new, &self.flows).labels,
        };
        let ticks = |side: &Side| side.ticks_in(&window);
        let rows: Vec<Vec<u64>> = self.sides.iter().map(ticks).collect();
        let Some(rows) = rows
            .into_iter()
            .max_by_key(Vec::len)
            .filter(|rows| rows.len() > MAX_ROWS)
        else {
            return window;
        };
        let near = |tick: u64| tick.saturating_sub(place.usual)..tick + place.usual + 1;
        let log =
            (self.new.log().iter().map(|entry| entry.tick.0)).filter(|tick| around.contains(tick));
        let first = differences
            .iter()
            .map(|(tick, _)| *tick)
            .filter(|tick| around.contains(tick));
        let mut kept = vec![
            around.start..rows[ROWS_AT_ENDS - 1] + 1,
            rows[rows.len() - ROWS_AT_ENDS]..around.end,
        ];
        kept.extend(log.take(MAX_LOG).chain(first.min()).map(near));
        kept.sort_by_key(|ticks| ticks.start);
        window.ticks.clear();
        for ticks in kept {
            match window.ticks.last_mut() {
                Some(last) if ticks.start <= last.end => last.end = last.end.max(ticks.end),
                _ => window.ticks.push(ticks),
            }
        }
        window
    }

    /// Messages without a usual cycle: a lane each if they occur often, and one for all others.
    fn lanes(&self, old: Option<(&Recording, &Diff)>, names: &Names) -> Vec<Lane> {
        let mut lanes = Vec::new();
        let mut others = Vec::new();
        let changed = old.map_or_else(Default::default, |(_, diff)| changed(&diff.messages));
        for flow in self.flows.iter().filter(|flow| flow.usual.is_none()) {
            let is_often = flow.is_often();
            let mut happenings = Vec::new();
            for (k, messages) in flow.messages.iter().enumerate() {
                let w = match (k, old) {
                    (0, Some((old, _))) => old,
                    (0, None) => continue,
                    _ => self.new,
                };
                for &i in messages {
                    let is_changed = changed[k].contains(&i);
                    let mark = match (k, is_changed) {
                        // It is there once more in the new one.
                        (0, false) => continue,
                        (0, true) => Mark::Gone,
                        (_, true) => Mark::New,
                        (_, false) => Mark::Same,
                    };
                    let text = if is_often {
                        String::new()
                    } else {
                        self.text(w, i, names)
                    };
                    let tick = Tick(w.messages()[i].tick.0 / self.step);
                    happenings.push(Happening { tick, mark, text });
                }
            }
            if is_often {
                happenings.sort_by_key(|h| h.tick);
                lanes.push(Lane {
                    label: names.short(&flow.name),
                    sub: format!("{} → {}", names.short(&flow.from), names.short(&flow.to)),
                    happenings,
                });
            } else {
                others.append(&mut happenings);
            }
        }
        if !others.is_empty() {
            others.sort_by_key(|h| h.tick);
            lanes.push(Lane {
                label: "others".to_owned(),
                sub: String::new(),
                happenings: others,
            });
        }
        lanes
    }

    /// The name of a message with its fields: `set  speed 100 rpm`.
    fn text(&self, w: &Recording, i: usize, names: &Names) -> String {
        let mut text = names.short(&w.messages()[i].name);
        for (decl, value) in w.message_fields(i) {
            let (name, unit) = names.field(decl);
            let value = value_text(decl, self.view.radix_of_field(decl), value);
            let unit = unit.map_or_else(String::new, |unit| format!(" {unit}"));
            text = format!("{text}  {name} {value}{unit}");
        }
        text
    }

    /// The lines below: what isn't in the picture.
    fn notes(&self, old: Option<(&Recording, &Diff)>) -> Vec<String> {
        let mut notes = Vec::new();
        if let Some((old, diff)) = old {
            let visible = Visible {
                messages: (0..diff.messages.len()).collect(),
                elsewhere: not_in_picture(self.new, diff, &HashSet::new()),
                ..Visible::default()
            };
            let labels =
                TimeLabels::new(self.new.timebase(), self.end()).with_zero(self.new.zero());
            notes.extend(summary(
                old,
                self.new,
                diff,
                &visible,
                &labels,
                &Sides::of(self.view),
            ));
            notes.extend(self.narrow_places(old, diff));
        } else {
            let side = &self.sides[0];
            notes.extend(side.left_out(&HashSet::new()));
            let mut constant: Vec<String> = self.constant_fields().collect();
            // Several participants can send the same.
            let mut known = HashSet::new();
            constant.retain(|text| known.insert(text.clone()));
            if !constant.is_empty() {
                notes.push(format!("constant: {}", constant.join(", ")));
            }
        }
        let sides = self.sides.iter();
        let mut names: Vec<&str> = sides.flat_map(Side::names_of_annotations).collect();
        names.sort_unstable();
        names.dedup();
        if !names.is_empty() {
            notes.push(format!(
                "only in the sequence diagrams: {}",
                names.join(", ")
            ));
        }
        notes.extend(last_lines(self.view));
        notes
    }

    /// A line about differences that are easily missed: they are narrow, and no sequence diagram shows them.
    fn narrow_places(&self, old: &Recording, diff: &Diff) -> Option<String> {
        let mut ticks: Vec<u64> = differences(old, self.new, diff)
            .iter()
            .map(|(tick, _)| *tick)
            .collect();
        ticks.sort_unstable();
        let usual = self
            .flows
            .iter()
            .filter_map(|flow| flow.usual)
            .max()
            .unwrap_or(1);
        let places = self.places(Some((old, diff)));
        let is_narrow = |run: &&[u64]| {
            let (first, last) = (run[0], run[run.len() - 1]);
            let is_shown = places.iter().any(|place| place.around().contains(&first));
            !is_shown && (last - first) * MIN_SHARE < self.end().0
        };
        let runs = ticks.chunk_by(|a, b| b - a <= 2 * usual).filter(is_narrow);
        let (count, last) = runs.fold((0, 0), |(count, _), run| (count + 1, run[0]));
        let labels = TimeLabels::new(self.new.timebase(), self.end()).with_zero(self.new.zero());
        let at = labels.point(Tick(last));
        match count {
            0 => None,
            1 => Some(format!("messages also differ at {at}")),
            _ => Some(format!(
                "messages also differ at {count} places, the last at {at}"
            )),
        }
    }

    /// Fields that always have the same value, and so no curve.
    fn constant_fields(&self) -> impl Iterator<Item = String> {
        let curves = &self.curves[0];
        curves.ids().filter_map(|id| {
            let decl = curves.decl(id);
            let (flow, source) = self.source(decl.path.as_str())?;
            let mut values = curves.trace(id).changes().iter();
            let (Some((_, value)), None) = (values.next(), values.next()) else {
                return None;
            };
            let field = match source {
                Source::Field(field) => field,
                Source::Gap => return None,
                Source::Way => {
                    let after = value_text(decl, Radix::Dec, value);
                    let unit = lengths(self.new, &self.flows).labels;
                    return Some(format!(
                        "{} arrives after {after} {}",
                        flow.name,
                        unit.unit()
                    ));
                }
            };
            let unit = field
                .unit
                .as_deref()
                .map_or_else(String::new, |unit| format!(" {unit}"));
            let value = value_text(field, self.view.radix_of_field(field), value);
            Some(format!("{} = {value}{unit}", field.path))
        })
    }
}

/// The messages of the accepted and of the new recording that aren't the same in the other one.
fn changed(differences: &[MessageDiff]) -> [HashSet<usize>; 2] {
    let mut changed = [HashSet::new(), HashSet::new()];
    for difference in differences {
        let (old, new) = match difference {
            MessageDiff::Missing(old) => (Some(*old), None),
            MessageDiff::Extra(new) => (None, Some(*new)),
            MessageDiff::Changed {
                expected: old,
                actual: new,
                ..
            } => (Some(*old), Some(*new)),
        };
        changed[0].extend(old);
        changed[1].extend(new);
    }
    changed
}

/// When something differs, and between whom, if it is a message.
fn differences(old: &Recording, new: &Recording, diff: &Diff) -> Vec<(u64, Option<[Box<str>; 2]>)> {
    let message = |w: &Recording, i: usize| {
        let m = &w.messages()[i];
        (m.tick.0, Some(pair(&m.from, &m.to)))
    };
    let mut out = Vec::new();
    for difference in &diff.messages {
        match difference {
            MessageDiff::Missing(i) => out.push(message(old, *i)),
            MessageDiff::Extra(j) => out.push(message(new, *j)),
            MessageDiff::Changed {
                expected: i,
                actual: j,
                ..
            } => {
                out.extend([message(old, *i), message(new, *j)]);
            }
        }
    }
    for difference in &diff.log {
        let ticks = match *difference {
            LogDiff::Missing(i) => [Some(old.log()[i].tick), None],
            LogDiff::Extra(j) => [None, Some(new.log()[j].tick)],
            LogDiff::Moved {
                expected: i,
                actual: j,
            } => [Some(old.log()[i].tick), Some(new.log()[j].tick)],
        };
        out.extend(ticks.into_iter().flatten().map(|tick| (tick.0, None)));
    }
    out
}

/// In the order of their first message in the new recording, then in the accepted one.
fn flows(sides: &[Side]) -> Vec<Flow> {
    let mut flows: Vec<Flow> = Vec::new();
    let first = 2 - sides.len();
    for (k, side) in sides.iter().enumerate().rev() {
        let mut messages: Vec<usize> = side.messages().into_iter().collect();
        messages.sort_unstable();
        for i in messages {
            let m = &side.w.messages()[i];
            let is_it = |f: &Flow| f.name == m.name && f.from == m.from && f.to == m.to;
            let known = flows.iter().position(is_it);
            let flow = known.unwrap_or_else(|| {
                flows.push(Flow {
                    from: m.from.clone(),
                    to: m.to.clone(),
                    name: m.name.clone(),
                    messages: [Vec::new(), Vec::new()],
                    usual: None,
                    takes_time: false,
                });
                flows.len() - 1
            });
            flows[flow].takes_time |= m.arrived != Some(m.tick);
            flows[flow].messages[first + k].push(i);
        }
    }
    for flow in &mut flows {
        let of = |k: usize| {
            let side = sides.get(k.checked_sub(first)?)?;
            let messages = flow.messages[k].iter();
            usual(
                &messages
                    .map(|&i| side.w.messages()[i].tick.0)
                    .collect::<Vec<_>>(),
            )
        };
        flow.usual = of(1).or_else(|| of(0));
    }
    flows
}

/// The last part of the path of the curve with the time between messages, and of that with the time until they arrive.
const GAP: &str = "gap";
const WAY: &str = "way";

/// What a curve shows of the messages of a flow.
enum Source<'a> {
    /// The time since the last one.
    Gap,
    /// How long they take to arrive.
    Way,
    Field(&'a SignalDecl),
}

fn is_of(field: &SignalDecl, flow: &Flow) -> bool {
    field.path.segments().next() == Some(&*flow.name)
}

/// Whether it is the curve with the time between messages.
fn is_gap(path: &str) -> bool {
    path.split_once('.').is_some_and(|(_, rest)| rest == GAP)
}

/// The path of a field without the name of its message, in a group of its own.
fn field_path(field: &SignalDecl) -> String {
    let path = field.path.as_str();
    let field = path.split_once('.').map_or(path, |(_, field)| field);
    format!("field.{field}")
}

/// How the times between messages are written.
struct Lengths {
    labels: TimeLabels,
    prec: u8,
    /// A tick in units of the last decimal.
    tick: i64,
}

impl Lengths {
    fn value(&self, ticks: u64) -> Value {
        Value::Real(
            i64::try_from(ticks)
                .unwrap_or(i64::MAX)
                .saturating_mul(self.tick),
        )
    }
}

/// In the largest unit that isn't longer than any usual time between messages.
fn lengths(w: &Recording, flows: &[Flow]) -> Lengths {
    let shortest = flows
        .iter()
        .filter_map(|flow| flow.usual)
        .min()
        .unwrap_or(1);
    // A unit has to fit ten times.
    let labels = TimeLabels::new(w.timebase(), Tick(shortest.saturating_mul(10)));
    let one = labels.amount(1);
    let decimals = one
        .split_once('.')
        .map_or(0, |(_, decimals)| decimals.len());
    let tick = one.replace('.', "").parse();
    Lengths {
        labels,
        prec: u8::try_from(decimals).unwrap_or(0),
        tick: tick.unwrap_or(1),
    }
}

/// What becomes of a flow.
struct Curve {
    gap: Option<SignalId>,
    way: Option<SignalId>,
    fields: Vec<(SignalPath, SignalId)>,
    /// The next message.
    next: usize,
    /// When the last one was.
    last: Option<u64>,
}

/// The time since the last message of each flow with a cycle, then how long they take to arrive, if they don't arrive at once,
/// and the fields of all that occur often.
fn curves(
    w: &Recording,
    flows: &[Flow],
    k: usize,
    lengths: &Lengths,
    step: u64,
    end: Tick,
) -> Recording {
    let mut builder = RecordingBuilder::new(w.timebase());
    let mut declare = |path: String, kind: Kind| {
        let path = SignalPath::new(&path).expect("made of a number and a valid path");
        let id = builder.declare(SignalDecl::new(path, kind));
        id.expect("each path is new")
    };
    let gaps: Vec<Option<SignalId>> = (flows.iter().enumerate())
        .map(|(f, flow)| {
            let kind = Kind::Real { prec: lengths.prec };
            flow.usual.map(|_| declare(format!("f{f}.{GAP}"), kind))
        })
        .collect();
    let mut curves: Vec<Curve> = (flows.iter().enumerate().zip(gaps))
        .map(|((f, flow), gap)| Curve {
            gap,
            way: (flow.is_often() && flow.takes_time).then(|| {
                let kind = Kind::Real { prec: lengths.prec };
                declare(format!("f{f}.{WAY}"), kind)
            }),
            fields: (w.fields().iter())
                .filter(|decl| flow.is_often() && is_of(decl, flow))
                .map(|decl| {
                    let path = format!("f{f}.{}", field_path(decl));
                    (decl.path.clone(), declare(path, decl.kind.clone()))
                })
                .collect(),
            next: 0,
            last: None,
        })
        .collect();
    for (path, id) in curves.iter().flat_map(|curve| &curve.fields) {
        let field = w.fields().iter().find(|decl| decl.path == *path);
        if let Some(register) = field.and_then(|decl| decl.register.as_ref()) {
            let set = builder.set_register(*id, register);
            set.expect("it fits the field, which has the same type");
        }
    }
    // A message may be too late, and the one before too early.
    let may_differ = |ticks: u64| match lengths.value(ticks.saturating_mul(2)) {
        Value::Real(units) => Deviation::of_units(units),
        _ => Deviation::default(),
    };
    builder.time_tolerance = w.time_tolerance().div_ceil(step);
    for id in (curves.iter()).flat_map(|curve| curve.gap.into_iter().chain(curve.way)) {
        let set = builder.set_tolerance(id, Tick(0), may_differ(w.time_tolerance()));
        set.expect("declared above");
    }
    let end = w.end().min(end).0;
    for tick in 0..end.div_ceil(step) {
        builder.advance(Tick(tick)).expect("one after the other");
        let until = ((tick + 1) * step).min(end);
        for (curve, flow) in curves.iter_mut().zip(flows) {
            let mut longest = None;
            while let Some(&i) = flow.messages[k].get(curve.next) {
                let at = w.messages()[i].tick.0;
                if at >= until {
                    break;
                }
                longest = longest.max(curve.last.map(|last| at - last));
                curve.last = Some(at);
                curve.next += 1;
                if let Some(id) = curve.way {
                    let way = w.messages()[i].time_on_way();
                    let value = way.map_or(Value::Undefined, |way| lengths.value(way));
                    builder.set(id, value).expect("a real");
                }
                let values = w.message_fields(i);
                for (path, id) in &curve.fields {
                    let field = values.iter().find(|(decl, _)| decl.path == *path);
                    let value = field.map_or(Value::Undefined, |(_, value)| (*value).clone());
                    builder.set(*id, value).expect("of the same kind");
                    if let Some((decl, _)) = field {
                        let tolerance = field_tolerance(decl, i);
                        let set = builder.set_tolerance(*id, Tick(tick), tolerance);
                        set.expect("declared above");
                    }
                }
            }
            if let (Some(id), Some(last)) = (curve.gap, curve.last) {
                let longest = longest.max(Some(until - 1 - last));
                let value = lengths.value(longest.unwrap_or(0));
                builder.set(id, value).expect("a real");
            }
        }
    }
    builder
        .finish(Tick(end.div_ceil(step)))
        .expect("nothing is later")
}

/// All curves that aren't constant.
fn plot(curves: &[Recording], flows: &[Flow], view: &View, recordings: &[&Recording]) -> View {
    let mut paths: Vec<&str> = Vec::new();
    for w in curves.iter().rev() {
        for id in w.ids() {
            let path = w.decl(id).path.as_str();
            let changes = w.trace(id).changes().len() > 1;
            if (changes || is_gap(path)) && !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    let mut plot = Plot::of(&paths);
    for path in paths.iter().filter(|path| is_gap(path)) {
        plot = plot.interpolation(path, Interpolation::Linear);
    }
    let mut shown = View::of(plot);
    shown.names.clone_from(&view.names);
    for w in recordings {
        for decl in w.fields() {
            for (f, _) in flows
                .iter()
                .enumerate()
                .filter(|(_, flow)| is_of(decl, flow))
            {
                let path = format!("f{f}.{}", field_path(decl));
                shown = shown.radix(&path, view.radix_of_field(decl));
            }
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::render::{document, document_diff, terminal, terminal_diff};
    use crate::representation::{Cut, Output, Representation, Row, Section};
    use crate::{Edge, Recorder, SequenceDiagram, Timebase};

    /// A controller asks every 10 ticks, and gets an answer 2 ticks later: the next number, in tens.
    fn polled(count: u64, is_lost: impl Fn(u64) -> bool, drives: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        for i in 0..count {
            for (at, is_answer) in [(0, false), (2, true)] {
                for drive in (0..drives).filter(|drive| !is_lost(i) || *drive > 0) {
                    let name = format!("drive{drive}");
                    rec.tick(i * 10 + at);
                    if is_answer {
                        let value = u16::try_from(i / 10 * 10).unwrap();
                        rec.message_with(&name, "plc", "actual", &value, |s, value| {
                            s.field("speed", *value).unit("rpm");
                            s.field("mode", 3_u8);
                        });
                    } else {
                        rec.message("plc", &name, "ask");
                    }
                }
            }
        }
        rec.tick(count * 10 - 1);
        rec.finish()
    }

    fn view() -> View {
        View::of(SequenceDiagram::all())
    }

    fn text(w: &Recording, view: &View) -> String {
        terminal(w, view, &TermOptions::default().width(70).plot_rows(2))
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn an_overview_and_what_is_unusual() {
        let w = polled(60, |i| i == 20 || (40..44).contains(&i), 1);
        assert_eq!(
            lines(&text(&w, &view())),
            [
                "                                      A                B",
                "ask Δ [ms]         60 ┤                                ⢀⣠⢶",
                "plc → drive0        0 ┤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠴⠲⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠴⠋ ⠸⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤",
                "actual Δ [ms]      60 ┤                                 ⣠⢶",
                "drive0 → plc        0 ┤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠶⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠴⠋⠁⠸⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤",
                "actual.speed [rpm] 50 ┤                       ⢀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣰⠒⠒⠒⠒⠋⠉⠉⠉⠉⠉⠉⠉",
                "                    0 ┤⣀⣀⣀⣀⣀⣀⣀⣠⠤⠤⠤⠤⠤⠤⠤⠤⠼⠉⠉⠉⠉⠉⠉⠉",
                "                      └┬──────┬───────┬───────┬───────┬───────┬───────",
                "ms (1ms/cycle)         0      100     200     300     400     500",
                "constant: actual.mode = 3",
                "",
                "A  @ [ms]  Δ [ms]   plc                              drive0",
                "   180               │────────────── ask ──────────────►│",
                "   182     2         │◄─ actual  speed 10 rpm  mode 3 ──│",
                "   190     8         │────────────── ask ──────────────►│",
                "   192     2         │◄─ actual  speed 10 rpm  mode 3 ──│",
                "                     ┊                                  ┊",
                "   210     18        │────────────── ask ──────────────►│",
                "   212     2         │◄─ actual  speed 20 rpm  mode 3 ──│",
                "   220     8         │────────────── ask ──────────────►│",
                "   222     2         │◄─ actual  speed 20 rpm  mode 3 ──│",
                "",
                "B  @ [ms]  Δ [ms]   plc                              drive0",
                "   380               │────────────── ask ──────────────►│",
                "   382     2         │◄─ actual  speed 30 rpm  mode 3 ──│",
                "   390     8         │────────────── ask ──────────────►│",
                "   392     2         │◄─ actual  speed 30 rpm  mode 3 ──│",
                "                     ┊                                  ┊",
                "   440     48        │────────────── ask ──────────────►│",
                "   442     2         │◄─ actual  speed 40 rpm  mode 3 ──│",
                "   450     8         │────────────── ask ──────────────►│",
                "   452     2         │◄─ actual  speed 40 rpm  mode 3 ──│",
            ]
        );
    }

    /// How long the messages take has a curve, and one that gets lost has a sequence diagram.
    #[test]
    fn messages_that_take_time() {
        let on_way = |slow: Range<u64>, lost: u64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
            for i in 0..120 {
                rec.tick(i * 10);
                let sent = rec.send("plc", "drive", "ask");
                if i != lost {
                    rec.tick(i * 10 + if slow.contains(&i) { 6 } else { 2 });
                    rec.arrive(sent);
                }
            }
            rec.tick(1199);
            rec.finish()
        };
        let (old, new) = (on_way(0..0, 200), on_way(60..70, 20));
        let opts = TermOptions::default().width(70).plot_rows(2);
        let text = terminal_diff(&old, &new, &crate::diff(&old, &new), &view(), &opts);
        insta::assert_snapshot!(text, @r"
                                                 A
        ask Δ [ms] plc → drive          10 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒

        ask on its way [ms]    accepted  6 ┤
        plc → drive                      2 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀
                               new       6 ┤                 ⡏⠉⢹
                                         2 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⡇ ⢸⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀
                                                 ━           ━━━
                                           └┬─────────────┬─────────────┬─────
        ms (1ms/cycle)                      0             500           1000

        A    @ [ms]  Δ [ms]   plc        drive
             190               │─── ask ┄┄┄│
             192     2         │┄┄┄ ask ──►│
             200     10        │─── ask ✕┄┄│
           - 202     2         │┄┄┄ ask ──►│
             210     10        │─── ask ┄┄┄│
             212     2         │┄┄┄ ask ──►│
        ");
        // If all take as long, one line says it.
        assert!(self::text(&old, &view()).contains("constant: ask arrives after 2 ms"));
        let svg = document_diff(&old, &new, &crate::diff(&old, &new), &view()).text;
        assert!(svg.contains("ask on its way [ms]"), "{svg}");
    }

    /// Columns next to the messages are in the sequence diagrams, and so are markers.
    #[test]
    fn with_columns() {
        #[derive(Debug)]
        struct WithState;
        impl Representation for WithState {
            fn output(&self) -> Output {
                Output::Drawing
            }

            fn sections(&self, recording: &Recording) -> Vec<Cut> {
                recording.cuts_at_messages()
            }

            fn draw(&self, section: &Section, row: &mut Row) {
                for (i, _) in section.messages() {
                    row.start();
                    row.value("state");
                    row.arrow(i);
                }
                row.marker("it stops", Edge::becomes("state", "stop"));
            }
        }
        let record = |lost: u64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
            let state = rec.text("state");
            for t in 0..1000 {
                rec.tick(t);
                rec.set(state, if t < 505 { "run" } else { "stop" });
                if t % 5 == 0 && t != lost {
                    rec.message("plc", "drive", "cyclic");
                }
            }
            rec.finish()
        };
        let (old, new, view) = (record(1), record(500), View::of(WithState));
        let text = terminal_diff(
            &old,
            &new,
            &crate::diff(&old, &new),
            &view,
            &TermOptions::default(),
        );
        assert!(text.contains("cyclic Δ [ms]"), "an overview: {text}");
        assert!(text.contains("@ [ms]  state"), "{text}");
        assert!(text.contains("◂ it stops"), "{text}");
        assert!(
            text.contains("only in the sequence diagrams: it stops"),
            "{text}"
        );
        let svg = document_diff(&old, &new, &crate::diff(&old, &new), &view).text;
        assert!(
            svg.contains(">it stops<") && svg.contains(".moment"),
            "{svg}"
        );
    }

    #[test]
    fn what_differs() {
        let (old, new) = (
            polled(60, |i| i == 40, 1),
            polled(60, |i| i == 40 || i == 20, 1),
        );
        let d = crate::diff(&old, &new);
        let opts = TermOptions::default().width(70).plot_rows(2);
        let text = terminal_diff(&old, &new, &d, &view(), &opts);
        assert_eq!(
            lines(&text),
            [
                "                                            A",
                "ask Δ [ms]         accepted 20 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣸⣇⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "plc → drive0                 0 ┤",
                "                   new      20 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣠⣇⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣸⣇⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "                             0 ┤",
                "                                            ━━",
                "actual Δ [ms]      accepted 20 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣰⣇⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "drive0 → plc                 0 ┤",
                "                   new      20 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣠⣇⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣰⣇⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "                             0 ┤",
                "                                            ━━",
                "",
                "actual.speed [rpm] accepted 50 ┤                   ⣀⣀⣀⣀⣀⣀⣀⡖⠒⠒⠒⠒⠚⠉⠉⠉⠉⠉⠉",
                "                             0 ┤⣀⣀⣀⣀⣀⣀⡤⠤⠤⠤⠤⠤⠼⠉⠉⠉⠉⠉⠉⠁",
                "                   new      50 ┤                   ⣀⣀⣀⣀⣀⣀⣀⡖⠒⠒⠒⠒⠚⠉⠉⠉⠉⠉⠉",
                "                             0 ┤⣀⣀⣀⣀⣀⣀⡤⠤⠤⠤⠤⠤⠤⠏⠉⠉⠉⠉⠉⠁",
                "                                            ━━",
                "                               └┬─────┬─────┬──────┬─────┬─────┬──────",
                "ms (1ms/cycle)                  0     100   200    300   400   500",
                "",
                "A    @ [ms]  Δ [ms]   plc                              drive0",
                "     180               │────────────── ask ──────────────►│",
                "     182     2         │◄─ actual  speed 10 rpm  mode 3 ──│",
                "     190     8         │────────────── ask ──────────────►│",
                "     192     2         │◄─ actual  speed 10 rpm  mode 3 ──│",
                "   - 200     8         │────────────── ask ──────────────►│",
                "   - 202     2         │◄─ actual  speed 20 rpm  mode 3 ──│",
                "                       ┊                                  ┊",
                "     210     8 → 18    │────────────── ask ──────────────►│",
                "     212     2         │◄─ actual  speed 20 rpm  mode 3 ──│",
                "     220     8         │────────────── ask ──────────────►│",
                "     222     2         │◄─ actual  speed 20 rpm  mode 3 ──│",
            ]
        );
    }

    /// Only the one concerned is in the sequence diagram, and the others are low.
    #[test]
    fn several_participants() {
        let w = polled(60, |i| (40..44).contains(&i), 3);
        let text = text(&w, &view());
        assert_eq!(text.matches("10 ┤").count(), 4, "{text}");
        let (_, part) = text.split_once("\nA  ").unwrap();
        assert!(
            part.contains("drive0") && !part.contains("drive1"),
            "{part}"
        );
        assert!(part.lines().count() < 14, "{part}");
        // Those that aren't in the view aren't unusual either.
        let few = View::of(SequenceDiagram::of(["plc", "drive1"]));
        let text = terminal(&w, &few, &TermOptions::default());
        assert!(text.contains("not shown: 232 messages"), "{text}");
        assert!(
            !text.contains("drive0") && !text.contains("\nA  "),
            "{text}"
        );
    }

    /// They stand in the same order in all diagrams, whoever sends first there.
    #[test]
    fn participants_keep_their_order_in_parts() {
        let w = polled(60, |i| (40..44).contains(&i), 2);
        for order in [["plc", "drive0", "drive1"], ["drive1", "drive0", "plc"]] {
            let view = View::of(SequenceDiagram::of(order));
            let text = terminal(&w, &view, &TermOptions::default());
            let (_, part) = text.split_once("\nA  ").unwrap();
            let head = part.lines().next().unwrap();
            let here: Vec<&str> = order
                .into_iter()
                .filter(|name| head.contains(name))
                .collect();
            assert!(here.len() > 1, "{text}");
            let places: Vec<_> = here.iter().map(|name| head.find(name)).collect();
            assert!(places.is_sorted(), "{order:?}: {head}");
        }
    }

    #[test]
    fn few_or_irregular_messages_have_an_arrow_each() {
        let traffic = |w: &Recording| Traffic::of(None, w, &view()).is_some();
        assert!(!traffic(&polled(50, |_| false, 1)), "100 messages");
        assert!(traffic(&polled(51, |_| false, 1)));
        let mut rec = Recorder::new(Timebase::ticks());
        for t in 0..200 {
            rec.tick(t * t);
            rec.message("a", "b", "sometimes");
        }
        assert!(!traffic(&rec.finish()));
    }

    #[test]
    fn a_usual_cycle() {
        assert_eq!(
            usual(&(0..19).map(|i| i * 4).collect::<Vec<_>>()),
            None,
            "too few"
        );
        assert_eq!(usual(&(0..20).map(|i| i * 4).collect::<Vec<_>>()), Some(4));
        // All at once.
        assert_eq!(usual(&[7; 30]), None);
        // Five of twenty gaps are much longer, then six.
        let ticks =
            |long: u64| -> Vec<u64> { (0..=20).map(|i| i * 4 + i.min(long) * 40).collect() };
        assert_eq!((usual(&ticks(5)), usual(&ticks(6))), (Some(4), None));
        // Half of the usual one more or less is fine.
        let jitter: Vec<u64> = (0..40).map(|i| i * 4 + i % 2).collect();
        assert_eq!(usual(&jitter), Some(5));
    }

    /// The names and times of close-ups, by the lines of their first rows.
    fn starts(text: &str) -> Vec<(char, String)> {
        let all: Vec<&str> = text.lines().collect();
        let is_heading = |pair: &&[&str]| pair[0].contains("  @ [ms]");
        (all.windows(2).filter(is_heading))
            .map(|pair| {
                let first = pair[1].trim_start_matches(['-', '+', ' ']);
                let time = first.split_whitespace().next().unwrap();
                (pair[0].chars().next().unwrap(), time.to_owned())
            })
            .collect()
    }

    /// The first and the longest gap, however many there are.
    #[test]
    fn many_gaps() {
        let lost = |i: u64| i % 10 == 5 && i > 10 || (81..84).contains(&i);
        let w = polled(120, lost, 1);
        let found = starts(&text(&w, &view()));
        assert_eq!(found, [('A', "130".to_owned()), ('B', "790".to_owned())]);
        // The first one is also the longest.
        let w = polled(120, |i| (15..19).contains(&i) || i == 50, 1);
        assert_eq!(starts(&text(&w, &view())), [('A', "130".to_owned())]);
    }

    /// If there is a difference elsewhere, that is shown, and not the gaps that both have.
    #[test]
    fn differences_come_first() {
        let record = |at: u64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
            for t in 0..1000 {
                rec.tick(t);
                if t % 5 == 0 && !(300..340).contains(&t) {
                    rec.message("a", "b", "poll");
                }
                if t == at {
                    rec.message("b", "a", "fault");
                }
            }
            rec.finish()
        };
        let (old, new) = (record(701), record(752));
        let d = crate::diff(&old, &new);
        let opts = TermOptions::default().width(70);
        let text = terminal_diff(&old, &new, &d, &view(), &opts);
        assert_eq!(starts(&text), [('A', "695".to_owned())]);
        // What isn't regular is a mark with its name, red and green.
        let colored = terminal_diff(&old, &new, &d, &view(), &opts.color(true));
        assert!(
            colored.contains("\x1b[31m│ fault") || colored.contains("\x1b[31m│\x1b[0m"),
            "{colored}"
        );
        assert!(colored.contains("\x1b[32m│"), "{colored}");
        let svg = document_diff(&old, &new, &d, &view()).text;
        assert!(svg.contains(r#"<text class="gone" "#) && svg.contains(r#"<text class="fresh" "#));
    }

    /// Of many messages during a gap of others, those at its ends and near log entries are shown.
    #[test]
    fn long_gaps_are_shortened() {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        for t in 0..2000 {
            rec.tick(t);
            if t % 10 == 0 && !(500..1500).contains(&t) {
                rec.message("a", "b", "ask");
            }
            if t % 10 == 3 {
                rec.message("b", "a", "alive");
            }
            if t == 904 {
                rec.log("nobody asks");
            }
        }
        let text = text(&rec.finish(), &view());
        let (_, part) = text.split_once("\nA  ").unwrap();
        assert!(part.lines().count() < 26, "{part}");
        assert!(part.contains("nobody asks"), "{part}");
        assert_eq!(part.matches("messages left out").count(), 2, "{part}");
    }

    /// Units and the number of decimals follow the usual cycle.
    #[test]
    fn units_of_the_cycle() {
        let heading = |period: Duration, every: u64| {
            let mut rec = Recorder::new(Timebase::cycles(period));
            for t in 0..3000 {
                rec.tick(t);
                if t % every == 0 && t != 1500 {
                    rec.message("a", "b", "poll");
                }
            }
            let text = text(&rec.finish(), &view());
            let line = text.lines().find(|line| line.contains("poll Δ")).unwrap();
            line.split('┤')
                .next()
                .unwrap()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(heading(Duration::from_millis(1), 5), "poll Δ [ms] 10");
        assert_eq!(heading(Duration::from_micros(250), 6), "poll Δ [ms] 3");
        assert_eq!(heading(Duration::from_micros(10), 6), "poll Δ [us] 150");
        assert_eq!(heading(Duration::from_secs(1), 5), "poll Δ [s] 10");
    }

    /// Several ticks are one in the overview, but all times are those of the recording.
    #[test]
    fn very_long_recordings() {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_micros(1)));
        for i in 0..200_u64 {
            rec.tick(i * 4000);
            if i != 90 {
                rec.message("a", "b", "poll");
            }
            if i == 100 {
                rec.log("half");
            }
        }
        let w = rec.finish();
        let view = view();
        let opts = TermOptions::default().width(70);
        let drawing = Traffic::of(None, &w, &view).unwrap().terminal(&opts);
        assert_eq!(drawing.full, Tick(0)..w.end());
        assert_eq!(drawing.shown, Tick(0)..w.end());
        assert_eq!(drawing.columns[0].start, Tick(0));
        assert!(drawing.columns[1].start.0 > 10_000);
        let text = drawing.to_string();
        assert!(text.contains("1  400 ms  half"), "{text}");
        assert!(
            text.contains("\n   356 ") && text.contains("   364     8        │── poll"),
            "{text}"
        );
        let row = |start: &str| {
            text.lines()
                .find(|line| line.starts_with(start))
                .unwrap()
                .to_owned()
        };
        assert!(row("ms (1us/cycle)").contains("  200 "), "{text}");
        // Part of it.
        let part = opts.range(Tick(350_000)..Tick(370_000));
        let drawing = Traffic::of(None, &w, &view).unwrap().terminal(&part);
        assert!(drawing.shown.start.0.abs_diff(350_000) < 10);
        assert!(drawing.shown.end.0.abs_diff(370_000) < 10);
    }

    #[test]
    fn differences_that_are_easily_missed() {
        let record = |wrong: &[u64]| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
            for i in 0..2000 {
                rec.tick(i * 5);
                let value = u8::from(wrong.contains(&i));
                rec.message_with("a", "b", "poll", &value, |s, v| {
                    s.field("value", *v);
                });
            }
            rec.finish()
        };
        let note = |wrong: &[u64]| {
            let (old, new) = (record(&[]), record(wrong));
            let d = crate::diff(&old, &new);
            let text = terminal_diff(&old, &new, &d, &view(), &TermOptions::default());
            text.lines()
                .find(|line| line.starts_with("messages"))
                .map(str::to_owned)
        };
        assert_eq!(note(&[100]), None, "it has a sequence diagram");
        assert_eq!(
            note(&[100, 700]).as_deref(),
            Some("messages also differ at 3500 ms")
        );
        let several = "messages also differ at 2 places, the last at 4500 ms";
        assert_eq!(note(&[100, 700, 900]).as_deref(), Some(several));
        let long: Vec<u64> = [100].into_iter().chain(700..900).collect();
        assert_eq!(note(&long), None, "wide enough");
    }

    /// Headings and names are the same in both, with the units.
    #[test]
    fn image_and_terminal_say_the_same() {
        let w = polled(60, |i| i == 20, 2);
        let view = view().title("Polling").abbreviate("speed", "n");
        let (svg, text) = (document(&w, &view).text, text(&w, &view));
        for name in [
            "Polling",
            "ask Δ [ms]",
            "actual Δ [ms]",
            "drive0 → plc",
            "actual.speed [rpm]",
            "@ [ms]",
            "Δ [ms]",
            "constant: actual.mode = 3",
        ] {
            assert!(svg.contains(&format!(">{name}</text>")), "{name}: {svg}");
            assert!(text.contains(name), "{name}: {text}");
        }
        assert!(
            svg.contains(">n</text>") && text.contains("actual  n 10"),
            "{text}"
        );
        let ascii = terminal(&w, &view, &TermOptions::default().ascii(true));
        assert!(ascii.is_ascii(), "{ascii}");
    }
}
