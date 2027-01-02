//! How a recording is shown: [`View`] and [`Plot`]. Nothing here can make a test fail.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use crate::annotation::{Annotation, AnnotationKind, Edge};
use crate::diff::field_name;
use crate::recording::Recording;
use crate::representation::{
    self, Laid, Output, Representation, Row, Section, check_bits, kind, number, selects,
    valid_bits, valid_levels,
};
use crate::review::{Replay, with_tolerances_of};
use crate::signal::{Kind, SignalDecl};
use crate::value::quantize;

/// How whole numbers are written, see [`View::radix`].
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

/// How the values of a number are spread over the y-axis, see [`Plot::scale`].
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

/// How the values of a number are connected, see [`Plot::interpolation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Interpolation {
    /// Each value holds until the next: a staircase. Right for values a program computes once
    /// per cycle.
    #[default]
    Step,
    /// Straight lines between the values. For samples of a continuous signal, e.g. a sensor.
    Linear,
    /// Nothing connects the values: each is a line from 0 to a point. For values that stand alone, such as the harmonics of
    /// a spectrum or the bars of a histogram.
    Stem,
}

/// How a recording is shown: as curves, as a table or as a sequence diagram, and with which title.
///
/// You pass a view to [`assert_snapshot`](crate::assert_snapshot). It only changes the picture and is never compared, so
/// **you can change a view without making a test fail**. It can't hide anything either: what it leaves out is listed below
/// the picture, and if such a signal changes, it is drawn anyway.
///
/// `View::default()` draws all signals as curves. This view picks one of three signals and explains it:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__view.svg"))]
///
/// ```
/// use wavesnap::{Plot, Recorder, Timebase, View, assert_snapshot};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let (button, lamp) = (rec.bool("button"), rec.bool("lamp"));
/// let count = rec.int::<u8>("count");
/// for t in 0..20 {
///     rec.tick(t);
///     rec.set(button, t == 5 || t == 15);
///     rec.set(lamp, (5..15).contains(&t));
///     rec.set(count, (t / 4) as u8);
/// }
///
/// let view = View::of(Plot::of(["button", "lamp"]))
///     .title("Each press of the button switches the lamp")
///     .explain("lamp", "the one above the door");
/// assert_snapshot("view", &rec.finish(), &view);
/// ```
#[derive(Debug, Clone)]
pub struct View {
    pub(crate) title: Option<Box<str>>,
    pub(crate) legend: Vec<(Box<str>, Box<str>)>,
    /// `(name, abbreviation)`, in the order of the legend.
    pub(crate) abbreviations: Vec<(Box<str>, Box<str>)>,
    radix: BTreeMap<Box<str>, Radix>,
    /// By the signal or field.
    pub(crate) bit_names: BTreeMap<Box<str>, Vec<(u32, Box<str>)>>,
    /// The pictures with their names. That of the first one is empty.
    pictures: Vec<(Box<str>, Arc<dyn Representation>)>,
    /// If it stands for only one of them, which one.
    picked: Option<usize>,
    /// What the representations of a test made. It is used instead.
    replay: Option<Arc<Replay>>,
    /// What two recordings are called that are compared with each other. Without, one is accepted and the other one new.
    pub(crate) names: Option<[Box<str>; 2]>,
    /// What only the second one of them has.
    pub(crate) not_compared: Vec<String>,
}

impl Default for View {
    fn default() -> Self {
        Self::of(Plot::all())
    }
}

impl View {
    /// Shows a recording as `representation` says: a [`Plot`], a [`Table`](crate::Table), a
    /// [`SequenceDiagram`](crate::SequenceDiagram), or one of your own.
    #[must_use]
    pub fn of(representation: impl Representation + 'static) -> Self {
        Self {
            title: None,
            legend: Vec::new(),
            abbreviations: Vec::new(),
            radix: BTreeMap::new(),
            bit_names: BTreeMap::new(),
            pictures: vec![("".into(), Arc::new(representation))],
            picked: None,
            replay: None,
            names: None,
            not_compared: Vec::new(),
        }
    }

    /// Adds another picture of the same recording. Here, a table shows how long each state takes, and a sequence diagram shows
    /// the messages:
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, SequenceDiagram, Table, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    /// let state = rec.enumeration("state", ["Off", "Starting", "On"]);
    /// rec.set(state, "Off");
    /// rec.tick(20);
    /// rec.message("plc", "drive", "enable");
    /// rec.set(state, "Starting");
    /// rec.tick(65);
    /// rec.message("drive", "plc", "ready");
    /// rec.set(state, "On");
    /// rec.tick(100);
    ///
    /// let view = View::of(Table::of(["state"])).also("messages", SequenceDiagram::all());
    /// assert_snapshot("also", &rec.finish(), &view);
    /// ```
    ///
    /// The recording is stored once, and you review and accept all of its pictures together. The name is part of the file of the
    /// picture:
    ///
    /// | File | |
    /// |---|---|
    /// | `doc__also.wave` | the recording |
    /// | `doc__also.svg` | the table |
    /// | `doc__also.messages.svg` | the sequence diagram |
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__also.svg"))]
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__also.messages.svg"))]
    ///
    /// The title, the explanations, the abbreviations and the radix are the same for all pictures. If something differs that none
    /// of them shows, one of them draws or names it.
    ///
    /// # Panics
    /// If `name` is empty, already used, `agree` or `diff`, or has characters other than `A-Z a-z 0-9 _ -`.
    #[must_use]
    #[track_caller]
    pub fn also(mut self, name: &str, representation: impl Representation + 'static) -> Self {
        assert!(
            is_picture_name(name),
            "wavesnap: a picture can't be called {name:?}: use A-Z a-z 0-9 _ -, but not `agree` or `diff`"
        );
        // Some file systems don't distinguish between upper and lower case.
        let is_known = (self.pictures.iter()).any(|(other, _)| other.eq_ignore_ascii_case(name));
        assert!(!is_known, "wavesnap: two pictures are called {name:?}");
        (self.pictures).push((name.into(), Arc::new(representation)));
        self
    }

