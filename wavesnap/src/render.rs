//! Draws recordings and their differences, in the terminal and as files.
//!
//! [`assert_snapshot`](crate::assert_snapshot) and `cargo wavesnap` do this for you. You only need these functions if you
//! want to print a recording yourself, or to make pictures for something else.
//!
//! | | A recording | The differences between two |
//! |---|---|---|
//! | as text for the terminal | [`terminal`] | [`terminal_diff`] |
//! | as a file: an SVG image, or Markdown for a table | [`document`] | [`document_diff`] |
//!
//! The rest of this page explains how to read what they draw.
//!
//! # Curves
//!
//! This is a recording in the terminal:
//!
//! ```text
//! pump.on      1 ┤         ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒
//!              0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃
//!
//! pump.level 100 ┤                  ⣀⣀⣀⡏⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉
//!             50 ┤               ⡖⠒⠒⠃
//!              0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠉⠁
//!
//! pump.state      │░ Idle ░│░░░░░░░░░░ Run ░░░░░░░░░░░
//!                └┬─────┬─────┬─────┬─────┬─────┬─────
//! tick            0     2     4     6     8     10
//! ```
//!
//! - Bools and numbers are lines. If a signal has no value, the line has a gap.
//! - States and texts are boxes with their names. A name that is too long is `#0`, `#1` and so on, with its text below. If
//!   the states change so often that there is no room for the names, they are at the y-axis instead.
//! - [References](crate::Plot::reference) are thin lines with their names at the end. In the terminal they are dotted.
//! - [Markers and rulers](crate::Plot::ruler) are below the plot of their signal. Each ruler has its time in it, or below it
//!   if it is too short. An arrow (`→`) and `at least 50 ms` mean that the recording ends before the ruler does. If there
//!   are too many, they become bars (`▄`).
//! - [Log entries](crate::Recorder::log) have numbers above the plots, and their texts are below the time.
//! - Signals that aren't drawn are listed at the bottom.
//!
//! # Differences
//!
//! Without colors, the accepted recording is above the new one. The bar (`━`) marks the time in which they differ:
//!
//! ```text
//! pump.on accepted 1 ┤      ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒
//!                  0 ┤⠒⠒⠒⠒⠒⠒⠃
//!         new      1 ┤          ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒
//!                  0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃
//!                           ━━━━
//!                    └┬───┬───┬───┬───┬───┬───
//! tick                0   2   4   6   8   10
//! ```
//!
//! The bar `━` marks where the test fails. If you can't see a difference in the curves, as it is too small or too short, a line
//! below names the signal, the times, and by how much it differs.
//!
//! With colors, and in images, both are in the same plot: what was accepted is red, what is new is green, and what is the
//! same is gray. The background is colored where the test fails. A blue band is the
//! [tolerance](crate::Recorder::tolerance).
//!
//! Only signals that differ are drawn. If nothing but the log or the messages differ, you see all signals, so that you know
//! what was going on.
//!
//! # XY plots
//!
//! [`XyPlot`](crate::XyPlot) explains them.
//!
//! # Long recordings
//!
//! If a recording is too long for the width, wavesnap first folds the times in which nothing happens. They are a `⋯` on the
//! time axis. If that isn't enough, several ticks share a column. It then shows all of their values, so that even the
//! shortest pulse is visible.
//!
//! A difference that is too small to see is drawn a second time below, but larger. A letter shows where it belongs.
//!
//! # Tables
//!
//! ```text
//! @ [ms]  for [ms]    step   heater
//! 0       300         Idle   0
//! 300     800 → 1000  Fill   0
//! 1300    400         Drain  0 → 1
//! 1700    ■
//! ```
//!
//! - `@` is when a row starts, `for` is how long it lasts, and `■` is the end of the recording.
//! - If a value differs, you see the accepted and the new one: `800 → 1000`. In files, they are red and green.
//! - A row that is gone has a `-` in front, and a new one has a `+`.
//! - If one step takes longer, all later rows start later. That isn't marked, because it isn't the cause.
//! - The terminal shows at most 100 rows, and of differences only the rows near them. It says how many it leaves out.
//!
//! As a file, a table is Markdown, and its differences are an image, because Markdown has no colors.
//!
//! # Sequence diagrams
//!
//! [`SequenceDiagram`](crate::SequenceDiagram) explains them, also those with thousands of messages.
//!
//! # Special characters
//!
//! Control characters are never printed. A line break becomes a space, and others become `�`. Characters that take up two
//! columns in the terminal, such as Chinese ones, shift the rest of their line.

