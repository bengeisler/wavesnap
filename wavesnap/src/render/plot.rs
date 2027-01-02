//! What to draw, independent of the output: a [`Picture`] of tracks, each with its y-axes.
//! Shared by the terminal and the SVG renderer, so both show the same thing.
//!
//! - A **track** is one signal: one side (plain view, added, removed) or two (accepted and new).
//! - A **y-axis** maps values to positions: continuous for ints and reals (linear or symlog),
//!   one level per value for bools, enum variants and texts. It also holds the labels and, for
//!   long texts, the `#n` legend. Accepted and new share one axis if they are of one category.

use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::iter;
use std::ops::Range;
use std::rc::Rc;

use super::arrows::{self, Arrow};
use super::difference::{Difference, Differences};
use super::layout::Column;
use super::log::{Entry, entries, that_fit};
use super::markers::{Marker, not_found};
use super::names::Names;
use super::path::Path;
use super::pictures::{self, Hidden};
use super::sides::Sides;
use super::summary::{Visible, not_in_picture, summary, within_tolerance};
use super::together::{add_peers, share_axes};
use super::traffic::Extras;
use super::x_axis::XAxis;
use crate::annotation::{Annotation, LengthUnit, Stretch};
use crate::diff::{Change, Diff, MessageDiff, deviates, deviations};
use crate::format::escape::write_escaped;
use crate::format::write::{format_duration, write_message};
use crate::recording::over::{Reach, align};
use crate::recording::{Message, Reader, Recording};
use crate::representation::{Block, Curves, Laid, Output, lay_out};
use crate::signal::{Kind, SignalDecl, SignalId};
use crate::time::{Tick, Timebase, merged};
use crate::value::{Value, format_fixed, quantize};
use crate::view::{Interpolation, Look, Plot, Radix, Scale, View};

/// Widest y label; renderers cut longer enum and text labels. Longer decimal numbers switch to
/// `1.7e38`, if that still tells the labels of an axis apart.
const MAX_Y_LABEL: usize = 16;
/// Longest hex or binary label: all of `u64` in hex, and 16 bits in groups of four. Longer binary numbers are
/// written in hex.
const MAX_RADIX_LABEL: usize = 21;
/// A number with more values than this is no register, but a counter, for example.
const MAX_WORDS: usize = 64;
/// Longest decimal written in full where shorter forms look alike: all 64-bit values.
const MAX_EXACT_LABEL: usize = 21;
/// Texts up to this length label the y-axis directly; longer ones get `#n` and a legend.
const MAX_TEXT_LABEL: usize = 12;
/// The same for the names of states, which aren't at the axis.
const MAX_STATE_NAME: usize = 32;
/// Most labelled levels of a discrete axis; with more levels, only every n-th has a label.
const MAX_LEVEL_LABELS: usize = 64;
/// Most entries of a text legend.
const MAX_LEGEND: usize = 32;
/// References with more values than this are curves, not limits: their values get no labels.
const MAX_REFERENCE_LABELS: usize = 16;

/// What a signal's y-axis shows. Sides of different categories never share an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Category {
    Bool,
    /// A bool whose states are drawn as heights.
    Switch,
    Number,
    /// A number whose bits matter, such as a controlword.
    Word,
    Enum,
    Text,
}

impl Category {
    /// Whether values are states, and not a curve.
    pub(super) fn has_states(self) -> bool {
        matches!(
            self,
            Category::Switch | Category::Word | Category::Enum | Category::Text
        )
    }
}

/// A view with the curves it has for a recording.
pub(super) struct Shown<'v> {
    title: Option<&'v str>,
    view: &'v View,
    pub(super) curves: Curves,
    /// What changes steadily between two values.
    steady: HashSet<&'v str>,
    /// The numbers that are registers.
    words: HashSet<&'v str>,
    names: Names<'v>,
    sides: Sides,
    /// The positions of messages between curves, in the accepted recording and in the new one.
    arrows: [Vec<usize>; 2],
    /// Where only one of two recordings goes on, if the test fails because of that.
    rest: Option<Range<Tick>>,
}

impl<'v> Shown<'v> {
    /// For drawing the difference of two recordings.
    fn of_diff(view: &'v View, old: &'v Recording, new: &'v Recording, diff: &Diff) -> Self {
        Self {
            rest: diff.end.map(|(old, new)| old.min(new)..old.max(new)),
            ..Self::new(view, new, Some(old))
        }
    }

    /// For drawing `w`, and `old` in a diff. A representation without curves is shown as [`Plot::all`].
    pub(super) fn new(view: &'v View, w: &'v Recording, old: Option<&'v Recording>) -> Self {
        let rows = match view.output() {
            Output::Drawing => view.lay_out(w),
            Output::Table => Vec::new(),
        };
        let has_curves = |rows: &[Laid]| rows.iter().flat_map(|r| &r.blocks).any(Block::is_curve);
        let is_empty = rows.iter().all(|row| row.blocks.is_empty());
        let curves = if view.output() == Output::Drawing && (is_empty || has_curves(&rows)) {
            Curves::of(rows)
        } else {
            let mut curves = Curves::of(lay_out(&Plot::all(), w));
            curves.annotations = Curves::of(rows).annotations;
            curves
        };
        let words = words(view, &curves, &[Some(w), old]);
        let of_old = old.map_or_else(Vec::new, |old| {
            if view.output() != Output::Drawing {
                return Vec::new();
            }
            let rows = view.lay_out_accepted(old, w);
            if has_curves(&rows) {
                Curves::of(rows).arrows
            } else {
                Curves::of(lay_out(&Plot::all(), old)).arrows
            }
        });
        Self {
            title: view.title.as_deref(),
            rest: None,
            arrows: [of_old, curves.arrows.clone()],
            view,
            curves,
            words,
            steady: (w.signals().iter())
                .chain(old.into_iter().flat_map(Recording::signals))
                .filter(|decl| decl.steady == Some(true))
                .map(|decl| decl.path.as_str())
                .collect(),
            names: Names::new(view, old.into_iter().chain([w]).collect()),
            sides: Sides::of(view),
        }
    }

    /// The name of a signal as it is next to its plot.
    pub(super) fn heading(&self, decl: &SignalDecl) -> String {
        self.names.signal(decl)
    }

    pub(super) fn annotations(&self) -> &[Annotation] {
        &self.curves.annotations
    }

    /// The signals with a curve of their difference.
    pub(super) fn differences(&self) -> impl Iterator<Item = &str> {
        self.curves.differences.iter().map(|path| &**path)
    }

    /// The registers with rows for some of their bits, and the names of those.
    pub(super) fn bits(&self) -> impl Iterator<Item = (&str, &[(u32, Box<str>)])> {
        self.curves.bits()
    }

    /// The names of the bits of a signal, in order: those of the view, and of the rows below it.
    fn bit_names(&self, path: &str) -> Vec<(u32, Box<str>)> {
        let of_view = self.view.register_of(path);
        let of_view = of_view.and_then(|i| self.view.registers().nth(i));
        let of_rows = self.bits().find(|(register, _)| *register == path);
        let all = (of_view.into_iter()).chain(of_rows.map(|(_, names)| names));
        let mut names: Vec<(u32, Box<str>)> = all.flatten().cloned().collect();
        // Of two names, that of the view is the first one.
        names.sort_by_key(|(bit, _)| *bit);
        names.dedup_by_key(|(bit, _)| *bit);
        names
    }

    /// The states of a signal from the lowest to the highest one, if they are drawn as heights.
    fn levels(&self, path: &str) -> Vec<Box<str>> {
        self.curves.levels(path).to_vec()
    }

    /// What the two recordings are called.
    /// A signal, or its abbreviation.
    pub(super) fn name_of(&self, path: &str) -> String {
        self.names.short(path)
    }

    pub(super) fn names_of_sides(&self) -> &Sides {
        &self.sides
    }

    /// Whether the view has a curve of this signal.
    pub(super) fn shows(&self, path: &str) -> bool {
        self.curves.shows(path)
    }

    fn look(&self, path: &str) -> Look {
        let look = self.curves.look(path);
        let is_steady = self.steady.contains(path);
        let usual = if is_steady {
            Interpolation::Linear
        } else {
            Interpolation::Step
        };
        // A reference is a line next to them.
        let is_wanted = |_: &Interpolation| !look.has_stems() || !self.curves.is_reference(path);
        Look {
            radix: self.view.radix_of(path),
            interpolation: look.interpolation.filter(is_wanted).or(Some(usual)),
            is_word: self.words.contains(path),
            has_levels: !self.curves.levels(path).is_empty(),
            ..look
        }
    }
}

/// The whole numbers of a view that are registers, as it writes them in hexadecimal or binary, or names their bits. Not if
/// something says that they are quantities.
fn words<'v>(
    view: &View,
    curves: &Curves,
    recordings: &[Option<&'v Recording>; 2],
) -> HashSet<&'v str> {
    let recordings = || recordings.iter().flatten();
    let is_word = |path: &str| {
        let look = curves.look(path);
        let has_look = look.scale != Scale::default()
            || look.range.is_some()
            || look.interpolation.is_some()
            || curves.is_compared(path);
        let sides = || recordings().filter_map(|w| Some((w, w.lookup(path)?)));
        let values = sides().flat_map(|(w, id)| w.trace(id).changes());
        let values: HashSet<&Value> = values.map(|(_, value)| value).take(100_000).collect();
        let has_bits =
            view.register_of(path).is_some() || curves.bits().any(|(register, _)| register == path);
        (view.radix_of(path) != Radix::Dec || has_bits)
            && !has_look
            && sides().all(|(w, id)| w.decl(id).tolerance.is_zero())
            && values.len() <= MAX_WORDS
    };
    let all = recordings().flat_map(|w| w.signals());
    let ints = all.filter(|decl| matches!(decl.kind, Kind::Int { .. }));
    ints.map(|decl| decl.path.as_str())
        .filter(|path| is_word(path))
        .collect()
}

/// One side of a signal: which recording, which signal, and how to show it.
#[derive(Clone, Copy)]
pub(super) struct Side<'a> {
    pub(super) w: &'a Recording,
    pub(super) id: SignalId,
    pub(super) look: Look,
}

impl<'a> Side<'a> {
    pub(super) fn new(w: &'a Recording, id: SignalId, view: &Shown) -> Self {
        let look = view.look(w.decl(id).path.as_str());
        Side { w, id, look }
    }

    pub(super) fn find(w: &'a Recording, path: &str, view: &Shown) -> Option<Self> {
        w.lookup(path).map(|id| Self::new(w, id, view))
    }

    /// A value of the signal as text.
    pub(super) fn text(&self, value: &Value) -> String {
        value_text(self.decl(), self.look.radix, value)
    }

    pub(super) fn decl(&self) -> &'a SignalDecl {
        self.w.decl(self.id)
    }

    /// The value at `tick`; `None` at or after the recording's end.
    pub(super) fn value_at(&self, tick: Tick) -> Option<&'a Value> {
        (tick < self.w.end()).then(|| self.w.value_at(self.id, tick))
    }

    /// 0 as a value of this number.
    pub(super) fn zero(&self) -> Value {
        match self.decl().kind {
            Kind::Real { .. } => Value::Real(0),
            _ => Value::Int(0),
        }
    }

    /// Whether its values stand alone, each on a line from 0.
    pub(super) fn has_stems(&self) -> bool {
        self.look.has_stems() && self.category() == Category::Number
    }

    /// The ticks at which it changes.
    pub(super) fn ticks(&self) -> Vec<Tick> {
        let changes = self.w.trace(self.id).changes();
        changes.iter().map(|(tick, _)| *tick).collect()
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
            Kind::Bool if self.look.has_levels => Category::Switch,
            Kind::Bool => Category::Bool,
            Kind::Int { .. } if self.look.is_word => Category::Word,
            Kind::Int { .. } | Kind::Real { .. } => Category::Number,
            Kind::Enum { .. } => Category::Enum,
            Kind::Text => Category::Text,
        }
    }
}

/// Where the values of a changed signal are apart: in `spans`, where they differ, and also where they are
/// within a tolerance but not the same.
fn spans_apart(old: Side, new: Side, spans: &[Range<Tick>]) -> Vec<Range<Tick>> {
    let is_exact = new.decl().tolerance.is_zero() && Reach::new(old.w, new.w).is_none();
    if is_exact || !same_type(old.decl(), new.decl()) {
        return spans.to_vec();
    }
    deviations((old.w, old.id), (new.w, new.id))
}

/// The lowest and highest number that the tolerance of `new` allows at `tick`, and that of the position, see [`Reach`];
/// `None` unless both are ints or both reals, or if there is no accepted value.
fn allowed(
    (old_side, reader): (Side, &Reader),
    new_side: Side,
    reach: Option<&Reach>,
    tick: Tick,
) -> Option<[Number; 2]> {
    let (old, new) = (old_side.decl(), new_side.decl());
    if !same_type(old, new) {
        return None;
    }
    let value = reader.value_at(tick);
    let one = Number {
        units: 1,
        prec: new.kind.decimals()?,
    };
    let number = Number::of(old, value)?;
    let of = |units| Number { units, ..number };
    let extent = reach.and_then(|reach| reach.extent(old_side.id, tick));
    let [low, high] = extent.map_or([number, number], |extent| extent.map(of));
    let (low, one, prec) = low.aligned(one)?;
    let high = high.aligned(Number { units: 0, prec })?.0;
    let around = |expected| new.tolerance.at(tick).around_scaled(expected, one);
    let mut low = low.saturating_sub(around(low));
    if matches!(new.kind, Kind::Int { signed: false, .. }) {
        low = low.max(0);
    }
    let high = high.saturating_add(around(high));
    Some([low, high].map(|units| Number { units, prec }))
}

/// Whether a changed signal may have a band: numbers that aren't all the same, with a tolerance.
fn has_band(old: Side, new: Side) -> bool {
    // Whole numbers between two accepted ones aren't allowed, as they may be steps.
    let is_real = matches!(new.decl().kind, Kind::Real { .. });
    let is_within = |reach: Reach| is_real && reach.is_steady(old.id);
    (!new.decl().tolerance.is_zero() || Reach::new(old.w, new.w).is_some_and(is_within))
        && same_type(old.decl(), new.decl())
        && deviates((old.w, old.id), (new.w, new.id))
}

/// From each tick on at which it changes, the lowest and highest number that is allowed, if there is one.
type Steps = Rc<[(Tick, Option<[Number; 2]>)]>;

/// What is allowed.
#[derive(Clone)]
pub(super) struct Band<'a> {
    /// The signal whose curve it follows.
    pub(super) side: Side<'a>,
    /// Another one that can also write its numbers.
    other: Side<'a>,
    steps: Steps,
}

impl<'a> Band<'a> {
    /// The tolerance around an accepted signal. Something may be earlier or later, or at another position.
    pub(super) fn around(old: Side<'a>, new: Side<'a>) -> Self {
        Self {
            side: old,
            other: new,
            steps: Self::steps_around(old, new),
        }
    }

