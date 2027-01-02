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

/// The ticks of all `lists`, each only once and in order. Each list has to be in order already, so this is much faster than to
/// sort them.
pub(crate) fn merged(mut lists: Vec<Vec<Tick>>) -> Vec<Tick> {
    while lists.len() > 1 {
        let mut rest = lists.into_iter();
        let mut pairs = Vec::new();
        while let Some(a) = rest.next() {
            pairs.push(match rest.next() {
                Some(b) => merged_pair(&a, &b),
                None => a,
            });
        }
        lists = pairs;
    }
    let mut all = lists.pop().unwrap_or_default();
    all.dedup();
    all
}

fn merged_pair(a: &[Tick], b: &[Tick]) -> Vec<Tick> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let next = a[i].0.min(b[j].0);
        out.push(Tick(next));
        i += usize::from(a[i].0 == next);
        j += usize::from(b[j].0 == next);
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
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

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn merging_is_like_sorting(mut lists in prop::collection::vec(prop::collection::vec(0_u64..30, 0..9), 0..6)) {
            for list in &mut lists {
                list.sort_unstable();
            }
            let mut all = lists.concat();
            all.sort_unstable();
            all.dedup();
            let lists = lists.into_iter().map(|list| list.into_iter().map(Tick).collect()).collect();
            prop_assert_eq!(merged(lists), all.into_iter().map(Tick).collect::<Vec<_>>());
        }
    }
}
