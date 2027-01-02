//! SVG drawing of a [`Picture`]: one vector staircase plot per signal, the time axis at the
//! bottom. See the [render docs](super).
//!
//! Layout, left to right: signal label, y labels, plot. Every number in the output is rounded to
//! one decimal and the element order is fixed, so equal input gives byte-identical files (they
//! are committed next to the snapshots). Colors come from CSS variables with a
//! `prefers-color-scheme: dark` variant; the SVG can be inlined into rustdoc and then follows
//! its theme.

mod arrows;
mod lanes;
mod legend;
pub(super) mod markers;
pub(super) mod slant;
mod states;
mod stems;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::iter;
use std::ops::Range;

use arrows::{Arrows, Edges};
use legend::Legend;
pub(super) use markers::Markers;
use markers::{Rect, STYLES, line_around};
use states::Band as Strips;
pub(super) use states::plots_on;

use super::arrows::no_room;
use super::close_up::{self, CloseUp};
use super::diagram::COLORS;
use super::diagram::{self, legend_svg};
use super::difference::Differences;
use super::layout::{Axis, Column, GAP_WIDTH, Piece};
use super::log::{self, Entry, RADIUS};
use super::names::Columns;
use super::path::{self, Around, Detail, Path};
use super::plot::{
    Band, Kin, Numbers, Picture, Role, Side, TimeLabels, Track, YAxis, column_in, column_of,
    nice_step, start_of, starts_sample, ticks_of, truncate,
};
use super::sides::Sides;
use super::summary::Visible;
use super::table::{Grid, Mark};
use crate::diff::Diff;
use crate::recording::Recording;
use crate::recording::over::align;
use crate::review::mark;
use crate::time::Tick;
use crate::view::View;

/// Font size and the assumed width of one monospace character.
pub(super) const FONT: f64 = 12.0;
pub(super) const CHAR: f64 = 7.2;
/// Outer margin.
pub(super) const MARGIN: f64 = 12.0;
/// Width of the plot area in "columns" of the [`Axis`], and in pixels, both at most.
const COLUMNS: usize = 640;
/// If more are needed, they are narrower than a pixel, but there are at most this many.
pub(super) const MOST_COLUMNS: usize = 20_000;
/// 960 would be used up by round numbers of ticks, such as 60 or 240, which tests often have. One more would
/// change the scale. So there is a tenth more.
const PLOT_WIDTH: f64 = 1056.0;
/// A difference that is smaller in either direction is easily missed, so a line below names it.
pub(super) const MIN_VISIBLE: f64 = 4.0;
/// Columns narrower than this share the points of a curve.
const THIN: f64 = 0.5;
/// Room for the number of a log entry.
const NUMBER: f64 = 20.0;
/// Height of int and real plots; distance between two levels of discrete plots, and the most
/// a discrete plot gets.
const NUMBER_HEIGHT: f64 = 96.0;
const LEVEL_GAP: f64 = 24.0;
const MAX_DISCRETE_HEIGHT: f64 = 192.0;
/// Widest track label, in characters; longer ones are cut.
pub(super) const MAX_LABEL: usize = 32;
/// Characters per line that free text (title, notes) has at least.
const MIN_TEXT: usize = 40;
/// Space above and below a plot inside its track, and between tracks.
const PAD: f64 = 8.0;
/// Height of a plot in which nothing is unusual, and of the row of letters above an overview.
const LOW_HEIGHT: f64 = 14.0;
const LETTER_ROW: f64 = 2.0 * RADIUS + 4.0;
/// Y labels closer than this to the previous one are left out.
const MIN_LABEL_GAP: f64 = 12.0;
/// Time labels are at least this far apart.
const MIN_TIME_GAP: f64 = 48.0;

/// Light and dark colors, as CSS custom properties. One hue for the data, as every plot shows one
/// signal. In a picture of differences, colors mean the same everywhere: what is gone is red, what is
/// new is green, and what both have is gray (`--ws-data`, see [`RULES`]).
pub(super) const LIGHT: &str = "--ws-bg:#ffffff;--ws-fg:#191919;--ws-muted:#666666;--ws-grid:#e7e7e7;\
--ws-blue:#2370cd;--ws-same:#6e7781;--ws-gone:#c62f30;--ws-fresh:#0b7a1e";
pub(super) const DARK: &str = "--ws-bg:#191919;--ws-fg:#efefef;--ws-muted:#9c9c9c;--ws-grid:#303030;\
--ws-blue:#519ced;--ws-same:#8d96a0;--ws-gone:#f07f80;--ws-fresh:#3fbf52";

/// Every selector is scoped to the root's `wavesnap` class, so an SVG inlined into a page
/// (e.g. rustdoc) styles only itself. Colors follow `prefers-color-scheme`, or a page's
/// `data-theme` attribute on the root element (as rustdoc sets it), where the background is
/// left to the page.
const RULES: &str = "\
.wavesnap{--ws-data:var(--ws-blue)}.wavesnap.diff{--ws-data:var(--ws-same)}\
.wavesnap text{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12px;fill:var(--ws-fg)}\
.wavesnap .muted{fill:var(--ws-muted)}.wavesnap .grid{stroke:var(--ws-grid);stroke-width:1}\
.wavesnap .new{fill:none;stroke:var(--ws-data);stroke-width:1}\
.wavesnap .gone-line{fill:none;stroke:var(--ws-gone);stroke-width:1;stroke-dasharray:4 3}\
.wavesnap .fresh-line{fill:none;stroke:var(--ws-fresh);stroke-width:1}\
.wavesnap .differs{fill:var(--ws-fresh);fill-opacity:.12}.wavesnap .differs.gone{fill:var(--ws-gone)}\
.wavesnap .tolerance{fill:var(--ws-blue);fill-opacity:.15}\
.wavesnap .axis{stroke:var(--ws-muted);stroke-width:1}\
.wavesnap .guide{stroke:var(--ws-muted);stroke-width:1;stroke-dasharray:3 3;opacity:.7}\
.wavesnap .ruler{fill:none;stroke:var(--ws-fg);stroke-width:1}\
.wavesnap .mark{font-size:10px;fill:var(--ws-muted);fill-opacity:.7}";

/// For plots with references: these are thin and pale, and the curve itself is thicker.
const REFERENCES: &str = "\
.wavesnap .reference{fill:none;stroke:var(--ws-muted);stroke-width:1;stroke-opacity:.6}\
.wavesnap .main{stroke-width:1.6}";
/// What the other signals on the same axis do.
const BEHIND: &str =
    ".wavesnap .behind{fill:none;stroke:var(--ws-muted);stroke-width:1;stroke-opacity:.35}";
/// For two recordings with names, in addition to [`LIGHT`] and [`DARK`]: none is gone or new.
pub(super) const NAMED_LIGHT: &str =
    "--ws-gone:#1f66bd;--ws-fresh:#b5179e;--ws-outside:#fff3cf;--ws-band:#dfe9f7";
pub(super) const NAMED_DARK: &str =
    "--ws-gone:#58a6ff;--ws-fresh:#ea6ad6;--ws-outside:#2e2708;--ws-band:#21303f";
const NAMED: &str = "\
.wavesnap.named .gone-line,.wavesnap.named .ruler.gone,.wavesnap.named .arrow.gone{stroke-dasharray:none}.wavesnap.named .struck{text-decoration:none}\
.wavesnap.named .differs,.wavesnap.named .differs.gone,.wavesnap.named .area{fill:var(--ws-outside);fill-opacity:1}\
.wavesnap.named .tolerance{fill:var(--ws-band);fill-opacity:1}";

/// Of an image with only paths, so that there is room for the lines below.
const MIN_PATH_WIDTH: f64 = 560.0;
/// How wide paths next to each other can be: about as wide as a long plot over time with its labels.
const PATHS_WIDTH: f64 = 1160.0;

/// Between a plot and the names of its references.
const TO_NAME: f64 = 15.0;

/// In front of the [mark](crate::review::mark) of a recording.
const MARK: &str = "data ";

/// The mark in an image, if it has one.
pub(super) fn mark_of(svg: &str) -> Option<&str> {
    let (_, mark) = svg.strip_suffix("</text></svg>\n")?.rsplit_once('>')?;
    mark.strip_prefix(MARK)
}

/// The complete style sheet, with these styles in addition to those of all images.
fn style(more: &str, sides: &Sides) -> String {
    let mut out = themes(".wavesnap", LIGHT, DARK) + RULES + more;
    // Last, so that it is in place of the others.
    if sides.are_named() {
        out += &(themes(".wavesnap.named", NAMED_LIGHT, NAMED_DARK) + NAMED);
    }
    out
}

/// These variables in light and dark mode, for the images that `root` selects.
fn themes(root: &str, light: &str, dark: &str) -> String {
    format!(
        "{root}{{{light}}}@media (prefers-color-scheme:dark){{{root}{{{dark}}}}}\
         :root[data-theme=light] {root}{{{light};--ws-bg:transparent}}\
         :root[data-theme=dark] {root},:root[data-theme=ayu] {root}{{{dark};--ws-bg:transparent}}"
    )
}

/// Which recording a curve is from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// There is no other.
    Only,
    Old,
    New,
    /// The whole signal is gone.
    Gone,
    /// The whole signal is new.
    Fresh,
}

/// One plot: an axis, the curves on it, and an optional caption under the track label.
pub(super) struct PlotSpec<'a> {
    pub(super) axis: YAxis,
    curves: Vec<(Side<'a>, Style)>,
    pub(super) caption: Option<String>,
    /// Where the curves are apart, so each has its own color.
    apart: Vec<Range<Tick>>,
    /// Whether the recordings have names. Then both curves are drawn also where they agree.
    is_named: bool,
    /// Whether it is a curve of the difference between both.
    is_difference: bool,
    /// Where the test fails, as the values differ by more than the tolerance. The background is colored there.
    pub(super) fails: &'a [Range<Tick>],
    /// It also fails where only one of the recordings goes on. This is too simple to need a close-up.
    rest: Option<Range<Tick>>,
    /// What is allowed, if values may differ by a tolerance.
    tolerance: Option<Band<'a>>,
    /// Its only label, if it is low.
    low: Option<(f64, String)>,
    /// States are strips instead of curves.
    band: Option<Strips>,
    /// The signals to compare with, on the same axis.
    references: Vec<PlotSpec<'a>>,
    /// What stands at the end of its line, if there are several signals.
    name: Option<String>,
    /// What it is if it is one of the `references`.
    kin: Kin,
}

/// A track with its plots.
type Plots<'a> = (&'a Track<'a>, Vec<PlotSpec<'a>>);

impl PlotSpec<'_> {
    /// How far to the right the names of states go, from the start of the plot.
    pub(super) fn names_end(&self) -> f64 {
        self.band.as_ref().map_or(0.0, Strips::right)
    }

    /// How many characters its labels at the y-axis have.
    pub(super) fn label_width(&self) -> usize {
        if let Some(band) = &self.band {
            return band.tag_width();
        }
        let most = self.axis.label_width();
        let labels = self.axis.ticks.iter().map(|(_, label)| label);
        (labels.map(|label| label.chars().count().min(most)))
            .max()
            .unwrap_or(0)
    }

    /// Whether its values stand alone.
    fn has_stems(&self) -> bool {
        !self.curves.is_empty() && self.curves.iter().all(|(side, _)| side.has_stems())
    }

    /// How far below the top of the plot its first line is.
    fn first_line(&self) -> f64 {
        self.band.as_ref().map_or(0.0, |band| band.top() + 5.0)
    }

    /// Whether only one of the recordings has the signal, so the test fails.
    fn is_alone(&self) -> bool {
        (self.curves.iter()).any(|(_, style)| matches!(style, Style::Gone | Style::Fresh))
    }

    /// Whether it shows only the accepted values.
    fn is_accepted(&self) -> bool {
        (self.curves.iter()).all(|(_, style)| matches!(style, Style::Old | Style::Gone))
    }

    /// Whether the test fails in a column, because of the signal or one of its references.
    pub(super) fn is_failing(&self, column: &Column) -> bool {
        self.is_alone()
            || column_in(column, self.fails)
            || column_in(column, self.rest.as_slice())
            || self.references.iter().any(|r| r.is_failing(column))
    }

    /// Whether a tolerance of the signal or of one of its references is drawn.
    fn has_tolerance(&self) -> bool {
        self.tolerance.is_some() || self.references.iter().any(Self::has_tolerance)
    }
}

pub(super) fn recording(w: &Recording, view: &View) -> String {
    let picture = Picture::of_recording(w, view);
    draw(&picture, Some(&mark(w)))
}

pub(super) fn diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> String {
    let (old, new) = align(old, new);
    // If the recordings have names, one also wants to see what agrees.
    let context = view.names.is_some();
    let differences = Differences::of(&old, &new, view);
    let picture = Picture::of_diff(&old, &new, diff, view, context);
    draw(&picture.with_differences(&differences, diff), None)
}

/// The plots of a track, see [`PlotSpec`].
pub(super) fn plots<'a>(track: &Track<'a>) -> Vec<PlotSpec<'a>> {
    let mut axes = track.axes(true).into_iter();
    let mut specs = Vec::new();
    let is_named = track.names.are_named();
    // A signal that only one of them has.
    let alone = |is_old: bool| {
        if is_named {
            track.names.name(is_old).to_owned()
        } else {
            track.names.alone(is_old)
        }
    };
    let difference = track.difference;
    for (side, role) in &track.sides {
        let (style, caption) = match role {
            _ if difference.is_some() => (Style::New, None),
            Role::Only | Role::Same => (Style::Only, None),
            Role::Removed => (Style::Gone, Some(alone(true))),
            Role::Added => (Style::Fresh, Some(alone(false))),
        };
        specs.push(PlotSpec {
            axis: axes.next().expect("one axis per side"),
            curves: vec![(*side, style)],
            caption,
            apart: difference.map_or_else(Vec::new, |d| d.fails.to_vec()),
            is_named,
            is_difference: difference.is_some(),
            fails: difference.map_or(&[], |d| d.fails),
            rest: None,
            tolerance: difference.and_then(|_| track.band()),
            low: None,
            band: None,
            references: Vec::new(),
            name: None,
            kin: track.kin,
        });
    }
    if let Some((old, new, spans)) = track.changed {
        if old.category() == new.category() {
            let shared = axes.next().expect("shared axis");
            specs.push(PlotSpec {
                axis: shared,
                curves: vec![(old, Style::Old), (new, Style::New)],
                caption: None,
                apart: track.apart(),
                is_named,
                is_difference: false,
                fails: spans,
                rest: track.rest.clone(),
                tolerance: track.band(),
                low: None,
                band: None,
                references: Vec::new(),
                name: None,
                kin: track.kin,
            });
        } else {
            for (side, style) in [(old, Style::Old), (new, Style::New)] {
                specs.push(PlotSpec {
                    axis: axes.next().expect("one axis per side"),
                    curves: vec![(side, style)],
                    caption: Some(track.names.name(style == Style::Old).to_owned()),
                    apart: spans.to_vec(),
                    is_named,
                    is_difference: false,
                    fails: spans,
                    rest: track.rest.clone(),
                    tolerance: None,
                    low: None,
                    band: None,
                    references: Vec::new(),
                    name: None,
                    kin: track.kin,
                });
            }
        }
    }
    for spec in specs.iter_mut().filter(|_| track.is_low) {
        spec.low = track.usual.as_ref().and_then(|(usual, label)| {
            let (side, _) = spec.curves.first()?;
            Some((spec.axis.position(side.decl(), usual)?, label.clone()))
        });
    }
    // Only numbers have references, and then there is one plot.
    if let [spec] = &mut specs[..] {
        spec.name = track.own_name().map(str::to_owned);
        for reference in &track.references {
            let of_reference = plots(reference).into_iter().map(|own| PlotSpec {
                axis: spec.axis.clone(),
                name: Some(reference.name_for(track).to_owned()),
                ..own
            });
            spec.references.extend(of_reference);
        }
    }
    specs
}

