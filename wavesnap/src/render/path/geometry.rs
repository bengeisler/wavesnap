//! Lines and areas in pixels, without what isn't needed or isn't in the plot.

use super::Point;

/// The lines of a path, without points that aren't needed. Each has at least two points, but they can be the same if nothing
/// moves.
pub(super) fn pieces(points: &[Option<Point>], thin: f64) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    for run in points.chunk_by(|a, b| a.is_some() == b.is_some()) {
        let line: Vec<Point> = run.iter().flatten().copied().collect();
        let line: Vec<Point> = simplified(&line, thin)
            .into_iter()
            .map(|i| line[i])
            .collect();
        match line[..] {
            [] => {}
            [only] => out.push(vec![only, only]),
            _ => out.push(line),
        }
    }
    out
}

/// The positions of the points that a line needs so that it looks the same.
pub(super) fn simplified(points: &[Point], thin: f64) -> Vec<usize> {
    /// So that it doesn't take longer for a long straight line.
    const MOST: usize = 64;
    let Some(end) = points.len().checked_sub(1) else {
        return Vec::new();
    };
    // Most points of a long recording are in the same place as the one before.
    let mut near = vec![0];
    for i in 1..end {
        if distance(points[near[near.len() - 1]], points[i]) >= thin {
            near.push(i);
        }
    }
    if end > 0 {
        near.push(end);
    }
    let mut kept = vec![0];
    let mut last = 0;
    for i in 2..near.len() {
        let is_near =
            |k: usize| to_line(points[near[k]], points[near[last]], points[near[i]]) < thin;
        if i - last > MOST || !(last + 1..i).all(is_near) {
            last = i - 1;
            kept.push(near[last]);
        }
    }
    if end > 0 {
        kept.push(end);
    }
    kept
}

/// The corners of the smallest convex area around these points, always the same way around.
pub(super) fn hull(mut points: Vec<Point>) -> Vec<Point> {
    points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    points.dedup();
    let turns =
        |a: Point, b: Point, c: Point| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0) > 0.0;
    let half = |points: &mut dyn Iterator<Item = Point>| {
        let mut half: Vec<Point> = Vec::new();
        for point in points {
            while let [.., a, b] = half[..]
                && !turns(a, b, point)
            {
                half.pop();
            }
            half.push(point);
        }
        half.pop();
        half
    };
    let mut out = half(&mut points.iter().copied());
    out.extend(half(&mut points.iter().rev().copied()));
    out
}

pub(super) fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// How far a point is from the line between two others.
pub(super) fn to_line(point: Point, a: Point, b: Point) -> f64 {
    let (x, y) = (b.0 - a.0, b.1 - a.1);
    let length = x * x + y * y;
    if length <= 0.0 {
        return distance(point, a);
    }
    let part = ((point.0 - a.0) * x + (point.1 - a.1) * y) / length;
    let part = part.clamp(0.0, 1.0);
    distance(point, (a.0 + part * x, a.1 + part * y))
}

/// Whether it is in a plot of this size.
pub(super) fn is_inside((x, y): Point, [width, height]: [f64; 2]) -> bool {
    /// Rounding errors.
    const NEAR: f64 = 1e-6;
    (-NEAR..=width + NEAR).contains(&x) && (-NEAR..=height + NEAR).contains(&y)
}

/// The parts of a line that are in a plot of this size.
pub(super) fn clipped(line: Vec<Point>, size: [f64; 2]) -> Vec<Vec<Point>> {
    if line.iter().all(|point| is_inside(*point, size)) {
        return vec![line];
    }
    let mut out: Vec<Vec<Point>> = Vec::new();
    for ends in line.windows(2) {
        let Some([a, b]) = clipped_line(ends[0], ends[1], size) else {
            continue;
        };
        match out.last_mut() {
            Some(last) if last.last() == Some(&a) => last.push(b),
            _ => out.push(vec![a, b]),
        }
    }
    out
}

/// The part of the line from `a` to `b` that is in the plot.
fn clipped_line(a: Point, b: Point, [width, height]: [f64; 2]) -> Option<[Point; 2]> {
    let (x, y) = (b.0 - a.0, b.1 - a.1);
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    // For each side: how fast the line leaves the plot there, and how far away it starts.
    for (speed, room) in [(-x, a.0), (x, width - a.0), (-y, a.1), (y, height - a.1)] {
        if speed < 0.0 {
            from = from.max(room / speed);
        } else if speed > 0.0 {
            to = to.min(room / speed);
        } else if room < 0.0 {
            return None;
        }
    }
    let at = |part: f64| {
        // Exactly the same, so that the next line goes on there.
        if part <= 0.0 {
            a
        } else if part >= 1.0 {
            b
        } else {
            (a.0 + part * x, a.1 + part * y)
        }
    };
    (from <= to).then(|| [at(from), at(to)])
}

/// The part of an area that is in the plot.
pub(super) fn clipped_area(mut area: Vec<Point>, [width, height]: [f64; 2]) -> Vec<Point> {
    // For each side: how far a point is inside.
    let sides: [&dyn Fn(Point) -> f64; 4] =
        [&|(x, _)| x, &|(x, _)| width - x, &|(_, y)| y, &|(_, y)| {
            height - y
        }];
    for room in sides {
        if area.iter().all(|point| room(*point) >= 0.0) {
            continue;
        }
        let mut kept = Vec::new();
        for (i, b) in area.iter().enumerate() {
            let a = area[(i + area.len() - 1) % area.len()];
            let (before, now) = (room(a), room(*b));
            if (before >= 0.0) != (now >= 0.0) {
                let part = before / (before - now);
                kept.push((a.0 + part * (b.0 - a.0), a.1 + part * (b.1 - a.1)));
            }
            if now >= 0.0 {
                kept.push(*b);
            }
        }
        area = kept;
    }
    area
}
