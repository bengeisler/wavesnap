//! Signal values and fixed-point conversion.
//!
//! [`quantize`] is where floats end: from recording to comparing, reals are integers. Only drawing
//! uses floats again, for positions.

use std::fmt;

use crate::signal::Kind;

/// The value of a signal at a point in time.
///
/// Values are untyped; the signal's [`Kind`] says which variant is valid. Every kind also
/// accepts [`Value::Undefined`].
///
/// ```
/// use wavesnap::{Recorder, Tick, Timebase, Value};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let pressure = rec.real("pump.pressure", 2);
/// let state = rec.enumeration("pump.state", ["Idle", "Run"]);
/// rec.tick(1);
/// rec.set(pressure, 1.25);
/// rec.set(state, "Run");
/// let recording = rec.finish();
///
/// // Before the first sample, every signal is undefined.
/// assert_eq!(recording.value_at(pressure.id(), Tick(0)), &Value::Undefined);
/// // Reals are fixed point: 1.25 at prec 2 is stored as 125.
/// assert_eq!(recording.value_at(pressure.id(), Tick(1)), &Value::Real(125));
/// // Enums store the variant index; the label lives in the declaration.
/// assert_eq!(recording.value_at(state.id(), Tick(1)), &Value::Enum(1));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Value {
    /// No known value: before the first sample, `None`, a fault.
    #[default]
    Undefined,
    /// Value of a [`Kind::Bool`] signal.
    Bool(bool),
    /// Value of a [`Kind::Int`] signal.
    Int(i128),
    /// Value of a [`Kind::Enum`] signal: index into its variants.
    Enum(u32),
    /// Value of a [`Kind::Real`] signal: the number × 10^prec.
    Real(i64),
    /// Value of a [`Kind::Text`] signal.
    Text(Box<str>),
}

/// A `'static` undefined value, returned by reference before a signal's first change.
pub(crate) static UNDEFINED: Value = Value::Undefined;

impl Value {
    fn name(&self) -> &'static str {
        match self {
            Value::Undefined => "undefined",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Enum(_) => "enum",
            Value::Real(_) => "real",
            Value::Text(_) => "text",
        }
    }

    /// Whether this is [`Value::Undefined`].
    pub(crate) fn is_undefined(&self) -> bool {
        matches!(self, Value::Undefined)
    }

    /// Checks that this value is valid for `kind`: matching variant, int within the width's
    /// range, enum index within the variant list. `Undefined` fits every kind.
    pub(crate) fn check_fits(&self, kind: &Kind) -> Result<(), ValueError> {
        match (kind, self) {
            (_, Value::Undefined)
            | (Kind::Bool, Value::Bool(_))
            | (Kind::Real { .. }, Value::Real(_))
            | (Kind::Text, Value::Text(_)) => Ok(()),
            (Kind::Int { signed, bits }, Value::Int(v)) => {
                let (min, max) = int_range(*signed, *bits);
                if (min..=max).contains(v) {
                    Ok(())
                } else {
                    Err(ValueError::IntOutOfRange {
                        value: *v,
                        min,
                        max,
                    })
                }
            }
            (Kind::Enum { variants }, Value::Enum(index)) => {
                if (*index as usize) < variants.len() {
                    Ok(())
                } else {
                    Err(ValueError::EnumIndex {
                        index: *index,
                        len: variants.len(),
                    })
                }
            }
            _ => Err(ValueError::KindMismatch {
                expected: kind.keyword(),
                got: self.name(),
            }),
        }
    }
}

/// Inclusive range of an int kind. `bits` must be valid for the signedness
/// (signed 1..=128, unsigned 1..=127).
///
/// `(true, 8)` → `(-128, 127)`, `(false, 8)` → `(0, 255)`.
pub(crate) fn int_range(signed: bool, bits: u8) -> (i128, i128) {
    if signed {
        if bits == 128 {
            (i128::MIN, i128::MAX)
        } else {
            let half = 1i128 << (bits - 1);
            (-half, half - 1)
        }
    } else {
        (0, i128::MAX >> (127 - bits))
    }
}

/// Why a value doesn't fit a kind. Crate-private; surfaces as a recorder panic or parse error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ValueError {
    KindMismatch {
        expected: &'static str,
        got: &'static str,
    },
    IntOutOfRange {
        value: i128,
        min: i128,
        max: i128,
    },
    EnumIndex {
        index: u32,
        len: usize,
    },
}

impl fmt::Display for ValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValueError::KindMismatch { expected, got } => {
                write!(f, "expected {expected}, got {got}")
            }
            ValueError::IntOutOfRange { value, min, max } => {
                write!(f, "int value {value} out of range {min}..={max}")
            }
            ValueError::EnumIndex { index, len } => {
                write!(f, "enum index {index} out of range, {len} variants")
            }
        }
    }
}

/// Why a float can't be converted to fixed point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuantizeError {
    NonFinite,
    OutOfRange,
}

