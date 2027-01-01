//! How a recording is shown: [`View`] and [`Plot`]. Nothing here can make a test fail.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use crate::annotation::{Annotation, AnnotationKind, Edge};
use crate::diff::field_name;
use crate::recording::Recording;
use crate::representation::{
    self, Laid, Output, Representation, Row, Section, kind, number, selects,
};
use crate::review::Replay;
use crate::signal::{Kind, SignalDecl};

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

/// How a recording is shown to a reviewer: a [`Representation`], such as [`Plot`], with a title and a
/// legend.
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
#[derive(Debug, Clone)]
pub struct View {
    pub(crate) title: Option<Box<str>>,
    pub(crate) legend: Vec<(Box<str>, Box<str>)>,
    /// `(name, abbreviation)`, in the order of the legend.
    pub(crate) abbreviations: Vec<(Box<str>, Box<str>)>,
    radix: BTreeMap<Box<str>, Radix>,
    representation: Arc<dyn Representation>,
    /// What the representation of a test made. It is used instead.
    replay: Option<Arc<Replay>>,
}

impl Default for View {
    fn default() -> Self {
        Self::of(Plot::all())
    }
}

impl View {
    /// A view without title and legend.
    #[must_use]
    pub fn of(representation: impl Representation + 'static) -> Self {
        Self {
            title: None,
            legend: Vec::new(),
            abbreviations: Vec::new(),
            radix: BTreeMap::new(),
            representation: Arc::new(representation),
            replay: None,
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

    /// Shows `short` instead of `name` in the picture, and explains it above: of a signal, a participant,
    /// a message, or a field of messages (`position`, or only that of one message: `open.position`). For
    /// long names that come up often.
    ///
    /// The explanation is made by wavesnap, with the full name and the unit. The snapshot file always has
    /// the full names, and so has the list of differences.
    ///
    /// ```
    /// use wavesnap::render::{TermOptions, terminal};
    /// use wavesnap::{Recorder, Table, Timebase, View};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let speed = rec.int::<u16>("conveyor.infeed.actual_speed");
    /// rec.unit(speed, "rpm");
    /// rec.set(speed, 1450);
    /// let view = View::of(Table::of(["conveyor.infeed.actual_speed"]))
    ///     .abbreviate("conveyor.infeed.actual_speed", "n_act");
    /// let text = terminal(&rec.finish(), &view, &TermOptions::default());
    /// assert_eq!(text.lines().collect::<Vec<_>>(), [
    ///     "n_act  conveyor.infeed.actual_speed [rpm]",
    ///     "@ [tick]  for [tick]  n_act",
    ///     "0         1           1450",
    ///     "1         ■",
    /// ]);
    /// ```
    ///
    /// Two names with the same abbreviation, or one that is also the name of something else, panic when
    /// the view is used in a test. So does a name that doesn't exist.
    ///
    /// # Panics
    /// If `short` is empty or contains whitespace or control characters.
    #[must_use]
    #[track_caller]
    pub fn abbreviate(mut self, name: &str, short: &str) -> Self {
        let valid =
            !short.is_empty() && !short.contains(|c: char| c.is_whitespace() || c.is_control());
        assert!(
            valid,
            "wavesnap: invalid abbreviation {short:?}: use characters other than whitespace"
        );
        self.abbreviations.push((name.into(), short.into()));
        self
    }

    /// Shows an int signal or a field of messages in this radix. A field is given like in
    /// [`abbreviate`](Self::abbreviate).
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

    /// The radix of a field: of its path, or else its name.
    pub(crate) fn radix_of_field(&self, decl: &SignalDecl) -> Radix {
        let radix = self.radix.get(decl.path.as_str());
        (radix.or_else(|| self.radix.get(field_name(decl))).copied()).unwrap_or_default()
    }

    /// What was given for fields of messages.
    pub(crate) fn field_radixes<'a>(
        &'a self,
        recording: &'a Recording,
    ) -> impl Iterator<Item = (&'a str, Radix)> {
        (self.radix.iter().map(|(path, radix)| (&**path, *radix)))
            .filter(|(path, _)| recording.lookup(path).is_none())
    }

    /// The radix of the signal at `path`.
    pub(crate) fn radix_of(&self, path: &str) -> Radix {
        self.radix.get(path).copied().unwrap_or_default()
    }

    pub(crate) fn replaying(mut self, replay: Replay) -> Self {
        self.replay = Some(Arc::new(replay));
        self
    }

    fn check_abbreviations(&self, recording: &Recording) -> Result<(), String> {
        let mut names: HashSet<&str> = HashSet::new();
        for decl in recording.signals() {
            names.insert(decl.path.as_str());
        }
        for decl in recording.fields() {
            names.extend([decl.path.as_str(), field_name(decl)]);
        }
        for message in recording.messages() {
            names.extend([&*message.from, &*message.to, &*message.name]);
        }
        let mut known: HashMap<&str, &str> = HashMap::new();
        for (name, short) in &self.abbreviations {
            if !names.contains(&**name) {
                return Err(format!("there is nothing named `{name}` to abbreviate"));
            }
            if names.contains(&**short) {
                return Err(format!(
                    "`{short}` can't stand for `{name}`, as it is a name itself"
                ));
            }
            if let Some(other) = known.insert(short, name) {
                return Err(format!("`{short}` stands for both `{other}` and `{name}`"));
            }
            if self.abbreviations.iter().filter(|(n, _)| n == name).count() > 1 {
                return Err(format!("`{name}` has several abbreviations"));
            }
        }
        Ok(())
    }

    pub(crate) fn output(&self) -> Output {
        (self.replay.as_ref()).map_or_else(|| self.representation.output(), |r| r.output())
    }

    /// The rows for `recording`.
    pub(crate) fn lay_out(&self, recording: &Recording) -> Vec<Laid> {
        match &self.replay {
            Some(replay) => replay.rows(recording),
            None => representation::lay_out(&*self.representation, recording),
        }
    }

    /// Checks that everything the view names is in `recording` and fits. A view that doesn't is a
    /// bug in the test. When drawing, it is tolerated, as an accepted recording may be older than
    /// the view.
    pub(crate) fn check(&self, recording: &Recording) -> Result<(), String> {
        for path in self.radix.keys() {
            let fields = (recording.fields().iter())
                .filter(|d| *d.path.as_str() == **path || *field_name(d) == **path);
            let mut kinds: Vec<&Kind> = fields.map(|d| &d.kind).collect();
            if kinds.is_empty() {
                kinds.push(kind(recording, path)?);
            }
            for kind in kinds {
                if !matches!(kind, Kind::Int { .. }) {
                    return Err(format!(
                        "radix needs an int signal, `{path}` is {}",
                        kind.keyword()
                    ));
                }
            }
        }
        self.check_abbreviations(recording)?;
        representation::check(&*self.representation, recording)
    }
}

/// The options for one signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Look {
    pub(crate) radix: Radix,
    pub(crate) scale: Scale,
    pub(crate) interpolation: Interpolation,
}

