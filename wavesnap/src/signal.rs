//! Signal declarations: names, kinds, units.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::fmt;
use std::ops::Range;
use std::str::FromStr;

use crate::register::Register;
use crate::time::Tick;
use crate::view::Radix;

/// The largest number of decimal places that a signal can have. With it, values can still be as large as 9 billion.
pub const MAX_PREC: u8 = 9;

/// The name of a signal, such as `pump.motor.on`. It consists of letters, digits and `_`, and dots form groups: this signal
/// is in the group `pump.motor`, which is in the group `pump`. The elements of a list have numbers, such as `valves.0`.
///
/// ```
/// use wavesnap::data::{PathError, SignalPath};
///
/// let path = SignalPath::new("pump.motor.on")?;
/// assert_eq!(path.segments().collect::<Vec<_>>(), ["pump", "motor", "on"]);
///
/// assert_eq!(SignalPath::new("pump..on"), Err(PathError::EmptySegment));
/// assert_eq!(SignalPath::new("pump-on"), Err(PathError::InvalidChar('-')));
/// # Ok::<(), PathError>(())
/// ```
///
/// A name can't be a signal and a group at once. If there is a signal `pump`, there can't be a signal `pump.on`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SignalPath(Box<str>);

impl SignalPath {
    /// Checks a name.
    ///
    /// # Errors
    /// If the name is empty, has an empty part, or contains other characters than `A-Z a-z 0-9 _ .`.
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

    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path of a part, whose name has to be valid.
    pub(crate) fn child(&self, name: &str) -> Self {
        Self(format!("{self}.{name}").into())
    }

    /// The parts between the dots, from left to right.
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

/// Why a text can't be a [`SignalPath`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathError {
    /// It is empty.
    Empty,
    /// It starts or ends with a dot, or has two dots next to each other.
    EmptySegment,
    /// It contains this character, which isn't allowed.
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

/// The type of a signal. It decides which values the signal can have:
///
/// | Kind | Value | Recorder |
/// |---|---|---|
/// | `Bool` | `Value::Bool` | [`Recorder::bool`](crate::Recorder::bool) |
/// | `Int` | `Value::Int` | [`Recorder::int`](crate::Recorder::int) |
/// | `Enum` | `Value::Enum` (index into `variants`) | [`Recorder::enumeration`](crate::Recorder::enumeration) |
/// | `Real` | `Value::Real` (fixed point) | [`Recorder::real`](crate::Recorder::real) |
/// | `Text` | `Value::Text` | [`Recorder::text`](crate::Recorder::text) |
///
/// Each of them can also be [undefined](crate::data::Value::Undefined).
///
/// ```
/// use wavesnap::data::Kind;
/// use wavesnap::{Recorder, Timebase};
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
    /// On or off.
    Bool,
    /// A whole number.
    Int {
        /// Whether it can be negative.
        signed: bool,
        /// How many bits it has: at most 128, or 127 if it can't be negative.
        bits: u8,
    },
    /// States with names. A value is the position of its name.
    Enum {
        /// The names.
        variants: Vec<Box<str>>,
    },
    /// A number with decimals.
    Real {
        /// The number of decimal places, at most [`MAX_PREC`].
        prec: u8,
    },
    /// A text.
    Text,
}

impl Kind {
    /// What it is called in a `.wave` file: `bool`, `int`, `enum`, `real` or `text`.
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

/// How far a value may be from the expected one.
///
/// ```
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let speed = rec.real("speed", 1);
/// rec.tolerance(speed, 5.0);
/// rec.tolerance_percent(speed, 2.0);
/// let recording = rec.finish();
///
/// let deviation = recording.decl(speed.id()).tolerance.at(Tick(0));
/// assert_eq!((deviation.units, deviation.percent()), (50, 2.0));
/// // At 100.0, it is 5.0, and at 1000.0, it is 20.0.
/// assert_eq!((deviation.around(1000), deviation.around(10_000)), (50, 200));
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Deviation {
    /// In units of the last decimal place. For a signal with 2 decimal places, 5 means 0.05.
    pub units: i64,
    /// Hundredths of a percent of the expected value.
    pub(crate) hundredths: u16,
}

/// All of a value, in hundredths of a percent.
const WHOLE: i128 = 10_000;

impl Deviation {
    pub(crate) fn of_units(units: i64) -> Self {
        Self {
            units,
            hundredths: 0,
        }
    }

    /// Percent of the expected value.
    #[must_use]
    pub fn percent(&self) -> f64 {
        f64::from(self.hundredths) / 100.0
    }