mod beside;
mod close_up;
mod diagram;
mod difference;
mod interactive;
mod layout;
mod log;
mod markers;
mod names;
mod path;
mod pictures;
mod plot;
mod sides;
pub(crate) use plot::{TimeLabels, value_text};
mod spans;
mod states;
mod summary;
pub(crate) use summary::largest_difference;
mod svg;
mod table;
mod term;
mod traffic;
mod way;
mod x_axis;

use std::fmt::Write as _;
use std::io::IsTerminal;
use std::ops::Range;

use crate::diff::Diff;
use crate::recording::Recording;
use crate::representation::{Block, Output};
pub use crate::runtime::document_pair;
use crate::time::Tick;
use crate::view::View;
use sides::Sides;
use table::Grid;
use traffic::Traffic;

/// The three kinds of pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    /// Messages as arrows.
    Diagram,
    Curves,
}

impl Kind {
    fn of(view: &View, recordings: &[&Recording]) -> Self {
        if view.output() == Output::Table {
            return Self::Text;
        }
        let rows = recordings.iter().flat_map(|w| view.lay_out(w));
        let blocks: Vec<Block> = rows.flat_map(|row| row.blocks).collect();
        let has_curves = blocks.iter().any(Block::is_curve);
        if !has_curves && blocks.iter().any(Block::is_diagram) {
            Self::Diagram
        } else {
            Self::Curves
        }
    }
}

/// How to draw in the terminal. Start with [`default`](Self::default), or with [`from_env`](Self::from_env), which looks at
/// your terminal, and change what you need:
///
/// ```
/// use wavesnap::render::TermOptions;
///
/// let options = TermOptions::default().width(60).color(true);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[allow(clippy::struct_excessive_bools, reason = "independent options")]
pub struct TermOptions {
    /// How many characters a line has. Titles and the texts below the plots can be longer, as they are never cut off.
    pub width: usize,
    /// Whether to use colors.
    pub color: bool,
    /// Whether to use only ASCII characters, for terminals that can't show others.
    pub ascii: bool,
    /// How many rows the plot of a number has, from 1 to 256.
    pub plot_rows: usize,
    /// Which ticks to show, to zoom in. `None` shows all of them, see [long recordings](self#long-recordings).
    pub range: Option<Range<Tick>>,
    /// Whether to show also what is the same when drawing differences: the other signals, and all rows of a table.
    pub context: bool,
    /// Whether the accepted and the new recording are in the same plot. This needs [`color`](Self::color).
    pub overlay: bool,
    /// Whether to draw a difference that is too small to see a second time, but larger. This doesn't apply if there is a
    /// [`range`](Self::range).
    pub close_ups: bool,
    /// What the recordings are called. It comes from the view.
    pub(crate) sides: Sides,
}

impl Default for TermOptions {
    /// A width of 100 characters, no colors, 4 rows for numbers, and only the signals that differ.
    fn default() -> Self {
        Self {
            width: 100,
            color: false,
            ascii: false,
            plot_rows: 4,
            range: None,
            context: false,
            overlay: true,
            close_ups: true,
            sides: Sides::default(),
        }
    }
}

impl TermOptions {
    /// The options that suit your terminal, for printing to stderr. Failing tests use these.
    ///
    /// ```
    /// let opts = wavesnap::render::TermOptions::from_env();
    /// assert!(opts.width > 0);
    /// ```
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_env_for(&std::io::stderr())
    }

    /// The options that suit `stream`. They depend on these environment variables:
    ///
    /// - `COLUMNS` is the width. Without it, the width is 100.
    /// - `NO_COLOR` turns colors off, and `CLICOLOR_FORCE=1` turns them on. Without them, there are colors if `stream` is a
    ///   terminal.
    /// - `WAVESNAP_ASCII=1` uses only ASCII characters.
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

    /// Sets [`close_ups`](Self#structfield.close_ups).
    #[must_use]
    pub fn close_ups(mut self, close_ups: bool) -> Self {
        self.close_ups = close_ups;
        self
    }
}

