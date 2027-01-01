//! A press that bends a part. It goes 50 mm down and up again.

use std::f64::consts::PI;
use std::ops::Range;

/// A press with a part in it.
#[derive(Debug, Clone)]
pub struct Press {
    /// How long it takes to go down, in ms. It takes as long to go up.
    way: u32,
    /// Where it touches the part, in mm.
    contact: f64,
    /// Something that is in the way at these positions, in mm.
    pub obstacle: Option<Range<f64>>,
    time: u32,
    /// In mm, from the top.
    pub position: f64,
    /// In kN.
    pub force: f64,
}

impl Press {
    const DEPTH: f64 = 50.0;

    #[must_use]
    pub fn new(way: u32, contact: f64) -> Self {
        Self {
            way,
            contact,
            obstacle: None,
            time: 0,
            position: 0.0,
            force: 0.0,
        }
    }

    #[must_use]
    pub fn is_done(&self) -> bool {
        self.time >= 2 * self.way
    }

    /// Goes on by 1 ms.
    pub fn cycle(&mut self) {
        self.time += 1;
        let way = f64::from(self.time) / f64::from(self.way);
        self.position = Self::DEPTH * (1.0 - (PI * way).cos()) / 2.0;
        // The part gets harder and harder to bend.
        let bend = |position: f64| 14.0 * (1.0 - (-(position - self.contact).max(0.0) / 4.0).exp());
        self.force = if self.time <= self.way {
            bend(self.position)
        } else {
            // It hardly springs back.
            (bend(Self::DEPTH) - 9.0 * (Self::DEPTH - self.position)).max(0.0)
        };
        if self.time <= self.way
            && (self.obstacle.as_ref()).is_some_and(|range| range.contains(&self.position))
        {
            self.force += 8.0;
        }
    }
}
