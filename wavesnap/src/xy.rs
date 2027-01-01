//! [`XyPlot`]: a representation of one signal over another.

use crate::annotation::{Annotation, AnnotationKind, Edge};
use crate::recording::Recording;
use crate::representation::{Cut, Output, Representation, Row, Section};
use crate::view::one_line;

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
    annotations: Vec<Annotation>,
}

impl XyPlot {
    /// Draws the signal `y` over the signal `x`.
    #[must_use]
    pub fn of(x: &str, y: &str) -> Self {
        Self {
            x: x.into(),
            y: y.into(),
            references: Vec::new(),
            annotations: Vec::new(),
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

    /// Marks the place on the path each time that `at` happens, and says what it means.
    ///
    /// The signal doesn't have to be one of both axes. Otherwise, it works as in a [plot](crate::Plot::marker).
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn marker(mut self, label: &str, at: Edge) -> Self {
        self.annotations.push(Annotation {
            label: one_line("label", label),
            kind: AnnotationKind::Marker(at),
        });
        self
    }

    /// Marks the stretch of the path from `from` to the next `to`, with the time that it takes:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__xy_ruler.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Edge, Recorder, Timebase, View, XyPlot, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    /// let (x, y, valve) = (rec.real("x", 1), rec.real("y", 1), rec.bool("valve"));
    /// rec.unit(x, "mm");
    /// rec.unit(y, "mm");
    /// for t in 0..=120_u32 {
    ///     let way = f64::from(t);
    ///     rec.tick(t.into());
    ///     rec.set(x, way.min(80.0));
    ///     rec.set(y, (way - 80.0).max(0.0));
    ///     rec.set(valve, (20..110).contains(&t));
    /// }
    ///
    /// let plot = XyPlot::of("x", "y")
    ///     .ruler("sealing", Edge::rise("valve"), Edge::fall("valve"))
    ///     .marker("the valve opens", Edge::rise("valve"));
    /// assert_snapshot("xy_ruler", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// In a difference, the part that only the accepted recording has is red, and what only the new one has is green. What has no
    /// room on the path is in a line below.
    ///
    /// Otherwise, it works as in a [plot](crate::Plot::ruler).
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn ruler(mut self, label: &str, from: Edge, to: Edge) -> Self {
        self.annotations.push(Annotation {
            label: one_line("label", label),
            kind: AnnotationKind::Ruler(from, to),
        });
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
        row.annotations(&self.annotations);
    }
}