    /// Each picture as a view of its own, with the name from [`also`](Self::also). The first one has none. Use it with functions
    /// that make a single picture, such as [`render::document`](crate::render::document):
    ///
    /// ```
    /// use wavesnap::render::document;
    /// use wavesnap::{Plot, Recorder, Table, Timebase, View};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("on");
    /// rec.set(on, true);
    /// let recording = rec.finish();
    ///
    /// let view = View::of(Plot::all()).also("steps", Table::all());
    /// let files: Vec<_> = (view.pictures())
    ///     .map(|(name, picture)| (name, document(&recording, &picture).extension))
    ///     .collect();
    /// assert_eq!(files, [(None, "svg"), (Some("steps"), "svg")]);
    /// ```
    pub fn pictures(&self) -> impl Iterator<Item = (Option<&str>, View)> {
        let all = match self.picked {
            Some(i) => i..i + 1,
            None => 0..self.pictures.len(),
        };
        all.map(|i| {
            // One that is picked already is the only one.
            let name = (self.picked.is_none() && i > 0).then(|| &*self.pictures[i].0);
            (name, self.picking(i))
        })
    }

    fn picking(&self, i: usize) -> Self {
        Self {
            picked: Some(i),
            ..self.clone()
        }
    }

    /// All pictures, also if it stands for only one of them, and the position of this one.
    pub(crate) fn with_others(&self) -> (Vec<Self>, usize) {
        let all = (0..self.pictures.len()).map(|i| self.picking(i));
        (all.collect(), self.current())
    }

    /// Adds the first picture of another view.
    #[cfg(test)]
    pub(crate) fn also_first_of(mut self, name: &str, other: &Self) -> Self {
        let picture = Arc::clone(&other.pictures[0].1);
        self.pictures.push((name.into(), picture));
        self
    }

    /// The position of the picture that is drawn.
    fn current(&self) -> usize {
        self.picked.unwrap_or(0)
    }

    /// Without what is the same for all pictures and already stands above the first one.
    pub(crate) fn below_another(mut self) -> Self {
        self.title = None;
        self.legend.clear();
        self
    }

    /// Another picture, in which everything is called as in this one.
    pub(crate) fn only(&self, representation: impl Representation + 'static) -> Self {
        Self {
            title: None,
            legend: Vec::new(),
            pictures: vec![("".into(), Arc::new(representation))],
            picked: None,
            replay: None,
            not_compared: Vec::new(),
            ..self.clone()
        }
    }

    /// Writes a title above the picture. Say what the reader should see, such as "The heater keeps the water between 60
    /// and 65 °C".
    ///
    /// # Panics
    /// If `text` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn title(mut self, text: &str) -> Self {
        self.title = Some(one_line("title", text));
        self
    }

    /// Explains `term` in a line below the picture, such as a signal or one of its values. You can use it several times.
    /// wavesnap doesn't check whether the explanation is true.
    ///
    /// If you want to explain what happens at a certain time, use a [marker](Plot::marker).
    ///
    /// # Panics
    /// If `term` or `text` contains a line break or another control character.
    #[must_use]
    #[track_caller]
    pub fn explain(mut self, term: &str, text: &str) -> Self {
        let entry = (one_line("legend", term), one_line("legend", text));
        self.legend.push(entry);
        self
    }

    /// Writes `short` instead of a long name, and explains it above the picture:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__abbreviate.svg"))]
    ///
    /// ```
    /// use wavesnap::{Recorder, Table, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let speed = rec.int::<u16>("conveyor.infeed.actual_speed");
    /// rec.unit(speed, "rpm");
    /// for (t, value) in [0, 700, 1450].into_iter().enumerate() {
    ///     rec.tick(t as u64);
    ///     rec.set(speed, value);
    /// }
    ///
    /// let view = View::of(Table::of(["conveyor.infeed.actual_speed"]))
    ///     .abbreviate("conveyor.infeed.actual_speed", "n_act");
    /// assert_snapshot("abbreviate", &rec.finish(), &view);
    /// ```
    ///
    /// This works for the names of signals, participants, messages, and fields of messages. For a field, give its name
    /// (`position`), or also the message (`open.position`) if it is only meant for that one.
    ///
    /// The snapshot file and the list of differences always have the full names.
    ///
    /// The test panics if the name doesn't exist, if two names have the same abbreviation, or if the abbreviation is already
    /// the name of something else.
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

    /// Writes a whole number in hexadecimal or binary, for example a status word. It works for signals and for fields of
    /// messages, which are named as in [`abbreviate`](Self::abbreviate).
    ///
    /// An unsigned number has all of its digits, and a binary one has groups of four. So you can compare the bits of two rows.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__radix.svg"))]
    ///
    /// ```
    /// use wavesnap::{Radix, Recorder, Table, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let (status, inputs) = (rec.int::<u16>("status"), rec.int::<u8>("inputs"));
    /// let values = [(0x0250, 0b0000), (0x0231, 0b0100), (0x0237, 0b0101)];
    /// for (t, (s, i)) in values.into_iter().enumerate() {
    ///     rec.tick(t as u64);
    ///     rec.set(status, s);
    ///     rec.set(inputs, i);
    /// }
    ///
    /// let view = View::of(Table::of(["status", "inputs"]))
    ///     .radix("status", Radix::Hex)
    ///     .radix("inputs", Radix::Bin);
    /// assert_snapshot("radix", &rec.finish(), &view);
    /// ```
    ///
    /// A [`Plot`] then shows it as boxes with its values, like a state, because `0x0080` isn't more than `0x000f`. It stays a
    /// curve if something says that it is a quantity: a tolerance, a scale, a range or a reference, or if it has more than 64
    /// different values.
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

    /// Says what the bits of a whole number mean, for example of a status word. On the web page of `cargo wavesnap report`, you
    /// then see them if you point at the number with the mouse:
    ///
    /// ```text
    ///  0  ready to switch on   1
    ///  2  operation enabled    1 → 0
    ///  3  fault                0 → 1
    /// ```
    ///
    /// All bits with a name are there, also those that are 0. One without a name is only there if it is 1, or if it differs.
    ///
    /// ```
    /// use wavesnap::{Radix, Recorder, Table, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let statusword = rec.int::<u16>("statusword");
    /// for (t, value) in [(0, 0x0231), (10, 0x0237), (20, 0x0218)] {
    ///     rec.tick(t);
    ///     rec.set(statusword, value);
    /// }
    ///
    /// let view = View::of(Table::of(["statusword"]))
    ///     .radix("statusword", Radix::Hex)
    ///     .name_bits("statusword", [(0, "ready to switch on"), (2, "operation enabled"), (3, "fault")]);
    /// assert_snapshot("name_bits", &rec.finish(), &view);
    /// ```
    ///
    /// It works for signals and for fields of messages, like [`radix`](Self::radix), and in every kind of picture. A [`Plot`]
    /// shows the number as boxes then.
    ///
    /// An image and the terminal only show the number. So if a test is about certain bits, draw them with [`Plot::bits`]. In that
    /// plot, you then see their names with the mouse as well.
    ///
    /// # Panics
    /// If there are no bits, one of them is greater than 63, or one is there twice.
    #[must_use]
    #[track_caller]
    pub fn name_bits<S: AsRef<str>>(
        mut self,
        signal: &str,
        bits: impl IntoIterator<Item = (u32, S)>,
    ) -> Self {
        self.bit_names.insert(signal.into(), valid_bits(bits));
        self
    }

    /// The names of the bits of each signal or field that has some.
    pub(crate) fn registers(&self) -> impl Iterator<Item = &[(u32, Box<str>)]> {
        self.bit_names.values().map(Vec::as_slice)
    }

    /// Which of the [`registers`](Self::registers) the signal at `path` is.
    pub(crate) fn register_of(&self, path: &str) -> Option<usize> {
        self.bit_names.keys().position(|key| **key == *path)
    }

    /// The same for a field: by its path, or else its name.
    pub(crate) fn register_of_field(&self, decl: &SignalDecl) -> Option<usize> {
        self.register_of(decl.path.as_str())
            .or_else(|| self.register_of(field_name(decl)))
    }

    /// For two recordings with these names, see [`assert_agree`](crate::assert_agree). `not_compared`: what only the second
    /// one has.
    pub(crate) fn comparing(mut self, names: [&str; 2], not_compared: Vec<String>) -> Self {
        self.names = Some(names.map(Into::into));
        self.not_compared = not_compared;
        self
    }

    /// The pictures of a test, of which only the names and what they made is known.
    pub(crate) fn replaying(mut self, replay: Replay) -> Self {
        let unknown: Arc<dyn Representation> = Arc::new(Plot::all());
        self.pictures = (replay.names())
            .map(|name| (name.into(), Arc::clone(&unknown)))
            .collect();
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
        let i = self.current();
        (self.replay.as_ref()).map_or_else(|| self.pictures[i].1.output(), |r| r.output(i))
    }

    /// The rows for `recording`.
    pub(crate) fn lay_out(&self, recording: &Recording) -> Vec<Laid> {
        match &self.replay {
            Some(replay) => replay.rows(self.current(), recording),
            None => representation::lay_out(&*self.pictures[self.current()].1, recording),
        }
    }

    /// The same for an accepted recording that is compared with `new`. Which signals have a tolerance decides where a table has
    /// rows and which of them belong together. So both need the same ones: those of the test, as its file can have others.
    pub(crate) fn lay_out_accepted(&self, recording: &Recording, new: &Recording) -> Vec<Laid> {
        let has_same = recording.signals().iter().all(|decl| {
            let other = new.lookup(decl.path.as_str());
            other.is_none_or(|id| new.decl(id).tolerance == decl.tolerance)
        });
        if has_same || self.replay.is_some() {
            return self.lay_out(recording);
        }
        self.lay_out(&with_tolerances_of(recording, new))
    }

    /// Checks that everything the view names is in `recording` and fits. A view that doesn't is a
    /// bug in the test. When drawing, it is tolerated, as an accepted recording may be older than
    /// the view.
    pub(crate) fn check(&self, recording: &Recording) -> Result<(), String> {
        // Of the fields with this path or name, or of the signal.
        let kinds = |path: &str| {
            let fields = (recording.fields().iter())
                .filter(|d| d.path.as_str() == path || field_name(d) == path);
            let mut kinds: Vec<&Kind> = fields.map(|d| &d.kind).collect();
            if kinds.is_empty() {
                kinds.push(kind(recording, path)?);
            }
            Ok::<_, String>(kinds)
        };
        for (path, bits) in &self.bit_names {
            for kind in kinds(path)? {
                check_bits(kind, path, bits)?;
            }
        }
        for path in self.radix.keys() {
            for kind in kinds(path)? {
                if !matches!(kind, Kind::Int { .. }) {
                    return Err(format!(
                        "radix needs an int signal, `{path}` is {}",
                        kind.keyword()
                    ));
                }
            }
        }
        self.check_abbreviations(recording)?;
        for (name, representation) in &self.pictures {
            representation::check(&**representation, recording).map_err(|e| match &**name {
                "" => e,
                name => format!("in the picture `{name}`, {e}"),
            })?;
        }
        Ok(())
    }
}

