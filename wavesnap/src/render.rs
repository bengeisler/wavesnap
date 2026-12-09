//! Drawing waveforms and diffs: as text for the terminal ([`terminal`], [`terminal_diff`]) and
//! as SVG images ([`svg()`], [`svg_diff`]). Both draw the same plots; the terminal version:
//!
//! ```text
//! pump.on    accepted    1 ┤      ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒
//!                        0 ┤⠒⠒⠒⠒⠒⠒⠃
//!            new         1 ┤          ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒
//!                        0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃
//!                                 ━━━━
//!
//! pump.level accepted  100 ┤            ⣀⣀⡏⠉⠉⠉⠉⠉⠉⠉⠉⠉
//!                       50 ┤          ⡖⠒⠃
//!                        0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠁
//!            new       100 ┤                ⣀⣀⡏⠉⠉⠉⠉⠉
//!                       50 ┤              ⡖⠒⠃
//!                        0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠁
//!                                   ━━━━━━━━━━
//!                          └┬───┬───┬───┬───┬───┬───
//! tick                      0   2   4   6   8   10
//! ```
//!
//! - **Every signal is a plot**, drawn as a braille staircase (sample-and-hold) with its
//!   y-axis labels in the gutter:
//!   - ints and reals: [`TermOptions::plot_rows`] high (one row if the value never changes),
//!     labelled with the smallest and largest value and round values in between, linear or
//!     [`Scale::SymLog`](crate::Scale::SymLog) (labels at powers of ten);
//!   - bools: two levels, `0` and `1`;
//!   - enums: one level per variant, labelled with its name;
//!   - texts: one level per distinct text, in order of first appearance; labelled with the text
//!     if all texts are short, else `#0`, `#1`, … with one legend line per text below the plot.
//!
//!   Up to 8 levels get a row each; more share rows (4 levels per row). Undefined values (`x`)
//!   leave a gap. With [`TermOptions::ascii`], plots use `*`.
//! - **Time axis** at the bottom, with round tick numbers and the time unit.
//! - **Width:** if every tick fits, ticks get 1–4 columns each. Otherwise quiet stretches (no
//!   change in any shown signal) are folded to `⋯` on the axis, and if that's not enough, a
//!   window around the first difference is shown. A tick never gets less than one column, so
//!   no short pulse can vanish.
//! - **Diffs:** only differing signals. Accepted and new plot one above the other (tags
//!   `accepted`/`new`) on a shared y-axis, `━` under the ticks where they differ; with colors,
//!   both in one plot (accepted dim, new red where it differs). Below: kind changes, a different
//!   end, and other differences such as hints.

mod layout;
mod plot;
pub(crate) use plot::value_text;
mod svg;
mod term;

use std::io::IsTerminal;
use std::ops::Range;

use crate::diff::Diff;
use crate::time::Tick;
use crate::waveform::Waveform;

/// How to draw for the terminal.
///
/// ```
/// use wavesnap::render::TermOptions;
///
/// let opts = TermOptions { width: 60, ..TermOptions::default() };
/// assert!(!opts.color && !opts.ascii);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "independent options")]
pub struct TermOptions {
    /// Maximum line width in columns, labels included.
    pub width: usize,
    /// Use ANSI colors: accepted values dim, new values red where they differ.
    pub color: bool,
    /// Use ASCII instead of Unicode block, box and braille characters.
    pub ascii: bool,
    /// Height of int and real plots in rows. Each row has 4 levels (braille dots).
    pub plot_rows: usize,
    /// Show only these ticks, as wide as fits (zoomed in). `None`: all ticks, with quiet
    /// stretches folded and, if that's not enough, a window around the first difference.
    pub range: Option<Range<Tick>>,
    /// Diffs: also show the signals that don't differ, for context.
    pub context: bool,
    /// Diffs with [`color`](Self::color): accepted and new in one plot. Otherwise, and without
    /// colors, one above the other.
    pub overlay: bool,
}

