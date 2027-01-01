//! Token scanning within one line: the lowest parser layer.
//!
//! A [`Cursor`] walks a line left to right and hands out tokens with their byte spans, which
//! become the caret in error reports. Whitespace is significant (exactly one space between
//! tokens, two for the change indent), so callers ask for each separator explicitly.

use std::ops::Range;

use super::error::ErrorKind;

/// A byte range within the current line.
pub(super) type Span = Range<usize>;

/// An error within one line; the caller adds the line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineError {
    pub(super) kind: ErrorKind,
    pub(super) span: Span,
}

/// A value, label or header value: bare or quoted, already unescaped.
///
/// `quoted` matters for one case: bare `x` means undefined, quoted `"x"` is the text `x`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Token {
    pub(super) text: String,
    pub(super) quoted: bool,
    pub(super) span: Span,
}

impl Token {
    /// Whether this is the undefined marker, bare `x`.
    pub(super) fn is_undefined(&self) -> bool {
        !self.quoted && self.text == "x"
    }
}

/// Whether `c` may appear in a bare token: the complement of what
/// [`needs_quotes`](super::escape::needs_quotes) looks for.
pub(super) fn is_bare(c: char) -> bool {
    !(c.is_whitespace() || c.is_control() || matches!(c, '"' | '=' | '\\'))
}