    fn steps_around(old: Side, new: Side) -> Steps {
        let reach = Reach::new(old.w, new.w);
        let tolerance = new.decl().tolerance.changes().iter();
        let mut lists = vec![old.ticks(), tolerance.map(|(t, _)| *t).collect()];
        lists.extend(reach.iter().flat_map(|reach| reach.ticks(old.id)));
        let reader = Reader::new(old.w.trace(old.id));
        let steps = merged(lists).into_iter().filter(|tick| *tick < old.w.end());
        steps
            .map(|tick| (tick, allowed((old, &reader), new, reach.as_ref(), tick)))
            .collect()
    }

    /// From the value of one signal to that of another one.
    fn steps_between(low: Side, high: Side) -> Steps {
        let readers = [low, high].map(|side| Reader::new(side.w.trace(side.id)));
        let number = |side: Side, reader: &Reader, tick: Tick| {
            Number::of(side.decl(), reader.value_at(tick))
        };
        let steps = merged(vec![low.ticks(), high.ticks()]).into_iter();
        let at = |tick| {
            let ends = (
                number(low, &readers[0], tick),
                number(high, &readers[1], tick),
            );
            Some([ends.0?, ends.1?])
        };
        steps.map(|tick| (tick, at(tick))).collect()
    }

    /// From each tick on at which it changes, the lowest and highest number.
    pub(super) fn steps(&self) -> &[(Tick, Option<[Number; 2]>)] {
        &self.steps
    }

    /// The lowest and highest number at `tick`.
    fn at(&self, tick: Tick) -> Option<[Number; 2]> {
        if tick >= self.side.w.end() {
            return None;
        }
        let after = self.steps.partition_point(|(t, _)| *t <= tick);
        self.steps[after.checked_sub(1)?].1
    }

    /// The lowest and the highest number of what is drawn, each with a side that can write it. `apart`: where the values aren't the
    /// same.
    fn limits(&self, apart: &[Range<Tick>]) -> Vec<(Side<'a>, Value)> {
        // There is a box only around those of the values that stand alone.
        let is_everywhere = !self.side.has_stems();
        let nexts = self.steps.iter().skip(1).map(|(tick, _)| *tick);
        let steps = self.steps.iter().zip(nexts.chain([self.side.w.end()]));
        let is_drawn = |from: Tick, to: Tick| {
            let next = apart.partition_point(|span| span.end <= from);
            apart.get(next).is_some_and(|span| span.start < to)
        };
        let all = steps
            .filter(|((from, _), to)| is_everywhere || is_drawn(*from, *to))
            .filter_map(|((_, ends), _)| *ends);
        let ends = all.reduce(|[low, high], [below, above]| {
            let is_lower = below.compare(low) == Ordering::Less;
            let is_higher = above.compare(high) == Ordering::Greater;
            [
                if is_lower { below } else { low },
                if is_higher { above } else { high },
            ]
        });
        let value = |number: Number| {
            let can_write = |side: &Side| side.decl().kind.decimals() == Some(number.prec);
            let side = [self.side, self.other].into_iter().find(can_write)?;
            let value = match side.decl().kind {
                Kind::Real { .. } => Value::Real(i64::try_from(number.units).ok()?),
                _ => Value::Int(number.units),
            };
            Some((side, value))
        };
        ends.into_iter().flatten().filter_map(value).collect()
    }
}

/// How a one-sided track appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// A plain view.
    Only,
    /// Only in the accepted recording.
    Removed,
    /// Only in the new recording.
    Added,
    /// Equal in both; shown for context.
    Same,
}

/// How a signal is drawn in the plot of another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kin {
    /// As a thin line to compare with.
    Reference,
    /// Like the signal itself: both share the axis.
    Peer,
    /// The same, but it only shows what the others do, as several of them differ.
    Behind,
}

/// One signal.
#[derive(Clone)]
pub(super) struct Track<'a> {
    /// The signal's path.
    pub(super) path: String,
    /// The path, plus the unit in brackets.
    pub(super) label: String,
    /// One-sided tracks.
    pub(super) sides: Vec<(Side<'a>, Role)>,
    /// Changed signals: `(accepted, new, differing spans)`. Without spans, all is within the tolerance.
    pub(super) changed: Option<(Side<'a>, Side<'a>, &'a [Range<Tick>])>,
    /// Signals to compare this one with, such as a setpoint, drawn as thin lines in its plot (int and real tracks
    /// only). Each can differ by itself.
    pub(super) references: Vec<Track<'a>>,
    /// What it is if it is one of the `references`.
    pub(super) kin: Kin,
    /// If it is behind another one: its curve in the accepted recording. `sides` has the one in the new recording.
    pub(super) before: Option<Side<'a>>,
    /// How many of its peers come before it.
    pub(super) place: usize,
    /// What stands at the axis if it isn't the signal itself, as it shares it with others.
    pub(super) title: Option<String>,
    /// The axis has room for these as well, so that it is the same in the plots of all that share it.
    pub(super) on_axis: Rc<[Track<'a>]>,
    /// A second line below the label.
    pub(super) sub: Option<String>,
    /// What a time between messages usually is, with its label.
    pub(super) usual: Option<(Value, String)>,
    /// Nothing is unusual, so it needs little room.
    pub(super) is_low: bool,
    /// What the recordings are called.
    pub(super) names: Sides,
    /// It is the difference of a signal.
    pub(super) difference: Option<Difference<'a>>,
    /// Its states from the lowest to the highest one, if they are drawn as heights.
    pub(super) levels: Vec<Box<str>>,
    /// The names of its bits, which the web page shows.
    pub(super) bit_names: Vec<(u32, Box<str>)>,
    /// Where only one of the recordings goes on, if the test fails because of that.
    pub(super) rest: Option<Range<Tick>>,
    /// Those of its [`band`](Self::band). Both the axis and the drawing need them.
    allowed: OnceCell<Option<Steps>>,
}

impl<'a> Track<'a> {
    /// Without a signal yet.
    pub(super) fn new(path: String, label: String, names: Sides) -> Self {
        Track {
            path,
            label,
            sides: Vec::new(),
            changed: None,
            references: Vec::new(),
            kin: Kin::Reference,
            before: None,
            place: 0,
            title: None,
            on_axis: Rc::from([]),
            sub: None,
            usual: None,
            is_low: false,
            names,
            difference: None,
            levels: Vec::new(),
            bit_names: Vec::new(),
            rest: None,
            allowed: OnceCell::new(),
        }
    }

    /// A track with one side.
    fn of(side: Side<'a>, role: Role, view: &Shown) -> Self {
        let decl = side.decl();
        Track {
            levels: view.levels(decl.path.as_str()),
            bit_names: view.bit_names(decl.path.as_str()),
            sides: vec![(side, role)],
            ..Self::new(
                decl.path.to_string(),
                view.names.signal(decl),
                view.sides.clone(),
            )
        }
    }

    /// A changed signal, for tests.
    #[cfg(test)]
    pub(super) fn between(
        name: &str,
        old: Side<'a>,
        new: Side<'a>,
        spans: &'a [Range<Tick>],
    ) -> Self {
        Track {
            changed: Some((old, new, spans)),
            ..Self::new(name.to_owned(), name.to_owned(), Sides::default())
        }
    }

    /// A track of the same signal in other recordings.
    pub(super) fn of_part<'b>(
        &self,
        sides: Vec<(Side<'b>, Role)>,
        changed: Option<(Side<'b>, Side<'b>, &'b [Range<Tick>])>,
    ) -> Track<'b> {
        Track {
            levels: self.levels.clone(),
            bit_names: self.bit_names.clone(),
            sides,
            changed,
            ..Track::new(self.path.clone(), self.label.clone(), self.names.clone())
        }
    }

    /// A track with both sides, which differ in `spans`.
    fn changed(old: Side<'a>, new: Side<'a>, spans: &'a [Range<Tick>], view: &Shown) -> Self {
        let decl = new.decl();
        Track {
            levels: view.levels(decl.path.as_str()),
            bit_names: view.bit_names(decl.path.as_str()),
            changed: Some((old, new, spans)),
            rest: view.rest.clone(),
            ..Self::new(
                decl.path.to_string(),
                view.names.signal(decl),
                view.sides.clone(),
            )
        }
    }

    /// A signal that is the same in both recordings, as long as both go on. What only one of them has after that is a
    /// difference.
    pub(super) fn same(old: &'a Recording, new: Side<'a>, view: &Shown) -> Self {
        match Side::find(old, new.decl().path.as_str(), view) {
            Some(old) if old.w.end() != new.w.end() => Self::changed(old, new, &[], view),
            _ => Self::of(new, Role::Same, view),
        }
    }

    /// A signal of two recordings with names, which agree within the tolerance. Curves show both, but states are one strip.
    pub(super) fn agreeing(old: Side<'a>, new: Side<'a>, view: &Shown) -> Self {
        if new.category().has_states() {
            Self::same(old.w, new, view)
        } else {
            Self::changed(old, new, &[], view)
        }
    }

    /// Where the two sides of a changed signal are drawn in their own colors: where they aren't the same, or if they have
    /// names, only where the tolerance doesn't allow it.
    pub(super) fn apart(&self) -> Vec<Range<Tick>> {
        match self.changed {
            Some((_, _, spans)) if self.names.are_named() => spans.to_vec(),
            Some((old, new, spans)) => spans_apart(old, new, spans),
            None => Vec::new(),
        }
    }

    /// How far `target` is apart in two recordings.
    fn difference_of(target: &Self, curve: Side<'a>, difference: Difference<'a>) -> Self {
        let [path, label] = [&target.path, &target.label].map(|name| format!("Δ {name}"));
        Track {
            sides: vec![(curve, Role::Same)],
            difference: Some(difference),
            ..Self::new(path, label, target.names.clone())
        }
    }

    /// What the tolerance allows, if there is something to show. Around the time between messages, it would hide more than it
    /// tells.
    pub(super) fn band(&self) -> Option<Band<'a>> {
        let (side, other) = match (self.difference, self.changed) {
            (Some(Difference { low, high, .. }), _) => (low, high),
            (None, Some((old, new, _))) if self.usual.is_none() => (old, new),
            _ => return None,
        };
        let steps = self.allowed.get_or_init(|| {
            if self.difference.is_some() {
                return Some(Band::steps_between(side, other));
            }
            has_band(side, other).then(|| Band::steps_around(side, other))
        });
        let steps = Rc::clone(steps.as_ref()?);
        Some(Band { side, other, steps })
    }

    /// Whether both recordings have the signal, and the tolerance allows all that isn't the same.
    pub(super) fn agrees(&self) -> bool {
        self.names.are_named() && self.changed.is_some_and(|(_, _, spans)| spans.is_empty())
    }

    /// The track and its references. Without those that are only behind it, as they have a track themselves, or are the same.
    pub(super) fn signals(&self) -> impl Iterator<Item = &Track<'a>> {
        let references = self.references.iter();
        iter::once(self).chain(references.filter(|track| track.kin != Kin::Behind))
    }

    /// What stands at the end of the line of a reference for `target`: the unit only if it isn't the same.
    pub(super) fn name_for(&self, target: &Track) -> &str {
        match (self.label.rsplit_once(" ["), target.label.rsplit_once(" [")) {
            (Some((name, own)), Some((_, unit))) if own == unit => name,
            _ => &self.label,
        }
    }

    /// What stands next to the plot.
    pub(super) fn heading(&self) -> &str {
        self.title.as_ref().unwrap_or(&self.label)
    }

    /// Whether other signals share its axis.
    pub(super) fn has_peers(&self) -> bool {
        self.references
            .iter()
            .any(|track| track.kin != Kin::Reference)
    }

    /// What stands at the end of its own curve, if it isn't alone on its axis.
    pub(super) fn own_name(&self) -> Option<&str> {
        self.has_peers().then(|| self.name_for(self))
    }

    /// Whether the signal at `path` has its curve in this plot.
    pub(super) fn is_row_of(&self, path: &str) -> bool {
        let mut peers = self
            .references
            .iter()
            .filter(|track| track.kin == Kin::Peer);
        self.difference.is_none() && (self.path == path || peers.any(|track| track.path == path))
    }

    /// The signal in the accepted or in the new recording, if it is there.
    pub(super) fn side(&self, is_old: bool) -> Option<Side<'a>> {
        if is_old && self.kin == Kin::Behind {
            return self.before;
        }
        if let Some((old, new, _)) = self.changed {
            return Some(if is_old { old } else { new });
        }
        let (side, role) = self.sides.first()?;
        let is_there = match role {
            Role::Only | Role::Same => true,
            Role::Removed => is_old,
            Role::Added => !is_old,
        };
        is_there.then_some(*side)
    }

    /// If one of its references differs, both recordings are drawn, each with its own reference.
    pub(super) fn show_both(&mut self, old: Option<&'a Recording>, view: &Shown) {
        if !self.references.iter().all(Track::is_same)
            && let [(new, Role::Same)] = self.sides[..]
            && let Some(old) = old.and_then(|old| Side::find(old, &self.path, view))
        {
            self.sides.clear();
            self.changed = Some((old, new, &[]));
        }
    }

    /// Whether the signal itself is different, and not only longer or shorter.
    pub(super) fn differs(&self) -> bool {
        match self.changed {
            Some((old, new, spans)) => {
                let end = old.w.end().min(new.w.end());
                !spans.is_empty() || self.apart().iter().any(|span| span.start < end)
            }
            None => !self.is_same(),
        }
    }

    /// Whether the signal is the same in both recordings, or there is only one.
    pub(super) fn is_same(&self) -> bool {
        (self.changed.is_none())
            && (self.sides.iter()).all(|(_, role)| matches!(role, Role::Only | Role::Same))
    }

    /// Where the test fails because of the signal or one of its references. Not where the whole signal was added or
    /// removed.
    pub(super) fn fails(&self) -> Vec<Range<Tick>> {
        let own = self.changed.map(|(_, _, spans)| spans);
        let own = own.or(self.difference.map(|difference| difference.fails));
        let mut all = own.unwrap_or_default().to_vec();
        for reference in &self.references {
            all.extend(reference.fails());
            if let (None, false, Some((side, _))) = (
                reference.changed,
                reference.is_same(),
                reference.sides.first(),
            ) {
                all.push(Tick(0)..side.w.end());
            }
        }
        all.sort_by_key(|span| span.start);
        let mut out: Vec<Range<Tick>> = Vec::new();
        for span in all {
            match out.last_mut() {
                Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
                _ => out.push(span),
            }
        }
        out
    }

    /// The same without its references.
    pub(super) fn own_fails(&self) -> Vec<Range<Tick>> {
        let own = self.changed.map(|(_, _, spans)| spans);
        own.unwrap_or_default().to_vec()
    }

    /// The label, and what is below or next to it.
    pub(super) fn label_lines(&self) -> Vec<String> {
        match &self.sub {
            Some(sub) if self.is_low => vec![format!("{} {sub}", self.heading())],
            sub => [self.heading().to_owned()]
                .into_iter()
                .chain(sub.clone())
                .collect(),
        }
    }

    /// The y-axes in drawing order: one per one-sided side, then one shared by accepted and
    /// new (same category) or one each. `for_image`, there is room for what
    /// the tolerance allows, and numbers go from one round value to another, so that images of similar
    /// recordings have the same scale.
    pub(super) fn axes(&self, for_image: bool) -> Vec<YAxis> {
        self.axes_for(for_image, MAX_TEXT_LABEL)
    }

    /// The same for [strips](super::states), which have room for longer names.
    pub(super) fn state_axes(&self, for_image: bool) -> Vec<YAxis> {
        self.axes_for(for_image, MAX_STATE_NAME)
    }

    /// The axis of a [path](super::path) for these signals, from one round value to another. The first one decides how the numbers
    /// are written. `None` if that isn't a number.
    ///
    /// `range`: where it should start and end, if not as in the plot of the signal. `window`: where it does, whatever the values
    /// are.
    pub(super) fn axis_of_paths(
        all: &[&Self],
        range: Option<[f64; 2]>,
        window: Option<[f64; 2]>,
        has_zero: bool,
    ) -> Option<YAxis> {
        // The last one decides.
        let mut sides: Vec<Side> = all.iter().rev().flat_map(|t| t.all_sides()).collect();
        for side in &mut sides {
            side.look.range = window.or(range).or(side.look.range);
        }
        let last = *sides.last()?;
        if last.category() != Category::Number {
            return None;
        }
        let Some(window) = window else {
            let zero = has_zero.then(|| (last, last.zero()));
            return Some(YAxis::with_limits(
                &sides,
                zero.as_slice(),
                true,
                MAX_TEXT_LABEL,
            ));
        };
        let ends = window.map(|end| value_near(last, end).map(|(_, value)| (last, value)));
        let ends: Vec<(Side, Value)> = ends.into_iter().flatten().collect();
        let mut axis = YAxis::numeric(&[], &ends, last, true);
        axis.drop_odd_ends();
        Some(axis)
    }

    fn axes_for(&self, for_image: bool, longest: usize) -> Vec<YAxis> {
        // References share the axis of number plots, so they fit in; they come first, because the
        // last side decides the scale.
        let of_references = || self.references.iter().chain(self.on_axis.iter());
        let references: Vec<Side<'a>> = of_references().flat_map(Track::all_sides).collect();
        let compared = self
            .references
            .iter()
            .filter(|track| track.kin == Kin::Reference);
        let compared: Vec<Side<'a>> = compared.flat_map(Track::all_sides).collect();
        let with_references = |sides: &[Side<'a>], mut limits: Vec<(Side<'a>, Value)>| -> YAxis {
            let numeric = sides.iter().all(|s| s.category() == Category::Number);
            let references = if numeric { &references[..] } else { &[] };
            if numeric && for_image {
                let bands = self.references.iter().filter_map(Track::band);
                limits.extend(bands.flat_map(|band| band.limits(&[])));
                for track in self.on_axis.iter() {
                    limits.extend(
                        track
                            .band()
                            .iter()
                            .flat_map(|band| band.limits(&track.apart())),
                    );
                }
            }
            let stems = sides.iter().filter(|side| side.has_stems());
            limits.extend(stems.map(|side| (*side, side.zero())));
            let all = [references, sides].concat();
            let mut axis = YAxis::with_limits(&all, &limits, for_image, longest);
            axis.label_references(if numeric { &compared } else { &[] });
            if self.usual.is_some() {
                axis.shorten_labels();
            }
            axis
        };
        // A difference has one at every value.
        let all = [Tick(0)..Tick(u64::MAX)];
        let mut axes: Vec<YAxis> = self
            .sides
            .iter()
            .map(|(s, _)| {
                let limits = match self.band().filter(|_| self.difference.is_some()) {
                    Some(band) if for_image => band.limits(&all),
                    // One wants to see how far it is from there.
                    Some(_) => vec![(*s, s.zero())],
                    None => Vec::new(),
                };
                with_references(&[*s], limits)
            })
            .collect();
        if let Some((old, new, _)) = self.changed {
            if old.category() == new.category() {
                let band = self.band().filter(|_| for_image);
                let limits = band.map_or_else(Vec::new, |band| band.limits(&self.apart()));
                axes.push(with_references(&[old, new], limits));
            } else {
                axes.push(with_references(&[old], Vec::new()));
                axes.push(with_references(&[new], Vec::new()));
            }
        }
        axes
    }

    /// Whether a side of it has states.
    pub(super) fn has_states(&self) -> bool {
        (self.all_sides().iter()).any(|side| side.category().has_states())
    }

    /// Whether the track's plots are numbers, so references can be drawn in them.
    pub(super) fn is_numeric(&self) -> bool {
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

/// Whether the signal at `path` is a reference for `target`. Not if that one is a reference itself.
fn is_reference_for(path: &str, target: &str, view: &Shown) -> bool {
    !view.curves.is_reference(target) && view.curves.reference_targets(path).any(|t| t == target)
}

/// Moves references into the tracks of their targets: those among `tracks`, and the others that `new` has. A
/// reference whose target isn't shown, or that isn't a number, stays a track of its own.
fn attach_references<'a>(
    old: Option<&'a Recording>,
    new: &'a Recording,
    view: &Shown,
    tracks: Vec<Track<'a>>,
) -> Vec<Track<'a>> {
    let numeric: Vec<String> = (tracks.iter())
        .filter(|t| t.is_numeric())
        .map(|t| t.path.clone())
        .collect();
    let is_reference =
        |path: &str| (numeric.iter()).any(|target| is_reference_for(path, target, view));
    let (mut references, mut tracks): (Vec<Track>, Vec<Track>) =
        (tracks.into_iter()).partition(|t| t.is_numeric() && is_reference(&t.path));
    let known: HashSet<String> = (references.iter().chain(&tracks))
        .map(|t| t.path.clone())
        .collect();
    let others = new.ids().map(|id| Side::new(new, id, view)).filter(|side| {
        let path = side.decl().path.as_str();
        side.category() == Category::Number && is_reference(path) && !known.contains(path)
    });
    references.extend(others.map(|side| match old {
        Some(old) => Track::same(old, side, view),
        None => Track::of(side, Role::Only, view),
    }));
    // Those that only the accepted recording has come last.
    references.sort_by_key(|t| new.lookup(&t.path).map_or(usize::MAX, SignalId::index));
    for track in tracks.iter_mut().filter(|t| t.is_numeric()) {
        track.references = (references.iter())
            .filter(|reference| is_reference_for(&reference.path, &track.path, view))
            .cloned()
            .collect();
        track.show_both(old, view);
    }
    tracks
}

