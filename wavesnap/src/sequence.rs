//! [`Sequence`]: a representation with an arrow per message.

use crate::recording::{Event, Message, Recording};
use crate::representation::{Output, Representation, Row, Section};

/// A sequence diagram, for communication and handshakes: an arrow per message between its sender and
/// receiver, from top to bottom.
///
/// The arrows have equal distances, whatever the time between them. Next to them stands when a message
/// was sent (`@`), and how long after the one before (`Δ`). In a picture of differences, only the latter is compared:
/// if one message is late, so are all that follow. The lines of the participants end where the recording does.
///
/// Fields stand above the arrow, in as many lines as they need. [Log](crate::Recorder::log) entries stand
/// between the messages, across all participants.
///
/// ```
/// use wavesnap::render::{TermOptions, terminal};
/// use wavesnap::{Recorder, Sequence, Timebase, View};
///
/// let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(10)));
/// rec.tick(30);
/// rec.message_with("plc", "valve", "open", &80_u8, |s, position| {
///     s.field("position", *position).unit("%");
/// });
/// rec.tick(90);
/// rec.message("valve", "plc", "opened");
///
/// let view = View::of(Sequence::of(["plc", "valve"]));
/// let text = terminal(&rec.finish(), &view, &TermOptions::default().width(50));
/// assert_eq!(text.lines().collect::<Vec<_>>(), [
///     "@ [ms]  Δ [ms]   plc                    valve",
///     "300     300       │  open  position 80 %  │",
///     "                  │──────────────────────►│",
///     "900     600       │        opened         │",
///     "                  │◄──────────────────────│",
///     "910     10        ┴                       ┴",
/// ]);
/// ```
///
/// Naming a participant that has no messages panics when the diagram is used in a test.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sequence {
    /// In order; `None`: all.
    participants: Option<Vec<Box<str>>>,
}

impl Sequence {
    /// All participants, in the order of their first message.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// The messages between these participants, from left to right. How many others there are is said
    /// below.
    #[must_use]
    pub fn of<S: AsRef<str>>(participants: impl IntoIterator<Item = S>) -> Self {
        Self {
            participants: Some(
                participants
                    .into_iter()
                    .map(|s| s.as_ref().into())
                    .collect(),
            ),
        }
    }

    fn names(&self, recording: &Recording) -> Vec<Box<str>> {
        if let Some(names) = &self.participants {
            return names.clone();
        }
        let mut names: Vec<Box<str>> = Vec::new();
        for Message { from, to, .. } in recording.messages() {
            for name in [from, to] {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
        names
    }
}

impl Representation for Sequence {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        let names = self.names(section.recording());
        row.participants(&names);
        let mut entries = 0..;
        let mut empty = true;
        for event in section.recording().events() {
            // Counted before those of other sections are left out.
            let position = match event {
                Event::Message(i, _) => i,
                Event::Log(_) => entries.next().expect("endless"),
            };
            if !(section.start()..section.end()).contains(&event.tick()) {
                continue;
            }
            if let Event::Message(_, m) = event
                && !(names.contains(&m.from) && names.contains(&m.to))
            {
                continue;
            }
            if std::mem::take(&mut empty) {
                row.start();
                row.after();
            }
            match event {
                Event::Message(..) => row.arrow(position),
                Event::Log(_) => row.log(position),
            }
        }
    }

    fn check(&self, recording: &Recording) -> Result<(), String> {
        for name in self.participants.iter().flatten() {
            if !(recording.messages().iter()).any(|m| m.from == *name || m.to == *name) {
                return Err(format!("there is no message from or to `{name}`"));
            }
        }
        Ok(())
    }
}
