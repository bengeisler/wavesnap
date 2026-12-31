//! Signal declarations: names, kinds, units.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::fmt;
use std::ops::Range;
use std::str::FromStr;

use crate::time::Tick;
use crate::view::Radix;

/// Maximum number of decimal places of a [`Kind::Real`] signal.
///
/// Reals are stored as `i64` (value × 10^prec). With at most 9 decimal places, at least 9 digits
/// remain for the integer part (up to ±9 223 372 036.854775807 at prec 9).
pub const MAX_PREC: u8 = 9;

/// A validated signal name: `[A-Za-z0-9_]+` segments joined by `.`.
///
/// Dots group signals in renders: `pump.motor.on` belongs to the groups `pump` and `pump.motor`.
/// Array elements are plain numeric segments: `valves.0`, `valves.1`, …
///
/// ```
/// use wavesnap::{PathError, SignalPath};
///
/// let path = SignalPath::new("pump.motor.on")?;
/// assert_eq!(path.segments().collect::<Vec<_>>(), ["pump", "motor", "on"]);
/// assert_eq!(path.to_string(), "pump.motor.on");
///
/// assert!(SignalPath::new("valves.0").is_ok());
/// assert_eq!(SignalPath::new("pump..on"), Err(PathError::EmptySegment));
/// assert_eq!(SignalPath::new("pump-on"), Err(PathError::InvalidChar('-')));
/// # Ok::<(), PathError>(())
/// ```
///
/// Within one recording, a path can't be both a signal and a group: declaring `pump` and
/// `pump.on` is rejected, because `pump` couldn't be shown as both a row and a group.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignalPath(Box<str>);

impl SignalPath {
    /// Validates and creates a path.
    ///
    /// # Errors
    /// If the path is empty, has an empty segment or contains a character outside `[A-Za-z0-9_.]`.
    pub fn new(path: &str) -> Result<Self, PathError> {
        if path.is_empty() {
            return Err(PathError::Empty);
        }
        for segment in path.split('.') {
            if segment.is_empty() {
                return Err(PathError::EmptySegment);
            }
            if let Some(c) = segment
                .chars()
                .find(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
            {
                return Err(PathError::InvalidChar(c));
            }
        }
        Ok(Self(path.into()))
    }

    /// The path as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The dot-separated segments, outermost first.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('.')
    }

    /// All groups this path belongs to, outermost first: `a.b.c` → `a`, `a.b`.
    pub(crate) fn groups(&self) -> impl Iterator<Item = &str> {
        self.0.match_indices('.').map(|(i, _)| &self.0[..i])
    }
}

impl fmt::Display for SignalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Same as [`SignalPath::new`].
impl FromStr for SignalPath {
    type Err = PathError;

    fn from_str(path: &str) -> Result<Self, PathError> {
        Self::new(path)
    }
}

impl AsRef<str> for SignalPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for SignalPath {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// Why a string is not a valid [`SignalPath`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathError {
    /// The path is empty.
    Empty,
    /// The path starts or ends with `.` or contains `..`.
    EmptySegment,
    /// The path contains a character outside `[A-Za-z0-9_.]`.
    InvalidChar(char),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::Empty => f.write_str("path is empty"),
            PathError::EmptySegment => f.write_str("path has an empty segment"),
            PathError::InvalidChar(c) => write!(f, "invalid character {c:?}"),
        }
    }
}

impl std::error::Error for PathError {}

/// The type of a signal. Determines which [`Value`](crate::Value) variant it holds.
///
/// | Kind | Value | Recorder |
/// |---|---|---|
/// | `Bool` | `Value::Bool` | [`Recorder::bool`](crate::Recorder::bool) |
/// | `Int` | `Value::Int` | [`Recorder::int`](crate::Recorder::int) |
/// | `Enum` | `Value::Enum` (index into `variants`) | [`Recorder::enumeration`](crate::Recorder::enumeration) |
/// | `Real` | `Value::Real` (fixed point) | [`Recorder::real`](crate::Recorder::real) |
/// | `Text` | `Value::Text` | [`Recorder::text`](crate::Recorder::text) |
///
/// Any kind can additionally be [`Value::Undefined`](crate::Value::Undefined).
///
/// ```
/// use wavesnap::{Kind, Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let level = rec.int::<u8>("tank.level");
/// let recording = rec.finish();
/// assert_eq!(recording.decl(level.id()).kind, Kind::Int { signed: false, bits: 8 });
/// assert_eq!(recording.decl(level.id()).kind.keyword(), "int");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    /// A digital line.
    Bool,
    /// An integer of the given width. Signed: 1..=128 bits, unsigned: 1..=127 bits.
    Int {
        /// Two's complement range if `true`, `0..2^bits` otherwise.
        signed: bool,
        /// Width in bits.
        bits: u8,
    },
    /// Named states. Values refer to variants by index.
    Enum {
        /// Variant labels, unique and non-empty.
        variants: Vec<Box<str>>,
    },
    /// A fixed-point number with `prec` decimal places (at most [`MAX_PREC`]).
    Real {
        /// Decimal places.
        prec: u8,
    },
    /// Free text.
    Text,
}

