//! Drawing recordings and diffs: as text for the terminal ([`terminal`], [`terminal_diff`]) and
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
//!     [`Scale::SymLog`](crate::Scale::SymLog) (labels at powers of ten). With
//!     [`Interpolation::Linear`](crate::Interpolation::Linear), straight lines join the values
//!     instead of steps;
//!   - bools: two levels, `0` and `1`;
//!   - enums: one level per variant, labelled with its name;
//!   - texts: one level per distinct text, in order of first appearance; labelled with the text
//!     if all texts are short, else `#0`, `#1`, … with one legend line per text below the plot.
//!
//!   Up to 8 levels get a row each; more share rows (4 levels per row, at most 32 rows), and with
//!   very many, only some are labelled. Undefined values (`x`) leave a gap. With
//!   [`TermOptions::ascii`], plots use `*`.
//! - **Guides** (see [`Plot::guide`](crate::Plot::guide)) are drawn as dotted lines in the
//!   plot of their target, which grows to include them, with their values labelled (up to 16) and
//!   their names below.
//! - **Title, markers and rulers** go above the plots: a line of text, then one lane per
//!   marker (`▼`) and ruler (`├── 50 ms ──┤`). A ruler's length is left out where it doesn't fit.
//! - **Time axis** at the bottom, with round tick numbers and the time unit.
//! - **Width:** if every tick fits, ticks get 1–4 columns each. Otherwise quiet stretches (no
//!   change in any shown signal) are folded to `⋯` on the axis, and if that's not enough, a
//!   window around the first difference is shown. A tick never gets less than one column, so
//!   no short pulse can vanish.
//! - **Diffs:** the [change list](crate::changes()), then the differing signals. Accepted and new plot
//!   one above the other (tags `accepted`/`new`) on a shared y-axis, `━` under the ticks where they
//!   differ; with colors, both in one plot (accepted dim, new red where it differs).
//! - **Log entries** of a plain view are listed below the axis, with their time.
//!
//! Control characters (a snapshot file may contain them) are never printed: line breaks become
//! spaces, others `�`. Widths are counted in characters, so characters that take two columns in a
//! terminal, such as CJK, shift the rest of their line.

mod layout;
mod plot;
pub(crate) use plot::{TimeLabels, kind_text, timebase_text, value_text};
mod svg;
mod term;

use std::io::IsTerminal;
use std::ops::Range;

use crate::diff::Diff;
use crate::recording::Recording;
use crate::time::Tick;
use crate::view::View;

/// How to draw for the terminal. Start from [`default`](Self::default) or
/// [`from_env`](Self::from_env) and change what you need; every field has a method of the same
/// name.
///
/// ```
/// use wavesnap::render::TermOptions;
///
/// let opts = TermOptions::default().width(60).color(true);
/// assert_eq!(opts.width, 60);
/// assert!(opts.color && !opts.ascii);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[allow(clippy::struct_excessive_bools, reason = "independent options")]
pub struct TermOptions {
    /// Line width in columns, labels included. Plots are at least 10 columns wide, however
    /// little room the labels leave, and notes and the title are never cut.
    pub width: usize,
    /// Use ANSI colors: accepted values dim, new values red where they differ.
    pub color: bool,
    /// Use ASCII instead of Unicode block, box and braille characters.
    pub ascii: bool,
    /// Height of int and real plots in rows, 1 to 256. Each row has 4 levels (braille dots).
    pub plot_rows: usize,
    /// Show only these ticks, as wide as fits (zoomed in). `None`: all ticks, with quiet
    /// stretches folded and, if that's not enough, a window around the first difference.
    pub range: Option<Range<Tick>>,
    /// Diffs: also show the signals that don't differ, for context.
    pub context: bool,
    /// Diffs with [`color`](Self::color): accepted and new in one plot. Otherwise, and without
    /// colors, one above the other.
    pub overlay: bool,
    /// Diffs: how many lines of the [change list](crate::changes()) to show. If there are more, the last
    /// one tells how many. With 0, the list isn't made.
    pub max_changes: usize,
}

