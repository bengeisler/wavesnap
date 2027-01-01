//! Drawing recordings and diffs: for the terminal ([`terminal`], [`terminal_diff`]) and as files
//! ([`document`], [`document_diff`]).
//!
//! # Text
//!
//! A [representation](crate::Representation) that is [text](Output::Text) is a table, with notes below:
//!
//! ```text
//! @ [ms]  for [ms]    step   heater
//! 0       300         Idle   0
//! 300     800 → 1000  Fill   0
//! 1300    400         Drain  0 → 1
//! 1700    ■
//! ```
//!
//! - As a file, it is Markdown, and its differences are an HTML page.
//! - **Diffs:** rows are matched by their [key](crate::Cut), and cells that differ show the accepted
//!   and the new value. When a row starts is not compared: if one takes longer, all later ones start
//!   later. Rows that are gone have a `-` in front and are red, new ones a `+` and are green.
//! - `■` is the end of the recording. When it is is compared, unlike when a row starts.
//! - Below stand the signals that differ, unless the table shows all their values.
//! - The terminal shows at most 100 rows, and in a diff only those near a difference. It says how many
//!   it leaves out.
//!
//! # Drawings
//!
//! Curves are drawn as SVG images, or like this:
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
//! - **References** (see [`Plot::reference`](crate::Plot::reference)) are thin lines in the plot of the signal
//!   they belong to, which grows to include them. Their names are at the ends of the lines, and their values are
//!   labelled (up to 16). In a diff, the accepted and the new one are drawn if they differ. In the terminal they are
//!   dotted, and their names are below the plot if there is no room next to it.
//! - **Markers and rulers** stand below the plot of their signal, with lines from the curve (`●`) to a
//!   bracket: `├── press 50 ms ──┤`. A ruler between two signals is above all plots.
//!   - If one occurs several times, it says how often and how long: `7× 8 to 31 ms`.
//!   - `→` and `at least 50 ms`: the recording ends before it does. `←`: it began before.
//!   - Where brackets would be too close to each other, there are bars (`▄`) without lines.
//!   - In a diff, the accepted and the new one have a bracket each if they aren't the same. Those of signals
//!     that aren't shown, as they are the same, aren't shown either.
//! - **Time axis** at the bottom, with round tick numbers and the time unit.
//! - **Width:** if every tick fits, ticks get 1–4 columns each. Otherwise quiet stretches (no
//!   change in any shown signal) are folded to `⋯` on the axis, and if that's not enough,
//!   several ticks share a column, which then shows all of their values, so no short pulse can vanish. In a
//!   diff, a difference that is narrower than a column has a letter, and is shown once more below, but larger
//!   ([`TermOptions::close_ups`]). Of more than 20 000 ticks that can't be folded, a part is shown.
//! - **Diffs:** only differing signals. Accepted and new plot one above the other (tags
//!   `accepted`/`new`) on a shared y-axis, `━` under the ticks where they differ; with colors,
//!   both in one plot (where they differ, accepted red and new green). Below: which signals
//!   differ and where (`q: differs 110–130 ms`), and what else does: kinds, units, the end, log
//!   entries.
//! - **Log entries** have numbers above the plots, with a line through them, and are listed below the axis.
//! - **Very many messages** are an overview over time with sequence diagrams of what is unusual, see
//!   [`Sequence`](crate::Sequence#very-many-messages).
//!
//! Control characters (a snapshot file may contain them) are never printed: line breaks become
//! spaces, others `�`. Widths are counted in characters, so characters that take two columns in a
//! terminal, such as CJK, shift the rest of their line.

mod close_up;
mod diagram;
mod interactive;
mod layout;
mod log;
mod markers;
mod names;
mod plot;
pub(crate) use plot::{TimeLabels, value_text};
mod spans;
mod states;
mod summary;
pub(crate) use summary::largest_difference;
mod svg;
mod table;
mod term;
mod traffic;

use std::io::IsTerminal;
use std::ops::Range;

