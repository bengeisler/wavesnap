//! [`ParseError`] and its rustc-style rendering.

use std::fmt;
use std::ops::Range;

use super::{FORMAT_VERSION, HeaderKeyError};
use crate::recording::builder::BuildError;
use crate::signal::PathError;
use crate::time::Tick;

/// Why a snapshot file could not be read, with the position of the problem.
///
/// Its `Display` is a rustc-style report pointing at the offending part of the line:
///
/// ```
/// use wavesnap::format::Snapshot;
///
/// let text = "\
/// ---
/// version: 1
/// time-unit: tick
/// ---
/// signal pump.on bool
///
/// @0
///   pump.of=1
/// end @1
/// ";
/// let err = text.parse::<Snapshot>().unwrap_err().with_path("pump.wave");
/// assert_eq!((err.line(), err.column()), (8, 3));
/// assert_eq!(err.to_string(), "\
/// error: `pump.of` is not declared
///  --> pump.wave:8:3
///   |
/// 8 |   pump.of=1
///   |   ^^^^^^^
/// ");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(Box<Inner>);

/// Boxed so `Result<_, ParseError>` stays small.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Inner {
    path: Option<String>,
    /// 1-based line number.
    line: usize,
    /// The line, without its line ending and trailing whitespace.
    text: String,
    /// Byte range within `text`.
    span: Range<usize>,
    kind: ErrorKind,
}

impl ParseError {
    pub(super) fn new(line: usize, text: &str, span: Range<usize>, kind: ErrorKind) -> Self {
        Self(Box::new(Inner {
            path: None,
            line,
            text: text.to_owned(),
            span,
            kind,
        }))
    }

    /// Sets the file name shown in the report (`--> <path>:<line>:<column>`). Without it, the
    /// report shows `<snapshot>`.
    ///
    /// ```
    /// use wavesnap::format::Snapshot;
    ///
    /// let err = "".parse::<Snapshot>().unwrap_err();
    /// assert!(err.to_string().contains("--> <snapshot>:1:1"));
    /// let err = err.with_path("tests/snapshots/pump.wave");
    /// assert!(err.to_string().contains("--> tests/snapshots/pump.wave:1:1"));
    /// ```
    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.0.path = Some(path.into());
        self
    }

    /// 1-based line number of the problem.
    ///
    /// ```
    /// use wavesnap::format::Snapshot;
    ///
    /// let err = "---\nversion: 9\n".parse::<Snapshot>().unwrap_err();
    /// assert_eq!(err.line(), 2);
    /// ```
    #[must_use]
    pub fn line(&self) -> usize {
        self.0.line
    }

    /// 1-based column of the problem, counted in characters.
    ///
    /// ```
    /// use wavesnap::format::Snapshot;
    ///
    /// let err = "---\nversion: 9\n".parse::<Snapshot>().unwrap_err();
    /// assert_eq!(err.column(), 10); // the `9`
    /// ```
    #[must_use]
    pub fn column(&self) -> usize {
        self.0.text[..self.0.span.start].chars().count() + 1
    }

    /// The message without position or snippet: the first line of the report, minus `error: `.
    ///
    /// ```
    /// use wavesnap::format::Snapshot;
    ///
    /// let err = "---\nversion: 9\n".parse::<Snapshot>().unwrap_err();
    /// assert_eq!(
    ///     err.message(),
    ///     "file format version 9 is from a newer wavesnap; this one reads up to version 1, \
    ///      please upgrade"
    /// );
    /// ```
    #[must_use]
    pub fn message(&self) -> String {
        // The message may quote the file, whose escapes can produce anything.
        let kind = self.0.kind.to_string();
        kind.chars()
            .map(|c| if c.is_control() { '\u{fffd}' } else { c })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn kind(&self) -> &ErrorKind {
        &self.0.kind
    }
}