/// Everything a renderer draws.
pub(super) struct Picture<'a> {
    /// Signals over each other, above all curves.
    pub(super) paths: Vec<Path<'a>>,
    /// The title of the view.
    pub(super) title: Option<String>,
    /// Abbreviations and what they stand for.
    pub(super) short: Vec<(String, String)>,
    pub(super) markers: Vec<Marker>,
    pub(super) tracks: Vec<Track<'a>>,
    /// Messages between them.
    pub(super) arrows: Vec<Arrow>,
    /// All differing spans (diffs only).
    pub(super) spans: Vec<Range<Tick>>,
    /// The ticks that could be shown.
    pub(super) full: Range<Tick>,
    /// Where a window starts (minus context): the first difference.
    pub(super) focus: Tick,
    pub(super) timebase: Timebase,
    zero: Tick,
    /// What is along the x-axis, if it isn't the time.
    axis: Option<Rc<XAxis>>,
    /// Log entries, and a line about those there is no room for.
    pub(super) log: Vec<Entry>,
    more_log: Option<String>,
    /// In an overview of messages, what isn't a curve.
    pub(super) extras: Option<Extras>,
    /// Lines below the drawing: what is not shown, messages, the legend. See [`notes`](Self::notes).
    details: Vec<String>,
    differences: Option<Compared<'a>>,
    /// What the two recordings are called.
    pub(super) sides: Sides,
}

/// Where the numbers of log entries stand: in as many rows as needed, so that none covers another.
pub(super) struct Numbers {
    /// The row, the position, and the entry with whether it is the accepted time of one that moved or is
    /// gone.
    pub(super) places: Vec<(usize, f64, usize, bool)>,
    pub(super) rows: usize,
}

impl Numbers {
    /// `x_of`: where a tick is, if it is shown. `width`: what a number needs, with a gap.
    pub(super) fn new(
        log: &[Entry],
        x_of: impl Fn(Tick) -> Option<f64>,
        width: impl Fn(usize) -> f64,
    ) -> Self {
        let mut wanted: Vec<(f64, usize, bool)> = Vec::new();
        for (i, entry) in log.iter().enumerate() {
            let old = entry.old.filter(|_| entry.differs());
            wanted.extend(old.and_then(&x_of).map(|x| (x, i, true)));
            wanted.extend(entry.new.and_then(&x_of).map(|x| (x, i, false)));
        }
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Up to where each row is taken.
        let mut taken: Vec<f64> = Vec::new();
        let places = wanted.into_iter().map(|(x, i, is_old)| {
            let row = taken
                .iter()
                .position(|end| *end <= x)
                .unwrap_or(taken.len());
            if row == taken.len() {
                taken.push(0.0);
            }
            taken[row] = x + width(i);
            (row, x, i, is_old)
        });
        let places = places.collect();
        Self {
            places,
            rows: taken.len(),
        }
    }
}

/// What the lines about differences are made from.
struct Compared<'a> {
    old: &'a Recording,
    new: &'a Recording,
    diff: &'a Diff,
    /// Lines for signals that differ within their tolerance.
    within: Vec<String>,
}

impl<'a> Picture<'a> {
    /// Labels for the time axis.
    pub(super) fn time_labels(&self) -> TimeLabels {
        let step = self.step();
        let end = Tick(self.full.end.0.saturating_mul(step));
        TimeLabels::new(self.timebase, end)
            .with_zero(self.zero)
            .in_steps(step)
            .along(self.axis.clone())
    }

    /// The tick at which the time is 0.
    pub(super) fn zero(&self) -> u64 {
        self.zero.0
    }

    /// Labels for the times of log entries.
    pub(super) fn log_labels(&self) -> TimeLabels {
        self.time_labels().in_steps(1)
    }

    fn step(&self) -> u64 {
        self.extras.as_ref().map_or(1, |extras| extras.step)
    }

    /// The log entries with their places on the time axis.
    pub(super) fn placed_log(&self) -> Vec<Entry> {
        let step = self.step();
        let place = |tick: Tick| Tick(tick.0 / step);
        (self.log.iter().cloned())
            .map(|mut entry| {
                entry.old = entry.old.map(place);
                entry.new = entry.new.map(place);
                entry
            })
            .collect()
    }

    /// Whether every tick has a column, as something changes all the time.
    pub(super) fn is_dense(&self) -> bool {
        self.extras.is_some()
    }

    /// Makes it an overview of messages: `notes` are all lines below it.
    pub(super) fn show_messages(
        &mut self,
        title: Option<String>,
        short: Vec<(String, String)>,
        notes: Vec<String>,
        extras: Extras,
    ) {
        self.title = title;
        self.short = short;
        for part in &extras.parts {
            for entry in &part.grid.short {
                if !self.short.contains(entry) {
                    self.short.push(entry.clone());
                }
            }
        }
        self.details = notes;
        self.arrows = Vec::new();
        self.differences = None;
        self.extras = Some(extras);
    }

    /// The log of these recordings.
    pub(super) fn show_log(&mut self, old: Option<(&Recording, &Diff)>, new: &Recording) {
        (self.log, self.more_log) = that_fit(entries(old, new, &self.sides));
    }

    /// The signals of a recording that `view` shows.
    pub(super) fn of_recording(w: &'a Recording, view: &View) -> Self {
        let view = &Shown::new(view, w, None);
        let shown = view.curves.select(w);
        let tracks = shown
            .iter()
            .map(|id| Track::of(Side::new(w, *id, view), Role::Only, view))
            .collect();
        let tracks = share_axes(None, view, attach_references(None, w, view, tracks));
        let paths = paths_of(None, w, view, &[]);
        let axis = XAxis::of(None, w, |decl| view.heading(decl)).map(Rc::new);
        let labels = TimeLabels::new(w.timebase(), w.end())
            .with_zero(w.zero())
            .along(axis.clone());
        let shown = tracks
            .iter()
            .flat_map(Track::signals)
            .flat_map(Track::all_sides)
            .map(|side| side.id)
            .collect::<HashSet<SignalId>>();
        // Without curves, nothing says when something happens.
        let has_time = !tracks.is_empty() || paths.is_empty();
        let on_paths = paths.iter().flat_map(Path::signals);
        let on_paths = on_paths.filter_map(|path| w.lookup(path));
        let shown = (shown.into_iter())
            .chain(on_paths)
            .chain(w.over().filter(|_| has_time))
            .collect();
        let has_time = has_time || w.over().is_some();
        let arrows = arrows::of_recording(w, &view.arrows[1]);
        let arrows = between(arrows, &tracks);
        let others = w.messages().len() - arrows.len();
        let mut details = left_out(w, view.view, &shown, [others, 0], has_time);
        let positions = view.arrows[1].iter();
        if positions
            .into_iter()
            .any(|i| !w.message_fields(*i).is_empty())
        {
            details.push("not shown: the fields of the messages".to_owned());
        }
        let markers = Marker::all(view, None, w, &tracks, &labels);
        // Next to curves, they have a row that says so.
        let missing = (markers.iter())
            .filter(|marker| !paths.is_empty() && tracks.is_empty() && !marker.occurs());
        let missing: Vec<&str> = missing.map(|marker| marker.label.as_str()).collect();
        details.extend(not_found(&missing));
        details.extend(last_lines(view.view));
        let (log, more_log) = that_fit(entries(None, w, &view.sides));
        Picture {
            paths,
            title: view.title.map(str::to_owned),
            short: view.names.legend(),
            markers,
            tracks,
            arrows,
            spans: Vec::new(),
            full: Tick(0)..w.end(),
            focus: Tick(0),
            timebase: w.timebase(),
            zero: w.zero(),
            axis,
            log,
            more_log,
            extras: None,
            details,
            differences: None,
            sides: view.sides.clone(),
        }
    }

