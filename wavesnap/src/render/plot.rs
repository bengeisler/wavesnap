//! What to draw, independent of the output: a [`Picture`] of tracks, each with its y-axes.
//! Shared by the terminal and the SVG renderer, so both show the same thing.
//!
//! - A **track** is one signal: one side (plain view, added, removed) or two (accepted and new).
//! - A **y-axis** maps values to positions: continuous for ints and reals (linear or symlog),
//!   one level per value for bools, enum variants and texts. It also holds the labels and, for
//!   long texts, the `#n` legend. Accepted and new share one axis if they are of one category.

use std::collections::HashMap;
use std::ops::Range;

use super::layout::Column;
use crate::annotation::{AnnotationKind, measure, occurrences};
use crate::diff::{Change, Diff, Note};
use crate::format::escape::write_escaped;
use crate::format::write::format_duration;
use crate::signal::{Interpolation, Kind, Radix, Scale, SignalDecl, SignalId};
use crate::time::{Tick, Timebase};
use crate::value::{Value, format_fixed};
use crate::waveform::Waveform;

/// Widest y label; longer labels are cut with `…` (numbers switch to `1.7e38` instead).
const MAX_Y_LABEL: usize = 16;
/// Longest number label before switching to scientific notation.
const MAX_NUMBER_LABEL: usize = 10;
/// Texts up to this length label the y-axis directly; longer ones get `#n` and a legend.
const MAX_TEXT_LABEL: usize = 12;

/// What a signal's y-axis shows. Sides of different categories never share an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Category {
    Bool,
    Number,
    Enum,
    Text,
}

/// One side of a signal: which waveform, which signal.
#[derive(Clone, Copy)]
pub(super) struct Side<'a> {
    pub(super) w: &'a Waveform,
    pub(super) id: SignalId,
}

impl<'a> Side<'a> {
    pub(super) fn find(w: &'a Waveform, path: &str) -> Option<Self> {
        w.lookup(path).map(|id| Side { w, id })
    }

    pub(super) fn decl(&self) -> &'a SignalDecl {
        self.w.decl(self.id)
    }

    /// The value at `tick`; `None` at or after the waveform's end.
    pub(super) fn value_at(&self, tick: Tick) -> Option<&'a Value> {
        (tick < self.w.end()).then(|| self.w.value_at(self.id, tick))
    }

    /// The value shown in `column`; values are constant inside a folded stretch.
    pub(super) fn value(&self, column: &Column) -> Option<&'a Value> {
        match column {
            Column::Tick { tick, .. } => self.value_at(*tick),
            Column::Gap { range, .. } => self.value_at(range.start),
        }
    }

    pub(super) fn category(&self) -> Category {
        match self.decl().kind {
            Kind::Bool => Category::Bool,
            Kind::Int { .. } | Kind::Real { .. } => Category::Number,
            Kind::Enum { .. } => Category::Enum,
            Kind::Text => Category::Text,
        }
    }
}

/// How a one-sided track appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// A plain view.
    Only,
    /// Only in the accepted waveform.
    Removed,
    /// Only in the new waveform.
    Added,
    /// Equal in both; shown for context.
    Same,
}

/// One signal.
pub(super) struct Track<'a> {
    /// The signal's path.
    pub(super) path: String,
    /// The path, plus the unit in brackets.
    pub(super) label: String,
    /// One-sided tracks.
    pub(super) sides: Vec<(Side<'a>, Role)>,
    /// Changed signals: `(accepted, new, differing spans)`.
    pub(super) changed: Option<(Side<'a>, Side<'a>, &'a [Range<Tick>])>,
    /// Signals drawn as guide lines in this track's plots (int and real tracks only).
    pub(super) guides: Vec<Side<'a>>,
}

impl<'a> Track<'a> {
    /// The y-axes in drawing order: one per one-sided side, then one shared by accepted and
    /// new (same category) or one each.
    pub(super) fn axes(&self) -> Vec<YAxis> {
        // Guides share the axis of number plots, so they fit in; they come first, because the
        // last side decides the scale.
        let with_guides = |sides: &[Side<'a>]| -> YAxis {
            let numeric = sides.iter().all(|s| s.category() == Category::Number);
            let mut all = if numeric {
                self.guides.clone()
            } else {
                Vec::new()
            };
            all.extend_from_slice(sides);
            let mut axis = YAxis::new(&all);
            axis.label_guides(if numeric { &self.guides } else { &[] });
            if numeric && !self.guides.is_empty() {
                let paths: Vec<String> = self
                    .guides
                    .iter()
                    .map(|g| g.decl().path.to_string())
                    .collect();
                axis.legend.push(format!("guides: {}", paths.join(", ")));
            }
            axis
        };
        let mut axes: Vec<YAxis> = self.sides.iter().map(|(s, _)| with_guides(&[*s])).collect();
        if let Some((old, new, _)) = self.changed {
            if old.category() == new.category() {
                axes.push(with_guides(&[old, new]));
            } else {
                axes.push(with_guides(&[old]));
                axes.push(with_guides(&[new]));
            }
        }
        axes
    }

    /// Whether the track's plots are numbers, so guides can be drawn in them.
    fn is_numeric(&self) -> bool {
        self.all_sides()
            .iter()
            .all(|s| s.category() == Category::Number)
    }

    /// All sides of the track.
    pub(super) fn all_sides(&self) -> Vec<Side<'a>> {
        self.sides
            .iter()
            .map(|(s, _)| *s)
            .chain(self.changed.iter().flat_map(|(o, n, _)| [*o, *n]))
            .collect()
    }
}

