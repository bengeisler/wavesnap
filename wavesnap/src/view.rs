//! How a recording is shown: [`View`] and [`Plot`]. Nothing here can make a test fail.

use std::collections::BTreeMap;

use crate::annotation::{Annotation, AnnotationKind, Edge, resolve};
use crate::recording::Recording;
use crate::signal::{Kind, SignalId};

/// How integers are shown. Set with [`View::radix`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Radix {
    /// Decimal.
    #[default]
    Dec,
    /// Hexadecimal.
    Hex,
    /// Binary.
    Bin,
}

/// The y-axis of an int or real plot. Set with [`Plot::scale`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Scale {
    /// Evenly spaced values.
    #[default]
    Linear,
    /// Symmetric log: linear within ±1, logarithmic beyond, so zero and negative values still
    /// work. For values spanning several orders of magnitude.
    SymLog,
}

/// How the plot of an int or real signal connects its values. Set with [`Plot::interpolation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Interpolation {
    /// Each value holds until the next: a staircase. Right for values a program computes once
    /// per cycle.
    #[default]
    Step,
    /// Straight lines between the values. For samples of a continuous signal, e.g. a sensor.
    Linear,
}

/// How a recording is shown to a reviewer: a [`Plot`] with a title and a legend.
///
/// A view belongs to the picture, not to the data. It is never compared, so **a changed view can't
/// make a test fail**. What it leaves out is named below the picture, and a signal that differs
/// is always shown.
///
/// `View::default()` plots all signals.
///
/// ```
/// use wavesnap::render::{TermOptions, terminal};
/// use wavesnap::{Plot, Recorder, Timebase, View};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let (on, count) = (rec.bool("on"), rec.int::<u8>("count"));
/// for t in 0..6 {
///     rec.tick(t);
///     rec.set(on, t >= 3);
///     rec.set(count, t as u8);
/// }
/// let view = View::of(Plot::of(["on"]))
///     .title("The lamp turns on after three ticks")
///     .legend("on", "the lamp at the door");
/// let text = terminal(&rec.finish(), &view, &TermOptions::default().width(40));
/// assert_eq!(text.lines().collect::<Vec<_>>(), [
///     "The lamp turns on after three ticks",
///     "on   1 ┤            ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
///     "     0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
///     "       └┬───┬───┬───┬───┬───┬───",
///     "tick    0   1   2   3   4   5",
///     "not shown: count",
///     "on: the lamp at the door",
/// ]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    pub(crate) title: Option<Box<str>>,
    pub(crate) legend: Vec<(Box<str>, Box<str>)>,
    radix: BTreeMap<Box<str>, Radix>,
    pub(crate) plot: Plot,
}

impl View {
    /// A view of `plot`, without title and legend.
    #[must_use]
    pub fn of(plot: Plot) -> Self {
        Self {
            plot,
            ..Self::default()
        }
    }

    /// What the recording shows, in one line above the picture.
    ///
    /// # Panics
    /// If `text` contains a line break or other control character.
    #[must_use]
    #[track_caller]
    pub fn title(mut self, text: &str) -> Self {
        self.title = Some(one_line("title", text));
        self
    }

    /// Explains `term`, e.g. a signal or one of its values, below the picture. Can be used several
    /// times. wavesnap doesn't check what it says.
    ///
    /// # Panics
    /// If `term` or `text` contains a line break or other control character.
    #[must_use]
    #[track_caller]
    pub fn legend(mut self, term: &str, text: &str) -> Self {
        let entry = (one_line("legend", term), one_line("legend", text));
        self.legend.push(entry);
        self
    }

    /// Shows an int signal in this radix.
    ///
    /// ```
    /// use wavesnap::{Radix, View};
    ///
    /// let view = View::default().radix("plc.status_word", Radix::Hex);
    /// ```
    #[must_use]
    pub fn radix(mut self, signal: &str, radix: Radix) -> Self {
        self.radix.insert(signal.into(), radix);
        self
    }

    /// The options for the signal at `path`.
    pub(crate) fn look(&self, path: &str) -> Look {
        Look {
            radix: self.radix.get(path).copied().unwrap_or_default(),
            scale: self.plot.scale.get(path).copied().unwrap_or_default(),
            interpolation: self
                .plot
                .interpolation
                .get(path)
                .copied()
                .unwrap_or_default(),
        }
    }

