//! SVG drawing of a [`Picture`]: one vector staircase plot per signal, the time axis at the
//! bottom. See the [render docs](super).
//!
//! Layout, left to right: signal label, y labels, plot. Every number in the output is rounded to
//! one decimal and the element order is fixed, so equal input gives byte-identical files (they
//! are committed next to the snapshots). Colors come from CSS variables with a
//! `prefers-color-scheme: dark` variant; the SVG can be inlined into rustdoc and then follows
//! its theme.

use std::fmt::Write as _;
use std::ops::Range;

use super::layout::{Axis, Column, Piece};
use super::plot::{
    LaneItem, Picture, Role, Side, TimeLabels, Track, YAxis, column_in, column_of, nice_step,
    starts_sample,
};
use crate::diff::Diff;
use crate::signal::Interpolation;
use crate::time::Tick;
use crate::waveform::Waveform;

/// Font size and the assumed width of one monospace character.
const FONT: f64 = 12.0;
const CHAR: f64 = 7.2;
/// Outer margin.
const MARGIN: f64 = 12.0;
/// Width of the plot area in "columns" of the [`Axis`], and in pixels.
const COLUMNS: usize = 400;
const PLOT_WIDTH: f64 = 800.0;
/// Height of int and real plots; distance between two levels of discrete plots, and the most
/// a discrete plot gets.
const NUMBER_HEIGHT: f64 = 56.0;
const LEVEL_GAP: f64 = 16.0;
const MAX_DISCRETE_HEIGHT: f64 = 128.0;
/// Space above and below a plot inside its track, and between tracks.
const PAD: f64 = 8.0;
/// Y labels closer than this to the previous one are left out.
const MIN_LABEL_GAP: f64 = 12.0;
/// Height of a marker or ruler lane.
const LANE_HEIGHT: f64 = 2.0 * FONT;
/// Time labels are at least this far apart.
const MIN_TIME_GAP: f64 = 48.0;

/// Light and dark colors, as CSS custom properties.
const LIGHT: &str = "--ws-bg:#ffffff;--ws-fg:#1f2328;--ws-muted:#656d76;--ws-grid:#d8dee4;\
--ws-new:#0969da;--ws-old:#8c959f;--ws-diff:#cf222e";
const DARK: &str = "--ws-bg:#0d1117;--ws-fg:#e6edf3;--ws-muted:#8d96a0;--ws-grid:#30363d;\
--ws-new:#4493f8;--ws-old:#6e7681;--ws-diff:#f85149";

/// Every selector is scoped to the root's `wavesnap` class, so an SVG inlined into a page
/// (e.g. rustdoc) styles only itself. Colors follow `prefers-color-scheme`, or a page's
/// `data-theme` attribute on the root element (as rustdoc sets it), where the background is
/// left to the page.
const RULES: &str = "\
.wavesnap text{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12px;fill:var(--ws-fg)}\
.wavesnap .muted{fill:var(--ws-muted)}.wavesnap .grid{stroke:var(--ws-grid);stroke-width:1}\
.wavesnap .new{fill:none;stroke:var(--ws-new);stroke-width:1.5;stroke-linejoin:round}\
.wavesnap .old{fill:none;stroke:var(--ws-old);stroke-width:3;stroke-opacity:.6;stroke-linejoin:round}\
.wavesnap .differs{fill:var(--ws-diff);fill-opacity:.14}.wavesnap .mark{fill:var(--ws-diff)}\
.wavesnap .axis{stroke:var(--ws-muted);stroke-width:1}\
.wavesnap .guide{stroke:var(--ws-muted);stroke-width:1;stroke-dasharray:3 3;opacity:.7}\
.wavesnap .guide-line{fill:none;stroke:var(--ws-muted);stroke-width:1;stroke-dasharray:4 3}\
.wavesnap .ruler{fill:none;stroke:var(--ws-fg);stroke-width:1}.wavesnap .marker{fill:var(--ws-fg)}";