impl fmt::Display for QuantizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QuantizeError::NonFinite => f.write_str("value is NaN or infinite"),
            QuantizeError::OutOfRange => f.write_str("value is out of range for fixed point"),
        }
    }
}

/// `x × 10^prec`, rounded half to even on the exact binary value of `x`.
///
/// Examples at prec 2: `1.25 → 125`, `0.125 → 12` (tie, to even), `0.375 → 38` (tie, to even),
/// `1.005 → 100` (its binary value is just below 1.005), `-0.0 → 0`.
///
/// Implemented via std float formatting (`{:.prec$}`), which rounds based on the exact binary
/// value; no `x * 10^prec` multiplication, which would add its own rounding error. The tie tests
/// pin this behavior in case std ever changes.
///
/// Errors: `NaN`/`±inf` → `NonFinite`; result outside `i64` → `OutOfRange`.
pub(crate) fn quantize(x: f64, prec: u8) -> Result<i64, QuantizeError> {
    if !x.is_finite() {
        return Err(QuantizeError::NonFinite);
    }
    let text = format!("{x:.*}", usize::from(prec));
    let digits: String = text.chars().filter(|&c| c != '.').collect();
    digits.parse().map_err(|_| QuantizeError::OutOfRange)
}

/// Decimal text of a fixed-point value, as written to snapshot files.
///
/// `(125, 2)` → `1.25`, `(-5, 2)` → `-0.05`, `(7, 0)` → `7`. Integer math only, so it is exact
/// for every `i64`, including `i64::MIN`.
pub(crate) fn format_fixed(value: i64, prec: u8) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let abs = value.unsigned_abs();
    if prec == 0 {
        return format!("{sign}{abs}");
    }
    let scale = 10u64.pow(u32::from(prec));
    let width = usize::from(prec);
    format!("{sign}{}.{:0width$}", abs / scale, abs % scale)
}

/// The value `text` denotes for `kind`; `None` if it doesn't. Accepts what snapshot files contain
/// (unquoted) and what `Display` prints for the Rust value: `true` and `false`, and reals with
/// fewer decimals than `prec`. Enum labels must already be declared.
pub(crate) fn value_from_text(kind: &Kind, text: &str) -> Option<Value> {
    match kind {
        Kind::Bool => match text {
            "0" | "false" => Some(Value::Bool(false)),
            "1" | "true" => Some(Value::Bool(true)),
            _ => None,
        },
        Kind::Int { .. } => text.parse().ok().map(Value::Int),
        Kind::Real { prec } => {
            let decimals = text.split_once('.').map_or(0, |(_, d)| d.len());
            let missing = usize::from(*prec).checked_sub(decimals)?;
            let point = if decimals == 0 && missing > 0 {
                "."
            } else {
                ""
            };
            let padded = format!("{text}{point}{}", "0".repeat(missing));
            parse_fixed(&padded, *prec).map(Value::Real)
        }
        Kind::Enum { variants } => variants
            .iter()
            .position(|v| **v == *text)
            .map(|i| Value::Enum(u32::try_from(i).expect("variant count fits u32"))),
        Kind::Text => Some(Value::Text(text.into())),
    }
}

