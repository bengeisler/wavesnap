//! Discrete time.

use std::fmt;
use std::time::Duration;

/// A point in time, measured in discrete ticks starting at 0.
///
/// What a tick means (a PLC scan cycle, a clock edge, a simulation step) is up to the test;
/// [`Timebase`] can describe it for display.
///
/// ```
/// use wavesnap::Tick;
///
/// assert!(Tick(3) < Tick(10));
/// assert_eq!(Tick(12).to_string(), "@12"); // same notation as snapshot files
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Tick(pub u64);

impl fmt::Display for Tick {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "@{}", self.0)
    }
}

/// What a tick is called in renders. See [`Timebase`] for how it is compared.
///
/// ```
/// use wavesnap::TimeUnit;
///
/// assert_eq!(TimeUnit::Cycle.as_str(), "cycle");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum TimeUnit {
    /// A generic tick.
    #[default]
    Tick,
    /// A scan or clock cycle.
    Cycle,
}

impl TimeUnit {
    /// The keyword used in snapshot files (`time-unit: cycle`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            TimeUnit::Tick => "tick",
            TimeUnit::Cycle => "cycle",
        }
    }
}

/// How ticks map to real time. For display: values are compared by tick. A changed timebase is a
/// difference of its own ([`Note::Timebase`](crate::Note::Timebase)), as the snapshot file changes
/// with it.
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Timebase, TimeUnit};
///
/// // A PLC with a 10 ms scan cycle:
/// let tb = Timebase::cycles(Duration::from_millis(10));
/// assert_eq!(tb.unit, TimeUnit::Cycle);
/// assert_eq!(tb.period, Some(Duration::from_millis(10)));
///
/// // Abstract steps without a known duration (also the default):
/// assert_eq!(Timebase::ticks(), Timebase::default());
/// assert_eq!(Timebase::ticks().period, None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct Timebase {
    /// What a tick is called.
    pub unit: TimeUnit,
    /// Real duration of one tick, if known.
    pub period: Option<Duration>,
}

impl Timebase {
    /// Plain ticks without a known duration.
    #[must_use]
    pub const fn ticks() -> Self {
        Self {
            unit: TimeUnit::Tick,
            period: None,
        }
    }

    /// Cycles of a fixed duration, e.g. a PLC scan cycle.
    #[must_use]
    pub const fn cycles(period: Duration) -> Self {
        Self {
            unit: TimeUnit::Cycle,
            period: Some(period),
        }
    }
}