/// The complete style sheet.
fn style() -> String {
    format!(
        ".wavesnap{{{LIGHT}}}@media (prefers-color-scheme:dark){{.wavesnap{{{DARK}}}}}\
         :root[data-theme=light] .wavesnap{{{LIGHT};--ws-bg:transparent}}\
         :root[data-theme=dark] .wavesnap,:root[data-theme=ayu] .wavesnap{{{DARK};--ws-bg:transparent}}\
         {RULES}"
    )
}

/// How a curve is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    New,
    Old,
    /// A guide line (see [`DisplayHint::guide`](crate::DisplayHint::guide)).
    Guide,
}

impl Style {
    fn class(self) -> &'static str {
        match self {
            Style::New => "new",
            Style::Old => "old",
            Style::Guide => "guide-line",
        }
    }
}

/// One plot: an axis, the curves on it, and an optional caption under the track label.
struct PlotSpec<'a> {
    axis: YAxis,
    curves: Vec<(Side<'a>, Style)>,
    caption: Option<&'static str>,
    /// Shaded stretches (differences).
    spans: &'a [Range<Tick>],
}

pub(super) fn waveform(w: &Waveform) -> String {
    draw(&Picture::of_waveform(w), false)
}

pub(super) fn diff(old: &Waveform, new: &Waveform, diff: &Diff) -> String {
    draw(&Picture::of_diff(old, new, diff, false), true)
}

/// The plots of a track, see [`PlotSpec`].
fn plots<'a>(track: &Track<'a>) -> Vec<PlotSpec<'a>> {
    let mut axes = track.axes().into_iter();
    let mut specs = Vec::new();
    for (side, role) in &track.sides {
        let (style, caption) = match role {
            Role::Only | Role::Same => (Style::New, None),
            Role::Removed => (Style::Old, Some("removed")),
            Role::Added => (Style::New, Some("added")),
        };
        specs.push(PlotSpec {
            axis: axes.next().expect("one axis per side"),
            curves: vec![(*side, style)],
            caption,
            spans: &[],
        });
    }
    if let Some((old, new, spans)) = track.changed {
        if old.category() == new.category() {
            specs.push(PlotSpec {
                axis: axes.next().expect("shared axis"),
                curves: vec![(old, Style::Old), (new, Style::New)],
                caption: None,
                spans,
            });
        } else {
            for (side, style, caption) in [(old, Style::Old, "accepted"), (new, Style::New, "new")]
            {
                specs.push(PlotSpec {
                    axis: axes.next().expect("one axis per side"),
                    curves: vec![(side, style)],
                    caption: Some(caption),
                    spans,
                });
            }
        }
    }
    // Guides go under the curves of number plots.
    for spec in &mut specs {
        if spec.axis.level_count().is_none() {
            let guides = track.guides.iter().map(|g| (*g, Style::Guide));
            spec.curves = guides.chain(spec.curves.drain(..)).collect();
        }
    }
    specs
}

/// Height of a plot's drawing area.
#[allow(clippy::cast_precision_loss, reason = "a few levels")]
fn plot_height(axis: &YAxis) -> f64 {
    match axis.level_count() {
        None if axis.is_flat() => LEVEL_GAP,
        None if axis.has_guides() => 2.0 * NUMBER_HEIGHT,
        None => NUMBER_HEIGHT,
        Some(n) => ((n.max(2) - 1) as f64 * LEVEL_GAP).min(MAX_DISCRETE_HEIGHT),
    }
}