/// The signal `side` is a guide for, if it can be drawn as one: both are ints or reals, and the
/// target exists, is a different signal and no guide itself.
fn guide_target(side: Side<'_>) -> Option<Side<'_>> {
    let path = side.decl().display.guide.as_ref()?;
    let target = Side::find(side.w, path.as_str())?;
    let fits = target.id != side.id
        && side.category() == Category::Number
        && target.category() == Category::Number
        && target.decl().display.guide.is_none();
    fits.then_some(target)
}

/// Moves the guides of `w` into the tracks of their targets. A guide's own track goes away
/// when it shows nothing else (a plain or unchanged view of it) and its target is shown.
fn attach_guides<'a>(w: &'a Waveform, tracks: Vec<Track<'a>>) -> Vec<Track<'a>> {
    let shown: Vec<String> = tracks
        .iter()
        .filter(|t| t.is_numeric())
        .map(|t| t.path.clone())
        .collect();
    let guides: Vec<(Side<'a>, String)> = w
        .ids()
        .map(|id| Side { w, id })
        .filter_map(|g| guide_target(g).map(|t| (g, t.decl().path.to_string())))
        .filter(|(_, target)| shown.contains(target))
        .collect();
    tracks
        .into_iter()
        .filter(|t| {
            let plain = t.changed.is_none()
                && t.sides
                    .iter()
                    .all(|(_, r)| matches!(r, Role::Only | Role::Same));
            !(plain && guides.iter().any(|(g, _)| g.decl().path.as_str() == t.path))
        })
        .map(|mut t| {
            t.guides = guides
                .iter()
                .filter(|(_, target)| *target == t.path)
                .map(|(g, _)| *g)
                .collect();
            t
        })
        .collect()
}

/// One row of markers or rulers above the plots.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Lane {
    pub(super) label: String,
    pub(super) items: Vec<LaneItem>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LaneItem {
    /// A marker.
    At(Tick),
    /// A ruler's measurement and its length as text: `50 ms`, or `50 ms → 60 ms` in a diff.
    Span(Range<Tick>, String),
}

impl LaneItem {
    pub(super) fn ticks(&self) -> Vec<Tick> {
        match self {
            LaneItem::At(t) => vec![*t],
            LaneItem::Span(r, _) => vec![r.start, r.end],
        }
    }
}

/// The lanes of `w`'s markers and rulers. With `old`, a ruler's lengths that differ from the
/// old ruler of the same label read `old → new`.
fn lanes(w: &Waveform, old: Option<&Waveform>, labels: &TimeLabels) -> Vec<Lane> {
    let rulers = |w: &Waveform, label: &str| -> Option<Vec<Range<Tick>>> {
        w.annotations().iter().find_map(|a| match &a.kind {
            AnnotationKind::Ruler(from, to) if *a.label == *label => Some(measure(w, from, to)),
            _ => None,
        })
    };
    w.annotations()
        .iter()
        .map(|a| {
            let items = match &a.kind {
                AnnotationKind::Marker(at) => {
                    occurrences(w, at).into_iter().map(LaneItem::At).collect()
                }
                AnnotationKind::Ruler(from, to) => {
                    let before = old.and_then(|o| rulers(o, &a.label)).unwrap_or_default();
                    measure(w, from, to)
                        .into_iter()
                        .enumerate()
                        .map(|(i, span)| {
                            let now = labels.length(span.end.0 - span.start.0);
                            let text = match before.get(i) {
                                Some(b) if b.end.0 - b.start.0 != span.end.0 - span.start.0 => {
                                    format!("{} → {now}", labels.length(b.end.0 - b.start.0))
                                }
                                _ => now,
                            };
                            LaneItem::Span(span, text)
                        })
                        .collect()
                }
            };
            Lane {
                label: a.label.to_string(),
                items,
            }
        })
        .collect()
}

/// Everything a renderer draws.
pub(super) struct Picture<'a> {
    /// What the waveform shows (the new one's, in a diff).
    pub(super) description: Option<String>,
    /// Markers and rulers, one lane each.
    pub(super) lanes: Vec<Lane>,
    pub(super) tracks: Vec<Track<'a>>,
    /// All differing spans (diffs only).
    pub(super) spans: Vec<Range<Tick>>,
    /// The ticks that could be shown.
    pub(super) full: Range<Tick>,
    /// Where a window starts (minus context): the first difference.
    pub(super) focus: Tick,
    pub(super) timebase: Timebase,
    /// Lines below the drawing: kind changes, end, notes.
    pub(super) details: Vec<String>,
}

impl<'a> Picture<'a> {
    /// Labels for the time axis.
    pub(super) fn time_labels(&self) -> TimeLabels {
        TimeLabels::new(self.timebase, self.full.end)
    }

    /// All signals of a waveform.
    pub(super) fn of_waveform(w: &'a Waveform) -> Self {
        let tracks = w
            .ids()
            .map(|id| {
                let side = Side { w, id };
                Track {
                    path: side.decl().path.to_string(),
                    label: label(side.decl()),
                    sides: vec![(side, Role::Only)],
                    changed: None,
                    guides: Vec::new(),
                }
            })
            .collect();
        let tracks = attach_guides(w, tracks);
        let labels = TimeLabels::new(w.timebase(), w.end());
        Picture {
            description: w.description().map(str::to_owned),
            lanes: lanes(w, None, &labels),
            tracks,
            spans: Vec::new(),
            full: Tick(0)..w.end(),
            focus: Tick(0),
            timebase: w.timebase(),
            details: w
                .log()
                .iter()
                .map(|e| log_line(&labels, e.tick, &e.text))
                .collect(),
        }
    }

    /// The differing signals of `diff(old, new)`, plus details for everything else. With
    /// `context`, the signals that don't differ too, in declaration order (removed signals
    /// after the signal that preceded them).
    pub(super) fn of_diff(
        old: &'a Waveform,
        new: &'a Waveform,
        diff: &'a Diff,
        context: bool,
    ) -> Self {
        let mut tracks: Vec<(String, Track)> = Vec::new();
        let mut spans: Vec<Range<Tick>> = Vec::new();
        let mut details = Vec::new();
        for signal in &diff.signals {
            let path = signal.path.as_str();
            let track = match (&signal.change, Side::find(old, path), Side::find(new, path)) {
                (Change::Removed, Some(o), _) => Track {
                    path: o.decl().path.to_string(),
                    label: label(o.decl()),
                    sides: vec![(o, Role::Removed)],
                    changed: None,
                    guides: Vec::new(),
                },
                (Change::Added, _, Some(n)) => Track {
                    path: n.decl().path.to_string(),
                    label: label(n.decl()),
                    sides: vec![(n, Role::Added)],
                    changed: None,
                    guides: Vec::new(),
                },
                (Change::Changed { kind, spans: s }, Some(o), Some(n)) => {
                    spans.extend(s.iter().cloned());
                    if let Some((from, to)) = kind {
                        details.push(format!(
                            "{path}: kind {} → {}",
                            kind_text(from),
                            kind_text(to)
                        ));
                    }
                    Track {
                        path: n.decl().path.to_string(),
                        label: label(n.decl()),
                        sides: Vec::new(),
                        changed: Some((o, n, s.as_slice())),
                        guides: Vec::new(),
                    }
                }
                _ => continue,
            };
            tracks.push((path.to_owned(), track));
        }
        let tracks = if context {
            with_context(old, new, tracks)
        } else {
            tracks.into_iter().map(|(_, t)| t).collect()
        };
        let tracks = attach_guides(new, tracks);
        if let Some((from, to)) = diff.end {
            details.push(format!("end: {from} → {to}"));
        }
        let labels = TimeLabels::new(new.timebase(), old.end().max(new.end()));
        let (removed, added) = (&diff.log_removed, &diff.log_added);
        for (sign, entries) in [("-", removed), ("+", added)] {
            for e in entries {
                details.push(format!("log {sign} {}", log_line(&labels, e.tick, &e.text)));
            }
        }
        for note in &diff.notes {
            details.push(note_text(note, old, new));
        }
        let focus = spans
            .iter()
            .map(|s| s.start)
            .min()
            .or(diff.end.map(|(a, b)| a.min(b)))
            .unwrap_or(Tick(0));
        let full = Tick(0)..old.end().max(new.end());
        Picture {
            description: new.description().map(str::to_owned),
            lanes: lanes(new, Some(old), &TimeLabels::new(new.timebase(), full.end)),
            tracks,
            spans,
            full,
            focus,
            timebase: new.timebase(),
            details,
        }
    }

    /// Ticks where any shown signal changes, plus the span edges: what the time axis must
    /// keep visible.
    pub(super) fn events(&self) -> Vec<Tick> {
        let mut events: Vec<Tick> = self
            .tracks
            .iter()
            .flat_map(|t| t.all_sides().into_iter().chain(t.guides.iter().copied()))
            .flat_map(|s| s.w.trace(s.id).changes().iter().map(|(t, _)| *t))
            .chain(self.spans.iter().flat_map(|s| [s.start, s.end]))
            .chain(
                self.lanes
                    .iter()
                    .flat_map(|l| l.items.iter().flat_map(LaneItem::ticks)),
            )
            .collect();
        events.sort_unstable();
        events.dedup();
        events
    }
}

/// The differing `tracks` merged with tracks for all other signals of `new`, in `new`'s
/// declaration order. A removed signal goes after the signal that preceded it in `old` and
/// still exists.
fn with_context<'a>(
    old: &'a Waveform,
    new: &'a Waveform,
    tracks: Vec<(String, Track<'a>)>,
) -> Vec<Track<'a>> {
    let mut removed_after: HashMap<Option<String>, Vec<Track>> = HashMap::new();
    let mut differing: HashMap<String, Track> = HashMap::new();
    for (path, track) in tracks {
        if track.sides.iter().any(|(_, role)| *role == Role::Removed) {
            let before = old
                .signals()
                .iter()
                .map(|d| d.path.as_str())
                .take_while(|p| *p != path)
                .filter(|p| new.lookup(p).is_some())
                .last()
                .map(str::to_owned);
            removed_after.entry(before).or_default().push(track);
        } else {
            differing.insert(path, track);
        }
    }
    let mut out: Vec<Track> = removed_after.remove(&None).unwrap_or_default();
    for id in new.ids() {
        let side = Side { w: new, id };
        let path = side.decl().path.to_string();
        out.push(differing.remove(&path).unwrap_or_else(|| Track {
            path: side.decl().path.to_string(),
            label: label(side.decl()),
            sides: vec![(side, Role::Same)],
            changed: None,
            guides: Vec::new(),
        }));
        out.extend(removed_after.remove(&Some(path)).unwrap_or_default());
    }
    out
}