impl Default for TermOptions {
    /// 100 columns, no colors, Unicode, plots 4 rows high, all ticks, only differing signals,
    /// overlay.
    fn default() -> Self {
        Self {
            width: 100,
            color: false,
            ascii: false,
            plot_rows: 4,
            range: None,
            context: false,
            overlay: true,
        }
    }
}

impl TermOptions {
    /// Options from the environment, for output on stderr (where test failures go). Same as
    /// [`from_env_for(&std::io::stderr())`](Self::from_env_for).
    ///
    /// ```
    /// let opts = wavesnap::render::TermOptions::from_env();
    /// assert!(opts.width > 0);
    /// ```
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_env_for(&std::io::stderr())
    }

    /// Options from the environment, for output on `stream`:
    ///
    /// - `width`: `COLUMNS` if set, else 100.
    /// - `color`: never with `NO_COLOR`; always with `CLICOLOR_FORCE` (other than `0`);
    ///   otherwise if `stream` is a terminal.
    /// - `ascii`: if `WAVESNAP_ASCII` is set and not empty.
    ///
    /// ```
    /// use wavesnap::render::TermOptions;
    ///
    /// let opts = TermOptions::from_env_for(&std::io::stdout());
    /// assert_eq!(opts.plot_rows, 4);
    /// ```
    #[must_use]
    pub fn from_env_for(stream: &impl IsTerminal) -> Self {
        let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
        let color = if var("NO_COLOR").is_some() {
            false
        } else if let Some(force) = var("CLICOLOR_FORCE") {
            force != "0"
        } else {
            stream.is_terminal()
        };
        Self {
            width: var("COLUMNS")
                .and_then(|c| c.parse().ok())
                .filter(|&w| w > 0)
                .unwrap_or(100),
            color,
            ascii: var("WAVESNAP_ASCII").is_some(),
            ..Self::default()
        }
    }
}

/// Draws all signals of a waveform.
///
/// ```
/// use wavesnap::render::{TermOptions, terminal};
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// let level = rec.int::<u16>("pump.level");
/// let state = rec.enumeration("pump.state", ["Idle", "Run"]);
/// for t in 0..12 {
///     rec.tick(t);
///     let running = t >= 3;
///     rec.set(on, running);
///     rec.set(level, if running { (t as u16 - 3).min(4) * 25 } else { 0 });
///     rec.set(state, if running { "Run" } else { "Idle" });
/// }
/// let opts = TermOptions { width: 60, plot_rows: 3, ..TermOptions::default() };
/// let text = terminal(&rec.finish(), &opts);
/// assert_eq!(text.lines().collect::<Vec<_>>(), [
///     "pump.on       1 ┤         ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "              0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
///     "",
///     "pump.level  100 ┤                  ⣀⣀⣀⡏⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉",
///     "             50 ┤               ⡖⠒⠒⠃",
///     "              0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠉⠁",
///     "",
///     "pump.state  Run ┤         ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "           Idle ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
///     "                └┬─────┬─────┬─────┬─────┬─────┬─────",
///     "tick             0     2     4     6     8     10",
/// ]);
/// ```
#[must_use]
pub fn terminal(waveform: &Waveform, opts: &TermOptions) -> String {
    term::waveform(waveform, opts).to_string()
}

