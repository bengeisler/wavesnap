use std::cmp::Ordering;

/// A part of a way, from nothing to all of it. It is an exact fraction, so a value in between doesn't depend on how a float is
/// rounded.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Part {
    part: u128,
    /// Never 0.
    whole: u128,
}

impl Part {
    pub(crate) const ALL: Self = Self { part: 1, whole: 1 };

    /// For which part of the way from `a` to `b` it gets to `x`, which is between both. If there is no way, it is at its end.
    pub(crate) fn of(a: i128, b: i128, x: i128) -> Self {
        if a == b {
            return Self::ALL;
        }
        let x = x.clamp(a.min(b), a.max(b));
        Self {
            part: x.abs_diff(a),
            whole: b.abs_diff(a),
        }
    }

    pub(crate) fn is_nothing(self) -> bool {
        self.part == 0
    }

    pub(crate) fn is_all(self) -> bool {
        self.part == self.whole
    }

    /// The whole number that is nearest to what is there on the way from `a` to `b`. In the middle between two, it is the even
    /// one, as for every number that is recorded.
    ///
    /// One of both can be a time, which is below 2^94 ns. The values of a signal are always less than 2^64 apart.
    pub(crate) fn between(self, a: i128, b: i128) -> i128 {
        let (way, rest) = self.share(b.abs_diff(a));
        let way = i128::try_from(way).expect("it is a part of it");
        let (value, next) = if a < b {
            (a + way, a + way + 1)
        } else {
            (a - way, a - way - 1)
        };
        match (rest * 2).cmp(&self.whole) {
            Ordering::Less => value,
            Ordering::Equal if value % 2 == 0 => value,
            _ => next,
        }
    }

    /// Whether this comes before or after another part of the same way.
    pub(crate) fn compare(self, other: Self) -> Ordering {
        let (share, rest) = self.share(other.whole);
        share.cmp(&other.part).then(rest.cmp(&0))
    }

    /// This part of a `way`, and what is left of it, in parts of `whole`.
    fn share(self, way: u128) -> (u128, u128) {
        let Self { part, whole } = self;
        // In two steps, as the product can be too large for one.
        let (high, low) = (way >> 32, way & 0xffff_ffff);
        let (first, rest) = (high * part / whole, high * part % whole);
        let rest = (rest << 32) + low * part;
        ((first << 32) + rest / whole, rest % whole)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn the_middle_is_even_in_both_directions() {
        let half = Part::of(0, 2, 1);
        for (a, b, middle) in [(0, 1, 0), (1, 2, 2), (0, 5, 2), (-3, 0, -2), (-1, 0, 0)] {
            assert_eq!(half.between(a, b), middle, "{a} {b}");
            assert_eq!(half.between(b, a), middle, "{b} {a}");
        }
        assert_eq!(Part::of(5, 5, 5).between(1, 7), 7);
    }

    proptest! {
        /// A longer way with the same part of it, up to the largest numbers, gives the same value.
        #[test]
        fn nothing_overflows(a: i64, b: i64, part in 0..=1000_i128, whole in 1..=1000_i128, zeros in 0..84) {
            let part = part.min(whole);
            let (a, b) = (i128::from(a), i128::from(b));
            let value = Part::of(0, whole, part).between(a, b);
            prop_assert_eq!(Part::of(0, whole << zeros, part << zeros).between(a, b), value);
            let off = ((value - a) * whole - (b - a) * part).abs() * 2;
            prop_assert!(off < whole || off == whole && value % 2 == 0);
        }
    }
}