/// A y-axis: how values map to positions, and the labels to show.
pub(super) struct YAxis {
    /// Positions of the bottom and top of the axis.
    pub(super) low: f64,
    pub(super) high: f64,
    /// Continuous axes only.
    scale: Scale,
    /// Discrete axes: the level of each value key (see [`discrete_key`]).
    levels: Option<HashMap<String, usize>>,
    /// Labels at positions; on discrete axes one per level, bottom to top.
    pub(super) ticks: Vec<(f64, String)>,
    /// How many of `ticks` (at the start) label the ends of a continuous axis.
    ends: usize,
    /// How many of `ticks` (after the ends) label guide values.
    guides: usize,
    /// Lines below the plot (`#n` → text).
    pub(super) legend: Vec<String>,
}

impl YAxis {
    /// An axis for `sides` (all of one category; the last one is the new side and decides the
    /// scale and the order of enum variants).
    pub(super) fn new(sides: &[Side]) -> Self {
        let last = sides.last().expect("at least one side");
        match last.category() {
            Category::Number => Self::numeric(sides, last.decl()),
            Category::Bool => Self::discrete(&["0".into(), "1".into()], false),
            Category::Enum => {
                let mut names: Vec<String> = Vec::new();
                for side in sides.iter().rev() {
                    if let Kind::Enum { variants } = &side.decl().kind {
                        for v in variants {
                            if !names.iter().any(|n| **n == **v) {
                                names.push(v.to_string());
                            }
                        }
                    }
                }
                Self::discrete(&names, false)
            }
            Category::Text => {
                // First appearance in time, accepted before new at the same tick.
                let mut seen: Vec<(Tick, usize, &str)> = sides
                    .iter()
                    .enumerate()
                    .flat_map(|(i, s)| {
                        s.w.trace(s.id)
                            .changes()
                            .iter()
                            .filter_map(move |(t, v)| match v {
                                Value::Text(text) => Some((*t, i, &**text)),
                                _ => None,
                            })
                    })
                    .collect();
                seen.sort_by_key(|(t, i, _)| (*t, *i));
                let mut names: Vec<String> = Vec::new();
                for (_, _, text) in seen {
                    if !names.iter().any(|n| n == text) {
                        names.push(text.to_owned());
                    }
                }
                let numbered = names.iter().any(|n| n.chars().count() > MAX_TEXT_LABEL);
                Self::discrete(&names, numbered)
            }
        }
    }

