//! The `.wave` snapshot file format.
//!
//! You only need this page if you want to read or write such files yourself, or if you wonder what a line in a pull request
//! means.
//!
//! A `.wave` file is an accepted recording as text. Each change of a signal is a line of its own, so that `git diff` shows
//! exactly what has changed. Equal recordings always give the same file. [`Snapshot`] reads and writes it.
//!
//! # Example
//!
//! ```text
//! ---
//! version: 1
//! source: tests/pump.rs:42
//! time-unit: cycle
//! period: 10ms
//! ---
//! signal pump.level int u8
//! signal pump.on bool
//! signal pump.pressure real prec=2 unit=bar
//! signal pump.state enum
//!
//! @0
//!   pump.level=0
//!   pump.on=0
//!   pump.pressure=0.00
//!   pump.state=Idle
//! @3
//!   pump.on=1
//!   pump.pressure=1.50
//!   pump.state=Run
//!   * set params.speed = 50, was 0
//! end @10
//!
//! tolerance signal pump.pressure 0.05
//! ```
//!
//! # Sections
//!
//! 1. **Header** between `---` lines: `key: value`, flat, no nesting. Keys in this order, optional
//!    ones omitted: `version`, `source`, `time-unit`, `period`, `zero`, `over`, `every`, then extra keys
//!    ([`Header::insert_extra`]) in insertion order. The timebase belongs to the [`Recording`] and
//!    is compared, and so do `zero`, the tick of the [trigger](crate::Recorder::trigger), and `over`: the signal over which the test has
//!    [recorded](crate::Recorder::over), if it isn't the time. `every` is the distance of its points. The rest is
//!    metadata.
//! 2. **Declarations:** one `signal <path> <kind>` line per signal, sorted by path, then one
//!    `field <message>.<field> <kind>` line per field of a [message](#messages), sorted as well.
//! 3. A blank line.
//! 4. **Body:** `@<tick>` lines with strictly increasing ticks, each followed by its changes as
//!    `  <path>=<value>` (two spaces), sorted by path, then its [messages](#messages) and
//!    [log entries](#log) in their order. Only ticks with any of them appear.
//! 5. **End:** `end @<tick>`, the exclusive end of the recording.
//! 6. **Tolerances**, if there are any: a blank line, `tolerance time <ticks>` if there is one of the
//!    [time](crate::Recorder::time_tolerance), and one `tolerance signal <path> <value>` line
//!    per int or real signal that has one, sorted by path; then the same with `field`. If it changes, the
//!    line goes on: `0.05 @4 0.20 @14 0.05` is 0.20 from tick 4 on, and 0.05 again from tick 14 on. For a
//!    field, `#4` is the message at position 4, counted from 0. `2%` is a percentage of the expected value, and with
//!    `0.05 2%`, the one that allows more counts.
//!
//! Everything from the declarations to the end is **data**: a test fails exactly if it would change,
//! except for values within the tolerance. That is why signals are sorted, and the labels an enum
//! could have aren't listed. Tolerances repeat what the test says, so that `cargo wavesnap`
//! compares in the same way. The test is the authority: a changed tolerance alone doesn't fail it, and
//! is written when it passes.
//! How a recording is shown ([`View`](crate::View)) isn't in the file.
//!
//! # Declarations
//!
//! | Kind | Line |
//! |---|---|
//! | bool | `signal <path> bool` |
//! | int | `signal <path> int u8` (`u1`..`u127`, `i1`..`i128`) |
//! | enum | `signal <path> enum` |
//! | real | `signal <path> real prec=<n>` |
//! | duration | `signal <path> duration` |
//! | text | `signal <path> text` |
//!
//! With a unit, ` unit=<text>` follows. A duration has none, as each of its values has one.
//!
//! # Messages
//!
//! A message from one participant to another (see [`Recorder::message`](crate::Recorder::message)) is
//! one line, with the values of its fields, sorted by name:
//!
//! ```text
//! field open.position int u8 unit=%
//! field open.ramp duration
//!
//! @30
//!   plc -> valve: open position=80 ramp=500ms
//! @31
//!   valve -> plc: ack
//! end @40
//! ```
//!
//! Fields are declared per name of a message, and have the kinds and values of signals. One that a
//! message doesn't have is left out.
//!
//! If a message takes [time to arrive](crate::Recorder::send), the tick of its arrival stands after the receiver, or `@never`
//! if it doesn't arrive before the end of the recording:
//!
//! ```text
//! @30
//!   plc -> valve @32: open position=80
//!   plc -> valve @never: close
//! ```
//!
//! # Log
//!
//! A log entry is text at a tick: what happened, such as an alarm raised or a command given
//! (see [`Recorder::log`](crate::Recorder::log)). It is written as is, the rest of the line after
//! `  * `, so it can't be empty, start or end with whitespace, or contain control characters.
//! Log entries are compared like values.
//!
//! # Values
//!
//! | Kind | Value |
//! |---|---|
//! | bool | `0`, `1` |
//! | int | decimal |
//! | enum | the variant label |
//! | real | fixed point with exactly `prec` decimals: `1.50`, `-0.05` |
//! | duration | in the unit that fits how long it is, with the decimals it needs: `1.99s`, `50ms`, `0s` |
//! | text | the text |
//! | any | `x` = undefined |
//!
//! # Quoting
//!
//! Values, labels and header values are written bare unless that would be ambiguous: they are
//! quoted when empty, exactly `x`, or containing whitespace, control characters, `"`, `=` or `\`.
//! Inside quotes: `\"`, `\\`, `\n`, `\t`, `\r`, and `\u{hex}` for other control characters and
//! whitespace other than a plain space. So every value stays on one line.
//!
//! # Reading
//!
//! `text.parse::<Snapshot>()` ([`FromStr`](Snapshot#impl-FromStr-for-Snapshot)) reads a file.
//! The parser is strict: it accepts only the exact text the writer would produce for the same
//! data, so every snapshot has exactly one spelling and hand edits can't drift. The only
//! tolerated differences are trailing whitespace and `\r\n` line endings (Windows checkouts).
//! A non-canonical file is rejected with the expected line as help:
//!
//! ```text
//! error: not in canonical form (the way wavesnap writes it)
//!  --> pump.wave:8:1
//!   |
//! 8 |   pump.level=007
//!   | ^^^^^^^^^^^^^^^^
//!   = help: expected `  pump.level=7`
//! ```
//!
//! Files with a newer `version` are rejected with a request to upgrade wavesnap. Unknown header
//! keys are kept in [`Header::extra`].
//!
//! # Why this layout
//!
//! - One change per line: a changed value shows up as exactly one changed line.
//! - No column alignment: adding a long signal name doesn't realign the file.
//! - Absolute ticks: moving one event doesn't change the lines after it.
//! - Text formats only: reals are written from their fixed-point integer, never via float
//!   formatting, so output is identical on every platform.

