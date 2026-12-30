//! Text → [`Snapshot`]: sections, meaning, and the canonical check. The top parser layer.
//!
//! 1. Split into lines; trailing whitespace and `\r` are dropped (Windows checkouts).
//! 2. Walk the sections `---` header `---`, declarations, blank line, body, `end`. Each line is
//!    parsed by [`line`](super::line); this module checks meaning and feeds the
//!    [`RecordingBuilder`], which owns the recording invariants.
//! 3. **Canonical check:** write the result back and compare line by line. The first differing
//!    line is the error, with the writer's version as help. This rejects every spelling the writer
//!    wouldn't produce (`007`, unneeded quotes, hints in another order, …) without a rule for each,
//!    and guarantees: if `parse(s)` succeeds, writing the result gives `s` back.
//!
//! Errors that have a better message than "not canonical" are checked explicitly in step 2:
//! repeated values, wrong order within a tick, empty ticks.

use std::collections::HashSet;
use std::time::Duration;

use super::error::{ErrorKind, ParseError};
use super::lex::{LineError, Span, Token};
use super::line::{
    AnnotationLine, BodyLine, EdgeItem, Item, SignalLine, annotation_line, body_line, header_line,
    is_annotation_line, signal_line,
};
use super::{FORMAT_VERSION, Header, Snapshot};
use crate::annotation::{Annotation, AnnotationKind, Edge, Trigger};
use crate::recording::builder::{BuildError, RecordingBuilder, SetOutcome};
use crate::signal::{Interpolation, Kind, Radix, Scale, SignalDecl, SignalId, SignalPath};
use crate::time::{Tick, TimeUnit, Timebase};
use crate::value::{Value, parse_fixed};

/// Parses a whole snapshot file. See the [module docs](self).
pub(super) fn parse(text: &str) -> Result<Snapshot, ParseError> {
    const START: &str = "`---` starting the header";
    let mut lines = Lines::new(text);
    let first = lines.next().ok_or_else(|| lines.eof(START))?;
    if first.text != "---" {
        return Err(first.error(first.whole(), ErrorKind::Expected(START)));
    }
    let (header, timebase, description) = header(&mut lines)?;
    let mut builder = RecordingBuilder::new(timebase);
    if let Some(description) = description {
        builder.describe(&description);
    }
    declarations(&mut lines, &mut builder)?;
    let (end, end_line, end_span) = body(&mut lines, &mut builder)?;
    if let Some(extra) = lines.next() {
        return Err(extra.error(extra.whole(), ErrorKind::TrailingContent));
    }
    let recording = builder
        .finish(end)
        .map_err(|e| end_line.error(end_span, ErrorKind::Build(e)))?;
    let snapshot = Snapshot { header, recording };
    check_canonical(text, &lines.lines, &snapshot)?;
    Ok(snapshot)
}

/// The lines of the file, with a read position.
struct Lines<'a> {
    lines: Vec<&'a str>,
    next: usize,
}

/// One line and its 1-based number, for error reports.
#[derive(Clone, Copy)]
struct Line<'a> {
    number: usize,
    text: &'a str,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let lines = if text.is_empty() {
            Vec::new()
        } else {
            let text = text.strip_suffix('\n').unwrap_or(text);
            text.split('\n').map(str::trim_end).collect()
        };
        Self { lines, next: 0 }
    }

    fn next(&mut self) -> Option<Line<'a>> {
        let text = self.lines.get(self.next)?;
        self.next += 1;
        Some(Line {
            number: self.next,
            text,
        })
    }

    /// "Unexpected end of file" on the line after the last one.
    fn eof(&self, expected: &'static str) -> ParseError {
        ParseError::new(
            self.lines.len() + 1,
            "",
            0..0,
            ErrorKind::UnexpectedEof(expected),
        )
    }
}

impl Line<'_> {
    fn whole(&self) -> Span {
        0..self.text.len()
    }

    fn error(&self, span: Span, kind: ErrorKind) -> ParseError {
        ParseError::new(self.number, self.text, span, kind)
    }

    fn err(&self, e: LineError) -> ParseError {
        self.error(e.span, e.kind)
    }
}