/// Whether a picture can have this name, which is part of that of its file. `agree` and `diff` are there for other files.
pub(crate) fn is_picture_name(name: &str) -> bool {
    let is_valid = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let is_taken = ["agree", "diff"]
        .iter()
        .any(|other| name.eq_ignore_ascii_case(other));
    !name.is_empty() && name.chars().all(is_valid) && !is_taken
}

/// The options for one signal.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Look {
    pub(crate) radix: Radix,
    pub(crate) scale: Scale,
    /// The lowest and highest value of the y-axis, unless there are others beyond them.
    pub(crate) range: Option<[f64; 2]>,
    /// `None`: as the recording says, see [`SignalDecl::steady`].
    pub(crate) interpolation: Option<Interpolation>,
    /// Whether a whole number is a register: its values are states, and not more or less.
    pub(crate) is_word: bool,
    /// Whether the states of a bool are heights, and not a curve.
    pub(crate) has_levels: bool,
}

impl Look {
    pub(crate) fn is_linear(self) -> bool {
        self.interpolation == Some(Interpolation::Linear)
    }

    pub(crate) fn has_stems(self) -> bool {
        self.interpolation == Some(Interpolation::Stem)
    }
}

/// Draws signals as curves over time.
///
/// Numbers and bools are lines. Enums and texts are boxes with their names. This plot shows most of what you can add:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__plot.svg"))]
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot};
///
/// let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
/// let state = rec.enumeration("tank.state", ["Filling", "Full", "Draining"]);
/// let level = rec.real("tank.level", 1);
/// let setpoint = rec.real("tank.setpoint", 1);
/// let pump = rec.bool("pump");
/// for signal in [level, setpoint] {
///     rec.unit(signal, "%");
/// }
/// rec.set(setpoint, 80.0);
/// let mut now = 20.0;
/// for t in 0..60 {
///     rec.tick(t);
///     let (change, name) = match t {
///         0..30 => (2.0, "Filling"),
///         30..45 => (0.0, "Full"),
///         _ => (-3.0, "Draining"),
///     };
///     now += change;
///     rec.set(level, now);
///     rec.set(pump, t < 30);
///     rec.set(state, name);
/// }
///
/// let [full, draining] = ["Full", "Draining"].map(|name| Edge::becomes("tank.state", name));
/// let plot = Plot::of(["tank.state", "tank.level", "pump"])
///     .reference("tank.level", "tank.setpoint")
///     .ruler("full", full, draining)
///     .marker("the pump stops at the setpoint", Edge::fall("pump"));
/// assert_snapshot("plot", &rec.finish(), &View::of(plot));
/// ```
///
/// A message from one signal to another is an arrow between them, as in [`levels`](Self::levels).
///
/// The test panics if the plot names a signal that isn't recorded, or has an option that doesn't fit its signal.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plot {
    /// Signals and groups, in order; `None`: all signals.
    signals: Option<Vec<Box<str>>>,
    scale: BTreeMap<Box<str>, Scale>,
    range: BTreeMap<Box<str>, [f64; 2]>,
    interpolation: BTreeMap<Box<str>, Interpolation>,
    /// Those with a curve of their difference.
    differences: BTreeSet<Box<str>>,
    /// Each reference with a signal in whose plot it is drawn.
    references: BTreeSet<(Box<str>, Box<str>)>,
    /// Signals and groups whose states are drawn as heights.
    levels: BTreeMap<Box<str>, Vec<Box<str>>>,
    /// Registers with rows for some of their bits, and the names of those.
    bits: BTreeMap<Box<str>, Vec<(u32, Box<str>)>>,
    annotations: Vec<Annotation>,
    /// Signals over each other, above the curves.
    paths: Vec<(Box<str>, Box<str>)>,
    /// Signals and groups that share an axis.
    shared: Vec<Vec<Box<str>>>,
}

