//! [`SequenceDiagram`]: a representation with an arrow per message.

use std::fmt;

use crate::annotation::{Edge, messages_with};
use crate::recording::{Event, Message, Recording};
use crate::representation::{Output, Representation, Row, Section};
use crate::time::Tick;
use crate::view::one_line;

/// Draws messages as a sequence diagram: who sends what to whom, and when. Use it for protocols, handshakes and
/// everything else where two or more sides talk to each other. You record the messages with
/// [`Recorder::message`](crate::Recorder::message).
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__sequence.svg"))]
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Recorder, SequenceDiagram, Timebase, View, assert_snapshot};
///
/// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
/// rec.tick(30);
/// rec.message_with("plc", "valve", "open", &80_u8, |s, position| {
///     s.field("position", *position).unit("%");
/// });
/// rec.tick(32);
/// rec.message("valve", "plc", "moving");
/// rec.tick(90);
/// rec.message("valve", "plc", "opened");
/// rec.tick(100);
///
/// let view = View::of(SequenceDiagram::of(["plc", "valve"]));
/// assert_snapshot("sequence", &rec.finish(), &view);
/// ```
///
/// `@` is when a message was sent, and `Δ` is how long that was after the one before. The arrows always have the same
/// distance, even if much time passes between them. [Log entries](crate::Recorder::log) stand between the messages.
///
/// If one message is late, all messages after it are late too. So that you only see the cause, wavesnap compares `Δ` and not
/// `@` when it marks the differences.
///
/// A message from [`Recorder::send`](crate::Recorder::send) takes time to arrive. Its arrow goes down to a row of its own, in which
/// `Δ` is how long the message was on its way. If it never arrives, the arrow ends with a cross.
///
/// # Very many messages
///
/// A fieldbus sends the same telegrams again and again, and an arrow for each of them would fill many pages. If there are
/// more than 100 messages and some of them are cyclic, wavesnap draws an overview instead:
///
/// - For each cyclic message, a curve shows how long ago the last one was. If one is missing, the curve has a peak.
///   A message counts as cyclic if three out of four come after about the same time.
/// - If messages take time to arrive, another curve shows how long.
/// - Fields that change are curves as well. Messages that aren't cyclic are marks.
/// - Below, there are normal sequence diagrams of the interesting places: the first and the longest gap, or the places
///   where the recordings differ. A gap is more than one and a half times as long as usual.
///
/// The [watchdog](crate::examples::watchdog) is an example of this.
///
/// The test panics if you name a participant that never sends or receives a message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SequenceDiagram {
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
    /// What the field is.
    when: Edge,
    text: Box<str>,
}

impl SequenceDiagram {
    /// Shows all participants, in the order in which they first appear.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// Shows only the messages between these participants, and puts them in this order from left to right. Below the diagram
    /// stands how many other messages there are.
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

    /// Writes what a value means below each message that has it, for example an error code. The field is named after its
    /// message, such as `refused.reason`.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__explain.svg"))]
    ///
    /// ```
    /// use wavesnap::{Recorder, SequenceDiagram, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.message("plc", "drive", "start");
    /// rec.tick(2);
    /// rec.message_with("drive", "plc", "refused", &7_u8, |s, reason| {
    ///     s.field("reason", *reason);
    /// });
    ///
    /// let sequence = SequenceDiagram::all().explain("refused.reason", 7, "The guard door is open");
    /// assert_snapshot("explain", &rec.finish(), &View::of(sequence));
    /// ```
    ///
    /// The text isn't compared, so you can reword it at any time.
    ///
    /// The test panics if no message has such a field. If no message has this value, nothing happens.
    ///
    /// # Panics
    /// If `text` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn explain(mut self, field: &str, value: impl fmt::Display, text: &str) -> Self {
        self.explanations.push(Explanation {
            when: Edge::becomes(field, value),
            text: one_line("explanation", text),
        });
        self
    }

    /// The same, but only for some bits of a whole number: `value & mask == bits`. So one explanation is enough, whatever the
    /// other bits of a status word are:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__explain_bits.svg"))]
    ///
    /// ```
    /// use wavesnap::{Radix, Recorder, SequenceDiagram, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// for (i, word) in (0..).zip([0x0231_u16, 0x0237, 0x1237, 0x0218]) {
    ///     rec.tick(i * 10);
    ///     rec.message_with("drive", "plc", "status", &word, |s, word| {
    ///         s.field("word", *word);
    ///     });
    /// }
    ///
    /// let sequence = SequenceDiagram::all()
    ///     .explain_bits("status.word", 0x006F, 0x0027, "Operation enabled")
    ///     .explain_bits("status.word", 0x0008, 0x0008, "Fault");
    /// let view = View::of(sequence).radix("status.word", Radix::Hex);
    /// assert_snapshot("explain_bits", &rec.finish(), &view);
    /// ```
    ///
    /// # Panics
    /// - If `mask` is 0, or if `bits` has some that aren't in `mask`.
    /// - If `text` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn explain_bits(mut self, field: &str, mask: u64, bits: u64, text: &str) -> Self {
        self.explanations.push(Explanation {
            when: Edge::bits_become(field, mask, bits),
            text: one_line("explanation", text),
        });
        self
    }

    /// Measures the time from each message `from` to the next message `to`, such as from a request to its answer. Other messages
    /// can be in between. The time starts and ends when they are sent, and not when they arrive.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__response.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, SequenceDiagram, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    /// rec.message("plc", "safety", "request");
    /// rec.tick(2);
    /// rec.message("plc", "drive", "set_speed");
    /// rec.tick(13);
    /// rec.message("safety", "plc", "granted");
    ///
    /// let sequence = SequenceDiagram::all().ruler("response", "request", "granted");
    /// assert_snapshot("response", &rec.finish(), &View::of(sequence));
    /// ```
    ///
    /// If the recording ends before `to` is sent, the bracket stays open and says `at least 20 ms`. If `from` is sent again
    /// before `to`, the time starts there. If it is never sent, a line below the diagram says `not found: response`.
    ///
    /// In an overview of [very many messages](Self#very-many-messages), you only see the ruler if both messages are in one of the
    /// diagrams.
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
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

impl Representation for SequenceDiagram {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        let names = self.names(section.recording());
        row.participants(&names);
        let explained: Vec<(usize, &str)> = (self.explanations.iter())
            .flat_map(|e| {
                // Fields that aren't there are reported by `check`.
                let messages = messages_with(section.recording(), &e.when);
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
            messages_with(recording, &e.when).map_err(|error| format!("`{}`: {error}", e.text))?;
        }
        Ok(())
    }
}
