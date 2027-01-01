//! Discrete time.

use std::fmt;
use std::time::Duration;

/// A point in time. wavesnap counts time in ticks, starting at 0.
///
/// What a tick is depends on your system: a cycle of a PLC, a clock edge, or a step of a simulation. With a [`Timebase`],
/// you can say how long it is.
///
/// ```
/// use wavesnap::Tick;
///
/// assert!(Tick(3) < Tick(10));
/// assert_eq!(Tick(12).to_string(), "@12"); // as in a `.wave` file
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Tick(pub u64);

impl fmt::Display for Tick {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "@{}", self.0)
    }
}

/// What a tick is called, see [`Timebase`].
///
/// ```
/// use wavesnap::data::TimeUnit;
///
/// assert_eq!(TimeUnit::Cycle.as_str(), "cycle");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum TimeUnit {
    /// Just a tick.
    #[default]
    Tick,
    /// A cycle of a program or a clock.
    Cycle,
}

impl TimeUnit {
    /// What it is called in a `.wave` file.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            TimeUnit::Tick => "tick",
            TimeUnit::Cycle => "cycle",
        }
    }
}

/// How long a tick is. If you say it, pictures show the time in ms or s, and rulers measure it. Otherwise, they count ticks.
///
/// Values are always compared tick by tick. If the length of a tick changes, the test fails as well.
///
/// ```
/// use std::time::Duration;
/// use wavesnap::data::TimeUnit;
/// use wavesnap::Timebase;
///
/// // A PLC with a cycle of 10 ms:
/// let timebase = Timebase::cycles(Duration::from_millis(10));
/// assert_eq!(timebase.unit, TimeUnit::Cycle);
/// assert_eq!(timebase.period, Some(Duration::from_millis(10)));
///
/// // Ticks that have no length. This is the default:
/// assert_eq!(Timebase::ticks(), Timebase::default());
/// assert_eq!(Timebase::ticks().period, None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Timebase {
    /// What a tick is called.
    pub unit: TimeUnit,
    /// How long a tick is, if you know it.
    pub period: Option<Duration>,
}

impl Timebase {
    /// Ticks that have no length.
    #[must_use]
    pub const fn ticks() -> Self {
        Self {
            unit: TimeUnit::Tick,
            period: None,
        }
    }

    /// Cycles that are all `period` long, such as those of a PLC.
    #[must_use]
    pub const fn cycles(period: Duration) -> Self {
        Self {
            unit: TimeUnit::Cycle,
            period: Some(period),
        }
    }
}