    /// Ints and reals: from the smallest to the largest defined value of all sides, labelled
    /// at both ends, at round values in between (linear) or at powers of ten (symlog). `decl`
    /// (the new side's) decides the scale and how labels are written.
    fn numeric(sides: &[Side], decl: &SignalDecl) -> Self {
        let scale = decl.display.scale;
        let mut ends = 0;
        let mut low: Option<(f64, String)> = None;
        let mut high: Option<(f64, String)> = None;
        for side in sides {
            for (_, value) in side.w.trace(side.id).changes() {
                let Some(x) = number(side.decl(), value) else {
                    continue;
                };
                if low.as_ref().is_none_or(|(l, _)| x < *l) {
                    low = Some((x, number_label(side.decl(), value, x)));
                }
                if high.as_ref().is_none_or(|(h, _)| x > *h) {
                    high = Some((x, number_label(side.decl(), value, x)));
                }
            }
        }
        let (low, high, ticks) = match (low, high) {
            (Some((low, bottom)), Some((high, top))) => {
                let (low, high) = (transform(low, scale), transform(high, scale));
                let mut ticks = if high > low {
                    vec![(low, bottom), (high, top)]
                } else {
                    vec![(high, top)]
                };
                ends = ticks.len();
                match scale {
                    Scale::SymLog => ticks.extend(decades(low, high)),
                    Scale::Linear => ticks.extend(round_ticks(decl, low, high)),
                }
                (low, high, ticks)
            }
            _ => (0.0, 0.0, Vec::new()),
        };
        YAxis {
            low,
            high,
            scale,
            levels: None,
            ticks,
            ends,
            guides: 0,
            legend: Vec::new(),
        }
    }

    /// Bools, enums, texts: one level per name, `0..n` bottom to top.
    fn discrete(names: &[String], numbered: bool) -> Self {
        #[allow(clippy::cast_precision_loss, reason = "a few levels")]
        let high = names.len().saturating_sub(1) as f64;
        let mut legend = Vec::new();
        let ticks = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let text = if numbered {
                    let mut entry = format!("#{i} ");
                    write_escaped(&mut entry, name).expect("writing to a String");
                    legend.push(entry);
                    format!("#{i}")
                } else {
                    let mut label = String::new();
                    write_escaped(&mut label, name).expect("writing to a String");
                    truncate(&label, MAX_Y_LABEL, '…')
                };
                #[allow(clippy::cast_precision_loss, reason = "a few levels")]
                (i as f64, text)
            })
            .collect();
        YAxis {
            low: 0.0,
            high,
            scale: Scale::Linear,
            levels: Some(names.iter().cloned().zip(0..).collect()),
            ticks,
            ends: 0,
            guides: 0,
            legend,
        }
    }

    /// Whether all values are equal (or there are none): such plots need no height.
    pub(super) fn is_flat(&self) -> bool {
        self.levels.is_none() && self.high <= self.low
    }

    /// The labels in the order to place them when not all fit: the ends of a continuous axis
    /// first (the smallest and largest value always keep their label), then top-down.
    /// Labels in the order renderers place them, skipping those too close to placed ones: guide
    /// values (what a reader checks against), then the ends, then the round values in between,
    /// each from the top.
    pub(super) fn ticks_by_priority(&self) -> Vec<(f64, String)> {
        let (ends, rest) = self.ticks.split_at(self.ends);
        let (guides, rest) = rest.split_at(self.guides);
        let from_top = |ticks: &[(f64, String)]| {
            let mut ticks = ticks.to_vec();
            ticks.sort_by(|a, b| b.0.total_cmp(&a.0));
            ticks
        };
        from_top(guides)
            .into_iter()
            .chain(ends.iter().cloned())
            .chain(from_top(rest))
            .collect()
    }

    /// Labels the values of `guides` on a number axis (other than the ends), replacing round
    /// values at the same position.
    fn label_guides(&mut self, guides: &[Side]) {
        if self.levels.is_some() {
            return;
        }
        let mut labels: Vec<(f64, String)> = Vec::new();
        for guide in guides {
            for (_, value) in guide.w.trace(guide.id).changes() {
                let Some(x) = number(guide.decl(), value) else {
                    continue;
                };
                let position = transform(x, self.scale);
                let taken = self.ticks[..self.ends]
                    .iter()
                    .chain(&labels)
                    .any(|(p, _)| (p - position).abs() < 1e-9);
                if !taken {
                    labels.push((position, number_label(guide.decl(), value, x)));
                }
            }
        }
        let rounds: Vec<(f64, String)> = self.ticks[self.ends..]
            .iter()
            .filter(|(p, _)| labels.iter().all(|(l, _)| (l - p).abs() > 1e-9))
            .cloned()
            .collect();
        self.guides = labels.len();
        self.ticks.truncate(self.ends);
        self.ticks.extend(labels);
        self.ticks.extend(rounds);
    }

    /// Whether guide values are labelled; such plots get more height, so the labels fit.
    pub(super) fn has_guides(&self) -> bool {
        self.guides > 0
    }

    /// The number of levels of a discrete axis; `None` for continuous axes.
    pub(super) fn level_count(&self) -> Option<usize> {
        self.levels.as_ref().map(HashMap::len)
    }

    /// The axis position of a value; `None` for undefined values (nothing drawn).
    #[allow(clippy::cast_precision_loss, reason = "a few levels")]
    pub(super) fn position(&self, decl: &SignalDecl, value: &Value) -> Option<f64> {
        match &self.levels {
            None => number(decl, value).map(|x| transform(x, self.scale)),
            Some(levels) => discrete_key(decl, value)
                .and_then(|key| levels.get(&key))
                .map(|&level| level as f64),
        }
    }

    /// `position` as a fraction from the bottom (0) to the top (1); 0.5 on a flat axis.
    pub(super) fn fraction(&self, position: f64) -> f64 {
        if self.high > self.low {
            (position - self.low) / (self.high - self.low)
        } else {
            0.5
        }
    }
}