/// Draws a recording in the terminal, as `view` says. The [page above](self) explains how to read it.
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
///     "pump.on      1 ┤         ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "             0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
///     "",
///     "pump.level 100 ┤                  ⣀⣀⣀⡏⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉",
///     "            50 ┤               ⡖⠒⠒⠃",
///     "             0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠉⠁",
///     "",
///     "pump.state      │░ Idle ░│░░░░░░░░░░ Run ░░░░░░░░░░░",
///     "               └┬─────┬─────┬─────┬─────┬─────┬─────",
///     "tick            0     2     4     6     8     10",
/// ]);
/// ```
#[must_use]
pub fn terminal(recording: &Recording, view: &View, opts: &TermOptions) -> String {
    below_each_other(view, |picture| draw(recording, picture, opts))
}

/// All pictures of a view. What is the same for all of them is only above the first one.
fn below_each_other(view: &View, draw: impl Fn(&View) -> Drawing) -> String {
    let mut out = String::new();
    for (name, picture) in view.pictures() {
        match name {
            None => out += &draw(&picture).to_string(),
            Some(name) => {
                let _ = write!(out, "\n{name}\n{}", draw(&picture.below_another()));
            }
        }
    }
    out
}

/// Draws the differences between two recordings in the terminal. `diff` has to be the result of
/// [`diff(expected, actual)`](crate::diff()). The [page above](self#differences) explains how to read it.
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
///     "pump.on    accepted   1 ┤      ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "                      0 ┤⠒⠒⠒⠒⠒⠒⠃",
///     "           new        1 ┤          ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "                      0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
///     "                               ━━━━",
///     "",
///     "pump.level accepted 100 ┤            ⣀⣀⡏⠉⠉⠉⠉⠉⠉⠉⠉⠉",
///     "                     50 ┤          ⡖⠒⠃",
///     "                      0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠁",
///     "           new      100 ┤                ⣀⣀⡏⠉⠉⠉⠉⠉",
///     "                     50 ┤              ⡖⠒⠃",
///     "                      0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⡏⠉⠁",
///     "                                 ━━━━━━━━━━",
///     "",
///     "pump.state accepted      │Idle░│░░░░░░ Run ░░░░░░",
///     "           new           │░ Idle ░░│░░░░ Run ░░░░",
///     "                               ━━━━",
///     "                        └┬───┬───┬───┬───┬───┬───",
///     "tick                     0   2   4   6   8   10",
/// ]);
/// ```
#[must_use]
pub fn terminal_diff(
    expected: &Recording,
    actual: &Recording,
    diff: &Diff,
    view: &View,
    opts: &TermOptions,
) -> String {
    below_each_other(view, |picture| {
        draw_diff(expected, actual, diff, picture, opts)
    })
}