mod error;
pub(crate) mod escape;
mod lex;
mod line;
mod parse;
pub(crate) mod write;

use std::fmt;
use std::str::FromStr;

pub use error::ParseError;

use crate::recording::Recording;

/// The version of the file format this crate reads and writes.
pub const FORMAT_VERSION: u32 = 1;

/// Header keys with a fixed meaning; extra keys must not use them.
const RESERVED_KEYS: [&str; 7] = [
    "version",
    "source",
    "time-unit",
    "period",
    "zero",
    "over",
    "every",
];

/// The content of a `.wave` file: a recording, and where it comes from. `to_string()` writes the [format](self), and
/// `parse()` reads it.
///
/// ```
/// use wavesnap::format::Snapshot;
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// rec.set(on, false);
/// rec.tick(3);
/// rec.set(on, true);
///
/// let mut snapshot = Snapshot::new(rec.finish());
/// snapshot.header.source = Some("tests/pump.rs:12".into());
///
/// assert_eq!(snapshot.to_string(), "\
/// ---
/// version: 1
/// source: tests/pump.rs:12
/// time-unit: tick
/// ---
/// signal pump.on bool
///
/// @0
///   pump.on=0
/// @3
///   pump.on=1
/// end @4
/// ");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Snapshot {
    /// Where the recording comes from.
    pub header: Header,
    /// The recording.
    pub recording: Recording,
}

