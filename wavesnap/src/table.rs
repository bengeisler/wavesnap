//! [`Table`]: a representation with a row per change.

use crate::recording::Recording;
use crate::representation::{Cut, Representation, Row, Section};
use crate::view::check_names;

/// A row for every change of these signals, for step sequences, state machines and timers.
///
/// As every change starts a row, a cell always holds exactly one value. In a picture of
/// differences, rows are compared by the value of the **first** signal, so name the one that tells
/// where the process is, such as the step.
///
/// ```
/// use wavesnap::render::{TermOptions, terminal};
/// use wavesnap::{Recorder, Table, Timebase, View};
///
/// let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(100)));
/// let step = rec.enumeration("step", ["Idle", "Fill", "Drain"]);
/// let (valve, level) = (rec.bool("valve"), rec.int::<u8>("level"));
/// for t in 0..12 {
///     rec.tick(t);
///     rec.set(step, if t < 2 { "Idle" } else if t < 7 { "Fill" } else { "Drain" });
///     rec.set(valve, (2..7).contains(&t));
///     rec.set(level, (t as u8).min(8));
/// }
/// let view = View::of(Table::of(["step", "valve"])).title("Fill and drain");
/// let text = terminal(&rec.finish(), &view, &TermOptions::default());
/// assert_eq!(text.lines().collect::<Vec<_>>(), [
///     "Fill and drain",
///     "@ [ms]  for [ms]  step   valve",
///     "0       200       Idle   0",
///     "200     500       Fill   1",
///     "700     500       Drain  0",
///     "1200    ■",
///     "not shown: level",
/// ]);
/// ```
///
/// The `■` stands for the end of the recording.
///
/// Naming a signal that isn't recorded panics when the table is used in a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    signals: Vec<Box<str>>,
}

impl Table {
    /// These signals, in this order. The name of a group stands for all its signals.
    #[must_use]
    pub fn of<S: AsRef<str>>(signals: impl IntoIterator<Item = S>) -> Self {
        Self {
            signals: signals.into_iter().map(|s| s.as_ref().into()).collect(),
        }
    }
}

impl Representation for Table {
    fn sections(&self, recording: &Recording) -> Vec<Cut> {
        recording.cuts_at_changes(&self.signals)
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        row.start();
        row.duration();
        for signal in section.recording().expand(&self.signals) {
            row.value(&signal);
        }
    }

    fn check(&self, recording: &Recording) -> Result<(), String> {
        check_names(recording, &self.signals)
    }
}