/// The whole SVG document.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn draw(picture: &Picture, legend: bool) -> String {
    let tracks: Vec<(&Track, Vec<PlotSpec>)> =
        picture.tracks.iter().map(|t| (t, plots(t))).collect();

    let label_chars = tracks
        .iter()
        .map(|(t, _)| t.label.chars().count().min(32))
        .chain(
            picture
                .lanes
                .iter()
                .map(|l| l.label.chars().count().min(32)),
        )
        .max()
        .unwrap_or(0)
        .max(picture.time_labels().caption().chars().count());
    let y_label_chars = tracks
        .iter()
        .flat_map(|(_, specs)| specs.iter().flat_map(|s| s.axis.ticks.iter()))
        .map(|(_, l)| l.chars().count())
        .max()
        .unwrap_or(0);
    let plot_x = MARGIN + label_chars as f64 * CHAR + 16.0 + y_label_chars as f64 * CHAR + 8.0;

    let axis = Axis::new(
        picture.full.clone(),
        &picture.events(),
        picture.focus,
        COLUMNS,
    );
    let columns = axis.columns();
    let column_width = if columns.is_empty() {
        PLOT_WIDTH
    } else {
        round1(PLOT_WIDTH / columns.len() as f64)
    };
    let plot_width = column_width * columns.len() as f64;
    let width = plot_x + plot_width + MARGIN;

    let mut body = String::new();
    let mut y = MARGIN;
    if let Some(description) = &picture.description {
        text(&mut body, MARGIN, y + FONT, "", description);
        y += FONT + PAD;
    }
    if legend {
        write_legend(&mut body, plot_x, y);
        y += FONT + PAD;
    }
    let frame = Frame {
        columns: &columns,
        column_width,
        plot_x,
    };
    let mut guides = Vec::new();
    for lane in &picture.lanes {
        draw_lane(&mut body, &frame, lane, y, &mut guides);
        y += LANE_HEIGHT;
    }
    let guides_top = y;
    for (track, specs) in &tracks {
        for (i, spec) in specs.iter().enumerate() {
            let label = (i == 0).then_some(track.label.as_str());
            y = draw_plot(&mut body, &frame, spec, label, y);
        }
        y += PAD;
    }
    guides.sort_by(f64::total_cmp);
    guides.dedup();
    for x in guides {
        let _ = write!(
            body,
            r#"<line class="guide" x1="{x}" y1="{}" x2="{x}" y2="{}"/>"#,
            n(guides_top),
            n(y),
            x = n(x),
        );
    }
    y = time_axis(&mut body, &axis, &columns, column_width, plot_x, y, picture);
    for line in window_note(&axis)
        .into_iter()
        .chain(picture.details.iter().cloned())
    {
        y += FONT + 4.0;
        text(&mut body, MARGIN, y, "muted", &line);
    }
    let height = y + MARGIN;

    let mut out = String::new();
    let _ = writeln!(
        out,
        // The line break after the root tag makes the SVG one raw HTML block in Markdown, so it
        // can be inlined into rustdoc with `#[doc = include_str!(..)]`.
        "<svg xmlns=\"http://www.w3.org/2000/svg\" class=\"wavesnap\" width=\"{w}\" height=\"{h}\" \
         viewBox=\"0 0 {w} {h}\" style=\"max-width:100%;height:auto\">",
        w = n(width),
        h = n(height),
    );
    let _ = write!(
        out,
        r#"<style>{}</style><rect width="100%" height="100%" fill="var(--ws-bg)"/>"#,
        style()
    );
    out.push_str(&body);
    out.push_str("</svg>\n");
    out
}