/// The key of a bool, enum or text value on a discrete axis: `0`/`1`, the label, the text.
fn discrete_key(decl: &SignalDecl, value: &Value) -> Option<String> {
    match (value, &decl.kind) {
        (Value::Bool(b), _) => Some(if *b { "1" } else { "0" }.to_owned()),
        (Value::Enum(i), Kind::Enum { variants }) => Some(variants[*i as usize].to_string()),
        (Value::Text(text), _) => Some(text.to_string()),
        _ => None,
    }
}

/// A number label: the value as shown elsewhere, or `1.7e38` if that is too long.
fn number_label(decl: &SignalDecl, value: &Value, x: f64) -> String {
    let text = value_text(decl, value);
    if text.chars().count() <= MAX_NUMBER_LABEL {
        text
    } else {
        format!("{x:.1e}")
    }
}

/// Labels at round values (1, 2, 5 × 10ⁿ apart, or powers of two for hex and binary ints; about
/// 4 steps over the range) strictly between
/// `low` and `high`, not closer than half a step to either end. Ints get integer steps, reals
/// steps of at least one unit of their last decimal.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "a few labels on a display axis"
)]
fn round_ticks(decl: &SignalDecl, low: f64, high: f64) -> Vec<(f64, String)> {
    let finest = match decl.kind {
        Kind::Real { prec } => 10f64.powi(-i32::from(prec)),
        _ => 1.0,
    };
    let raw = ((high - low) / 4.0).max(finest);
    let step = if matches!(decl.kind, Kind::Int { .. }) && decl.display.radix != Radix::Dec {
        // Hex and binary: powers of two, so labels are round in that radix.
        2f64.powf(raw.log2().ceil())
    } else {
        let base = 10f64.powf(raw.log10().floor());
        [1.0, 2.0, 5.0, 10.0]
            .into_iter()
            .map(|m| m * base)
            .find(|s| *s >= raw * 0.999)
            .unwrap_or(10.0 * base)
            .max(finest)
    };
    let (first, last) = ((low / step).ceil() as i64, (high / step).floor() as i64);
    if last - first > 20 {
        return Vec::new();
    }
    (first..=last)
        .map(|k| k as f64 * step)
        .filter(|x| x - low >= step / 2.0 && high - x >= step / 2.0)
        .map(|x| {
            let value = match decl.kind {
                Kind::Real { prec } => {
                    Value::Real((x * 10f64.powi(i32::from(prec))).round() as i64)
                }
                _ => Value::Int(x.round() as i128),
            };
            (x, number_label(decl, &value, x))
        })
        .collect()
}

/// Symlog ticks at ±1, ±10, ±100, … strictly between `low` and `high` (axis positions):
/// `10`, `1000`, `1e7`.
fn decades(low: f64, high: f64) -> Vec<(f64, String)> {
    let mut ticks = Vec::new();
    for exponent in 0..=38 {
        for sign in [1.0, -1.0] {
            let x = sign * 10f64.powi(exponent);
            let position = transform(x, Scale::SymLog);
            if low < position && position < high {
                let minus = if sign < 0.0 { "-" } else { "" };
                let label = if exponent <= 6 {
                    format!("{minus}{}", 10u64.pow(exponent.unsigned_abs()))
                } else {
                    format!("{minus}1e{exponent}")
                };
                ticks.push((position, label));
            }
        }
    }
    ticks
}

/// A defined int or real value as a number; display only, so `f64` precision is fine.
#[allow(clippy::cast_precision_loss, reason = "plot positions only")]
fn number(decl: &SignalDecl, value: &Value) -> Option<f64> {
    match (value, &decl.kind) {
        (Value::Int(i), _) => Some(*i as f64),
        (Value::Real(v), Kind::Real { prec }) => Some(*v as f64 / 10f64.powi(i32::from(*prec))),
        _ => None,
    }
}

/// Position on a continuous axis. Symlog: linear within ±1, log10 beyond.
fn transform(x: f64, scale: Scale) -> f64 {
    match scale {
        Scale::Linear => x,
        Scale::SymLog => x.signum() * (1.0 + x.abs()).log10(),
    }
}

/// Whether a column shows a tick inside one of `spans`.
/// Whether a plot sample starts in `column`: the first column of a tick or of a folded stretch.
pub(super) fn starts_sample(column: &Column) -> bool {
    matches!(
        column,
        Column::Tick { first: true, .. } | Column::Gap { index: 0, .. }
    )
}

/// The first column showing `tick`: its own, or the folded stretch containing it.
pub(super) fn column_of(columns: &[Column], tick: Tick) -> Option<usize> {
    columns.iter().position(|c| match c {
        Column::Tick { tick: t, .. } => *t == tick,
        Column::Gap { range, .. } => range.contains(&tick),
    })
}

pub(super) fn column_in(column: &Column, spans: &[Range<Tick>]) -> bool {
    match column {
        Column::Tick { tick, .. } => spans.iter().any(|s| s.contains(tick)),
        Column::Gap { range, .. } => spans
            .iter()
            .any(|s| s.start < range.end && range.start < s.end),
    }
}

/// The smallest of 1, 2, 5, 10, 20, 50, … that is at least `min`.
pub(super) fn nice_step(min: u64) -> u64 {
    let mut base = 1u64;
    loop {
        for m in [1, 2, 5] {
            if m * base >= min {
                return m * base;
            }
        }
        base = base.saturating_mul(10);
    }
}

/// `text` cut to at most `width` chars, ending in `ellipsis` if cut.
pub(super) fn truncate(text: &str, width: usize, ellipsis: char) -> String {
    if text.chars().count() <= width {
        text.to_owned()
    } else if width == 0 {
        String::new()
    } else {
        let mut cut: String = text.chars().take(width - 1).collect();
        cut.push(ellipsis);
        cut
    }
}

