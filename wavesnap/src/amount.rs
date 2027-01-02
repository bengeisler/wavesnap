//! Numbers and durations that a test gives: limits, tolerances, the ends of an axis.

use std::fmt;
use std::time::Duration;

use crate::signal::{Kind, SignalDecl};
use crate::value::{QuantizeError, format_duration, nanos, parse_duration, quantize};

/// A limit, a tolerance or the end of an axis: a number, or a [`Duration`] if the signal is one. You don't need this type
/// yourself, as both are converted to it.
///
/// A plain number doesn't fit a duration, as nobody would know whether 50 means seconds or milliseconds:
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Edge, Plot};
///
/// let plot = Plot::all()
///     .range("ton.et", Duration::ZERO, Duration::from_millis(100))
///     .marker("half", Edge::above("ton.et", Duration::from_millis(25)))
///     .marker("hot", Edge::above("temperature", 80.5));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Amount(Of);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Of {
    Whole(i128),
    Decimal(f64),
    Time(Duration),
}

macro_rules! whole {
    ($($t:ty),*) => {$(
        impl From<$t> for Amount {
            fn from(number: $t) -> Self {
                Self(Of::Whole(number.into()))
            }
        }
    )*};
}

whole!(u8, u16, u32, u64, i8, i16, i32, i64, i128);

impl From<usize> for Amount {
    fn from(number: usize) -> Self {
        Self(Of::Whole(number.try_into().expect("at most 64 bits")))
    }
}

impl From<isize> for Amount {
    fn from(number: isize) -> Self {
        Self(Of::Whole(number.try_into().expect("at most 64 bits")))
    }
}

impl From<f64> for Amount {
    fn from(number: f64) -> Self {
        Self(Of::Decimal(number))
    }
}

impl From<f32> for Amount {
    /// The number that one reads: 0.1, and not 0.10000000149.
    fn from(number: f32) -> Self {
        let read = number.to_string().parse();
        Self(Of::Decimal(read.unwrap_or_else(|_| number.into())))
    }
}

impl From<Duration> for Amount {
    fn from(time: Duration) -> Self {
        Self(Of::Time(time))
    }
}

/// As in a `.wave` file: `12.5` or `50ms`.
impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Of::Whole(number) => number.fmt(f),
            // `1e300` rather than all of its digits.
            Of::Decimal(number) if number.abs() >= 1e16 => write!(f, "{number:e}"),
            Of::Decimal(number) => number.fmt(f),
            Of::Time(time) => f.write_str(&format_duration(time)),
        }
    }
}