impl Kind {
    /// The keyword used in snapshot files: `bool`, `int`, `enum`, `real` or `text`.
    #[must_use]
    pub fn keyword(&self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::Int { .. } => "int",
            Kind::Enum { .. } => "enum",
            Kind::Real { .. } => "real",
            Kind::Text => "text",
        }
    }

    /// The decimal places of a number, 0 for ints; `None` if it isn't one.
    pub(crate) fn decimals(&self) -> Option<u8> {
        match self {
            Kind::Int { .. } => Some(0),
            Kind::Real { prec } => Some(*prec),
            Kind::Bool | Kind::Enum { .. } | Kind::Text => None,
        }
    }

    /// Checks the kind's limits: int widths, `prec ≤ MAX_PREC`, enum labels non-empty and unique.
    ///
    /// Called by the builder on every declaration and by `Recording::check_invariants`.
    pub(crate) fn validate(&self) -> Result<(), KindError> {
        match self {
            Kind::Int { signed, bits } => {
                let max = if *signed { 128 } else { 127 };
                if !(1..=max).contains(bits) {
                    return Err(KindError::IntBits {
                        signed: *signed,
                        bits: *bits,
                    });
                }
            }
            Kind::Real { prec } if *prec > MAX_PREC => return Err(KindError::Prec(*prec)),
            Kind::Enum { variants } => {
                let mut seen = HashSet::new();
                for label in variants {
                    validate_label(label)?;
                    if !seen.insert(label) {
                        return Err(KindError::DuplicateVariant(label.clone()));
                    }
                }
            }
            Kind::Bool | Kind::Real { .. } | Kind::Text => {}
        }
        Ok(())
    }
}

/// Checks a single enum label. Labels may contain any characters (files quote them as needed),
/// but must not be empty.
pub(crate) fn validate_label(label: &str) -> Result<(), KindError> {
    if label.is_empty() {
        Err(KindError::EmptyVariant)
    } else {
        Ok(())
    }
}

/// Why a [`Kind`] is invalid. Crate-private; surfaces as a recorder panic or a parse error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KindError {
    IntBits { signed: bool, bits: u8 },
    Prec(u8),
    EmptyVariant,
    DuplicateVariant(Box<str>),
}

impl fmt::Display for KindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KindError::IntBits { signed: true, bits } => {
                write!(f, "signed int must have 1..=128 bits, got {bits}")
            }
            KindError::IntBits {
                signed: false,
                bits,
            } => write!(f, "unsigned int must have 1..=127 bits, got {bits}"),
            KindError::Prec(prec) => write!(f, "prec must be at most {MAX_PREC}, got {prec}"),
            KindError::EmptyVariant => f.write_str("enum variant label is empty"),
            KindError::DuplicateVariant(label) => write!(f, "duplicate enum variant {label:?}"),
        }
    }
}

/// How far the values of a signal may differ from the accepted ones: one number for the whole recording, or
/// another one per section, see [`Recorder::tolerance`](crate::Recorder::tolerance). The default is 0
/// everywhere.
///
/// Numbers are in units of the last decimal place: 5 for 0.05 at `prec` 2.
///
/// ```
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let pressure = rec.real("pressure", 2);
/// rec.set(pressure, 0.2);
/// rec.tolerance(pressure, 0.05);
/// rec.tick(4);
/// rec.tolerance(pressure, 0.2); // it rises
/// let recording = rec.finish();
///
/// let tolerance = &recording.decl(pressure.id()).tolerance;
/// assert_eq!((tolerance.at(Tick(3)), tolerance.at(Tick(4))), (5, 20));
/// assert_eq!(tolerance.changes(), [(Tick(0), 5), (Tick(4), 20)]);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Tolerance {
    /// Strictly increasing ticks, no value equal to the one before, which is 0 at the start.
    changes: Vec<(Tick, i64)>,
}

