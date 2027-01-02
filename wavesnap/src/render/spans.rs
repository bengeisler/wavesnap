//! Rulers of a sequence diagram: how long it takes from one message or event to another, as brackets to the right of the
//! arrows. Markers are there as well. The rows of a diagram aren't to scale, so a bracket only says from where to where, and the time is a text.

use super::plot::TimeLabels;
use super::table::Mark;
use crate::annotation::LengthUnit;

/// Where something is: at a row, or between it and the one next to it, as only messages have rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Row(usize),
    Before(usize),
    After(usize),
}

impl Place {
    pub(super) fn row(self) -> usize {
        let (Self::Row(row) | Self::Before(row) | Self::After(row)) = self;
        row
    }

    /// The same at another row.
    pub(super) fn at(self, row: usize) -> Self {
        match self {
            Self::Row(_) => Self::Row(row),
            Self::Before(_) => Self::Before(row),
            Self::After(_) => Self::After(row),
        }
    }

    /// For comparing them: each row has one in front of it and one after it.
    fn order(self) -> usize {
        match self {
            Self::Before(row) => 2 * row,
            Self::Row(row) => 2 * row + 1,
            Self::After(row) => 2 * row + 2,
        }
    }
}

/// A ruler or a marker in one recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Measured {
    pub(super) label: Box<str>,
    /// Where it starts and ends in a [`Grid`](super::table::Grid). A marker has the same place twice.
    pub(super) ends: [Place; 2],
    pub(super) is_point: bool,
    pub(super) ticks: u64,
    /// What `ticks` are counted in, if it isn't the time.
    pub(super) unit: Option<LengthUnit>,
    /// Whether it ends. If not, the recording ended first.
    pub(super) is_whole: bool,
    /// Whether the test can fail because of it, as one of its signals or messages differs.
    pub(super) can_fail: bool,
}

impl Measured {
    /// The same, but counted in the time.
    fn in_time(&self) -> Self {
        Self {
            unit: None,
            ..self.clone()
        }
    }

    fn length(&self, labels: &TimeLabels) -> String {
        if self.is_point {
            return String::new();
        }
        let [length, _] = labels.length_in(self.ticks, self.unit.as_ref());
        if self.is_whole {
            length
        } else {
            format!("at least {length}")
        }
    }
}

/// A bracket of the picture, or the place of a marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) label: Box<str>,
    pub(super) ends: [Place; 2],
    pub(super) is_point: bool,
    pub(super) is_whole: bool,
    /// Whether it starts in both recordings.
    pub(super) mark: Mark,
    /// The accepted length, if it is another one.
    pub(super) old: Option<String>,
    /// Whether they differ by more than the tolerance of the time.
    pub(super) fails: bool,
    pub(super) length: String,
    /// Whether it starts and ends at a row, and not between two of them.
    pub(super) is_at_row: [bool; 2],
    /// Brackets on the same level don't overlap. The first level is next to the arrows.
    pub(super) level: usize,
}

impl Span {
    /// Whether both can be on the same level. A marker can be where a bracket ends.
    fn is_apart_from(&self, other: &Self) -> bool {
        let [from, to] = self.ends.map(Place::order);
        let [start, end] = other.ends.map(Place::order);
        let are_points = from == to && start == end;
        end < from || to < start || (end == from || to == start) && !are_points
    }

    /// The same if each of them takes whole lines.
    fn is_apart_in_lines(&self, other: &Self) -> bool {
        let rows = |span: &Self| span.ends.map(Place::row);
        let ([from, to], [start, end]) = (rows(self), rows(other));
        if end < from || to < start {
            return true;
        }
        if end != from && to != start {
            return false;
        }
        // Next to the end of a bracket is room for a marker, but not next to its text.
        let has_room = |point: &Self, bracket: &Self| {
            let [from, to] = rows(bracket);
            point.is_point && from < to && rows(point)[0] != usize::midpoint(from, to)
        };
        (from < to && start < end) || has_room(self, other) || has_room(other, self)
    }

