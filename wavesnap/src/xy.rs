//! [`XyPlot`]: a representation of one signal over another.

use std::f64::consts::TAU;

use crate::amount::Amount;
use crate::annotation::{Annotation, AnnotationKind, Edge};
use crate::representation::{Form, Line, Output, Representation, Row, Section};
use crate::view::{one_line, valid_range};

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
/// All signals have to be numbers. If both axes have the same unit, or none at all, they also have the same scale, so that a circle
/// is round.
///
/// # Several paths, and points
///
/// A plot can have several [paths](Self::path), single [points](Self::points) and [references](Self::reference). This one shows
/// where the three poles of a closed loop go as its gain `K` rises:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__root_locus.svg"))]
///
/// ```
/// use wavesnap::{Edge, Recorder, Symbol, Timebase, View, XyPlot, assert_snapshot};
///
/// // s(s + 4)(s + 20) + K(s + 12) = 0. One of its roots is real, and it is between -20 and -12.
/// fn poles(gain: f64) -> [(f64, f64); 3] {
///     let (mut low, mut high) = (-20.0, -12.0);
///     for _ in 0..50 {
///         let s: f64 = (low + high) / 2.0;
///         let is_low = s * (s + 4.0) * (s + 20.0) + gain * (s + 12.0) < 0.0;
///         *(if is_low { &mut low } else { &mut high }) = s;
///     }
///     // What is left is s² + bs + c = 0.
///     let b = 24.0 + low;
///     let c = 80.0 + gain + low * b;
///     let root = b * b / 4.0 - c;
///     let (re, im) = (root.max(0.0).sqrt(), (-root).max(0.0).sqrt());
///     [(-b / 2.0 + re, im), (-b / 2.0 - re, -im), (low, 0.0)]
/// }
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// rec.over("K");
/// let gain = rec.real("K", 2);
/// let names = [("p0.re", "p0.im"), ("p1.re", "p1.im"), ("p2.re", "p2.im")];
/// let paths = names.map(|(re, im)| (rec.real(re, 2), rec.real(im, 2)));
/// let zero = (rec.real("zero.re", 2), rec.real("zero.im", 2));
/// for t in 0..=300_u32 {
///     rec.tick(t.into());
///     let now = (f64::from(t) / 300.0).powi(3) * 200.0;
///     rec.set(gain, now);
///     for (signals, pole) in paths.into_iter().zip(poles(now)) {
///         rec.set(signals.0, pole.0);
///         rec.set(signals.1, pole.1);
///     }
///     rec.set(zero.0, -12.0);
///     rec.set(zero.1, 0.0);
/// }
///
/// let plot = XyPlot::of("p0.re", "p0.im")
///     .path("p1.re", "p1.im")
///     .path("p2.re", "p2.im")
///     .points("zero.re", "zero.im", Symbol::Circle)
///     .marker("K = 20", Edge::above("K", 20.0));
/// assert_snapshot("root_locus", &rec.finish(), &View::of(plot));
/// ```
///
/// If the names of all signals end the same way, the axes have these names, and what is before it stands next to each path.
///
/// Signals are compared by their names. So each pole has to keep its own name: if two of them swap, the test fails.
///
/// # Differences
///
/// The picture doesn't change what is compared: each signal at the same time, or if you record [over](crate::Recorder::over)
/// another signal, at the same value of that one. So the test also fails if the path is the same, but something happens later.
///
/// The path can't show this. Then the curves of both signals over time are below it.
///
/// If only the path matters to you and not how fast it is, record over the distance along the path.
#[derive(Debug, Clone, PartialEq)]
pub struct XyPlot {
    /// At least one, and the first one isn't a reference.
    lines: Vec<Line>,
    annotations: Vec<Annotation>,
    /// Of both axes.
    ranges: [Option<[Amount; 2]>; 2],
    window: Option<[[Amount; 2]; 2]>,
    is_polar: bool,
}

/// What stands in the place of a point, see [`XyPlot::points`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Symbol {
    /// `×`, such as for a pole.
    Cross,
    /// `○`, such as for a zero.
    Circle,
    /// `•`, such as for measurements.
    Dot,
}

impl XyPlot {
    /// Draws the signal `y` over the signal `x`.
    #[must_use]
    pub fn of(x: &str, y: &str) -> Self {
        Self::first(x, y, Form::Path)
    }