impl Amount {
    /// The inverse of `Display`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let whole = text.parse().ok().map(Of::Whole);
        let of = whole.or_else(|| text.parse().ok().map(Of::Decimal));
        of.or_else(|| parse_duration(text).map(Of::Time)).map(Self)
    }

    /// In the unit of a signal. Of a duration, that is seconds.
    #[allow(clippy::cast_precision_loss, reason = "for drawing")]
    pub(crate) fn number_in(self, decl: &SignalDecl) -> Result<f64, String> {
        self.fits(decl)?;
        Ok(match self.0 {
            Of::Whole(number) => number as f64,
            Of::Decimal(number) => number,
            Of::Time(time) => match nanos_of_unit(decl) {
                Some(unit) => time.as_nanos() as f64 / unit as f64,
                None => time.as_secs_f64(),
            },
        })
    }

    /// In units of the last decimal place. `None` if it has more of them than the signal.
    pub(crate) fn units_in(self, decl: &SignalDecl) -> Result<Option<i64>, String> {
        self.fits(decl)?;
        let decimals = decl.kind.decimals().unwrap_or(0);
        let too_large = |_| QuantizeError::OutOfRange.to_string();
        Ok(match self.0 {
            Of::Whole(number) => {
                let units = number.checked_mul(10_i128.pow(decimals.into()));
                Some(i64::try_from(units.unwrap_or(i128::MAX)).map_err(too_large)?)
            }
            Of::Decimal(number) => {
                let units = quantize(number, decimals).map_err(|e| e.to_string())?;
                is_exact(number, units, decimals).then_some(units)
            }
            Of::Time(time) => {
                let (whole, rest) = divided(time, decl).ok_or_else(|| too_large_time(time))?;
                (rest == 0).then_some(whole)
            }
        })
    }

    /// The largest number that isn't above it, and the smallest one that isn't below, in units of the last decimal place. They
    /// differ if it lies between two numbers that the signal can have.
    pub(crate) fn around(self, decl: &SignalDecl) -> Option<[i64; 2]> {
        let Of::Time(time) = self.0 else {
            return None;
        };
        self.fits(decl).ok()?;
        let (whole, rest) = divided(time, decl)?;
        Some([whole, whole.saturating_add(i64::from(rest > 0))])
    }

    pub(crate) fn is_positive(self) -> bool {
        match self.0 {
            Of::Whole(number) => number > 0,
            Of::Decimal(number) => number.is_finite() && number > 0.0,
            Of::Time(time) => !time.is_zero(),
        }
    }

    pub(crate) fn nanos(self) -> Option<i64> {
        match self.0 {
            Of::Time(time) => nanos(time),
            _ => None,
        }
    }

    /// `None` for a number and a duration.
    pub(crate) fn is_less(self, other: Self) -> Option<bool> {
        #[allow(clippy::cast_precision_loss, reason = "a rough comparison")]
        let number = |of: Of| match of {
            Of::Whole(number) => Some(number as f64),
            Of::Decimal(number) => Some(number),
            Of::Time(_) => None,
        };
        match (self.0, other.0) {
            (Of::Time(a), Of::Time(b)) => Some(a < b),
            (a, b) => Some(number(a)? < number(b)?),
        }
    }

    pub(crate) fn is_finite(self) -> bool {
        !matches!(self.0, Of::Decimal(number) if !number.is_finite())
    }

    pub(crate) fn is_time(self) -> bool {
        matches!(self.0, Of::Time(_))
    }

    /// Only a duration, or a number with a unit of time, can be compared with a duration.
    fn fits(self, decl: &SignalDecl) -> Result<(), String> {
        let path = &decl.path;
        let is_duration = decl.is_duration();
        match self.0 {
            Of::Time(_) if is_duration || nanos_of_unit(decl).is_some() => Ok(()),
            Of::Time(time) => Err(format!(
                "`{path}` isn't a duration, so it needs a number here, not {}",
                format_duration(time)
            )),
            _ if is_duration => Err(format!(
                "`{path}` is a duration, so it needs one here, such as `Duration::from_millis(50)`, not {self}"
            )),
            _ => Ok(()),
        }
    }
}

pub(crate) fn too_large_time(time: Duration) -> String {
    format!("{} is too long", format_duration(time))
}

/// How many units of the last decimal place it is, and how many nanoseconds are left.
fn divided(time: Duration, decl: &SignalDecl) -> Option<(i64, i64)> {
    let all = nanos(time)?;
    let one = match decl.kind {
        Kind::Duration => 1,
        _ => nanos_of_unit(decl)?,
    };
    let scale = 10_i64.pow(match decl.kind {
        Kind::Duration => 0,
        _ => decl.kind.decimals()?.into(),
    });
    // Each number of the signal is a whole number of nanoseconds, or there are several of them in one.
    if one % scale == 0 {
        Some((all / (one / scale), all % (one / scale)))
    } else {
        Some((all.checked_mul(scale)? / one, all.checked_mul(scale)? % one))
    }
}

/// For a number with a unit of time.
fn nanos_of_unit(decl: &SignalDecl) -> Option<i64> {
    (decl.kind.decimals()).and_then(|_| nanos_per(decl.unit.as_deref()?))
}

/// The units of durations with their nanoseconds, largest first.
pub(crate) const TIME_UNITS: [(&str, i64); 4] = [
    ("s", 1_000_000_000),
    ("ms", 1_000_000),
    ("us", 1_000),
    ("ns", 1),
];

/// The nanoseconds of a time unit; `None` for any other unit. Accepts both characters for `µ`.
pub(crate) fn nanos_per(unit: &str) -> Option<i64> {
    let unit = match unit {
        "\u{b5}s" | "\u{3bc}s" => "us",
        unit => unit,
    };
    let mut units = TIME_UNITS.iter();
    units
        .find(|(name, _)| *name == unit)
        .map(|(_, nanos)| *nanos)
}

/// Whether `units` at `prec` decimal places are `value`, apart from what a calculation in floats is off by.
#[allow(clippy::cast_precision_loss, reason = "compared with a margin")]
pub(crate) fn is_exact(value: f64, units: i64, prec: u8) -> bool {
    let rounded = units as f64 / 10_f64.powi(i32::from(prec));
    (rounded - value).abs() <= value.abs() * 1e-12
}