/// A lane at `y`: its label, and a triangle per marker or a bracket with its length per ruler
/// measurement. Adds the x of every marked tick to `guides`.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn draw_lane(
    body: &mut String,
    frame: &Frame,
    lane: &super::plot::Lane,
    y: f64,
    guides: &mut Vec<f64>,
) {
    let x_of =
        |tick| column_of(frame.columns, tick).map(|i| frame.plot_x + i as f64 * frame.column_width);
    text(body, MARGIN, y + FONT * 1.2, "muted", &lane.label);
    let bottom = y + LANE_HEIGHT - 2.0;
    for item in &lane.items {
        match item {
            LaneItem::At(tick) => {
                let Some(x) = x_of(*tick) else { continue };
                let _ = write!(
                    body,
                    r#"<path class="marker" d="M{} {}H{}L{} {}Z"/>"#,
                    n(x - 4.0),
                    n(bottom - 6.0),
                    n(x + 4.0),
                    n(x),
                    n(bottom),
                );
                guides.push(x);
            }
            LaneItem::Span(range, length) => {
                let (Some(x1), Some(x2)) = (x_of(range.start), x_of(range.end)) else {
                    continue;
                };
                let mid = bottom - 3.0;
                let _ = write!(
                    body,
                    r#"<path class="ruler" d="M{x1} {top}V{bottom}M{x1} {mid}H{x2}M{x2} {top}V{bottom}"/>"#,
                    x1 = n(x1),
                    x2 = n(x2),
                    top = n(mid - 4.0),
                    bottom = n(mid + 3.0),
                    mid = n(mid),
                );
                let _ = write!(
                    body,
                    r#"<text x="{}" y="{}" text-anchor="middle">{}</text>"#,
                    n(f64::midpoint(x1, x2)),
                    n(mid - 6.0),
                    escape(length),
                );
                guides.extend([x1, x2]);
            }
        }
    }
}

/// Where plots go horizontally.
struct Frame<'a> {
    columns: &'a [Column],
    column_width: f64,
    plot_x: f64,
}

/// One plot at `y`: track label (if given) and caption, shaded differences, grid lines with y
/// labels, the curves, the text legend. Returns the y below it.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn draw_plot(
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
    } = *frame;
    let plot_width = column_width * columns.len() as f64;
    let height = plot_height(&spec.axis);
    let top = y + PAD;
    if let Some(label) = label {
        text(body, MARGIN, top + FONT * 0.8, "", label);
    }
    if let Some(caption) = spec.caption {
        text(body, MARGIN, top + FONT * 1.9, "muted", caption);
    }
    for run in runs(columns, |c| column_in(c, spec.spans)) {
        let _ = write!(
            body,
            r#"<rect class="differs" x="{}" y="{}" width="{}" height="{}"/>"#,
            n(plot_x + run.start as f64 * column_width),
            n(y),
            n((run.end - run.start) as f64 * column_width),
            n(height + 2.0 * PAD),
        );
    }
    let y_of = |position: f64| top + (1.0 - spec.axis.fraction(position)) * height;
    // Labels closer than MIN_LABEL_GAP to an already placed one are left out.
    let ticks = spec.axis.ticks_by_priority();
    let mut placed: Vec<f64> = Vec::new();
    for (position, tick_label) in &ticks {
        let ty = y_of(*position);
        let _ = write!(
            body,
            r#"<line class="grid" x1="{}" y1="{}" x2="{}" y2="{}"/>"#,
            n(plot_x),
            n(ty),
            n(plot_x + plot_width),
            n(ty),
        );
        if placed.iter().all(|p| (ty - p).abs() >= MIN_LABEL_GAP) {
            let _ = write!(
                body,
                r#"<text class="muted" x="{}" y="{}" text-anchor="end">{}</text>"#,
                n(plot_x - 6.0),
                n(ty + FONT * 0.35),
                escape(tick_label),
            );
            placed.push(ty);
        }
    }
    // Accepted first, new on top.
    for (side, style) in &spec.curves {
        let y_at = |c: &Column| {
            side.value(c)
                .and_then(|v| spec.axis.position(side.decl(), v))
                .map(y_of)
        };
        let d = if side.decl().display.interpolation == Interpolation::Linear {
            linear_path(columns, column_width, plot_x, y_at)
        } else {
            path(columns, column_width, plot_x, y_at)
        };
        if !d.is_empty() {
            let _ = write!(body, r#"<path class="{}" d="{d}"/>"#, style.class());
        }
    }
    let mut y = y + height + 2.0 * PAD;
    for entry in &spec.axis.legend {
        y += FONT + 2.0;
        text(body, plot_x, y, "muted", entry);
    }
    y
}