    /// Draws a symbol in each place where both signals are, without a line between them. Add further ones with
    /// [`points`](Self::points).
    ///
    /// In a difference, a thin line goes from where a point was to where it is now. Here the cycle of a controller is twice as long:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__poles.svg"))]
    ///
    /// ```
    /// use wavesnap::{Symbol, View, XyPlot};
    ///
    /// let plot = XyPlot::points_of("p0.re", "p0.im", Symbol::Cross)
    ///     .points("p1.re", "p1.im", Symbol::Cross)
    ///     .points("z0.re", "z0.im", Symbol::Circle)
    ///     .reference("unit.re", "unit.im");
    /// let view = View::of(plot);
    /// ```
    #[must_use]
    pub fn points_of(x: &str, y: &str, symbol: Symbol) -> Self {
        Self::first(x, y, Form::Points(symbol))
    }

    /// Draws how far something is from a center, in the direction of an angle: the runout of a shaft, what a laser scanner sees, or
    /// the torque of a motor while it turns once.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__polar.svg"))]
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase, View, XyPlot, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.over("angle");
    /// let (angle, runout) = (rec.real("angle", 0), rec.real("runout", 2));
    /// rec.unit(angle, "deg");
    /// rec.unit(runout, "um");
    /// rec.tolerance(runout, 0.5);
    /// for t in 0..=180_u32 {
    ///     let now = f64::from(2 * t);
    ///     rec.tick(t.into());
    ///     rec.set(angle, now);
    ///     // The shaft isn't exactly in the middle.
    ///     rec.set(runout, 6.0 + 1.5 * (now - 35.0).to_radians().cos());
    /// }
    ///
    /// assert_snapshot("polar", &rec.finish(), &View::of(XyPlot::polar("angle", "runout")));
    /// ```
    ///
    /// The angle needs the [unit](crate::Recorder::unit) `deg`, `°` or `rad`. It is 0 on the right and goes counter-clockwise. 0 is in
    /// the center, unless there are negative numbers, or you set the [`range_y`](Self::range_y).
    ///
    /// In a difference, the background shows in which directions the test fails. Here the chuck presses the shaft out of shape:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__polar.svg"))]
    ///
    /// The other methods work here as well: [`path`](Self::path) adds another line, with its angle and its distance. Only a
    /// [`window`](Self::window) and a [`range_x`](Self::range_x) aren't possible, as the plot always goes all around.
    #[must_use]
    pub fn polar(angle: &str, radius: &str) -> Self {
        Self {
            is_polar: true,
            ..Self::first(angle, radius, Form::Path)
        }
    }

    fn first(x: &str, y: &str, form: Form) -> Self {
        Self {
            lines: vec![Line::new(x, y, form)],
            annotations: Vec::new(),
            ranges: [None; 2],
            window: None,
            is_polar: false,
        }
    }

    fn with(mut self, x: &str, y: &str, form: Form) -> Self {
        self.lines.push(Line::new(x, y, form));
        self
    }

    /// Draws another path in the same plot, `y` over `x`.
    #[must_use]
    pub fn path(self, x: &str, y: &str) -> Self {
        self.with(x, y, Form::Path)
    }

    /// Draws a symbol in each place where both signals are, such as the poles and zeros of a controller.
    #[must_use]
    pub fn points(self, x: &str, y: &str, symbol: Symbol) -> Self {
        self.with(x, y, Form::Points(symbol))
    }

    /// Draws a thin line to compare the paths with, such as the highest torque at a speed, or a circle that the path must not leave.
    /// It is `y` over `x`, and `x` can be the same signal as that of a path.
    ///
    /// Like everything in a picture, it is recorded. So if it has the `x` of a path, you only see it where the path was.
    #[must_use]
    pub fn reference(self, x: &str, y: &str) -> Self {
        self.with(x, y, Form::Reference)
    }

