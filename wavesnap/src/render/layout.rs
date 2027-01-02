//! Tick → column mapping, shared by all renderers.
//!
//! An [`Axis`] decides which ticks are shown and how many columns each gets:
//!
//! 1. **Everything fits** (`ticks ≤ width`): every tick, uniformly scaled to 1–4 columns.
//! 2. **Fold:** quiet stretches longer than [`FOLD_MIN`] ticks (no change in any shown row)
//!    keep their first [`FOLD_KEEP`] ticks, so the new value is visible, and the rest becomes a
//!    gap of [`GAP_WIDTH`] columns. Values are constant inside a gap by construction.
//! 3. **Window:** if it still doesn't fit, show what fits from [`CONTEXT`] ticks before the
//!    focus (the first difference), at one column per tick.
//!
//! Never below one column per tick: every change in the shown range gets its own column, so no
//! pulse can vanish. Instead of step 3, columns can also be narrower than a pixel or a cell of the
//! terminal, see [`Axis::overview`].

use std::ops::Range;

use crate::time::Tick;

/// Columns of a folded quiet stretch.
pub(crate) const GAP_WIDTH: usize = 3;
/// Quiet stretches longer than this are folded.
pub(crate) const FOLD_MIN: u64 = 8;
/// Ticks kept visible at the start of a folded stretch.
pub(crate) const FOLD_KEEP: u64 = 2;
/// Most columns per tick when everything fits.
pub(crate) const MAX_SCALE: usize = 4;
/// Ticks shown before the focus when windowing.
pub(crate) const CONTEXT: u64 = 4;
/// In an [overview](Axis::overview), quiet stretches are folded if that saves more than this factor.
const WORTH_FOLDING: u64 = 4;
/// Most columns per tick for an explicit range ([`Axis::range`]), i.e. the deepest zoom.
pub(crate) const MAX_ZOOM: usize = 64;

/// A run of the axis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Piece {
    /// Shown ticks, `scale` columns each.
    Ticks(Range<Tick>),
    /// A folded quiet stretch, [`GAP_WIDTH`] columns.
    Gap(Range<Tick>),
}

/// One terminal column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Column {
    /// A column of a tick; `first` for the first of its `scale` columns.
    Tick { tick: Tick, first: bool },
    /// Column `index` (`0..GAP_WIDTH`) of a folded stretch.
    Gap { range: Range<Tick>, index: usize },
}

/// Which ticks are shown, and how wide. See the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Axis {
    pub(crate) pieces: Vec<Piece>,
    /// Columns per shown tick.
    pub(crate) scale: usize,
    /// The whole range that could be shown.
    pub(crate) full: Range<Tick>,
}

impl Axis {
    /// Lays out `full` in `width` columns if it fits, or else in up to `most`, which are narrower than a pixel or
    /// a cell of the terminal then, but a pulse is still a line. `events` are the ticks where any shown row
    /// changes (unsorted, any range); `focus` is where a window starts (minus context).
    /// Then all of `full` is shown. Quiet stretches are
    /// folded only if that makes the rest much wider.
    pub(crate) fn overview(
        full: Range<Tick>,
        events: &[Tick],
        focus: Tick,
        width: usize,
        most: usize,
    ) -> Self {
        let pieces = match Self::fitting(&full, events, width) {
            Ok(axis) => return axis,
            Err(pieces) => pieces,
        };
        let (ticks, gaps) = count(&pieces);
        let folded = ticks + GAP_WIDTH as u64 * gaps;
        let len = full.end.0 - full.start.0;
        let pieces = if len <= most as u64 && len / WORTH_FOLDING <= folded {
            vec![Piece::Ticks(full.clone())]
        } else if folded <= most as u64 {
            pieces
        } else {
            return Self::windowed(full, &pieces, focus, most);
        };
        Axis {
            pieces,
            scale: 1,
            full,
        }
    }

    fn windowed(full: Range<Tick>, pieces: &[Piece], focus: Tick, width: usize) -> Self {
        let start = focus.0.saturating_sub(CONTEXT).min(full.end.0 - 1);
        Axis {
            pieces: window(pieces, start, width),
            scale: 1,
            full,
        }
    }