    /// Checks that everything the view names is in `recording` and fits. A view that doesn't is a
    /// bug in the test. When drawing, it is tolerated, as an accepted recording may be older than
    /// the view.
    pub(crate) fn check(&self, recording: &Recording) -> Result<(), String> {
        let kind = |path: &str| -> Result<&Kind, String> {
            recording
                .lookup(path)
                .map(|id| &recording.decl(id).kind)
                .ok_or_else(|| format!("there is no signal `{path}`"))
        };
        let number = |what: &str, path: &str| match kind(path)? {
            Kind::Int { .. } | Kind::Real { .. } => Ok(()),
            other => Err(format!(
                "{what} needs an int or real signal, `{path}` is {}",
                other.keyword()
            )),
        };
        let plot = &self.plot;
        for path in plot.signals.iter().flatten() {
            if !recording
                .signals()
                .iter()
                .any(|d| selects(path, d.path.as_str()))
            {
                return Err(format!("there is no signal or group `{path}`"));
            }
        }
        for path in self.radix.keys() {
            if !matches!(kind(path)?, Kind::Int { .. }) {
                return Err(format!(
                    "radix needs an int signal, `{path}` is {}",
                    kind(path)?.keyword()
                ));
            }
        }
        for path in plot.scale.keys() {
            number("scale", path)?;
        }
        for path in plot.interpolation.keys() {
            number("interpolation", path)?;
        }
        for (guide, target) in &plot.guides {
            number("guide", guide)?;
            number("guide", target)?;
        }
        for annotation in &plot.annotations {
            let edges = match &annotation.kind {
                AnnotationKind::Marker(at) => vec![at],
                AnnotationKind::Ruler(from, to) => vec![from, to],
            };
            for edge in edges {
                resolve(recording, edge).map_err(|e| format!("`{}`: {e}", annotation.label))?;
            }
        }
        Ok(())
    }
}

/// The options for one signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Look {
    pub(crate) radix: Radix,
    pub(crate) scale: Scale,
    pub(crate) interpolation: Interpolation,
}

/// Signals as curves over time, for courses and the timing between signals.
///
/// ```
/// use wavesnap::{Edge, Plot, Scale};
///
/// let plot = Plot::of(["tank.level", "pump"])          // a signal, and all signals of a group
///     .scale("tank.level", Scale::SymLog)
///     .guide("tank.limit", "tank.level")
///     .marker("start", Edge::rise("pump.on"))
///     .ruler("run-up", Edge::rise("pump.on"), Edge::becomes("pump.state", "Run"));
/// ```
///
/// Naming a signal that isn't recorded, or an option that doesn't fit it, panics when the plot is
/// used in a test.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plot {
    /// Signals and groups, in order; `None`: all signals.
    signals: Option<Vec<Box<str>>>,
    scale: BTreeMap<Box<str>, Scale>,
    interpolation: BTreeMap<Box<str>, Interpolation>,
    /// Guide → the signal in whose plot it is drawn.
    guides: BTreeMap<Box<str>, Box<str>>,
    pub(crate) annotations: Vec<Annotation>,
}

impl Plot {
    /// All signals, in the order in which they were declared. The same as `Plot::default()`.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// These signals, in this order. The name of a group stands for all its signals.
    #[must_use]
    pub fn of<S: AsRef<str>>(signals: impl IntoIterator<Item = S>) -> Self {
        Self {
            signals: Some(signals.into_iter().map(|s| s.as_ref().into()).collect()),
            ..Self::default()
        }
    }

    /// The y-axis of an int or real signal, e.g. [`Scale::SymLog`] for values spanning several
    /// orders of magnitude.
    #[must_use]
    pub fn scale(mut self, signal: &str, scale: Scale) -> Self {
        self.scale.insert(signal.into(), scale);
        self
    }

    /// How the values of an int or real signal are connected, e.g. [`Interpolation::Linear`] for
    /// samples of a continuous signal.
    #[must_use]
    pub fn interpolation(mut self, signal: &str, interpolation: Interpolation) -> Self {
        self.interpolation.insert(signal.into(), interpolation);
        self
    }

    /// Draws `guide` as a dashed line in the plot of `target` instead of in its own plot, e.g. a
    /// limit or setpoint next to the measured value. Both are ints or reals.
    #[must_use]
    pub fn guide(mut self, guide: &str, target: &str) -> Self {
        self.guides.insert(guide.into(), target.into());
        self
    }