/// The header up to and including the closing `---`. The timebase and description are part of
/// the recording, so they are returned separately.
fn header(lines: &mut Lines) -> Result<(Header, Timebase, Option<String>), ParseError> {
    let line = lines.next().ok_or_else(|| lines.eof("`version: 1`"))?;
    let version = match header_line(line.text) {
        Ok(kv) if kv.key == "version" => kv.value,
        Err(e) if line.text.starts_with("version") => return Err(line.err(e)),
        _ => return Err(line.error(line.whole(), ErrorKind::MissingVersion)),
    };
    match version.text.parse::<u32>() {
        Ok(v) if (1..=FORMAT_VERSION).contains(&v) => {}
        Ok(v) if v > FORMAT_VERSION => {
            return Err(line.error(version.span, ErrorKind::UnsupportedVersion(v)));
        }
        _ => return Err(line.error(version.span, ErrorKind::InvalidVersion)),
    }

    let mut header = Header::default();
    let mut timebase = Timebase::ticks();
    let mut description = None;
    let mut seen = HashSet::from(["version"]);
    loop {
        let line = lines
            .next()
            .ok_or_else(|| lines.eof("`---` ending the header"))?;
        if line.text == "---" {
            return Ok((header, timebase, description));
        }
        let kv = header_line(line.text).map_err(|e| line.err(e))?;
        if !seen.insert(kv.key) {
            return Err(line.error(kv.key_span, ErrorKind::DuplicateKey(kv.key.into())));
        }
        let Token { text, span, .. } = kv.value;
        match kv.key {
            "source" => header.source = Some(text),
            "expression" => header.expression = Some(text),
            "description" => description = Some(text),
            "time-unit" => {
                timebase.unit = match text.as_str() {
                    "tick" => TimeUnit::Tick,
                    "cycle" => TimeUnit::Cycle,
                    _ => return Err(line.error(span, ErrorKind::InvalidTimeUnit(text))),
                };
            }
            "period" => match parse_duration(&text) {
                Some(period) => timebase.period = Some(period),
                None => return Err(line.error(span, ErrorKind::InvalidPeriod(text))),
            },
            key => header
                .insert_extra(key, &text)
                .map_err(|e| line.error(kv.key_span, ErrorKind::InvalidKey(e)))?,
        }
    }
}

/// `10ms` → 10 milliseconds. Units: `s`, `ms`, `us`, `ns`.
fn parse_duration(text: &str) -> Option<Duration> {
    let split = text.find(|c: char| !c.is_ascii_digit())?;
    let (digits, unit) = text.split_at(split);
    let nanos_per_unit: u128 = match unit {
        "s" => 1_000_000_000,
        "ms" => 1_000_000,
        "us" => 1_000,
        "ns" => 1,
        _ => return None,
    };
    let nanos = digits.parse::<u128>().ok()?.checked_mul(nanos_per_unit)?;
    let secs = u64::try_from(nanos / 1_000_000_000).ok()?;
    let rest = u32::try_from(nanos % 1_000_000_000).ok()?;
    Some(Duration::new(secs, rest))
}

/// `signal` lines up to and including the blank line.
fn declarations(lines: &mut Lines, builder: &mut RecordingBuilder) -> Result<(), ParseError> {
    loop {
        let line = lines
            .next()
            .ok_or_else(|| lines.eof("a blank line ending the declarations"))?;
        if line.text.is_empty() {
            return Ok(());
        }
        if is_annotation_line(line.text) {
            let parsed = annotation_line(line.text).map_err(|e| line.err(e))?;
            let annotation = annotation(&parsed, builder).map_err(|e| line.err(e))?;
            builder.annotate(annotation).map_err(|e| {
                line.error(
                    parsed.label.span.start..line.text.len(),
                    ErrorKind::Build(e),
                )
            })?;
            continue;
        }
        let signal = signal_line(line.text).map_err(|e| line.err(e))?;
        let decl = declaration(&signal).map_err(|e| line.err(e))?;
        builder.declare(decl).map_err(|e| {
            let span = match e {
                BuildError::Kind { .. } => signal.kind_span.start..line.text.len(),
                _ => signal.path_span.clone(),
            };
            line.error(span, ErrorKind::Build(e))
        })?;
    }
}