    /// The differing signals of `diff(old, new)`: all of them, also those that `view` doesn't show. If the
    /// view shows them, also those that are within their tolerance but not the same, and with `context`,
    /// the others. The order is that of the view, then that of `new` (removed signals after the signal that
    /// preceded them).
    pub(super) fn of_diff(
        old: &'a Recording,
        new: &'a Recording,
        diff: &'a Diff,
        view: &View,
        context: bool,
    ) -> Self {
        let view = &Shown::of_diff(view, old, new, diff);
        let (mut tracks, spans) = differing(old, new, diff, view);
        let shown = view.curves.select(new);
        let mut within = Vec::new();
        let on_path = |path: &str| view.curves.is_on_path(path);
        let references = new.ids().filter(|id| {
            let path = new.decl(*id).path.as_str();
            !shown.contains(id) && (view.shows(path) || on_path(path))
        });
        let all: Vec<SignalId> = shown.iter().copied().chain(references).collect();
        // If the recordings have names, such signals are like the others: they agree.
        let are_named = view.sides.are_named();
        for id in all.iter().copied().filter(|_| !are_named) {
            let n = Side::new(new, id, view);
            let path = n.decl().path.as_str();
            let Some(line) = within_tolerance(old, new, diff, id) else {
                continue;
            };
            if let Some(o) = Side::find(old, path, view) {
                within.push(line);
                tracks.push((path.to_owned(), Track::changed(o, n, &[], view)));
            }
        }
        if are_named {
            // So that they have both sides on a path.
            let known = |path: &str| tracks.iter().any(|(other, _)| other == path);
            let more = agreeing(old, new, view, &all, |_, path| {
                on_path(path) && !known(path)
            });
            tracks.extend(more);
        }
        let known: Vec<Track> = tracks.iter().map(|(_, track)| track.clone()).collect();
        let paths = paths_of(Some(old), new, view, &known);
        drop_told(&mut tracks, &paths, view);
        // Something else differs, such as the log: the signals say what was going on.
        let context = context || tracks.is_empty();
        // A reference that differs is shown with the signal it is for, also if that one is the same.
        let has_reference = |id: &SignalId| {
            let target = Side::new(new, *id, view);
            (tracks.iter()).any(|(path, reference)| {
                is_reference_for(path, target.decl().path.as_str(), view)
                    && reference.is_numeric()
                    && target.category() == Category::Number
            })
        };
        // An arrow needs the rows at its ends.
        let positions = &view.arrows;
        let arrows = arrows::of_diff((old, &positions[0]), (new, &positions[1]), diff, are_named);
        let has_arrow = |id: &SignalId| {
            let path = new.decl(*id).path.as_str();
            arrows.iter().any(|arrow| arrow.is_at(path))
        };
        let others: Vec<SignalId> = (shown.iter().copied())
            .filter(|id| context || has_reference(id) || has_arrow(id))
            .collect();
        if are_named {
            let agreeing = agreeing(old, new, view, &all, |id, path| {
                let others_of = others.iter().map(|id| new.decl(*id).path.as_str());
                let mut targets = tracks.iter().map(|(path, _)| &**path).chain(others_of);
                let is_drawn = tracks.iter().any(|(other, _)| other == path);
                let is_wanted =
                    others.contains(&id) || targets.any(|t| is_reference_for(path, t, view));
                is_wanted && !is_drawn
            });
            tracks.extend(agreeing);
        }
        let mut tracks = in_order(old, new, view, &others, tracks);
        if shown.len() < new.signals().len() {
            sort_like(&mut tracks, new, &shown);
        }
        add_peers(&mut tracks, (old, new), view);
        let tracks = attach_references(Some(old), new, view, tracks);
        let tracks = share_axes(Some(old), view, tracks);
        let axis = XAxis::of(Some(old), new, |decl| view.heading(decl)).map(Rc::new);
        let labels = TimeLabels::new(new.timebase(), old.end().max(new.end()))
            .with_zero(new.zero())
            .along(axis.clone());
        let (log, more_log) = that_fit(entries(Some((old, diff)), new, &view.sides));
        let focus = first_difference(&spans, &log, &arrows, diff);
        let full = Tick(0)..old.end().max(new.end());
        Picture {
            paths,
            title: view.title.map(str::to_owned),
            short: view.names.legend(),
            markers: Marker::all(view, Some(old), new, &tracks, &labels),
            arrows: between(arrows, &tracks),
            tracks,
            spans,
            full,
            focus,
            timebase: new.timebase(),
            zero: new.zero(),
            axis,
            log,
            more_log,
            extras: None,
            details: last_lines(view.view).collect(),
            differences: Some(Compared {
                old,
                new,
                diff,
                within,
            }),
            sides: view.sides.clone(),
        }
    }

    /// With the curves of differences, each below its signal if that one is shown.
    pub(super) fn with_differences(mut self, differences: &'a Differences, diff: &'a Diff) -> Self {
        for (path, curve, difference) in differences.tracks(diff) {
            if let Some(i) = self.tracks.iter().position(|track| track.is_row_of(path)) {
                let row = &self.tracks[i];
                let peer = row.references.iter().find(|track| track.path == path);
                let target = peer.filter(|_| row.path != path).unwrap_or(row);
                let track = Track::difference_of(target, curve, difference);
                // Several signals can share an axis.
                let after = self.tracks[i + 1..].iter();
                let count = after.take_while(|track| track.difference.is_some()).count();
                self.tracks.insert(i + 1 + count, track);
            }
        }
        self
    }

    /// The position of a signal's track. Its difference has one of its own.
    pub(super) fn row_of(&self, path: &str) -> Option<usize> {
        (self.tracks.iter()).position(|track| track.is_row_of(path))
    }

    /// The signals that differ, but aren't in the picture.
    pub(super) fn elsewhere(&self) -> Vec<&str> {
        let Some(d) = &self.differences else {
            return Vec::new();
        };
        let signals = self.tracks.iter().flat_map(Track::signals);
        let paths = signals.map(|track| track.path.as_str());
        let paths = paths
            .chain(self.paths.iter().flat_map(Path::signals))
            .collect();
        not_in_picture(d.new, d.diff, &paths)
    }

    /// The messages that differ, but have no arrow. Those with an arrow that doesn't say what differs have a line of their own.
    pub(super) fn messages_elsewhere(&self, visible: &Visible) -> HashSet<usize> {
        let Some(d) = &self.differences else {
            return HashSet::new();
        };
        let has_row = |path: &str| self.arrows.iter().any(|arrow| arrow.to == path);
        let messages = d.diff.messages.iter().enumerate();
        let others = messages.filter(|(i, message)| {
            let to = match message {
                MessageDiff::Missing(i) => &d.old.messages()[*i].to,
                MessageDiff::Extra(j) | MessageDiff::Changed { actual: j, .. } => {
                    &d.new.messages()[*j].to
                }
            };
            !visible.messages.contains(i) && !has_row(to)
        });
        others.map(|(i, _)| i).collect()
    }

    /// Whether there are only paths, and so no axis of the time.
    pub(super) fn has_only_paths(&self) -> bool {
        self.tracks.is_empty() && !self.paths.is_empty() && self.extras.is_none()
    }

    /// The signals whose differences one sees on a path, if so many pixels of its image are visible.
    pub(super) fn told(&self, least: f64) -> impl Iterator<Item = &str> {
        self.paths.iter().flat_map(move |path| path.told(least))
    }

    /// The lines below the drawing. Those about differences are left out if they are `visible` in it. Signals that differ within
    /// their tolerance aren't drawn if they are `hidden_within`, so they have a line.
    pub(super) fn notes(&self, visible: &Visible, hidden_within: bool) -> Vec<String> {
        let mut notes: Vec<String> = self.more_log.iter().cloned().collect();
        if let Some(d) = &self.differences {
            let all = Visible {
                elsewhere: self.elsewhere(),
                messages_elsewhere: self.messages_elsewhere(visible),
                ..visible.clone()
            };
            notes.extend(summary(
                d.old,
                d.new,
                d.diff,
                &all,
                &self.log_labels(),
                &self.sides,
            ));
            if hidden_within {
                notes.extend(d.within.iter().cloned());
            }
        }
        notes.extend(self.details.iter().cloned());
        notes
    }

    /// Ticks where any shown signal changes, plus the span edges: what the time axis must
    /// keep visible.
    pub(super) fn events(&self) -> Vec<Tick> {
        let sides = (self.tracks.iter().flat_map(Track::signals)).flat_map(Track::all_sides);
        let mut lists: Vec<Vec<Tick>> = sides
            .flat_map(|side| {
                let tolerance = side.decl().tolerance.changes().iter();
                [side.ticks(), tolerance.map(|(t, _)| *t).collect()]
            })
            .collect();
        let mut others: Vec<Tick> = (self.spans.iter())
            .flat_map(|s| [s.start, s.end])
            .chain(self.log.iter().flat_map(|e| [e.old, e.new]).flatten())
            .chain(self.markers.iter().flat_map(Marker::ticks))
            .chain(self.arrows.iter().flat_map(Arrow::ticks))
            .chain((self.axis.iter()).flat_map(|axis| axis.values.iter().map(|(tick, _)| *tick)))
            .collect();
        others.sort_unstable();
        lists.push(others);
        merged(lists)
    }
}

/// Those of the arrows that end at a row. One inside a row, or from a signal without one, comes from outside.
fn between(mut arrows: Vec<Arrow>, tracks: &[Track]) -> Vec<Arrow> {
    let row_of = |path: &str| tracks.iter().position(|track| track.is_row_of(path));
    arrows.retain(|arrow| row_of(&arrow.to).is_some());
    for arrow in &mut arrows {
        let is_line = |from: &String| row_of(from).is_some_and(|i| Some(i) != row_of(&arrow.to));
        arrow.from = arrow.from.take().filter(is_line);
    }
    arrows
}

/// The paths of a view. `known`: the signals that aren't the same in both recordings.
fn paths_of<'a>(
    old: Option<&'a Recording>,
    new: &'a Recording,
    view: &Shown,
    known: &[Track<'a>],
) -> Vec<Path<'a>> {
    let track_of = |path: &str| {
        let known = known.iter().find(|track| track.path == path).cloned();
        known.or_else(|| {
            let side = Side::find(new, path, view)?;
            Some(match old {
                Some(old) => Track::same(old, side, view),
                None => Track::of(side, Role::Only, view),
            })
        })
    };
    let paths = view.curves.paths.iter();
    paths
        .filter_map(|block| Path::new(block, old, new, view, track_of))
        .collect()
}

/// In the order of `shown`, and then the others.
fn sort_like(tracks: &mut [Track], w: &Recording, shown: &[SignalId]) {
    let paths = shown.iter().map(|id| w.decl(*id).path.as_str());
    let rank: HashMap<&str, usize> = paths.zip(0..).collect();
    tracks.sort_by_key(|t| rank.get(t.path.as_str()).copied().unwrap_or(usize::MAX));
}

/// What the paths tell needs no curve, unless the view wants one.
fn drop_told(tracks: &mut Vec<(String, Track)>, paths: &[Path], view: &Shown) {
    tracks.retain(|(signal, _)| {
        let mut own = paths
            .iter()
            .filter(|path| path.signals().any(|s| s == signal));
        let is_told = view.curves.is_on_path(signal) && own.all(|path| path.tells(signal));
        !is_told || view.shows(signal)
    });
}

/// The first tick where a shown signal, the log or a message differs, or where one of the recordings ends.
fn first_difference(spans: &[Range<Tick>], log: &[Entry], arrows: &[Arrow], diff: &Diff) -> Tick {
    let logged = log.iter().filter(|e| e.differs());
    let logged = logged.flat_map(|e| [e.old, e.new]).flatten();
    let sent = (arrows.iter()).filter(|arrow| arrow.difference.is_some());
    let sent = sent.map(|arrow| arrow.tick);
    (spans
        .iter()
        .map(|s| s.start)
        .chain(logged)
        .chain(sent)
        .min())
    .or(diff.end.map(|(a, b)| a.min(b)))
    .unwrap_or(Tick(0))
}

/// The signals that differ with their paths, and where they do.
fn differing<'a>(
    old: &'a Recording,
    new: &'a Recording,
    diff: &'a Diff,
    view: &Shown,
) -> (Vec<(String, Track<'a>)>, Vec<Range<Tick>>) {
    let mut tracks: Vec<(String, Track)> = Vec::new();
    let mut spans: Vec<Range<Tick>> = Vec::new();
    for signal in &diff.signals {
        let path = signal.path.as_str();
        let track = match (
            &signal.change,
            Side::find(old, path, view),
            Side::find(new, path, view),
        ) {
            (Change::Missing, Some(o), _) => Track::of(o, Role::Removed, view),
            (Change::Extra, _, Some(n)) => Track::of(n, Role::Added, view),
            (Change::Changed { spans: s, .. }, Some(o), Some(n)) => {
                spans.extend(s.iter().cloned());
                Track::changed(o, n, s, view)
            }
            _ => continue,
        };
        tracks.push((path.to_owned(), track));
    }
    (tracks, spans)
}

/// Tracks for those of `ids` that both recordings have and that are wanted, unless they differ.
fn agreeing<'a>(
    old: &'a Recording,
    new: &'a Recording,
    view: &Shown,
    ids: &[SignalId],
    is_wanted: impl Fn(SignalId, &str) -> bool,
) -> Vec<(String, Track<'a>)> {
    let track = |id: SignalId| {
        let path = new.decl(id).path.as_str();
        let (o, n) = (Side::find(old, path, view)?, Side::new(new, id, view));
        is_wanted(id, path).then(|| (path.to_owned(), Track::agreeing(o, n, view)))
    };
    ids.iter().copied().filter_map(track).collect()
}

/// The differing `tracks` merged with tracks for the other signals of `new` in `shown`, in `new`'s
/// order. A removed signal goes after the signal that preceded it in `old` and
/// still exists.
fn in_order<'a>(
    old: &'a Recording,
    new: &'a Recording,
    view: &Shown,
    shown: &[SignalId],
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
        let path = new.decl(id).path.to_string();
        if let Some(track) = differing.remove(&path) {
            out.push(track);
        } else if shown.contains(&id) {
            out.push(Track::same(old, Side::new(new, id, view), view));
        }
        out.extend(removed_after.remove(&Some(path)).unwrap_or_default());
    }
    out
}

/// What a picture of `w` that shows `shown` leaves out: signals that never change with their value, the names of the others, and
/// how many messages and log entries. Without an axis of the time, that one as well.
pub(super) fn left_out(
    w: &Recording,
    view: &View,
    shown: &HashSet<SignalId>,
    [messages, log]: [usize; 2],
    has_time: bool,
) -> Vec<String> {
    // Other pictures of the view may show it.
    let Hidden {
        signals,
        messages,
        log,
        time,
    } = pictures::hidden(w, view).unwrap_or_else(|| Hidden {
        signals: w.ids().filter(|id| !shown.contains(id)).collect(),
        messages,
        log,
        time: !has_time,
    });
    let (mut constant, mut hidden) = (Vec::new(), Vec::new());
    if time {
        hidden.push("time".to_owned());
    }
    for id in signals {
        let decl = w.decl(id);
        let path = &decl.path;
        match w.trace(id).changes() {
            [(Tick(0), value)] if w.end() > Tick(0) => {
                let unit = decl.unit.as_deref().map(quoted);
                let unit = unit.map_or_else(String::new, |u| format!(" {u}"));
                let value = value_text(decl, view.radix_of(path.as_str()), value);
                constant.push(format!("{path} = {value}{unit}"));
            }
            _ => hidden.push(path.to_string()),
        }
    }
    for (count, one, many) in [
        (messages, "message", "messages"),
        (log, "log entry", "log entries"),
    ] {
        match count {
            0 => {}
            1 => hidden.push(format!("1 {one}")),
            _ => hidden.push(format!("{count} {many}")),
        }
    }
    [("constant", constant), ("not shown", hidden)]
        .into_iter()
        .filter(|(_, signals)| !signals.is_empty())
        .map(|(what, signals)| format!("{what}: {}", signals.join(", ")))
        .collect()
}