impl Tolerance {
    /// The one that applies at `tick`.
    #[must_use]
    pub fn at(&self, tick: Tick) -> i64 {
        let after = self.changes.partition_point(|(t, _)| *t <= tick);
        after.checked_sub(1).map_or(0, |i| self.changes[i].1)
    }

    /// Where it changes, and to what. Empty if it is 0 everywhere.
    #[must_use]
    pub fn changes(&self) -> &[(Tick, i64)] {
        &self.changes
    }

    /// Whether it is 0 everywhere, so all values are compared exactly.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.changes.is_empty()
    }

    /// Applies `units` from `tick` on, in place of what applied from there.
    pub(crate) fn set_from(&mut self, tick: Tick, units: i64) {
        self.changes.retain(|(t, _)| *t < tick);
        if self.at(tick) != units {
            self.changes.push((tick, units));
        }
    }

    /// Forgets what applies from `end` on.
    pub(crate) fn end_at(&mut self, end: Tick) {
        self.changes.retain(|(tick, _)| *tick < end);
    }

    /// Divides all numbers, which must be multiples of `divisor`.
    pub(crate) fn divide(&mut self, divisor: i64) {
        for (_, units) in &mut self.changes {
            debug_assert_eq!(*units % divisor, 0);
            *units /= divisor;
        }
    }

    /// The parts of `spans` where it is 0.
    pub(crate) fn exact_in(&self, spans: &[Range<Tick>]) -> Vec<Range<Tick>> {
        let mut out = Vec::new();
        for span in spans {
            let inside =
                (self.changes.iter().map(|(t, _)| *t)).filter(|t| span.start < *t && *t < span.end);
            let mut from = span.start;
            for to in inside.chain([span.end]) {
                if self.at(from) == 0 {
                    out.push(from..to);
                }
                from = to;
            }
        }
        out
    }
}

/// A signal's name, type, unit and tolerance, as stored in a [`Recording`](crate::Recording).
///
/// Usually created by the [`Recorder`](crate::Recorder); read via
/// [`Recording::signals`](crate::Recording::signals) or [`Recording::decl`](crate::Recording::decl).
///
/// ```
/// use wavesnap::{Kind, SignalDecl, SignalPath};
///
/// let decl = SignalDecl::new(SignalPath::new("pump.on")?, Kind::Bool);
/// assert_eq!(decl.path.as_str(), "pump.on");
/// assert!(decl.unit.is_none() && decl.tolerance.is_zero());
/// # Ok::<(), wavesnap::PathError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SignalDecl {
    /// Name.
    pub path: SignalPath,
    /// Type.
    pub kind: Kind,
    /// Physical unit, e.g. `bar`. Part of the data: `2 s` and `2 ms` have the same number.
    pub unit: Option<Box<str>>,
    /// Allowed absolute difference of numbers ([`Kind::Int`] and [`Kind::Real`]).
    ///
    /// It decides how values are compared, and is not compared itself. The authority is the test:
    /// when a test compares against a snapshot, the tolerance of the new recording is used.
    /// Snapshot files repeat it, so that `cargo wavesnap` shows the same differences, but
    /// accepting a snapshot can never loosen it.
    pub tolerance: Tolerance,
}

impl SignalDecl {
    /// A declaration without unit and tolerance.
    #[must_use]
    pub fn new(path: SignalPath, kind: Kind) -> Self {
        Self {
            path,
            kind,
            unit: None,
            tolerance: Tolerance::default(),
        }
    }

    /// Checks that only numbers have a tolerance. Snapshot files can't express others.
    pub(crate) fn check_tolerance(&self) -> Result<(), String> {
        match self.kind.decimals() {
            _ if self.tolerance.is_zero() => Ok(()),
            Some(_) if self.tolerance.changes.iter().any(|(_, units)| *units < 0) => {
                Err("negative tolerance".to_owned())
            }
            Some(_) => Ok(()),
            None => Err(format!(
                "only numbers have a tolerance, this one is {}",
                self.kind.keyword()
            )),
        }
    }

