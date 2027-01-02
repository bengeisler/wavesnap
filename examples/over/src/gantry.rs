//! A gantry with two axes that applies a sealing bead along the edge of a housing.

/// In mm, each corner once, and the first one again at the end.
const CORNERS: [(f64, f64); 5] = [
    (0.0, 0.0),
    (120.0, 0.0),
    (120.0, 70.0),
    (0.0, 70.0),
    (0.0, 0.0),
];

/// Two axes that move together along a path.
#[derive(Debug, Clone)]
pub struct Gantry {
    /// So many mm before a corner, it may leave the path to get around it without a stop.
    blending: f64,
    /// In mm per ms.
    speed: f64,
    /// How far it is along the path, in mm.
    pub distance: f64,
    /// In mm.
    pub x: f64,
    pub y: f64,
}

impl Gantry {
    /// In mm per ms, and in mm per ms².
    const MAX_SPEED: f64 = 0.2;
    const ACCELERATION: f64 = 0.002;

    #[must_use]
    pub fn new(blending: f64) -> Self {
        Self {
            blending,
            speed: 0.0,
            distance: 0.0,
            x: CORNERS[0].0,
            y: CORNERS[0].1,
        }
    }

    /// The distances of all corners along the path.
    fn corners() -> [f64; 5] {
        let mut distances = [0.0; 5];
        for i in 1..CORNERS.len() {
            let ((ax, ay), (bx, by)) = (CORNERS[i - 1], CORNERS[i]);
            distances[i] = distances[i - 1] + (bx - ax).hypot(by - ay);
        }
        distances
    }

    #[must_use]
    pub fn is_done(&self) -> bool {
        self.distance >= Self::corners()[4]
    }

    /// Goes on by 1 ms.
    pub fn cycle(&mut self) {
        let corners = Self::corners();
        // The wider the curve, the faster it can go around a corner.
        let in_corner = (Self::ACCELERATION * self.blending).sqrt();
        let allowed = corners.iter().enumerate().skip(1).map(|(i, corner)| {
            let end = if i == 4 { 0.0 } else { in_corner };
            let free = corner - self.distance;
            if free < 0.0 {
                return Self::MAX_SPEED;
            }
            (end * end + 2.0 * Self::ACCELERATION * free).sqrt()
        });
        let allowed = allowed.fold(Self::MAX_SPEED, f64::min);
        // Never quite 0, so that it arrives.
        self.speed = (self.speed + Self::ACCELERATION).min(allowed).max(0.005);
        self.distance = (self.distance + self.speed).min(corners[4]);
        (self.x, self.y) = self.place(self.distance);
    }

    /// Where it is so far along the path.
    fn place(&self, distance: f64) -> (f64, f64) {
        let corners = Self::corners();
        let on_line = |distance: f64| {
            let i = corners.partition_point(|at| *at <= distance).clamp(1, 4);
            let part = (distance - corners[i - 1]) / (corners[i] - corners[i - 1]);
            let ((ax, ay), (bx, by)) = (CORNERS[i - 1], CORNERS[i]);
            (ax + part * (bx - ax), ay + part * (by - ay))
        };
        let near = (1..4).find(|i| (distance - corners[*i]).abs() < self.blending);
        let Some(i) = near else {
            return on_line(distance);
        };
        // A curve from one side to the other.
        let (from, to) = (
            on_line(corners[i] - self.blending),
            on_line(corners[i] + self.blending),
        );
        let part = (distance - corners[i] + self.blending) / (2.0 * self.blending);
        let between = |a: f64, corner: f64, b: f64| {
            (1.0 - part).powi(2) * a + 2.0 * part * (1.0 - part) * corner + part.powi(2) * b
        };
        (
            between(from.0, CORNERS[i].0, to.0),
            between(from.1, CORNERS[i].1, to.1),
        )
    }
}