/// Signals as curves over time, for courses and the timing between signals. An enum or a text is a strip with a box
/// for each state instead, as names have no order.
///
/// ```
/// use wavesnap::{Edge, Plot, Scale};
///
/// let plot = Plot::of(["tank.level", "pump"])          // a signal, and all signals of a group
///     .scale("tank.level", Scale::SymLog)
///     .reference("tank.limit", "tank.level")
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
    /// Each reference with a signal in whose plot it is drawn.
    references: BTreeSet<(Box<str>, Box<str>)>,
    annotations: Vec<Annotation>,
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

    /// Draws the signal `reference` as a thin line in the plot of `target`, with its name at the end, instead of in a
    /// plot of its own. So you can compare a measured value with its setpoint or a limit. Both are ints or reals.
    ///
    /// A reference is compared like any other signal. If it differs, the plot shows the accepted and the new one.
    ///
    /// It can be drawn in several plots, such as the same limit for all zones of an oven:
    ///
    /// ```
    /// use wavesnap::Plot;
    ///
    /// let plot = Plot::of(["zone_1", "zone_2"])
    ///     .reference("limit", "zone_1")
    ///     .reference("limit", "zone_2");
    /// ```
    #[must_use]
    pub fn reference(mut self, reference: &str, target: &str) -> Self {
        self.references.insert((reference.into(), target.into()));
        self
    }

    /// Marks every occurrence of `at`, below the plot of its signal. The label can be a whole sentence: like the
    /// rest of the view, it isn't compared.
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
    /// again first. The length is in time if the period of a tick is known. It is taken from the recording, so it
    /// is as reliable as the curves.
    ///
    /// Each bracket has its time in it, or below it if it is too short. If both are edges of one signal, the ruler
    /// stands below its plot and explains what the signal does meanwhile. A ruler between two signals stands above all
    /// plots.
    ///
    /// The label is on the left, like the name of a signal. It can also be a whole sentence, which is below the brackets.
    /// Like the rest of the view, it isn't compared.
    ///
    /// ```
    /// use wavesnap::render::{TermOptions, terminal};
    /// use wavesnap::{Edge, Plot, Recorder, Timebase, View};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let temp = rec.int::<u8>("temp");
    /// for t in 0..40 {
    ///     rec.tick(t);
    ///     rec.set(temp, if t < 20 { 50 + 2 * t as u8 } else { 130 - 2 * t as u8 });
    /// }
    ///
    /// let plot = Plot::all()
    ///     .ruler("too hot", Edge::above("temp", 70), Edge::below("temp", 70))
    ///     .ruler("below 60 again", Edge::below("temp", 60), Edge::above("temp", 60));
    /// let text = terminal(&rec.finish(), &View::of(plot), &TermOptions::default().width(64));
    /// assert_eq!(text.lines().collect::<Vec<_>>(), [
    ///     "temp           90 ┤                ⣀⡤⠖⠒⠋⠓⠒⠦⣄⡀",
    ///     "               80 ┤          ⣀●⡤⠖⠋⠉⠁        ⠉⠉⠓⠦⣄⣀●",
    ///     "               60 ┤     ⣀●⠤⠖⠋⠁┊                   ⠉⠓⠦⠤⣄⡀",
    ///     "               50 ┤⣀⡤⠖⠒⠋⠁┊    ┊                   ┊    ●⠓⠒⠦",
    ///     "too hot                  ┊    ├──── 20 ticks ─────┤    ┊",
    ///     "below 60 again     ←─────┤                             ├──→",
    ///     "                      │                at least 4 ticks │",
    ///     "                      │ at least 6 ticks",
    ///     "                  └┬────┬────┬────┬────┬────┬────┬────┬────",
    ///     "tick               0    5    10   15   20   25   30   35",
    /// ]);
    /// ```
    ///
    /// What is so when the recording begins or ends is open there: `at least 6 ticks`. That is only known for
    /// edges of one signal at the beginning, and also for two signals at the end, where the second one is
    /// missing.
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

    /// The paths of the signals it shows, in its order, each once.
    fn paths(&self, recording: &Recording) -> Vec<String> {
        match &self.signals {
            Some(names) => recording.expand(names),
            None => (recording.signals().iter())
                .map(|d| d.path.to_string())
                .collect(),
        }
    }
}