    /// Whether the value has to be the same.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        *self == Self::default()
    }

    /// How far a value may be from `expected`: by [`units`](Self::units) or by [`percent`](Self::percent), whatever is
    /// more. Both count in units of the last decimal place. It is rounded down.
    #[must_use]
    pub fn around(&self, expected: i128) -> i128 {
        self.around_scaled(expected, 1)
    }

    /// The same for an expected value with more decimal places: `scale` is how many of its units are one of the tolerance.
    pub(crate) fn around_scaled(self, expected: i128, scale: i128) -> i128 {
        let (size, part) = (expected.saturating_abs(), i128::from(self.hundredths));
        // In two steps, as very large numbers would overflow.
        let share = size / WHOLE * part + size % WHOLE * part / WHOLE;
        share.max(i128::from(self.units).saturating_mul(scale))
    }

    /// `2%`, `0.5%`; `None` without a percentage.
    pub(crate) fn percent_text(self) -> Option<String> {
        let text = format!("{}.{:02}", self.hundredths / 100, self.hundredths % 100);
        let text = text.trim_end_matches('0').trim_end_matches('.');
        (self.hundredths > 0).then(|| format!("{text}%"))
    }
}

/// How much the values of a signal may differ from the accepted ones. It can change during the recording. You set it with
/// [`Recorder::tolerance`](crate::Recorder::tolerance) and
/// [`Recorder::tolerance_percent`](crate::Recorder::tolerance_percent).
///
/// ```
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let pressure = rec.real("pressure", 2);
/// rec.set(pressure, 0.2);
/// rec.tolerance(pressure, 0.05);
/// rec.tick(4);
/// rec.tolerance(pressure, 0.2);
/// let recording = rec.finish();
///
/// let tolerance = &recording.decl(pressure.id()).tolerance;
/// // In units of the last decimal place.
/// assert_eq!((tolerance.at(Tick(3)).units, tolerance.at(Tick(4)).units), (5, 20));
/// assert_eq!(tolerance.changes().len(), 2);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Tolerance {
    /// Strictly increasing ticks, no value equal to the one before, which is 0 at the start.
    changes: Vec<(Tick, Deviation)>,
}

impl Tolerance {
    /// The tolerance at `tick`.
    #[must_use]
    pub fn at(&self, tick: Tick) -> Deviation {
        let after = self.changes.partition_point(|(t, _)| *t <= tick);
        (after.checked_sub(1)).map_or_else(Deviation::default, |i| self.changes[i].1)
    }

    /// When it changes, and to what. This is empty if there is no tolerance.
    #[must_use]
    pub fn changes(&self) -> &[(Tick, Deviation)] {
        &self.changes
    }

    /// The changes without percentages.
    #[cfg(test)]
    pub(crate) fn in_units(&self) -> Vec<(Tick, i64)> {
        self.changes.iter().map(|(t, d)| (*t, d.units)).collect()
    }

    /// Whether there is no tolerance, so that all values have to be the same.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.changes.is_empty()
    }

    /// Applies `deviation` from `tick` on, in place of what applied from there.
    pub(crate) fn set_from(&mut self, tick: Tick, deviation: Deviation) {
        self.changes.retain(|(t, _)| *t < tick);
        if self.at(tick) != deviation {
            self.changes.push((tick, deviation));
        }
    }

    /// Forgets what applies from `end` on.
    pub(crate) fn end_at(&mut self, end: Tick) {
        self.changes.retain(|(tick, _)| *tick < end);
    }

    /// Divides all numbers, which must be multiples of `divisor`.
    pub(crate) fn divide(&mut self, divisor: i64) {
        for (_, deviation) in &mut self.changes {
            debug_assert_eq!(deviation.units % divisor, 0);
            deviation.units /= divisor;
        }
    }

    /// The parts of `spans` where it is 0, apart from a percentage.
    pub(crate) fn exact_in(&self, spans: &[Range<Tick>]) -> Vec<Range<Tick>> {
        let mut out = Vec::new();
        for span in spans {
            let inside =
                (self.changes.iter().map(|(t, _)| *t)).filter(|t| span.start < *t && *t < span.end);
            let mut from = span.start;
            for to in inside.chain([span.end]) {
                if self.at(from).units == 0 {
                    out.push(from..to);
                }
                from = to;
            }
        }
        out
    }
}

