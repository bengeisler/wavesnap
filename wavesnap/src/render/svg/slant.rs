//! Arrows of messages that take time to arrive. They go down or along the time as well, so they can cross what is in between.

use std::fmt::Write as _;

use super::markers::Rect;
use super::n;

/// Length and half the width of a head.
const HEAD: f64 = 8.0;
const HALF: f64 = 4.0;
/// Half the size of a cross.
const CROSS: f64 = 5.0;
/// Between an arrow and a text in its way.
const FREE: f64 = 2.0;

/// The classes of the line and of the head of an arrow, or of the cross if it never arrives.
pub(in crate::render) struct Classes<'a> {
    pub(in crate::render) line: &'a str,
    pub(in crate::render) head: &'a str,
}

/// An arrow with gaps where a text is.
pub(in crate::render) fn arrow(
    body: &mut String,
    classes: &Classes,
    from: [f64; 2],
    to: [f64; 2],
    taken: &[Rect],
) {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let length = dx.hypot(dy).max(0.1);
    let (dx, dy) = (dx / length, dy / length);
    let at = |back: f64, aside: f64| {
        let (x, y) = (
            to[0] - back * dx - aside * dy,
            to[1] - back * dy + aside * dx,
        );
        format!("{} {}", n(x), n(y))
    };
    let neck = (length - HEAD + 1.0).max(0.0);
    let end = [from[0] + neck * dx, from[1] + neck * dy];
    let _ = write!(
        body,
        r#"<path class="{}" d="{}"/><path class="{}" d="M{}L{}L{}Z"/>"#,
        classes.line,
        line(from, end, taken),
        classes.head,
        at(0.0, 0.0),
        at(HEAD, HALF),
        at(HEAD, -HALF),
    );
}

/// An arrow that ends with a cross: nothing arrives.
pub(in crate::render) fn lost(
    body: &mut String,
    classes: &Classes,
    from: [f64; 2],
    to: [f64; 2],
    taken: &[Rect],
) {
    let [x, y] = to;
    let (left, right, top, bottom) = (n(x - CROSS), n(x + CROSS), n(y - CROSS), n(y + CROSS));
    let _ = write!(
        body,
        r#"<path class="{}" d="{}"/><path class="{} lost" style="stroke-width:1.6;stroke-dasharray:none" d="M{left} {top}L{right} {bottom}M{left} {bottom}L{right} {top}"/>"#,
        classes.line,
        line(from, to, taken),
        classes.line,
    );
}

/// A straight line with gaps where something else is.
pub(in crate::render) fn line(from: [f64; 2], to: [f64; 2], taken: &[Rect]) -> String {
    let at = |t: f64| {
        let along = |i: usize| n(from[i] + t * (to[i] - from[i]));
        format!("{} {}", along(0), along(1))
    };
    let mut gaps: Vec<[f64; 2]> = (taken.iter())
        .filter_map(|rect| {
            let x = inside(from[0], to[0], [rect.x.0 - FREE, rect.x.1 + FREE])?;
            let y = inside(from[1], to[1], [rect.y.0, rect.y.1])?;
            let both = [x[0].max(y[0]), x[1].min(y[1])];
            (both[0] < both[1]).then_some(both)
        })
        .collect();
    gaps.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut d = String::new();
    let mut next = 0.0;
    for [start, end] in gaps.into_iter().chain([[1.0, 1.0]]) {
        if start > next {
            let _ = write!(d, "M{}L{}", at(next), at(start));
        }
        next = f64::max(next, end);
    }
    d
}

/// Which part of the way from `a` to `b` is between two values.
fn inside(a: f64, b: f64, [low, high]: [f64; 2]) -> Option<[f64; 2]> {
    if (b - a).abs() < 1e-9 {
        return (low < a && a < high).then_some([0.0, 1.0]);
    }
    let [s, t] = [(low - a) / (b - a), (high - a) / (b - a)];
    let [from, to] = [s.min(t).max(0.0), s.max(t).min(1.0)];
    (from < to).then_some([from, to])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_gaps_where_a_text_is() {
        let rect = |x, y| Rect { x, y };
        let drawn = |taken: &[Rect]| line([0.0, 0.0], [100.0, 50.0], taken);
        assert_eq!(drawn(&[]), "M0 0L100 50");
        assert_eq!(
            drawn(&[rect((42.0, 58.0), (0.0, 50.0))]),
            "M0 0L40 20M60 30L100 50"
        );
        // Only its corner is in the way.
        assert_eq!(
            drawn(&[rect((0.0, 90.0), (40.0, 50.0))]),
            "M0 0L80 40M92 46L100 50"
        );
        assert_eq!(drawn(&[rect((0.0, 20.0), (30.0, 50.0))]), "M0 0L100 50");
        // Two that overlap are one.
        let two = [
            rect((22.0, 48.0), (0.0, 50.0)),
            rect((42.0, 58.0), (0.0, 50.0)),
        ];
        assert_eq!(drawn(&two), "M0 0L20 10M60 30L100 50");
        let level = line([0.0, 5.0], [10.0, 5.0], &[rect((4.0, 6.0), (0.0, 9.0))]);
        assert_eq!(level, "M0 5L2 5M8 5L10 5");
    }
}
