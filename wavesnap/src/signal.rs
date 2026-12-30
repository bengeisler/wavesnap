//! Signal declarations: names, kinds and hints.

use std::borrow::Borrow;
use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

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

/// How integers are shown in renders. Display only; files always store decimal.
///
/// Set with [`Recorder::radix`](crate::Recorder::radix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Radix {
    /// Decimal.
    #[default]
    Dec,
    /// Hexadecimal.
    Hex,
    /// Binary.
    Bin,
}

/// The y-axis of int and real plots. Display only.
///
/// Set with [`Recorder::scale`](crate::Recorder::scale) or the sampler's
/// [`Field::scale`](crate::Field::scale).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Scale {
    /// Evenly spaced values.
    #[default]
    Linear,
    /// Symmetric log: linear within ±1, logarithmic beyond, so zero and negative values still
    /// work. For values spanning several orders of magnitude.
    SymLog,
}

/// How the plot of an int or real signal connects its values.
///
/// ```
/// use wavesnap::{Interpolation, Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let voltage = rec.real("sensor.voltage", 2);
/// rec.interpolation(voltage, Interpolation::Linear);
/// assert_eq!(rec.finish().decl(voltage.id()).display.interpolation, Interpolation::Linear);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Interpolation {
    /// Each value holds until the next: a staircase. Right for values a program computes once
    /// per cycle.
    #[default]
    Step,
    /// Straight lines between the values. For samples of a continuous signal, e.g. a sensor.
    Linear,
}

/// How a signal's values are shown. Doesn't affect which values are equal, but a changed hint is
/// a difference ([`Note::Hints`](crate::Note::Hints)): the snapshot file changes with it.
///
/// ```
/// use wavesnap::{Radix, Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let pressure = rec.real("pump.pressure", 2);
/// let status = rec.int::<u16>("plc.status_word");
/// rec.unit(pressure, "bar");
/// rec.radix(status, Radix::Hex);
/// let recording = rec.finish();
///
/// assert_eq!(recording.decl(pressure.id()).display.unit.as_deref(), Some("bar"));
/// assert_eq!(recording.decl(status.id()).display.radix, Radix::Hex);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct DisplayHint {
    /// Radix for integers.
    pub radix: Radix,
    /// Physical unit, e.g. `bar`.
    pub unit: Option<Box<str>>,
    /// Y-axis of int and real plots.
    pub scale: Scale,
    /// How int and real plots connect their values.
    pub interpolation: Interpolation,
    /// Draw this int or real signal as a guide line in the plot of the signal at this path
    /// (e.g. a limit in the plot of the measured value) instead of in its own plot. Ignored if
    /// that signal doesn't exist, isn't an int or real, or is a guide itself.
    pub guide: Option<SignalPath>,
}

/// How a signal is compared.
///
/// The authority is the test code: when a test compares against a snapshot, the hints of the
/// new recording are used. Snapshot files echo them so `cargo wavesnap` can show the
/// same diff, but accepting a snapshot can never loosen a tolerance.
///
/// ```
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let pressure = rec.real("pump.pressure", 2);
/// rec.tolerance(pressure, 0.05); // ±0.05, i.e. ±5 units of the last decimal place
/// let recording = rec.finish();
/// assert_eq!(recording.decl(pressure.id()).compare.tolerance, 5);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct CompareHint {
    /// Allowed absolute difference of [`Kind::Real`] values, in units of the last decimal place.
    pub tolerance: i64,
}

/// A signal's name, type and hints, as stored in a [`Recording`](crate::Recording).
///
/// Usually created by the [`Recorder`](crate::Recorder); read via
/// [`Recording::signals`](crate::Recording::signals) or [`Recording::decl`](crate::Recording::decl).
///
/// ```
/// use wavesnap::{Kind, SignalDecl, SignalPath};
///
/// let decl = SignalDecl::new(SignalPath::new("pump.on")?, Kind::Bool);
/// assert_eq!(decl.path.as_str(), "pump.on");
/// assert_eq!(decl.compare.tolerance, 0);
/// # Ok::<(), wavesnap::PathError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SignalDecl {
    /// Name.
    pub path: SignalPath,
    /// Type.
    pub kind: Kind,
    /// Display hints.
    pub display: DisplayHint,
    /// Compare hints.
    pub compare: CompareHint,
}

impl SignalDecl {
    /// A declaration with default hints.
    #[must_use]
    pub fn new(path: SignalPath, kind: Kind) -> Self {
        Self {
            path,
            kind,
            display: DisplayHint::default(),
            compare: CompareHint::default(),
        }
    }

    /// Checks that the hints fit the kind. Snapshot files can't express others.
    pub(crate) fn check_hints(&self) -> Result<(), String> {
        let is_int = matches!(self.kind, Kind::Int { .. });
        let is_real = matches!(self.kind, Kind::Real { .. });
        let DisplayHint {
            radix,
            unit: _,
            scale,
            interpolation,
            guide,
        } = &self.display;
        let misfit = if *radix != Radix::default() && !is_int {
            Some(("radix", "an int"))
        } else if *scale != Scale::default() && !(is_int || is_real) {
            Some(("scale", "an int or real"))
        } else if *interpolation != Interpolation::default() && !(is_int || is_real) {
            Some(("interpolation", "an int or real"))
        } else if guide.is_some() && !(is_int || is_real) {
            Some(("guide", "an int or real"))
        } else if self.compare.tolerance != 0 && !is_real {
            Some(("tolerance", "a real"))
        } else {
            None
        };
        if let Some((hint, needed)) = misfit {
            let kind = self.kind.keyword();
            return Err(format!("{hint} needs {needed} signal, this one is {kind}"));
        }
        Ok(())
    }

    /// A value as wavesnap shows it in plots and readouts: ints in the signal's
    /// [radix](DisplayHint::radix), reals with their precision, enum values as their label,
    /// texts quoted where snapshot files quote them, `x` for undefined. A value that doesn't fit
    /// the signal's kind is shown in its `Debug` form.
    ///
    /// ```
    /// use wavesnap::{Radix, Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let status = rec.int::<u16>("plc.status");
    /// let pressure = rec.real("pump.pressure", 2);
    /// rec.radix(status, Radix::Hex);
    /// rec.set(status, 0x8001);
    /// rec.set(pressure, 1.5);
    /// let w = rec.finish();
    ///
    /// let shown = |id| w.decl(id).format_value(w.value_at(id, Tick(0)));
    /// assert_eq!(shown(status.id()), "0x8001");
    /// assert_eq!(shown(pressure.id()), "1.50");
    /// ```
    #[must_use]
    pub fn format_value(&self, value: &crate::Value) -> String {
        if self.kind.validate().is_err() || value.check_fits(&self.kind).is_err() {
            return format!("{value:?}");
        }
        crate::render::value_text(self, value)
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