/// The meaning of a `marker` or `ruler` line; the builder checks that the edges fit.
fn annotation(line: &AnnotationLine, builder: &RecordingBuilder) -> Result<Annotation, LineError> {
    let mut triggers = Vec::new();
    for event in &line.events {
        let id = builder.lookup(event.path).ok_or_else(|| {
            fail(
                &event.path_span,
                ErrorKind::UnknownSignal(event.path.into()),
            )
        })?;
        let edge = match &event.edge {
            EdgeItem::Named("rise", _) => Edge::Rise,
            EdgeItem::Named("fall", _) => Edge::Fall,
            EdgeItem::Named("change", _) => Edge::Change,
            EdgeItem::Named(other, span) => {
                return Err(invalid(
                    span,
                    format!("unknown edge `{other}`, expected `rise`, `fall` or `change`"),
                ));
            }
            EdgeItem::Value(token) => {
                let decl = builder
                    .decl(id)
                    .map_err(|e| fail(&event.path_span, ErrorKind::Build(e)))?;
                Edge::Becomes(value_for(decl, token).map_err(|kind| fail(&token.span, kind))?)
            }
        };
        triggers.push(Trigger { id, edge });
    }
    let kind = match <[Trigger; 2]>::try_from(triggers) {
        Ok([from, to]) => AnnotationKind::Ruler(from, to),
        Err(mut one) => AnnotationKind::Marker(one.remove(0)),
    };
    Ok(Annotation {
        label: line.label.text.as_str().into(),
        kind,
    })
}

/// A [`LineError`] at `span`.
fn fail(span: &Span, kind: ErrorKind) -> LineError {
    LineError {
        kind,
        span: span.clone(),
    }
}

/// An [`ErrorKind::InvalidParam`] at `span`.
fn invalid(span: &Span, message: String) -> LineError {
    fail(span, ErrorKind::InvalidParam(message))
}

/// A `name=value` item of a declaration.
type Param<'a> = (&'a str, &'a Span, &'a Token);

/// The meaning of a `signal` line: path, kind with its parameters, hints.
fn declaration(signal: &SignalLine) -> Result<SignalDecl, LineError> {
    let path = SignalPath::new(signal.path)
        .map_err(|e| fail(&signal.path_span, ErrorKind::InvalidPath(e)))?;

    let mut positional: Vec<&Token> = Vec::new();
    let mut params: Vec<Param> = Vec::new();
    for item in &signal.items {
        match item {
            Item::Positional(token) => positional.push(token),
            Item::Param {
                name,
                name_span,
                value,
            } => {
                if params.iter().any(|(n, ..)| n == name) {
                    return Err(invalid(name_span, format!("`{name}` is given twice")));
                }
                params.push((name, name_span, value));
            }
        }
    }

    let kind = kind(signal, &mut positional, &params)?;
    if let Some(extra) = positional.first() {
        return Err(invalid(
            &extra.span,
            format!("unexpected parameter `{}`", extra.text),
        ));
    }
    let mut decl = SignalDecl::new(path, kind);
    for param in params {
        hint(&mut decl, param)?;
    }
    Ok(decl)
}

/// The kind with its parameters: int width and enum labels from `positional` (consumed), real
/// precision from `prec=`.
fn kind(
    signal: &SignalLine,
    positional: &mut Vec<&Token>,
    params: &[Param],
) -> Result<Kind, LineError> {
    Ok(match signal.kind {
        "bool" => Kind::Bool,
        "text" => Kind::Text,
        "enum" => Kind::Enum {
            variants: positional
                .drain(..)
                .map(|t| t.text.as_str().into())
                .collect(),
        },
        "int" => {
            if positional.is_empty() {
                return Err(invalid(
                    &signal.kind_span,
                    "`int` needs a width like `u8` or `i16`".into(),
                ));
            }
            let width = positional.remove(0);
            let parsed = match width.text.split_at_checked(1) {
                Some(("u", bits)) if !width.quoted => bits.parse().ok().map(|b| (false, b)),
                Some(("i", bits)) if !width.quoted => bits.parse().ok().map(|b| (true, b)),
                _ => None,
            };
            let Some((signed, bits)) = parsed else {
                return Err(invalid(
                    &width.span,
                    format!(
                        "invalid int width `{}`, expected `u1`..`u127` or `i1`..`i128`",
                        width.text
                    ),
                ));
            };
            Kind::Int { signed, bits }
        }
        "real" => {
            let Some((_, _, value)) = params.iter().find(|(n, ..)| *n == "prec") else {
                return Err(invalid(
                    &signal.kind_span,
                    "`real` needs `prec=<decimal places>`".into(),
                ));
            };
            let prec = value
                .text
                .parse()
                .map_err(|_| invalid(&value.span, format!("invalid precision `{}`", value.text)))?;
            Kind::Real { prec }
        }
        other => {
            return Err(fail(
                &signal.kind_span,
                ErrorKind::UnknownKind(other.into()),
            ));
        }
    })
}