/// Describes a signal: its name, type, unit and tolerance. You get it from
/// [`Recording::signals`](crate::Recording::signals) or [`Recording::decl`](crate::Recording::decl).
///
/// ```
/// use wavesnap::data::{Kind, SignalDecl, SignalPath};
///
/// let decl = SignalDecl::new(SignalPath::new("pump.on")?, Kind::Bool);
/// assert_eq!(decl.path.as_str(), "pump.on");
/// assert!(decl.unit.is_none() && decl.tolerance.is_zero());
/// # Ok::<(), wavesnap::data::PathError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SignalDecl {
    /// Its name.
    pub path: SignalPath,
    /// Its type.
    pub kind: Kind,
    /// Its unit, such as `bar`. It is compared, because 2 s isn't the same as 2 ms.
    pub unit: Option<Box<str>>,
    /// How much its values may differ from the accepted ones, if it is a number.
    ///
    /// The tolerance that counts is always the one in the test. The `.wave` file also has it, but only so that
    /// `cargo wavesnap` can show the same differences. A different tolerance alone doesn't make a test fail.
    pub tolerance: Tolerance,
    /// Whether it changes steadily between two values, or jumps, if this is known. It isn't in the file: like the tolerance,
    /// it comes from the test.
    pub(crate) steady: Option<bool>,
    /// What its bits mean, if the test says it. It isn't in the file either.
    pub(crate) register: Option<Register>,
}

impl SignalDecl {
    /// A signal without unit and tolerance.
    #[must_use]
    pub fn new(path: SignalPath, kind: Kind) -> Self {
        Self {
            path,
            kind,
            unit: None,
            tolerance: Tolerance::default(),
            steady: None,
            register: None,
        }
    }

    /// Checks that only numbers have a tolerance. Snapshot files can't express others.
    pub(crate) fn check_tolerance(&self) -> Result<(), String> {
        match self.kind.decimals() {
            _ if self.tolerance.is_zero() => Ok(()),
            Some(_) if self.tolerance.changes.iter().any(|(_, d)| d.units < 0) => {
                Err("negative tolerance".to_owned())
            }
            Some(_) if (self.tolerance.changes.iter()).any(|(_, d)| d.hundredths > 10_000) => {
                Err("a tolerance of more than 100 %".to_owned())
            }
            Some(_) => Ok(()),
            None => Err(format!(
                "only numbers have a tolerance, this one is {}",
                self.kind.keyword()
            )),
        }
    }

    /// Writes a value as in a `.wave` file: a number with its decimal places, a state by its name, and `x` if it is
    /// undefined.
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
    pub fn format_value(&self, value: &crate::data::Value) -> String {
        if self.kind.validate().is_err() || value.check_fits(&self.kind).is_err() {
            return format!("{value:?}");
        }
        crate::render::value_text(self, Radix::Dec, value)
    }

    /// The bits of a register stand out in hexadecimal.
    pub(crate) fn usual_radix(&self) -> Radix {
        match self.register {
            Some(_) => Radix::Hex,
            None => Radix::Dec,
        }
    }
}

/// Stands for a signal in a recording, so that you can ask for its values. You get it from
/// [`Signal::id`](crate::record::Signal::id) or [`Recording::lookup`](crate::Recording::lookup). It is only valid for this
/// recording.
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
    /// The position of the signal in [`Recording::signals`](crate::Recording::signals).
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
            tolerance.set_from(Tick(tick), Deviation::of_units(units));
        }
        assert_eq!(exact(&tolerance, 0, 10), [(0, 2), (4, 6), (8, 10)]);
        assert_eq!(exact(&tolerance, 4, 6), [(4, 6)], "changes at both ends");
        assert_eq!(exact(&tolerance, 4, 8), [(4, 6)]);
        assert_eq!(exact(&tolerance, 2, 4), []);
    }

    #[test]
    fn whatever_is_more_counts() {
        let d = |units, hundredths| Deviation { units, hundredths };
        assert_eq!(d(5, 0).around(1_000_000), 5);
        assert_eq!(d(0, 200).around(1000), 20);
        assert_eq!(d(0, 200).around(-1049), 20, "rounded down");
        assert_eq!((d(5, 200).around(100), d(5, 200).around(1000)), (5, 20));
        assert_eq!(d(5, 200).around_scaled(10_000, 10), 200);
        assert_eq!(d(0, 10_000).around(i128::MIN), i128::MAX);
        let texts = [200, 250, 5, 10_000].map(|h| d(0, h).percent_text().unwrap());
        assert_eq!(texts, ["2%", "2.5%", "0.05%", "100%"]);
        assert_eq!(d(1, 0).percent_text(), None);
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