/// Height of a plot's drawing area. References and tolerances get more, as distances matter there.
#[allow(clippy::cast_precision_loss, reason = "a few levels")]
fn plot_height(spec: &PlotSpec) -> f64 {
    if let Some(band) = &spec.band {
        return band.height();
    }
    let axis = &spec.axis;
    if spec.low.is_some() {
        return LOW_HEIGHT;
    }
    match axis.level_count() {
        None if axis.is_flat() => LEVEL_GAP,
        None if spec.is_difference => NUMBER_HEIGHT,
        None if !spec.references.is_empty() || spec.has_tolerance() => 2.0 * NUMBER_HEIGHT,
        None => NUMBER_HEIGHT,
        Some(n) => ((n.max(2) - 1) as f64 * LEVEL_GAP).min(MAX_DISCRETE_HEIGHT),
    }
}

/// Where the plots start, right of the track and y labels.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn plot_start(picture: &Picture, tracks: &[(&Track, Vec<PlotSpec>)]) -> f64 {
    let lanes = picture.extras.iter().flat_map(|extras| &extras.lanes);
    let names = picture
        .markers
        .iter()
        .filter(|marker| marker.has_short_name());
    let label_chars = tracks
        .iter()
        .flat_map(|(t, _)| t.label_lines())
        .chain(lanes.flat_map(|lane| [lane.label.clone(), lane.sub.clone()]))
        .chain(names.map(|marker| marker.label.clone()))
        .map(|l| l.chars().count().min(MAX_LABEL))
        .max()
        .unwrap_or(0)
        .max(picture.time_labels().caption().chars().count());
    let y_label_chars = tracks
        .iter()
        .flat_map(|(_, specs)| specs)
        .map(PlotSpec::label_width)
        .max()
        .unwrap_or(0);
    MARGIN + label_chars as f64 * CHAR + 16.0 + y_label_chars as f64 * CHAR + 8.0
}

/// How every image starts, by which wavesnap knows that it wrote it.
pub(super) const SVG_START: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" class=\"wavesnap";

/// The whole SVG document.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
/// `mark`: of the recording, if there is only one.
pub(super) fn draw(picture: &Picture, mark: Option<&str>) -> String {
    let axis = axis_of(picture);
    let has_time = !picture.has_only_paths();
    let columns = if has_time { axis.columns() } else { Vec::new() };
    let column_width = width_of_columns(columns.len(), axis.scale);
    let plot_width = column_width * columns.len() as f64;
    let (tracks, wide) = tracks_on(picture, &columns, column_width);

    let plot_x = plot_start(picture, &tracks);
    let width = least_width(picture, &tracks, plot_x, plot_width, has_time);
    let abbreviations = Columns::new(&picture.short, chars_between(MARGIN, width));
    let mut width = width.max(2.0 * MARGIN + abbreviations.width as f64 * CHAR);

    let mut body = String::new();
    let arrows = Arrows::new(picture, &columns, column_width, [plot_x, width]);
    let legend = Legend::new(picture, &tracks, &arrows, mark.is_none());
    let head = (plot_x, width, &abbreviations);
    let mut y = write_head(&mut body, picture, &legend, head);
    let frame = Frame {
        columns: &columns,
        column_width,
        plot_x,
        width,
    };
    let mut markers = Markers::new();
    // Without an axis, they are only on the paths.
    let above = picture.markers.iter().filter(|_| has_time);
    for marker in above.filter(|m| m.track.is_none()) {
        y = markers.place(marker, &frame, y);
    }
    let parts = picture.extras.iter().flat_map(|extras| &extras.parts);
    if parts.clone().next().is_some() {
        y += LETTER_ROW;
        let places = parts.clone().map(|part| (&part.letter, &part.tick));
        lanes::letters(&mut body, &frame, places, y - LETTER_ROW / 2.0);
    }
    let x_of = |tick| column_of(&columns, tick).map(|i| plot_x + i as f64 * column_width);
    let log = picture.placed_log();
    let numbers = Numbers::new(&log, x_of, |_| NUMBER);
    let numbers_top = y;
    y += numbers.rows as f64 * NUMBER;
    // The background goes first, but reaches as far down as the plots do.
    let mut plots = String::new();
    // On top of all lines.
    let mut letters = String::new();
    let close_ups = close_ups_of(picture, &tracks, wide, &frame, &axis);
    let mut edges = Vec::new();
    for (k, (track, specs)) in tracks.iter().enumerate() {
        y = draw_lanes(&mut plots, picture, &frame, k, y) + arrows.gap(k);
        let mut tops = Vec::new();
        // The letters stand above the plot.
        y += (close_ups
            .iter()
            .filter(|c| track.signals().any(|signal| c.is_of(signal))))
        .map(|close_up| close_up.mark(&mut letters, &frame, y))
        .fold(0.0, f64::max);
        for (i, spec) in specs.iter().enumerate() {
            let label = (i == 0).then_some(track.heading());
            let top = y;
            tops.push(y);
            y = draw_plot(&mut plots, &frame, spec, label, y);
            markers.add_plot(track, spec, &frame, top, y);
            if i == 0 {
                draw_sub(&mut plots, track, top + PAD + spec.first_line());
            }
        }
        edges.push(Edges::of(specs, &tops));
        for marker in picture.markers.iter().filter(|m| m.is_below(track)) {
            y = markers.place(marker, &frame, y);
        }
        y += if track.is_low { 0.0 } else { PAD };
    }
    y = draw_lanes(&mut plots, picture, &frame, tracks.len(), y);
    body.push_str(&plots);
    let mut lines = String::new();
    let names = arrows.draw(&mut lines, &edges, &markers.taken);
    markers.taken.extend(names);
    draw_numbers(
        &mut body,
        &picture.log,
        &numbers,
        numbers_top,
        y,
        &markers.taken,
    );
    body.push_str(&lines);
    markers.draw(&mut body, &frame, y);
    let labels = picture.time_labels();
    body.push_str(&letters);
    if has_time {
        y = time_axis(&mut body, &axis, &frame, y, &labels, &labels.caption());
    }
    y = write_log(&mut body, picture, y, width);
    let part = (has_time && axis.is_windowed()).then(|| labels.part(&axis.shown(), &axis.full));
    let seen = seen(picture, &tracks, &frame, &axis.shown(), &close_ups, &arrows);
    let no_room = no_room(arrows.hidden);
    for note in (part.into_iter().chain(no_room)).chain(picture.notes(&seen, false)) {
        y = wrapped(&mut body, MARGIN, y, width, 4.0, &note);
    }
    (y, width) = close_up::draw(&mut body, &close_ups, &labels, y, width);
    let grids = parts.map(|part| (part.letter, &part.grid));
    (y, width) = diagram::parts(&mut body, grids, y, width);
    let styles = styles_of(picture, &tracks, !close_ups.is_empty()) + &legend.styles();
    page([width, y + MARGIN], &body, &styles, mark, &picture.sides)
}

/// The differences that one sees in an image.
fn seen<'a>(
    picture: &'a Picture,
    tracks: &'a [Plots],
    frame: &Frame,
    shown: &Range<Tick>,
    close_ups: &'a [CloseUp],
    arrows: &Arrows,
) -> Visible<'a> {
    let mut signals = if picture.is_dense() {
        HashSet::new()
    } else {
        visible(tracks, frame, shown)
    };
    signals.extend(close_ups.iter().filter_map(CloseUp::says_it_all));
    signals.extend(picture.told(0.0));
    Visible {
        signals,
        messages: super::arrows::seen(&arrows.placed, &picture.arrows),
        ..Visible::default()
    }
}

/// How wide an image has to be for its plots and paths. `has_time`: whether there are plots over time.
#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn least_width(
    picture: &Picture,
    tracks: &[Plots],
    plot_x: f64,
    plot_width: f64,
    has_time: bool,
) -> f64 {
    let plots = if has_time {
        plot_x + names_end(tracks, plot_width).max(plot_width) + MARGIN
    } else {
        MIN_PATH_WIDTH
    };
    let least = 2.0 * MARGIN + MIN_TEXT as f64 * CHAR;
    let rows = rows_of_paths(&picture.paths).into_iter();
    let paths = rows.map(|row| row.iter().map(Path::width).sum::<f64>() + MARGIN);
    paths.fold(plots.max(least), f64::max)
}

/// Paths are next to each other if there is room, so that one can compare them.
fn rows_of_paths<'p, 'a>(paths: &'p [Path<'a>]) -> Vec<&'p [Path<'a>]> {
    let mut rows = Vec::new();
    let mut rest = paths;
    while !rest.is_empty() {
        let mut width = MARGIN;
        let fits = rest.iter().take_while(|path| {
            width += path.width();
            width <= PATHS_WIDTH
        });
        let (row, others) = rest.split_at(fits.count().max(1));
        rows.push(row);
        rest = others;
    }
    rows
}

/// What is above all plots over time. Returns the y below it.
fn write_head(
    body: &mut String,
    picture: &Picture,
    legend: &Legend,
    (plot_x, width, abbreviations): (f64, f64, &Columns),
) -> f64 {
    let mut y = write_title(body, picture.title.as_deref(), MARGIN, width);
    y = legend_svg(body, abbreviations, y);
    let start = if picture.has_only_paths() {
        MARGIN
    } else {
        plot_x
    };
    y = legend.draw(body, [start, y], width);
    for row in rows_of_paths(&picture.paths) {
        let (mut x, mut bottom) = (0.0, y);
        for (i, path) in row.iter().enumerate() {
            let marks = path.marks(&picture.markers);
            let around = Around {
                marks: &marks,
                log: &picture.log,
                has_rows: !picture.has_only_paths(),
            };
            let is_last = i + 1 == row.len();
            let end = if is_last { width - x } else { path.width() };
            if i > 0 {
                let _ = write!(body, r#"<g transform="translate({} 0)">"#, n(x));
            }
            bottom = bottom.max(path.svg(body, [y, end], &around, Detail::IMAGE));
            if i > 0 {
                body.push_str("</g>");
            }
            x += path.width();
        }
        y = bottom + PAD;
    }
    y
}

/// The styles of what is in it, in addition to those of all images.
fn styles_of(picture: &Picture, tracks: &[Plots], has_close_ups: bool) -> String {
    let has_states = (tracks.iter()).any(|(_, specs)| specs.iter().any(|s| s.band.is_some()));
    let has_markers = !picture.markers.is_empty();
    let markers = if has_markers { STYLES } else { "" };
    if picture.is_dense() {
        let states = if has_states || has_markers {
            states::STYLES
        } else {
            ""
        };
        let parts = picture.extras.iter().flat_map(|extras| &extras.parts);
        let has_markers = parts.map(|part| &part.grid).any(Grid::has_markers);
        return format!("{markers}{}{states}", diagram::styles(has_markers));
    }
    let has_arrows = !picture.arrows.is_empty();
    let has_colors =
        has_markers || !picture.log.is_empty() || has_close_ups || has_states || has_arrows;
    let states = if has_states || has_markers {
        states::STYLES
    } else {
        ""
    };
    let has_references = (tracks.iter()).any(|(track, _)| !track.references.is_empty());
    let references = if has_references { REFERENCES } else { "" };
    let mut others = tracks.iter().flat_map(|(track, _)| &track.references);
    let has_behind = others.any(|other| other.kin == Kin::Behind);
    let behind = if has_behind { BEHIND } else { "" };
    let has_paths = !picture.paths.is_empty();
    let paths = if has_paths { path::CSS } else { "" };
    let colors = if has_colors || has_references || has_paths {
        COLORS
    } else {
        ""
    };
    let has_stems = (tracks.iter()).any(|(_, specs)| specs.iter().any(PlotSpec::has_stems));
    let stems = if has_stems { stems::STYLES } else { "" };
    format!("{markers}{colors}{states}{references}{behind}{paths}{stems}")
}

/// How far to the right the names of states and references go, from the start of the plots.
#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn names_end(tracks: &[Plots], plot_width: f64) -> f64 {
    let specs = || tracks.iter().flat_map(|(_, specs)| specs);
    let bands = specs().map(PlotSpec::names_end);
    let references = specs().flat_map(|spec| spec.references.iter().chain([spec]));
    let names = (references.filter_map(|reference| reference.name.as_ref()))
        .map(|name| plot_width + TO_NAME + name.chars().count() as f64 * CHAR);
    bands.chain(names).fold(0.0, f64::max)
}

/// The plots of all tracks, and close-ups where states have too many names.
fn tracks_on<'a>(
    picture: &'a Picture<'a>,
    columns: &[Column],
    column_width: f64,
) -> (Vec<Plots<'a>>, Vec<CloseUp<'a>>) {
    let mut wide = Vec::new();
    let tracks = (picture.tracks.iter())
        .map(|track| {
            let (specs, crowds) = plots_on(track, columns, column_width, !picture.is_dense());
            if crowds.is_empty() {
                return (track, specs);
            }
            let room = close_up::MOST - wide.len();
            match CloseUp::of_crowds(picture, track, &crowds, columns, column_width, room) {
                Some(more) => {
                    wide.extend(more);
                    (track, specs)
                }
                // The names are at the y-axis then.
                None => (track, plots(track)),
            }
        })
        .collect();
    (tracks, wide)
}

/// An overview of messages has parts of a sequence diagram instead.
fn close_ups_of<'a>(
    picture: &'a Picture,
    tracks: &'a [(&'a Track<'a>, Vec<PlotSpec>)],
    wide: Vec<CloseUp<'a>>,
    frame: &Frame,
    axis: &Axis,
) -> Vec<CloseUp<'a>> {
    if picture.is_dense() {
        return Vec::new();
    }
    CloseUp::all(
        tracks,
        &picture.markers,
        wide,
        frame,
        &axis.shown(),
        &picture.full,
    )
}