impl Default for TermOptions {
    /// 100 columns, no colors, Unicode, plots 4 rows high, all ticks, only differing signals,
    /// overlay, 20 changes.
    fn default() -> Self {
        Self {
            width: 100,
            color: false,
            ascii: false,
            plot_rows: 4,
            range: None,
            context: false,
            overlay: true,
            max_changes: 20,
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

    /// Sets [`width`](Self#structfield.width).
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.width = width;
        self
    }

    /// Sets [`color`](Self#structfield.color).
    #[must_use]
    pub fn color(mut self, color: bool) -> Self {
        self.color = color;
        self
    }

    /// Sets [`ascii`](Self#structfield.ascii).
    #[must_use]
    pub fn ascii(mut self, ascii: bool) -> Self {
        self.ascii = ascii;
        self
    }

    /// Sets [`plot_rows`](Self#structfield.plot_rows).
    #[must_use]
    pub fn plot_rows(mut self, plot_rows: usize) -> Self {
        self.plot_rows = plot_rows;
        self
    }

    /// Sets [`max_changes`](Self#structfield.max_changes); `usize::MAX` shows all.
    #[must_use]
    pub fn max_changes(mut self, max_changes: usize) -> Self {
        self.max_changes = max_changes;
        self
    }

    /// Sets [`range`](Self#structfield.range): a range of ticks, or `None` for all.
    ///
    /// ```
    /// use wavesnap::Tick;
    /// use wavesnap::render::TermOptions;
    ///
    /// let opts = TermOptions::default().range(Tick(25)..Tick(35));
    /// assert_eq!(opts.range, Some(Tick(25)..Tick(35)));
    /// assert_eq!(opts.range(None).range, None);
    /// ```
    #[must_use]
    pub fn range(mut self, range: impl Into<Option<Range<Tick>>>) -> Self {
        self.range = range.into();
        self
    }

    /// Sets [`context`](Self#structfield.context).
    #[must_use]
    pub fn context(mut self, context: bool) -> Self {
        self.context = context;
        self
    }

    /// Sets [`overlay`](Self#structfield.overlay).
    #[must_use]
    pub fn overlay(mut self, overlay: bool) -> Self {
        self.overlay = overlay;
        self
    }
}

/// Draws a recording as `view` says.
///
/// ```
/// use wavesnap::render::{TermOptions, terminal};
/// use wavesnap::{Recorder, Timebase, View};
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
/// let opts = TermOptions::default().width(60).plot_rows(3);
/// let text = terminal(&rec.finish(), &View::default(), &opts);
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
pub fn terminal(recording: &Recording, view: &View, opts: &TermOptions) -> String {
    term::recording(recording, view, opts).to_string()
}

/// Draws the differences between an accepted recording (`old`) and a new one; `diff` must be
/// [`diff(old, new)`](crate::diff()).
///
/// First comes the [change list](crate::changes()). Without colors, each differing signal shows the accepted and the new plot one above the
/// other, with `━` under the differing ticks. With [`TermOptions::color`], both are drawn in one
/// plot: accepted dim, new on top, red where it differs.
///
/// ```
/// use wavesnap::render::{TermOptions, terminal_diff};
/// use wavesnap::{Recorder, Timebase, View, diff};
///
/// fn record(start: u64) -> wavesnap::Recording {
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
/// let opts = TermOptions::default().width(60).plot_rows(3);
/// let text = terminal_diff(&old, &new, &diff(&old, &new), &View::default(), &opts);
/// assert_eq!(text.lines().collect::<Vec<_>>(), [
///     "2 ticks later: pump.on from tick 3; pump.level from tick 4; pump.state from tick 3",
///     "",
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
pub fn terminal_diff(
    old: &Recording,
    new: &Recording,
    diff: &Diff,
    view: &View,
    opts: &TermOptions,
) -> String {
    term::diff(old, new, diff, view, opts).to_string()
}

/// A terminal drawing in parts, for interactive views that scroll the plots but keep the time
/// axis in place, or that mark a time cursor. [`terminal`] and [`terminal_diff`] print it
/// whole: changes, title, lanes, plots, axis, notes.
///
/// ```
/// use wavesnap::render::{TermOptions, draw};
/// use wavesnap::{Recorder, Tick, Timebase, View};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// let level = rec.int::<u8>("pump.level");
/// rec.tick(3);
/// rec.set(on, true);
/// rec.set(level, 7);
/// rec.tick(9);
/// let opts = TermOptions::default().width(40);
/// let drawing = draw(&rec.finish(), &View::default(), &opts);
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
    /// What changed, from [`changes`](crate::changes()), above everything else. Empty in plain views.
    pub changes: Vec<String>,
    /// The title of the view.
    pub title: Option<String>,
    /// One line per marker or ruler, above the plots, aligned with them.
    pub lanes: Vec<String>,
    /// The plot lines of all signals, with blank lines between them; with ANSI colors if
    /// [`TermOptions::color`] is set.
    pub plots: Vec<String>,
    /// Each signal's path and its lines in [`plots`](Self::plots), top to bottom.
    pub signals: Vec<(String, Range<usize>)>,
    /// The time axis below the plots: marks, and tick numbers with the time unit.
    pub axis: Vec<String>,
    /// Lines below the axis: what is not shown, the log (not in diffs), the legend.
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
    /// The changes and a blank line, then title, lanes, plots, axis and notes, one line each.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for change in &self.changes {
            writeln!(f, "{change}")?;
        }
        let more = !self.plots.is_empty() || !self.notes.is_empty();
        if more && !self.changes.is_empty() {
            writeln!(f)?;
        }
        let lines = self.title.iter().chain(&self.lanes).chain(&self.plots);
        for line in lines.chain(&self.axis).chain(&self.notes) {
            writeln!(f, "{line}")?;
        }
        Ok(())
    }
}