    /// Everything in at most `width` columns, if necessary with folds. Otherwise, the pieces with folds.
    fn fitting(full: &Range<Tick>, events: &[Tick], width: usize) -> Result<Self, Vec<Piece>> {
        let len = full.end.0.saturating_sub(full.start.0);
        let mut axis = Axis {
            pieces: Vec::new(),
            scale: 1,
            full: full.clone(),
        };
        if len == 0 {
            return Ok(axis);
        }
        if len <= width as u64 {
            axis.pieces = vec![Piece::Ticks(full.clone())];
            axis.scale = (width / usize::try_from(len).expect("len ≤ width")).clamp(1, MAX_SCALE);
            return Ok(axis);
        }

        // Most are in order already, which is fast.
        let mut bounds: Vec<u64> = vec![full.start.0];
        bounds
            .extend((events.iter().map(|t| t.0)).filter(|t| full.start.0 < *t && *t < full.end.0));
        bounds.push(full.end.0);
        bounds.sort_unstable();
        bounds.dedup();
        let mut pieces: Vec<Piece> = Vec::new();
        for pair in bounds.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b - a > FOLD_MIN {
                push_ticks(&mut pieces, Tick(a)..Tick(a + FOLD_KEEP));
                pieces.push(Piece::Gap(Tick(a + FOLD_KEEP)..Tick(b)));
            } else {
                push_ticks(&mut pieces, Tick(a)..Tick(b));
            }
        }
        let (ticks, gaps) = count(&pieces);
        if ticks + GAP_WIDTH as u64 * gaps > width as u64 {
            return Err(pieces);
        }
        let room = width - GAP_WIDTH * usize::try_from(gaps).expect("gaps ≤ width");
        axis.scale = (room / usize::try_from(ticks).expect("ticks ≤ width")).clamp(1, MAX_SCALE);
        axis.pieces = pieces;
        Ok(axis)
    }

    /// Exactly the ticks of `range` (clamped to `full`), as wide as fits: up to
    /// [`MAX_ZOOM`] columns per tick, no folding. If `range` has more ticks than `width`, one column per tick
    /// for the first `most` of them, as in an [overview](Self::overview).
    pub(crate) fn range(full: Range<Tick>, range: Range<Tick>, width: usize, most: usize) -> Self {
        let width = width.max(1);
        let start = range.start.max(full.start).min(full.end);
        let end = range.end.min(full.end).max(start);
        let len = usize::try_from(end.0 - start.0).unwrap_or(usize::MAX);
        let mut axis = Axis {
            pieces: Vec::new(),
            scale: 1,
            full,
        };
        if len == 0 {
            return axis;
        }
        if len <= width {
            axis.scale = (width / len).clamp(1, MAX_ZOOM);
            axis.pieces = vec![Piece::Ticks(start..end)];
        } else {
            let end = end.min(Tick(start.0.saturating_add(most.max(width) as u64)));
            axis.pieces = vec![Piece::Ticks(start..end)];
        }
        axis
    }

    /// Total columns.
    #[cfg(test)]
    pub(crate) fn width(&self) -> usize {
        self.columns().len()
    }

    /// First and last shown tick (`last` exclusive); empty if nothing is shown.
    pub(crate) fn shown(&self) -> Range<Tick> {
        let start = match self.pieces.first() {
            Some(Piece::Ticks(r) | Piece::Gap(r)) => r.start,
            None => self.full.start,
        };
        let end = match self.pieces.last() {
            Some(Piece::Ticks(r) | Piece::Gap(r)) => r.end,
            None => self.full.start,
        };
        start..end
    }

    /// Whether ticks of [`Self::full`] are cut off by the window.
    pub(crate) fn is_windowed(&self) -> bool {
        self.shown() != self.full && self.full.start < self.full.end
    }

    /// The columns, left to right.
    pub(crate) fn columns(&self) -> Vec<Column> {
        let mut out = Vec::new();
        for piece in &self.pieces {
            match piece {
                Piece::Ticks(r) => {
                    for t in r.start.0..r.end.0 {
                        for i in 0..self.scale {
                            out.push(Column::Tick {
                                tick: Tick(t),
                                first: i == 0,
                            });
                        }
                    }
                }
                Piece::Gap(r) => {
                    for index in 0..GAP_WIDTH {
                        out.push(Column::Gap {
                            range: r.clone(),
                            index,
                        });
                    }
                }
            }
        }
        out
    }
}