/// The same as [`terminal`] or [`terminal_diff`], but in parts. This is for programs that scroll through the plots or have a
/// cursor, such as `cargo wavesnap review`. If a view has [several pictures](View::also), it is the first one.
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
    /// The title of the view, above everything else.
    pub title: Option<String>,
    /// What the [abbreviations](crate::View::abbreviate) stand for.
    pub legend: Vec<String>,
    /// Signals over other signals, see [`XyPlot`](crate::XyPlot).
    pub paths: Vec<String>,
    /// Rulers between two signals, then the numbers of log entries, above the plots and aligned with them.
    /// The headings of a table.
    pub lanes: Vec<String>,
    /// The rows of a table, or the plot lines of all signals, with blank lines between them; with ANSI colors if
    /// [`TermOptions::color`] is set.
    pub plots: Vec<String>,
    /// Each signal's path and its lines in [`plots`](Self::plots), top to bottom. In an overview of very many
    /// messages, the names of the curves.
    pub signals: Vec<(String, Range<usize>)>,
    /// The time axis below the plots: marks, and tick numbers with the time unit.
    pub axis: Vec<String>,
    /// Below the notes, the places that are too narrow in the plots, each with its own axis, see
    /// [`TermOptions::close_ups`]. In an overview of very many messages, always the sequence diagrams of what
    /// is unusual.
    pub close_ups: Vec<String>,
    /// Lines at the bottom: the log, and what is not shown, or in diffs, everything that differs; then the
    /// legend. With ANSI colors like the plots.
    pub notes: Vec<String>,
    /// The character column where plots start (after labels, tags and y labels).
    pub plot_x: usize,
    /// The ticks of each plot column: one or more ticks, or a folded quiet stretch (`⋯`).
    pub columns: Vec<Range<Tick>>,
    /// All ticks that could be shown.
    pub full: Range<Tick>,
    /// The ticks shown, from the first to the last column.
    pub shown: Range<Tick>,
}

impl std::fmt::Display for Drawing {
    /// Title, legend, paths, lanes, plots, axis, notes and close-ups, one line each.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let lines = self
            .title
            .iter()
            .chain(&self.legend)
            .chain(&self.paths)
            .chain(&self.lanes)
            .chain(&self.plots);
        for line in lines
            .chain(&self.axis)
            .chain(&self.notes)
            .chain(&self.close_ups)
        {
            writeln!(f, "{line}")?;
        }
        Ok(())
    }
}

/// [`terminal`] in parts, see [`Drawing`].
#[must_use]
pub fn draw(recording: &Recording, view: &View, opts: &TermOptions) -> Drawing {
    if let Some(traffic) = Traffic::of(None, recording, view) {
        return traffic.terminal(opts);
    }
    match Kind::of(view, &[recording]) {
        Kind::Text | Kind::Diagram => Grid::of_recording(recording, view).terminal(opts),
        Kind::Curves => term::recording(recording, view, opts),
    }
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
    expected: &Recording,
    actual: &Recording,
    diff: &Diff,
    view: &View,
    opts: &TermOptions,
) -> Drawing {
    let opts = &TermOptions {
        sides: Sides::of(view),
        ..opts.clone()
    };
    let diff = &pictures::own(expected, actual, diff, view);
    if let Some(traffic) = Traffic::of(Some((expected, diff)), actual, view) {
        return traffic.terminal(opts);
    }
    match Kind::of(view, &[expected, actual]) {
        Kind::Text | Kind::Diagram => {
            Grid::of_diff(expected.original(), actual.original(), diff, view).terminal(opts)
        }
        Kind::Curves => term::diff(expected, actual, diff, view, opts),
    }
}

/// The content of a file, from [`document`] or [`document_diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Document {
    /// What the name of the file should end with: `svg` or `md`.
    pub extension: &'static str,
    /// What should be in the file.
    pub text: String,
}

impl Document {
    fn new(extension: &'static str, text: String) -> Self {
        Self { extension, text }
    }
}

/// Draws a recording for a file: an SVG image of curves and sequence diagrams, or Markdown of a table. These are the files
/// next to an accepted recording.
///
/// If the view has [several pictures](View::also), this is the first one. For the others, use [`View::pictures`].
///
/// ```
/// use wavesnap::render::document;
/// use wavesnap::{Recorder, Table, Timebase, View};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// rec.set(on, false);
/// rec.tick(3);
/// rec.set(on, true);
/// let recording = rec.finish();
///
/// let image = document(&recording, &View::default());
/// assert_eq!(image.extension, "svg");
/// assert!(image.text.contains(">pump.on</text>"));
///
/// let table = document(&recording, &View::of(Table::of(["pump.on"])));
/// assert_eq!(table.extension, "md");
/// assert_eq!(table.text, "\
/// <!-- written by wavesnap -->
///
/// | @ \\[tick\\] | for \\[tick\\] | pump.on |
/// |---:|---:|---|
/// | 0 | 3 | 0 |
/// | 3 | 1 | 1 |
/// | 4 | ■ |  |
/// ");
/// ```
#[must_use]
pub fn document(recording: &Recording, view: &View) -> Document {
    if let Some(traffic) = Traffic::of(None, recording, view) {
        return traffic.image();
    }
    match Kind::of(view, &[recording]) {
        Kind::Text => Document::new("md", Grid::of_recording(recording, view).markdown()),
        Kind::Diagram => Document::new("svg", Grid::of_recording(recording, view).svg()),
        Kind::Curves => Document::new("svg", svg::recording(recording, view)),
    }
}

