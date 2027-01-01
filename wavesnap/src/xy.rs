//! [`XyPlot`]: a representation of one signal over another.

use crate::recording::Recording;
use crate::representation::{Cut, Output, Representation, Row, Section};

/// Draws one signal over another, such as the path of a gantry, or the torque of a motor over its speed.
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__xy.svg"))]
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Recorder, Timebase, View, XyPlot, assert_snapshot};
///
/// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
/// let (x, y) = (rec.real("x", 1), rec.real("y", 1));
/// rec.unit(x, "mm");
/// rec.unit(y, "mm");
/// let corners = [(0.0, 0.0), (120.0, 0.0), (120.0, 50.0), (90.0, 70.0), (0.0, 70.0), (0.0, 0.0)];
/// for (side, ends) in (0_u32..).zip(corners.windows(2)) {
///     for t in 0..=40 {
///         let way = f64::from(t) / 40.0;
///         rec.tick((side * 40 + t).into());
///         rec.set(x, ends[0].0 + way * (ends[1].0 - ends[0].0));
///         rec.set(y, ends[0].1 + way * (ends[1].1 - ends[0].1));
///     }
/// }
///
/// assert_snapshot("xy", &rec.finish(), &View::of(XyPlot::of("x", "y")));
/// ```
///
/// Both signals have to be numbers. If they have the same unit, both axes have the same scale, so that a circle is round.
///
/// # Differences
///
/// The picture doesn't change what is compared: each signal at the same time, or if you record [over](crate::Recorder::over)
/// another signal, at the same value of that one. So the test also fails if the path is the same, but something happens later.
///
/// The path can't show this. Then the curves of both signals over time are below it.
///
/// If only the path matters to you and not how fast it is, record over the distance along the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XyPlot {
    x: Box<str>,
    y: Box<str>,
    references: Vec<Box<str>>,
}

impl XyPlot {
    /// Draws the signal `y` over the signal `x`.
    #[must_use]
    pub fn of(x: &str, y: &str) -> Self {
        Self {
            x: x.into(),
            y: y.into(),
            references: Vec::new(),
        }
    }

    /// Draws another signal over the same `x` to compare `y` with, such as the highest torque at a speed. It is a thin line.
    ///
    /// Like everything in a picture, it is recorded, so you only see it where the machine was.
    #[must_use]
    pub fn reference(mut self, signal: &str) -> Self {
        self.references.push(signal.into());
        self
    }
}

impl Representation for XyPlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn sections(&self, _: &Recording) -> Vec<Cut> {
        Vec::new()
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        let mut path = row.xy(&self.x, &self.y);
        for reference in &self.references {
            path = path.reference(reference);
        }
    }
}