/// Applies one `name=value` item. `prec` was already used by [`kind`].
fn hint(decl: &mut SignalDecl, (name, name_span, value): Param) -> Result<(), LineError> {
    match (name, &decl.kind) {
        ("prec", Kind::Real { .. }) => {}
        ("unit", _) => decl.display.unit = Some(value.text.as_str().into()),
        ("radix", Kind::Int { .. }) => {
            decl.display.radix = match value.text.as_str() {
                "hex" => Radix::Hex,
                "bin" => Radix::Bin,
                other => {
                    return Err(invalid(
                        &value.span,
                        format!("invalid radix `{other}`, expected `hex` or `bin`"),
                    ));
                }
            };
        }
        ("scale", Kind::Int { .. } | Kind::Real { .. }) => {
            decl.display.scale = match value.text.as_str() {
                "linear" => Scale::Linear,
                "symlog" => Scale::SymLog,
                other => {
                    return Err(invalid(
                        &value.span,
                        format!("invalid scale `{other}`, expected `symlog`"),
                    ));
                }
            };
        }
        ("interp", Kind::Int { .. } | Kind::Real { .. }) => {
            decl.display.interpolation = match value.text.as_str() {
                "step" => Interpolation::Step,
                "linear" => Interpolation::Linear,
                other => {
                    return Err(invalid(
                        &value.span,
                        format!("invalid interpolation `{other}`, expected `linear`"),
                    ));
                }
            };
        }
        ("guide", Kind::Int { .. } | Kind::Real { .. }) => {
            let path = SignalPath::new(&value.text)
                .map_err(|e| fail(&value.span, ErrorKind::InvalidPath(e)))?;
            decl.display.guide = Some(path);
        }
        ("guide", _) => {
            return Err(invalid(
                name_span,
                "`guide` only applies to int and real signals".into(),
            ));
        }
        ("interp", _) => {
            return Err(invalid(
                name_span,
                "`interp` only applies to int and real signals".into(),
            ));
        }
        ("scale", _) => {
            return Err(invalid(
                name_span,
                "`scale` only applies to int and real signals".into(),
            ));
        }
        ("tol", Kind::Real { prec }) => {
            let tolerance = parse_fixed(&value.text, *prec).ok_or_else(|| {
                invalid(
                    &value.span,
                    format!(
                        "invalid tolerance `{}`, expected a decimal with {prec} decimal places",
                        value.text
                    ),
                )
            })?;
            if tolerance < 0 {
                return Err(invalid(
                    &value.span,
                    "tolerance must not be negative".into(),
                ));
            }
            decl.compare.tolerance = tolerance;
        }
        ("prec" | "tol", _) => {
            return Err(invalid(
                name_span,
                format!("`{name}` only applies to real signals"),
            ));
        }
        ("radix", _) => {
            return Err(invalid(
                name_span,
                "`radix` only applies to int signals".into(),
            ));
        }
        (other, _) => return Err(fail(name_span, ErrorKind::UnknownParam(other.into()))),
    }
    Ok(())
}

/// The tick currently receiving changes.
struct OpenTick<'a> {
    tick: Tick,
    line: Line<'a>,
    /// Index of the last signal changed in this tick, for the order check.
    last: Option<usize>,
    /// Whether the tick has log entries.
    logged: bool,
}