/// [`terminal`] in parts, see [`Drawing`].
#[must_use]
pub fn draw(recording: &Recording, view: &View, opts: &TermOptions) -> Drawing {
    term::recording(recording, view, opts)
}

/// [`terminal_diff`] in parts, see [`Drawing`].
///
/// ```
/// use wavesnap::render::{TermOptions, draw_diff};
/// use wavesnap::{Recorder, Tick, Timebase, View, diff};
///
/// fn record(start: u64) -> wavesnap::Recording {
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
/// let (d, view) = (diff(&old, &new), View::default());
///
/// // Only differing signals by default; `context` adds the others.
/// let opts = TermOptions::default().width(60);
/// assert_eq!(draw_diff(&old, &new, &d, &view, &opts).signals.len(), 1);
/// let opts = opts.context(true);
/// assert_eq!(draw_diff(&old, &new, &d, &view, &opts).signals.len(), 2);
///
/// // `range` zooms in: here 10 ticks over the plot width.
/// let opts = opts.range(Tick(25)..Tick(35));
/// let drawing = draw_diff(&old, &new, &d, &view, &opts);
/// assert_eq!(drawing.shown, Tick(25)..Tick(35));
/// ```
#[must_use]
pub fn draw_diff(
    old: &Recording,
    new: &Recording,
    diff: &Diff,
    view: &View,
    opts: &TermOptions,
) -> Drawing {
    term::diff(old, new, diff, view, opts)
}

/// Draws a recording as an SVG image: the same plots as [`terminal`], as vector
/// graphics. The output is deterministic, so it can be committed next to the snapshot.
///
/// ```
/// use wavesnap::render::svg;
/// use wavesnap::{Recorder, Timebase, View};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// rec.tick(3);
/// rec.set(on, true);
/// let image = svg(&rec.finish(), &View::default());
/// assert!(image.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
/// assert!(image.contains(">pump.on</text>"));
/// ```
#[must_use]
pub fn svg(recording: &Recording, view: &View) -> String {
    svg::recording(recording, view)
}

/// Draws the differences between an accepted recording (`old`) and a new one as an SVG image;
/// `diff` must be [`diff(old, new)`](crate::diff()). Accepted values are drawn thick and gray,
/// new ones on top, and the ticks where they differ are shaded red.
///
/// ```
/// use wavesnap::render::svg_diff;
/// use wavesnap::{Recorder, Timebase, View, diff};
///
/// fn record(start: u64) -> wavesnap::Recording {
///     let mut rec = Recorder::new(Timebase::ticks());
///     let on = rec.bool("pump.on");
///     for t in 0..8 {
///         rec.tick(t);
///         rec.set(on, t >= start);
///     }
///     rec.finish()
/// }
/// let (old, new) = (record(3), record(5));
/// let image = svg_diff(&old, &new, &diff(&old, &new), &View::default());
/// assert!(image.contains(r#"class="differs""#));
/// ```
#[must_use]
pub fn svg_diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> String {
    svg::diff(old, new, diff, view)
}