/// The second line of a label, or what is next to it if there is no room below.
#[allow(clippy::cast_precision_loss, reason = "a few characters")]
fn draw_sub(body: &mut String, track: &Track, top: f64) {
    let Some(sub) = &track.sub else { return };
    let (x, y) = if track.is_low {
        let label = track.heading().chars().count() + 1;
        (label as f64 * CHAR, FONT * 0.8)
    } else {
        (0.0, FONT * 2.0)
    };
    text(body, MARGIN + x, top + y, "muted", sub);
}

/// Returns the y below the title.
fn write_title(body: &mut String, title: Option<&str>, mut y: f64, width: f64) -> f64 {
    for line in title
        .iter()
        .flat_map(|t| wrap(t, chars_between(MARGIN, width)))
    {
        text(body, MARGIN, y + FONT, "", &line);
        y += FONT + PAD;
    }
    y
}

/// All ticks if possible.
fn axis_of(picture: &Picture) -> Axis {
    if picture.is_dense() {
        return Axis::range(
            picture.full.clone(),
            picture.full.clone(),
            COLUMNS,
            usize::MAX,
        );
    }
    Axis::overview(
        picture.full.clone(),
        &picture.events(),
        picture.focus,
        COLUMNS,
        MOST_COLUMNS,
    )
}

/// The rows of messages that stand below so many tracks. Returns the y below them.
fn draw_lanes(body: &mut String, picture: &Picture, frame: &Frame, below: usize, y: f64) -> f64 {
    match &picture.extras {
        Some(extras) if extras.after == below => lanes::draw(body, frame, &extras.lanes, y),
        _ => y,
    }
}

#[allow(clippy::cast_precision_loss, reason = "a few thousand columns")]
fn width_of_columns(count: usize, scale: usize) -> f64 {
    if count == 0 {
        return PLOT_WIDTH;
    }
    // By ticks, as the number of columns per tick depends on how many there are.
    let scale = scale as f64;
    fixed_width(PLOT_WIDTH * scale / count as f64) / scale
}

/// The whole document, with styles in addition to those of all images. Without the `mark` of a recording, it
/// shows the differences between two.
pub(super) fn page(
    [width, mut height]: [f64; 2],
    body: &str,
    styles: &str,
    mark: Option<&str>,
    sides: &Sides,
) -> String {
    if mark.is_some() {
        height += 8.0;
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        // Half a pixel off, as lines 1 px wide on whole coordinates are sharp then.
        // The line break after the root tag makes the SVG one raw HTML block in Markdown, so it
        // can be inlined into rustdoc with `#[doc = include_str!(..)]`.
        "{SVG_START}{class}\" width=\"{w}\" height=\"{h}\" \
         viewBox=\"-0.5 -0.5 {w} {h}\" style=\"max-width:100%;height:auto\">",
        class = match mark {
            Some(_) => "",
            // Its own class, as a page with several images has the styles of all of them.
            None if sides.are_named() => " diff named",
            None => " diff",
        },
        w = n(width),
        h = n(height),
    );
    let _ = write!(
        out,
        r#"<style>{}</style><rect x="-0.5" y="-0.5" width="100%" height="100%" fill="var(--ws-bg)"/>"#,
        style(styles, sides)
    );
    out.push_str(body);
    // Last, so that it is found, see [`mark_of`].
    if let Some(mark) = mark {
        #[allow(clippy::cast_precision_loss, reason = "a few characters")]
        let count = (MARK.len() + mark.len()) as f64;
        let mark = format!("{MARK}{mark}");
        let x = width - MARGIN - count * CHAR;
        text(&mut out, x, height - 4.0, "mark", &mark);
    }
    out.push_str("</svg>\n");
    out
}

/// The texts of log entries with their numbers. Returns the y below them.
fn write_log(body: &mut String, picture: &Picture, mut y: f64, width: f64) -> f64 {
    let (labels, sides) = (picture.log_labels(), &picture.sides);
    for line in log::listed(&picture.log, &labels, sides, false) {
        let (entry, number) = match line {
            log::Listed::Entry(i) => (&picture.log[i], i + 1),
            log::Listed::Others(what) => {
                y += FONT + 6.0;
                text(body, MARGIN + 24.0, y, "muted", &format!("⋯ {what}"));
                continue;
            }
        };
        let class = match entry.mark() {
            Mark::Gone => "gone",
            Mark::New => "fresh",
            Mark::Same if entry.differs() => "",
            Mark::Same => "blue",
        };
        log::number(body, class, MARGIN + 8.0, y + FONT + 2.0, number);
        y = entry.svg(body, &labels, sides, [MARGIN + 24.0, y], width);
    }
    y
}

/// The numbers of log entries, each with a line through all plots.
#[allow(clippy::cast_precision_loss, reason = "a few rows")]
fn draw_numbers(
    body: &mut String,
    log: &[Entry],
    numbers: &Numbers,
    top: f64,
    bottom: f64,
    taken: &[Rect],
) {
    for &(row, x, i, is_old) in &numbers.places {
        let (class, line) = match (log[i].differs(), is_old) {
            (false, _) => ("blue", "new log-line"),
            (true, true) => ("gone", "gone-line"),
            (true, false) => ("fresh", "fresh-line"),
        };
        let y_of = |row: usize| top + (row as f64 + 0.5) * NUMBER;
        let y = y_of(row);
        // Not through the numbers below it.
        let near = numbers
            .places
            .iter()
            .filter(|place| (place.1 - x).abs() < RADIUS + 1.0);
        let lowest = near.map(|place| place.0).max().unwrap_or(row);
        let _ = write!(
            body,
            r#"<path class="{line}" d="{}"/>"#,
            line_around(x, y_of(lowest) + RADIUS, bottom, taken),
        );
        log::number(body, class, x, y, i + 1);
    }
}

/// The largest of …, 0.5, 0.75, 1, 1.5, 2, 3, 4, 6, 8, … that is at most `width`. So a recording that is a bit
/// longer only adds to the right of its image, and all else stays in place.
fn fixed_width(width: f64) -> f64 {
    let power = width.log2().floor().exp2();
    if power * 1.5 <= width {
        power * 1.5
    } else {
        power
    }
}

/// Where plots go horizontally.
pub(super) struct Frame<'a> {
    pub(super) columns: &'a [Column],
    pub(super) column_width: f64,
    pub(super) plot_x: f64,
    /// Of the whole image.
    pub(super) width: f64,
}

/// One plot at `y`: track label (if given) and caption, shaded differences, grid lines with y
/// labels, the curves, the text legend. Returns the y below it.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
pub(super) fn draw_plot(
    body: &mut String,
    frame: &Frame,
    spec: &PlotSpec,
    label: Option<&str>,
    y: f64,
) -> f64 {
    let Frame {
        columns,
        column_width,
        plot_x,
        width,
    } = *frame;
    let plot_width = column_width * columns.len() as f64;
    let height = plot_height(spec);
    let top = y + PAD;
    let first_line = top + spec.first_line();
    if let Some(label) = label {
        text_cut(body, MARGIN, first_line + FONT * 0.8, "", label, MAX_LABEL);
    }
    if let Some(caption) = &spec.caption {
        text(body, MARGIN, first_line + FONT * 1.9, "muted", caption);
    }
    if let Some(band) = &spec.band {
        band.draw(body, frame, spec, top);
        return texts_below(body, spec, plot_x, top + height + PAD, width);
    }
    let class = if spec.is_accepted() {
        "differs gone"
    } else {
        "differs"
    };
    let y_of = |position: f64| top + (1.0 - spec.axis.fraction(position)) * height;
    for (from, to) in areas(frame, spec, |c| spec.is_failing(c)) {
        background(body, class, [from, to], [y, height + 2.0 * PAD]);
    }
    let draw_tolerances = |body: &mut String| {
        for spec in spec.references.iter().chain([spec]) {
            draw_tolerance(body, frame, spec, y_of);
        }
    };
    // There, the band isn't transparent, as yellow and blue would be something else.
    if spec.is_named {
        draw_tolerances(body);
    }
    // Values closer than MIN_LABEL_GAP to an already placed one are left out.
    let ticks = match &spec.low {
        Some(tick) => vec![tick.clone()],
        None => spec.axis.ticks_by_priority(),
    };
    let mut placed: Vec<f64> = Vec::new();
    for (position, tick_label) in &ticks {
        let ty = y_of(*position);
        if placed.iter().any(|p| (ty - p).abs() < MIN_LABEL_GAP) {
            continue;
        }
        placed.push(ty);
        let _ = write!(
            body,
            r#"<line class="grid" x1="{}" y1="{}" x2="{}" y2="{}"/>"#,
            n(plot_x),
            n(ty),
            n(plot_x + plot_width),
            n(ty),
        );
        let _ = write!(
            body,
            r#"<text class="muted" x="{}" y="{}" text-anchor="end">{}</text>"#,
            n(plot_x - 6.0),
            n(ty + FONT * 0.35),
            cut(tick_label, spec.axis.label_width()),
        );
    }
    if !spec.is_named {
        draw_tolerances(body);
    }
    // The signal itself is on top.
    let is_main = spec.references.iter().any(|other| other.kin != Kin::Peer);
    for kin in [Kin::Behind, Kin::Reference, Kin::Peer] {
        for reference in spec.references.iter().filter(|other| other.kin == kin) {
            let class = match kin {
                Kin::Reference => "reference",
                Kin::Behind => "behind",
                Kin::Peer => "new",
            };
            let is_main = is_main && kin == Kin::Peer;
            draw_curves(body, frame, reference, (class, is_main), y_of);
        }
    }
    draw_curves(body, frame, spec, ("new", is_main), y_of);
    let bottom = y + height + 2.0 * PAD;
    write_names(body, frame, spec, y_of, bottom);
    texts_below(body, spec, plot_x, bottom, width)
}

fn background(body: &mut String, class: &str, [from, to]: [f64; 2], [y, height]: [f64; 2]) {
    let _ = write!(
        body,
        r#"<rect class="{class}" x="{}" y="{}" width="{}" height="{}"/>"#,
        n(from),
        n(y),
        n(to - from),
        n(height),
    );
}

/// The curve of a side.
fn curve(
    frame: &Frame,
    spec: &PlotSpec,
    side: &Side,
    y_of: impl Fn(f64) -> f64,
) -> Vec<Vec<Point>> {
    let Frame {
        columns,
        column_width,
        plot_x,
        ..
    } = *frame;
    let y_at = |c: &Column| {
        side.value(c)
            .and_then(|v| spec.axis.position(side.decl(), v))
            .map(&y_of)
    };
    if side.look.is_linear() {
        slopes(columns, column_width, plot_x, y_at)
    } else {
        stairs(columns, column_width, plot_x, y_at)
    }
}

/// What the tolerance allows around the accepted values.
fn draw_tolerance(body: &mut String, frame: &Frame, spec: &PlotSpec, y_of: impl Fn(f64) -> f64) {
    let Some(allowed) = &spec.tolerance else {
        return;
    };
    if spec.has_stems() {
        stems::tolerance(body, frame, spec, y_of);
        return;
    }
    let linear = allowed.side.look.is_linear();
    let d = band(
        frame.columns,
        frame.column_width,
        frame.plot_x,
        linear,
        |c| {
            let (low, high) = spec.axis.tolerated(allowed, start_of(c))?;
            Some((y_of(high), y_of(low)))
        },
    );
    let _ = write!(body, r#"<path class="tolerance" d="{d}"/>"#);
}

/// `class`: of what is the same in both, and whether it stands out from the others.
fn draw_curves(
    body: &mut String,
    frame: &Frame,
    spec: &PlotSpec,
    (own_class, is_main): (&str, bool),
    y_of: impl Fn(f64) -> f64,
) {
    if spec.has_stems() {
        stems::draw(body, frame, spec, is_apart(spec), y_of);
        return;
    }
    let apart = apart(frame, spec);
    // Accepted first, new on top.
    for (side, style) in &spec.curves {
        let curve = curve(frame, spec, side, &y_of);
        for (class, lines) in classes(spec, *style, curve, &apart) {
            let lines = if frame.column_width < THIN {
                thinned(lines)
            } else {
                lines
            };
            let d = path(&lines);
            if d.is_empty() {
                continue;
            }
            let class = if class == "new" { own_class } else { class };
            let main = if is_main { " main" } else { "" };
            let _ = write!(body, r#"<path class="{class}{main}" d="{d}"/>"#);
        }
    }
}

/// The names of several signals, at the ends of their lines. They go down if they would cover each other.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn write_names(
    body: &mut String,
    frame: &Frame,
    spec: &PlotSpec,
    y_of: impl Fn(f64) -> f64,
    bottom: f64,
) {
    let mut names = Vec::new();
    for reference in spec.references.iter().chain([spec]) {
        let Some(name) = reference.name.as_deref() else {
            continue;
        };
        let same = match reference.kin {
            Kin::Peer => "",
            _ if std::ptr::eq(reference, spec) => "",
            Kin::Reference | Kin::Behind => "muted",
        };
        let mut ends: Vec<(f64, &str)> = Vec::new();
        // If they agree, one name is enough.
        let agrees = reference.is_named && reference.fails.is_empty() && !reference.is_alone();
        let count = if agrees { 1 } else { reference.curves.len() };
        // If only one of them goes on, the other one doesn't end there.
        let last = reference.curves.iter().map(|(side, _)| side.w.end()).max();
        let ending = reference
            .curves
            .iter()
            .filter(|(side, _)| Some(side.w.end()) == last);
        let is_only = ending.clone().count() < reference.curves.len() && reference.apart.is_empty();
        for (side, style) in ending.take(count) {
            let position = |c: &Column| {
                reference
                    .axis
                    .position(side.decl(), side.value(c)?)
                    .map(&y_of)
            };
            let Some(y) = frame.columns.iter().rev().find_map(position) else {
                continue;
            };
            let class = match style {
                _ if agrees || is_only => same,
                Style::Only => same,
                Style::Old | Style::Gone => "gone",
                Style::New | Style::Fresh => "fresh",
            };
            match ends.last_mut() {
                Some(last) if (last.0 - y).abs() < 0.1 => last.1 = same,
                _ => ends.push((y, class)),
            }
        }
        names.extend(ends.into_iter().map(|(y, class)| (y, class, name)));
    }
    names.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut places: Vec<f64> = Vec::new();
    for (y, ..) in &names {
        places.push(places.last().map_or(*y, |last| y.max(last + FONT)));
    }
    let mut lowest = bottom - FONT * 0.35;
    for place in places.iter_mut().rev() {
        *place = place.min(lowest);
        lowest = *place - FONT;
    }
    let right = frame.plot_x + frame.columns.len() as f64 * frame.column_width;
    for ((y, class, name), place) in names.into_iter().zip(places) {
        let line = match class {
            "gone" => "gone-line",
            "fresh" => "fresh-line",
            _ => "reference",
        };
        let _ = write!(
            body,
            r#"<path class="{line}" d="M{} {}L{} {}"/>"#,
            n(right),
            n(y),
            n(right + TO_NAME - 4.0),
            n(place),
        );
        text(body, right + TO_NAME, place + FONT * 0.35, class, name);
    }
}

/// What the short names of a plot mean. Returns the y below that.
fn texts_below(body: &mut String, spec: &PlotSpec, x: f64, mut y: f64, width: f64) -> f64 {
    for entry in &spec.axis.legend {
        y = wrapped(body, x, y, width, 2.0, entry);
    }
    y
}

type Point = (f64, f64);

/// A corner of a [`band`]: x, and the y of its top and bottom edge.
type Corner = (f64, f64, f64);

/// Points at the same place are drawn as if they were one.
#[allow(clippy::cast_possible_truncation, reason = "about a thousand pixels")]
fn place(x: f64) -> i64 {
    (x / THIN).floor() as i64
}

/// A band with one corner per half a pixel, as wide as all of those there. The last one stays where it is.
fn thinned_band(corners: &[Corner]) -> Vec<Corner> {
    let near = corners.chunk_by(|a, b| place(a.0) == place(b.0));
    let widest = near.map(|near| {
        let top = near.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
        let bottom = near.iter().map(|c| c.2).fold(f64::NEG_INFINITY, f64::max);
        (near[0].0, top, bottom)
    });
    let mut out: Vec<Corner> = widest.collect();
    out.extend(corners.last());
    out.dedup();
    out
}

/// Curves with at most four points per half a pixel: the first, the highest, the lowest and the last one.
/// Pieces that are closer than that are one. They look the same, but an image of a long recording stays
/// small.
fn thinned(lines: Vec<Vec<Point>>) -> Vec<Vec<Point>> {
    let mut joined: Vec<Vec<Point>> = Vec::new();
    for line in lines {
        let end = joined
            .last()
            .and_then(|line| line.last())
            .map(|point| point.0);
        let start = line.first().map(|point| point.0);
        match (joined.last_mut(), end.zip(start)) {
            (Some(last), Some((end, start))) if start - end < THIN => last.extend(line),
            _ => joined.push(line),
        }
    }
    let thin = |line: Vec<Point>| -> Vec<Point> {
        let mut out = Vec::new();
        for near in line.chunk_by(|a, b| place(a.0) == place(b.0)) {
            let by_y = |a: &usize, b: &usize| near[*a].1.total_cmp(&near[*b].1);
            let lowest = (0..near.len()).min_by(by_y).unwrap_or(0);
            let highest = (0..near.len()).max_by(by_y).unwrap_or(0);
            let mut kept = [0, lowest, highest, near.len() - 1];
            kept.sort_unstable();
            out.extend(kept.map(|i| near[i]));
        }
        out.dedup();
        out
    };
    joined.into_iter().map(thin).collect()
}

/// Where the accepted and the new curve of a plot are apart, from left to right.
fn apart(frame: &Frame, spec: &PlotSpec) -> Vec<(f64, f64)> {
    areas(frame, spec, is_apart(spec))
}

/// Whether they are apart in a column: their values differ, or only one of them goes on.
fn is_apart(spec: &PlotSpec) -> impl Fn(&Column) -> bool {
    let ends = (spec.curves.iter())
        .filter(|(_, style)| matches!(style, Style::Old | Style::New))
        .map(|(side, _)| side.w.end());
    // A plot of its own doesn't show where the other one ends.
    let common = ends.min().filter(|_| spec.caption.is_none());
    move |c| column_in(c, &spec.apart) || common.is_some_and(|end| start_of(c) >= end)
}

/// The changed signals that need no line below the plots, as all of their differences can be seen.
fn visible<'a>(tracks: &'a [Plots], frame: &Frame, shown: &Range<Tick>) -> HashSet<&'a str> {
    let is_visible = |(_, specs, height): &(&Track, Vec<&PlotSpec>, f64)| {
        specs.iter().any(|spec| !spec.fails.is_empty())
            && hidden_in(specs, *height, frame, shown, MIN_VISIBLE).is_none()
    };
    (tracks.iter().flat_map(signals))
        .filter(is_visible)
        .map(|(track, ..)| track.path.as_str())
        .collect()
}

