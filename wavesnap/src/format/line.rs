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

/// `signal <path> <kind> <item> <item> …`, or the same with `field`.
#[derive(Debug)]
pub(super) struct SignalLine<'a> {
    /// A field of a message.
    pub(super) is_field: bool,
    pub(super) path: &'a str,
    pub(super) path_span: Span,
    pub(super) kind: &'a str,
    pub(super) kind_span: Span,
    pub(super) items: Vec<Item<'a>>,
}

/// What follows the kind in a declaration.
#[derive(Debug)]
pub(super) enum Item<'a> {
    /// An int width (`u8`).
    Positional(Token),
    /// `name=value`: `prec=2`, `unit=bar`.
    Param {
        name: &'a str,
        name_span: Span,
        value: Token,
    },
}

/// `tolerance signal <path> <deviation> @<tick> <deviation> ..`, or the same with `field` and `#<message>`. A deviation is a
/// decimal, a percentage, or both.
#[derive(Debug)]
pub(super) struct ToleranceLine<'a> {
    pub(super) is_field: bool,
    pub(super) path: &'a str,
    pub(super) path_span: Span,
    /// The first one applies from 0.
    pub(super) sections: Vec<(u64, Span, Vec<Token>)>,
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
    /// `  <from> -> <to> @<tick>: <name> <field>=<value> …`
    Message {
        from: &'a str,
        to: &'a str,
        arrival: Arrival,
        name: &'a str,
        /// From the first participant to the name.
        span: Span,
        fields: Vec<(&'a str, Span, Token)>,
    },
    /// `end @<tick>`
    End(u64, Span),
}

/// When a message arrives.
#[derive(Debug)]
pub(super) enum Arrival {
    /// In the tick in which it is sent: nothing is written.
    AtOnce,
    /// ` @<tick>`
    At(u64, Span),
    /// ` @never`
    Never,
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
    let is_field = c.eat("field ");
    if !is_field {
        c.expect(
            "signal ",
            "`signal <path> <kind>`, `field <path> <kind>`, or a blank line ending the declarations",
        )?;
    }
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
        is_field,
        path,
        path_span,
        kind,
        kind_span,
        items,
    })
}

/// The ticks of `tolerance time <ticks>`; `None` if it is the tolerance of something else.
pub(super) fn time_tolerance(line: &str) -> Result<Option<u64>, LineError> {
    let mut c = Cursor::new(line);
    if !c.eat("tolerance time ") {
        return Ok(None);
    }
    let (ticks, _) = c.number("a number of ticks")?;
    if c.is_eol() {
        Ok(Some(ticks))
    } else {
        Err(c.expected("end of line"))
    }
}

pub(super) fn tolerance_line(line: &str) -> Result<ToleranceLine<'_>, LineError> {
    let mut c = Cursor::new(line);
    c.expect("tolerance ", "`tolerance signal <path> <value>`")?;
    let is_field = c.eat("field ");
    if !is_field {
        c.expect(
            "signal ",
            "`signal <path> <value>` or `field <path> <value>`",
        )?;
    }
    let (path, path_span) = c.take_while(is_bare);
    if path.is_empty() {
        return Err(c.expected("a signal path"));
    }
    c.expect(" ", "a space after the signal path")?;
    let mut sections = vec![(0, path_span.clone(), deviation(&mut c)?)];
    while !c.is_eol() {
        let (mark, what) = if is_field {
            (" #", "`#<message> <value>` or end of line")
        } else {
            (" @", "`@<tick> <value>` or end of line")
        };
        c.expect(mark, what)?;
        let (from, span) = c.number("a number")?;
        c.expect(" ", "a space before the tolerance")?;
        sections.push((from, span, deviation(&mut c)?));
    }
    Ok(ToleranceLine {
        is_field,
        path,
        path_span,
        sections,
    })
}

/// `0.05`, `2%` or `0.05 2%`.
fn deviation(c: &mut Cursor) -> Result<Vec<Token>, LineError> {
    let mut tokens = vec![c.token("a decimal number")?];
    let next = c
        .rest()
        .strip_prefix(' ')
        .and_then(|rest| rest.split(' ').next());
    if !tokens[0].text.ends_with('%') && next.is_some_and(|next| next.ends_with('%')) {
        c.expect(" ", "a space before the percentage")?;
        tokens.push(c.token("a percentage")?);
    }
    Ok(tokens)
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
        if c.eat(" -> ") {
            return message(c, path, path_span.start);
        }
        c.expect("=", "`=` after the signal path, or ` -> ` after the sender")?;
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
            "`@<tick>`, `  <path>=<value>` (two spaces), `  <from> -> <to>: <message>`, `  * <log entry>` or `end @<tick>`",
        ));
    };
    c.expect_eol("end of line (values with spaces are quoted)")?;
    Ok(parsed)
}

/// The rest of a message, after ` -> `.
fn message<'a>(mut c: Cursor<'a>, from: &'a str, start: usize) -> Result<BodyLine<'a>, LineError> {
    // The colon after it isn't part of the name.
    let is_name = |c: char| is_bare(c) && c != ':';
    let (to, _) = c.take_while(is_name);
    let arrival = if c.eat(" @never") {
        Arrival::Never
    } else if c.eat(" @") {
        let (tick, span) = c.number("a tick number or `never` after `@`")?;
        Arrival::At(tick, span.start - 1..span.end)
    } else {
        Arrival::AtOnce
    };
    c.expect(": ", "a receiver and `: `")?;
    let (name, span) = c.take_while(is_name);
    if name.is_empty() {
        return Err(c.expected("the name of the message"));
    }
    let mut fields = Vec::new();
    while !c.is_eol() {
        c.expect(" ", "a space")?;
        let (field, span) = c.take_while(is_bare);
        if field.is_empty() {
            return Err(c.expected("a field"));
        }
        c.expect("=", "`=` after the field")?;
        fields.push((field, span, c.token("a value")?));
    }
    Ok(BodyLine::Message {
        from,
        to,
        arrival,
        name,
        span: start..span.end,
        fields,
    })
}
