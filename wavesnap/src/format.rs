//! The `.wave` snapshot file format.
//!
//! A snapshot file is plain text, optimized for reading in `git diff`: one change of one signal is
//! one line. The writer is the [`Display`](std::fmt::Display) impl of [`Snapshot`]; its output is a
//! pure function of the data, so equal snapshots always produce byte-identical files.
//!
//! # Example
//!
//! ```text
//! ---
//! version: 3
//! source: tests/pump.rs:42
//! description: "pump starts after 3 cycles"
//! time-unit: cycle
//! period: 10ms
//! ---
//! signal pump.on bool
//! signal pump.level int u8 radix=hex
//! signal pump.pressure real prec=2 unit=bar tol=0.05
//! signal pump.state enum Idle Run
//! marker start pump.on:rise
//! ruler spin-up pump.on:rise pump.state=Run
//!
//! @0
//!   pump.on=0
//!   pump.level=0
//!   pump.pressure=0.00
//!   pump.state=Idle
//! @3
//!   pump.on=1
//!   pump.pressure=1.50
//!   pump.state=Run
//!   * set params.speed = 50, was 0
//! end @10
//! ```
//!
//! # Sections
//!
//! 1. **Header** between `---` lines: `key: value`, flat, no nesting. Keys in this order, optional
//!    ones omitted: `version`, `source`, `expression`, `description`, `time-unit`, `period`, then
//!    extra keys ([`Header::insert_extra`]) in insertion order. The description and timebase
//!    belong to the [`Recording`] and are compared; the rest is metadata.
//! 2. **Declarations:** one `signal <path> <kind>` line per signal, in declaration order; then
//!    one line per [marker or ruler](#markers-and-rulers), in declaration order.
//! 3. A blank line.
//! 4. **Body:** `@<tick>` lines with strictly increasing ticks, each followed by its changes as
//!    `  <path>=<value>` (two spaces), in declaration order, then its [log
//!    entries](#log) as `  * <text>`, in their order. Only ticks with changes or log entries
//!    appear.
//! 5. **End:** `end @<tick>`, the exclusive end of the recording.
//!
//! # Declarations
//!
//! | Kind | Line |
//! |---|---|
//! | bool | `signal <path> bool` |
//! | int | `signal <path> int u8` (`u1`..`u127`, `i1`..`i128`) |
//! | enum | `signal <path> enum <label> <label> …` (variant order = index order) |
//! | real | `signal <path> real prec=<n>` |
//! | text | `signal <path> text` |
//!
//! Optional hints follow in this order, each only when not default: `unit=<text>`,
//! `radix=hex|bin` (ints), `scale=symlog`, `interp=linear`, `guide=<path>` (ints and reals),
//! `tol=<decimal>` (reals). They repeat what the test says: a comparison uses the tolerance of the
//! test, not the one in the file. A changed hint still counts as a difference, as the file changes.
//!
//! # Markers and rulers
//!
//! | Line | Meaning |
//! |---|---|
//! | `marker <label> <event>` | a labelled line at every occurrence of the event |
//! | `ruler <label> <from> <to>` | the distance from each `from` to the next `to`, unless `from` occurs again first |
//!
//! An event is `<path>:rise` or `<path>:fall` (bool signals), `<path>:change`, or
//! `<path>=<value>` (the signal changes to the value). A change from `x` is not an event. The
//! positions and distances are not stored; they follow from the signals. Files with markers or
//! rulers are version 2.
//!
//! # Log
//!
//! A log entry is text at a tick: what happened, such as an alarm raised or a command given
//! (see [`Recorder::log`](crate::Recorder::log)). It is written as is, the rest of the line after
//! `  * `, so it can't be empty, start or end with whitespace, or contain control characters.
//! Log entries are compared like values. Files with log entries are version 3; files with
//! neither log entries nor markers and rulers are version 1.
//!
//! # Values
//!
//! | Kind | Value |
//! |---|---|
//! | bool | `0`, `1` |
//! | int | decimal, also for `radix=hex` signals |
//! | enum | the variant label |
//! | real | fixed point with exactly `prec` decimals: `1.50`, `-0.05` |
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

/// The newest version of the file format this crate reads and writes. Files are written with the
/// lowest version that has what they use: 1 without markers, rulers and log entries, 2 with
/// markers or rulers, 3 with log entries.
pub const FORMAT_VERSION: u32 = 3;

/// Header keys with a fixed meaning; extra keys must not use them.
const RESERVED_KEYS: [&str; 6] = [
    "version",
    "source",
    "expression",
    "description",
    "time-unit",
    "period",
];

/// A snapshot file: metadata plus the recording.
///
/// `to_string()` produces the file content (see the [module docs](self) for the format).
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
    /// Metadata.
    pub header: Header,
    /// The recorded signals.
    pub recording: Recording,
}

impl Snapshot {
    /// A snapshot with an empty header.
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
/// use wavesnap::{Tick, Value};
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

/// Snapshot metadata. Never affects comparison.
///
/// The timebase and description are part of the [`Recording`]; the header holds where the
/// snapshot came from.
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
    /// Where the assertion is: `path/to/test.rs:line`.
    pub source: Option<String>,
    /// The asserted expression, as written in the test.
    pub expression: Option<String>,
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
    /// If `key` is not `[a-z0-9]` followed by `[a-z0-9-]*`, or is a reserved key (`version`,
    /// `source`, `expression`, `description`, `time-unit`, `period`).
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