/// The last lines below a picture: what isn't compared, and the legend.
pub(super) fn last_lines(view: &View) -> impl Iterator<Item = String> + '_ {
    let what = (!view.not_compared.is_empty()).then(|| view.not_compared.join(", "));
    let line = what.map(|what| {
        let sides = Sides::of(view);
        format!("not compared: {what} ({})", sides.alone(false))
    });
    line.into_iter().chain(legend(view))
}

/// The legend of a view, one line per entry.
pub(super) fn legend(view: &View) -> impl Iterator<Item = String> + '_ {
    view.legend
        .iter()
        .map(|(term, text)| format!("{term}: {text}"))
}

/// An int or real value, exactly: `units / 10^prec`. Differences are computed before converting
/// to `f64`, so neighbouring values stay apart even beyond 2^53.
#[derive(Debug, Clone, Copy)]
pub(super) struct Number {
    units: i128,
    prec: u8,
}

impl Number {
    /// `value` as a number, if it is an int or real.
    pub(super) fn of(decl: &SignalDecl, value: &Value) -> Option<Self> {
        match (value, &decl.kind) {
            (Value::Int(i), _) => Some(Number { units: *i, prec: 0 }),
            (Value::Real(v), Kind::Real { prec }) => Some(Number {
                units: i128::from(*v),
                prec: *prec,
            }),
            _ => None,
        }
    }

    /// The units at `prec` decimals (at least the number's own); `None` if they don't fit.
    pub(super) fn units_at(self, prec: u8) -> Option<i128> {
        self.units
            .checked_mul(10i128.pow(u32::from(prec - self.prec)))
    }

    #[allow(clippy::cast_precision_loss, reason = "plot positions only")]
    fn to_f64(self) -> f64 {
        self.units as f64 / 10f64.powi(i32::from(self.prec))
    }

    /// Both numbers in units of the finer precision.
    fn aligned(self, other: Self) -> Option<(i128, i128, u8)> {
        let prec = self.prec.max(other.prec);
        Some((self.units_at(prec)?, other.units_at(prec)?, prec))
    }

    fn compare(self, other: Self) -> Ordering {
        match self.aligned(other) {
            Some((a, b, _)) => a.cmp(&b),
            None => self.to_f64().total_cmp(&other.to_f64()),
        }
    }

    #[allow(clippy::cast_precision_loss, reason = "plot positions only")]
    fn minus(self, other: Self) -> f64 {
        match self.aligned(other) {
            Some((a, b, prec)) => {
                let distance = a.abs_diff(b) as f64 / 10f64.powi(i32::from(prec));
                if a < b { -distance } else { distance }
            }
            None => self.to_f64() - other.to_f64(),
        }
    }
}

/// A y-axis: how values map to positions, and the labels to show.
#[derive(Clone)]
pub(super) struct YAxis {
    /// Positions of the bottom and top of the axis. Linear axes start at 0.
    pub(super) low: f64,
    pub(super) high: f64,
    /// Continuous axes only.
    scale: Scale,
    /// Linear axes: the smallest value, at position 0.
    origin: Option<Number>,
    /// How the numbers of a register are written.
    radix: Radix,
    /// Discrete axes: the level of each value key (see [`discrete_key`]).
    levels: Option<HashMap<String, usize>>,
    /// Texts: whether they are `#n`.
    numbered: bool,
    /// Labels at positions, in full; see [`label_width`](Self::label_width). On discrete axes
    /// one per level (or every n-th), bottom to top.
    pub(super) ticks: Vec<(f64, String)>,
    /// How many of `ticks` (at the start) label the ends of a continuous axis.
    ends: usize,
    /// How many of `ticks` (after the ends) label reference values.
    references: usize,
    /// Lines below the plot (`#n` → text).
    pub(super) legend: Vec<String>,
}

impl YAxis {
    /// An axis for `sides` (all of one category; the last one is the new side and decides the
    /// scale and the order of enum variants).
    #[cfg(test)]
    pub(super) fn new(sides: &[Side]) -> Self {
        Self::with_limits(sides, &[], false, MAX_TEXT_LABEL)
    }

    /// The same, with room for these numbers, and `rounded` if it should start and end at a round one. If a text
    /// is longer than `longest`, all are numbered.
    fn with_limits(
        sides: &[Side],
        limits: &[(Side, Value)],
        rounded: bool,
        longest: usize,
    ) -> Self {
        let last = sides.last().expect("at least one side");
        match last.category() {
            Category::Number => Self::numeric(sides, limits, *last, rounded),
            Category::Bool | Category::Switch => Self::discrete(&["0", "1"], false),
            Category::Enum => {
                let mut known = HashSet::new();
                let names: Vec<&str> = sides
                    .iter()
                    .rev()
                    .filter_map(|side| match &side.decl().kind {
                        Kind::Enum { variants } => Some(variants),
                        _ => None,
                    })
                    .flatten()
                    .map(|v| &**v)
                    .filter(|v| known.insert(*v))
                    .collect();
                Self::discrete(&names, false)
            }
            Category::Word => {
                let values = sides.iter().flat_map(|side| {
                    let changes = side.w.trace(side.id).changes().iter();
                    changes.filter_map(|(_, value)| match value {
                        Value::Int(i) => Some((*i, side.text(value))),
                        _ => None,
                    })
                });
                let mut values: Vec<(i128, String)> = values.collect();
                values.sort();
                values.dedup();
                let names: Vec<&str> = values.iter().map(|(_, name)| name.as_str()).collect();
                let numbered = names.iter().any(|n| n.chars().count() > longest);
                Self {
                    radix: last.look.radix,
                    ..Self::discrete(&names, numbered)
                }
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
                let mut known = HashSet::new();
                let names: Vec<&str> = seen
                    .into_iter()
                    .map(|(_, _, text)| text)
                    .filter(|text| known.insert(*text))
                    .collect();
                let numbered = names.iter().any(|n| n.chars().count() > longest);
                Self::discrete(&names, numbered)
            }
        }
    }

    /// Ints and reals: from the smallest to the largest defined value of all sides and `limits`, labelled
    /// at both ends, at round values in between (linear) or at powers of ten (symlog). `last` (the
    /// new side) decides the scale and how labels are written.
    fn numeric(sides: &[Side], limits: &[(Side, Value)], last: Side, rounded: bool) -> Self {
        let scale = last.look.scale;
        let mut axis = YAxis {
            radix: Radix::Dec,
            low: 0.0,
            high: 0.0,
            scale,
            origin: None,
            levels: None,
            numbered: false,
            ticks: Vec::new(),
            ends: 0,
            references: 0,
            legend: Vec::new(),
        };
        // The smallest and largest number, with the value as recorded for its label.
        let mut ends: Option<[(Number, Side, &Value); 2]> = None;
        let recorded = sides.iter().flat_map(|side| {
            let changes = side.w.trace(side.id).changes().iter();
            changes.map(|(_, value)| (*side, value))
        });
        for (side, value) in recorded.chain(limits.iter().map(|(side, value)| (*side, value))) {
            let Some(x) = Number::of(side.decl(), value) else {
                continue;
            };
            let this = (x, side, value);
            let [low, high] = ends.get_or_insert([this, this]);
            if x.compare(low.0) == Ordering::Less {
                *low = this;
            }
            if x.compare(high.0) == Ordering::Greater {
                *high = this;
            }
        }
        let Some([low, high]) = ends else {
            return axis;
        };
        let [mut low, mut high] = [low, high].map(|(x, side, value)| (x, side, value.clone()));
        let wanted = last
            .look
            .range
            .map(|ends| ends.map(|end| value_near(last, end)));
        if let Some([Some(wanted_low), Some(wanted_high)]) = wanted {
            // One that is exceeded becomes round again.
            let is_low = wanted_low.0.compare(low.0) != Ordering::Greater;
            let is_high = wanted_high.0.compare(high.0) != Ordering::Less;
            let own = |(x, value): (Number, Value)| (x, last, value);
            if is_low {
                low = own(wanted_low);
            }
            if is_high {
                high = own(wanted_high);
            }
            if rounded && let Some([below, above]) = round_ends(last, low.0, high.0) {
                low = if is_low { low } else { own(below) };
                high = if is_high { high } else { own(above) };
            }
        } else if rounded && let Some(ends) = round_ends(last, low.0, high.0) {
            [low, high] = ends.map(|(x, value)| (x, last, value));
        }
        if scale == Scale::Linear {
            axis.origin = Some(low.0);
        }
        (axis.low, axis.high) = (axis.place(low.0), axis.place(high.0));
        let mut values = vec![(axis.high, high.1, high.2)];
        if axis.high > axis.low {
            values.insert(0, (axis.low, low.1, low.2));
        }
        axis.ends = values.len();
        if scale == Scale::Linear {
            for value in round_values(last, low.0, high.0, rounded) {
                let x = Number::of(last.decl(), &value).expect("an int or real");
                values.push((axis.place(x), last, value));
            }
        }
        axis.ticks = number_labels(&values);
        if scale == Scale::SymLog {
            axis.ticks.extend(decades(axis.low, axis.high));
        }
        axis
    }

    /// The number at position 0.
    pub(super) fn origin(&self) -> f64 {
        self.origin.map_or(0.0, Number::to_f64)
    }

    /// The position of a number on a continuous axis.
    fn place(&self, x: Number) -> f64 {
        match (self.scale, self.origin) {
            (Scale::Linear, Some(origin)) => x.minus(origin),
            (scale, _) => transform(x.to_f64(), scale),
        }
    }

    /// Bools, enums, texts: one level per name, `0..n` bottom to top.
    fn discrete(names: &[&str], numbered: bool) -> Self {
        let mut legend = Vec::new();
        if numbered {
            let entries = names.iter().enumerate().take(MAX_LEGEND);
            legend.extend(entries.map(|(i, name)| format!("#{i} {}", quoted(name))));
            if names.len() > MAX_LEGEND {
                legend.push(format!("and {} more texts", names.len() - MAX_LEGEND));
            }
        }
        #[allow(clippy::cast_precision_loss, reason = "level numbers are small")]
        let position = |level: usize| level as f64;
        let every = names.len().div_ceil(MAX_LEVEL_LABELS).max(1);
        let ticks = names
            .iter()
            .enumerate()
            .step_by(every)
            .map(|(i, name)| {
                let label = if numbered {
                    format!("#{i}")
                } else {
                    quoted(name)
                };
                (position(i), label)
            })
            .collect();
        YAxis {
            radix: Radix::Dec,
            low: 0.0,
            high: position(names.len().saturating_sub(1)),
            scale: Scale::Linear,
            origin: None,
            levels: Some(names.iter().map(|n| (*n).to_owned()).zip(0..).collect()),
            numbered,
            ticks,
            ends: 0,
            references: 0,
            legend,
        }
    }

    /// `8` instead of `8.000`: the decimals are only there for the shortest times.
    fn shorten_labels(&mut self) {
        for (_, label) in self
            .ticks
            .iter_mut()
            .filter(|(_, label)| label.contains('.'))
        {
            *label = label.trim_end_matches('0').trim_end_matches('.').to_owned();
        }
    }

    /// The widest label to show; renderers cut longer ones. Numbers are never cut: they would be
    /// misread.
    pub(super) fn label_width(&self) -> usize {
        if self.levels.is_some() {
            MAX_Y_LABEL
        } else {
            usize::MAX
        }
    }

    /// Whether all values are equal (or there are none): such plots need no height.
    pub(super) fn is_flat(&self) -> bool {
        self.levels.is_none() && self.high <= self.low
    }

    /// Labels in the order renderers place them, skipping those too close to placed ones: reference
    /// values (what a reader checks against), then the ends, then the round values in between,
    /// each from the top.
    pub(super) fn ticks_by_priority(&self) -> Vec<(f64, String)> {
        let (ends, rest) = self.ticks.split_at(self.ends);
        let (references, rest) = rest.split_at(self.references);
        let from_top = |ticks: &[(f64, String)]| {
            let mut ticks = ticks.to_vec();
            ticks.sort_by(|a, b| b.0.total_cmp(&a.0));
            ticks
        };
        from_top(references)
            .into_iter()
            .chain(ends.iter().cloned())
            .chain(from_top(rest))
            .collect()
    }

    /// Labels the values of `references` on a number axis (other than the ends), replacing round
    /// values at the same position. More than [`MAX_REFERENCE_LABELS`] values get no labels.
    fn label_references(&mut self, references: &[Side]) {
        if self.levels.is_some() {
            return;
        }
        let mut taken: HashSet<u64> = self.ticks[..self.ends]
            .iter()
            .map(|(p, _)| p.to_bits())
            .collect();
        let mut values = Vec::new();
        for reference in references {
            for (_, value) in reference.w.trace(reference.id).changes() {
                let Some(x) = Number::of(reference.decl(), value) else {
                    continue;
                };
                let position = self.place(x);
                if taken.insert(position.to_bits()) {
                    values.push((position, *reference, value.clone()));
                    if values.len() > MAX_REFERENCE_LABELS {
                        return;
                    }
                }
            }
        }
        let rounds = self.ticks.split_off(self.ends);
        self.references = values.len();
        self.ticks.extend(number_labels(&values));
        self.ticks.extend(
            rounds
                .into_iter()
                .filter(|(p, _)| !taken.contains(&p.to_bits())),
        );
    }

    /// How a value on a discrete axis is called; `None` for undefined values.
    pub(super) fn name(&self, decl: &SignalDecl, value: &Value) -> Option<String> {
        let key = discrete_key(decl, self.radix, value)?;
        let level = self.levels.as_ref()?.get(&key)?;
        Some(if self.numbered {
            format!("#{level}")
        } else {
            quoted(&key)
        })
    }

    /// The number of levels of a discrete axis; `None` for continuous axes.
    pub(super) fn level_count(&self) -> Option<usize> {
        self.levels.as_ref().map(HashMap::len)
    }

    /// The axis position of a value; `None` for undefined values (nothing drawn).
    #[allow(clippy::cast_precision_loss, reason = "a few levels")]
    pub(super) fn position(&self, decl: &SignalDecl, value: &Value) -> Option<f64> {
        match &self.levels {
            None => Number::of(decl, value).map(|x| self.place(x)),
            Some(levels) => discrete_key(decl, self.radix, value)
                .and_then(|key| levels.get(&key))
                .map(|&level| level as f64),
        }
    }

    /// The lowest and highest position that is allowed at `tick`.
    pub(super) fn tolerated(&self, band: &Band, tick: Tick) -> Option<(f64, f64)> {
        Some(self.places(band.at(tick)?))
    }

    /// Where these two numbers are.
    pub(super) fn places(&self, [low, high]: [Number; 2]) -> (f64, f64) {
        (self.place(low), self.place(high))
    }