/// Appends a tick range, merging it with a preceding adjacent one.
fn push_ticks(pieces: &mut Vec<Piece>, range: Range<Tick>) {
    if let Some(Piece::Ticks(last)) = pieces.last_mut()
        && last.end == range.start
    {
        last.end = range.end;
        return;
    }
    pieces.push(Piece::Ticks(range));
}

/// `(shown ticks, gaps)`.
fn count(pieces: &[Piece]) -> (u64, u64) {
    pieces.iter().fold((0, 0), |(ticks, gaps), p| match p {
        Piece::Ticks(r) => (ticks + (r.end.0 - r.start.0), gaps),
        Piece::Gap(_) => (ticks, gaps + 1),
    })
}

/// The pieces from tick `start` on that fit into `width` columns at one column per tick.
fn window(pieces: &[Piece], start: u64, width: usize) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut left = width as u64;
    for piece in pieces {
        match piece {
            Piece::Ticks(r) => {
                if r.end.0 <= start {
                    continue;
                }
                let from = r.start.0.max(start);
                let take = (r.end.0 - from).min(left);
                if take == 0 {
                    break;
                }
                out.push(Piece::Ticks(Tick(from)..Tick(from + take)));
                left -= take;
            }
            Piece::Gap(r) => {
                if r.end.0 <= start {
                    continue;
                }
                if left < GAP_WIDTH as u64 {
                    break;
                }
                out.push(Piece::Gap(r.clone()));
                left -= GAP_WIDTH as u64;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// With a window instead of narrower columns.
    fn fitted(full: Range<Tick>, events: &[Tick], focus: Tick, width: usize) -> Axis {
        let width = width.max(GAP_WIDTH + 1);
        Axis::overview(full, events, focus, width, width)
    }

    fn ticks(ts: &[u64]) -> Vec<Tick> {
        ts.iter().copied().map(Tick).collect()
    }

    #[test]
    fn everything_fits_scaled_up() {
        let axis = fitted(Tick(0)..Tick(10), &ticks(&[3]), Tick(0), 36);
        assert_eq!(axis.pieces, [Piece::Ticks(Tick(0)..Tick(10))]);
        assert_eq!(axis.scale, 3);
        assert_eq!(axis.width(), 30);
        assert!(!axis.is_windowed());
    }

    #[test]
    fn scale_is_capped() {
        let axis = fitted(Tick(0)..Tick(2), &[], Tick(0), 80);
        assert_eq!(axis.scale, MAX_SCALE);
    }

    #[test]
    fn quiet_stretches_fold() {
        // changes at 0, 3, 1000; 2000 ticks into 40 columns
        let axis = fitted(Tick(0)..Tick(2000), &ticks(&[0, 3, 1000]), Tick(0), 40);
        assert_eq!(
            axis.pieces,
            [
                Piece::Ticks(Tick(0)..Tick(5)),
                Piece::Gap(Tick(5)..Tick(1000)),
                Piece::Ticks(Tick(1000)..Tick(1002)),
                Piece::Gap(Tick(1002)..Tick(2000)),
            ]
        );
        assert_eq!(axis.scale, 4); // (40 - 6) / 7 ticks
        assert!(!axis.is_windowed());
    }

    #[test]
    fn busy_recording_is_windowed_at_focus() {
        let events: Vec<Tick> = (0..1000).map(Tick).collect();
        let axis = fitted(Tick(0)..Tick(1000), &events, Tick(500), 20);
        assert_eq!(axis.pieces, [Piece::Ticks(Tick(496)..Tick(516))]);
        assert_eq!(axis.scale, 1);
        assert!(axis.is_windowed());
    }

    #[test]
    fn explicit_ranges_zoom_without_folding() {
        let full = Tick(0)..Tick(1000);
        let axis = Axis::range(full.clone(), Tick(10)..Tick(20), 80, 80);
        assert_eq!(axis.pieces, [Piece::Ticks(Tick(10)..Tick(20))]);
        assert_eq!(axis.scale, 8);
        assert!(axis.is_windowed());

        let axis = Axis::range(full.clone(), Tick(10)..Tick(11), 200, 200);
        assert_eq!(axis.scale, MAX_ZOOM);

        let axis = Axis::range(full.clone(), Tick(990)..Tick(2000), 80, 80);
        assert_eq!(
            axis.pieces,
            [Piece::Ticks(Tick(990)..Tick(1000))],
            "clamped to full"
        );

        for (most, end) in [(80, 80), (300, 300), (1000, 500), (5, 80)] {
            let axis = Axis::range(full.clone(), Tick(0)..Tick(500), 80, most);
            assert_eq!(axis.pieces, [Piece::Ticks(Tick(0)..Tick(end))]);
            assert_eq!(axis.scale, 1);
        }
    }

    #[test]
    fn empty_range() {
        let axis = fitted(Tick(0)..Tick(0), &[], Tick(0), 20);
        assert_eq!(axis.width(), 0);
        assert!(!axis.is_windowed());
    }

    #[test]
    fn overviews_show_everything() {
        let overview = |len: u64, events: &[u64]| {
            Axis::overview(Tick(0)..Tick(len), &ticks(events), Tick(700), 100, 1000)
        };
        let columns = |axis: &Axis| axis.columns().len();
        // As before, if it fits, with or without folds.
        assert_eq!(overview(50, &[]).scale, 2);
        assert_eq!(overview(5000, &[3]).pieces.len(), 2);
        // One column per tick, although there are folds: they wouldn't save much.
        let events: Vec<u64> = (0..90).map(|i| i * 10).collect();
        let axis = overview(900, &events);
        assert_eq!((columns(&axis), axis.is_windowed()), (900, false));
        assert_eq!(axis.pieces, [Piece::Ticks(Tick(0)..Tick(900))]);
        // Here they do: 5 columns for 25 ticks.
        let events: Vec<u64> = (0..30).map(|i| i * 25).collect();
        let axis = overview(750, &events);
        assert_eq!((columns(&axis), axis.is_windowed()), (150, false));
        // Or it wouldn't fit without.
        let events: Vec<u64> = (0..101).map(|i| i * 10).collect();
        let axis = overview(1010, &events);
        assert_eq!((columns(&axis), axis.is_windowed()), (505, false));
        // With a gap of 3 columns for each of 24 folds, that is more than a quarter: 120 of 384.
        let events: Vec<u64> = (0..24).map(|i| i * 16).collect();
        assert_eq!(columns(&overview(384, &events)), 384);
        // It needn't start at 0.
        let axis = Axis::overview(Tick(9000)..Tick(9384), &[], Tick(0), 3, 1000);
        assert_eq!(axis.shown(), Tick(9000)..Tick(9384));
        // Folds that just fit: 2 ticks and a gap, twenty times.
        let events: Vec<u64> = (0..20).map(|i| i * 50).collect();
        assert_eq!(columns(&overview(1000, &events)), 100);
        // Too much in any case.
        let events: Vec<u64> = (0..5000).collect();
        let axis = overview(5000, &events);
        assert_eq!(axis.shown(), Tick(700 - CONTEXT)..Tick(1700 - CONTEXT));
    }

    proptest! {
        /// The axis fits, ticks increase, every change in the shown range has its own column,
        /// and no change hides inside a gap.
        #[test]
        fn axis_invariants(
            len in 1u64..5000,
            raw_events in prop::collection::vec(0u64..5000, 0..40),
            focus in 0u64..5000,
            width in 1usize..120,
        ) {
            let events: Vec<Tick> = raw_events.into_iter().map(Tick).collect();
            let axis = fitted(Tick(0)..Tick(len), &events, Tick(focus), width);
            prop_assert!(axis.width() <= width.max(GAP_WIDTH + 1));
            prop_assert!(axis.width() > 0);

            let shown = axis.shown();
            let mut last: Option<u64> = None;
            for piece in &axis.pieces {
                let r = match piece { Piece::Ticks(r) | Piece::Gap(r) => r };
                prop_assert!(r.start < r.end);
                if let Some(last) = last {
                    prop_assert_eq!(r.start.0, last, "pieces are contiguous");
                }
                last = Some(r.end.0);
                if let Piece::Gap(r) = piece {
                    prop_assert!(!events.iter().any(|e| r.contains(e)), "change in gap {:?}", r);
                }
            }
            let columns = axis.columns();
            for e in events.iter().filter(|e| shown.contains(e)) {
                let has_column = columns.iter().any(|c| matches!(c, Column::Tick { tick, .. } if tick == e));
                prop_assert!(has_column, "change at {} has no column", e);
            }
        }
    }
}