/// The signal of a track and its references, each with its curves and the height of their plot.
pub(super) fn signals<'a, 'b>(
    (track, specs): &'b Plots<'a>,
) -> Vec<(&'a Track<'a>, Vec<&'b PlotSpec<'a>>, f64)> {
    let height = specs.first().map_or(0.0, plot_height);
    let references = specs.iter().flat_map(|spec| &spec.references);
    iter::once((*track, specs.iter().collect(), height))
        .chain((track.references.iter().zip(references)).map(|(t, spec)| (t, vec![spec], height)))
        .collect()
}

/// The first stretch where a signal fails that can't be seen well: it isn't in `shown`, or narrower than
/// `least` pixels, or the curves aren't that far apart anywhere in it.
pub(super) fn hidden(
    specs: &[PlotSpec],
    frame: &Frame,
    shown: &Range<Tick>,
    least: f64,
) -> Option<Range<Tick>> {
    let height = specs.first().map_or(0.0, plot_height);
    let specs: Vec<&PlotSpec> = specs.iter().collect();
    hidden_in(&specs, height, frame, shown, least)
}

/// The same for plots of this height.
pub(super) fn hidden_in(
    specs: &[&PlotSpec],
    height: f64,
    frame: &Frame,
    shown: &Range<Tick>,
    least: f64,
) -> Option<Range<Tick>> {
    let of_spec = |spec: &&PlotSpec| {
        let is_drawn = |span: &&Range<Tick>| shown.start <= span.start && span.end <= shown.end;
        let missing = spec.fails.iter().find(|span| !is_drawn(span)).cloned();
        let fails = |c: &Column| column_in(c, spec.fails);
        let far = far_apart(spec, height, least);
        let unclear = (areas(frame, spec, fails).into_iter())
            .zip(runs(frame.columns, fails))
            .find(|((from, to), run)| {
                to - from < least || !frame.columns[run.clone()].iter().any(&far)
            })
            .map(|(_, run)| {
                let columns = &frame.columns[run];
                let end = columns.last().map_or(Tick(0), |c| ticks_of(c).end);
                start_of(&columns[0])..end
            });
        missing
            .into_iter()
            .chain(unclear)
            .min_by_key(|span| span.start)
    };
    specs
        .iter()
        .filter_map(of_spec)
        .min_by_key(|span| span.start)
}

/// Whether the curves of a plot are at least `least` pixels apart in a column, or only one is there.
fn far_apart(spec: &PlotSpec, height: f64, least: f64) -> impl Fn(&Column) -> bool {
    let sides: Vec<Side> = (spec.curves.iter())
        .filter(|(_, style)| matches!(style, Style::Old | Style::New))
        .map(|(side, _)| *side)
        .collect();
    move |c: &Column| {
        if spec.band.is_some() {
            return true;
        }
        let y_of = |side: &Side| {
            let position = spec.axis.position(side.decl(), side.value(c)?)?;
            Some(spec.axis.fraction(position) * height)
        };
        match sides.as_slice() {
            [old, new] => match (y_of(old), y_of(new)) {
                (Some(a), Some(b)) => (a - b).abs() >= least,
                (a, b) => a.is_some() != b.is_some(),
            },
            // Each has a plot of its own.
            _ => true,
        }
    }
}

/// The left and right ends of the stretches where `differs`, as the curves of a plot show them: straight
/// lines part at the sample before the first one that differs, and meet at the one after the last. What stands alone is in the middle.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn areas(frame: &Frame, spec: &PlotSpec, differs: impl Fn(&Column) -> bool) -> Vec<(f64, f64)> {
    let x_of = |i: usize| frame.plot_x + i as f64 * frame.column_width;
    let is_linear = (spec.curves.iter()).any(|(s, _)| s.look.is_linear());
    runs(frame.columns, differs)
        .into_iter()
        .map(|run| {
            if spec.has_stems() {
                // Around them.
                let half = stems::room(frame) / 2.0;
                let start = (x_of(run.start) - half).max(frame.plot_x);
                return (start, x_of(run.end) - half);
            }
            let before = frame.columns[..run.start].iter().rposition(starts_sample);
            let start = before.filter(|_| is_linear).unwrap_or(run.start);
            (x_of(start), x_of(run.end))
        })
        .collect()
}

/// How a curve is drawn: classes with the parts of it.
fn classes(
    spec: &PlotSpec,
    style: Style,
    curve: Vec<Vec<Point>>,
    apart: &[(f64, f64)],
) -> Vec<(&'static str, Vec<Vec<Point>>)> {
    let class = match style {
        Style::Only => "new",
        Style::Gone => "gone-line",
        Style::Fresh => "fresh-line",
        Style::Old | Style::New => {
            let (differs, same) = split(&curve, apart);
            let is_old = style == Style::Old;
            let mut parts = Vec::new();
            // What both have is drawn once.
            if !is_old || spec.caption.is_some() || spec.is_named {
                parts.push(("new", same));
            }
            parts.push((if is_old { "gone-line" } else { "fresh-line" }, differs));
            return parts;
        }
    };
    vec![(class, curve)]
}

/// Splits a curve into what is within one of the `areas`, with vertical lines at their edges, and the
/// rest.
fn split(curve: &[Vec<Point>], areas: &[(f64, f64)]) -> (Vec<Vec<Point>>, Vec<Vec<Point>>) {
    // Of many areas, only those near a line matter.
    let from_x = |x: f64| &areas[areas.partition_point(|(_, to)| *to < x)..];
    let is_within = |x: f64| from_x(x).first().is_some_and(|(from, _)| *from <= x);
    let (mut within, mut outside) = (Vec::new(), Vec::new());
    for line in curve {
        let mut last = None;
        for pair in line.windows(2) {
            let ((x1, y1), (x2, y2)) = (pair[0], pair[1]);
            let near = from_x(x1).iter().take_while(|(from, _)| *from < x2);
            let edges = near.flat_map(|(from, to)| [*from, *to]);
            let mut xs: Vec<f64> = edges.filter(|x| x1 < *x && *x < x2).collect();
            xs.push(x2);
            let y_at = |x: f64| {
                if x2 > x1 {
                    y1 + (y2 - y1) * (x - x1) / (x2 - x1)
                } else {
                    y2
                }
            };
            let mut from = (x1, y1);
            for x in xs {
                let to = (x, y_at(x));
                let inside = is_within(f64::midpoint(from.0, x));
                let pieces: &mut Vec<Vec<Point>> = if inside { &mut within } else { &mut outside };
                match pieces.last_mut() {
                    Some(piece) if last == Some(inside) => piece.push(to),
                    _ => pieces.push(vec![from, to]),
                }
                last = Some(inside);
                from = to;
            }
        }
    }
    (within, outside)
}

/// A path along the lines, without points in the middle of a straight one.
fn path(lines: &[Vec<Point>]) -> String {
    let mut d = String::new();
    for line in lines {
        let flat = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let mut previous: Option<Point> = None;
        for (i, &(x, y)) in line.iter().enumerate() {
            let on_the_way = match (previous, line.get(i + 1)) {
                (Some((px, py)), Some(&(nx, ny))) => {
                    (flat(py, y) && flat(y, ny)) || (flat(px, x) && flat(x, nx))
                }
                _ => false,
            };
            if on_the_way {
                continue;
            }
            let _ = match previous {
                None => write!(d, "M{} {}", n(x), n(y)),
                Some((_, py)) if flat(py, y) => write!(d, "H{}", n(x)),
                Some((px, _)) if flat(px, x) => write!(d, "V{}", n(y)),
                Some(_) => write!(d, "L{} {}", n(x), n(y)),
            };
            previous = Some((x, y));
        }
    }
    d
}

/// The staircase through the columns: horizontal per column, vertical at changes, a new line after each
/// gap (undefined values, after the end).
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn stairs(
    columns: &[Column],
    column_width: f64,
    x0: f64,
    y_at: impl Fn(&Column) -> Option<f64>,
) -> Vec<Vec<Point>> {
    let mut lines: Vec<Vec<Point>> = Vec::new();
    let mut open = false;
    for (i, column) in columns.iter().enumerate() {
        let left = x0 + i as f64 * column_width;
        let Some(y) = y_at(column) else {
            open = false;
            continue;
        };
        if !open {
            lines.push(Vec::new());
            open = true;
        }
        let line = lines.last_mut().expect("pushed when opened");
        line.extend([(left, y), (left + column_width, y)]);
    }
    lines
}

/// Straight lines between the samples, each at the start of its tick; the last sample before a
/// gap (undefined values, after the end) holds to the end of its tick.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn slopes(
    columns: &[Column],
    column_width: f64,
    x0: f64,
    y_at: impl Fn(&Column) -> Option<f64>,
) -> Vec<Vec<Point>> {
    // Lines, and the right edge of each one's last column.
    let mut lines: Vec<(Vec<Point>, f64)> = Vec::new();
    let mut open = false;
    for (i, column) in columns.iter().enumerate() {
        let left = x0 + i as f64 * column_width;
        let Some(y) = y_at(column) else {
            open = false;
            continue;
        };
        if !open {
            lines.push((Vec::new(), left));
            open = true;
        }
        let (samples, end) = lines.last_mut().expect("pushed when opened");
        if samples.is_empty() || starts_sample(column) {
            samples.push((left, y));
        }
        *end = left + column_width;
    }
    (lines.into_iter())
        .map(|(mut samples, end)| {
            let last = samples.last().expect("a line has a sample").1;
            samples.push((end, last));
            samples
        })
        .collect()
}

/// The outline of the area between two curves, given as `(top, bottom)` per column; closed at gaps.
/// Its edges run like [`stairs`], or with `linear`, like [`slopes`].
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn band(
    columns: &[Column],
    column_width: f64,
    x0: f64,
    linear: bool,
    at: impl Fn(&Column) -> Option<(f64, f64)>,
) -> String {
    // The corners of each run, and the right edge of its last column.
    let mut runs: Vec<(Vec<Corner>, f64)> = Vec::new();
    let mut open = false;
    for (i, column) in columns.iter().enumerate() {
        let left = x0 + i as f64 * column_width;
        let Some((top, bottom)) = at(column) else {
            open = false;
            continue;
        };
        if !open {
            runs.push((vec![(left, top, bottom)], left));
            open = true;
        }
        let (corners, end) = runs.last_mut().expect("pushed when opened");
        let (_, t, b) = *corners.last().expect("pushed with a corner");
        if linear && starts_sample(column) {
            corners.push((left, top, bottom));
        } else if !linear && (t, b) != (top, bottom) {
            corners.extend([(left, t, b), (left, top, bottom)]);
        }
        *end = left + column_width;
    }
    let mut d = String::new();
    for (mut corners, end) in runs {
        let (_, t, b) = *corners.last().expect("pushed with a corner");
        corners.push((end, t, b));
        corners.dedup();
        if column_width < THIN {
            corners = thinned_band(&corners);
        }
        let there = corners.iter().map(|(x, top, _)| (x, top));
        let back = corners.iter().rev().map(|(x, _, bottom)| (x, bottom));
        for (i, (x, y)) in there.chain(back).enumerate() {
            let _ = write!(d, "{}{} {}", if i == 0 { 'M' } else { 'L' }, n(*x), n(*y));
        }
        d.push('Z');
    }
    d
}

