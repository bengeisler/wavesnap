//! [`Sequence`]: a representation with an arrow per message.

use std::fmt;

use crate::annotation::messages_with;
use crate::recording::{Event, Message, Recording};
use crate::representation::{Output, Representation, Row, Section};
use crate::time::Tick;
use crate::view::one_line;

/// A sequence diagram, for communication and handshakes: an arrow per message between its sender and
/// receiver, from top to bottom.
///
/// The arrows have equal distances, whatever the time between them. Next to them stands when a message
/// was sent (`@`), and how long after the one before (`Δ`). In a picture of differences, only the latter is compared:
/// if one message is late, so are all that follow. The lines of the participants end where the recording does.
///
/// Fields stand above the arrow, in as many lines as they need. In the terminal, they are on the arrow if there
/// is room, and dotted lines mean that much time passes. [Log](crate::Recorder::log) entries stand between the
/// messages, across all participants.
///
/// # Very many messages
///
/// If there are more than 100 and some of them are cyclic, such as the telegrams of a fieldbus, the diagram is an
/// overview over time instead:
///
/// - For each cyclic message, a curve shows how long ago the last one was (`Δ`). It has a peak where one is
///   missing. A message is cyclic if three of four come after about the same time.
/// - The fields that change are curves as well. Messages without a cycle are marks.
/// - Below are sequence diagrams (`A`, `B`, …) of what is unusual, with those who are concerned: the first gap
///   and the longest one, where a gap is more than one and a half times the usual cycle. In a picture of
///   differences, they are where something differs, and always at the first difference.
///
/// See the example of a [watchdog](crate::examples::watchdog).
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
///     "@ [ms]  Δ [ms]   plc                      valve",
///     "300     300       │── open  position 80 % ─►│",
///     "900     600       │◄─────── opened ─────────│",
///     "910     10        ┴                         ┴",
/// ]);
/// ```
///
/// Naming a participant that has no messages panics when the diagram is used in a test.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sequence {
    /// In order; `None`: all.
    participants: Option<Vec<Box<str>>>,
    explanations: Vec<Explanation>,
    rulers: Vec<Ruler>,
}