    /// A value as text: ints in decimal, reals with their precision, enum values as their label,
    /// texts quoted where snapshot files quote them, `x` for undefined. A value that doesn't fit
    /// the signal's kind is shown in its `Debug` form.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let pressure = rec.real("pump.pressure", 2);
    /// rec.set(pressure, 1.5);
    /// let w = rec.finish();
    ///
    /// let id = pressure.id();
    /// assert_eq!(w.decl(id).format_value(w.value_at(id, Tick(0))), "1.50");
    /// ```
    #[must_use]
    pub fn format_value(&self, value: &crate::Value) -> String {
        if self.kind.validate().is_err() || value.check_fits(&self.kind).is_err() {
            return format!("{value:?}");
        }
        crate::render::value_text(self, Radix::Dec, value)
    }
}

/// Index of a signal within a recording, in declaration order.
///
/// Get it from a [`Signal`](crate::Signal) handle or [`Recording::lookup`](crate::Recording::lookup).
/// Ids are only meaningful for the recording they came from.
///
/// ```
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let a = rec.bool("a");
/// let b = rec.bool("b");
/// let recording = rec.finish();
/// assert_eq!(a.id().index(), 0);
/// assert_eq!(b.id().index(), 1);
/// assert_eq!(recording.lookup("b"), Some(b.id()));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignalId(u32);

impl SignalId {
    /// Position in declaration order.
    #[must_use]
    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub(crate) fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("more than u32::MAX signals"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_tolerance_is_zero() {
        let mut tolerance = Tolerance::default();
        let exact = |tolerance: &Tolerance, from, to| -> Vec<(u64, u64)> {
            let spans = tolerance.exact_in(&[Tick(from)..Tick(to)]);
            spans.iter().map(|s| (s.start.0, s.end.0)).collect()
        };
        assert_eq!(exact(&tolerance, 1, 9), [(1, 9)]);
        for (tick, units) in [(2, 5), (4, 0), (6, 1), (8, 0)] {
            tolerance.set_from(Tick(tick), units);
        }
        assert_eq!(exact(&tolerance, 0, 10), [(0, 2), (4, 6), (8, 10)]);
        assert_eq!(exact(&tolerance, 4, 6), [(4, 6)], "changes at both ends");
        assert_eq!(exact(&tolerance, 4, 8), [(4, 6)]);
        assert_eq!(exact(&tolerance, 2, 4), []);
    }

    #[test]
    fn valid_paths() {
        for p in ["a", "valves.0", "a_b.c1", "A.B.C", "_"] {
            assert!(SignalPath::new(p).is_ok(), "{p}");
        }
    }

    #[test]
    fn invalid_paths() {
        let cases = [
            ("", PathError::Empty),
            (".a", PathError::EmptySegment),
            ("a.", PathError::EmptySegment),
            ("a..b", PathError::EmptySegment),
            ("a-b", PathError::InvalidChar('-')),
            ("ä", PathError::InvalidChar('ä')),
            ("a b", PathError::InvalidChar(' ')),
        ];
        for (p, err) in cases {
            assert_eq!(SignalPath::new(p), Err(err), "{p:?}");
        }
    }

    #[test]
    fn groups() {
        let p = SignalPath::new("a.b.c").unwrap();
        assert_eq!(p.groups().collect::<Vec<_>>(), ["a", "a.b"]);
        assert_eq!(SignalPath::new("a").unwrap().groups().count(), 0);
    }

    #[test]
    fn kind_limits() {
        let int = |signed, bits| Kind::Int { signed, bits }.validate();
        assert!(int(true, 0).is_err());
        assert!(int(true, 1).is_ok());
        assert!(int(true, 128).is_ok());
        assert!(int(true, 129).is_err());
        assert!(int(false, 0).is_err());
        assert!(int(false, 127).is_ok());
        assert!(int(false, 128).is_err());

        assert!(Kind::Real { prec: 0 }.validate().is_ok());
        assert!(Kind::Real { prec: 9 }.validate().is_ok());
        assert_eq!(Kind::Real { prec: 10 }.validate(), Err(KindError::Prec(10)));
    }

    #[test]
    fn enum_variants() {
        let e = |v: &[&str]| {
            Kind::Enum {
                variants: v.iter().map(|&s| s.into()).collect(),
            }
            .validate()
        };
        assert!(e(&[]).is_ok());
        assert!(e(&["Idle", "Run"]).is_ok());
        assert_eq!(e(&["A", ""]), Err(KindError::EmptyVariant));
        assert_eq!(
            e(&["A", "B", "A"]),
            Err(KindError::DuplicateVariant("A".into()))
        );
    }
}
