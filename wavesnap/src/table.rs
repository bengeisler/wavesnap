//! [`Table`]: a representation with a row per change.

use crate::annotation::{Annotation, AnnotationKind, Edge};
use crate::recording::Recording;
use crate::representation::{Cut, Representation, Row, Section};
use crate::time::Tick;
use crate::view::{check_names, one_line};

/// Draws signals as a table, with a new row whenever one of them changes. It suits step sequences, state machines and
/// timers, where you care about the order of things and how long each one takes.
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__table.svg"))]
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    /// Signals and groups, in order; `None`: all signals.
    signals: Option<Vec<Box<str>>>,
    annotations: Vec<Annotation>,
}

impl Table {
    /// Shows all signals, in the order in which the test declares them.
    ///
    /// Put the one first that says where the process is, such as the step: wavesnap uses it to find the rows that belong
    /// together. If another one should be first, name them with [`of`](Self::of).
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// Shows these signals, one column each, in this order. The name of a group stands for all signals in it.
    #[must_use]
    pub fn of<S: AsRef<str>>(signals: impl IntoIterator<Item = S>) -> Self {
        Self {
            signals: Some(signals.into_iter().map(|s| s.as_ref().into()).collect()),
            annotations: Vec::new(),
        }
    }

    /// Measures the time from `from` to the next `to`, each time that it happens. A bracket covers the rows that it takes:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__table_ruler.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Edge, Recorder, Table, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
    /// let step = rec.enumeration("step", ["Idle", "Fill", "Heat", "Drain"]);
    /// for t in 0..120 {
    ///     rec.tick(t);
    ///     rec.set(step, match t {
    ///         0..20 => "Idle",
    ///         20..50 => "Fill",
    ///         50..90 => "Heat",
    ///         _ => "Drain",
    ///     });
    /// }
    ///
    /// let table = Table::of(["step"])
    ///     .ruler("ready to drain", Edge::becomes("step", "Fill"), Edge::becomes("step", "Drain"))
    ///     .marker("the valve opens", Edge::becomes("step", "Drain"));
    /// assert_snapshot("table_ruler", &rec.finish(), &View::of(table));
    /// ```
    ///
    /// The signals don't need a column. If something happens in the middle of a row, the bracket starts or ends there, and the
    /// time next to it is still exact. If it happens several times within one row, the bracket says how often, such as `12× 20 ms`.
    /// If `from` never happens, a line below the table says `not found: ready to drain`.
    ///
    /// Otherwise, it works as in a [plot](crate::Plot::ruler).
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn ruler(mut self, label: &str, from: Edge, to: Edge) -> Self {
        let label = one_line("label", label);
        self.annotations
            .push(Annotation::new(label, AnnotationKind::Ruler(from, to)));
        self
    }

    /// A [`ruler`](Self::ruler) that counts in the time that `signal` says, as in a [plot](crate::Plot::ruler_in).
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn ruler_in(mut self, signal: &str, label: &str, from: Edge, to: Edge) -> Self {
        let label = one_line("label", label);
        let ruler = Annotation::new(label, AnnotationKind::Ruler(from, to));
        self.annotations.push(ruler.in_unit(signal));
        self
    }

    /// Marks each time that `at` happens, and says what it means: next to the row that starts there, or in which it happens. See
    /// the example of [`ruler`](Self::ruler).
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn marker(mut self, label: &str, at: Edge) -> Self {
        let label = one_line("label", label);
        self.annotations
            .push(Annotation::new(label, AnnotationKind::Marker(at)));
        self
    }
}

impl Table {
    /// The paths of its signals, each once.
    fn paths(&self, recording: &Recording) -> Vec<String> {
        match &self.signals {
            Some(names) => recording.expand(names),
            None => (recording.signals().iter())
                .map(|decl| decl.path.to_string())
                .collect(),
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
        let signals = self.paths(recording);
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
        for signal in self.paths(section.recording()) {
            row.value(&signal);
        }
        if !section.recording().log().is_empty() {
            row.log_entries();
        }
        // They belong to the whole table.
        if section.start() == Tick(0) {
            row.annotations(&self.annotations);
        }
    }

    fn check(&self, recording: &Recording) -> Result<(), String> {
        check_names(recording, self.signals.iter().flatten())
    }
}

#[cfg(test)]
mod tests {
    use crate::render::document;
    use crate::{Recorder, Table, Timebase, View};

    #[test]
    fn all_signals() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (step, pump) = (rec.text("step"), rec.bool("station.pump"));
        for t in 0..4_u32 {
            rec.tick(t.into());
            rec.set(step, if t < 2 { "Fill" } else { "Drain" });
            rec.set(pump, t < 2);
        }
        let w = rec.finish();
        let all = document(&w, &View::of(Table::all()));
        let named = document(&w, &View::of(Table::of(["step", "station"])));
        assert_eq!(all, named);
        assert!(all.text.contains(">station.pump</text>"), "{}", all.text);
    }
}