/// A position within one line.
pub(super) struct Cursor<'a> {
    line: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub(super) fn new(line: &'a str) -> Self {
        Self { line, pos: 0 }
    }

    pub(super) fn is_eol(&self) -> bool {
        self.pos == self.line.len()
    }

    /// What is left of the line.
    pub(super) fn rest(&self) -> &'a str {
        &self.line[self.pos..]
    }

    pub(super) fn peek(&self) -> Option<char> {
        self.line[self.pos..].chars().next()
    }

    /// Consumes `literal` if the rest of the line starts with it.
    pub(super) fn eat(&mut self, literal: &str) -> bool {
        let found = self.line[self.pos..].starts_with(literal);
        if found {
            self.pos += literal.len();
        }
        found
    }

    /// Consumes `literal` or fails with "expected `what`" at the current position.
    pub(super) fn expect(&mut self, literal: &str, what: &'static str) -> Result<(), LineError> {
        if self.eat(literal) {
            Ok(())
        } else {
            Err(self.error_here(ErrorKind::Expected(what)))
        }
    }

    /// Fails unless the line is fully consumed.
    pub(super) fn expect_eol(&self, what: &'static str) -> Result<(), LineError> {
        if self.is_eol() {
            Ok(())
        } else {
            Err(LineError {
                kind: ErrorKind::Expected(what),
                span: self.pos..self.line.len(),
            })
        }
    }

    /// The longest run of chars matching `pred`, possibly empty.
    pub(super) fn take_while(&mut self, pred: impl Fn(char) -> bool) -> (&'a str, Span) {
        let start = self.pos;
        let len = self.line[start..]
            .find(|c| !pred(c))
            .unwrap_or(self.line.len() - start);
        self.pos += len;
        (&self.line[start..self.pos], start..self.pos)
    }

    /// A non-empty run of ASCII digits as `u64`. Leading zeros are accepted here; the canonical
    /// check rejects them.
    pub(super) fn number(&mut self, what: &'static str) -> Result<(u64, Span), LineError> {
        let (digits, span) = self.take_while(|c| c.is_ascii_digit());
        if digits.is_empty() {
            return Err(self.error_here(ErrorKind::Expected(what)));
        }
        match digits.parse() {
            Ok(n) => Ok((n, span)),
            Err(_) => Err(LineError {
                kind: ErrorKind::NumberTooLarge,
                span,
            }),
        }
    }

    /// A bare or quoted token. A bare token is a non-empty run of [`is_bare`] chars.
    pub(super) fn token(&mut self, what: &'static str) -> Result<Token, LineError> {
        if self.peek() == Some('"') {
            return self.quoted();
        }
        let (text, span) = self.take_while(is_bare);
        if text.is_empty() {
            return Err(self.error_here(ErrorKind::Expected(what)));
        }
        Ok(Token {
            text: text.to_owned(),
            quoted: false,
            span,
        })
    }

    /// A quoted token starting at the current `"`, see the
    /// [escape rules](super::escape). The writer's `\u{…}` choice is not checked here; any
    /// valid escape is decoded, and the canonical check rejects unusual spellings.
    fn quoted(&mut self) -> Result<Token, LineError> {
        let start = self.pos;
        self.pos += 1; // opening quote
        let mut text = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(LineError {
                    kind: ErrorKind::UnterminatedQuote,
                    span: start..self.pos,
                });
            };
            let at = self.pos;
            self.pos += c.len_utf8();
            match c {
                '"' => break,
                '\\' => text.push(self.escape(at)?),
                c => text.push(c),
            }
        }
        Ok(Token {
            text,
            quoted: true,
            span: start..self.pos,
        })
    }

    /// The char of the escape whose backslash is at `start`; the cursor is after the backslash.
    fn escape(&mut self, start: usize) -> Result<char, LineError> {
        let simple = match self.peek() {
            Some('"') => Some('"'),
            Some('\\') => Some('\\'),
            Some('n') => Some('\n'),
            Some('t') => Some('\t'),
            Some('r') => Some('\r'),
            _ => None,
        };
        if let Some(c) = simple {
            self.pos += 1;
            return Ok(c);
        }
        let invalid = |end| LineError {
            kind: ErrorKind::InvalidEscape,
            span: start..end,
        };
        if !self.eat("u{") {
            return Err(invalid(self.pos + self.peek().map_or(0, char::len_utf8)));
        }
        let (hex, _) = self.take_while(|c| c.is_ascii_hexdigit());
        if hex.is_empty() || hex.len() > 6 || !self.eat("}") {
            return Err(invalid(self.pos));
        }
        u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| invalid(self.pos))
    }

    /// "expected `what`" at the current position.
    pub(super) fn expected(&self, what: &'static str) -> LineError {
        self.error_here(ErrorKind::Expected(what))
    }

    fn error_here(&self, kind: ErrorKind) -> LineError {
        let end = self.pos + self.peek().map_or(0, char::len_utf8);
        LineError {
            kind,
            span: self.pos..end,
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::super::escape::write_escaped;
    use super::*;

    fn token(line: &str) -> Result<Token, LineError> {
        let mut cursor = Cursor::new(line);
        let token = cursor.token("a value")?;
        cursor.expect_eol("end of line")?;
        Ok(token)
    }

    #[test]
    fn bare_and_quoted_tokens() {
        let cases: &[(&str, &str, bool)] = &[
            ("Idle", "Idle", false),
            ("Störung", "Störung", false),
            ("x", "x", false),
            (r#""x""#, "x", true),
            (r#""""#, "", true),
            (r#""a b""#, "a b", true),
            (r#""say \"hi\"""#, r#"say "hi""#, true),
            (r#""\\ \n \t \r""#, "\\ \n \t \r", true),
            (r#""\u{7}\u{a0}\u{1F600}""#, "\u{7}\u{a0}\u{1F600}", true),
        ];
        for &(line, text, quoted) in cases {
            let t = token(line).unwrap();
            assert_eq!((t.text.as_str(), t.quoted), (text, quoted), "{line}");
            assert_eq!(t.span, 0..line.len(), "{line}");
        }
    }

    #[test]
    fn token_errors_and_spans() {
        let cases: &[(&str, ErrorKind, Span)] = &[
            ("", ErrorKind::Expected("a value"), 0..0),
            ("=1", ErrorKind::Expected("a value"), 0..1),
            ("a b", ErrorKind::Expected("end of line"), 1..3),
            (r#""abc"#, ErrorKind::UnterminatedQuote, 0..4),
            (r#""a\q""#, ErrorKind::InvalidEscape, 2..4),
            (r#""a\"#, ErrorKind::InvalidEscape, 2..3),
            (r#""\u{}""#, ErrorKind::InvalidEscape, 1..4),
            (r#""\u{d800}""#, ErrorKind::InvalidEscape, 1..9),
            (r#""\u{1234567}""#, ErrorKind::InvalidEscape, 1..11),
            (r#""\u{12""#, ErrorKind::InvalidEscape, 1..6),
        ];
        for (line, kind, span) in cases {
            let err = token(line).unwrap_err();
            assert_eq!((&err.kind, &err.span), (kind, span), "{line}");
        }
    }

    #[test]
    fn numbers() {
        let mut c = Cursor::new("18446744073709551615");
        assert_eq!(c.number("n"), Ok((u64::MAX, 0..20)));
        let mut c = Cursor::new("18446744073709551616");
        assert_eq!(c.number("n").unwrap_err().kind, ErrorKind::NumberTooLarge);
        let mut c = Cursor::new("@1");
        assert_eq!(c.number("n").unwrap_err().span, 0..1);
    }

    proptest! {
        /// Reading what the writer escaped gives back the original text.
        #[test]
        fn reads_what_the_writer_writes(s in any::<String>()) {
            let mut line = String::new();
            write_escaped(&mut line, &s).unwrap();
            let t = token(&line).unwrap();
            prop_assert_eq!(&t.text, &s);
            prop_assert_eq!(t.is_undefined(), false);
        }
    }
}