/// Inverse of [`format_fixed`]: `("1.25", 2)` → `125`, `("-0.05", 2)` → `-5`, `("7", 0)` → `7`.
///
/// Strict: an optional `-`, at least one digit, and for `prec > 0` a `.` followed by exactly
/// `prec` digits. `None` if malformed or outside `i64`. Accepts non-canonical spellings such as
/// `-0.00` or `007`; the parser rejects those by comparing with the writer's output.
pub(crate) fn parse_fixed(text: &str, prec: u8) -> Option<i64> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (int, frac) = if prec == 0 {
        (unsigned, "")
    } else {
        unsigned.split_once('.')?
    };
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(int) || (prec > 0 && (frac.len() != usize::from(prec) || !all_digits(frac))) {
        return None;
    }
    let magnitude = i128::try_from(format!("{int}{frac}").parse::<u128>().ok()?).ok()?;
    i64::try_from(if negative { -magnitude } else { magnitude }).ok()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn values_from_text() {
        let real = |text| value_from_text(&Kind::Real { prec: 2 }, text);
        for text in ["1.50", "1.5"] {
            assert_eq!(real(text), Some(Value::Real(150)), "{text}");
        }
        assert_eq!(real("-2"), Some(Value::Real(-200)));
        for text in ["1.505", "1.", "", ".5", "1.5.0", "NaN"] {
            assert_eq!(real(text), None, "{text}");
        }
        assert_eq!(
            value_from_text(&Kind::Real { prec: 0 }, "7"),
            Some(Value::Real(7))
        );
        assert_eq!(
            value_from_text(&Kind::Bool, "true"),
            Some(Value::Bool(true))
        );
    }

    #[test]
    fn int_ranges() {
        assert_eq!(int_range(true, 1), (-1, 0));
        assert_eq!(int_range(false, 1), (0, 1));
        assert_eq!(int_range(true, 8), (-128, 127));
        assert_eq!(int_range(false, 8), (0, 255));
        assert_eq!(int_range(true, 128), (i128::MIN, i128::MAX));
        assert_eq!(int_range(false, 127), (0, i128::MAX));
    }

    #[test]
    fn int_fits_at_boundaries() {
        let k = Kind::Int {
            signed: true,
            bits: 8,
        };
        assert!(Value::Int(-128).check_fits(&k).is_ok());
        assert!(Value::Int(127).check_fits(&k).is_ok());
        assert!(Value::Int(-129).check_fits(&k).is_err());
        assert!(Value::Int(128).check_fits(&k).is_err());
    }

    #[test]
    fn kind_mismatch() {
        assert_eq!(
            Value::Bool(true).check_fits(&Kind::Text),
            Err(ValueError::KindMismatch {
                expected: "text",
                got: "bool"
            })
        );
        assert!(Value::Undefined.check_fits(&Kind::Text).is_ok());
    }

    #[test]
    fn enum_index() {
        let k = Kind::Enum {
            variants: vec!["A".into(), "B".into()],
        };
        assert!(Value::Enum(1).check_fits(&k).is_ok());
        assert!(Value::Enum(2).check_fits(&k).is_err());
    }

    #[test]
    fn quantize_table() {
        let cases: &[(f64, u8, i64)] = &[
            (1.25, 2, 125),
            (0.125, 2, 12), // tie → even
            (0.375, 2, 38), // tie → even
            (2.5, 0, 2),
            (3.5, 0, 4),
            (1.005, 2, 100), // binary value is just below 1.005
            (-0.125, 2, -12),
            (-0.0, 2, 0),
            (0.0, 9, 0),
            (-1.5, 1, -15),
            (123_456_789.123_456_79, 9, 123_456_789_123_456_791), // nearest f64
        ];
        for &(x, prec, want) in cases {
            assert_eq!(quantize(x, prec), Ok(want), "{x} prec {prec}");
        }
    }

    #[test]
    fn quantize_errors() {
        assert_eq!(quantize(f64::NAN, 2), Err(QuantizeError::NonFinite));
        assert_eq!(quantize(f64::INFINITY, 2), Err(QuantizeError::NonFinite));
        assert_eq!(
            quantize(f64::NEG_INFINITY, 2),
            Err(QuantizeError::NonFinite)
        );
        assert_eq!(quantize(1e19, 0), Err(QuantizeError::OutOfRange));
        assert_eq!(quantize(1e10, 9), Err(QuantizeError::OutOfRange));
    }

    #[test]
    fn format_fixed_table() {
        let cases: &[(i64, u8, &str)] = &[
            (125, 2, "1.25"),
            (-5, 2, "-0.05"),
            (5, 2, "0.05"),
            (0, 2, "0.00"),
            (7, 0, "7"),
            (-7, 0, "-7"),
            (1, 9, "0.000000001"),
            (i64::MAX, 9, "9223372036.854775807"),
            (i64::MIN, 9, "-9223372036.854775808"),
            (i64::MIN, 0, "-9223372036854775808"),
        ];
        for &(v, prec, want) in cases {
            assert_eq!(format_fixed(v, prec), want, "{v} prec {prec}");
        }
    }

    #[test]
    fn parse_fixed_table() {
        let cases: &[(&str, u8, Option<i64>)] = &[
            ("1.25", 2, Some(125)),
            ("-0.05", 2, Some(-5)),
            ("0.00", 2, Some(0)),
            ("7", 0, Some(7)),
            ("-9223372036.854775808", 9, Some(i64::MIN)),
            ("9223372036.854775807", 9, Some(i64::MAX)),
            ("9223372036.854775808", 9, None),
            ("1.2", 2, None),
            ("1.250", 2, None),
            ("1", 2, None),
            (".25", 2, None),
            ("1.", 0, None),
            ("+1", 0, None),
            ("--1", 0, None),
            ("1e3", 0, None),
            ("", 0, None),
            ("-", 0, None),
            ("99999999999999999999999999999999999999999", 0, None),
        ];
        for &(text, prec, want) in cases {
            assert_eq!(parse_fixed(text, prec), want, "{text:?} prec {prec}");
        }
    }

    proptest! {
        #[test]
        fn parse_fixed_inverts_format_fixed(v in any::<i64>(), prec in 0u8..=9) {
            prop_assert_eq!(parse_fixed(&format_fixed(v, prec), prec), Some(v));
        }

        #[test]
        // ≤ 15 significant digits: the range in which decimal → f64 → decimal is exact.
        fn quantize_round_trips(v in -100_000_000_000_000i64..=100_000_000_000_000, prec in 0u8..=9) {
            let x: f64 = format_fixed(v, prec).parse().unwrap();
            prop_assert_eq!(quantize(x, prec), Ok(v));
        }

        #[test]
        fn quantize_is_monotonic(a in -1e9f64..1e9, b in -1e9f64..1e9, prec in 0u8..=9) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            prop_assert!(quantize(lo, prec).unwrap() <= quantize(hi, prec).unwrap());
        }
    }
}