impl Plot {
    /// Draws all signals, in the order in which the test declares them. This is the same as `Plot::default()`.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// Draws only these signals, in this order. The name of a group stands for all signals in it: `"tank"` for `tank.level`
    /// and `tank.state`.
    ///
    /// The others are still recorded and compared. They are listed below the picture.
    #[must_use]
    pub fn of<S: AsRef<str>>(signals: impl IntoIterator<Item = S>) -> Self {
        Self {
            signals: Some(signals.into_iter().map(|s| s.as_ref().into()).collect()),
            ..Self::default()
        }
    }

    /// Sets the y-axis of a number. With [`Scale::SymLog`], you can see small and very large values in the same plot, such as
    /// the brightness from night to noon:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__scale.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Plot, Recorder, Scale, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(600)));
    /// let (linear, log) = (rec.int::<u32>("linear"), rec.int::<u32>("logarithmic"));
    /// let values = [0, 1, 3, 10, 40, 200, 900, 4000, 12_000, 30_000, 60_000, 80_000];
    /// for (t, lux) in values.into_iter().enumerate() {
    ///     rec.tick(t as u64);
    ///     rec.set(linear, lux);
    ///     rec.set(log, lux);
    /// }
    ///
    /// let plot = Plot::all().scale("logarithmic", Scale::SymLog);
    /// assert_snapshot("scale", &rec.finish(), &View::of(plot));
    /// ```
    #[must_use]
    pub fn scale(mut self, signal: &str, scale: Scale) -> Self {
        self.scale.insert(signal.into(), scale);
        self
    }

    /// Lets the y-axis of a number go from `low` to `high`. Otherwise, it goes from about the smallest to the largest value,
    /// so that you see as much as possible. With the same range, you can compare two plots with each other:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__range.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
    /// let (left, right) = (rec.real("motor_left.current", 1), rec.real("motor_right.current", 1));
    /// for signal in [left, right] {
    ///     rec.unit(signal, "A");
    /// }
    /// for t in 0..40_u32 {
    ///     let load = (f64::from(t) / 4.0).sin();
    ///     rec.tick(t.into());
    ///     rec.set(left, 5.0 + 4.0 * load);
    ///     rec.set(right, 5.0 + 0.4 * load);
    /// }
    ///
    /// let plot = Plot::all()
    ///     .range("motor_left.current", 0.0, 10.0)
    ///     .range("motor_right.current", 0.0, 10.0);
    /// assert_snapshot("range", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// Nothing is cut off: if a value is beyond the range, the axis goes further.
    ///
    /// # Panics
    /// If `low` isn't smaller than `high`.
    #[must_use]
    #[track_caller]
    pub fn range(mut self, signal: &str, low: f64, high: f64) -> Self {
        self.range.insert(signal.into(), valid_range(low, high));
        self
    }

    /// Sets how the values of a number are connected. By default, a value stays the same until the next one, because that is
    /// what a program does that calculates it once per cycle. For something that changes steadily, such as a temperature,
    /// [`Interpolation::Linear`] draws a straight line from one cycle to the next:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__interpolation.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Interpolation, Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(10)));
    /// let (step, linear) = (rec.real("step", 1), rec.real("linear", 1));
    /// let values = [20.0, 21.5, 24.0, 25.5, 26.0, 24.5, 22.0];
    /// for (t, temperature) in values.into_iter().enumerate() {
    ///     rec.tick(t as u64);
    ///     rec.set(step, temperature);
    ///     rec.set(linear, temperature);
    /// }
    ///
    /// let plot = Plot::all().interpolation("linear", Interpolation::Linear);
    /// assert_snapshot("interpolation", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// Some values stand alone, such as the harmonics in the current of a drive. There is nothing between the 5th and the 7th one.
    /// [`Interpolation::Stem`] doesn't connect them:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__stems.svg"))]
    ///
    /// ```
    /// use wavesnap::{Interpolation, Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let order = rec.int::<u8>("order");
    /// rec.over("order");
    /// let current = rec.real("current", 1);
    /// rec.unit(current, "%");
    /// let harmonics = [(1, 100.0), (5, 31.0), (7, 18.5), (11, 8.0), (13, 6.5), (17, 4.0), (19, 3.0)];
    /// for (tick, number) in (0..=20).enumerate() {
    ///     rec.tick(tick as u64);
    ///     rec.set(order, number);
    ///     let found = harmonics.iter().find(|(order, _)| *order == number);
    ///     rec.set(current, found.map_or(0.0, |(_, percent)| *percent));
    /// }
    ///
    /// let plot = Plot::all().interpolation("current", Interpolation::Stem);
    /// assert_snapshot("stems", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// In a difference, the line is gray up to where both values are equal. The box is the tolerance:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__stems.svg"))]
    #[must_use]
    pub fn interpolation(mut self, signal: &str, interpolation: Interpolation) -> Self {
        self.interpolation.insert(signal.into(), interpolation);
        self
    }