    /// Marks every occurrence of `at`.
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[must_use]
    #[track_caller]
    pub fn marker(mut self, label: &str, at: Edge) -> Self {
        self.annotations.push(Annotation {
            label: one_line("label", label),
            kind: AnnotationKind::Marker(at),
        });
        self
    }

    /// Measures from each occurrence of `from` to the next occurrence of `to`, unless `from` occurs
    /// again first. Shown as a labelled distance, in time if the period of a tick is known. The
    /// length is taken from the recording, so it is as reliable as the curves.
    ///
    /// # Panics
    /// If `label` contains a line break or other control character.
    #[must_use]
    #[track_caller]
    pub fn ruler(mut self, label: &str, from: Edge, to: Edge) -> Self {
        self.annotations.push(Annotation {
            label: one_line("label", label),
            kind: AnnotationKind::Ruler(from, to),
        });
        self
    }

    /// The signals of `recording` the plot shows, in its order, each once.
    pub(crate) fn select(&self, recording: &Recording) -> Vec<SignalId> {
        let Some(signals) = &self.signals else {
            return recording.ids().collect();
        };
        let mut selected = Vec::new();
        for name in signals {
            for id in recording.ids() {
                if selects(name, recording.decl(id).path.as_str()) && !selected.contains(&id) {
                    selected.push(id);
                }
            }
        }
        selected
    }

    /// The path of the signal in whose plot the signal at `path` is drawn, if it is a guide.
    pub(crate) fn guide_target(&self, path: &str) -> Option<&str> {
        self.guides.get(path).map(|target| &**target)
    }
}

/// Whether `name` is `path` or one of its groups.
fn selects(name: &str, path: &str) -> bool {
    path.strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

#[track_caller]
fn one_line(what: &str, text: &str) -> Box<str> {
    assert!(
        !text.contains(char::is_control),
        "wavesnap: {what} {text:?} contains control characters"
    );
    text.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Recorder, Timebase};

    fn recording() -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("pump.on");
        rec.int::<u8>("pump.level");
        rec.bool("pumps");
        rec.enumeration("state", ["Idle"]);
        rec.finish()
    }

    fn selected(plot: &Plot) -> Vec<String> {
        let w = recording();
        let ids = plot.select(&w);
        ids.iter().map(|id| w.decl(*id).path.to_string()).collect()
    }

    #[test]
    fn plots_select_signals_and_groups_in_their_order() {
        assert_eq!(
            selected(&Plot::all()),
            ["pump.on", "pump.level", "pumps", "state"]
        );
        assert_eq!(
            selected(&Plot::of(["state", "pump"])),
            ["state", "pump.on", "pump.level"]
        );
        assert_eq!(
            selected(&Plot::of(["pump.level", "pump"])),
            ["pump.level", "pump.on"]
        );
        assert_eq!(selected(&Plot::of([] as [&str; 0])), [] as [&str; 0]);
    }

    #[test]
    fn views_must_fit_the_recording() {
        let error = |view: View| view.check(&recording()).unwrap_err();
        let plot = Plot::all;
        assert_eq!(
            error(View::of(Plot::of(["pum"]))),
            "there is no signal or group `pum`"
        );
        assert_eq!(
            error(View::default().radix("pump.on", Radix::Hex)),
            "radix needs an int signal, `pump.on` is bool"
        );
        assert_eq!(
            error(View::of(plot().scale("state", Scale::SymLog))),
            "scale needs an int or real signal, `state` is enum"
        );
        assert_eq!(
            error(View::of(
                plot().interpolation("nope", Interpolation::Linear)
            )),
            "there is no signal `nope`"
        );
        assert_eq!(
            error(View::of(plot().guide("pump.level", "pump.on"))),
            "guide needs an int or real signal, `pump.on` is bool"
        );
        assert_eq!(
            error(View::of(plot().marker("m", Edge::rise("state")))),
            "`m`: rise and fall need a bool signal, `state` is enum"
        );
        assert_eq!(
            error(View::of(plot().ruler(
                "r",
                Edge::rise("pump.on"),
                Edge::becomes("pump.level", "high")
            ))),
            "`r`: `high` is not a value of `pump.level`, which is int"
        );
        let fits = plot()
            .guide("pump.level", "pump.level")
            .marker("m", Edge::becomes("state", "never seen"));
        assert_eq!(View::of(fits).check(&recording()), Ok(()));
    }

    #[test]
    #[should_panic(expected = "wavesnap: title \"two\\nlines\" contains control characters")]
    fn titles_are_one_line() {
        let _ = View::default().title("two\nlines");
    }
}