impl Representation for Plot {
    fn output(&self) -> Output {
        Output::Drawing
    }

    fn draw(&self, section: &Section, row: &mut Row) {
        let paths = self.paths(section.recording());
        for path in &paths {
            let mut curve = row.curve(path);
            if let Some(scale) = self.scale.get(path.as_str()) {
                curve = curve.scale(*scale);
            }
            if let Some(interpolation) = self.interpolation.get(path.as_str()) {
                curve = curve.interpolation(*interpolation);
            }
            for (reference, _) in self
                .references
                .iter()
                .filter(|(_, target)| **target == **path)
            {
                curve = curve.reference(reference);
            }
        }
        // A reference has its own interpolation, also if it is only shown in the plot of its target.
        for (reference, target) in &self.references {
            if let Some(interpolation) = self.interpolation.get(reference)
                && !paths.contains(&reference.to_string())
                && paths.contains(&target.to_string())
            {
                row.curve(reference).interpolation(*interpolation);
            }
        }
        for annotation in &self.annotations {
            match &annotation.kind {
                AnnotationKind::Marker(at) => row.marker(&annotation.label, at.clone()),
                AnnotationKind::Ruler(from, to) => {
                    row.ruler(&annotation.label, from.clone(), to.clone());
                }
            }
        }
    }

