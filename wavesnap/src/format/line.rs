//! Line syntax: one line of text → one typed line. The middle parser layer.
//!
//! Only syntax is checked here (which tokens, in which order, separated how). Meaning — known
//! signal, value fits the kind, ticks increase — is checked in [`parse`](super::parse).

use super::lex::{Cursor, LineError, Span, Token, is_bare};

/// `key: value` in the header.
#[derive(Debug)]
pub(super) struct HeaderLine<'a> {
    pub(super) key: &'a str,
    pub(super) key_span: Span,
    pub(super) value: Token,
}

/// `signal <path> <kind> <item> <item> …`.
#[derive(Debug)]
pub(super) struct SignalLine<'a> {
    pub(super) path: &'a str,
    pub(super) path_span: Span,
    pub(super) kind: &'a str,
    pub(super) kind_span: Span,
    pub(super) items: Vec<Item<'a>>,
}

/// What follows the kind in a declaration.
#[derive(Debug)]
pub(super) enum Item<'a> {
    /// An int width (`u8`) or an enum label.
    Positional(Token),
    /// `name=value`: kind parameters (`prec=2`) and hints (`unit=bar`).
    Param {
        name: &'a str,
        name_span: Span,
        value: Token,
    },
}

/// `marker <label> <event>` or `ruler <label> <from> <to>`.
#[derive(Debug)]
pub(super) struct AnnotationLine<'a> {
    pub(super) label: Token,
    pub(super) events: Vec<EventItem<'a>>,
}

/// `<path>:<edge>` or `<path>=<value>`.
#[derive(Debug)]
pub(super) struct EventItem<'a> {
    pub(super) path: &'a str,
    pub(super) path_span: Span,
    pub(super) edge: EdgeItem<'a>,
}

#[derive(Debug)]
pub(super) enum EdgeItem<'a> {
    /// `rise`, `fall`, `change` (or anything else, rejected by the parser).
    Named(&'a str, Span),
    /// The value after `=`.
    Value(Token),
}

/// A line after the declarations.
#[derive(Debug)]
pub(super) enum BodyLine<'a> {
    /// `@<tick>`
    Tick(u64, Span),
    /// `  <path>=<value>`
    Change {
        path: &'a str,
        path_span: Span,
        value: Token,
    },
    /// `  * <text>`: a log entry, the rest of the line.
    Log(&'a str, Span),
    /// `end @<tick>`
    End(u64, Span),
}

/// Characters of a header key; [`Header::insert_extra`](super::Header::insert_extra) checks the
/// rest of the key rules.
fn is_key_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

pub(super) fn header_line(line: &str) -> Result<HeaderLine<'_>, LineError> {
    let mut c = Cursor::new(line);
    let (key, key_span) = c.take_while(is_key_char);
    if key.is_empty() {
        return Err(c.expected("a header key like `source: …`, or `---` ending the header"));
    }
    c.expect(": ", "`: ` after the header key")?;
    let value = c.token("a value")?;
    c.expect_eol("end of line (values with spaces are quoted)")?;
    Ok(HeaderLine {
        key,
        key_span,
        value,
    })
}

pub(super) fn signal_line(line: &str) -> Result<SignalLine<'_>, LineError> {
    let mut c = Cursor::new(line);
    c.expect(
        "signal ",
        "`signal <path> <kind>`, or a blank line ending the declarations",
    )?;
    let (path, path_span) = c.take_while(is_bare);
    if path.is_empty() {
        return Err(c.expected("a signal path"));
    }
    c.expect(" ", "a space after the signal path")?;
    let (kind, kind_span) = c.take_while(|ch| ch.is_ascii_lowercase());
    if kind.is_empty() {
        return Err(c.expected("a signal kind (bool, int, enum, real or text)"));
    }
    let mut items = Vec::new();
    while !c.is_eol() {
        c.expect(" ", "a space")?;
        if c.peek() == Some('"') {
            items.push(Item::Positional(c.token("a parameter")?));
            continue;
        }
        let (word, span) = c.take_while(is_bare);
        if c.eat("=") {
            items.push(Item::Param {
                name: word,
                name_span: span,
                value: c.token("a parameter value")?,
            });
        } else if word.is_empty() {
            return Err(c.expected("a parameter"));
        } else {
            items.push(Item::Positional(Token {
                text: word.to_owned(),
                quoted: false,
                span,
            }));
        }
    }
    Ok(SignalLine {
        path,
        path_span,
        kind,
        kind_span,
        items,
    })
}

/// Whether `line` is an annotation line (as opposed to a `signal` line).
pub(super) fn is_annotation_line(line: &str) -> bool {
    line.starts_with("marker ") || line.starts_with("ruler ")
}

pub(super) fn annotation_line(line: &str) -> Result<AnnotationLine<'_>, LineError> {
    let mut c = Cursor::new(line);
    let ruler = c.eat("ruler ");
    if !ruler {
        c.expect("marker ", "`marker` or `ruler`")?;
    }
    let label = c.token("a label")?;
    let mut events = Vec::new();
    for _ in 0..if ruler { 2 } else { 1 } {
        c.expect(" ", "a space before the event")?;
        let (word, span) = c.take_while(is_bare);
        let event = if c.eat("=") {
            EventItem {
                path: word,
                path_span: span,
                edge: EdgeItem::Value(c.token("a value")?),
            }
        } else {
            let Some(colon) = word.rfind(':') else {
                return Err(c.expected("an event: `<path>:rise|fall|change` or `<path>=<value>`"));
            };
            EventItem {
                path: &word[..colon],
                path_span: span.start..span.start + colon,
                edge: EdgeItem::Named(&word[colon + 1..], span.start + colon + 1..span.end),
            }
        };
        if event.path.is_empty() {
            return Err(c.expected("a signal path"));
        }
        events.push(event);
    }
    c.expect_eol("end of line")?;
    Ok(AnnotationLine { label, events })
}

pub(super) fn body_line(line: &str) -> Result<BodyLine<'_>, LineError> {
    let mut c = Cursor::new(line);
    let parsed = if c.eat("@") {
        let (tick, span) = c.number("a tick number after `@`")?;
        BodyLine::Tick(tick, span.start - 1..span.end)
    } else if let Some(text) = line.strip_prefix("  * ") {
        return Ok(BodyLine::Log(text, 4..line.len()));
    } else if c.eat("  ") {
        let (path, path_span) = c.take_while(is_bare);
        if path.is_empty() {
            return Err(c.expected("a signal path"));
        }
        c.expect("=", "`=` after the signal path")?;
        BodyLine::Change {
            path,
            path_span,
            value: c.token("a value")?,
        }
    } else if c.eat("end @") {
        let (end, span) = c.number("a tick number after `end @`")?;
        BodyLine::End(end, span)
    } else {
        return Err(c.expected(
            "`@<tick>`, `  <path>=<value>` (two spaces), `  * <log entry>` or `end @<tick>`",
        ));
    };
    c.expect_eol("end of line (values with spaces are quoted)")?;
    Ok(parsed)
}