/// A value as text: ints in the signal's radix, reals with their precision, text quoted like in
/// snapshot files when needed.
pub(crate) fn value_text(decl: &SignalDecl, value: &Value) -> String {
    match value {
        Value::Undefined => "x".to_owned(),
        Value::Bool(b) => u8::from(*b).to_string(),
        Value::Int(i) => {
            let sign = if *i < 0 { "-" } else { "" };
            match decl.display.radix {
                Radix::Dec => i.to_string(),
                Radix::Hex => format!("{sign}0x{:x}", i.unsigned_abs()),
                Radix::Bin => format!("{sign}0b{:b}", i.unsigned_abs()),
            }
        }
        Value::Enum(index) => match &decl.kind {
            Kind::Enum { variants } => variants[*index as usize].to_string(),
            _ => unreachable!("waveform invariant: enum values only on enum signals"),
        },
        Value::Real(v) => match decl.kind {
            Kind::Real { prec } => format_fixed(*v, prec),
            _ => unreachable!("waveform invariant: real values only on real signals"),
        },
        Value::Text(text) => {
            let mut out = String::new();
            write_escaped(&mut out, text).expect("writing to a String");
            out
        }
    }
}

/// The path, plus the unit in brackets.
fn label(decl: &SignalDecl) -> String {
    match &decl.display.unit {
        Some(unit) => format!("{} [{unit}]", decl.path),
        None => decl.path.to_string(),
    }
}

/// `int u8`, `real prec=2`, `enum`, …
fn kind_text(kind: &Kind) -> String {
    match kind {
        Kind::Int { signed, bits } => format!("int {}{bits}", if *signed { 'i' } else { 'u' }),
        Kind::Real { prec } => format!("real prec={prec}"),
        other => other.keyword().to_owned(),
    }
}

/// `tick`, or `cycle (10ms)`.
/// A log entry with its time: `27.6 s  raised …`, or `138 cycles  raised …` without a period.
fn log_line(labels: &TimeLabels, tick: Tick, text: &str) -> String {
    format!("{}  {text}", labels.length(tick.0))
}

pub(super) fn timebase_text(tb: Timebase) -> String {
    match tb.period {
        Some(p) => format!("{} ({})", tb.unit.as_str(), format_duration(p)),
        None => tb.unit.as_str().to_owned(),
    }
}

/// Labels of the time axis: tick numbers, or the time in one unit if the tick period is known.
#[derive(Debug, Clone, Copy)]
pub(super) struct TimeLabels {
    timebase: Timebase,
    /// Unit name and nanoseconds per unit, if the period is known.
    unit: Option<(&'static str, u128)>,
}

impl TimeLabels {
    /// The unit is the largest of s, ms, us and ns that `end` spans at least 10 times, so labels
    /// are short and mostly whole.
    pub(super) fn new(timebase: Timebase, end: Tick) -> Self {
        const UNITS: [(&str, u128); 4] = [
            ("s", 1_000_000_000),
            ("ms", 1_000_000),
            ("us", 1_000),
            ("ns", 1),
        ];
        let unit = timebase.period.map(|p| {
            let span = p.as_nanos() * u128::from(end.0);
            UNITS
                .into_iter()
                .find(|&(_, scale)| span >= 10 * scale)
                .unwrap_or(UNITS[3])
        });
        Self { timebase, unit }
    }

    /// `40` (ticks, or ms if the unit is ms), `2.5`.
    pub(super) fn label(&self, tick: Tick) -> String {
        let (Some((_, scale)), Some(period)) = (self.unit, self.timebase.period) else {
            return tick.0.to_string();
        };
        let nanos = period.as_nanos() * u128::from(tick.0);
        let (whole, frac) = (nanos / scale, nanos % scale);
        if frac == 0 {
            return whole.to_string();
        }
        let digits = scale.ilog10() as usize;
        let frac = format!("{frac:0digits$}");
        format!("{whole}.{}", frac.trim_end_matches('0'))
    }

    /// A distance of `ticks`: `50 ms`, or `5 cycles` without a period.
    pub(super) fn length(&self, ticks: u64) -> String {
        if let Some((unit, _)) = self.unit {
            return format!("{} {unit}", self.label(Tick(ticks)));
        }
        let name = self.timebase.unit.as_str();
        if ticks == 1 {
            format!("1 {name}")
        } else {
            format!("{ticks} {name}s")
        }
    }

