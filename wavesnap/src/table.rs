//! [`Table`]: a representation with a row per change.

use crate::recording::Recording;
use crate::representation::{Cut, Representation, Row, Section};
use crate::view::check_names;

/// Draws signals as a table, with a new row whenever one of them changes. It suits step sequences, state machines and
/// timers, where you care about the order of things and how long each one takes.
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__table.md"))]
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Recorder, Table, Timebase, View, assert_snapshot};
///
/// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
/// let step = rec.enumeration("step", ["Idle", "Fill", "Drain"]);
/// let (inlet, outlet) = (rec.bool("inlet"), rec.bool("outlet"));
/// for t in 0..120 {
///     rec.tick(t);
///     rec.set(step, if t < 20 { "Idle" } else if t < 70 { "Fill" } else { "Drain" });
///     rec.set(inlet, (20..70).contains(&t));
///     rec.set(outlet, t >= 72);
/// }
///
/// let view = View::of(Table::of(["step", "inlet", "outlet"]));
/// assert_snapshot("table", &rec.finish(), &view);
/// ```
///
/// `@` is when the row starts, `for` is how long it lasts, and `■` is the end of the recording. An empty cell has the same value
/// as the one above it.
///
/// Put the signal first that says where the process is, such as the step. If something changes, wavesnap uses it to find the
/// rows that belong together.
///
/// A signal with a [tolerance](crate::Recorder::tolerance) doesn't start a new row, because every small change would do so.
/// Instead, its cell has the value at the start of the row, a small curve, and the value at its end. Only if all signals have
/// a tolerance, each change starts a row.
///
/// If the recording has a [log](crate::Recorder::log), the last column shows its entries, each in the row in which it was logged.
///
/// If you need other rows or columns, write your own [`Representation`].
///
/// The test panics if the table names a signal that isn't recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    signals: Vec<Box<str>>,
}

impl Table {
    /// Shows these signals, one column each, in this order. The name of a group stands for all signals in it.
    #[must_use]
    pub fn of<S: AsRef<str>>(signals: impl IntoIterator<Item = S>) -> Self {
        Self {
            signals: signals.into_iter().map(|s| s.as_ref().into()).collect(),
        }
    }
}

/// Only the log, with a row for each entry.
#[derive(Debug)]
pub(crate) struct LogTable;

impl Representation for LogTable {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        let entries = recording.log().iter();
        let mut cuts: Vec<Cut> = entries.map(|e| Cut::new(e.tick, e.text.clone())).collect();
        cuts.dedup_by_key(|cut| cut.tick());
        cuts
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        // Not before the first one.
        if section.log().next().is_some() {
            row.start();
            row.after();
            row.log_entries();
        }
    }
}

impl Representation for Table {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        let signals = recording.expand(&self.signals);
        // Noise would start rows that the other recording doesn't have.
        let is_exact = |path: &&String| {
            (recording.lookup(path)).is_some_and(|id| recording.decl(id).tolerance.is_zero())
        };
        let exact: Vec<&String> = signals.iter().filter(is_exact).collect();
        if exact.is_empty() {
            recording.cuts_at_changes(&signals)
        } else {
            recording.cuts_at_changes(exact)
        }
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.start();
        row.duration();
        for signal in section.recording().expand(&self.signals) {
            row.value(&signal);
        }
        if !section.recording().log().is_empty() {
            row.log_entries();
        }
    }

    fn check(&self, recording: &Recording) -> Result<(), String> {
        check_names(recording, &self.signals)
    }
}