impl Snapshot {
    /// A file without information on where the recording comes from.
    #[must_use]
    pub fn new(recording: Recording) -> Self {
        Self {
            header: Header::default(),
            recording,
        }
    }
}

impl fmt::Display for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write::write_snapshot(f, self)
    }
}

/// Reads a snapshot file. Only the exact form the writer produces is accepted, apart from
/// trailing whitespace and `\r\n` line endings; see [Reading](self#reading).
///
/// ```
/// use wavesnap::format::Snapshot;
/// use wavesnap::data::Value;
/// use wavesnap::Tick;
///
/// let text = "\
/// ---
/// version: 1
/// time-unit: tick
/// ---
/// signal pump.on bool
///
/// @0
///   pump.on=0
/// @3
///   pump.on=1
/// end @4
/// ";
/// let snapshot: Snapshot = text.parse()?;
/// let w = &snapshot.recording;
/// let on = w.lookup("pump.on").unwrap();
/// assert_eq!(w.value_at(on, Tick(2)), &Value::Bool(false));
/// assert_eq!(w.value_at(on, Tick(3)), &Value::Bool(true));
///
/// // Writing it again gives the same text.
/// assert_eq!(snapshot.to_string(), text);
/// # Ok::<(), wavesnap::format::ParseError>(())
/// ```
///
/// # Errors
/// A [`ParseError`] pointing at the first problem.
impl FromStr for Snapshot {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        parse::parse(text)
    }
}

/// Where a recording comes from. This is never compared.
///
/// ```
/// use wavesnap::format::Header;
///
/// let mut header = Header::default();
/// header.source = Some("tests/pump.rs:42".into());
/// header.insert_extra("ticket", "GH-12")?;
/// assert_eq!(header.extra(), [("ticket".to_owned(), "GH-12".to_owned())]);
/// # Ok::<(), wavesnap::format::HeaderKeyError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Header {
    /// The line of the test: `path/to/test.rs:line`.
    pub source: Option<String>,
    extra: Vec<(String, String)>,
}

impl Header {
    /// Extra `key: value` pairs, in insertion order. Unknown keys of parsed files end up here if
    /// they come after the known ones, where extra keys are written.
    #[must_use]
    pub fn extra(&self) -> &[(String, String)] {
        &self.extra
    }

    /// Sets an extra key, replacing its value if present.
    ///
    /// ```
    /// use wavesnap::format::Header;
    ///
    /// let mut header = Header::default();
    /// assert!(header.insert_extra("ticket", "GH-12").is_ok());
    /// assert!(header.insert_extra("source", "x").is_err()); // reserved
    /// assert!(header.insert_extra("Ticket", "x").is_err()); // must be lowercase
    /// ```
    ///
    /// # Errors
    /// If `key` is not `[a-z0-9]` followed by `[a-z0-9-]*`, or if it is one of the [keys with a meaning](self#sections),
    /// such as `version` or `over`.
    pub fn insert_extra(&mut self, key: &str, value: &str) -> Result<(), HeaderKeyError> {
        let valid = key.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !RESERVED_KEYS.contains(&key);
        if !valid {
            return Err(HeaderKeyError(key.to_owned()));
        }
        match self.extra.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => value.clone_into(v),
            None => self.extra.push((key.to_owned(), value.to_owned())),
        }
        Ok(())
    }
}

/// An invalid or reserved extra header key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderKeyError(String);

impl fmt::Display for HeaderKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid header key {:?}: must match [a-z0-9][a-z0-9-]* and not be reserved",
            self.0
        )
    }
}

impl std::error::Error for HeaderKeyError {}
