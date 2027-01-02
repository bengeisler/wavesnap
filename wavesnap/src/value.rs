//! Signal values and fixed-point conversion.
//!
//! [`quantize`] is where floats end: from recording to comparing, reals are integers. Only drawing
//! uses floats again, for positions.

use std::fmt;
use std::time::Duration;

use crate::amount::TIME_UNITS;
use crate::signal::Kind;

/// The value of a signal at some time. Which variant it has depends on the [`Kind`] of the signal.
///
/// ```
/// use wavesnap::data::Value;
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let pressure = rec.real("pump.pressure", 2);
/// let state = rec.enumeration("pump.state", ["Idle", "Run"]);
/// rec.tick(1);
/// rec.set(pressure, 1.25);
/// rec.set(state, "Run");
/// let recording = rec.finish();
///
/// // A signal is undefined until it gets its first value.
/// assert_eq!(recording.value_at(pressure.id(), Tick(0)), &Value::Undefined);
/// // A number with decimals counts in units of the last one: 1.25 is stored as 125.
/// assert_eq!(recording.value_at(pressure.id(), Tick(1)), &Value::Real(125));
/// // A state is the position of its name.
/// assert_eq!(recording.value_at(state.id(), Tick(1)), &Value::Enum(1));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Value {
    /// There is no value: not yet, or because it is `None`, or because of a fault.
    #[default]
    Undefined,
    /// Of a [`Kind::Bool`].
    Bool(bool),
    /// Of a [`Kind::Int`].
    Int(i128),
    /// Of a [`Kind::Enum`]: the position of the state in its list of names.
    Enum(u32),
    /// Of a [`Kind::Real`]: the number in units of its last decimal place, such as 125 for 1.25.
    Real(i64),
    /// Of a [`Kind::Duration`]. At most about 292 years.
    Duration(Duration),
    /// Of a [`Kind::Text`].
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
            Value::Duration(_) => "duration",
            Value::Text(_) => "text",
        }
    }

    /// Whether this is [`Value::Undefined`].
    pub(crate) fn is_undefined(&self) -> bool {
        matches!(self, Value::Undefined)
    }

    /// A number in units of its last decimal place, or a duration in nanoseconds.
    pub(crate) fn units(&self) -> Option<i128> {
        match self {
            Value::Int(number) => Some(*number),
            Value::Real(units) => Some(i128::from(*units)),
            Value::Duration(time) => nanos(*time).map(i128::from),
            _ => None,
        }
    }

    /// The inverse of [`units`](Self::units) for a signal of this kind. Undefined if it is too large.
    pub(crate) fn of_units(kind: &Kind, units: i128) -> Self {
        match kind {
            Kind::Real { .. } => i64::try_from(units).map_or(Value::Undefined, Value::Real),
            Kind::Duration => u64::try_from(units).map_or(Value::Undefined, |nanos| {
                Value::Duration(Duration::from_nanos(nanos))
            }),
            _ => Value::Int(units),
        }
    }

    /// Checks that this value is valid for `kind`: matching variant, int within the width's
    /// range, enum index within the variant list. `Undefined` fits every kind.
    pub(crate) fn check_fits(&self, kind: &Kind) -> Result<(), ValueError> {
        match (kind, self) {
            (_, Value::Undefined)
            | (Kind::Bool, Value::Bool(_))
            | (Kind::Real { .. }, Value::Real(_))
            | (Kind::Text, Value::Text(_)) => Ok(()),
            (Kind::Duration, Value::Duration(time)) => match nanos(*time) {
                Some(_) => Ok(()),
                None => Err(ValueError::TooLong(*time)),
            },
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
    TooLong(Duration),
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
            ValueError::TooLong(time) => write!(f, "{} is too long", format_duration(*time)),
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
/// A float is a whole number times a power of two. So this needs integers only, and is exact: `x * 10^prec` as a float would add
/// its own rounding error.
///
/// Errors: `NaN`/`±inf` → `NonFinite`; result outside `i64` → `OutOfRange`.
pub(crate) fn quantize(x: f64, prec: u8) -> Result<i64, QuantizeError> {
    const DIGITS: u32 = f64::MANTISSA_DIGITS - 1;
    if !x.is_finite() {
        return Err(QuantizeError::NonFinite);
    }
    let bits = x.to_bits();
    let fraction = bits & ((1 << DIGITS) - 1);
    let exponent = (bits >> DIGITS) & 0x7ff;
    // `x` is `whole * 2^-shift`. Very small numbers have no leading 1.
    let (whole, shift) = match exponent {
        0 => (fraction, 1074),
        _ => (fraction | (1 << DIGITS), 1075 - exponent.cast_signed()),
    };
    // At most 53 + 64 bits.
    let scaled = u128::from(whole) * u128::from(10_u64.pow(u32::from(prec)));
    let units = match shift {
        128.. => 0,
        1.. => {
            let (units, rest) = (scaled >> shift, scaled & ((1 << shift) - 1));
            let half = 1 << (shift - 1);
            units + u128::from(rest > half || (rest == half && units % 2 == 1))
        }
        // More is at least 2^64.
        -11..=0 => scaled << -shift,
        _ if scaled == 0 => 0,
        _ => return Err(QuantizeError::OutOfRange),
    };
    let units = i128::try_from(units).map_err(|_| QuantizeError::OutOfRange)?;
    i64::try_from(if x < 0.0 { -units } else { units }).map_err(|_| QuantizeError::OutOfRange)
}

/// Decimal text of a fixed-point value, as written to snapshot files.
///
/// `(125, 2)` → `1.25`, `(-5, 2)` → `-0.05`, `(7, 0)` → `7`. Integer math only, so it is exact
/// for every `i64`, including `i64::MIN`.
pub(crate) fn format_fixed(value: i64, prec: u8) -> String {
    // From the last digit to the first. At most 19 digits, a point and a sign.
    let mut text = [b'0'; 21];
    let mut start = text.len();
    let mut add = |c: u8| {
        start -= 1;
        text[start] = c;
    };
    let mut rest = value.unsigned_abs();
    let mut digits = 0;
    while rest > 0 || digits <= prec {
        if digits == prec && prec > 0 {
            add(b'.');
        }
        add(b'0' + u8::try_from(rest % 10).expect("a digit"));
        rest /= 10;
        digits += 1;
    }
    if value < 0 {
        add(b'-');
    }
    str::from_utf8(&text[start..])
        .expect("only ASCII")
        .to_owned()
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
        Kind::Duration => parse_duration(text).map(Value::Duration),
        Kind::Text => Some(Value::Text(text.into())),
    }
}

/// `None` after about 292 years, as it doesn't fit.
pub(crate) fn nanos(time: Duration) -> Option<i64> {
    i64::try_from(time.as_nanos()).ok()
}

/// The unit that fits how long it is, with as many decimal places as it needs: `1s`, `1.99s`, `50.001ms`, `7ns`. Zero is `0s`.
pub(crate) fn format_duration(time: Duration) -> String {
    let nanos = time.as_nanos();
    let fits = |(_, one): &&(&str, i64)| nanos >= u128::from(one.unsigned_abs());
    let (unit, one) = TIME_UNITS.iter().find(fits).unwrap_or(&TIME_UNITS[0]);
    let one = u128::from(one.unsigned_abs());
    let (whole, rest) = (nanos / one, nanos % one);
    if rest == 0 {
        return format!("{whole}{unit}");
    }
    let digits = one.ilog10() as usize;
    let rest = format!("{rest:0digits$}");
    format!("{whole}.{}{unit}", rest.trim_end_matches('0'))
}

/// The inverse of [`format_duration`]. Also accepts other spellings, such as `1500ms`.
pub(crate) fn parse_duration(text: &str) -> Option<Duration> {
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (number, unit) = text.split_at(split);
    let (_, one) = TIME_UNITS.iter().find(|(name, _)| *name == unit)?;
    let (whole, rest) = number.split_once('.').unwrap_or((number, "0"));
    let digits = one.ilog10() as usize;
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = match rest.trim_end_matches('0') {
        "" if all_digits(rest) => "0",
        rest => rest,
    };
    if !all_digits(whole) || !all_digits(rest) || (rest != "0" && rest.len() > digits) {
        return None;
    }
    let rest = format!("{rest:0<digits$}").parse::<u128>().ok()?;
    let nanos = (whole.parse::<u128>().ok()?)
        .checked_mul(one.unsigned_abs().into())?
        .checked_add(if *one == 1 { 0 } else { rest })?;
    let secs = u64::try_from(nanos / 1_000_000_000).ok()?;
    let rest = u32::try_from(nanos % 1_000_000_000).ok()?;
    Some(Duration::new(secs, rest))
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

        /// Rust writes the decimals of a float exactly.
        #[test]
        fn quantize_is_exact(bits in any::<u64>(), small in -1e6..1e6_f64, eighths in -99_999..99_999_i32, prec in 0_u8..=9) {
            for x in [f64::from_bits(bits), small, f64::from(eighths) / 8.0] {
                let text = format!("{x:.*}", usize::from(prec)).replace('.', "");
                prop_assert_eq!(quantize(x, prec).ok(), text.parse().ok(), "{} prec {}", x, prec);
            }
        }

        #[test]
        fn quantize_is_monotonic(a in -1e9f64..1e9, b in -1e9f64..1e9, prec in 0u8..=9) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            prop_assert!(quantize(lo, prec).unwrap() <= quantize(hi, prec).unwrap());
        }
    }
}