impl fmt::Display for ParseError {
    /// ```text
    /// error: <message>
    ///   --> <path>:<line>:<column>
    ///    |
    /// 14 |   pump.foo=1
    ///    |   ^^^^^^^^
    ///    = help: <help, if any>
    /// ```
    ///
    /// Tabs are shown as four spaces and other control characters as `�`, so the caret lines up
    /// and the terminal isn't affected.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Inner {
            path,
            line,
            text,
            span,
            kind,
        } = &*self.0;
        let number = line.to_string();
        let pad = " ".repeat(number.len());
        let path = path.as_deref().unwrap_or("<snapshot>");
        writeln!(f, "error: {}", self.message())?;
        writeln!(f, "{pad}--> {path}:{line}:{}", self.column())?;
        writeln!(f, "{pad} |")?;

        let shown = |s: &str| -> String {
            s.chars()
                .map(|c| match c {
                    '\t' => "    ".to_owned(),
                    c if c.is_control() => "\u{fffd}".to_owned(),
                    c => c.to_string(),
                })
                .collect()
        };
        let before = shown(&text[..span.start]).chars().count();
        let len = shown(&text[span.clone()]).chars().count().max(1);
        let shown_line = shown(text);
        if shown_line.is_empty() {
            writeln!(f, "{number} |")?;
        } else {
            writeln!(f, "{number} | {shown_line}")?;
        }
        writeln!(f, "{pad} | {}{}", " ".repeat(before), "^".repeat(len))?;
        if let Some(help) = kind.help() {
            writeln!(f, "{pad} = help: {help}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseError {}

/// What went wrong. Crate-private: users get the rendered message; tests match on the kind.
///
/// Every kind needs an example in `tests/format/invalid/` (enforced by a test via `tag()`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    /// Syntax: something else was expected here. The text completes "expected …".
    Expected(&'static str),
    /// The file ended early. The text completes "expected …".
    UnexpectedEof(&'static str),
    UnterminatedQuote,
    InvalidEscape,
    NumberTooLarge,
    MissingVersion,
    UnsupportedVersion(u32),
    InvalidVersion,
    DuplicateKey(String),
    InvalidKey(HeaderKeyError),
    InvalidTimeUnit(String),
    InvalidPeriod(String),
    InvalidEvery(String),
    InvalidZero(String),
    InvalidPath(PathError),
    UnknownKind(String),
    UnknownParam(String),
    /// A kind parameter, unit or tolerance that doesn't fit; the text is the full message.
    InvalidParam(String),
    /// Rejected by the [`RecordingBuilder`](crate::recording::builder::RecordingBuilder).
    Build(BuildError),
    ChangeBeforeTick,
    EmptyTick(Tick),
    TickNotIncreasing {
        prev: Tick,
        tick: Tick,
    },
    UnknownSignal(String),
    DuplicateChange(String),
    OutOfOrder {
        path: String,
        after: String,
    },
    InvalidValue {
        path: String,
        expected: String,
    },
    UnchangedValue(String),
    /// A message that doesn't arrive after this tick, in which it is sent.
    ArrivalNotLater(Tick),
    TrailingContent,
    MissingFinalNewline,
    /// Valid content, but not spelled the way the writer spells it. `expected` is the writer's
    /// line.
    NotCanonical {
        expected: String,
    },
}

impl ErrorKind {
    /// A short name per kind. Invalid corpus files are named `<tag>.wave` or
    /// `<tag>--<detail>.wave`; a test checks each file fails with its tag and every tag in
    /// [`Self::TAGS`] has a file.
    #[cfg(test)]
    pub(crate) fn tag(&self) -> &'static str {
        match self {
            ErrorKind::Expected(_) => "expected",
            ErrorKind::UnexpectedEof(_) => "unexpected-eof",
            ErrorKind::UnterminatedQuote => "unterminated-quote",
            ErrorKind::InvalidEscape => "invalid-escape",
            ErrorKind::NumberTooLarge => "number-too-large",
            ErrorKind::MissingVersion => "missing-version",
            ErrorKind::UnsupportedVersion(_) => "unsupported-version",
            ErrorKind::InvalidVersion => "invalid-version",
            ErrorKind::DuplicateKey(_) => "duplicate-key",
            ErrorKind::InvalidKey(_) => "invalid-key",
            ErrorKind::InvalidTimeUnit(_) => "invalid-time-unit",
            ErrorKind::InvalidPeriod(_) => "invalid-period",
            ErrorKind::InvalidEvery(_) => "invalid-every",
            ErrorKind::InvalidZero(_) => "invalid-zero",
            ErrorKind::InvalidPath(_) => "invalid-path",
            ErrorKind::UnknownKind(_) => "unknown-kind",
            ErrorKind::UnknownParam(_) => "unknown-param",
            ErrorKind::InvalidParam(_) => "invalid-param",
            ErrorKind::Build(e) => match e {
                BuildError::DuplicatePath(_) => "duplicate-path",
                BuildError::PathConflict { .. } => "path-conflict",
                BuildError::Kind { .. } => "invalid-kind",
                BuildError::Value { .. } => "value-out-of-range",
                BuildError::Over(_) => "invalid-over",
                BuildError::EndTooEarly { .. } => "end-too-early",
                BuildError::Log(_) => "invalid-log",
                BuildError::Message { .. } => "invalid-message",
                // Prevented by earlier checks: ids come from lookup, tolerances and ticks are checked
                // first.
                BuildError::Tolerance { .. }
                | BuildError::UnknownSignal(_)
                | BuildError::NotEnum(_)
                | BuildError::Arrived { .. }
                | BuildError::UnknownMessage
                | BuildError::TickBackwards { .. } => "unreachable",
            },
            ErrorKind::ChangeBeforeTick => "change-before-tick",
            ErrorKind::EmptyTick(_) => "empty-tick",
            ErrorKind::TickNotIncreasing { .. } => "tick-not-increasing",
            ErrorKind::UnknownSignal(_) => "unknown-signal",
            ErrorKind::DuplicateChange(_) => "duplicate-change",
            ErrorKind::OutOfOrder { .. } => "out-of-order",
            ErrorKind::InvalidValue { .. } => "invalid-value",
            ErrorKind::UnchangedValue(_) => "unchanged-value",
            ErrorKind::ArrivalNotLater(_) => "arrival-not-later",
            ErrorKind::TrailingContent => "trailing-content",
            ErrorKind::MissingFinalNewline => "missing-final-newline",
            ErrorKind::NotCanonical { .. } => "not-canonical",
        }
    }

    /// Every reachable tag. Keep in sync with [`Self::tag`].
    #[cfg(test)]
    pub(crate) const TAGS: [&'static str; 35] = [
        "expected",
        "unexpected-eof",
        "unterminated-quote",
        "invalid-escape",
        "number-too-large",
        "missing-version",
        "unsupported-version",
        "invalid-version",
        "duplicate-key",
        "invalid-key",
        "invalid-time-unit",
        "invalid-period",
        "invalid-path",
        "unknown-kind",
        "unknown-param",
        "invalid-param",
        "duplicate-path",
        "path-conflict",
        "invalid-kind",
        "value-out-of-range",
        "end-too-early",
        "invalid-log",
        "invalid-message",
        "change-before-tick",
        "empty-tick",
        "tick-not-increasing",
        "unknown-signal",
        "duplicate-change",
        "arrival-not-later",
        "out-of-order",
        "invalid-value",
        "unchanged-value",
        "trailing-content",
        "missing-final-newline",
        "not-canonical",
    ];

    fn help(&self) -> Option<String> {
        match self {
            ErrorKind::NotCanonical { expected } => Some(format!("expected `{expected}`")),
            ErrorKind::UnchangedValue(_) => {
                Some("remove this line, or accept a fresh snapshot".to_owned())
            }
            ErrorKind::OutOfOrder { .. } => {
                Some("changes within a tick are sorted by signal".to_owned())
            }
            _ => None,
        }
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErrorKind::Expected(what) => write!(f, "expected {what}"),
            ErrorKind::UnexpectedEof(what) => write!(f, "unexpected end of file, expected {what}"),
            ErrorKind::UnterminatedQuote => f.write_str("unterminated quoted value"),
            ErrorKind::InvalidEscape => {
                f.write_str(r#"invalid escape, expected one of \" \\ \n \t \r \u{<hex>}"#)
            }
            ErrorKind::NumberTooLarge => f.write_str("number too large"),
            ErrorKind::MissingVersion => {
                f.write_str("the header must start with the file format `version`")
            }
            ErrorKind::UnsupportedVersion(v) => write!(
                f,
                "file format version {v} is from a newer wavesnap; this one reads up to version \
                 {FORMAT_VERSION}, please upgrade"
            ),
            ErrorKind::InvalidVersion => {
                write!(
                    f,
                    "invalid file format version, expected a number up to {FORMAT_VERSION}"
                )
            }
            ErrorKind::DuplicateKey(key) => write!(f, "header key `{key}` appears twice"),
            ErrorKind::InvalidKey(e) => e.fmt(f),
            ErrorKind::InvalidTimeUnit(unit) => {
                write!(f, "unknown time unit `{unit}`, expected `tick` or `cycle`")
            }
            ErrorKind::InvalidPeriod(p) => write!(
                f,
                "invalid period `{p}`, expected a whole number with unit s, ms, us or ns, like `10ms`"
            ),
            ErrorKind::InvalidEvery(text) => write!(
                f,
                "invalid distance `{text}`, expected a positive number with the decimal places of the signal"
            ),
            ErrorKind::InvalidZero(text) => {
                write!(
                    f,
                    "invalid tick `{text}` of the trigger, expected a whole number"
                )
            }
            ErrorKind::InvalidPath(e) => write!(f, "invalid signal path: {e}"),
            ErrorKind::UnknownKind(kind) => write!(
                f,
                "unknown signal kind `{kind}`, expected bool, int, enum, real, duration or text"
            ),
            ErrorKind::UnknownParam(name) => write!(f, "unknown parameter `{name}`"),
            ErrorKind::InvalidParam(message) => f.write_str(message),
            ErrorKind::Build(e) => e.fmt(f),
            ErrorKind::ChangeBeforeTick => f.write_str("change before the first `@<tick>` line"),
            ErrorKind::EmptyTick(tick) => {
                write!(f, "tick {tick} has no changes, messages or log entries")
            }
            ErrorKind::TickNotIncreasing { prev, tick } => {
                write!(f, "tick {tick} must be after the previous tick {prev}")
            }
            ErrorKind::UnknownSignal(path) => write!(f, "`{path}` is not declared"),
            ErrorKind::DuplicateChange(path) => write!(f, "`{path}` is set twice"),
            ErrorKind::OutOfOrder { path, after } => {
                write!(f, "`{path}` must come before `{after}`")
            }
            ErrorKind::InvalidValue { path, expected } => {
                write!(f, "invalid value for `{path}`, expected {expected}")
            }
            ErrorKind::UnchangedValue(path) => write!(
                f,
                "`{path}` already has this value; files store changes only"
            ),
            ErrorKind::ArrivalNotLater(sent) => write!(
                f,
                "a message sent at {sent} has to arrive later; if it arrives at once, no tick is written"
            ),
            ErrorKind::TrailingContent => f.write_str("unexpected content after `end`"),
            ErrorKind::MissingFinalNewline => f.write_str("missing newline at end of file"),
            ErrorKind::NotCanonical { .. } => {
                f.write_str("not in canonical form (the way wavesnap writes it)")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_tabs_control_chars_and_empty_span() {
        let err = ParseError::new(12, "\ta\u{7}b", 3..3, ErrorKind::TrailingContent);
        assert_eq!(
            err.to_string(),
            "\
error: unexpected content after `end`
  --> <snapshot>:12:4
   |
12 |     a\u{fffd}b
   |       ^
"
        );
    }

    #[test]
    fn render_help_and_empty_line() {
        let kind = ErrorKind::NotCanonical {
            expected: "@3".into(),
        };
        let err = ParseError::new(3, "", 0..0, kind);
        assert_eq!(
            err.to_string(),
            "\
error: not in canonical form (the way wavesnap writes it)
 --> <snapshot>:3:1
  |
3 |
  | ^
  = help: expected `@3`
"
        );
    }

    #[test]
    fn column_counts_chars() {
        let err = ParseError::new(1, "  e=Störung x", 13..14, ErrorKind::TrailingContent);
        assert_eq!(err.column(), 13);
    }
}
