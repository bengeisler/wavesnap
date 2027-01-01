//! Rulers of a sequence diagram: how long it takes from one message to another, as brackets to the right of the
//! arrows. The rows of a diagram aren't to scale, so a bracket only says from where to where, and the time is a text.

use super::plot::TimeLabels;
use super::table::Mark;

/// A ruler in one recording, from row to row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Measured {
    pub(super) label: Box<str>,
    /// The rows of a [`Grid`](super::table::Grid) where it starts and ends.
    pub(super) rows: [usize; 2],
    pub(super) ticks: u64,
    /// Whether it ends. If not, the recording ended first.
    pub(super) is_whole: bool,
}

impl Measured {
    fn length(&self, labels: &TimeLabels) -> String {
        let length = labels.length(self.ticks);
        if self.is_whole {
            length
        } else {
            format!("at least {length}")
        }
    }
}

/// A bracket of the picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) label: Box<str>,
    pub(super) rows: [usize; 2],
    pub(super) is_whole: bool,
    /// Whether it starts in both recordings.
    pub(super) mark: Mark,
    /// The accepted length, if it is another one.
    pub(super) old: Option<String>,
    /// Whether they differ by more than the tolerance of the time.
    pub(super) fails: bool,
    pub(super) length: String,
    /// Brackets on the same level don't overlap. The first level is next to the arrows.
    pub(super) level: usize,
}

impl Span {
    /// How many characters its text has, with `between` two lengths.
    pub(super) fn width(&self, between: usize) -> usize {
        let chars = |text: &str| text.chars().count();
        let old = self.old.as_ref().map_or(0, |old| chars(old) + between);
        chars(&self.label) + 2 + old + chars(&self.length)
    }
}

/// The brackets for a recording, or for an accepted one and a new one. `tolerance`: of the time, and whether lengths within it
/// are the same.
pub(super) fn spans(
    old: Option<&[Measured]>,
    new: &[Measured],
    (tolerance, is_same_within): (u64, bool),
    labels: &TimeLabels,
) -> Vec<Span> {
    let span = |m: &Measured, mark| Span {
        label: m.label.clone(),
        rows: m.rows,
        is_whole: m.is_whole,
        mark,
        old: None,
        fails: false,
        length: m.length(labels),
        level: 0,
    };
    let mut spans: Vec<Span> = Vec::new();
    // One that ends elsewhere, or no longer, has the new end. The accepted one is a row that is gone.
    let is_same = |a: &Measured, b: &Measured| a.label == b.label && a.rows[0] == b.rows[0];
    for m in new {
        let accepted = old
            .unwrap_or_default()
            .iter()
            .find(|other| is_same(other, m));
        spans.push(match accepted {
            Some(accepted)
                if is_same_within
                    && accepted.is_whole == m.is_whole
                    && accepted.ticks.abs_diff(m.ticks) <= tolerance =>
            {
                span(m, Mark::Same)
            }
            Some(accepted) => Span {
                fails: accepted.is_whole != m.is_whole
                    || accepted.ticks.abs_diff(m.ticks) > tolerance,
                // The unit is written once.
                old: (accepted.length(labels) != m.length(labels)).then(|| {
                    if accepted.is_whole {
                        labels.amount(accepted.ticks)
                    } else {
                        accepted.length(labels)
                    }
                }),
                ..span(m, Mark::Same)
            },
            None if old.is_some() => span(m, Mark::New),
            None => span(m, Mark::Same),
        });
    }
    let gone = (old.unwrap_or_default().iter()).filter(|m| !new.iter().any(|n| is_same(m, n)));
    spans.extend(gone.map(|m| span(m, Mark::Gone)));
    // Short ones are next to the arrows, so that no line goes through a bracket if they are in longer ones.
    spans.sort_by_key(|span| (span.rows[1] - span.rows[0], span.rows[0]));
    for i in 0..spans.len() {
        let [from, to] = spans[i].rows;
        let is_free = |level: &usize| {
            let on_level = spans[..i].iter().filter(|other| other.level == *level);
            on_level
                .map(|other| other.rows)
                .all(|[start, end]| end <= from || to <= start)
        };
        let level = (0..i).find(is_free).unwrap_or(i);
        spans[i].level = level;
    }
    spans
}

/// Where each level starts, and the end of the last one. `around`: what a bracket needs in addition to its text.
pub(super) fn levels(spans: &[Span], between: usize, around: usize) -> Vec<usize> {
    let count = spans.iter().map(|span| span.level + 1).max().unwrap_or(0);
    let mut starts = vec![0];
    for level in 0..count {
        let on_level = spans.iter().filter(|span| span.level == level);
        let widest = on_level.map(|span| span.width(between)).max().unwrap_or(0);
        starts.push(starts[level] + widest + around);
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Timebase;
    use crate::time::Tick;

    fn measured(label: &str, rows: [usize; 2], ticks: u64) -> Measured {
        Measured {
            label: label.into(),
            rows,
            ticks,
            is_whole: true,
        }
    }

    #[test]
    fn matched_by_their_rows() {
        let labels = TimeLabels::new(
            Timebase::cycles(std::time::Duration::from_millis(1)),
            Tick(99),
        );
        let old = [
            measured("a", [0, 2], 5),
            measured("b", [2, 3], 7),
            measured("c", [4, 5], 1),
        ];
        let open = Measured {
            is_whole: false,
            ..measured("b", [2, 9], 20)
        };
        let new = [measured("a", [0, 2], 9), open, measured("c", [5, 6], 1)];
        let spans = spans(Some(&old), &new, (0, false), &labels);
        let text = |s: &Span| (s.label.to_string(), s.mark, s.old.clone(), s.length.clone());
        let ms = |n: u64| format!("{n} ms");
        let mut found: Vec<_> = spans.iter().map(text).collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            found,
            [
                ("a".to_owned(), Mark::Same, Some("5".to_owned()), ms(9)),
                (
                    "b".to_owned(),
                    Mark::Same,
                    Some("7".to_owned()),
                    "at least 20 ms".to_owned()
                ),
                ("c".to_owned(), Mark::Gone, None, ms(1)),
                ("c".to_owned(), Mark::New, None, ms(1)),
            ]
        );
    }

    #[test]
    fn longer_ones_are_further_away() {
        let labels = TimeLabels::new(Timebase::ticks(), Tick(99));
        let all = [
            measured("whole", [0, 9], 9),
            measured("first", [0, 4], 4),
            measured("second", [4, 9], 5),
        ];
        let spans = spans(None, &all, (0, false), &labels);
        let level = |name: &str| spans.iter().find(|s| *s.label == *name).unwrap().level;
        assert_eq!((level("first"), level("second"), level("whole")), (0, 0, 1));
        // `second  5 ticks`, and `whole  9 ticks`.
        assert_eq!(levels(&spans, 1, 3), [0, 18, 35]);
        assert_eq!(levels(&[], 1, 3), [0]);
        assert!(spans.iter().all(|span| span.mark == Mark::Same));

        // Also if the longer one is at the top.
        let all = [measured("long", [0, 5], 5), measured("short", [3, 4], 1)];
        let spans = super::spans(None, &all, (0, false), &labels);
        let names: Vec<(&str, usize)> = spans.iter().map(|s| (&*s.label, s.level)).collect();
        assert_eq!(names, [("short", 0), ("long", 1)]);

        // `long  7 → 5 ticks`
        let old = [measured("long", [0, 5], 7)];
        let spans = super::spans(Some(&old), &all[..1], (0, false), &labels);
        assert_eq!(spans[0].width(3), 17);
    }
}