/// Draws the differences between an accepted waveform (`old`) and a new one; `diff` must be
/// [`diff(old, new)`](crate::diff()).
///
/// Without colors, each differing signal shows the accepted and the new plot one above the
/// other, with `━` under the differing ticks. With [`TermOptions::color`], both are drawn in one
/// plot: accepted dim, new on top, red where it differs.
///
/// ```
/// use wavesnap::render::{TermOptions, terminal_diff};
/// use wavesnap::{Recorder, Timebase, diff};
///
/// fn record(start: u64) -> wavesnap::Waveform {
///     let mut rec = Recorder::new(Timebase::ticks());
///     let on = rec.bool("pump.on");
///     let level = rec.int::<u16>("pump.level");
///     let state = rec.enumeration("pump.state", ["Idle", "Run"]);
///     for t in 0..12 {
///         rec.tick(t);
///         let running = t >= start;
///         rec.set(on, running);
///         rec.set(level, if running { ((t - start) as u16).min(4) * 25 } else { 0 });
///         rec.set(state, if running { "Run" } else { "Idle" });
///     }
///     rec.finish()
/// }
/// let (old, new) = (record(3), record(5));
/// let opts = TermOptions { width: 60, plot_rows: 3, ..TermOptions::default() };
/// let text = terminal_diff(&old, &new, &diff(&old, &new), &opts);
/// assert_eq!(text.lines().collect::<Vec<_>>(), [
///     "pump.on    accepted    1 ┤      ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "                       0 ┤⠒⠒⠒⠒⠒⠒⠃",
///     "           new         1 ┤          ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "                       0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
///     "                                ━━━━",
///     "",
///     "pump.level accepted  100 ┤            ⣀⣀⡏⠉⠉⠉⠉⠉⠉⠉⠉⠉",
///     "                      50 ┤          ⡖⠒⠃",
///     "                       0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠁",
///     "           new       100 ┤                ⣀⣀⡏⠉⠉⠉⠉⠉",
///     "                      50 ┤              ⡖⠒⠃",
///     "                       0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠁",
///     "                                  ━━━━━━━━━━",
///     "",
///     "pump.state accepted  Run ┤      ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "                    Idle ┤⠒⠒⠒⠒⠒⠒⠃",
///     "           new       Run ┤          ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "                    Idle ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
///     "                                ━━━━",
///     "                         └┬───┬───┬───┬───┬───┬───",
///     "tick                      0   2   4   6   8   10",
/// ]);
/// ```
#[must_use]
pub fn terminal_diff(old: &Waveform, new: &Waveform, diff: &Diff, opts: &TermOptions) -> String {
    term::diff(old, new, diff, opts).to_string()
}

/// A terminal drawing in parts, for interactive views that scroll the plots but keep the time
/// axis in place, or that mark a time cursor. [`terminal`] and [`terminal_diff`] print it
/// whole: plots, axis, notes.
///
/// ```
/// use wavesnap::render::{TermOptions, draw};
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// let level = rec.int::<u8>("pump.level");
/// rec.tick(3);
/// rec.set(on, true);
/// rec.set(level, 7);
/// rec.tick(9);
/// let opts = TermOptions { width: 40, ..TermOptions::default() };
/// let drawing = draw(&rec.finish(), &opts);
///
/// // pump.on: 2 rows; pump.level: 1 row, as it only ever has one value.
/// assert_eq!(drawing.signals[0], ("pump.on".to_owned(), 0..2));
/// assert_eq!(drawing.signals[1], ("pump.level".to_owned(), 2..3));
/// assert_eq!(drawing.axis.len(), 2);
/// // Column `i` of the plots is character `plot_x + i` of a line; here 10 ticks at 2 columns each.
/// assert_eq!(drawing.columns[0], Tick(0)..Tick(1));
/// assert_eq!(drawing.columns[2], Tick(1)..Tick(2));
/// assert_eq!(drawing.shown, Tick(0)..Tick(10));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Drawing {
    /// What the waveform shows, above everything else.
    pub description: Option<String>,
    /// One line per marker or ruler, above the plots, aligned with them.
    pub lanes: Vec<String>,
    /// The plot lines of all signals, with blank lines between them; with ANSI colors if
    /// [`TermOptions::color`] is set.
    pub plots: Vec<String>,
    /// Each signal's path and its lines in [`plots`](Self::plots), top to bottom.
    pub signals: Vec<(String, Range<usize>)>,
    /// The time axis below the plots: marks, and tick numbers with the time unit.
    pub axis: Vec<String>,
    /// Lines below the axis: what is not shown (windowing), kind changes, a different end, other
    /// differences.
    pub notes: Vec<String>,
    /// The character column where plots start (after labels, tags and y labels).
    pub plot_x: usize,
    /// The ticks of each plot column: one tick, or a folded quiet stretch (`⋯`).
    pub columns: Vec<Range<Tick>>,
    /// All ticks that could be shown.
    pub full: Range<Tick>,
    /// The ticks shown, from the first to the last column.
    pub shown: Range<Tick>,
}