    /// Labels the ends of a window only if they are as round as the other labels: they say nothing about the values.
    fn drop_odd_ends(&mut self) {
        let round: Vec<f64> = self.ticks[self.ends..].iter().map(|(at, _)| *at).collect();
        let gaps = round.windows(2).map(|ends| (ends[1] - ends[0]).abs());
        let step = gaps.fold(f64::INFINITY, f64::min);
        if !step.is_finite() || self.scale != Scale::Linear {
            return;
        }
        let is_round = |at: f64| {
            let steps = (at - round[0]) / step;
            (steps - steps.round()).abs() < 1e-6
        };
        let ends = self
            .ticks
            .drain(..self.ends)
            .filter(|(at, _)| is_round(*at));
        let mut ticks: Vec<(f64, String)> = ends.collect();
        self.ends = ticks.len();
        ticks.append(&mut self.ticks);
        self.ticks = ticks;
    }

    /// The smallest and the largest value of a signal, if they are beyond this axis.
    pub(super) fn beyond(&self, track: &Track) -> [Option<String>; 2] {
        let mut ends = [(self.low, None), (self.high, None)];
        for side in track.all_sides() {
            for (_, value) in side.w.trace(side.id).changes() {
                let Some(at) = self.position(side.decl(), value) else {
                    continue;
                };
                if at < ends[0].0 {
                    ends[0] = (at, Some((side, value)));
                }
                if at > ends[1].0 {
                    ends[1] = (at, Some((side, value)));
                }
            }
        }
        ends.map(|(_, end)| end.map(|(side, value)| side.text(value)))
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

/// Whether both are ints, both reals, and so on: values of different types are never equal.
pub(super) fn same_type(a: &SignalDecl, b: &SignalDecl) -> bool {
    std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind)
}

/// The key of a bool, enum or text value on a discrete axis, or of a register: `0`/`1`, the label, the text, the number.
fn discrete_key(decl: &SignalDecl, radix: Radix, value: &Value) -> Option<String> {
    match (value, &decl.kind) {
        (Value::Bool(b), _) => Some(if *b { "1" } else { "0" }.to_owned()),
        (Value::Enum(i), Kind::Enum { variants }) => Some(variants[*i as usize].to_string()),
        (Value::Text(text), _) => Some(text.to_string()),
        (Value::Int(_), _) => Some(value_text(decl, radix, value)),
        _ => None,
    }
}

/// Labels for the values of one axis, at their positions: as shown elsewhere if that is short
/// enough, binary numbers otherwise in hex. Longer ones become `1.7e38`, with as many digits as it
/// takes to tell the labels apart; if 6 digits don't, 64-bit numbers are written in full.
fn number_labels(values: &[(f64, Side, Value)]) -> Vec<(f64, String)> {
    let is_binary = |side: &Side| side.look.radix == Radix::Bin;
    let mut full: Vec<String> = values.iter().map(|(_, s, v)| s.text(v)).collect();
    let too_long = values
        .iter()
        .zip(&full)
        .any(|((_, s, _), text)| is_binary(s) && text.len() > MAX_RADIX_LABEL);
    if too_long {
        for ((_, side, value), text) in values.iter().zip(&mut full) {
            if let (Value::Int(i), true) = (value, is_binary(side)) {
                *text = int_text(&side.decl().kind, *i, Radix::Hex);
            }
        }
    }
    let scientific = |digits: usize| -> Vec<String> {
        values
            .iter()
            .zip(&full)
            .map(|((_, side, value), text)| {
                let max = match side.look.radix {
                    Radix::Dec => MAX_Y_LABEL,
                    _ => MAX_RADIX_LABEL,
                };
                match Number::of(side.decl(), value) {
                    Some(x) if text.len() > max => format!("{:.digits$e}", x.to_f64()),
                    _ => text.clone(),
                }
            })
            .collect()
    };
    let distinct = |labels: &Vec<String>| {
        let mut seen = HashSet::new();
        labels.iter().all(|l| seen.insert(l.as_str()))
    };
    let labels = match (1..=6).map(scientific).find(distinct) {
        Some(labels) => labels,
        None if full.iter().all(|l| l.len() <= MAX_EXACT_LABEL) => full,
        None => scientific(1),
    };
    values.iter().map(|(p, ..)| *p).zip(labels).collect()
}

/// The distance of round values between `low` and `high`: 1, 2 or 5 times a power of ten, about `parts` times in
/// the range. Ints get integer steps, reals steps of at least one unit of their last decimal. With both
/// ends, in units of the last value, and how many of these are one unit of the signal.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "the float only picks the size of a step"
)]
fn round_step(
    side: Side,
    low: Number,
    high: Number,
    parts: f64,
) -> Option<(i128, [i128; 2], i128)> {
    let decl = side.decl();
    let own = decl.kind.decimals().unwrap_or(0);
    // Everything in units of the finest precision involved, so all steps are exact.
    let prec = own.max(low.prec).max(high.prec);
    let (low, high) = (low.units_at(prec)?, high.units_at(prec)?);
    let finest = 10i128.pow(u32::from(prec - own));
    let raw = (high.abs_diff(low) as f64 / parts).max(finest as f64);
    let step = if matches!(decl.kind, Kind::Int { .. }) && side.look.radix != Radix::Dec {
        // Hex and binary: powers of two, so labels are round in that radix.
        1i128.checked_shl(raw.log2().ceil() as u32)
    } else {
        (0..=38)
            .flat_map(|exponent| [1, 2, 5].map(|m| 10i128.pow(exponent).checked_mul(m)))
            .find(|s| s.is_none_or(|s| s as f64 >= raw * 0.999))
            .flatten()
    };
    Some((step.filter(|s| *s > 0)?, [low, high], finest))
}

/// About how many round values an axis has, and how many parts if that leaves too much room at its ends.
const COARSE: f64 = 4.0;
const FINE: f64 = 12.0;

/// `units` of [`round_step`] as a value of the signal.
fn value_of(side: Side, units: i128, finest: i128) -> Option<Value> {
    match side.decl().kind {
        Kind::Real { .. } => i64::try_from(units / finest).ok().map(Value::Real),
        _ => Some(Value::Int(units / finest)),
    }
}

/// Labels at round values strictly between `low` and `high`, not closer than half a step to either end, unless
/// `near_ends`.
fn round_values(side: Side, low: Number, high: Number, near_ends: bool) -> Vec<Value> {
    let Some((step, [low, high], finest)) = round_step(side, low, high, COARSE) else {
        return Vec::new();
    };
    let first = low.div_euclid(step) + i128::from(low.rem_euclid(step) > 0);
    let least = if near_ends {
        1
    } else {
        step.unsigned_abs().div_ceil(2)
    };
    iter::successors(first.checked_mul(step), |x| x.checked_add(step))
        .take_while(|x| *x <= high)
        .filter(|x| x.abs_diff(low) >= least && x.abs_diff(high) >= least)
        .filter_map(|x| value_of(side, x, finest))
        .collect()
}

/// The value of a signal that is next to `x`.
fn value_near(side: Side, x: f64) -> Option<(Number, Value)> {
    let units = quantize(x, side.decl().kind.decimals()?).ok()?;
    let value = match side.decl().kind {
        Kind::Real { .. } => Value::Real(units),
        _ => Value::Int(units.into()),
    };
    Some((Number::of(side.decl(), &value)?, value))
}

/// The next round values around `low` and `high`; for a symlog axis, powers of ten. `None` if there are none,
/// or if the range is a single value.
fn round_ends(side: Side, low: Number, high: Number) -> Option<[(Number, Value); 2]> {
    if low.compare(high) == Ordering::Equal {
        return None;
    }
    let around = |parts: f64| {
        let (step, [low, high], _) = round_step(side, low, high, parts)?;
        let below = low.div_euclid(step).checked_mul(step)?;
        let steps = high.div_euclid(step) + i128::from(high.rem_euclid(step) > 0);
        Some([below, steps.checked_mul(step)?])
    };
    let (_, [low, high], finest) = round_step(side, low, high, COARSE)?;
    let ends = match side.look.scale {
        Scale::Linear => {
            let ends @ [below, above] = around(COARSE)?;
            // Not mostly empty, as from -50 to 100 for values from -1 to 80.
            #[allow(clippy::cast_precision_loss, reason = "only a share")]
            let filled = high.abs_diff(low) as f64 / above.abs_diff(below) as f64;
            if filled < 0.6 { around(FINE)? } else { ends }
        }
        Scale::SymLog => {
            let decimals = side.decl().kind.decimals()?;
            let one = finest.checked_mul(10i128.pow(u32::from(decimals)))?;
            [
                -power_above(low.checked_neg()?, one)?,
                power_above(high, one)?,
            ]
        }
    };
    let [low, high] = ends.map(|units| {
        let value = value_of(side, units, finest)?;
        Some((Number::of(side.decl(), &value)?, value))
    });
    Some([low?, high?])
}