/// Body lines up to and including `end`. Returns the end tick and where it was written.
fn body<'a>(
    lines: &mut Lines<'a>,
    builder: &mut RecordingBuilder,
) -> Result<(Tick, Line<'a>, Span), ParseError> {
    let mut open: Option<OpenTick> = None;
    let empty_tick = |open: &OpenTick| {
        open.line
            .error(open.line.whole(), ErrorKind::EmptyTick(open.tick))
    };
    loop {
        let line = lines.next().ok_or_else(|| lines.eof("`end @<tick>`"))?;
        match body_line(line.text).map_err(|e| line.err(e))? {
            BodyLine::Tick(t, span) => {
                let tick = Tick(t);
                if let Some(prev) = &open {
                    if prev.last.is_none() && !prev.logged {
                        return Err(empty_tick(prev));
                    }
                    if tick <= prev.tick {
                        let kind = ErrorKind::TickNotIncreasing {
                            prev: prev.tick,
                            tick,
                        };
                        return Err(line.error(span, kind));
                    }
                }
                builder
                    .advance(tick)
                    .map_err(|e| line.error(span, ErrorKind::Build(e)))?;
                open = Some(OpenTick {
                    tick,
                    line,
                    last: None,
                    logged: false,
                });
            }
            BodyLine::Log(text, span) => {
                let Some(current) = open.as_mut() else {
                    return Err(line.error(line.whole(), ErrorKind::ChangeBeforeTick));
                };
                builder
                    .log(text)
                    .map_err(|e| line.error(span, ErrorKind::Build(e)))?;
                current.logged = true;
            }
            BodyLine::Change {
                path,
                path_span,
                value,
            } => {
                let Some(current) = open.as_mut() else {
                    return Err(line.error(line.whole(), ErrorKind::ChangeBeforeTick));
                };
                let id = builder.lookup(path).ok_or_else(|| {
                    line.error(path_span.clone(), ErrorKind::UnknownSignal(path.into()))
                })?;
                if let Some(last) = current.last {
                    if id.index() == last {
                        let kind = ErrorKind::DuplicateChange(path.into());
                        return Err(line.error(path_span, kind));
                    }
                    if id.index() < last {
                        let after = builder
                            .decl(SignalId::from_index(last))
                            .map_or_else(|_| String::new(), |d| d.path.to_string());
                        let kind = ErrorKind::OutOfOrder {
                            path: path.into(),
                            after,
                        };
                        return Err(line.error(path_span, kind));
                    }
                }
                let decl = builder
                    .decl(id)
                    .map_err(|e| line.error(path_span.clone(), ErrorKind::Build(e)))?;
                let parsed =
                    value_for(decl, &value).map_err(|kind| line.error(value.span.clone(), kind))?;
                match builder.set(id, parsed) {
                    Ok(SetOutcome::Changed) => current.last = Some(id.index()),
                    Ok(SetOutcome::Unchanged | SetOutcome::Replaced) => {
                        let kind = ErrorKind::UnchangedValue(path.into());
                        return Err(line.error(path_span.start..value.span.end, kind));
                    }
                    Err(e) => return Err(line.error(value.span, ErrorKind::Build(e))),
                }
            }
            BodyLine::End(t, span) => {
                if let Some(prev) = &open {
                    if prev.last.is_none() && !prev.logged {
                        return Err(empty_tick(prev));
                    }
                }
                return Ok((Tick(t), line, span));
            }
        }
    }
}

/// The value a token denotes for a signal of `decl`'s kind. Range checks are left to the
/// builder.
fn value_for(decl: &SignalDecl, token: &Token) -> Result<Value, ErrorKind> {
    if token.is_undefined() {
        return Ok(Value::Undefined);
    }
    let invalid = |expected: String| ErrorKind::InvalidValue {
        path: decl.path.to_string(),
        expected,
    };
    let text = token.text.as_str();
    match &decl.kind {
        Kind::Bool => match (token.quoted, text) {
            (false, "0") => Ok(Value::Bool(false)),
            (false, "1") => Ok(Value::Bool(true)),
            _ => Err(invalid("`0`, `1` or `x`".into())),
        },
        Kind::Int { .. } => match text.parse() {
            Ok(i) if !token.quoted => Ok(Value::Int(i)),
            _ => Err(invalid("an integer or `x`".into())),
        },
        Kind::Enum { variants } => match variants.iter().position(|v| **v == *text) {
            Some(i) => Ok(Value::Enum(
                u32::try_from(i).expect("variant count fits u32"),
            )),
            None => Err(ErrorKind::UnknownLabel {
                path: decl.path.to_string(),
                label: text.into(),
            }),
        },
        Kind::Real { prec } => match parse_fixed(text, *prec) {
            Some(v) if !token.quoted => Ok(Value::Real(v)),
            _ => Err(invalid(format!(
                "a decimal with exactly {prec} decimal places, or `x`"
            ))),
        },
        Kind::Text => Ok(Value::Text(text.into())),
    }
}

