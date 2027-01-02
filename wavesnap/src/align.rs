//! Matching two sequences in their order, such as the rows of two tables or the messages of two
//! recordings.

/// Sequences with more pairs than this are matched by position.
const MAX_PAIRS: usize = 4_000_000;

/// Elements of an old and a new sequence that belong together, or are only in one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pair {
    Both(usize, usize),
    Gone(usize),
    New(usize),
}

/// Matches `n` elements with `m` others like [`align`], but if these are too many, those that `anchors` have in
/// common first, and then only what is between them. `anchors` are pairs in ascending order.
pub(crate) fn align_many(
    n: usize,
    m: usize,
    anchors: impl FnOnce() -> Vec<(usize, usize)>,
    equal: impl Fn(usize, usize) -> Option<usize>,
) -> Vec<Pair> {
    if n.saturating_mul(m) <= MAX_PAIRS {
        return align(n, m, equal);
    }
    let mut pairs = Vec::new();
    let (mut from_i, mut from_j) = (0, 0);
    for (i, j) in anchors().into_iter().chain([(n, m)]) {
        let between = align(i - from_i, j - from_j, |a, b| equal(from_i + a, from_j + b));
        pairs.extend(between.into_iter().map(|pair| match pair {
            Pair::Both(a, b) => Pair::Both(from_i + a, from_j + b),
            Pair::Gone(a) => Pair::Gone(from_i + a),
            Pair::New(b) => Pair::New(from_j + b),
        }));
        if i < n {
            pairs.push(Pair::Both(i, j));
        }
        (from_i, from_j) = (i + 1, j + 1);
    }
    pairs
}