/// The smallest of …, -100, -10, -1, 0, 1, 10, 100, … times `one` that is at least `x`.
fn power_above(x: i128, one: i128) -> Option<i128> {
    let powers = || iter::successors(Some(one), |power| power.checked_mul(10));
    if x > 0 {
        powers().find(|power| *power >= x)
    } else {
        let below = x.unsigned_abs();
        let powers = powers().take_while(|power| power.unsigned_abs() <= below);
        Some(powers.last().map_or(0, |power| -power))
    }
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

/// Position on a continuous axis. Symlog: linear within ±1, log10 beyond.
fn transform(x: f64, scale: Scale) -> f64 {
    match scale {
        Scale::Linear => x,
        Scale::SymLog => x.signum() * (1.0 + x.abs()).log10(),
    }
}

/// The first tick of a column.
pub(super) fn start_of(column: &Column) -> Tick {
    match column {
        Column::Tick { tick, .. } => *tick,
        Column::Gap { range, .. } => range.start,
    }
}

/// Whether a plot sample starts in `column`: the first column of a tick or of a folded stretch.
pub(super) fn starts_sample(column: &Column) -> bool {
    matches!(
        column,
        Column::Tick { first: true, .. } | Column::Gap { index: 0, .. }
    )
}

/// The first column showing `tick`: its own, or the folded stretch containing it.
pub(super) fn column_of(columns: &[Column], tick: Tick) -> Option<usize> {
    let i = columns.partition_point(|c| ticks_of(c).end <= tick);
    ticks_of(columns.get(i)?).contains(&tick).then_some(i)
}

/// Whether a column shows a tick inside one of `spans`.
pub(super) fn column_in(column: &Column, spans: &[Range<Tick>]) -> bool {
    let ticks = ticks_of(column);
    let next = spans.partition_point(|s| s.end <= ticks.start);
    spans.get(next).is_some_and(|s| s.start < ticks.end)
}

/// The ticks that a column shows.
pub(super) fn ticks_of(column: &Column) -> Range<Tick> {
    match column {
        Column::Tick { tick, .. } => *tick..Tick(tick.0 + 1),
        Column::Gap { range, .. } => range.clone(),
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

/// `text` on one line, without control characters: line breaks and tabs become spaces, others
/// `�`. The recorder rejects them, but snapshot files may contain them, and a terminal would
/// execute them.
pub(super) fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect()
}

/// `text` as snapshot files write it: quoted if it is empty or contains spaces.
pub(super) fn quoted(text: &str) -> String {
    let mut out = String::new();
    write_escaped(&mut out, text).expect("writing to a String");
    out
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

/// An unsigned number in hexadecimal or binary has all digits of its type, so that one can compare bits.
fn int_text(kind: &Kind, i: i128, radix: Radix) -> String {
    let sign = if i < 0 { "-" } else { "" };
    let bits = match kind {
        Kind::Int {
            signed: false,
            bits,
        } => usize::from(*bits),
        _ => 0,
    };
    let number = i.unsigned_abs();
    match radix {
        Radix::Dec => i.to_string(),
        Radix::Hex => format!("{sign}0x{number:0width$x}", width = bits / 4),
        Radix::Bin => {
            let digits = format!("{number:0bits$b}");
            // `0b0000_0110`
            let first = digits.len() % 4;
            let (first, rest) = digits.split_at(if digits.len() > 4 {
                first
            } else {
                digits.len()
            });
            let groups = rest.as_bytes().chunks(4).map(|group| {
                let group = group.iter().map(|digit| char::from(*digit));
                group.collect::<String>()
            });
            let first = (!first.is_empty()).then(|| first.to_owned());
            let groups: Vec<String> = first.into_iter().chain(groups).collect();
            format!("{sign}0b{}", groups.join("_"))
        }
    }
}

/// A value as text: ints in `radix`, reals with their precision, text quoted like in
/// snapshot files when needed.
pub(crate) fn value_text(decl: &SignalDecl, radix: Radix, value: &Value) -> String {
    match value {
        Value::Undefined => "x".to_owned(),
        Value::Bool(b) => u8::from(*b).to_string(),
        Value::Int(i) => int_text(&decl.kind, *i, radix),
        Value::Enum(index) => match &decl.kind {
            Kind::Enum { variants } => one_line(&variants[*index as usize]),
            _ => unreachable!("recording invariant: enum values only on enum signals"),
        },
        Value::Real(v) => match decl.kind {
            Kind::Real { prec } => format_fixed(*v, prec),
            _ => unreachable!("recording invariant: real values only on real signals"),
        },
        Value::Text(text) => quoted(text),
    }
}

/// `int u8`, `real prec=2`, `enum`, …
pub(super) fn kind_text(kind: &Kind) -> String {
    match kind {
        Kind::Int { signed, bits } => format!("int {}{bits}", if *signed { 'i' } else { 'u' }),
        Kind::Real { prec } => format!("real prec={prec}"),
        other => other.keyword().to_owned(),
    }
}

/// `plc -> valve: open position=80`, as in the snapshot file, and when it arrives: `, arrives at 30 ms`.
pub(super) fn message_text(labels: &TimeLabels, w: &Recording, index: usize) -> String {
    let message = &w.messages()[index];
    let at_once = Message {
        arrived: Some(message.tick),
        ..message.clone()
    };
    let mut out = String::new();
    write_message(&mut out, w, index, &at_once).expect("writing to a String");
    let arrival = if message.time_on_way() == Some(0) {
        String::new()
    } else {
        arrival_text(labels, message)
    };
    one_line(&out) + &arrival
}

/// `, arrives at 30 ms`.
pub(super) fn arrival_text(labels: &TimeLabels, message: &Message) -> String {
    match message.arrived {
        Some(tick) => format!(", arrives at {}", labels.point(tick)),
        None => ", never arrives".to_owned(),
    }
}

/// A log entry with its time: `27.6 s  raised …`, or `138 cycles  raised …` without a period.
pub(super) fn log_line(labels: &TimeLabels, tick: Tick, text: &str) -> String {
    format!("{}  {text}", labels.since_start(tick))
}

/// `tick`, or `cycle (10ms)`.
pub(super) fn timebase_text(tb: Timebase) -> String {
    match tb.period {
        Some(p) => format!("{} ({})", tb.unit.as_str(), format_duration(p)),
        None => tb.unit.as_str().to_owned(),
    }
}

/// Labels of the time axis: tick numbers, or the time in one unit if the tick period is known. Or the values of a signal.
#[derive(Debug, Clone)]
pub(crate) struct TimeLabels {
    timebase: Timebase,
    /// Unit name and nanoseconds per unit, if the period is known.
    unit: Option<(&'static str, u128)>,
    /// How many ticks a labelled one stands for.
    step: u64,
    /// Where the time is 0.
    zero: Tick,
    /// What is there instead of the time.
    pub(super) axis: Option<Rc<XAxis>>,
}

impl TimeLabels {
    /// The unit is the largest of s, ms, us and ns that `end` spans at least 10 times, so labels
    /// are short and mostly whole. Beyond 10³⁸ ns, ticks are labelled instead.
    pub(crate) fn new(timebase: Timebase, end: Tick) -> Self {
        const UNITS: [(&str, u128); 4] = [
            ("s", 1_000_000_000),
            ("ms", 1_000_000),
            ("us", 1_000),
            ("ns", 1),
        ];
        let span = timebase
            .period
            .and_then(|p| p.as_nanos().checked_mul(u128::from(end.0)));
        let unit = span.map(|span| {
            UNITS
                .into_iter()
                .find(|&(_, scale)| span >= 10 * scale)
                .unwrap_or(UNITS[3])
        });
        Self {
            timebase,
            unit,
            step: 1,
            zero: Tick(0),
            axis: None,
        }
    }

    /// For two recordings that are compared without a picture.
    pub(crate) fn of(old: &Recording, new: &Recording) -> Self {
        let (old, new) = align(old, new);
        let axis = XAxis::of(Some(&old), &new, |decl| decl.path.to_string());
        Self::new(new.timebase(), old.end().max(new.end()))
            .with_zero(new.zero())
            .along(axis.map(Rc::new))
    }

    /// Counts from the tick `zero`.
    pub(super) fn with_zero(self, zero: Tick) -> Self {
        Self { zero, ..self }
    }

    /// How far `tick` is from where the time is 0.
    pub(super) fn distance(&self, tick: Tick) -> u64 {
        tick.0.abs_diff(self.zero.0)
    }

    /// With the values of a signal instead of the time.
    pub(crate) fn along(self, axis: Option<Rc<XAxis>>) -> Self {
        Self { axis, ..self }
    }

    /// For an axis on which a tick stands for `step` ones.
    fn in_steps(self, step: u64) -> Self {
        Self { step, ..self }
    }

    /// `40` (ticks, or ms if the unit is ms), `2.5`.
    pub(super) fn label(&self, tick: Tick) -> String {
        if let Some(axis) = &self.axis {
            return axis.label(tick).to_owned();
        }
        match tick.0.checked_sub(self.zero.0) {
            Some(after) => self.amount(after),
            None => format!("-{}", self.amount(self.zero.0 - tick.0)),
        }
    }

    /// So many ticks, as a number without the unit.
    pub(super) fn amount(&self, ticks: u64) -> String {
        let tick = Tick(ticks.saturating_mul(self.step));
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

    /// How long a tick of the axis is in its unit, and how many decimals that takes.
    #[allow(clippy::cast_precision_loss, reason = "for the axis of a page")]
    pub(super) fn of_a_tick(&self) -> (f64, usize) {
        let label = self.amount(1);
        let digits = label.split_once('.').map_or(0, |(_, digits)| digits.len());
        (label.parse().unwrap_or(1.0), digits)
    }

    /// A distance of `ticks`: `50 ms`, or `5 cycles` without a period.
    pub(crate) fn length(&self, ticks: u64) -> String {
        if let Some((unit, _)) = self.unit {
            return format!("{} {unit}", self.amount(ticks));
        }
        let name = self.timebase.unit.as_str();
        let ticks = ticks.saturating_mul(self.step);
        if ticks == 1 {
            format!("1 {name}")
        } else {
            format!("{ticks} {name}s")
        }
    }

    /// What [`label`](Self::label) counts: `ms`, or `tick`.
    pub(super) fn unit(&self) -> &str {
        if let Some(axis) = &self.axis {
            return axis.unit.as_deref().unwrap_or(&axis.name);
        }
        self.unit
            .map_or(self.timebase.unit.as_str(), |(unit, _)| unit)
    }

    /// From one tick to another, with and without the unit: how long it takes, or from which value to which one.
    pub(super) fn between(&self, stretch: &Stretch) -> [String; 2] {
        let ticks = &stretch.ticks;
        if let Some(axis) = &self.axis {
            let text = format!("{}–{}", axis.label(ticks.start), axis.label(ticks.end));
            return [axis.with_unit(&text), text];
        }
        let ticks = ticks.end.0 - ticks.start.0;
        let from = if stretch.is_whole() { "" } else { "at least " };
        self.length_in(ticks, stretch.unit.as_ref())
            .map(|length| format!("{from}{length}"))
    }

    /// A distance of `ticks`, with and without the unit, or in a unit with a name, which always stays there.
    pub(super) fn length_in(&self, ticks: u64, unit: Option<&LengthUnit>) -> [String; 2] {
        let nanos = || {
            let nanos = self.timebase.period?.as_nanos();
            let ticks = u128::from(ticks.saturating_mul(self.step));
            i128::try_from(nanos.checked_mul(ticks)?).ok()
        };
        match unit.and_then(|unit| unit.length(nanos()?)) {
            Some(length) => [length.clone(), length],
            None => [self.length(ticks), self.amount(ticks)],
        }
    }

    /// How long it takes from one tick to another, with and without the unit, or how far it goes, there and back.
    pub(super) fn way(&self, ticks: &Range<Tick>) -> [String; 2] {
        if let Some(axis) = &self.axis {
            let way = axis.way(ticks);
            return [axis.with_unit(&way), way];
        }
        let ticks = ticks.end.0 - ticks.start.0;
        [self.length(ticks), self.amount(ticks)]
    }

    /// The time since the start, or the value there.
    pub(super) fn since_start(&self, tick: Tick) -> String {
        match &self.axis {
            None if self.zero == Tick(0) => self.length(tick.0),
            _ => self.point(tick),
        }
    }

    /// How long a recording is that ends before `end`, or its last value.
    pub(crate) fn whole(&self, end: Tick) -> String {
        match &self.axis {
            Some(_) => self.point(Tick(end.0.saturating_sub(1))),
            None => self.length(end.0),
        }
    }

    /// A point in time: `50 ms`, or `tick 5` without a period.
    pub(crate) fn point(&self, tick: Tick) -> String {
        if let Some(axis) = &self.axis {
            return axis.with_unit(axis.label(tick));
        }
        match self.unit {
            Some((unit, _)) => format!("{} {unit}", self.label(tick)),
            None => format!("{} {}", self.timebase.unit.as_str(), self.label(tick)),
        }
    }

    /// `showing 110–130 ms of 0–900 ms`.
    pub(super) fn part(&self, shown: &Range<Tick>, full: &Range<Tick>) -> String {
        format!("showing {} of {}", self.stretch(shown), self.stretch(full))
    }

    /// From one point in time to another: `110–130 ms`. Without a period, the ticks in it: `tick 3`,
    /// `ticks 3–4`.
    pub(super) fn stretch(&self, ticks: &Range<Tick>) -> String {
        if let Some(axis) = &self.axis {
            let [from, to] = [ticks.start, Tick(ticks.end.0 - 1)].map(|tick| axis.label(tick));
            return if from == to {
                axis.with_unit(from)
            } else {
                axis.with_unit(&format!("{from}–{to}"))
            };
        }
        let name = self.timebase.unit.as_str();
        // A dash next to a minus is hard to read.
        let to = if ticks.start < self.zero {
            " to "
        } else {
            "–"
        };
        match (self.unit, ticks.end.0 - 1) {
            (Some((unit, _)), _) => {
                format!(
                    "{}{to}{} {unit}",
                    self.label(ticks.start),
                    self.label(ticks.end)
                )
            }
            (None, last) if last == ticks.start.0 => format!("{name} {}", self.label(ticks.start)),
            (None, last) => format!(
                "{name}s {}{to}{}",
                self.label(ticks.start),
                self.label(Tick(last))
            ),
        }
    }

    /// Only the unit, where there is little room.
    pub(super) fn short_caption(&self) -> &str {
        match &self.axis {
            Some(axis) => axis.unit.as_deref().unwrap_or_default(),
            None => self.unit(),
        }
    }

    /// `tick`, `cycle`, `ms (10ms/cycle)`, or `frequency [Hz]`.
    pub(super) fn caption(&self) -> String {
        if let Some(axis) = &self.axis {
            return axis.heading();
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Plot, Recorder, Timebase, diff};

    /// A side without options.
    fn plain(w: &Recording, id: SignalId) -> Side<'_> {
        Side::new(w, id, &Shown::new(&View::default(), w, None))
    }

    /// Three signals: `b` changes, `a` and `n` don't, `late` only gets its value at tick 1.
    fn mixed(b: bool) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let (a, sb, n) = (rec.bool("a"), rec.bool("b"), rec.int::<u8>("n"));
        let late = rec.bool("late");
        rec.unit(n, "ms");
        rec.set(a, true);
        rec.set(sb, false);
        rec.set(n, 50);
        rec.tick(1);
        rec.set(sb, b);
        rec.set(late, true);
        rec.finish()
    }

    /// A fixed range applies exactly, and goes on to the next round value where something is beyond it.
    #[test]
    fn a_range_is_the_least_that_is_shown() {
        let labels = |values: [f64; 2], for_image: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let p = rec.real("p", 1);
            for (t, value) in (0..).zip(values) {
                rec.tick(t);
                rec.set(p, value);
            }
            let w = rec.finish();
            let view = View::of(Plot::all().range("p", 0.0, 16.5));
            let picture = Picture::of_recording(&w, &view);
            let axis = &picture.tracks[0].axes(for_image)[0];
            let at = |x: f64| axis.ticks.iter().find(|(at, _)| (at - x).abs() < 1e-9);
            [axis.low, axis.high].map(|position| at(position).unwrap().1.clone())
        };
        for for_image in [true, false] {
            assert_eq!(labels([4.0, 5.0], for_image), ["0.0", "16.5"]);
        }
        assert_eq!(labels([4.0, 17.0], true), ["0.0", "20.0"]);
        assert_eq!(labels([4.0, 17.0], false), ["0.0", "17.0"]);
        assert_eq!(labels([-3.0, 5.0], true), ["-5.0", "16.5"]);
    }

    #[test]
    fn a_picture_names_what_it_leaves_out() {
        let details = |view: &View| Picture::of_recording(&mixed(true), view).details;
        assert_eq!(details(&View::default()), [] as [&str; 0]);
        let view = View::of(Plot::of(["b"]))
            .radix("n", Radix::Hex)
            .explain("b", "the button");
        assert_eq!(
            details(&view),
            [
                "constant: a = 1, n = 0x32 ms",
                "not shown: late",
                "b: the button"
            ]
        );
        // A reference is shown in the plot of its target.
        let reference = View::of(Plot::of(["n"]).reference("n", "limit"));
        let mut rec = Recorder::new(Timebase::ticks());
        rec.int::<u8>("n");
        rec.int::<u8>("limit");
        let w = rec.finish();
        assert_eq!(
            Picture::of_recording(&w, &reference).details,
            [] as [&str; 0]
        );
    }

    #[test]
    fn differences_are_shown_even_if_the_view_leaves_the_signal_out() {
        let (old, new) = (mixed(true), mixed(false));
        let d = diff(&old, &new);
        let paths = |context| -> Vec<String> {
            let view = View::of(Plot::of(["late", "a"]));
            Picture::of_diff(&old, &new, &d, &view, context)
                .tracks
                .iter()
                .map(|t| t.path.clone())
                .collect()
        };
        assert_eq!(paths(false), ["b"]);
        assert_eq!(paths(true), ["late", "a", "b"]);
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
        let picture = Picture::of_recording(&old, &View::default());
        let opts = crate::render::TermOptions::default();
        let texts = |picture: &Picture| -> Vec<String> {
            let labels = picture.time_labels();
            picture
                .log
                .iter()
                .map(|e| e.terminal(&labels, &opts))
                .collect()
        };
        assert_eq!(texts(&picture), ["2.5 s  raised alarms.a"]);
        assert_eq!(picture.details, [""; 0]);
        let new = record("raised alarms.b");
        let d = diff(&old, &new);
        let picture = Picture::of_diff(&old, &new, &d, &View::default(), false);
        assert_eq!(
            texts(&picture),
            ["- 2.5 s  raised alarms.a", "+ 2.5 s  raised alarms.b"]
        );
        // The signals say what was going on.
        assert_eq!(picture.tracks.len(), 1);
        assert_eq!(picture.focus, Tick(25));
    }

    /// `value` (1) and `limit` (5), and a view with `limit` as a reference for `target`.
    fn with_reference(target: &str) -> (Recording, View) {
        let mut rec = Recorder::new(Timebase::ticks());
        let value = rec.int::<i32>("value");
        let limit = rec.int::<i32>("limit");
        rec.set(value, 1);
        rec.set(limit, 5);
        (
            rec.finish(),
            View::of(Plot::all().reference(target, "limit")),
        )
    }

    #[test]
    fn references_move_into_their_target_plot() {
        let (w, view) = with_reference("value");
        let picture = Picture::of_recording(&w, &view);
        let paths: Vec<&str> = picture.tracks.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths, ["value"]);
        assert_eq!(picture.tracks[0].references.len(), 1);
        let axis = &picture.tracks[0].axes(false)[0];
        assert_eq!(
            (axis.low, axis.high),
            (0.0, 4.0),
            "the axis covers the reference, from 1 to 5"
        );
        assert!(axis.legend.is_empty(), "the name is at its line");
    }

    #[test]
    fn reference_values_are_labelled_first() {
        let mut rec = Recorder::new(Timebase::ticks());
        let value = rec.int::<i32>("value");
        let limit = rec.int::<i32>("limit");
        rec.set(limit, 4);
        for (t, v) in [0, 10].into_iter().enumerate() {
            rec.tick(t as u64);
            rec.set(value, v);
        }
        let w = rec.finish();
        let view = View::of(Plot::all().reference("value", "limit"));
        let picture = Picture::of_recording(&w, &view);
        let axis = &picture.tracks[0].axes(false)[0];
        let labels: Vec<String> = axis
            .ticks_by_priority()
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(
            labels[..3],
            ["4", "0", "10"],
            "reference, then the ends: {labels:?}"
        );
        assert_eq!(
            labels.iter().filter(|l| *l == "4").count(),
            1,
            "no round 4 twice"
        );
        assert_eq!(axis.references, 1);
    }

    /// What the picture leaves out is in one line.
    #[test]
    fn messages_are_counted() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (shown, hidden) = (rec.bool("shown"), rec.bool("hidden"));
        for t in 0..60 {
            rec.tick(t);
            rec.set(shown, t > 9);
            rec.set(hidden, t > 9);
            rec.message("a", "b", "m");
        }
        let text = crate::render::document(&rec.finish(), &View::of(Plot::of(["shown"]))).text;
        assert!(text.contains(">not shown: hidden, 60 messages<"), "{text}");
    }

    /// Such views don't pass the check, but an accepted recording may have other kinds.
    #[test]
    fn only_numbers_are_references() {
        let tracks = |target_is_bool: bool, reference_is_bool: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            for (path, is_bool) in [("target", target_is_bool), ("limit", reference_is_bool)] {
                if is_bool {
                    rec.bool(path);
                } else {
                    rec.int::<u8>(path);
                }
            }
            let view = View::of(Plot::all().reference("target", "limit"));
            Picture::of_recording(&rec.finish(), &view).tracks.len()
        };
        assert_eq!(tracks(false, false), 1);
        assert_eq!((tracks(true, false), tracks(false, true)), (2, 2));
    }

    #[test]
    fn a_reference_for_itself_is_a_plain_signal() {
        let (w, view) = with_reference("limit");
        let picture = Picture::of_recording(&w, &view);
        assert_eq!(picture.tracks.len(), 2);
        assert!(picture.tracks.iter().all(|t| t.references.is_empty()));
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
        let w = rec.finish();
        assert_eq!(
            value_text(w.decl(h.id()), Radix::Hex, &Value::Int(-255)),
            "-0xff"
        );
        assert_eq!(
            value_text(w.decl(b.id()), Radix::Bin, &Value::Int(5)),
            "0b0000_0101"
        );
        let text = |kind, value, radix| int_text(&kind, value, radix);
        let int = |signed, bits| Kind::Int { signed, bits };
        assert_eq!(text(int(false, 16), 0x6, Radix::Hex), "0x0006");
        assert_eq!(text(int(false, 64), 0x6, Radix::Hex), "0x0000000000000006");
        assert_eq!(
            text(int(false, 16), 0x231, Radix::Bin),
            "0b0000_0010_0011_0001"
        );
        assert_eq!(text(int(true, 16), 0x31, Radix::Bin), "0b11_0001");
        assert_eq!(text(int(true, 16), 5, Radix::Bin), "0b101");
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
        let side = |id| plain(&w, id);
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
        rec.set(flow, -50);
        rec.tick(1);
        rec.set(flow, 20_000);
        let w = rec.finish();
        let view = View::of(Plot::all().scale("flow", Scale::SymLog));
        let axis = YAxis::new(&[Side::new(&w, flow.id(), &Shown::new(&view, &w, None))]);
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
            let radix = if hex { Radix::Hex } else { Radix::Dec };
            let view = View::default().radix("n", radix);
            let mut rec = Recorder::new(Timebase::ticks());
            let n = rec.int::<i32>("n");
            for (t, v) in (0u64..).zip(values) {
                rec.tick(t);
                rec.set(n, *v);
            }
            let w = rec.finish();
            let side = Side::new(&w, n.id(), &Shown::new(&view, &w, None));
            let axis = YAxis::new(&[as_curve(side)]);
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

    /// From one round value to another, whatever is between them.
    #[test]
    fn images_have_round_ends() {
        let ends = |values: &[f64], prec: u8, scale: Scale| {
            let mut rec = Recorder::new(Timebase::ticks());
            let p = rec.real("p", prec);
            for (t, v) in (0..).zip(values) {
                rec.tick(t);
                rec.set(p, *v);
            }
            let w = rec.finish();
            let view = View::of(Plot::all().scale("p", scale));
            let side = Side::new(&w, p.id(), &Shown::new(&view, &w, None));
            let axis = YAxis::with_limits(&[side], &[], true, MAX_TEXT_LABEL);
            let labels = axis.ticks[..axis.ends].iter().map(|(_, l)| l.clone());
            labels.collect::<Vec<_>>()
        };
        let linear = |values: &[f64], prec| ends(values, prec, Scale::Linear);
        assert_eq!(linear(&[0.17, 1.31], 2), ["0.00", "1.50"]);
        assert_eq!(linear(&[0.21, 1.44], 2), ["0.00", "1.50"], "the same");
        assert_eq!(linear(&[-0.3, 1.0], 1), ["-0.5", "1.0"]);
        assert_eq!(linear(&[-7.0, -2.0], 0), ["-8", "-2"]);
        assert_eq!(linear(&[0.0, 100.0], 0), ["0", "100"], "they are round");
        assert_eq!(
            linear(&[-0.5, 86.5], 1),
            ["-10.0", "90.0"],
            "not from -50 to 100"
        );
        assert_eq!(linear(&[49.0, 51.0], 0), ["49", "51"]);
        assert_eq!(linear(&[5.3], 1), ["5.3"], "a single value stays");
        let symlog = |values: &[f64], prec| ends(values, prec, Scale::SymLog);
        assert_eq!(symlog(&[-50.0, 20_000.0], 0), ["-100", "100000"]);
        assert_eq!(symlog(&[0.0, 1.0], 0), ["0", "1"]);
        assert_eq!(symlog(&[30.0, 1000.0], 0), ["10", "1000"]);
        assert_eq!(symlog(&[-300.0, -20.0], 1), ["-1000.0", "-10.0"]);
        assert_eq!(symlog(&[0.2, 5.0], 1), ["0.0", "10.0"]);
        // The accepted one may be more precise.
        let record = |prec: u8, value: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let p = rec.real("p", prec);
            rec.set(p, value);
            rec.finish()
        };
        let (old, new) = (record(3, 0.171), record(1, 1.3));
        let view = View::default();
        let shown = Shown::new(&view, &new, Some(&old));
        let sides = [&old, &new].map(|w| Side::new(w, SignalId::from_index(0), &shown));
        let axis = YAxis::with_limits(&sides, &[], true, MAX_TEXT_LABEL);
        assert_eq!(axis.ticks[0].1, "0.0");
        assert_eq!(axis.ticks[1].1, "1.5");
        // At the end of what a value can be, it isn't rounded.
        let mut rec = Recorder::new(Timebase::ticks());
        let n = rec.int::<i128>("n");
        rec.set(n, i128::MIN);
        rec.tick(1);
        rec.set(n, i128::MAX);
        let w = rec.finish();
        for scale in [Scale::Linear, Scale::SymLog] {
            let view = View::of(Plot::all().scale("n", scale));
            let side = Side::new(&w, n.id(), &Shown::new(&view, &w, None));
            assert_eq!(
                YAxis::with_limits(&[side], &[], true, MAX_TEXT_LABEL).ends,
                2
            );
        }
    }

    /// Not as a register.
    fn as_curve(side: Side) -> Side {
        let look = Look {
            is_word: false,
            ..side.look
        };
        Side { look, ..side }
    }

    /// A number in hexadecimal or binary is a register, unless something says that it is a quantity.
    #[test]
    fn registers_are_boxes() {
        let record = |words: &[u16], tolerance: u32| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (word, other) = (rec.int::<u16>("word"), rec.int::<u16>("other"));
            rec.tolerance(word, tolerance);
            rec.set(other, 7);
            for (t, value) in (0..).zip(words) {
                rec.tick(t * 10);
                rec.set(word, *value);
            }
            rec.tick(10 * words.len() as u64);
            rec.finish()
        };
        let (old, new) = (record(&[0x6, 0xf, 0x80], 0), record(&[0x6, 0x7, 0x80], 0));
        let hex = |plot: Plot| View::of(plot).radix("word", Radix::Hex);
        let is_box = |w: &Recording, view: &View| {
            let shown = Shown::new(view, w, None);
            let side = Side::find(w, "word", &shown).unwrap();
            side.category() == Category::Word
        };
        let view = hex(Plot::all());
        assert!(is_box(&old, &view));
        assert!(!is_box(&old, &View::default()));
        assert!(!is_box(&record(&[6, 7], 1), &view), "a tolerance");
        for plot in [
            Plot::all().range("word", 0.0, 300.0),
            Plot::all().scale("word", Scale::SymLog),
            Plot::all().reference("word", "other"),
            Plot::all().reference("other", "word"),
            Plot::all().difference("word"),
            Plot::all().interpolation("word", Interpolation::Step),
        ] {
            assert!(!is_box(&old, &hex(plot.clone())), "{plot:?}");
        }
        let counter: Vec<u16> = (0..100).collect();
        assert!(!is_box(&record(&counter, 0), &view), "a counter");

        let d = diff(&old, &new);
        let svg = crate::render::document_diff(&old, &new, &d, &view).text;
        for name in [">0x0006<", ">0x000f<", ">0x0007<", ">0x0080<"] {
            assert!(svg.contains(name), "{name}: {svg}");
        }
        let options = crate::render::TermOptions::default();
        let text = crate::render::terminal_diff(&old, &new, &d, &view, &options);
        assert!(text.contains("0x000f") && text.contains("0x0007"), "{text}");
        assert!(!text.contains('┤'), "{text}");
    }

    /// The axis of an int signal with these values, labels bottom to top.
    fn int_axis<T>(values: &[T], radix: Radix) -> (YAxis, Vec<String>)
    where
        T: crate::record::IntType + Copy + for<'a> crate::record::SignalType<Arg<'a> = T>,
    {
        let mut rec = Recorder::new(Timebase::ticks());
        let id = rec.int::<T>("n");
        for (t, v) in (0u64..).zip(values) {
            rec.tick(t);
            rec.set(id, *v);
        }
        let w = rec.finish();
        let view = View::default().radix("n", radix);
        let axis = YAxis::new(&[as_curve(Side::new(
            &w,
            id.id(),
            &Shown::new(&view, &w, None),
        ))]);
        let mut ticks = axis.ticks.clone();
        ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
        (axis, ticks.into_iter().map(|(_, l)| l).collect())
    }

    #[test]
    fn neighbouring_large_ints_stay_apart() {
        let big = 1u64 << 60;
        let (axis, labels) = int_axis(&[big, big + 1], Radix::Dec);
        assert!(!axis.is_flat());
        assert_eq!((axis.low, axis.high), (0.0, 1.0));
        assert_eq!(labels, ["1152921504606846976", "1152921504606846977"]);
        let (axis, _) = int_axis(&[i128::MIN, i128::MAX], Radix::Dec);
        assert!(axis.high.is_finite() && !axis.is_flat());
        assert!(
            !int_axis(&[i64::MAX - 100, i64::MAX], Radix::Dec)
                .0
                .is_flat()
        );
    }

    #[test]
    fn long_numbers_keep_what_tells_them_apart() {
        let timestamps = [1_760_000_000_000u64, 1_760_000_000_100];
        assert_eq!(
            int_axis(&timestamps, Radix::Dec).1,
            ["1760000000000", "1760000000050", "1760000000100"]
        );
        // 17 digits and more: scientific, with more digits if one is not enough.
        assert_eq!(
            int_axis(&[0, 10u64.pow(18)], Radix::Dec).1,
            ["0", "5.0e17", "1.0e18"]
        );
        assert_eq!(
            int_axis(
                &[10u64.pow(18), 10u64.pow(18) + 4 * 10u64.pow(15)],
                Radix::Dec
            )
            .1,
            ["1.000e18", "1.001e18", "1.002e18", "1.003e18", "1.004e18"]
        );
        // 128-bit numbers would take too much room.
        assert_eq!(
            int_axis(&[i128::MAX - 1, i128::MAX], Radix::Dec).1,
            ["1.7e38", "1.7e38"]
        );
        // Hex and binary numbers stay exact.
        assert_eq!(
            int_axis(&[0, u16::MAX], Radix::Bin).1.last().unwrap(),
            "0b1111_1111_1111_1111"
        );
        assert_eq!(
            int_axis(&[0, u64::MAX], Radix::Hex).1.last().unwrap(),
            "0xffffffffffffffff"
        );
        assert_eq!(
            int_axis(&[0, u32::MAX], Radix::Bin).1,
            [
                "0x00000000",
                "0x40000000",
                "0x80000000",
                "0xc0000000",
                "0xffffffff"
            ]
        );
    }

    #[test]
    fn many_texts_are_summed_up() {
        let mut rec = Recorder::new(Timebase::ticks());
        let long = rec.text("long");
        let short = rec.text("short");
        for t in 0..1000 {
            rec.tick(t);
            rec.set(long, &format!("a rather long message {t}"));
            rec.set(short, &format!("t{t}"));
        }
        let w = rec.finish();
        let axis = YAxis::new(&[plain(&w, long.id())]);
        assert_eq!(axis.level_count(), Some(1000), "each has its position");
        assert_eq!(axis.legend.len(), MAX_LEGEND + 1);
        assert_eq!(axis.legend.last().unwrap(), "and 968 more texts");
        for id in [long.id(), short.id()] {
            let axis = YAxis::new(&[plain(&w, id)]);
            assert!(axis.ticks.len() <= MAX_LEVEL_LABELS, "{}", axis.ticks.len());
        }
    }

    #[test]
    fn a_reference_that_keeps_changing_is_not_labelled() {
        let labels = |changes: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let value = rec.int::<u32>("value");
            let reference = rec.int::<u32>("reference");
            rec.set(value, 0);
            for t in 0..changes {
                rec.tick(t);
                rec.set(reference, u32::try_from(t).unwrap() + 1);
            }
            let w = rec.finish();
            let view = View::of(Plot::all().reference("value", "reference"));
            Picture::of_recording(&w, &view).tracks[0].axes(false)[0].references
        };
        assert_eq!(labels(5), 4, "the largest is the end of the axis");
        assert_eq!(labels(1000), 0);
    }

    #[test]
    fn columns_of_ticks() {
        let tick = |t, first| Column::Tick {
            tick: Tick(t),
            first,
        };
        let gap = |index| Column::Gap {
            range: Tick(6)..Tick(20),
            index,
        };
        let columns = [
            tick(5, true),
            tick(5, false),
            gap(0),
            gap(1),
            gap(2),
            tick(20, true),
        ];
        let found = [4, 5, 6, 19, 20, 21].map(|t| column_of(&columns, Tick(t)));
        assert_eq!(found, [None, Some(0), Some(2), Some(2), Some(5), None]);
        assert_eq!(column_of(&[], Tick(0)), None);
    }

    #[test]
    fn endless_time_is_labelled_in_ticks() {
        use std::time::Duration;

        let timebase = Timebase::cycles(Duration::MAX);
        let labels = TimeLabels::new(timebase, Tick(100_000_000_000));
        assert_eq!(labels.label(Tick(7)), "7");
        assert_eq!(labels.length(7), "7 cycles");
    }

    #[test]
    fn real_axes_step_in_their_precision() {
        let mut rec = Recorder::new(Timebase::ticks());
        let p = rec.real("p", 2);
        rec.set(p, 0.0);
        rec.tick(1);
        rec.set(p, 0.03);
        let w = rec.finish();
        let axis = YAxis::new(&[plain(&w, p.id())]);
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
        let axis = YAxis::new(&[plain(&old, s.id()), plain(&new, s.id())]);
        let labels: Vec<_> = axis.ticks.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["Run", "Idle", "Gone"]);
    }
}