/// From a message to another one, by their names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ruler {
    label: Box<str>,
    from: Box<str>,
    to: Box<str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Explanation {
    field: Box<str>,
    value: Box<str>,
    text: Box<str>,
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
            ..Self::default()
        }
    }

    /// Explains a value, below each message whose `field` has it. A field is named after its message:
    /// `al_status.code`. The text belongs to the view, so changing it doesn't fail a test.
    ///
    /// ```
    /// use wavesnap::render::{TermOptions, terminal};
    /// use wavesnap::{Recorder, Sequence, Timebase, View};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.message("plc", "drive", "start");
    /// rec.message_with("drive", "plc", "refused", &7_u8, |s, reason| {
    ///     s.field("reason", *reason);
    /// });
    ///
    /// let sequence = Sequence::all().explain("refused.reason", 7, "The guard door is open");
    /// let text = terminal(&rec.finish(), &View::of(sequence), &TermOptions::default());
    /// assert_eq!(text.lines().collect::<Vec<_>>(), [
    ///     "@ [tick]  Δ [tick]   plc                           drive",
    ///     "0         0           │─────────── start ───────────►│",
    ///     "0         0           │◄──── refused  reason 7 ──────│",
    ///     "                      │   ↳ The guard door is open   │",
    ///     "1         1           ┴                              ┴",
    /// ]);
    /// ```
    ///
    /// If no message has the field, the test panics; if none has the value, there is no text.
    ///
    /// # Panics
    /// If `text` contains a line break or other control character.
    #[must_use]
    #[track_caller]
    pub fn explain(mut self, field: &str, value: impl fmt::Display, text: &str) -> Self {
        self.explanations.push(Explanation {
            field: field.into(),
            value: value.to_string().into(),
            text: one_line("explanation", text),
        });
        self
    }

    /// Measures from each message with the name `from` to the next one with the name `to`, unless `from` is sent
    /// again first. A bracket next to them has the time between them, however many others there are in between, such
    /// as that of a response. It is taken from the recording, like all times.
    ///
    /// ```
    /// use wavesnap::render::{TermOptions, terminal};
    /// use wavesnap::{Recorder, Sequence, Timebase, View};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(10)));
    /// rec.message("plc", "safety", "request");
    /// rec.tick(2);
    /// rec.message("plc", "drive", "set_speed");
    /// rec.tick(13);
    /// rec.message("safety", "plc", "granted");
    ///
    /// let sequence = Sequence::all().ruler("enable", "request", "granted");
    /// let text = terminal(&rec.finish(), &View::of(sequence), &TermOptions::default().width(80));
    /// assert_eq!(text.lines().collect::<Vec<_>>(), [
    ///     "@ [ms]  Δ [ms]   plc         safety       drive",
    ///     "0       0         │── request ─►│           │    ┄┐",
    ///     "20      20        │─────── set_speed ──────►│     │ enable  130 ms",
    ///     "130     110       │◄─ granted ──│           │    ┄┘",
    ///     "140     10        ┴             ┴           ┴",
    /// ]);
    /// ```
    ///
    /// If the recording ends before `to` is sent, the bracket is open and has the time until then: `at least 20 ms`. In
    /// an overview of [very many messages](Self#very-many-messages), a ruler is only in a diagram that has both.
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[must_use]
    #[track_caller]
    pub fn ruler(mut self, label: &str, from: &str, to: &str) -> Self {
        self.rulers.push(Ruler {
            label: one_line("label", label),
            from: from.into(),
            to: to.into(),
        });
        self
    }

    /// The rulers with the messages that `names` send each other, by their positions.
    fn measure(&self, recording: &Recording, names: &[Box<str>], row: &mut Row, section: &Section) {
        let messages = recording.messages();
        let is_shown = |m: &Message| names.contains(&m.from) && names.contains(&m.to);
        for ruler in &self.rulers {
            let find = |name: &str, after: usize| {
                let mut later = messages.iter().enumerate().skip(after);
                later
                    .find(|(_, m)| *m.name == *name && is_shown(m))
                    .map(|(i, _)| i)
            };
            let mut next = find(&ruler.from, 0);
            if next.is_none() && section.start() == Tick(0) {
                row.no_span(&ruler.label);
            }
            while let Some(from) = next {
                next = find(&ruler.from, from + 1);
                let to = find(&ruler.to, from + 1);
                // The last of a period doesn't wait for another one.
                let is_open = next.is_none() && ruler.from != ruler.to;
                let is_measured = match (to, next) {
                    (Some(to), Some(next)) => to <= next,
                    (Some(_), None) => true,
                    (None, _) => is_open,
                };
                let is_here = (section.start()..section.end()).contains(&messages[from].tick);
                if is_measured && is_here {
                    row.span(&ruler.label, from, to);
                }
            }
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
        let explained: Vec<(usize, &str)> = (self.explanations.iter())
            .flat_map(|e| {
                // Fields that aren't there are reported by `check`.
                let messages = messages_with(section.recording(), &e.field, &e.value);
                let messages = messages.unwrap_or_default().into_iter();
                messages.map(|message| (message, &*e.text))
            })
            .collect();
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
                Event::Message(..) => {
                    row.arrow(position);
                    for (_, text) in explained.iter().filter(|(i, _)| *i == position) {
                        row.explain(position, text);
                    }
                }
                Event::Log(_) => row.log(position),
            }
        }
        self.measure(section.recording(), &names, row, section);
    }

    fn check(&self, recording: &Recording) -> Result<(), String> {
        for name in self.participants.iter().flatten() {
            if !(recording.messages().iter()).any(|m| m.from == *name || m.to == *name) {
                return Err(format!("there is no message from or to `{name}`"));
            }
        }
        for e in &self.explanations {
            messages_with(recording, &e.field, &e.value)
                .map_err(|error| format!("`{}`: {error}", e.text))?;
        }
        Ok(())
    }
}