/// Maximal runs of column indices where `pred` holds.
fn runs(columns: &[Column], pred: impl Fn(&Column) -> bool) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, column) in columns.iter().enumerate() {
        if pred(column) {
            match out.last_mut() {
                Some(run) if run.end == i => run.end = i + 1,
                _ => out.push(i..i + 1),
            }
        }
    }
    out
}

/// The time axis below the plots: a line, marks and numbers at round steps, `⋯` at folds, the
/// time unit on the left. Returns the y below it.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel positions"
)]
pub(super) fn time_axis(
    body: &mut String,
    axis: &Axis,
    frame: &Frame,
    y: f64,
    labels: &TimeLabels,
    caption: &str,
) -> f64 {
    let &Frame {
        columns,
        column_width,
        plot_x,
        ..
    } = frame;
    let plot_width = column_width * columns.len() as f64;
    let _ = write!(
        body,
        r#"<line class="axis" x1="{}" y1="{y}" x2="{}" y2="{y}"/>"#,
        n(plot_x),
        n(plot_x + plot_width),
        y = n(y),
    );
    let tick_width = column_width * axis.scale as f64;
    let step = nice_step((MIN_TIME_GAP / tick_width).ceil().max(1.0) as u64);
    let piece_starts: Vec<Tick> = axis
        .pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Ticks(r) => Some(r.start),
            Piece::Gap(_) => None,
        })
        .collect();
    let x_of = |i: usize| plot_x + i as f64 * column_width;
    let right = plot_x + plot_width + MARGIN;
    let ticks: Vec<Label> = (columns.iter().enumerate())
        .filter_map(|(i, column)| match column {
            Column::Tick { tick, first: true } => Some((x_of(i), *tick)),
            _ => None,
        })
        .map(|(x, tick)| Label {
            from: x,
            to: x + (labels.label(tick).chars().count() + 1) as f64 * CHAR,
            tick,
        })
        .filter(|label| label.to - CHAR <= right)
        .collect();
    let round = labels.axis.as_ref().and_then(|axis| axis.labels(&ticks));
    for label in round.unwrap_or_else(|| time_labels(&ticks, &piece_starts, step, labels)) {
        let _ = write!(
            body,
            r#"<line class="axis" x1="{x}" y1="{}" x2="{x}" y2="{}"/>"#,
            n(y),
            n(y + 4.0),
            x = n(label.from),
        );
        let content = labels.label(label.tick);
        text(body, label.from, y + FONT + 4.0, "muted", &content);
    }
    // The line is interrupted where time is folded. Many gaps make it dashed, a single one has a sign.
    let gaps: Vec<f64> = (columns.iter().enumerate())
        .filter(|(_, column)| matches!(column, Column::Gap { index: 0, .. }))
        .map(|(i, _)| x_of(i) + GAP_WIDTH as f64 * column_width / 2.0)
        .collect();
    for (i, middle) in gaps.iter().enumerate() {
        let near = |other: Option<&f64>| other.is_some_and(|x| (x - middle).abs() < MIN_TIME_GAP);
        let is_alone = !near(i.checked_sub(1).and_then(|i| gaps.get(i))) && !near(gaps.get(i + 1));
        let width = GAP_WIDTH as f64 * column_width;
        let width = if is_alone { width.max(CHAR) } else { width };
        let _ = write!(
            body,
            r#"<rect x="{}" y="{}" width="{}" height="2" fill="var(--ws-bg)"/>"#,
            n(middle - width / 2.0),
            n(y - 1.0),
            n(width),
        );
        if is_alone {
            text(body, middle - CHAR / 2.0, y + FONT * 0.35, "muted", "⋯");
        }
    }
    text(body, MARGIN, y + FONT + 4.0, "muted", caption);
    y + FONT + 4.0
}

/// A possible label of the time axis: from its mark to the end of the space after it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Label {
    pub(super) from: f64,
    pub(super) to: f64,
    pub(super) tick: Tick,
}

/// The labels of the time axis: every `step` ticks, and where time goes on after a fold. If there isn't
/// enough room for the latter, round numbers instead, as many as fit well.
pub(super) fn time_labels(
    ticks: &[Label],
    starts: &[Tick],
    step: u64,
    labels: &TimeLabels,
) -> Vec<Label> {
    let is_free = |shown: &[Label], label: &Label, gap: f64| {
        (shown.iter()).all(|other| label.to + gap <= other.from || other.to + gap <= label.from)
    };
    let add = |shown: &mut Vec<Label>, gap: f64, wanted: &dyn Fn(u64) -> bool| {
        for label in ticks.iter().filter(|label| wanted(label.tick.0)) {
            if is_free(shown, label, gap) {
                shown.push(*label);
            }
        }
    };
    let is_start = |tick: u64| starts.contains(&Tick(tick));
    let mut shown = Vec::new();
    add(&mut shown, 0.0, &is_start);
    let all = ticks.iter().filter(|label| is_start(label.tick.0)).count();
    if shown.len() == all {
        add(&mut shown, 0.0, &|tick| {
            labels.distance(Tick(tick)).is_multiple_of(step)
        });
    } else {
        shown.clear();
        // The roundest first, then finer ones where there is a lot of room, but no odd ones.
        let mut round = step.saturating_mul(100);
        while round >= (step / 10).max(1) {
            let gap = if round >= step {
                0.0
            } else {
                MIN_TIME_GAP / 2.0
            };
            add(&mut shown, gap, &|tick| {
                labels.distance(Tick(tick)).is_multiple_of(round)
            });
            // 100, 50, 20, 10, …
            let is_five = round.to_string().starts_with('5');
            round = if is_five { round / 5 * 2 } else { round / 2 };
        }
    }
    // Better an odd one than none.
    if shown.is_empty() {
        shown.extend(ticks.first());
    }
    shown.sort_by(|a, b| a.from.total_cmp(&b.from));
    shown
}

/// How many characters fit between `x` and the right margin of an image `width` wide.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a few hundred characters"
)]
fn chars_between(x: f64, width: f64) -> usize {
    (((width - MARGIN - x) / CHAR) as usize).max(MIN_TEXT / 2)
}

/// Where line `i` of a wrapped text starts: continuation lines are indented.
fn continued(x: f64, i: usize) -> f64 {
    if i == 0 { x } else { x + 2.0 * CHAR }
}

/// A muted text from `x` to the right margin of an image `width` wide, below `y`, with `gap`
/// between lines. Returns the baseline of its last line.
pub(super) fn wrapped(
    body: &mut String,
    x: f64,
    mut y: f64,
    width: f64,
    gap: f64,
    content: &str,
) -> f64 {
    let indent = 2;
    for (i, line) in wrap(content, chars_between(x, width) - indent)
        .iter()
        .enumerate()
    {
        y += FONT + gap;
        text(body, continued(x, i), y, "muted", line);
    }
    y
}

/// `text` in lines of at most `width` chars, broken at spaces, or anywhere in longer words.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest: Vec<char> = text.chars().collect();
    while rest.len() > width {
        let space = rest[..=width].iter().rposition(|c| *c == ' ');
        let (end, next) = match space {
            Some(i) if i > 0 => (i, i + 1),
            _ => (width, width),
        };
        lines.push(rest[..end].iter().collect());
        rest.drain(..next);
    }
    lines.push(rest.into_iter().collect());
    lines
}

/// Escaped content of a text element, cut to `width` chars; the full text is then its tooltip.
fn cut(content: &str, width: usize) -> String {
    let shown = truncate(content, width, '…');
    if shown == content {
        escape(content)
    } else {
        format!("<title>{}</title>{}", escape(content), escape(&shown))
    }
}

pub(super) fn text(body: &mut String, x: f64, y: f64, class: &str, content: &str) {
    text_cut(body, x, y, class, content, usize::MAX);
}