/// The staircase path through the columns: horizontal per column, vertical at changes, a new
/// subpath after each gap (undefined values, after the end).
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn path(
    columns: &[Column],
    column_width: f64,
    x0: f64,
    y_at: impl Fn(&Column) -> Option<f64>,
) -> String {
    let mut d = String::new();
    let mut previous: Option<f64> = None;
    for (i, column) in columns.iter().enumerate() {
        let left = x0 + i as f64 * column_width;
        match (y_at(column), previous) {
            (Some(y), None) => {
                let _ = write!(d, "M{} {}", n(left), n(y));
            }
            (Some(y), Some(p)) if (y - p).abs() > 1e-9 => {
                let _ = write!(d, "V{}", n(y));
            }
            _ => {}
        }
        let y = y_at(column);
        if y.is_some() {
            let _ = write!(d, "H{}", n(left + column_width));
        }
        previous = y;
    }
    d
}

/// Straight lines between the samples, each at the start of its tick; the last sample before a
/// gap (undefined values, after the end) holds to the end of its tick. Flat runs are one line.
#[allow(clippy::cast_precision_loss, reason = "pixel positions")]
fn linear_path(
    columns: &[Column],
    column_width: f64,
    x0: f64,
    y_at: impl Fn(&Column) -> Option<f64>,
) -> String {
    // Runs of samples `(x, y)`, and the right edge of each run's last column.
    let mut runs: Vec<(Vec<(f64, f64)>, f64)> = Vec::new();
    let mut open = false;
    for (i, column) in columns.iter().enumerate() {
        let left = x0 + i as f64 * column_width;
        let Some(y) = y_at(column) else {
            open = false;
            continue;
        };
        if !open {
            runs.push((Vec::new(), left));
            open = true;
        }
        let (samples, end) = runs.last_mut().expect("pushed when opened");
        if samples.is_empty() || starts_sample(column) {
            samples.push((left, y));
        }
        *end = left + column_width;
    }
    let mut d = String::new();
    for (mut samples, end) in runs {
        let last = samples.last().expect("a run has a sample").1;
        samples.push((end, last));
        let flat_middle = |i: usize| {
            i > 0
                && i + 1 < samples.len()
                && (samples[i - 1].1 - samples[i].1).abs() < 1e-9
                && (samples[i + 1].1 - samples[i].1).abs() < 1e-9
        };
        for (i, &(x, y)) in samples.iter().enumerate() {
            if flat_middle(i) {
                continue;
            }
            let _ = write!(d, "{}{} {}", if i == 0 { 'M' } else { 'L' }, n(x), n(y));
        }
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
fn time_axis(
    body: &mut String,
    axis: &Axis,
    columns: &[Column],
    column_width: f64,
    plot_x: f64,
    y: f64,
    picture: &Picture,
) -> f64 {
    let plot_width = column_width * columns.len() as f64;
    let _ = write!(
        body,
        r#"<line class="axis" x1="{}" y1="{y}" x2="{}" y2="{y}"/>"#,
        n(plot_x),
        n(plot_x + plot_width),
        y = n(y),
    );
    let labels = TimeLabels::new(picture.timebase, axis.full.end);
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
    let mut free = f64::NEG_INFINITY;
    for (i, column) in columns.iter().enumerate() {
        let x = plot_x + i as f64 * column_width;
        match column {
            Column::Gap { index: 1, .. } => {
                text(body, x + column_width / 2.0, y + FONT + 4.0, "muted", "⋯");
            }
            Column::Tick { tick, first: true }
                if x >= free && (tick.0 % step == 0 || piece_starts.contains(tick)) =>
            {
                let _ = write!(
                    body,
                    r#"<line class="axis" x1="{x}" y1="{}" x2="{x}" y2="{}"/>"#,
                    n(y),
                    n(y + 4.0),
                    x = n(x),
                );
                let label = labels.label(*tick);
                text(body, x, y + FONT + 4.0, "muted", &label);
                free = x + (label.chars().count() as f64 + 1.0) * CHAR;
            }
            _ => {}
        }
    }
    text(body, MARGIN, y + FONT + 4.0, "muted", &labels.caption());
    y + FONT + 4.0
}

/// "accepted / new / differs" key above a diff.
fn write_legend(body: &mut String, x: f64, y: f64) {
    let base = y + FONT * 0.8;
    let mid = y + FONT * 0.45;
    let _ = write!(
        body,
        r#"<path class="old" d="M{} {m}H{}"/>"#,
        n(x),
        n(x + 20.0),
        m = n(mid)
    );
    text(body, x + 26.0, base, "muted", "accepted");
    let x = x + 26.0 + 9.0 * CHAR + 12.0;
    let _ = write!(
        body,
        r#"<path class="new" d="M{} {m}H{}"/>"#,
        n(x),
        n(x + 20.0),
        m = n(mid)
    );
    text(body, x + 26.0, base, "muted", "new");
    let x = x + 26.0 + 4.0 * CHAR + 12.0;
    let _ = write!(
        body,
        r#"<rect class="differs" x="{}" y="{}" width="20" height="{}"/>"#,
        n(x),
        n(y),
        n(FONT)
    );
    text(body, x + 26.0, base, "muted", "differs");
}

/// "showing @a..@b of @0..@n" if the axis is windowed.
fn window_note(axis: &Axis) -> Option<String> {
    axis.is_windowed().then(|| {
        let shown = axis.shown();
        format!(
            "showing {}..{} of {}..{}",
            shown.start, shown.end, axis.full.start, axis.full.end
        )
    })
}

fn text(body: &mut String, x: f64, y: f64, class: &str, content: &str) {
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
        escape(content)
    );
}

/// A coordinate with at most one decimal: `12`, `12.5`.
fn n(x: f64) -> String {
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

/// XML text and attribute escaping.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::diff::diff as compute_diff;
    use crate::signal::Scale;
    use crate::waveform::arbitrary;
    use crate::{Recorder, Timebase};

    /// The pump of the terminal tests, with a fault text.
    fn pump(start: u64, fault: Option<u64>, end: u64) -> Waveform {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let on = rec.bool("pump.on");
        let level = rec.int::<u16>("pump.level");
        let pressure = rec.real("pump.pressure", 2);
        let state = rec.enumeration("pump.state", ["Idle", "Starting", "Run"]);
        let note = rec.text("pump.note");
        rec.unit(pressure, "bar");
        rec.scale(level, Scale::Linear);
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
    fn waveform_svg() {
        let svg = waveform(&pump(3, Some(6), 16));
        assert_well_formed(&svg);
        insta::assert_snapshot!(svg);
    }

    #[test]
    fn diff_svg() {
        let (old, new) = (pump(3, None, 16), pump(5, Some(8), 18));
        let svg = diff(&old, &new, &compute_diff(&old, &new));
        assert_well_formed(&svg);
        assert!(svg.contains(r#"class="differs""#));
        insta::assert_snapshot!(svg);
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
        let d = path(&columns, 5.0, 100.0, |c| match c {
            Column::Tick { tick, .. } => ys[usize::try_from(tick.0).unwrap()],
            Column::Gap { .. } => None,
        });
        assert_eq!(d, "M100 10H105H110M115 2H120");
    }

    #[test]
    fn coordinates_have_one_decimal() {
        assert_eq!(n(12.0), "12");
        assert_eq!(n(12.25), "12.3");
        assert_eq!(n(-0.04), "0");
        assert_eq!(escape(r#"a<b & "c""#), "a&lt;b &amp; &quot;c&quot;");
    }

    proptest! {
        /// Any waveform and diff renders to a well-formed, finite SVG.
        #[test]
        fn renders_anything((a, b) in (arbitrary::waveform(), arbitrary::waveform())) {
            assert_well_formed(&waveform(&a));
            assert_well_formed(&diff(&a, &b, &compute_diff(&a, &b)));
        }
    }
}