/// Matches `n` elements with `m` others in their order, so that as much as possible is equal. `equal`
/// says how much; `None` if two can't belong together.
pub(crate) fn align(
    n: usize,
    m: usize,
    equal: impl Fn(usize, usize) -> Option<usize>,
) -> Vec<Pair> {
    if n.saturating_mul(m) > MAX_PAIRS {
        let common = (0..n.min(m)).flat_map(|i| match equal(i, i) {
            Some(_) => vec![Pair::Both(i, i)],
            None => vec![Pair::Gone(i), Pair::New(i)],
        });
        let rest = (m.min(n)..n)
            .map(Pair::Gone)
            .chain((n.min(m)..m).map(Pair::New));
        return common.chain(rest).collect();
    }
    // The best for the elements from i and j on. A match counts even if nothing is equal.
    let at = |i, j| i * (m + 1) + j;
    let mut best = vec![0_usize; at(n, m) + 1];
    let score = |i, j| equal(i, j).map(|equal| equal + 1);
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let skip = best[at(i + 1, j)].max(best[at(i, j + 1)]);
            let both = score(i, j).map_or(0, |s| s + best[at(i + 1, j + 1)]);
            best[at(i, j)] = skip.max(both);
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut pairs = Vec::new();
    while i < n || j < m {
        let here = best[at(i, j)];
        let both = i < n && j < m;
        if both && score(i, j).is_some_and(|s| s + best[at(i + 1, j + 1)] == here) {
            pairs.push(Pair::Both(i, j));
            i += 1;
            j += 1;
        } else if j == m || (both && best[at(i + 1, j)] == here) {
            pairs.push(Pair::Gone(i));
            i += 1;
        } else {
            pairs.push(Pair::New(j));
            j += 1;
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Without the anchors, a missing one shifts all that follow.
    #[test]
    fn many_elements_are_matched_around_anchors() {
        let old: Vec<u32> = (0..3000).collect();
        let new: Vec<u32> = old
            .iter()
            .copied()
            .filter(|x| ![700, 2000, 2001].contains(x))
            .chain([9])
            .collect();
        let anchors = || {
            let in_new = |x: &u32| new.iter().position(|y| y == x);
            let far = old.iter().filter(|x| **x % 100 == 50);
            far.filter_map(|x| Some((*x as usize, in_new(x)?)))
                .collect()
        };
        let equal = |i: usize, j: usize| Some(usize::from(old[i] == new[j]) * 10);
        let pairs = align_many(old.len(), new.len(), anchors, equal);
        let gone: Vec<_> = pairs
            .iter()
            .filter(|p| matches!(p, Pair::Gone(_)))
            .collect();
        assert_eq!(
            gone,
            [&Pair::Gone(700), &Pair::Gone(2000), &Pair::Gone(2001)]
        );
        assert_eq!(pairs.last(), Some(&Pair::New(new.len() - 1)));
        assert_eq!(pairs.len(), 3001);
        let in_order = |pair: &[Pair]| match (pair[0], pair[1]) {
            (Pair::Both(a, b), Pair::Both(c, d)) => a < c && b < d,
            _ => true,
        };
        assert!(pairs.windows(2).all(in_order));
    }

    #[test]
    fn elements_are_matched_by_key_and_content() {
        use Pair::{Both, Gone, New};
        let align = |old: &[(u8, u8)], new: &[(u8, u8)]| {
            align(old.len(), new.len(), |i, j| {
                (old[i].0 == new[j].0).then(|| usize::from(old[i].1 == new[j].1))
            })
        };
        assert_eq!(align(&[], &[(1, 0)]), [New(0)]);
        assert_eq!(align(&[(1, 0)], &[]), [Gone(0)]);
        assert_eq!(align(&[(1, 0)], &[(2, 0)]), [Gone(0), New(0)]);
        // Of two with the same key, the one with the same content.
        assert_eq!(align(&[(1, 5)], &[(1, 0), (1, 5)]), [New(0), Both(0, 1)]);
        assert_eq!(align(&[(1, 0), (1, 5)], &[(1, 5)]), [Gone(0), Both(1, 0)]);
        assert_eq!(
            align(&[(1, 0), (2, 0), (3, 0)], &[(1, 1), (3, 0)]),
            [Both(0, 0), Gone(1), Both(2, 1)]
        );
        // Too many to compare each with each.
        let n = 2100;
        let pairs = super::align(n, n + 1, |i, _| (i != 7).then_some(1));
        assert_eq!(pairs[6..10], [Both(6, 6), Gone(7), New(7), Both(8, 8)]);
        assert_eq!(pairs.last(), Some(&New(n)));
        let pairs = super::align(n + 1, n, |_, _| Some(1));
        assert_eq!(pairs.last(), Some(&Gone(n)));
    }

    /// The best score there is, by trying everything.
    fn best(old: &[(u8, u8)], new: &[(u8, u8)]) -> usize {
        let (Some((o, old_rest)), Some((n, new_rest))) = (old.split_first(), new.split_first())
        else {
            return 0;
        };
        let skip = best(old_rest, new).max(best(old, new_rest));
        if o.0 == n.0 {
            skip.max(1 + usize::from(o.1 == n.1) + best(old_rest, new_rest))
        } else {
            skip
        }
    }

    proptest! {
        #[test]
        fn the_best_match_is_found(
            old in prop::collection::vec((0..3u8, 0..2u8), 0..6),
            new in prop::collection::vec((0..3u8, 0..2u8), 0..6),
        ) {
            let pairs = align(old.len(), new.len(), |i, j| {
                (old[i].0 == new[j].0).then(|| usize::from(old[i].1 == new[j].1))
            });
            let score = |p: &Pair| match *p {
                Pair::Both(i, j) => 1 + usize::from(old[i].1 == new[j].1),
                _ => 0,
            };
            prop_assert_eq!(pairs.iter().map(score).sum::<usize>(), best(&old, &new));
            // Every element is there once, in order.
            let olds = pairs.iter().filter_map(|p| match p {
                Pair::Both(i, _) | Pair::Gone(i) => Some(*i),
                Pair::New(_) => None,
            });
            prop_assert!(olds.eq(0..old.len()));
            let news = pairs.iter().filter_map(|p| match p {
                Pair::Both(_, j) | Pair::New(j) => Some(*j),
                Pair::Gone(_) => None,
            });
            prop_assert!(news.eq(0..new.len()));
        }
    }
}