fn text_cut(body: &mut String, x: f64, y: f64, class: &str, content: &str, width: usize) {
    let class = if class.is_empty() {
        String::new()
    } else {
        format!(r#" class="{class}""#)
    };
    let _ = write!(
        body,
        r#"<text{class} x="{}" y="{}">{}</text>"#,
        n(x),
        n(y),
        cut(content, width)
    );
}

/// A coordinate with at most one decimal: `12`, `12.5`.
pub(super) fn n(x: f64) -> String {
    let r = round1(x);
    if r == 0.0 {
        "0".to_owned() // also for -0.0
    } else if r.fract() == 0.0 {
        format!("{r:.0}")
    } else {
        format!("{r:.1}")
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// XML text and attribute escaping. Characters XML doesn't allow become `�`.
pub(super) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {
                out.push(char::REPLACEMENT_CHARACTER);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::super::summary::ELSEWHERE;
    use super::*;
    use crate::Interpolation;
    use crate::diff::diff as compute_diff;
    use crate::recording::arbitrary;
    use crate::{Plot, Recorder, Register, Timebase};

    /// The pump of the terminal tests, with a fault text.
    fn pump(start: u64, fault: Option<u64>, end: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let on = rec.bool("pump.on");
        let level = rec.int::<u16>("pump.level");
        let pressure = rec.real("pump.pressure", 2);
        let state = rec.enumeration("pump.state", ["Idle", "Starting", "Run"]);
        let note = rec.text("pump.note");
        rec.unit(pressure, "bar");
        for t in 0..end {
            rec.tick(t);
            let running = t >= start;
            rec.set(on, running);
            let ramp = if running { (t - start).min(8) } else { 0 };
            rec.set(level, u16::try_from(ramp).unwrap() * 40);
            rec.set(pressure, if running { 1.5 } else { 0.0 });
            let s = match t.checked_sub(start) {
                None => "Idle",
                Some(0..=1) => "Starting",
                Some(_) => "Run",
            };
            rec.set(state, s);
            if Some(t) == fault {
                rec.set(note, "dry run detected by the level sensor");
            }
        }
        rec.finish()
    }

    /// All text elements: x, text-anchor, and what is shown.
    fn texts(svg: &str) -> Vec<(f64, bool, String)> {
        svg.split("<text")
            .skip(1)
            .map(|t| {
                let (attributes, rest) = t.split_once('>').unwrap();
                let content = rest.split_once("</text>").unwrap().0;
                let shown = content.rsplit("</title>").next().unwrap();
                let x = attributes.split_once(" x=\"").unwrap().1;
                let x = x.split_once('"').unwrap().0.parse().unwrap();
                let shown = shown.replace("&quot;", "\"");
                (x, attributes.contains("text-anchor"), shown)
            })
            .collect()
    }

    fn image_width(svg: &str) -> f64 {
        let rest = svg.split_once(" width=\"").unwrap().1;
        rest.split_once('"').unwrap().0.parse().unwrap()
    }

    #[test]
    fn long_texts_stay_inside_the_image() {
        let mut rec = Recorder::new(Timebase::ticks());
        let words = "a pump that starts and stops ".repeat(12);
        let path = "plant.section_one.pump_station.main_pump.discharge_pressure";
        let p = rec.bool(path);
        let note = rec.text("note");
        rec.set(p, true);
        rec.set(note, &words);
        rec.log(&"x".repeat(500));
        let w = rec.finish();
        let svg = recording(&w, &View::default().title(words.trim()));
        assert_well_formed(&svg);
        #[allow(clippy::cast_precision_loss, reason = "short texts")]
        for (x, anchored, shown) in texts(&svg) {
            let end = x + shown.chars().count() as f64 * CHAR;
            assert!(anchored || end <= image_width(&svg), "{shown:?} at {x}");
        }
        assert!(
            svg.contains(&format!(
                "<title>{path}</title>plant.section_one.pump_station.…<"
            )),
            "{svg}"
        );
        // Without any tick there is no plot, but still room for text.
        let empty = Recorder::new(Timebase::ticks()).finish();
        let view = View::default().title("nothing but a title");
        assert!(image_width(&recording(&empty, &view)) > 200.0);
    }

    #[test]
    fn wrapping() {
        assert_eq!(wrap("one two three", 20), ["one two three"]);
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("one two three", 6), ["one", "two", "three"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrap("", 3), [""]);
    }

    #[test]
    fn characters_not_allowed_in_xml_are_replaced() {
        assert_eq!(
            escape("a\u{fffe}b\u{ffff}c\u{1}"),
            "a\u{fffd}b\u{fffd}c\u{fffd}"
        );
    }

    /// The legend of abbreviations makes a narrow image wider.
    #[test]
    fn long_abbreviated_names_stay_inside_the_image() {
        let name = "a_long_group.".repeat(12) + "signal";
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool(&name);
        rec.set(on, true);
        // No ticks, so there is no plot that would make it wide.
        let view = View::of(Plot::all()).abbreviate(&name, "on");
        let empty = Recorder::new(Timebase::ticks()).finish();
        let w = rec.finish();
        let d = compute_diff(&empty, &w);
        for svg in [recording(&w, &view), diff(&empty, &w, &d, &view)] {
            let (_, rest) = svg.split_once(" width=\"").unwrap();
            let width: f64 = rest.split_once('"').unwrap().0.parse().unwrap();
            let all = texts(&svg);
            assert!(all.iter().any(|(_, _, text)| *text == name));
            assert!(all.iter().any(|(_, _, text)| text == "on"));
            for (x, end_anchored, text) in all {
                #[allow(clippy::cast_precision_loss, reason = "short texts")]
                let right = x + text.chars().count() as f64 * CHAR;
                assert!(end_anchored || right <= width, "{text}: {right} of {width}");
            }
        }
    }

    /// Crude well-formedness: every opened element is closed, quotes balance.
    fn assert_well_formed(svg: &str) {
        assert!(
            svg.starts_with("<svg ") && svg.ends_with("</svg>\n"),
            "{svg}"
        );
        let opened = svg.matches("<text").count();
        assert_eq!(opened, svg.matches("</text>").count());
        assert_eq!(svg.matches('"').count() % 2, 0);
        assert!(!svg.contains("NaN") && !svg.contains("inf"), "{svg}");
    }

    #[test]
    fn recording_svg() {
        let svg = recording(&pump(3, Some(6), 16), &View::default());
        assert_well_formed(&svg);
        insta::assert_snapshot!(svg);
    }

    #[test]
    fn diff_svg() {
        let (old, new) = (pump(3, None, 16), pump(5, Some(8), 18));
        let svg = diff(&old, &new, &compute_diff(&old, &new), &View::default());
        assert_well_formed(&svg);
        assert!(svg.contains(r#"class="differs""#));
        insta::assert_snapshot!(svg);
    }

    /// A pressure per tick, with a tolerance of 0.2.
    fn pressure(interpolation: Interpolation, new: &[f64], prec: u8) -> String {
        let record = |values: &[f64], prec: u8| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
            let p = rec.real("pressure", prec);
            rec.unit(p, "bar");
            rec.tolerance(p, 0.2);
            for (t, v) in (0..).zip(values) {
                rec.tick(t);
                rec.set(p, *v);
            }
            rec.finish()
        };
        let (old, new) = (record(&[1.0, 1.0, 2.0], 1), record(new, prec));
        let view = View::of(Plot::all().interpolation("pressure", interpolation));
        let svg = diff(&old, &new, &compute_diff(&old, &new), &view);
        assert_well_formed(&svg);
        svg
    }

    /// Only what can't be seen has a line below.
    #[test]
    fn visible_differences_have_no_line() {
        let record = |end: u64, value: &dyn Fn(u64) -> (f64, bool)| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
            let (temp, on) = (rec.real("temp", 1), rec.bool("on"));
            for t in 0..end {
                rec.tick(t);
                rec.set(temp, value(t).0);
                rec.set(on, value(t).1);
            }
            rec.finish()
        };
        let lines = |old: &Recording, new: &Recording| -> Vec<String> {
            let svg = diff(old, new, &compute_diff(old, new), &View::default());
            let texts = svg.split("</text>").filter_map(|t| t.rsplit_once('>'));
            let is_line = |t: &str| {
                ["temp: ", "on: ", "end: ", "showing "]
                    .iter()
                    .any(|s| t.starts_with(s))
            };
            texts
                .map(|(_, t)| t.to_owned())
                .filter(|t| is_line(t))
                .collect()
        };
        #[allow(clippy::cast_precision_loss, reason = "small")]
        let ramp = |t: u64| t as f64;
        let old = record(100, &|t| (ramp(t), true));
        // One tick of 100 is 9.6 pixels wide; the axis has 0.96 pixels per degree.
        assert_eq!(lines(&old, &record(100, &|t| (ramp(t), t != 50))), [""; 0]);
        let by = |d: f64| record(100, &|t| (ramp(t) + if t == 50 { d } else { 0.0 }, true));
        assert_eq!(lines(&old, &by(9.0)), [""; 0]);
        // Too small, but there is a close-up.
        assert_eq!(lines(&old, &by(1.0)), [""; 0]);
        // It shows only one of several.
        let two = record(100, &|t| {
            let by = [(20, 30.0), (60, 0.1)].iter().find(|(at, _)| *at == t);
            (ramp(t) + by.map_or(0.0, |(_, by)| *by), true)
        });
        let line = "temp: differs 200–210 ms, 600–610 ms (by at most 30.0)";
        assert_eq!(lines(&old, &two), [line]);
        // Next to a large step, it can't be seen in a close-up either.
        let step = |by: f64| {
            record(100, &|t| {
                let high = if t % 2 == 0 { 0.0 } else { 900.0 };
                (high + if t == 50 { by } else { 0.0 }, true)
            })
        };
        let line = "temp: differs 500–510 ms (by at most 0.1)";
        assert_eq!(lines(&step(0.0), &step(0.1)), [line]);
        // Too short to be seen, as every tick has something to show.
        let long = |odd: u64| record(600, &|t| (if t % 2 == 0 { 0.0 } else { 9.0 }, t != odd));
        assert_eq!(lines(&long(999), &long(300)), [""; 0]);
        // All of it is drawn.
        let pulses = |count: u64, odd: &[u64]| {
            record(count, &|t| (0.0, t.is_multiple_of(2) != odd.contains(&t)))
        };
        let line = "on: differs 9–9.01 s, 25–25.01 s";
        assert_eq!(
            lines(&pulses(3000, &[]), &pulses(3000, &[900, 2500])),
            [line]
        );
        // Unless it is very long.
        let odd = [900, 22_000];
        let part = lines(&pulses(23_000, &[]), &pulses(23_000, &odd));
        assert_eq!(
            part,
            [
                "showing 8.96–208.96 s of 0–230 s",
                "on: differs 9–9.01 s, 220–220.01 s"
            ]
        );
        // The plot doesn't say that the end is meant.
        let shorter = record(90, &|t| (ramp(t), true));
        assert_eq!(lines(&old, &shorter), ["end: 1000 ms → 900 ms"]);
    }

    #[test]
    fn widths_have_steps() {
        for (width, fixed) in [
            (960.0, 768.0),
            (9.6, 8.0),
            (8.0, 8.0),
            (6.1, 6.0),
            (5.9, 4.0),
            (1.0, 1.0),
            (0.32, 0.25),
            (0.4, 0.375),
        ] {
            assert!((fixed_width(width) - fixed).abs() < 1e-9, "{width}");
        }
    }

    /// Tests often have a round number of ticks. A few more don't change the scale.
    #[test]
    fn round_lengths_have_some_room() {
        for ticks in [
            50, 60, 80, 100, 120, 150, 160, 200, 240, 300, 400, 500, 600, 1000, 2000,
        ] {
            let width = |ticks: f64| fixed_width(PLOT_WIDTH / ticks);
            let ticks = f64::from(ticks);
            assert!((width(ticks) - width(ticks * 1.05)).abs() < 1e-9, "{ticks}");
        }
    }

    /// Laid over each other, two images only differ where the recordings do.
    #[test]
    fn what_did_not_change_stays_in_place() {
        let record = |ticks: u32, peak: f64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
            let (p, on) = (rec.real("p", 2), rec.bool("on"));
            for t in 0..ticks {
                rec.tick(t.into());
                rec.set(
                    p,
                    if t == 20 {
                        peak
                    } else {
                        f64::from(t % 10) / 10.0
                    },
                );
                rec.set(on, t > 30);
            }
            recording(&rec.finish(), &View::default())
        };
        let elements = |svg: &str| -> Vec<String> {
            let (_, body) = svg.split_once("</style>").unwrap();
            let all = body.split_inclusive('>').map(str::to_owned);
            all.filter(|e| !e.contains("class=\"mark\"")).collect()
        };
        let (image, higher) = (record(100, 1.21), record(100, 1.44));
        let (a, b) = (elements(&image), elements(&higher));
        assert_eq!(a.len(), b.len());
        let differ = a.iter().zip(&b).filter(|(a, b)| a != b).map(|(a, _)| a);
        let differ: Vec<&String> = differ.filter(|a| !a.contains("</text>")).collect();
        assert_eq!(differ.len(), 1, "the curve: {differ:?}");
        // Longer: the texts and marks on the left are where they were.
        let longer = elements(&record(110, 1.21));
        let labels = a
            .windows(2)
            .filter(|e| e[0].starts_with("<text") && !e[1].starts_with("data "));
        for label in labels {
            assert!(longer.windows(2).any(|e| e == label), "{label:?}");
        }
        assert!(image_width(&record(110, 1.21)) > image_width(&image));
    }

    /// Only images of one recording have a mark, which says which one it is.
    #[test]
    fn images_have_a_mark() {
        let (old, new) = (pump(3, None, 16), pump(5, None, 16));
        let image = recording(&old, &View::default());
        assert_eq!(mark_of(&image), Some(&*mark(&old)));
        assert_ne!(mark(&old), mark(&new));
        let d = compute_diff(&old, &new);
        assert_eq!(mark_of(&diff(&old, &new, &d, &View::default())), None);
        assert_eq!(mark_of("<svg></svg>\n"), None);
        assert_eq!(mark_of("<svg><text>data</text></svg>\n"), None);
        // Another view shows the same data.
        let view = View::of(Plot::of(["pump.on"])).title("On");
        assert_eq!(mark_of(&recording(&old, &view)), Some(&*mark(&old)));
        // Below all other texts, in the image.
        let place = |text: &str| -> f64 {
            text.split_once(" y=\"")
                .unwrap()
                .1
                .split_once('"')
                .unwrap()
                .0
                .parse()
                .unwrap()
        };
        let texts: Vec<f64> = image.split("<text").skip(1).map(place).collect();
        let (last, others) = texts.split_last().unwrap();
        let (_, height) = image.split_once(" height=\"").unwrap();
        let height: f64 = height.split_once('"').unwrap().0.parse().unwrap();
        assert!(
            others.iter().all(|y| y + FONT <= *last) && *last < height,
            "{texts:?}"
        );
    }

    /// Each line of the title moves all else down.
    #[test]
    fn titles_have_room() {
        let w = pump(3, None, 16);
        let grid = |title: &str| {
            let svg = recording(&w, &View::default().title(title));
            let (_, rest) = svg.split_once(" y1=\"").unwrap();
            rest.split_once('"').unwrap().0.parse::<f64>().unwrap()
        };
        let line = FONT + PAD;
        assert!((grid(&"word ".repeat(60)) - grid("A") - line).abs() < 0.1);
        let svg = recording(&w, &View::default().title("Pump"));
        assert!(
            svg.contains(&format!("y=\"{}\">Pump<", n(MARGIN + FONT))),
            "{svg}"
        );
    }

    /// Only images that need them have the styles of numbers and letters.
    #[test]
    fn numbers_have_their_styles() {
        let record = |fault: bool, log: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let on = rec.bool("on");
            for t in 0..2000_u64 {
                rec.tick(t);
                rec.set(on, t.is_multiple_of(2) != (fault && t == 900));
            }
            if log {
                rec.log("x");
            }
            rec.finish()
        };
        let styled = |old: &Recording, new: &Recording| {
            let svg = diff(old, new, &compute_diff(old, new), &View::default());
            (
                svg.contains(".wavesnap .number{"),
                svg.contains("class=\"number"),
            )
        };
        let plain = record(false, false);
        assert_eq!(
            styled(&plain, &record(true, false)),
            (true, true),
            "a letter"
        );
        assert_eq!(
            styled(&record(false, true), &record(false, true)),
            (true, true)
        );
        assert_eq!(styled(&plain, &plain), (false, false));
    }

    /// What shares half a pixel keeps its ends and its extremes, in their order.
    #[test]
    fn long_curves_have_few_points() {
        let line = vec![
            (0.0, 5.0),
            (0.1, 9.0),
            (0.2, 6.0),
            (0.3, 1.0),
            (0.4, 4.0),
            (0.6, 4.0),
            (0.7, 4.0),
        ];
        let thin = thinned(vec![line, vec![(3.0, 1.0)]]);
        assert_eq!(
            thin,
            [
                vec![
                    (0.0, 5.0),
                    (0.1, 9.0),
                    (0.3, 1.0),
                    (0.4, 4.0),
                    (0.6, 4.0),
                    (0.7, 4.0)
                ],
                vec![(3.0, 1.0)]
            ]
        );
        let band = [
            (0.0, 5.0, 8.0),
            (0.2, 4.0, 7.0),
            (0.3, 6.0, 9.0),
            (0.7, 1.0, 2.0),
        ];
        assert_eq!(thinned_band(&band), [(0.0, 4.0, 9.0), (0.7, 1.0, 2.0)]);
        assert_eq!(thinned_band(&band[..2]), [(0.0, 4.0, 8.0), (0.2, 4.0, 7.0)]);
        // Closer than half a pixel.
        let pieces = [(0.0, 0.2), (0.6, 0.9), (1.5, 1.6)].map(|(a, b)| vec![(a, 1.0), (b, 1.0)]);
        let joined = thinned(pieces.to_vec());
        assert_eq!(joined.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2]);
        let noise = |ticks: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let p = rec.int::<u64>("p");
            for t in 0..ticks {
                rec.tick(t);
                rec.set(p, t * 7919 % 1009);
            }
            recording(&rec.finish(), &View::default())
        };
        let (short, long) = (noise(2_000).len(), noise(20_000).len());
        assert!(long < 3 * short, "{short} {long}");
    }

    /// Labels of the time axis at `(x, tick)`, each 30 pixels wide.
    fn labelled(ticks: &[(f64, u64)], starts: &[u64], step: u64) -> Vec<u64> {
        let label = |&(from, tick): &(f64, u64)| Label {
            from,
            to: from + 30.0,
            tick: Tick(tick),
        };
        let ticks: Vec<Label> = ticks.iter().map(label).collect();
        let starts: Vec<Tick> = starts.iter().map(|t| Tick(*t)).collect();
        let labels = TimeLabels::new(Timebase::ticks(), Tick(0));
        (time_labels(&ticks, &starts, step, &labels).into_iter())
            .map(|label| label.tick.0)
            .collect()
    }

    #[test]
    fn times_after_a_few_folds_are_exact() {
        // 10 pixels per tick, with a fold after tick 3.
        let ticks = [0, 1, 2, 3, 97, 98, 99, 100, 101, 102, 103]
            .into_iter()
            .zip(0..);
        let ticks: Vec<(f64, u64)> = ticks.map(|(tick, i)| (f64::from(i) * 10.0, tick)).collect();
        assert_eq!(labelled(&ticks, &[0, 97], 5), [0, 97, 100]);
        assert_eq!(labelled(&ticks[..4], &[0], 1), [0, 3], "touching is fine");
    }

    #[test]
    fn times_after_many_folds_are_round() {
        // A fold every 20 pixels.
        let starts = [3, 88, 100, 113, 131, 150, 164, 200, 220, 235, 1000];
        let ticks: Vec<(f64, u64)> = (starts.iter().zip(0..))
            .map(|(tick, i)| (f64::from(i) * 20.0, *tick))
            .collect();
        // 1000, 200 and 100, then 150 between them. 220 is too close, and 3 is not round.
        assert_eq!(labelled(&ticks, &starts, 50), [100, 150, 200, 1000]);
        assert_eq!(labelled(&ticks[..2], &starts, 50), [3]);
    }

    /// Where time is folded, the axis has a sign, or dashes if there are many.
    #[test]
    fn folds_interrupt_the_axis() {
        let signs = |distance: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let on = rec.bool("on");
            for t in (0..3000).step_by(usize::try_from(distance).unwrap()) {
                rec.tick(t);
                rec.set(on, (t / distance).is_multiple_of(2));
            }
            rec.tick(2999);
            let svg = recording(&rec.finish(), &View::default());
            let breaks = svg.matches("height=\"2\" fill=\"var(--ws-bg)\"").count();
            (breaks, svg.matches(">⋯<").count())
        };
        assert_eq!(signs(1000), (3, 3));
        assert_eq!(signs(40), (75, 0));
    }

    /// The last label of the time axis stays in the image.
    #[test]
    fn labels_of_the_time_axis_fit() {
        // Slower and slower, so that numbers follow gaps, up to the edge.
        for first in 0..40 {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
            let n = rec.int::<u64>("n");
            let (mut t, mut step) = (first, 1);
            while t < 3000 {
                rec.tick(t);
                rec.set(n, t);
                t += step;
                step += u64::from(t % 5 == 0);
            }
            let svg = recording(&rec.finish(), &View::default());
            let width = image_width(&svg);
            for label in svg.split("<text class=\"muted\" x=\"").skip(1) {
                let (x, rest) = label.split_once('"').unwrap();
                let content = rest.split_once('>').unwrap().1.split_once('<').unwrap().0;
                #[allow(clippy::cast_precision_loss, reason = "short")]
                let right = x.parse::<f64>().unwrap() + content.chars().count() as f64 * CHAR;
                assert!(
                    rest.contains("text-anchor") || right <= width,
                    "{content}: {right} > {width}"
                );
            }
        }
    }

    /// The test fails because of them, but there is nothing to see closer.
    #[test]
    fn signals_of_only_one_recording_have_a_background() {
        let record = |name: &str| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (n, on) = (rec.int::<u8>(name), rec.bool("on"));
            rec.set(n, 1);
            rec.set(on, true);
            rec.tick(9);
            rec.set(n, 2);
            rec.finish()
        };
        let (old, new) = (record("a"), record("b"));
        let svg = diff(&old, &new, &compute_diff(&old, &new), &View::default());
        let areas = |class: &str| svg.matches(&format!("<rect class=\"{class}\"")).count();
        assert_eq!(areas("differs"), 1 + 1, "one in the legend");
        assert_eq!(areas("differs gone"), 1);
        assert!(!svg.contains(">A<"), "no close-up");
    }

    /// The background is as wide as the lines are apart: from the last sample that is the same to the next.
    #[test]
    fn straight_lines_are_shaded_from_where_they_part() {
        let ends = |interpolation| {
            let record = |values: [u8; 7]| {
                let mut rec = Recorder::new(Timebase::ticks());
                let n = rec.int::<u8>("n");
                for (t, v) in (0..).zip(values) {
                    rec.tick(t);
                    rec.set(n, v);
                }
                rec.finish()
            };
            let (old, new) = (record([0, 1, 2, 3, 4, 5, 6]), record([0, 1, 5, 3, 9, 9, 6]));
            let view = View::of(Plot::all().interpolation("n", interpolation));
            let svg = diff(&old, &new, &compute_diff(&old, &new), &view);
            let (_, grid) = svg.split_once("class=\"grid\" x1=\"").unwrap();
            let left: f64 = grid.split_once('"').unwrap().0.parse().unwrap();
            let right = grid.split_once("x2=\"").unwrap().1;
            let right: f64 = right.split_once('"').unwrap().0.parse().unwrap();
            let number = |rect: &str, name: &str| -> f64 {
                let (_, rest) = rect.split_once(&format!(" {name}=\"")).unwrap();
                rest.split_once('"').unwrap().0.parse().unwrap()
            };
            let ticks = |x: f64| (x / (right - left) * 70.0).round() / 10.0;
            // The first one is in the legend.
            (svg.split("class=\"differs\"").skip(2))
                .map(|rect| {
                    let x = number(rect, "x") - left;
                    (ticks(x), ticks(x + number(rect, "width")))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(ends(Interpolation::Step), [(2.0, 3.0), (4.0, 6.0)]);
        assert_eq!(ends(Interpolation::Linear), [(1.0, 3.0), (3.0, 6.0)]);
    }

    /// The background says where the test fails, with and without a band.
    #[test]
    fn plots_are_shaded_where_the_test_fails() {
        let shaded = |svg: &str| {
            let (legend, plot) = svg.split_once("class=\"grid\"").unwrap();
            let count = |s: &str| s.matches("class=\"differs\"").count();
            // One in the legend exactly if there is one in a plot; the background is drawn first.
            assert_eq!(count(plot), 0);
            assert_eq!(legend.contains(">fails<"), count(legend) > 0);
            count(legend)
        };
        assert_eq!(
            shaded(&pressure(Interpolation::Step, &[1.0, 0.5, 2.5], 1)),
            2
        );
        assert_eq!(
            shaded(&pressure(Interpolation::Step, &[1.0, 1.1, 1.9], 1)),
            0
        );
        let record = |last: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let p = rec.real("p", 1);
            rec.set(p, 36.0);
            rec.tick(5);
            rec.set(p, last);
            rec.finish()
        };
        let (old, new) = (record(36.1), record(36.2));
        let svg = diff(&old, &new, &compute_diff(&old, &new), &View::default());
        assert_eq!(shaded(&svg), 2);
    }

    /// A plot shows every deviation, and in what sections which tolerance applies.
    #[test]
    fn deviations_within_the_tolerance_are_drawn() {
        let record = |values: &[f64], on: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (p, lamp) = (rec.real("p", 1), rec.bool("lamp"));
            rec.set(lamp, on);
            for (t, v) in (0..).zip(values) {
                rec.tick(t);
                rec.tolerance(p, if t == 1 { 0.5 } else { 0.0 });
                rec.set(p, *v);
            }
            rec.finish()
        };
        let old = record(&[1.0, 2.0, 3.0], false);
        let draw = |new: &Recording, view: &View| diff(&old, new, &compute_diff(&old, new), view);
        let classes = |new: &Recording| -> Vec<String> {
            let curves = curves(&old, new, &View::default());
            curves.into_iter().map(|(class, _)| class).collect()
        };
        // Only the lamp fails, but the pressure isn't the same either.
        let new = record(&[1.0, 2.4, 3.0], true);
        let svg = draw(&new, &View::default());
        // The picture shows it, so there is no line.
        assert!(!svg.contains("differs within"));
        assert_eq!(
            classes(&new),
            [
                "tolerance",
                "gone-line",
                "new",
                "fresh-line",
                "gone-line",
                "fresh-line"
            ]
        );
        // Not if it is the same, or not in the view.
        assert_eq!(
            classes(&record(&[1.0, 2.0, 3.0], true)),
            ["gone-line", "fresh-line"]
        );
        let svg = draw(&new, &View::of(Plot::of(["lamp"])));
        assert!(
            !svg.contains("the tolerance") && !svg.contains("<path class=\"tolerance"),
            "{svg}"
        );
        // The background is gray where the test fails: one area, and one in the legend.
        let svg = draw(&record(&[1.0, 2.6, 3.1], false), &View::default());
        assert_eq!(svg.matches("class=\"differs\"").count(), 2);
        assert!(!svg.contains("p: differs"), "{svg}");
    }

    /// The corners of the tolerance band, in ticks and bar.
    fn band_of(svg: &str, low: f64, high: f64) -> Option<Vec<(f64, f64)>> {
        let d = svg.split_once(r#"class="tolerance" d="M"#)?.1;
        let d = d.split_once("Z\"").unwrap().0;
        let grid = svg.split_once(r#"class="grid" x1=""#).unwrap().1;
        let x0: f64 = grid.split_once('"').unwrap().0.parse().unwrap();
        let x2 = grid.split_once("x2=\"").unwrap().1;
        let x2: f64 = x2.split_once('"').unwrap().0.parse().unwrap();
        // The ends of the axis are labelled first: the lowest value, then the highest.
        let ys: Vec<f64> = (svg.split(r#"class="grid""#).skip(1).take(2))
            .map(|g| g.split_once("y1=\"").unwrap().1)
            .map(|g| g.split_once('"').unwrap().0.parse().unwrap())
            .collect();
        let corner = |c: &str| {
            let (x, y) = c.split_once(' ').unwrap();
            let (x, y): (f64, f64) = (x.parse().unwrap(), y.parse().unwrap());
            let bar = low + (y - ys[0]) / (ys[1] - ys[0]) * (high - low);
            let ticks = (x - x0) / (x2 - x0) * 3.0;
            (
                (ticks * 100.0).round() / 100.0,
                (bar * 100.0).round() / 100.0,
            )
        };
        Some(d.split('L').map(corner).collect())
    }

    #[test]
    fn the_tolerance_is_a_band_around_the_accepted_curve() {
        let step = Interpolation::Step;
        let svg = pressure(step, &[1.0, 0.5, 2.5], 1);
        assert_eq!(
            band_of(&svg, 0.5, 2.5).unwrap(),
            [(0.0, 1.2), (2.0, 1.2), (2.0, 2.2), (3.0, 2.2)]
                .into_iter()
                .chain([(3.0, 1.8), (2.0, 1.8), (2.0, 0.8), (0.0, 0.8)])
                .collect::<Vec<_>>()
        );
        assert!(svg.contains(">accepted ± tolerance</text>"));
        // Another precision of the new recording doesn't matter.
        let finer = pressure(step, &[1.0, 0.5, 2.5], 3);
        assert_eq!(band_of(&finer, 0.5, 2.5), band_of(&svg, 0.5, 2.5));
        let svg = pressure(Interpolation::Linear, &[1.0, 0.5, 2.5], 1);
        assert_eq!(
            band_of(&svg, 0.5, 2.5).unwrap(),
            [(0.0, 1.2), (1.0, 1.2), (2.0, 2.2), (3.0, 2.2)]
                .into_iter()
                .chain([(3.0, 1.8), (2.0, 1.8), (1.0, 0.8), (0.0, 0.8)])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn ints_have_a_band_as_well() {
        let record = |values: [u16; 3]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let raw = rec.int::<u16>("raw");
            rec.tolerance(raw, 50);
            for (t, v) in (0..).zip(values) {
                rec.tick(t);
                rec.set(raw, v);
            }
            rec.finish()
        };
        let (old, new) = (record([200; 3]), record([240, 0, 400]));
        let svg = diff(&old, &new, &compute_diff(&old, &new), &View::default());
        assert_eq!(
            band_of(&svg, 0.0, 400.0).unwrap(),
            [(0.0, 250.0), (3.0, 250.0), (3.0, 150.0), (0.0, 150.0)]
        );
    }

    #[test]
    fn the_axis_has_room_for_the_band() {
        // The values go from 1.0 to 2.1, the band from 0.8 to 2.2, the axis to the next round values.
        for (prec, zeros) in [(1, ""), (3, "00")] {
            let svg = pressure(Interpolation::Step, &[1.0, 1.0, 2.1], prec);
            let band = band_of(&svg, 0.5, 2.5).unwrap();
            let ends = [f64::min, f64::max].map(|f| band.iter().map(|c| c.1).reduce(f).unwrap());
            assert_eq!(ends, [0.8, 2.2]);
            for label in ["0.5", "2.5"].map(|label| format!(">{label}{zeros}<")) {
                assert!(svg.contains(&label), "{label}: {svg}");
            }
        }
        // An unsigned int has no values below 0.
        let record = |value: u8| {
            let mut rec = Recorder::new(Timebase::ticks());
            let n = rec.int::<u8>("n");
            rec.tolerance(n, 5);
            rec.set(n, value);
            rec.finish()
        };
        let (old, new) = (record(3), record(9));
        let svg = diff(&old, &new, &compute_diff(&old, &new), &View::default());
        assert!(svg.contains(">0<") && svg.contains(">10<") && !svg.contains(">-2<"));
    }

    #[test]
    fn no_band_without_a_tolerance() {
        let svg = {
            let (old, new) = (pump(3, None, 16), pump(5, None, 16));
            diff(&old, &new, &compute_diff(&old, &new), &View::default())
        };
        let has_band = |svg: &str| {
            let key = svg.contains("± tolerance<");
            assert_eq!(key, svg.contains("<path class=\"tolerance\""));
            key
        };
        assert!(!has_band(&svg));
        assert!(has_band(&pressure(Interpolation::Step, &[1.0, 0.5], 1)));

        // An int and a real are never equal, so a tolerance doesn't matter.
        let mut rec = Recorder::new(Timebase::ticks());
        let p = rec.int::<u8>("p");
        rec.set(p, 1);
        let old = rec.finish();
        let mut rec = Recorder::new(Timebase::ticks());
        let p = rec.real("p", 1);
        rec.tolerance(p, 0.2);
        rec.set(p, 2.0);
        let new = rec.finish();
        let d = compute_diff(&old, &new);
        assert!(!has_band(&diff(&old, &new, &d, &View::default())));

        // Only the unit differs, and the value never changes: there is nothing to compare.
        let constant = |unit| {
            let mut rec = Recorder::new(Timebase::ticks());
            let p = rec.real("p", 1);
            rec.unit(p, unit);
            rec.tolerance(p, 0.2);
            rec.set(p, 1.0);
            rec.finish()
        };
        let (old, new) = (constant("bar"), constant("kPa"));
        let d = compute_diff(&old, &new);
        assert!(!has_band(&diff(&old, &new, &d, &View::default())));
    }

    #[test]
    fn plot_heights() {
        let record = |level: i32, tolerance: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (on, constant) = (rec.bool("on"), rec.int::<i32>("constant"));
            let (n, limit) = (rec.int::<i32>("level"), rec.int::<i32>("limit"));
            let p = rec.real("p", 1);
            rec.tolerance(p, tolerance);
            rec.set(on, true);
            rec.set(constant, 1);
            rec.set(limit, 3);
            rec.set(n, 0);
            rec.set(p, 0.0);
            rec.tick(1);
            rec.set(n, level);
            rec.set(p, f64::from(level));
            rec.finish()
        };
        let heights = |picture: &Picture| -> Vec<(String, f64)> {
            let track = |t: &Track| (t.path.clone(), plot_height(&plots(t)[0]));
            picture.tracks.iter().map(track).collect()
        };
        let named = |heights: &[(&str, f64)]| -> Vec<(String, f64)> {
            heights.iter().map(|(p, h)| ((*p).to_owned(), *h)).collect()
        };
        let w = record(5, 0.0);
        assert_eq!(
            heights(&Picture::of_recording(&w, &View::default())),
            named(&[
                ("on", 24.0),
                ("constant", 24.0),
                ("level", 96.0),
                ("limit", 24.0),
                ("p", 96.0)
            ])
        );
        let view = View::of(Plot::of(["level", "limit"]).reference("level", "limit"));
        assert_eq!(
            heights(&Picture::of_recording(&w, &view)),
            named(&[("level", 192.0)])
        );
        for (tolerance, height) in [(0.0, 96.0), (0.5, 192.0)] {
            let new = record(7, tolerance);
            let d = compute_diff(&w, &new);
            assert_eq!(
                heights(&Picture::of_diff(&w, &new, &d, &View::default(), false)),
                named(&[("level", 96.0), ("p", height)])
            );
        }
    }

    #[test]
    fn staircase_path() {
        let columns: Vec<Column> = (0..4)
            .map(|t| Column::Tick {
                tick: Tick(t),
                first: true,
            })
            .collect();
        let ys = [Some(10.0), Some(10.0), None, Some(2.0)];
        let y_at = |c: &Column| ys[usize::try_from(start_of(c).0).unwrap()];
        let lines = stairs(&columns, 5.0, 100.0, y_at);
        assert_eq!(path(&lines), "M100 10H110M115 2H120");
        let ys = [Some(10.0), Some(10.0), Some(4.0), Some(2.0)];
        let y_at = |c: &Column| ys[usize::try_from(start_of(c).0).unwrap()];
        assert_eq!(
            path(&stairs(&columns, 5.0, 100.0, y_at)),
            "M100 10H110V4H115V2H120"
        );
        assert_eq!(
            path(&slopes(&columns, 5.0, 100.0, y_at)),
            "M100 10H105L110 4L115 2H120"
        );
    }

    /// The vertical lines at the edges belong to what differs: they lead there.
    #[test]
    fn curves_are_split_where_they_differ() {
        let curve = [vec![
            (0.0, 9.0),
            (10.0, 9.0),
            (10.0, 1.0),
            (30.0, 1.0),
            (30.0, 9.0),
            (40.0, 9.0),
        ]];
        let halves = |areas: &[(f64, f64)]| {
            let (within, outside) = split(&curve, areas);
            (path(&within), path(&outside))
        };
        let both = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(halves(&[]), both("", "M0 9H10V1H30V9H40"));
        assert_eq!(
            halves(&[(10.0, 30.0)]),
            both("M10 9V1H30V9", "M0 9H10M30 9H40")
        );
        assert_eq!(
            halves(&[(0.0, 5.0), (20.0, 40.0)]),
            both("M0 9H5M20 1H30V9H40", "M5 9H10V1H20")
        );
        let slope = [vec![(0.0, 0.0), (10.0, 20.0)]];
        let (within, outside) = split(&slope, &[(5.0, 10.0)]);
        assert_eq!(
            (path(&within), path(&outside)),
            both("M5 10L10 20", "M0 0L5 10")
        );
    }

    /// What the curves of a diff are drawn as: class and path.
    fn curves(old: &Recording, new: &Recording, view: &View) -> Vec<(String, String)> {
        let svg = diff(old, new, &compute_diff(old, new), view);
        let (_, plots) = svg.split_once("class=\"grid\"").unwrap();
        (plots.split("<path class=\"").skip(1))
            .map(|p| {
                let (class, rest) = p.split_once("\" d=\"").unwrap();
                (class.to_owned(), rest.split_once('"').unwrap().0.to_owned())
            })
            .collect()
    }

    #[test]
    fn red_is_gone_green_is_new() {
        let record = |values: &[u8], tolerance: u8| {
            let mut rec = Recorder::new(Timebase::ticks());
            let level = rec.int::<u8>("level");
            rec.tolerance(level, tolerance);
            for (t, v) in (0..).zip(values) {
                rec.tick(t);
                rec.set(level, *v);
            }
            rec.finish()
        };
        let view = View::default();
        let classes = |old: &Recording, new: &Recording| -> Vec<String> {
            curves(old, new, &view)
                .into_iter()
                .map(|(class, _)| class)
                .collect()
        };
        let old = record(&[0, 0, 5, 5, 9], 0);
        // Both in one blue line, apart where they differ.
        let drawn = curves(&old, &record(&[0, 0, 5, 7, 9], 0), &view);
        let classes_of: Vec<&str> = drawn.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(classes_of, ["gone-line", "new", "fresh-line"]);
        assert_eq!(drawn[1].1.matches('M').count(), 2, "{drawn:?}");
        // One of them goes on: there are two pieces of it.
        let longer = [0, 0, 5, 7, 9, 9];
        let pieces = |old: &Recording, new: &Recording| -> Vec<(String, usize)> {
            (curves(old, new, &view).into_iter())
                .map(|(class, d)| (class, d.matches('M').count()))
                .collect()
        };
        let named =
            |pieces: [(&str, usize); 3]| pieces.map(|(class, count)| (class.to_owned(), count));
        assert_eq!(
            pieces(&old, &record(&longer, 0)),
            named([("gone-line", 1), ("new", 2), ("fresh-line", 2)])
        );
        assert_eq!(
            pieces(&record(&longer, 0), &old),
            named([("gone-line", 2), ("new", 2), ("fresh-line", 1)])
        );
        // Within the tolerance as well: ticks 2 and 3.
        let drawn = curves(&old, &record(&[0, 0, 6, 9, 9], 1), &view);
        let classes_of: Vec<&str> = drawn.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(classes_of, ["tolerance", "gone-line", "new", "fresh-line"]);
        let exact = curves(&old, &record(&[0, 0, 6, 9, 9], 0), &view);
        // Its labels and height are others.
        let length = |d: &str| {
            let number = |text: &str| text.parse::<f64>().unwrap();
            let start = number(d[1..].split_once(' ').unwrap().0);
            number(d.split_once('H').unwrap().1.split_once('V').unwrap().0) - start
        };
        assert!((length(&drawn[1].1) - length(&exact[0].1)).abs() < 0.1);
        let none = Recorder::new(Timebase::ticks()).finish();
        assert_eq!(classes(&old, &none), ["gone-line"]);
        assert_eq!(classes(&none, &old), ["fresh-line"]);
        // Straight lines part at the sample before.
        let linear = View::of(Plot::all().interpolation("level", Interpolation::Linear));
        let drawn = curves(&old, &record(&[0, 0, 5, 7, 9], 0), &linear);
        let start = |i: usize| drawn[i].1.split_once(' ').unwrap().0.to_owned();
        assert_eq!(start(0), start(2));
        let end = drawn[1].1.split('M').nth(1).unwrap();
        assert!(end.contains(&start(0)[1..]), "{drawn:?}");
    }

    /// If one recording goes on, this is a difference like all others, also of signals that are the same before.
    #[test]
    fn a_longer_recording() {
        let run = |ticks: u8| {
            let mut rec = Recorder::new(Timebase::ticks());
            let level = rec.int::<u8>("level");
            let word = rec.int::<u8>("word");
            rec.bits(word, &Register::new().bit(0, "ready"));
            let state = rec.enumeration("state", ["off", "on"]);
            for tick in 0..ticks {
                rec.tick(u64::from(tick));
                rec.set(level, tick);
                rec.set(word, tick / 3);
                rec.set(state, if tick < 2 { "off" } else { "on" });
            }
            rec.finish()
        };
        let view = View::of(Plot::of(["level", "word", "word.ready", "state"]));
        let (short, long) = (run(4), run(6));
        let svg = |old: &Recording, new: &Recording| {
            let svg = diff(old, new, &compute_diff(old, new), &view);
            svg.split_once(">fails<").unwrap().1.to_owned()
        };
        let count = |svg: &str, class: &str| svg.matches(&format!("class=\"{class}\"")).count();
        // The level, the word, its bit and the state.
        let (longer, shorter) = (svg(&short, &long), svg(&long, &short));
        assert_eq!(
            [count(&longer, "fresh-line"), count(&longer, "gone-line")],
            [4, 0],
            "{longer}"
        );
        assert_eq!(
            [count(&shorter, "fresh-line"), count(&shorter, "gone-line")],
            [0, 4],
            "{shorter}"
        );
        for svg in [&longer, &shorter] {
            assert_eq!(
                [count(svg, "differs"), count(svg, "differs gone")],
                [4, 2],
                "{svg}"
            );
        }
    }

    #[test]
    fn coordinates_have_one_decimal() {
        assert_eq!(n(12.0), "12");
        assert_eq!(n(12.25), "12.3");
        assert_eq!(n(-0.04), "0");
        assert_eq!(escape(r#"a<b & "c""#), "a&lt;b &amp; &quot;c&quot;");
    }

    /// The corners of the lines in the `d` of a path.
    fn corners(d: &str) -> Vec<Vec<Point>> {
        let mut lines: Vec<Vec<Point>> = Vec::new();
        let starts = d.match_indices(['M', 'L', 'H', 'V']).map(|(i, _)| i);
        let starts: Vec<usize> = starts.chain([d.len()]).collect();
        for part in starts.windows(2).map(|ends| &d[ends[0]..ends[1]]) {
            let numbers: Vec<f64> = part[1..].split(' ').map(|n| n.parse().unwrap()).collect();
            let last = lines.last().and_then(|line| line.last()).copied();
            let (x, y) = last.unwrap_or_default();
            match &part[..1] {
                "M" => lines.push(vec![(numbers[0], numbers[1])]),
                "L" => lines.last_mut().unwrap().push((numbers[0], numbers[1])),
                "H" => lines.last_mut().unwrap().push((numbers[0], y)),
                _ => lines.last_mut().unwrap().push((x, numbers[0])),
            }
        }
        lines
    }

    /// How far the red and the green curve of a plot are apart at most, in pixels. If there is only one of them at some
    /// place, that is easy to see.
    fn distance(svg: &str) -> f64 {
        let height = |lines: &[Vec<Point>], x: f64| {
            let pieces = lines.iter().flat_map(|line| line.windows(2));
            let mut over = pieces.filter(|p| p[0].0 < x && x < p[1].0);
            let (a, b) = over.next().map(|p| (p[0], p[1]))?;
            Some(a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0))
        };
        let mut most = 0.0_f64;
        let mut gone: Option<Vec<Vec<Point>>> = None;
        // The legend comes first, with a line of each color.
        let Some((_, plots)) = svg.split_once(">unchanged</text>") else {
            return f64::INFINITY;
        };
        for path in plots.split("<path class=\"").skip(1) {
            let (class, rest) = path.split_once('"').unwrap();
            if class.ends_with(" tip") {
                continue;
            }
            let d = || {
                corners(
                    rest.split_once("d=\"")
                        .unwrap()
                        .1
                        .split_once('"')
                        .unwrap()
                        .0,
                )
            };
            if class.starts_with("gone-line") || class.starts_with("fresh-line") {
                // A value that stands alone has a line of its own, as long as the difference.
                for line in d() {
                    if let [from, to] = line[..]
                        && from.0.to_bits() == to.0.to_bits()
                    {
                        most = most.max((from.1 - to.1).abs());
                    }
                }
            }
            if class.ends_with(" stem") {
                continue;
            }
            if class.starts_with("gone-line") {
                gone = Some(d());
            } else if class.starts_with("fresh-line") {
                let (old, new) = (gone.take().unwrap_or_default(), d());
                let all = old.iter().chain(&new).flatten();
                let mut xs: Vec<f64> = all.map(|(x, _)| *x).collect();
                xs.sort_by(f64::total_cmp);
                // Sloped lines can be far apart at one end and meet at the other.
                let pieces = xs.windows(2).filter(|pair| pair[1] - pair[0] > 0.2);
                for x in pieces.flat_map(|pair| [pair[0] + 0.05, pair[1] - 0.05]) {
                    most = most.max(match (height(&old, x), height(&new, x)) {
                        (Some(a), Some(b)) => (a - b).abs(),
                        (None, None) => 0.0,
                        _ => f64::INFINITY,
                    });
                }
            }
        }
        // One of them has no values there.
        if gone.is_some() { f64::INFINITY } else { most }
    }

    /// Whether an image shows that the signal differs: its name and a place that is marked, wide enough, and where the
    /// curves are far enough apart to see it. Or a line of text. This only looks at the finished image.
    pub(crate) fn shows(svg: &str, path: &str, short: &str, has_states: bool) -> bool {
        let texts: Vec<String> = texts(svg).into_iter().map(|(.., text)| text).collect();
        let is_named = |name: &str| {
            let name = escape(name);
            (texts.iter()).any(|t| *t == name || t.starts_with(&format!("{name} [")))
        };
        let widths = svg.split("<rect class=\"").skip(1).filter_map(|rect| {
            let (class, rest) = rect.split_once('"')?;
            let is_colored = class.split(' ').any(|c| c == "differs" || c == "area");
            is_colored.then(|| {
                rest.split_once("width=\"")?
                    .1
                    .split_once('"')?
                    .0
                    .parse::<f64>()
                    .ok()
            })?
        });
        // The legend has such an area as well.
        let is_marked = widths.skip(1).any(|width| width >= MIN_VISIBLE - 0.1);
        // A bool can also have heights. They are in the legend as well.
        let has = |class: &str| svg.matches(&format!("class=\"{class}\" d=")).count() > 0;
        let has_strips = has("level gone") || has("level fresh");
        let is_apart = has_states || has_strips || distance(svg) >= MIN_VISIBLE - 0.2;
        // One that stays at the same place is a ring.
        let classes = [
            "path gone-line",
            "path fresh-line",
            "symbol gone",
            "symbol fresh",
        ];
        let is_on_path = classes
            .iter()
            .any(|class| svg.contains(&format!("class=\"{class}")));
        ((is_marked && is_apart || is_on_path) && (is_named(path) || is_named(short)))
            || texts
                .iter()
                .any(|t| t.starts_with(&escape(&format!("{path}: differs "))))
            || is_named_below(&texts, &escape(path))
    }

    /// Whether the line about signals that aren't in the picture has this one. It can go on in a second line.
    fn is_named_below(texts: &[String], path: &str) -> bool {
        let line = texts.iter().position(|text| text.starts_with(ELSEWHERE));
        line.is_some_and(|i| {
            let lines = texts[i..].iter().take(2);
            let mut words = lines.flat_map(|text| text.split(' '));
            words.any(|word| word.trim_end_matches(',') == path)
        })
    }

    proptest! {
        /// Whatever the view: if one value changes, the image shows it. And a view alone never makes a difference.
        #[test]
        fn a_changed_value_is_always_seen(
            (old, view) in arbitrary::recording_and_view(),
            (signal, change, pick) in any::<(prop::sample::Index, prop::sample::Index, prop::sample::Index)>(),
        ) {
            prop_assert!(compute_diff(&old, &old).is_empty());
            if old.signals().is_empty() {
                return Ok(());
            }
            let id = old.ids().nth(signal.index(old.signals().len())).unwrap();
            let changes = old.trace(id).changes();
            if changes.is_empty() {
                return Ok(());
            }
            let at = change.index(changes.len());
            // Another value than the ones before and after it, or there would be no change.
            let near = &changes[at.saturating_sub(1)..(at + 2).min(changes.len())];
            let mut values = arbitrary::domain(&old.decl(id).kind);
            values.retain(|value| !near.iter().any(|(_, v)| v == value));
            values.retain(|value| at > 0 || *value != crate::data::Value::Undefined);
            if values.is_empty() {
                return Ok(());
            }
            let new = arbitrary::replace_value(&old, id, at, pick.get(&values).clone());
            let d = compute_diff(&old, &new);
            let pictures: Vec<String> = (view.pictures())
                .map(|(_, view)| crate::render::document_diff(&old, &new, &d, &view).text)
                .collect();
            let has_states = matches!(old.decl(id).kind, crate::data::Kind::Enum { .. } | crate::data::Kind::Text);
            for signal in &d.signals {
                let path = signal.path.as_str();
                let is_in = |path: &str, has_states| pictures.iter().any(|svg| shows(svg, path, "s", has_states));
                // The parts of a register tell it as well, if they are there.
                let mut parts = new.with_parts().filter(|(part, _)| new.register_of(*part) == Some(id));
                let is_shown = is_in(path, has_states)
                    || parts.any(|(_, part)| is_in(part.as_str(), true) || is_in(part.as_str(), false));
                prop_assert!(is_shown, "{path}: {}", pictures.concat());
            }
        }

        /// Any recording and diff renders to a well-formed, finite SVG.
        #[test]
        fn renders_anything((a, view) in arbitrary::recording_and_view(), b in arbitrary::recording()) {
            let d = compute_diff(&a, &b);
            for (_, view) in view.pictures() {
                assert_well_formed(&crate::render::document(&a, &view).text);
                assert_well_formed(&crate::render::document_diff(&a, &b, &d, &view).text);
            }
        }
    }
}