    /// `tick`, `cycle`, or `ms (10ms/cycle)`.
    pub(super) fn caption(&self) -> String {
        match (self.unit, self.timebase.period) {
            (Some((unit, _)), Some(period)) => format!(
                "{unit} ({}/{})",
                format_duration(period),
                self.timebase.unit.as_str()
            ),
            _ => self.timebase.unit.as_str().to_owned(),
        }
    }
}

/// Hints as in a snapshot file: `unit=bar radix=hex scale=symlog tol=0.05`, or `none`.
fn hints_text(decl: &SignalDecl) -> String {
    let mut parts = Vec::new();
    if let Some(unit) = &decl.display.unit {
        let mut part = "unit=".to_owned();
        write_escaped(&mut part, unit).expect("writing to a String");
        parts.push(part);
    }
    match decl.display.radix {
        Radix::Dec => {}
        Radix::Hex => parts.push("radix=hex".into()),
        Radix::Bin => parts.push("radix=bin".into()),
    }
    if decl.display.scale == Scale::SymLog {
        parts.push("scale=symlog".into());
    }
    if decl.display.interpolation == Interpolation::Linear {
        parts.push("interp=linear".into());
    }
    if let Some(target) = &decl.display.guide {
        parts.push(format!("guide={target}"));
    }
    if let Kind::Real { prec } = decl.kind {
        if decl.compare.tolerance != 0 {
            parts.push(format!(
                "tol={}",
                format_fixed(decl.compare.tolerance, prec)
            ));
        }
    }
    if parts.is_empty() {
        "none".into()
    } else {
        parts.join(" ")
    }
}

fn note_text(note: &Note, old: &Waveform, new: &Waveform) -> String {
    match note {
        Note::Timebase { old, new } => {
            format!(
                "timebase: {} → {}",
                timebase_text(*old),
                timebase_text(*new)
            )
        }
        Note::SignalOrder => "signal order changed".to_owned(),
        Note::Hints { path, .. } => {
            let hints = |w: &Waveform| {
                w.lookup(path.as_str())
                    .map_or_else(String::new, |id| hints_text(w.decl(id)))
            };
            format!("{path}: hints {} → {}", hints(old), hints(new))
        }
        Note::Description { old, new } => {
            let text = |d: &Option<String>| d.clone().unwrap_or_else(|| "none".into());
            format!("description: {} → {}", text(old), text(new))
        }
        Note::LogOrder => "log entries reordered".to_owned(),
        Note::Annotations { removed, added } => {
            let lines: Vec<String> = removed
                .iter()
                .map(|l| format!("- {l}"))
                .chain(added.iter().map(|l| format!("+ {l}")))
                .collect();
            if lines.is_empty() {
                "markers/rulers reordered".to_owned()
            } else {
                format!("markers/rulers: {}", lines.join(", "))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, Recorder, Timebase, diff};

    /// A 10 ms cycle waveform: `on` rises at 2, `out` rises `delay` cycles later.
    fn delayed(delay: u64, describe: &str) -> Waveform {
        let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(10)));
        rec.describe(describe);
        rec.ruler("delay", Event::rise("on"), Event::rise("out"));
        let (on, out) = (rec.bool("on"), rec.bool("out"));
        for t in 0..20 {
            rec.tick(t);
            rec.set(on, t >= 2);
            rec.set(out, t >= 2 + delay);
        }
        rec.finish()
    }

    #[test]
    fn ruler_lengths_show_old_and_new_in_a_diff() {
        let (old, new) = (delayed(5, "old"), delayed(6, "new"));
        let d = diff(&old, &new);
        let picture = Picture::of_diff(&old, &new, &d, false);
        assert_eq!(picture.description.as_deref(), Some("new"));
        assert_eq!(
            picture.lanes,
            [Lane {
                label: "delay".into(),
                items: vec![LaneItem::Span(Tick(2)..Tick(8), "50 ms → 60 ms".into())],
            }]
        );
        assert!(
            picture
                .details
                .contains(&"description: old → new".to_owned())
        );
    }

    #[test]
    fn log_entries_are_listed_with_their_time() {
        let record = |text: &str| {
            let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(100)));
            let on = rec.bool("on");
            rec.set(on, false);
            rec.tick(25);
            rec.log(text);
            rec.tick(99);
            rec.finish()
        };
        let old = record("raised alarms.a");
        assert_eq!(
            Picture::of_waveform(&old).details,
            ["2.5 s  raised alarms.a"]
        );
        let new = record("raised alarms.b");
        let d = diff(&old, &new);
        assert_eq!(
            Picture::of_diff(&old, &new, &d, false).details,
            [
                "log - 2.5 s  raised alarms.a",
                "log + 2.5 s  raised alarms.b"
            ]
        );
        let mut rec = Recorder::new(Timebase::ticks());
        rec.tick(3);
        rec.log("x");
        assert_eq!(Picture::of_waveform(&rec.finish()).details, ["3 ticks  x"]);
        let note = note_text(&Note::LogOrder, &old, &new);
        assert_eq!(note, "log entries reordered");
    }

    #[test]
    fn annotation_changes_are_notes() {
        let old = delayed(5, "same");
        let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(10)));
        rec.describe("same");
        rec.marker("start", Event::rise("on"));
        let (on, out) = (rec.bool("on"), rec.bool("out"));
        for t in 0..20 {
            rec.tick(t);
            rec.set(on, t >= 2);
            rec.set(out, t >= 7);
        }
        let new = rec.finish();
        let d = diff(&old, &new);
        assert!(!d.is_empty(), "annotations are part of the file");
        assert_eq!(
            d.notes,
            [Note::Annotations {
                removed: vec!["ruler delay on:rise out:rise".into()],
                added: vec!["marker start on:rise".into()],
            }]
        );
    }

    /// `value` (1) and `limit` (5), `limit` a guide for the signal at `target`.
    fn guided(target: &str) -> Waveform {
        let mut rec = Recorder::new(Timebase::ticks());
        let value = rec.int::<i32>("value");
        let limit = rec.int::<i32>("limit");
        rec.set(value, 1);
        rec.set(limit, 5);
        rec.guide(limit, if target == "value" { value } else { limit });
        rec.finish()
    }

    #[test]
    fn guides_move_into_their_target_plot() {
        let w = guided("value");
        let picture = Picture::of_waveform(&w);
        let paths: Vec<&str> = picture.tracks.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths, ["value"]);
        assert_eq!(picture.tracks[0].guides.len(), 1);
        let axis = &picture.tracks[0].axes()[0];
        assert_eq!(
            (axis.low, axis.high),
            (1.0, 5.0),
            "the axis covers the guide"
        );
        assert_eq!(axis.legend, ["guides: limit"]);
    }

    #[test]
    fn guide_values_are_labelled_first() {
        let mut rec = Recorder::new(Timebase::ticks());
        let value = rec.int::<i32>("value");
        let limit = rec.int::<i32>("limit");
        rec.guide(limit, value);
        rec.set(limit, 4);
        for (t, v) in [0, 10].into_iter().enumerate() {
            rec.tick(t as u64);
            rec.set(value, v);
        }
        let w = rec.finish();
        let picture = Picture::of_waveform(&w);
        let axis = &picture.tracks[0].axes()[0];
        let labels: Vec<String> = axis
            .ticks_by_priority()
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(
            labels[..3],
            ["4", "0", "10"],
            "guide, then the ends: {labels:?}"
        );
        assert_eq!(
            labels.iter().filter(|l| *l == "4").count(),
            1,
            "no round 4 twice"
        );
        assert!(axis.has_guides());
    }

    #[test]
    fn a_guide_for_itself_is_a_plain_signal() {
        let w = guided("limit");
        let picture = Picture::of_waveform(&w);
        assert_eq!(picture.tracks.len(), 2);
        assert!(picture.tracks.iter().all(|t| t.guides.is_empty()));
    }

    #[test]
    fn time_labels() {
        use std::time::Duration;

        let ticks = TimeLabels::new(Timebase::ticks(), Tick(100));
        assert_eq!(
            (ticks.label(Tick(40)), ticks.caption()),
            ("40".into(), "tick".into())
        );

        let ms = TimeLabels::new(Timebase::cycles(Duration::from_millis(10)), Tick(24));
        assert_eq!(ms.label(Tick(4)), "40");
        assert_eq!(ms.caption(), "ms (10ms/cycle)");

        let s = TimeLabels::new(Timebase::cycles(Duration::from_millis(10)), Tick(5000));
        assert_eq!(
            (s.label(Tick(150)), s.label(Tick(1000))),
            ("1.5".into(), "10".into())
        );
        assert_eq!(s.caption(), "s (10ms/cycle)");

        let us = TimeLabels::new(Timebase::cycles(Duration::from_nanos(2500)), Tick(10));
        assert_eq!(
            (us.label(Tick(3)), us.caption()),
            ("7.5".into(), "us (2500ns/cycle)".into())
        );
    }

    #[test]
    fn nice_steps() {
        assert_eq!(
            [1, 2, 3, 6, 11, 21, 51].map(nice_step),
            [1, 2, 5, 10, 20, 50, 100]
        );
    }

    #[test]
    fn truncated_labels() {
        assert_eq!(truncate("Run", 5, '…'), "Run");
        assert_eq!(truncate("Starting", 5, '…'), "Star…");
        assert_eq!(truncate("Run", 1, '…'), "…");
        assert_eq!(truncate("Run", 0, '…'), "");
    }

    #[test]
    fn value_texts() {
        let mut rec = Recorder::new(Timebase::ticks());
        let h = rec.int::<i16>("h");
        let b = rec.int::<u8>("b");
        rec.radix(h, Radix::Hex);
        rec.radix(b, Radix::Bin);
        let w = rec.finish();
        assert_eq!(value_text(w.decl(h.id()), &Value::Int(-255)), "-0xff");
        assert_eq!(value_text(w.decl(b.id()), &Value::Int(5)), "0b101");
    }

    #[test]
    fn discrete_axes() {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        let state = rec.enumeration("state", ["Idle", "Run", "Fault"]);
        let note = rec.text("note");
        rec.set(on, true);
        rec.set(state, "Run");
        rec.set(note, "a rather long message");
        rec.tick(1);
        rec.set(note, "ok");
        let w = rec.finish();
        let side = |id| Side { w: &w, id };
        let labels = |axis: &YAxis| {
            axis.ticks
                .iter()
                .map(|(_, l)| l.clone())
                .collect::<Vec<_>>()
        };

        assert_eq!(labels(&YAxis::new(&[side(on.id())])), ["0", "1"]);
        assert_eq!(
            labels(&YAxis::new(&[side(state.id())])),
            ["Idle", "Run", "Fault"]
        );
        let text_axis = YAxis::new(&[side(note.id())]);
        assert_eq!(labels(&text_axis), ["#0", "#1"]);
        assert_eq!(text_axis.legend, [r#"#0 "a rather long message""#, "#1 ok"]);
    }

    #[test]
    fn symlog_axes_label_decades() {
        let mut rec = Recorder::new(Timebase::ticks());
        let flow = rec.int::<i32>("flow");
        rec.scale(flow, Scale::SymLog);
        rec.set(flow, -50);
        rec.tick(1);
        rec.set(flow, 20_000);
        let w = rec.finish();
        let axis = YAxis::new(&[Side {
            w: &w,
            id: flow.id(),
        }]);
        let mut ticks = axis.ticks.clone();
        ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
        let labels: Vec<_> = ticks.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(
            labels,
            [
                "-50", "-10", "-1", "1", "10", "100", "1000", "10000", "20000"
            ]
        );
    }

    #[test]
    fn linear_axes_label_round_values() {
        let labels = |values: &[i32], hex: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let n = rec.int::<i32>("n");
            if hex {
                rec.radix(n, Radix::Hex);
            }
            for (t, v) in (0u64..).zip(values) {
                rec.tick(t);
                rec.set(n, *v);
            }
            let w = rec.finish();
            let axis = YAxis::new(&[Side { w: &w, id: n.id() }]);
            let mut ticks = axis.ticks.clone();
            ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
            ticks.into_iter().map(|(_, l)| l).collect::<Vec<_>>()
        };
        assert_eq!(labels(&[0, 320], false), ["0", "100", "200", "320"]);
        assert_eq!(labels(&[-7, 3], false), ["-7", "0", "3"]); // -5 is too close to -7
        assert_eq!(labels(&[0, 2], false), ["0", "1", "2"]);
        assert_eq!(labels(&[0, 1], false), ["0", "1"]);
        assert_eq!(
            labels(&[0, 0x100], true),
            ["0x0", "0x40", "0x80", "0xc0", "0x100"]
        );
        assert_eq!(labels(&[5, 5], false), ["5"]);
    }

    #[test]
    fn real_axes_step_in_their_precision() {
        let mut rec = Recorder::new(Timebase::ticks());
        let p = rec.real("p", 2);
        rec.set(p, 0.0);
        rec.tick(1);
        rec.set(p, 0.03);
        let w = rec.finish();
        let axis = YAxis::new(&[Side { w: &w, id: p.id() }]);
        let mut ticks = axis.ticks.clone();
        ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
        let labels: Vec<_> = ticks.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["0.00", "0.01", "0.02", "0.03"]);
    }

    #[test]
    fn enum_order_follows_the_new_side() {
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.enumeration("s", ["Idle", "Gone"]);
        rec.set(s, "Idle");
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let s = rec.enumeration("s", ["Run", "Idle"]);
        rec.set(s, "Run");
        let new = rec.finish();
        let axis = YAxis::new(&[
            Side {
                w: &old,
                id: s.id(),
            },
            Side {
                w: &new,
                id: s.id(),
            },
        ]);
        let labels: Vec<_> = axis.ticks.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["Run", "Idle", "Gone"]);
    }
}