    /// Draws states as heights instead of boxes with names. This is for states that have an order, such as those of a task: it
    /// waits for its next cycle, it is ready but another task runs, or it runs.
    ///
    /// Here, `motion` has the highest priority, but `hmi` has the bus that it needs:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__levels.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// // What each task does in each 100 µs: it runs (#), or it is ready (_).
    /// let tasks = [
    ///     ("task.motion", "      ##      ######                        "),
    ///     ("task.plc", "          __________###############         "),
    ///     ("task.hmi", "######__######_____________________######   "),
    /// ];
    /// let states = ["waits", "ready", "runs"];
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_micros(100)));
    /// let signals = tasks.map(|(name, _)| rec.enumeration(name, states));
    /// for t in 0..44 {
    ///     rec.tick(t as u64);
    ///     for (signal, (_, work)) in signals.into_iter().zip(tasks) {
    ///         let level = "_#".find(&work[t..=t]).map_or(0, |i| i + 1);
    ///         rec.set(signal, states[level]);
    ///     }
    ///     match t {
    ///         0 => rec.message("timer", "task.hmi", "released"),
    ///         4 => rec.log("hmi takes the bus"),
    ///         6 => rec.message("timer", "task.motion", "released"),
    ///         8 => rec.log("motion needs the bus"),
    ///         10 => rec.message("timer", "task.plc", "released"),
    ///         14 => rec.message("task.hmi", "task.motion", "bus"),
    ///         _ => {}
    ///     }
    /// }
    ///
    /// let plot = Plot::all().levels("task", states);
    /// assert_snapshot("levels", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// The first state is empty, and the last one has the full height. `signal` can also be a group, as here. A state that you don't name,
    /// such as an error, is still a box with its name.
    ///
    /// A bool has the states `"0"` and `"1"`. Without `levels`, it is a curve.
    ///
    /// The arrows are [messages](crate::Recorder::message) to a signal in the plot. One that [takes time](crate::Recorder::send) has a
    /// slanted arrow. If the sender isn't in the plot, such as the timer, the arrow is short.
    ///
    /// While `hmi` has the bus, it has to run with the priority of `motion`. If someone removes that, `plc` runs first, and
    /// `motion` has to wait for both. What both recordings have is gray, and only the rest is red or green:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__levels.svg"))]
    ///
    /// # Panics
    /// If there are fewer than 2 or more than 5 states, or one of them twice.
    #[must_use]
    #[track_caller]
    pub fn levels<S: AsRef<str>>(
        mut self,
        signal: &str,
        states: impl IntoIterator<Item = S>,
    ) -> Self {
        self.levels.insert(signal.into(), valid_levels(states));
        self
    }

    /// Draws bits of a register below it, each in a row with its name. So you see what the number means:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__register.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Plot, Radix, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    /// let statusword = rec.int::<u16>("statusword");
    /// for (t, value) in [(0, 0x0210), (20, 0x0231), (30, 0x0233), (50, 0x0237), (90, 0x0218)] {
    ///     rec.tick(t);
    ///     rec.set(statusword, value);
    /// }
    /// rec.tick(110);
    ///
    /// let plot = Plot::all().bits("statusword", [(0, "ready"), (2, "operation"), (3, "fault")]);
    /// let view = View::of(plot).radix("statusword", Radix::Hex);
    /// assert_snapshot("register", &rec.finish(), &view);
    /// ```
    ///
    /// Only the number itself is recorded and compared. The names are labels, so you can change them without making a test fail.
    ///
    /// A difference shows the number and the bits that differ. If a bit without a name differs, you see it in the number:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__register.svg"))]
    ///
    /// For a marker at a bit, see [`Edge::bit_rise`]. To look up all bits on the web page, see [`View::name_bits`].
    ///
    /// # Panics
    /// If there are no bits, one of them is greater than 63, or one is there twice.
    #[must_use]
    #[track_caller]
    pub fn bits<S: AsRef<str>>(
        mut self,
        signal: &str,
        bits: impl IntoIterator<Item = (u32, S)>,
    ) -> Self {
        self.bits.insert(signal.into(), valid_bits(bits));
        self
    }

    /// Draws another signal as a thin line in the plot of `signal`, so that you can compare the two. Use it for a setpoint or a
    /// limit. Both signals have to be numbers.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__reference.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
    /// let (speed, setpoint) = (rec.real("speed", 0), rec.real("setpoint", 0));
    /// for signal in [speed, setpoint] {
    ///     rec.unit(signal, "rpm");
    /// }
    /// let mut now = 0.0;
    /// for t in 0..60 {
    ///     let wanted = if t < 5 { 0.0 } else if t < 35 { 1500.0 } else { 900.0 };
    ///     now += (wanted - now) / 5.0;
    ///     rec.tick(t);
    ///     rec.set(speed, now);
    ///     rec.set(setpoint, wanted);
    /// }
    ///
    /// let plot = Plot::of(["speed"]).reference("speed", "setpoint");
    /// assert_snapshot("reference", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// A reference is compared like any other signal. If the setpoint changes, the plot shows the accepted and the new one.
    ///
    /// You can draw the same reference in several plots:
    ///
    /// ```
    /// use wavesnap::Plot;
    ///
    /// let plot = Plot::of(["motor_1.speed", "motor_2.speed"])
    ///     .reference("motor_1.speed", "max_speed")
    ///     .reference("motor_2.speed", "max_speed");
    /// ```
    #[must_use]
    pub fn reference(mut self, signal: &str, reference: &str) -> Self {
        self.references.insert((reference.into(), signal.into()));
        self
    }

    /// Draws several signals on one axis, such as the currents of three phases. They have to be numbers with the same unit:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__together.svg"))]
    ///
    /// ```
    /// use std::{f64::consts::TAU, time::Duration};
    /// use wavesnap::{Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_micros(125)));
    /// let phases = ["i.u", "i.v", "i.w"].map(|name| rec.real(name, 1));
    /// for phase in phases {
    ///     rec.unit(phase, "A");
    ///     rec.tolerance(phase, 1.0);
    /// }
    /// for t in 0..=320_u32 {
    ///     rec.tick(t.into());
    ///     for (phase, shift) in phases.into_iter().zip([0.0, 1.0, 2.0]) {
    ///         rec.set(phase, 10.0 * (TAU * (f64::from(t) / 160.0 - shift / 3.0)).sin());
    ///     }
    /// }
    ///
    /// let plot = Plot::all().together(["i.u", "i.v", "i.w"]);
    /// assert_snapshot("together", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// The curves have the same color, as red and green are for differences. So each has its name at its end. This works for about
    /// 2 to 4 curves. A group counts as all of its signals: `together(["i"])` is the same here.
    ///
    /// If one of them differs, it is red and green among the others. If several differ, each of them has its own plot, with the others
    /// behind it. Here the motor is blocked from 20 ms on, and the currents get higher:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__together.svg"))]
    ///
    /// The [`scale`](Self::scale) and the [`range`](Self::range) of one of them count for all. If one signal is what the other one is
    /// compared with, such as a setpoint or a limit, [`reference`](Self::reference) fits better.
    ///
    /// # Panics
    /// If there are no signals.
    #[must_use]
    #[track_caller]
    pub fn together<S: AsRef<str>>(mut self, signals: impl IntoIterator<Item = S>) -> Self {
        let signals: Vec<Box<str>> = signals.into_iter().map(|s| s.as_ref().into()).collect();
        assert!(
            !signals.is_empty(),
            "wavesnap: there are no signals to draw together"
        );
        self.shared.push(signals);
        self
    }

    /// Draws how far the two recordings are apart, in a plot of its own below the one of `signal`. It has to be a number.
    ///
    /// This helps to find the cause, because you see whether the difference is always the same, grows or comes and goes. Here,
    /// the simulation of a motor is missing the friction. So its torque is too low by the same amount all the time, but only
    /// while the motor turns:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__difference.svg"))]
    ///
    /// ```
    /// use wavesnap::{Plot, View};
    ///
    /// let view = View::of(Plot::of(["speed", "torque"]).difference("torque"));
    /// ```
    ///
    /// The blue band is what the tolerance allows. With a [tolerance of the time](crate::Recorder::time_tolerance), it is wider
    /// where the curve is steep.
    ///
    /// The curve is only in pictures of two recordings, i.e. if a test fails, and for [`assert_agree`](crate::assert_agree).
    #[must_use]
    pub fn difference(mut self, signal: &str) -> Self {
        self.differences.insert(signal.into());
        self
    }

    /// Marks each time that `at` happens, and says what it means. The marker is tied to the event, so it moves with it when
    /// the recording changes.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__marker.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
    /// let (door, motor) = (rec.bool("door_closed"), rec.bool("motor"));
    /// for t in 0..30 {
    ///     rec.tick(t);
    ///     rec.set(door, t < 18);
    ///     rec.set(motor, (4..18).contains(&t));
    /// }
    ///
    /// let plot = Plot::all().marker("somebody opens the door", Edge::fall("door_closed"));
    /// assert_snapshot("marker", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// A short label is on the left, like the name of a signal. A longer one is below the mark. You can reword it at any time,
    /// because labels aren't compared.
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

    /// Measures the time from `from` to the next `to`, each time that it happens:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__ruler.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
    /// let (button, motor, temperature) =
    ///     (rec.bool("button"), rec.bool("motor"), rec.int::<u8>("temperature"));
    /// for t in 0..80 {
    ///     rec.tick(t);
    ///     rec.set(button, (5..8).contains(&t));
    ///     rec.set(motor, (9..50).contains(&t));
    ///     rec.set(temperature, if t < 50 { 40 + t as u8 } else { 140 - t as u8 });
    /// }
    ///
    /// let plot = Plot::all()
    ///     .ruler("response", Edge::rise("button"), Edge::rise("motor"))
    ///     .ruler("too hot", Edge::above("temperature", 75), Edge::below("temperature", 75));
    /// assert_snapshot("ruler", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// The time comes from the recording, so it is always right. If the recording doesn't say how long a tick is, the ruler
    /// counts ticks. A ruler between two signals is above all plots, and one for a single signal is below its plot.
    ///
    /// If the recording ends before `to` happens, the ruler is open at the end and says `at least 400 ms`. In the same way, it
    /// is open at the beginning if something was already going on when the recording started. If `from` happens again before
    /// `to`, the ruler starts there.
    ///
    /// As with a [marker](Self::marker), the label can be a whole sentence, and it isn't compared.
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

    /// A [`ruler`](Self::ruler) that counts in the time that `signal` says, such as the preset time `pt` of a timer. If it is
    /// exactly as long, it says `pt`. So you see what the system guarantees, whatever `pt` is:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__tp.svg"))]
    ///
    /// The code is in the example [TP](crate::examples::tp). The plot is:
    ///
    /// ```
    /// use wavesnap::{Edge, Plot};
    ///
    /// let plot = Plot::all()
    ///     .reference("et", "pt")
    ///     .ruler_in("pt", "pulse", Edge::rise("q"), Edge::fall("q"));
    /// ```
    ///
    /// Otherwise, it says how much more or less it is. Here, a [TON](crate::examples::ton) turns on one cycle too late:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__ruler_in.svg"))]
    ///
    /// The signal has to be recorded, as an int or real number with the unit `s`, `ms`, `us` or `ns`. A
    /// [`Duration`](std::time::Duration) gets such a unit by itself. If the signal changes, its value at the end of the ruler counts.
    /// A ruler that is open still says `at least 30 ms`.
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

    /// Also draws the signal `y` over the signal `x`, above all curves. It looks like an [`XyPlot`](crate::XyPlot), and all options of
    /// the plot are there as well: the curves below it say when something happens.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__plot_xy.svg"))]
    ///
    /// ```
    /// use wavesnap::{Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let (speed, torque) = (rec.real("speed", 0), rec.real("torque", 0));
    /// let limit = rec.real("limit", 0);
    /// let step = rec.enumeration("step", ["Accelerate", "Constant", "Brake"]);
    /// for t in 0..120_u32 {
    ///     let (name, load) = match t {
    ///         0..50 => ("Accelerate", 60.0),
    ///         50..70 => ("Constant", 20.0),
    ///         _ => ("Brake", -40.0),
    ///     };
    ///     let now = if t < 50 { 60 * t } else { (120 - t).min(50) * 60 };
    ///     rec.tick(t.into());
    ///     rec.set(speed, now.into());
    ///     rec.set(torque, load);
    ///     rec.set(limit, 100.0 - f64::from(now) / 100.0);
    ///     rec.set(step, name);
    /// }
    ///
    /// let plot = Plot::of(["step", "torque"]).reference("torque", "limit").xy("speed", "torque");
    /// assert_snapshot("plot_xy", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// The references and the range of both signals count there as well.
    ///
    /// If you call it several times, the XY plots are next to each other, as far as there is room. So you can see the way of a
    /// gantry from above and from the side: `.xy("x", "y").xy("x", "z")`.
    #[must_use]
    pub fn xy(mut self, x: &str, y: &str) -> Self {
        self.paths.push((x.into(), y.into()));
        self
    }

    /// Checks that each option is for a signal that it shows. Otherwise, nothing would happen, and nobody would know why.
    fn check_shown(&self, recording: &Recording) -> Result<(), String> {
        let in_order = self.paths(recording);
        let on_paths = self.paths.iter().flat_map(|(x, y)| [&**x, &**y]);
        let shown: HashSet<&str> = in_order
            .iter()
            .map(String::as_str)
            .chain(on_paths)
            .collect();
        let options = (self.scale.keys().map(|signal| ("a scale", signal)))
            .chain(self.range.keys().map(|signal| ("a range", signal)))
            .chain(
                self.interpolation
                    .keys()
                    .map(|signal| ("an interpolation", signal)),
            )
            .chain(
                self.differences
                    .iter()
                    .map(|signal| ("a difference", signal)),
            )
            .chain(
                self.references
                    .iter()
                    .map(|(_, signal)| ("a reference", signal)),
            )
            .chain(
                self.bits
                    .keys()
                    .map(|signal| ("a row for its bits", signal)),
            );
        for (what, signal) in options {
            if !shown.contains(&**signal) {
                return Err(format!(
                    "`{signal}` isn't in this plot, so it can't have {what}"
                ));
            }
        }
        let mut taken: HashSet<&str> = HashSet::new();
        for names in &self.shared {
            for name in names {
                if !in_order.iter().any(|path| selects(name, path)) {
                    return Err(format!(
                        "`{name}` isn't in this plot, so it can't be together with others"
                    ));
                }
            }
            let is_in = |path: &&String| names.iter().any(|name| selects(name, path));
            let signals: Vec<&String> = in_order.iter().filter(is_in).collect();
            if let [only] = signals[..] {
                return Err(format!(
                    "`{only}` is alone, but `together` needs at least two signals"
                ));
            }
            if let Some(twice) = signals.into_iter().find(|signal| !taken.insert(signal)) {
                return Err(format!("`{twice}` can't be on two axes"));
            }
        }
        for name in self.levels.keys() {
            if !shown.iter().any(|path| selects(name, path)) {
                return Err(format!(
                    "`{name}` isn't in this plot, so it can't have levels"
                ));
            }
        }
        Ok(())
    }

    /// The paths of the signals it shows, in its order, each once.
    fn paths(&self, recording: &Recording) -> Vec<String> {
        match &self.signals {
            Some(names) => recording.expand(names),
            // That one is along the x-axis already.
            None => (recording.ids().filter(|id| Some(*id) != recording.over()))
                .map(|id| recording.decl(id).path.to_string())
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
            if let Some([low, high]) = self.range.get(path.as_str()) {
                curve = curve.range(*low, *high);
            }
            if let Some(interpolation) = self.interpolation.get(path.as_str()) {
                curve = curve.interpolation(*interpolation);
            }
            if self.differences.contains(path.as_str()) {
                curve = curve.difference();
            }
            // Of several groups, the one that is nearest to the signal.
            let levels = self.levels.iter().filter(|(name, _)| selects(name, path));
            if let Some((_, states)) = levels.max_by_key(|(name, _)| name.len()) {
                curve = curve.levels(states);
            }
            let axis =
                (self.shared.iter()).find(|names| names.iter().any(|name| selects(name, path)));
            let first = axis.and_then(|names| {
                let mut shown = paths.iter();
                shown.find(|path| names.iter().any(|name| selects(name, path)))
            });
            if let Some(first) = first.filter(|first| *first != path) {
                curve = curve.together_with(first);
            }
            if let Some(bits) = self.bits.get(path.as_str()) {
                curve = curve.bits(bits.iter().map(|(bit, name)| (*bit, name)));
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
        for (x, y) in &self.paths {
            let mut path = row.xy(x, y);
            for (reference, _) in self.references.iter().filter(|(_, target)| target == y) {
                path = path.reference(x, reference);
            }
            if let Some([low, high]) = self.range.get(x) {
                path = path.range_x(*low, *high);
            }
            if let Some([low, high]) = self.range.get(y) {
                path.range_y(*low, *high);
            }
        }
        let paths: HashSet<&str> = paths.iter().map(String::as_str).collect();
        for (i, message) in section.messages() {
            if paths.contains(&*message.to) {
                row.arrow(i);
            }
        }
        row.annotations(&self.annotations);
    }

    fn check(&self, recording: &Recording) -> Result<(), String> {
        check_names(recording, self.signals.iter().flatten())?;
        for path in self.scale.keys() {
            number(recording, "scale", path)?;
        }
        for (path, range) in &self.range {
            check_range(recording, path, *range)?;
        }
        for path in &self.differences {
            number(recording, "difference", path)?;
        }
        for path in self.interpolation.keys() {
            number(recording, "interpolation", path)?;
        }
        for (reference, target) in &self.references {
            number(recording, "reference", reference)?;
            number(recording, "reference", target)?;
            if reference == target {
                return Err(format!("`{target}` can't be a reference for itself"));
            }
        }
        self.check_shown(recording)
    }
}

#[track_caller]
pub(crate) fn valid_range(low: f64, high: f64) -> [f64; 2] {
    let is_valid = low < high && low.is_finite() && high.is_finite();
    assert!(
        is_valid,
        "wavesnap: a range goes from a smaller to a larger number, got {low} to {high}"
    );
    [low, high]
}

/// Checks that the y-axis of this number can have such a range.
pub(crate) fn check_range(
    recording: &Recording,
    path: &str,
    range @ [low, high]: [f64; 2],
) -> Result<(), String> {
    number(recording, "range", path)?;
    let decimals = kind(recording, path)?.decimals().unwrap_or(0);
    match range.map(|end| quantize(end, decimals)) {
        [Ok(low), Ok(high)] if low < high => Ok(()),
        [Ok(_), Ok(_)] => Err(format!(
            "the range from {low} to {high} is too small for `{path}`, which has {decimals} decimal places"
        )),
        _ => Err(format!(
            "the range from {low:e} to {high:e} is too large for `{path}`"
        )),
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
    fn a_range_fits_the_signal() {
        let check = |low, high| {
            let view = View::of(Plot::all().range("pump.level", low, high));
            view.check(&recording())
        };
        assert_eq!(check(0.0, 9.0), Ok(()));
        assert_eq!(
            check(0.0, 1e300).unwrap_err(),
            "the range from 0e0 to 1e300 is too large for `pump.level`"
        );
        assert_eq!(
            check(0.0, 0.1).unwrap_err(),
            "the range from 0 to 0.1 is too small for `pump.level`, which has 0 decimal places"
        );
    }

    #[test]
    fn options_are_for_signals_in_the_plot() {
        let mut rec = Recorder::new(Timebase::ticks());
        for path in ["speed", "setpoint", "torque"] {
            rec.int::<u8>(path);
        }
        let recording = rec.finish();
        let check = |plot: Plot| View::of(plot).check(&recording);
        let speed = || Plot::of(["speed"]);
        assert_eq!(check(speed().reference("speed", "setpoint")), Ok(()));
        // The other way round, one would see nothing of it.
        assert_eq!(
            check(speed().reference("setpoint", "speed")).unwrap_err(),
            "`setpoint` isn't in this plot, so it can't have a reference"
        );
        assert_eq!(
            check(speed().reference("speed", "speed")).unwrap_err(),
            "`speed` can't be a reference for itself"
        );
        assert!(check(speed().range("torque", 0.0, 9.0)).is_err());
        let path = speed().xy("speed", "torque");
        assert_eq!(check(path.range("torque", 0.0, 9.0)), Ok(()));
    }

    #[test]
    fn levels_need_states() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("pump");
        rec.enumeration("a.state", ["Off", "On", "Fault"]);
        rec.text("a.step");
        rec.int::<u8>("speed");
        let recording = rec.finish();
        let check = |plot: Plot| View::of(plot).check(&recording);
        let all = Plot::all;
        assert_eq!(check(all().levels("a.state", ["Off", "On"])), Ok(()));
        assert_eq!(check(all().levels("a.step", ["any", "text"])), Ok(()));
        assert_eq!(
            check(all().levels("a.state", ["Off", "Run"])).unwrap_err(),
            "`a.state` has no state `Run`"
        );
        assert_eq!(
            check(all().levels("speed", ["Off", "On"])).unwrap_err(),
            "levels need a bool, an enum or a text, `speed` is int"
        );
        // A signal that is on at 0 can have them the other way round.
        assert_eq!(check(all().levels("pump", ["0", "1"])), Ok(()));
        assert_eq!(check(all().levels("pump", ["1", "0"])), Ok(()));
        assert_eq!(
            check(all().levels("pump", ["false", "true"])).unwrap_err(),
            "`pump` has no state `false`, a bool has `0` and `1`"
        );
        assert_eq!(
            check(Plot::of(["speed"]).levels("a", ["Off", "On"])).unwrap_err(),
            "`a` isn't in this plot, so it can't have levels"
        );
    }

    #[test]
    fn a_reference_has_no_stems() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (a, limit) = (rec.int::<u8>("a"), rec.int::<u8>("limit"));
        rec.set(a, 1);
        rec.set(limit, 2);
        let recording = rec.finish();
        let stems = |signal| {
            let plot = Plot::all().reference("a", "limit");
            View::of(plot.interpolation(signal, Interpolation::Stem)).check(&recording)
        };
        assert_eq!(stems("a"), Ok(()));
        assert_eq!(
            stems("limit").unwrap_err(),
            "`limit` is a reference, so it can't have stems"
        );
    }

    #[test]
    fn bits_need_an_int() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (word, on) = (rec.int::<u8>("word"), rec.bool("on"));
        rec.set(word, 1);
        rec.set(on, true);
        let recording = rec.finish();
        let check = |plot: Plot| View::of(plot).check(&recording);
        assert_eq!(
            check(Plot::all().bits("word", [(7, "a"), (0, "b")])),
            Ok(())
        );
        assert_eq!(
            check(Plot::all().bits("word", [(8, "a")])).unwrap_err(),
            "there is no bit 8, `word` has only 8 bits"
        );
        assert_eq!(
            check(Plot::all().bits("on", [(0, "a")])).unwrap_err(),
            "bits need an int signal, `on` is bool"
        );
        assert_eq!(
            check(Plot::of(["on"]).bits("word", [(0, "a")])).unwrap_err(),
            "`word` isn't in this plot, so it can't have a row for its bits"
        );
    }

    #[test]
    #[should_panic(expected = "wavesnap: bit 3 can't have two names")]
    fn a_bit_with_two_names() {
        let _ = Plot::all().bits("word", [(3, "a"), (3, "b")]);
    }

    #[test]
    #[should_panic(expected = "wavesnap: levels need 2 to 5 states, got 1")]
    fn one_level() {
        let _ = Plot::all().levels("a", ["Off"]);
    }

    #[test]
    #[should_panic(expected = "wavesnap: `On` can't have two levels")]
    fn a_state_with_two_levels() {
        let _ = Plot::all().levels("a", ["On", "Off", "On"]);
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
            curves.look("limit").is_linear()
        };
        assert!(linear(Plot::of(["level"]).reference("level", "limit")));
        assert!(linear(Plot::all().reference("level", "limit")));
        assert!(!linear(
            Plot::of([] as [&str; 0]).reference("level", "limit")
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
        let text = |draw| check(Output::Table, draw);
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
            text(|row| row.ruler("r", Edge::rise("pump.on"), Edge::fall("state"))).unwrap_err(),
            "`r`: rise and fall need a bool signal, `state` is enum"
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
                row.ruler("r", Edge::rise("pump.on"), Edge::fall("pump.on"));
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
        let named = |path, bit| view().name_bits(path, [(bit, "b")]).check(&w);
        assert_eq!(named("position", 0), Ok(()));
        assert_eq!(named("open.position", 0), Ok(()));
        assert_eq!(
            named("position", 63).unwrap_err(),
            "there is no bit 63, `position` has only 8 bits"
        );
        assert_eq!(
            named("ramp.up", 0).unwrap_err(),
            "bits need an int signal, `ramp.up` is real"
        );
        // Fields can have a radix as well.
        assert_eq!(view().radix("position", Radix::Hex).check(&w), Ok(()));
        assert_eq!(view().radix("open.position", Radix::Hex).check(&w), Ok(()));
        assert_eq!(
            error(view().radix("ramp.up", Radix::Hex)),
            "radix needs an int signal, `ramp.up` is real"
        );
        assert_eq!(
            error(View::of(crate::SequenceDiagram::of(["plc", "pump"]))),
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
            error(View::of(plot().reference("pump.on", "pump.level"))),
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
            .range("pump.level", 0.0, 9.0)
            .marker("m", Edge::becomes("state", "never seen"));
        assert_eq!(View::of(fits).check(&recording()), Ok(()));
    }

    #[test]
    #[should_panic(expected = "wavesnap: title \"two\\nlines\" contains control characters")]
    fn titles_are_one_line() {
        let _ = View::default().title("two\nlines");
    }
}