/// Step 3 of the [module docs](self): the input must be exactly what the writer produces for
/// the parsed snapshot, apart from trailing whitespace and `\r`.
fn check_canonical(text: &str, lines: &[&str], snapshot: &Snapshot) -> Result<(), ParseError> {
    let written = snapshot.to_string();
    let written: Vec<&str> = written.lines().collect();
    let differs = (0..lines.len().max(written.len())).find(|&i| lines.get(i) != written.get(i));
    if let Some(i) = differs {
        let input = lines.get(i).copied().unwrap_or("");
        let expected = written.get(i).copied().unwrap_or("").to_owned();
        return Err(ParseError::new(
            i + 1,
            input,
            0..input.len(),
            ErrorKind::NotCanonical { expected },
        ));
    }
    if !text.ends_with('\n') {
        let last = lines.last().copied().unwrap_or("");
        return Err(ParseError::new(
            lines.len(),
            last,
            last.len()..last.len(),
            ErrorKind::MissingFinalNewline,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use proptest::prelude::*;
    use proptest::sample::Index;

    use super::*;
    use crate::recording::arbitrary;

    /// The input with trailing whitespace dropped and `\n` endings: what the parser compares.
    fn normalized(text: &str) -> String {
        Lines::new(text)
            .lines
            .iter()
            .flat_map(|l| [*l, "\n"])
            .collect()
    }

    #[test]
    fn error_positions() {
        let base = "---\nversion: 1\ntime-unit: tick\n---\nsignal a bool\n\n";
        let cases: &[(&str, usize, usize)] = &[
            ("@0\n  a=0\nend @1\nx\n", 10, 1),
            ("@0\n  a=x\nend @1\n", 8, 3),
            ("@0\n  a=0\n", 9, 1),
        ];
        for &(body, line, column) in cases {
            let err = parse(&format!("{base}{body}")).unwrap_err();
            assert_eq!((err.line(), err.column()), (line, column), "{body:?}");
        }
    }

    #[test]
    fn tolerates_crlf_and_trailing_whitespace() {
        let text = "---\r\nversion: 1 \r\ntime-unit: tick\t\r\n---\r\nsignal a bool  \r\n \r\n\
                    @0\r\n  a=1\r\nend @1 \r\n";
        let snapshot = parse(text).unwrap();
        assert_eq!(snapshot.to_string(), normalized(text));
    }

    /// Every invalid corpus file fails with the error kind its name starts with, and every
    /// reachable kind has a file.
    #[test]
    fn invalid_corpus_covers_every_error_kind() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/format/invalid");
        let mut covered = HashSet::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "wave") {
                continue;
            }
            let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let tag = stem.split("--").next().unwrap().to_owned();
            let err = parse(&std::fs::read_to_string(&path).unwrap()).unwrap_err();
            assert_eq!(err.kind().tag(), tag, "{stem}: {err}");
            covered.insert(tag);
        }
        for tag in ErrorKind::TAGS {
            assert!(covered.contains(tag), "no invalid corpus file for `{tag}`");
        }
    }

    /// A small edit of a valid file.
    #[derive(Debug, Clone)]
    enum Mutation {
        DeleteLine(Index),
        DuplicateLine(Index),
        SwapLines(Index, Index),
        Truncate(Index),
        RemoveChar(Index),
        InsertChar(Index, char),
    }

    fn mutation() -> impl Strategy<Value = Mutation> {
        let chars = vec![
            ' ', '\t', '\n', '\r', '"', '\\', '=', '@', '-', '.', ':', '0', '9', 'x', 'é', '\u{a0}',
        ];
        prop_oneof![
            any::<Index>().prop_map(Mutation::DeleteLine),
            any::<Index>().prop_map(Mutation::DuplicateLine),
            (any::<Index>(), any::<Index>()).prop_map(|(a, b)| Mutation::SwapLines(a, b)),
            any::<Index>().prop_map(Mutation::Truncate),
            any::<Index>().prop_map(Mutation::RemoveChar),
            (any::<Index>(), prop::sample::select(chars))
                .prop_map(|(i, c)| Mutation::InsertChar(i, c)),
        ]
    }

    fn mutate(text: &str, m: &Mutation) -> String {
        let mut lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
        let mut bounds: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        bounds.push(text.len());
        let at = |i: &Index| *i.get(&bounds);
        if text.is_empty() {
            return text.to_owned();
        }
        match m {
            Mutation::DeleteLine(i) => {
                lines.remove(i.index(lines.len()));
            }
            Mutation::DuplicateLine(i) => {
                let i = i.index(lines.len());
                lines.insert(i, lines[i].clone());
            }
            Mutation::SwapLines(a, b) => {
                let (a, b) = (a.index(lines.len()), b.index(lines.len()));
                lines.swap(a, b);
            }
            Mutation::Truncate(i) => return text[..at(i)].to_owned(),
            Mutation::RemoveChar(i) => {
                let mut s = text.to_owned();
                if at(i) < s.len() {
                    s.remove(at(i));
                }
                return s;
            }
            Mutation::InsertChar(i, c) => {
                let mut s = text.to_owned();
                s.insert(at(i), *c);
                return s;
            }
        }
        lines.concat()
    }

    proptest! {
        /// P1: reading what the writer wrote gives the same snapshot.
        #[test]
        fn round_trip(snapshot in arbitrary::snapshot()) {
            prop_assert_eq!(parse(&snapshot.to_string()), Ok(snapshot));
        }

        /// Trailing whitespace and `\r\n` don't change the result.
        #[test]
        fn tolerated_whitespace(
            snapshot in arbitrary::snapshot(),
            suffixes in prop::collection::vec(prop::sample::select(vec!["", " ", "\t", "\r", " \r"]), 64),
        ) {
            let text: String = snapshot
                .to_string()
                .lines()
                .zip(suffixes.iter().cycle())
                .flat_map(|(line, suffix)| [line, *suffix, "\n"])
                .collect();
            prop_assert_eq!(parse(&text), Ok(snapshot));
        }

        /// P4: other whitespace changes are errors: an extra leading space, or a tab instead of
        /// the first space.
        #[test]
        fn strict_whitespace(snapshot in arbitrary::snapshot(), pick in any::<Index>(), tab in any::<bool>()) {
            let text = snapshot.to_string();
            let mut lines: Vec<String> = text.lines().map(String::from).collect();
            let candidates: Vec<usize> = (0..lines.len())
                .filter(|&i| if tab { lines[i].contains(' ') } else { !lines[i].is_empty() })
                .collect();
            let i = *pick.get(&candidates);
            lines[i] = if tab { lines[i].replacen(' ', "\t", 1) } else { format!(" {}", lines[i]) };
            let mutated: String = lines.iter().flat_map(|l| [l.as_str(), "\n"]).collect();
            prop_assert!(parse(&mutated).is_err(), "accepted:\n{}", mutated);
        }

        /// P3: edits of valid files never panic, and whatever is accepted is canonical: writing
        /// it gives the input back.
        #[test]
        fn mutations_never_panic(snapshot in arbitrary::snapshot(), mutations in prop::collection::vec(mutation(), 1..4)) {
            let mut text = snapshot.to_string();
            for m in &mutations {
                text = mutate(&text, m);
            }
            if let Ok(parsed) = parse(&text) {
                prop_assert_eq!(parsed.to_string(), normalized(&text));
            }
        }

        /// P3 for arbitrary text.
        #[test]
        fn arbitrary_text_never_panics(text in any::<String>()) {
            let _ = parse(&text);
        }
    }
}