    fn check(&self, recording: &Recording) -> Result<(), String> {
        check_names(recording, self.signals.iter().flatten())?;
        for path in self.scale.keys() {
            number(recording, "scale", path)?;
        }
        for path in self.interpolation.keys() {
            number(recording, "interpolation", path)?;
        }
        for (reference, target) in &self.references {
            number(recording, "reference", reference)?;
            number(recording, "reference", target)?;
        }
        Ok(())
    }
}

/// Checks that each name is a signal or a group.
pub(crate) fn check_names<'a>(
    recording: &Recording,
    names: impl IntoIterator<Item = &'a Box<str>>,
) -> Result<(), String> {
    for name in names {
        if !(recording.signals().iter()).any(|d| selects(name, d.path.as_str())) {
            return Err(format!("there is no signal or group `{name}`"));
        }
    }
    Ok(())
}

#[track_caller]
pub(crate) fn one_line(what: &str, text: &str) -> Box<str> {
    assert!(
        !text.contains(char::is_control),
        "wavesnap: {what} {text:?} contains control characters"
    );
    text.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::representation::Curves;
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
        plot.paths(&recording())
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

    /// Only what can't be drawn in the plot of another signal gets a curve of its own.
    #[test]
    fn a_reference_keeps_its_interpolation() {
        let linear = |plot: Plot| {
            let plot = plot.interpolation("limit", Interpolation::Linear);
            let mut rec = Recorder::new(Timebase::ticks());
            rec.int::<u8>("level");
            rec.int::<u8>("limit");
            let curves = Curves::of(representation::lay_out(&plot, &rec.finish()));
            curves.look("limit").interpolation == Interpolation::Linear
        };
        assert!(linear(Plot::of(["level"]).reference("limit", "level")));
        assert!(linear(Plot::all().reference("limit", "level")));
        assert!(!linear(
            Plot::of([] as [&str; 0]).reference("limit", "level")
        ));
        assert!(!linear(Plot::of(["level"])));
    }

    /// The core checks what a representation shows, so that everyone gets the same messages.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one case after the other")]
    fn representations_must_fit_the_recording() {
        type Draw = fn(&mut Row);
        struct Custom(Output, Draw);
        impl std::fmt::Debug for Custom {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Custom")
            }
        }
        impl Representation for Custom {
            fn output(&self) -> Output {
                self.0
            }
            fn draw(&self, _: &Section, row: &mut Row) {
                self.1(row);
            }
        }
        let check = |output, draw: Draw| View::of(Custom(output, draw)).check(&recording());
        let text = |draw| check(Output::Text, draw);
        let drawing = |draw| check(Output::Drawing, draw);
        let missing = Err("there is no signal `nope`".to_owned());
        assert_eq!(text(|row| row.value("nope")), missing);
        assert_eq!(text(|row| row.last("nope")), missing);
        assert_eq!(text(|row| row.bar("nope", 0.0, 1.0)), missing);
        assert_eq!(
            drawing(|row| {
                row.curve("nope");
            }),
            missing
        );
        assert_eq!(
            drawing(|row| {
                row.curve("pump.level").reference("nope");
            }),
            missing
        );
        let error = |what: &str, path: &str, kind: &str| {
            Err(format!(
                "{what} needs an int or real signal, `{path}` is {kind}"
            ))
        };
        assert_eq!(
            text(|row| row.bar("state", 0.0, 1.0)),
            error("bar", "state", "enum")
        );
        assert_eq!(
            drawing(|row| {
                row.curve("pumps").reference("pump.level");
            }),
            error("reference", "pumps", "bool")
        );
        assert_eq!(
            drawing(|row| {
                row.curve("pumps").scale(Scale::SymLog);
            }),
            error("scale", "pumps", "bool")
        );
        assert_eq!(
            drawing(|row| {
                row.curve("pumps").interpolation(Interpolation::Linear);
            }),
            error("interpolation", "pumps", "bool")
        );
        assert_eq!(
            drawing(|row| row.marker("m", Edge::rise("state"))).unwrap_err(),
            "`m`: rise and fall need a bool signal, `state` is enum"
        );
        let no_text = |name: &str| {
            Err(format!(
                "a {name} needs `Output::Drawing`, this representation is a text"
            ))
        };
        assert_eq!(
            text(|row| {
                row.curve("pump.on");
            }),
            no_text("curve")
        );
        assert_eq!(
            text(|row| row.ruler("r", Edge::rise("pump.on"), Edge::fall("pump.on"))),
            no_text("ruler")
        );
        assert_eq!(
            drawing(|row| {
                row.duration();
                row.curve("pump.on");
            }),
            Err("a duration can't be combined with curves".to_owned())
        );
        assert_eq!(
            text(|row| {
                row.start();
                row.duration();
                row.value("state");
                row.bar("pump.level", 0.0, 1.0);
                row.note("remark", "fine");
            }),
            Ok(())
        );
        assert_eq!(text(|row| row.arrow(0)), no_text("arrow"));
        assert_eq!(
            drawing(|row| row.arrow(0)),
            Err("there is no message 0".to_owned())
        );
        assert_eq!(text(|row| row.log(0)), no_text("log entry"));
        assert_eq!(
            drawing(|row| row.log(0)),
            Err("there is no log entry 0".to_owned())
        );
        assert_eq!(drawing(Row::after), Ok(()));
        assert_eq!(
            View::of(crate::Table::of(["pump", "pum"])).check(&recording()),
            Err("there is no signal or group `pum`".to_owned())
        );
    }

    #[test]
    fn abbreviations_must_be_clear() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("pump.on");
        rec.message_with("plc", "valve", "open", &1_u8, |s, v| {
            s.field("position", *v);
            s.field("ramp.up", 1.0).prec(1);
        });
        let w = rec.finish();
        let view = View::default;
        let error = |view: View| view.check(&w).unwrap_err();
        for name in [
            "pump.on",
            "plc",
            "valve",
            "open",
            "position",
            "open.position",
            "ramp.up",
        ] {
            assert_eq!(view().abbreviate(name, "x").check(&w), Ok(()), "{name}");
        }
        assert_eq!(
            error(view().abbreviate("pump", "p")),
            "there is nothing named `pump` to abbreviate"
        );
        assert_eq!(
            error(view().abbreviate("plc", "p").abbreviate("open", "p")),
            "`p` stands for both `plc` and `open`"
        );
        assert_eq!(
            error(view().abbreviate("plc", "p").abbreviate("plc", "q")),
            "`plc` has several abbreviations"
        );
        assert_eq!(
            error(view().abbreviate("position", "open")),
            "`open` can't stand for `position`, as it is a name itself"
        );
        // Fields can have a radix as well.
        assert_eq!(view().radix("position", Radix::Hex).check(&w), Ok(()));
        assert_eq!(view().radix("open.position", Radix::Hex).check(&w), Ok(()));
        assert_eq!(
            error(view().radix("ramp.up", Radix::Hex)),
            "radix needs an int signal, `ramp.up` is real"
        );
        assert_eq!(
            error(View::of(crate::Sequence::of(["plc", "pump"]))),
            "there is no message from or to `pump`"
        );
    }

    #[test]
    #[should_panic(expected = "wavesnap: invalid abbreviation \"a b\"")]
    fn abbreviations_are_one_word() {
        let _ = View::default().abbreviate("x", "a b");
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
            error(View::of(plot().reference("pump.level", "pump.on"))),
            "reference needs an int or real signal, `pump.on` is bool"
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
            .reference("pump.level", "pump.level")
            .marker("m", Edge::becomes("state", "never seen"));
        assert_eq!(View::of(fits).check(&recording()), Ok(()));
    }

    #[test]
    #[should_panic(expected = "wavesnap: title \"two\\nlines\" contains control characters")]
    fn titles_are_one_line() {
        let _ = View::default().title("two\nlines");
    }
}