/// Whether this file starts like those of [`document`]. A Markdown file next to a snapshot may be
/// someone's notes. For `cargo wavesnap`.
#[doc(hidden)]
#[must_use]
pub fn is_document(text: &str) -> bool {
    text.starts_with(table::MARKDOWN_START) || text.starts_with(svg::SVG_START)
}

/// Whether an image of [`document`] shows another recording. `false` if it doesn't say so.
pub(crate) fn shows_another(image: &str, recording: &Recording) -> bool {
    svg::mark_of(image).is_some_and(|mark| mark != crate::review::mark(recording))
}

/// Draws the differences between two recordings for a file. This is always an SVG image, also for a table. `diff` has to be the
/// result of [`diff(expected, actual)`](crate::diff()).
///
/// As with [`document`], it is the first picture of a view.
///
/// ```
/// use wavesnap::render::document_diff;
/// use wavesnap::{Recorder, Table, Timebase, View, diff};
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
/// let d = diff(&old, &new);
///
/// let image = document_diff(&old, &new, &d, &View::default());
/// assert_eq!(image.extension, "svg");
/// assert!(image.text.contains(r#"class="differs""#));
///
/// let table = document_diff(&old, &new, &d, &View::of(Table::of(["pump.on"])));
/// assert_eq!(table.extension, "svg");
/// assert!(table.text.contains("struck"));
/// ```
#[must_use]
pub fn document_diff(
    expected: &Recording,
    actual: &Recording,
    diff: &Diff,
    view: &View,
) -> Document {
    let diff = &pictures::own(expected, actual, diff, view);
    if let Some(traffic) = Traffic::of(Some((expected, diff)), actual, view) {
        return traffic.image();
    }
    match Kind::of(view, &[expected, actual]) {
        Kind::Text => Document::new(
            "svg",
            Grid::of_diff(expected.original(), actual.original(), diff, view).table_svg(),
        ),
        Kind::Diagram => Document::new(
            "svg",
            Grid::of_diff(expected.original(), actual.original(), diff, view).svg(),
        ),
        Kind::Curves => Document::new("svg", svg::diff(expected, actual, diff, view)),
    }
}

/// The picture of two recordings that agree. A table is Markdown then, as it needs no colors.
#[doc(hidden)]
pub(crate) fn document_agreeing(
    expected: &Recording,
    actual: &Recording,
    diff: &Diff,
    view: &View,
) -> Document {
    match Kind::of(view, &[expected, actual]) {
        Kind::Text => {
            let diff = &pictures::own(expected, actual, diff, view);
            let grid = Grid::of_diff(expected.original(), actual.original(), diff, view);
            Document::new("md", grid.markdown())
        }
        _ => document_diff(expected, actual, diff, view),
    }
}

/// The data for the web page of `cargo wavesnap report`, as JSON. Don't use it for anything else, because it can change with
/// every version.
///
/// ```
/// use wavesnap::render::interactive;
/// use wavesnap::{Recorder, Timebase, View};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// rec.set(on, true);
/// let json = interactive(None, &rec.finish(), &View::default());
/// assert!(json.contains(r#""name":"pump.on""#));
/// ```
#[must_use]
pub fn interactive(expected: Option<&Recording>, actual: &Recording, view: &View) -> String {
    match expected {
        Some(expected) => {
            let diff = crate::diff(expected, actual);
            let own = pictures::own(expected, actual, &diff, view);
            interactive::diff(expected, actual, &own, view)
        }
        None => interactive::recording(actual, view),
    }
}