    /// Shows only this part of the plot: from where to where the x-axis goes, and the same for the y-axis.
    ///
    /// A Nyquist plot needs it if the controller has an integral part. Its path then comes from far away, but what matters is how
    /// it passes the critical point at -1:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__nyquist.svg"))]
    ///
    /// ```
    /// use std::f64::consts::TAU;
    /// use wavesnap::{Recorder, Symbol, Timebase, View, XyPlot, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.over("w");
    /// let w = rec.real("w", 2);
    /// rec.unit(w, "rad/s");
    /// let [path, unit, critical] = ["L", "unit", "critical"]
    ///     .map(|name| (rec.real(&format!("{name}.re"), 3), rec.real(&format!("{name}.im"), 3)));
    /// for t in 0..=125_u32 {
    ///     // From 1 to 316 rad/s.
    ///     let now = 10_f64.powf(f64::from(t) / 50.0);
    ///     // A PI controller, a motor, a filter, and 20 ms until the output reacts.
    ///     let gain = 7.5 * (1.0 + (0.25 * now).powi(2)).sqrt()
    ///         / (0.25 * now * (1.0 + (0.2 * now).powi(2)).sqrt() * (1.0 + (0.01 * now).powi(2)).sqrt());
    ///     let angle = (0.25 * now).atan() - TAU / 4.0 - (0.2 * now).atan() - (0.01 * now).atan() - 0.02 * now;
    ///     rec.tick(t.into());
    ///     rec.set(w, now);
    ///     rec.set(path.0, gain * angle.cos());
    ///     rec.set(path.1, gain * angle.sin());
    ///     let around = TAU * f64::from(t) / 125.0;
    ///     rec.set(unit.0, around.cos());
    ///     rec.set(unit.1, around.sin());
    ///     rec.set(critical.0, -1.0);
    ///     rec.set(critical.1, 0.0);
    /// }
    ///
    /// let plot = XyPlot::of("L.re", "L.im")
    ///     .reference("unit.re", "unit.im")
    ///     .points("critical.re", "critical.im", Symbol::Cross)
    ///     .window([-2.5, 1.0], [-2.5, 1.0]);
    /// assert_snapshot("nyquist", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// A line below the plot says how far the signals go outside. They are still compared there. If the test fails outside, the
    /// curves over time are below the plot, as you wouldn't see it otherwise.
    ///
    /// If you only want more room around the path, use [`range_x`](Self::range_x) and [`range_y`](Self::range_y). They don't
    /// cut anything off.
    ///
    /// # Panics
    /// If the first number of an axis isn't smaller than the second one.
    #[must_use]
    #[track_caller]
    pub fn window(mut self, x: [impl Into<Amount>; 2], y: [impl Into<Amount>; 2]) -> Self {
        self.window = Some([valid_range(x), valid_range(y)]);
        self
    }

    /// Sets from where to where the x-axis goes, as [`Plot::range`](crate::Plot::range) does for the y-axis of a plot. With the same
    /// ranges, you can compare two pictures with each other.
    ///
    /// Nothing is cut off: if a value is beyond the range, the axis goes further. To cut it off, use [`window`](Self::window).
    ///
    /// # Panics
    /// If `low` isn't smaller than `high`.
    #[must_use]
    #[track_caller]
    pub fn range_x(mut self, low: impl Into<Amount>, high: impl Into<Amount>) -> Self {
        self.ranges[0] = Some(valid_range([low.into(), high.into()]));
        self
    }

    /// Sets from where to where the y-axis goes, see [`range_x`](Self::range_x).
    ///
    /// # Panics
    /// If `low` isn't smaller than `high`.
    #[must_use]
    #[track_caller]
    pub fn range_y(mut self, low: impl Into<Amount>, high: impl Into<Amount>) -> Self {
        self.ranges[1] = Some(valid_range([low.into(), high.into()]));
        self
    }

    /// Marks the place on the path each time that `at` happens, and says what it means. If there are several paths, it marks the place
    /// on each of them.
    ///
    /// The signal doesn't have to be one of both axes. Otherwise, it works as in a [plot](crate::Plot::marker).
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn marker(mut self, label: &str, at: Edge) -> Self {
        let label = one_line("label", label);
        self.annotations
            .push(Annotation::new(label, AnnotationKind::Marker(at)));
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
        let label = one_line("label", label);
        self.annotations
            .push(Annotation::new(label, AnnotationKind::Ruler(from, to)));
        self
    }

    /// A [`ruler`](Self::ruler) that counts in the time that `signal` says, as in a [plot](crate::Plot::ruler_in).
    ///
    /// # Panics
    /// If `label` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn ruler_in(mut self, signal: &str, label: &str, from: Edge, to: Edge) -> Self {
        let label = one_line("label", label);
        let ruler = Annotation::new(label, AnnotationKind::Ruler(from, to));
        self.annotations.push(ruler.in_unit(signal));
        self
    }
}

/// How much a whole turn is in a unit of angles.
pub(crate) fn turn_of(unit: Option<&str>) -> Option<f64> {
    match unit? {
        "deg" | "°" => Some(360.0),
        "rad" => Some(TAU),
        _ => None,
    }
}

impl Representation for XyPlot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, _: &Section, row: &mut Row) {
        let (first, others) = self.lines.split_first().expect("at least one");
        let mut path = match first.form {
            _ if self.is_polar => row.polar(&first.x, &first.y),
            Form::Points(symbol) => row.xy_points(&first.x, &first.y, symbol),
            _ => row.xy(&first.x, &first.y),
        };
        for Line { x, y, form } in others {
            path = match form {
                Form::Path => path.path(x, y),
                Form::Points(symbol) => path.points(x, y, *symbol),
                Form::Reference => path.reference(x, y),
            };
        }
        if let Some([x, y]) = self.window {
            path = path.window(x, y);
        }
        if let Some([low, high]) = self.ranges[0] {
            path = path.range_x(low, high);
        }
        if let Some([low, high]) = self.ranges[1] {
            path.range_y(low, high);
        }
        row.annotations(&self.annotations);
    }
}