use crate::diff::Diff;
use crate::recording::Recording;
use crate::representation::Output;
use crate::time::Tick;
use crate::view::View;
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
        if view.output() == Output::Text {
            return Self::Text;
        }
        let rows = recordings.iter().flat_map(|w| view.lay_out(w));
        let mut blocks = rows.flat_map(|row| row.blocks).peekable();
        if blocks.peek().is_some() && blocks.all(|b| b.is_diagram()) {
            Self::Diagram
        } else {
            Self::Curves
        }
    }
}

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
    /// Use ANSI colors: where values differ, accepted ones are red and new ones green.
    pub color: bool,
    /// Use ASCII instead of Unicode block, box and braille characters.
    pub ascii: bool,
    /// Height of int and real plots in rows, 1 to 256. Each row has 4 levels (braille dots).
    pub plot_rows: usize,
    /// Show only these ticks, as wide as fits (zoomed in). `None`: all ticks. If they don't fit, quiet
    /// stretches are folded, or if that's not enough, several ticks share a column.
    pub range: Option<Range<Tick>>,
    /// Diffs: also show the signals that don't differ, for context. Tables: show all rows.
    pub context: bool,
    /// Diffs with [`color`](Self::color): accepted and new in one plot. Otherwise, and without
    /// colors, one above the other.
    pub overlay: bool,
    /// Diffs: below the plots, show the first place of each signal that is too narrow in them once more, but
    /// larger. Not if there is a [`range`](Self::range).
    pub close_ups: bool,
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
            close_ups: true,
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
    draw(recording, view, opts).to_string()
}

/// Draws the differences between an accepted recording (`old`) and a new one; `diff` must be
/// [`diff(old, new)`](crate::diff()).
///
/// Without colors, each differing signal shows the accepted and the new plot one above the
/// other, with `━` under the differing ticks. With [`TermOptions::color`], both curves are drawn in one
/// plot, red (accepted) and green (new) where they differ. States always have a strip for each. The lines below name
/// every difference, also those too small to see.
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
///     "pump.on: differs ticks 3–4",
///     "pump.level: differs ticks 4–8",
///     "pump.state: differs ticks 3–4",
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
    draw_diff(old, new, diff, view, opts).to_string()
}

/// A terminal drawing in parts, for interactive views that scroll the plots but keep the time
/// axis in place, or that mark a time cursor. [`terminal`] and [`terminal_diff`] print it
/// whole: title, lanes, plots, axis, notes, close-ups.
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
    /// Title, legend, lanes, plots, axis, notes and close-ups, one line each.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let lines = self
            .title
            .iter()
            .chain(&self.legend)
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
    old: &Recording,
    new: &Recording,
    diff: &Diff,
    view: &View,
    opts: &TermOptions,
) -> Drawing {
    if let Some(traffic) = Traffic::of(Some((old, diff)), new, view) {
        return traffic.terminal(opts);
    }
    match Kind::of(view, &[old, new]) {
        Kind::Text | Kind::Diagram => Grid::of_diff(old, new, diff, view).terminal(opts),
        Kind::Curves => term::diff(old, new, diff, view, opts),
    }
}

/// A picture as a file, from [`document`] or [`document_diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Document {
    /// The extension of the file: `svg`, `md` or `html`.
    pub extension: &'static str,
    /// The content of the file.
    pub text: String,
}

impl Document {
    fn new(extension: &'static str, text: String) -> Self {
        Self { extension, text }
    }
}

/// The picture of a recording for a file next to its snapshot: an SVG image of a
/// [drawing](Output::Drawing), Markdown of a [text](Output::Text).
///
/// Equal input gives identical text, so the file only changes when the picture does.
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
/// |---|---|---|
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

/// The differences between an accepted recording (`old`) and a new one, for a file; `diff` must be
/// [`diff(old, new)`](crate::diff()). An SVG image of a [drawing](Output::Drawing), an HTML page of a
/// [text](Output::Text), as Markdown has no colors.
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
/// let page = document_diff(&old, &new, &d, &View::of(Table::of(["pump.on"])));
/// assert_eq!(page.extension, "html");
/// assert!(page.text.contains("<del>3</del> <ins>5</ins>"));
/// ```
#[must_use]
pub fn document_diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> Document {
    if let Some(traffic) = Traffic::of(Some((old, diff)), new, view) {
        return traffic.image();
    }
    match Kind::of(view, &[old, new]) {
        Kind::Text => Document::new("html", Grid::of_diff(old, new, diff, view).html()),
        Kind::Diagram => Document::new("svg", Grid::of_diff(old, new, diff, view).svg()),
        Kind::Curves => Document::new("svg", svg::diff(old, new, diff, view)),
    }
}

/// What `cargo wavesnap report` needs to draw a recording, or how `new` differs from `old`, on its page: JSON with
/// rows of curves, their axes and texts, or a complete diagram or table.
///
/// It belongs to that page, so it can change with every version.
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
pub fn interactive(old: Option<&Recording>, new: &Recording, view: &View) -> String {
    match old {
        Some(old) => interactive::diff(old, new, &crate::diff(old, new), view),
        None => interactive::recording(new, view),
    }
}