    /// How many characters its text has, with `between` two lengths.
    pub(super) fn width(&self, between: usize) -> usize {
        let chars = |text: &str| text.chars().count();
        let old = self.old.as_ref().map_or(0, |old| chars(old) + between);
        if self.is_point {
            // In the terminal, a bracket can end in front of it.
            return chars(&self.label) + 2;
        }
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
        ends: m.ends,
        is_at_row: m.ends.map(|end| matches!(end, Place::Row(_))),
        is_point: m.is_point,
        is_whole: m.is_whole,
        mark,
        old: None,
        fails: false,
        length: m.length(labels),
        level: 0,
    };
    let mut spans: Vec<Span> = Vec::new();
    // One that ends elsewhere, or no longer, has the new end. The accepted one is a row that is gone.
    let is_same = |a: &Measured, b: &Measured| {
        a.label == b.label && a.is_point == b.is_point && a.ends[0] == b.ends[0]
    };
    for m in new {
        let accepted = old
            .unwrap_or_default()
            .iter()
            .find(|other| is_same(other, m));
        spans.push(match accepted {
            Some(accepted)
                if is_same_within
                    && (!m.can_fail
                        || accepted.is_whole == m.is_whole
                            && accepted.ticks.abs_diff(m.ticks) <= tolerance) =>
            {
                span(m, Mark::Same)
            }
            Some(accepted) => {
                let fails = m.can_fail
                    && (accepted.is_whole != m.is_whole
                        || accepted.ticks.abs_diff(m.ticks) > tolerance);
                // One doesn't see that a bracket is longer, so the same unit isn't enough.
                let is_hidden =
                    accepted.ticks != m.ticks && accepted.length(labels) == m.length(labels);
                let (accepted, m) = if is_hidden {
                    (&accepted.in_time(), &m.in_time())
                } else {
                    (accepted, m)
                };
                // The unit is written once.
                let old = (accepted.length(labels) != m.length(labels)).then(|| {
                    if accepted.is_whole {
                        let [_, amount] = labels.length_in(accepted.ticks, accepted.unit.as_ref());
                        amount
                    } else {
                        accepted.length(labels)
                    }
                });
                Span {
                    old,
                    fails,
                    ..span(m, Mark::Same)
                }
            }
            None if old.is_some() => span(m, Mark::New),
            None => span(m, Mark::Same),
        });
    }
    let gone = (old.unwrap_or_default().iter()).filter(|m| !new.iter().any(|n| is_same(m, n)));
    spans.extend(gone.map(|m| span(m, Mark::Gone)));
    with_levels(spans, Span::is_apart_from)
}

/// Short ones are next to the arrows, so that no line goes through a bracket if they are in longer ones.
fn with_levels(mut spans: Vec<Span>, are_apart: impl Fn(&Span, &Span) -> bool) -> Vec<Span> {
    spans.sort_by_key(|span| {
        let [from, to] = span.ends.map(Place::order);
        (to - from, from)
    });
    for i in 0..spans.len() {
        let is_free = |level: &usize| {
            let mut on_level = spans[..i].iter().filter(|other| other.level == *level);
            on_level.all(|other| are_apart(other, &spans[i]))
        };
        let level = (0..i).find(is_free).unwrap_or(i);
        spans[i].level = level;
    }
    spans
}

/// The same brackets for the terminal. It has no line between two rows, so what is there is at the row before it.
pub(super) fn in_lines(spans: &[Span]) -> Vec<Span> {
    let spans = spans.iter().cloned().map(|span| Span {
        ends: span.ends.map(|end| Place::Row(end.row())),
        // What has a dotted line.
        is_at_row: span.ends.map(|end| matches!(end, Place::Row(_))),
        ..span
    });
    with_levels(spans.collect(), Span::is_apart_in_lines)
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

    /// An event between two messages is next to a bracket that ends there, but not next to another one at the same place.
    #[test]
    fn markers_next_to_brackets() {
        let labels = TimeLabels::new(Timebase::ticks(), Tick(99));
        let marker = |label: &str, place: Place| Measured {
            ends: [place; 2],
            is_point: true,
            ..measured(label, [0, 0], 0)
        };
        let ruler = Measured {
            ends: [Place::Row(0), Place::After(3)],
            ..measured("ruler", [0, 0], 7)
        };
        let all = [
            ruler,
            marker("end", Place::After(3)),
            marker("same", Place::After(3)),
            marker("within", Place::Row(2)),
            marker("later", Place::Row(4)),
        ];
        let spans = spans(None, &all, (0, false), &labels);
        let level = |name: &str| spans.iter().find(|s| *s.label == *name).unwrap().level;
        assert_eq!((level("end"), level("same"), level("within")), (0, 1, 0));
        assert_eq!((level("later"), level("ruler")), (0, 1));
    }

    fn measured(label: &str, rows: [usize; 2], ticks: u64) -> Measured {
        Measured {
            label: label.into(),
            ends: rows.map(Place::Row),
            is_point: false,
            ticks,
            unit: None,
            is_whole: true,
            can_fail: true,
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