impl std::fmt::Display for Drawing {
    /// Description, lanes, plots, axis and notes, one line each.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let lines = self
            .description
            .iter()
            .chain(&self.lanes)
            .chain(&self.plots);
        for line in lines.chain(&self.axis).chain(&self.notes) {
            writeln!(f, "{line}")?;
        }
        Ok(())
    }
}

/// [`terminal`] in parts, see [`Drawing`].
#[must_use]
pub fn draw(waveform: &Waveform, opts: &TermOptions) -> Drawing {
    term::waveform(waveform, opts)
}

/// [`terminal_diff`] in parts, see [`Drawing`].
///
/// ```
/// use wavesnap::render::{TermOptions, draw_diff};
/// use wavesnap::{Recorder, Tick, Timebase, diff};
///
/// fn record(start: u64) -> wavesnap::Waveform {
///     let mut rec = Recorder::new(Timebase::ticks());
///     let on = rec.bool("pump.on");
///     let state = rec.enumeration("pump.state", ["Idle", "Run"]);
///     for t in 0..100 {
///         rec.tick(t);
///         rec.set(on, t >= start);
///         rec.set(state, "Idle");
///     }
///     rec.finish()
/// }
/// let (old, new) = (record(30), record(50));
/// let d = diff(&old, &new);
///
/// // Only differing signals by default; `context` adds the others.
/// let opts = TermOptions { width: 60, ..TermOptions::default() };
/// assert_eq!(draw_diff(&old, &new, &d, &opts).signals.len(), 1);
/// let opts = TermOptions { context: true, ..opts };
/// assert_eq!(draw_diff(&old, &new, &d, &opts).signals.len(), 2);
///
/// // `range` zooms in: here 10 ticks over the plot width.
/// let opts = TermOptions { range: Some(Tick(25)..Tick(35)), ..opts };
/// let drawing = draw_diff(&old, &new, &d, &opts);
/// assert_eq!(drawing.shown, Tick(25)..Tick(35));
/// ```
#[must_use]
pub fn draw_diff(old: &Waveform, new: &Waveform, diff: &Diff, opts: &TermOptions) -> Drawing {
    term::diff(old, new, diff, opts)
}

/// Draws all signals of a waveform as an SVG image: the same plots as [`terminal`], as vector
/// graphics. The output is deterministic, so it can be committed next to the snapshot.
///
/// ```
/// use wavesnap::render::svg;
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// rec.tick(3);
/// rec.set(on, true);
/// let image = svg(&rec.finish());
/// assert!(image.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
/// assert!(image.contains(">pump.on</text>"));
/// ```
#[must_use]
pub fn svg(waveform: &Waveform) -> String {
    svg::waveform(waveform)
}

/// Draws the differences between an accepted waveform (`old`) and a new one as an SVG image;
/// `diff` must be [`diff(old, new)`](crate::diff()). Accepted values are drawn thick and gray,
/// new ones on top, and the ticks where they differ are shaded red.
///
/// ```
/// use wavesnap::render::svg_diff;
/// use wavesnap::{Recorder, Timebase, diff};
///
/// fn record(start: u64) -> wavesnap::Waveform {
///     let mut rec = Recorder::new(Timebase::ticks());
///     let on = rec.bool("pump.on");
///     for t in 0..8 {
///         rec.tick(t);
///         rec.set(on, t >= start);
///     }
///     rec.finish()
/// }
/// let (old, new) = (record(3), record(5));
/// let image = svg_diff(&old, &new, &diff(&old, &new));
/// assert!(image.contains(r#"class="differs""#));
/// ```
#[must_use]
pub fn svg_diff(old: &Waveform, new: &Waveform, diff: &Diff) -> String {
    svg::diff(old, new, diff)
}
