//! Sampling whole state structs.
//!
//! Instead of declaring every signal and setting it by hand, describe once how a state struct maps
//! to signals, then sample it every tick. The mapping lives in test code; production types need no
//! trait impls, attributes or dependencies.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::panic::Location;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use super::{Recorder, one_line};
use crate::register::Register;
use crate::signal::{Kind, SignalDecl, SignalId, SignalPath};
use crate::value::{Value, quantize};

/// Reads the fields of a struct and records them as signals. You get one from [`Recorder::sample_with`].
///
/// Most of the time, you use it through the [`sample!`](crate::sample!) macro. Without the macro, it looks like this:
///
/// ```
/// use wavesnap::record::Sampler;
/// use wavesnap::{Recorder, Timebase};
///
/// #[derive(Debug)]
/// enum State { Idle, Run }
/// struct Motor { on: bool, current: f64 }
/// struct Pump { motor: Motor, level: u8, state: State }
///
/// fn sample_motor(s: &mut Sampler, motor: &Motor) {
///     s.field("on", motor.on);
///     s.field("current", motor.current).prec(1).unit("A");
/// }
///
/// fn sample_pump(s: &mut Sampler, pump: &Pump) {
///     s.field("level", pump.level);
///     s.debug("state", &pump.state);
///     s.nest_with("motor", &pump.motor, sample_motor);
/// }
///
/// let motor = Motor { on: false, current: 0.0 };
/// let mut pump = Pump { motor, level: 10, state: State::Idle };
/// let mut rec = Recorder::new(Timebase::ticks());
/// for t in 0..4 {
///     if t == 2 {
///         pump.state = State::Run;
///         pump.motor = Motor { on: true, current: 3.2 };
///     }
///     rec.tick(t);
///     rec.sample_with("pump", &pump, sample_pump);
/// }
/// let recording = rec.finish();
///
/// let names: Vec<_> = recording.signals().iter().map(|d| d.path.to_string()).collect();
/// assert_eq!(names, ["pump.level", "pump.state", "pump.motor.on", "pump.motor.current"]);
/// ```
///
/// - [`field`](Self::field) is for numbers, bools, texts, times, and lists of them.
/// - [`debug`](Self::debug) and [`label`](Self::label) are for enums.
/// - [`nest_with`](Self::nest_with) and [`nest`](Self::nest) are for structs in structs.
///
/// A signal is declared when it is sampled for the first time.
///
/// Sampling is fast if you sample the fields in the same order in every cycle.
pub struct Sampler<'r> {
    rec: &'r mut Recorder,
    state: SamplerState,
    path: String,
    pos: usize,
}

/// What a sampler remembers between ticks, per `sample_with` prefix.
#[derive(Default)]
pub(super) struct SamplerState {
    /// Resolved signals by visit position.
    slots: Vec<Slot>,
    /// Longest length seen per sequence path, to mark vanished elements `Undefined`.
    lens: HashMap<String, usize>,
    /// Reused buffer for formatting labels.
    scratch: String,
}

struct Slot {
    path: String,
    id: SignalId,
    /// Last label written through this slot and its variant index, to skip looking it up.
    label: Option<(String, u32)>,
}

/// Options set on a [`Field`] guard. Applied when the signal is declared, the tolerance at each sample.
#[doc(hidden)]
#[derive(Default, Clone)]
pub struct Opts {
    prec: Option<u8>,
    unit: Option<Box<str>>,
    tolerance: Option<f64>,
    percent: Option<f64>,
    hold: bool,
    register: Option<Register>,
}

fn fail_at(location: &Location<'_>, msg: impl fmt::Display) -> ! {
    panic!("wavesnap: {msg} (at {location})")
}

impl Recorder {
    /// Records the fields of `value` at the current tick. Call it once per cycle, after [`tick`](Self::tick).
    ///
    /// `f` says which fields, usually with the [`sample!`](crate::sample!) macro. The names of the signals start with `prefix`,
    /// such as `valve.open`. With an empty prefix, they are only the names of the fields.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase, sample};
    ///
    /// struct Valve { open: bool }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("valve", &Valve { open: true }, |s, valve| sample!(s, valve => { open }));
    /// let recording = rec.finish();
    /// let open = recording.lookup("valve.open").unwrap();
    /// assert_eq!(recording.value_at(open, Tick(0)), &Value::Bool(true));
    /// ```
    ///
    /// # Panics
    /// If `prefix` isn't a valid name, or if `f` makes a mistake, such as a number with decimals without
    /// [`prec`](Field::prec).
    #[track_caller]
    pub fn sample_with<T: ?Sized>(
        &mut self,
        prefix: &str,
        value: &T,
        f: impl FnOnce(&mut Sampler<'_>, &T),
    ) {
        if !prefix.is_empty()
            && let Err(e) = SignalPath::new(prefix)
        {
            super::fail(format_args!("invalid sample prefix {prefix:?}: {e}"));
        }
        let state = self
            .samplers
            .get_mut(prefix)
            .map(std::mem::take)
            .unwrap_or_default();
        let mut sampler = Sampler {
            rec: self,
            state,
            path: prefix.to_owned(),
            pos: 0,
        };
        f(&mut sampler, value);
        let state = sampler.state;
        match self.samplers.get_mut(prefix) {
            Some(slot) => *slot = state,
            None => {
                self.samplers.insert(prefix.to_owned(), state);
            }
        }
    }
}

impl<'r> Sampler<'r> {
    /// Records a field. Its type in Rust decides what kind of signal it is, see [`SampleValue`]. You can add the decimal
    /// places, the unit and a tolerance:
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::record::Sampler;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// struct Tank {
    ///     level: u8,
    ///     pressure: f64,
    ///     setpoint: Option<f64>,
    ///     valves: [bool; 2],
    ///     note: String,
    /// }
    ///
    /// fn sample_tank(s: &mut Sampler, tank: &Tank) {
    ///     s.field("level", tank.level);
    ///     s.field("pressure", tank.pressure).prec(2).unit("bar"); // decimals need `prec`
    ///     s.field("setpoint", tank.setpoint).prec(1);             // `None` is undefined
    ///     s.field("valves", &tank.valves);                        // valves.0 and valves.1
    ///     s.field("note", &tank.note);
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let tank = Tank {
    ///     level: 7,
    ///     pressure: 1.5,
    ///     setpoint: None,
    ///     valves: [true, false],
    ///     note: "ok".into(),
    /// };
    /// rec.sample_with("tank", &tank, sample_tank);
    /// let recording = rec.finish();
    ///
    /// let value = |name| recording.value_at(recording.lookup(name).unwrap(), Tick(0)).clone();
    /// assert_eq!(value("tank.level"), Value::Int(7));
    /// assert_eq!(value("tank.pressure"), Value::Real(150));
    /// assert_eq!(value("tank.setpoint"), Value::Undefined);
    /// assert_eq!(value("tank.valves.1"), Value::Bool(false));
    /// assert_eq!(value("tank.note"), Value::Text("ok".into()));
    /// ```
    ///
    /// # Panics
    /// If a number with decimals has no `prec`, if the name isn't valid, if an option doesn't fit (such as a tolerance for a
    /// bool), or if the field had another type before.
    #[track_caller]
    pub fn field<'s, V: SampleValue>(&'s mut self, name: &'s str, value: V) -> Field<'s, 'r, V> {
        Field {
            sampler: self,
            name,
            value: Some(value),
            opts: Opts::default(),
            location: Location::caller(),
        }
    }

    /// Records an enum, or anything else that has states, with the names from `Display`.
    ///
    /// ```
    /// use std::fmt;
    /// use wavesnap::data::Kind;
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// enum Mode { Auto, Manual }
    /// impl fmt::Display for Mode {
    ///     fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    ///         f.write_str(match self { Mode::Auto => "automatic", Mode::Manual => "by hand" })
    ///     }
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("", &Mode::Manual, |s, mode| s.label("mode", mode));
    /// let recording = rec.finish();
    /// let mode = recording.lookup("mode").unwrap();
    /// assert_eq!(recording.decl(mode).kind, Kind::Enum { variants: vec!["by hand".into()] });
    /// ```
    ///
    /// # Panics
    /// If the text is empty, if the name isn't valid, or if the field had another type before.
    #[track_caller]
    pub fn label(&mut self, name: &str, value: impl fmt::Display) {
        let location = Location::caller();
        let mut scratch = std::mem::take(&mut self.state.scratch);
        scratch.clear();
        write!(scratch, "{value}").expect("writing to a String can't fail");
        self.labeled(name, &scratch, location);
        self.state.scratch = scratch;
    }

    /// Records an enum with the names from `Debug`, which most enums derive. If a variant has a value, each value is a state of
    /// its own, such as `Fault(3)`.
    ///
    /// ```
    /// use wavesnap::data::Kind;
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// #[derive(Debug)]
    /// enum State { Idle, Fault(u8) }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// for (t, state) in [State::Idle, State::Fault(3)].iter().enumerate() {
    ///     rec.tick(t as u64);
    ///     rec.sample_with("", state, |s, state| s.debug("state", state));
    /// }
    /// let recording = rec.finish();
    ///
    /// let state = recording.lookup("state").unwrap();
    /// let variants = vec!["Idle".into(), "Fault(3)".into()];
    /// assert_eq!(recording.decl(state).kind, Kind::Enum { variants });
    /// ```
    ///
    /// # Panics
    /// As for [`label`](Self::label).
    #[track_caller]
    pub fn debug(&mut self, name: &str, value: impl fmt::Debug) {
        let location = Location::caller();
        let mut scratch = std::mem::take(&mut self.state.scratch);
        scratch.clear();
        write!(scratch, "{value:?}").expect("writing to a String can't fail");
        self.labeled(name, &scratch, location);
        self.state.scratch = scratch;
    }

    /// Puts signals into a group, even if they aren't in a struct of their own. This one is called `pump.motor.on`:
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// struct Pump { motor_on: bool }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("pump", &Pump { motor_on: true }, |s, pump| {
    ///     s.nest("motor", |s| {
    ///         s.field("on", pump.motor_on);
    ///     });
    /// });
    /// assert!(rec.finish().lookup("pump.motor.on").is_some());
    /// ```
    pub fn nest(&mut self, name: &str, f: impl FnOnce(&mut Self)) {
        let len = self.push(name);
        f(self);
        self.path.truncate(len);
    }

    /// Records a struct inside a struct as a group. Its function can be the same wherever the struct is used:
    ///
    /// ```
    /// use wavesnap::record::Sampler;
    /// use wavesnap::{Recorder, Timebase, sample};
    ///
    /// struct Motor { on: bool }
    /// struct Pump { motor: Motor }
    ///
    /// fn sample_motor(s: &mut Sampler, motor: &Motor) {
    ///     sample!(s, motor => { on });
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let pump = Pump { motor: Motor { on: true } };
    /// rec.sample_with("pump", &pump, |s, pump| s.nest_with("motor", &pump.motor, sample_motor));
    /// assert!(rec.finish().lookup("pump.motor.on").is_some());
    /// ```
    pub fn nest_with<T: ?Sized>(&mut self, name: &str, value: &T, f: impl FnOnce(&mut Self, &T)) {
        let len = self.push(name);
        f(self, value);
        self.path.truncate(len);
    }

    /// Appends a path segment; returns the length to truncate back to.
    fn push(&mut self, segment: impl fmt::Display) -> usize {
        let len = self.path.len();
        if !self.path.is_empty() {
            self.path.push('.');
        }
        write!(self.path, "{segment}").expect("writing to a String can't fail");
        len
    }

    /// The slot for the signal at the current path: cached by visit position, else looked up,
    /// else declared with `kind()` and `opts`.
    fn resolve(
        &mut self,
        kind: impl FnOnce() -> Result<Kind, String>,
        opts: &Opts,
        location: &Location<'_>,
    ) -> usize {
        let pos = self.slot(kind, opts, location);
        if let Some(tolerance) = opts.tolerance {
            let id = self.state.slots[pos].id;
            (self.rec.apply_tolerance(id, tolerance)).unwrap_or_else(|e| fail_at(location, e));
        }
        if let Some(percent) = opts.percent {
            let id = self.state.slots[pos].id;
            (self.rec.apply_tolerance_percent(id, percent))
                .unwrap_or_else(|e| fail_at(location, e));
        }
        if let Some(register) = &opts.register {
            let id = self.state.slots[pos].id;
            let known = self.rec.builder.decl(id).map(|decl| &decl.register);
            if known != Ok(&opts.register) {
                (self.rec.builder.set_register(id, register))
                    .unwrap_or_else(|e| fail_at(location, e));
            }
        }
        if opts.hold {
            let id = self.state.slots[pos].id;
            if let Err(e) = self.rec.hold_id(id) {
                fail_at(location, e);
            }
        }
        pos
    }

    /// The next slot. Declares its signal if it is new.
    fn slot(
        &mut self,
        kind: impl FnOnce() -> Result<Kind, String>,
        opts: &Opts,
        location: &Location<'_>,
    ) -> usize {
        let pos = self.pos;
        self.pos += 1;
        if self
            .state
            .slots
            .get(pos)
            .is_some_and(|s| s.path == self.path)
        {
            return pos;
        }
        let id = if let Some(id) = self.rec.builder.lookup(&self.path) {
            id
        } else {
            let path = SignalPath::new(&self.path).unwrap_or_else(|e| {
                fail_at(
                    location,
                    format_args!("invalid signal path {:?}: {e}", self.path),
                )
            });
            let kind = kind().unwrap_or_else(|e| fail_at(location, e));
            let mut decl = SignalDecl::new(path, kind);
            decl.unit.clone_from(&opts.unit);
            self.rec
                .builder
                .declare(decl)
                .unwrap_or_else(|e| fail_at(location, e))
        };
        let slot = Slot {
            path: self.path.clone(),
            id,
            label: None,
        };
        if pos < self.state.slots.len() {
            self.state.slots[pos] = slot;
        } else {
            self.state.slots.push(slot);
        }
        pos
    }

    fn put(&mut self, pos: usize, value: Value, location: &Location<'_>) {
        let id = self.state.slots[pos].id;
        if let Err(e) = self.rec.builder.set(id, value) {
            fail_at(location, format_args!("{e} at {}", self.rec.now()));
        }
    }

    fn labeled(&mut self, name: &str, label: &str, location: &Location<'_>) {
        let len = self.push(name);
        let pos = self.resolve(
            || {
                Ok(Kind::Enum {
                    variants: Vec::new(),
                })
            },
            &Opts::default(),
            location,
        );
        let cached = match &self.state.slots[pos].label {
            Some((last, index)) if last == label => Some(*index),
            _ => None,
        };
        let index = cached.unwrap_or_else(|| {
            let id = self.state.slots[pos].id;
            let index = self
                .rec
                .builder
                .intern_variant(id, label)
                .unwrap_or_else(|e| fail_at(location, e));
            self.state.slots[pos].label = Some((label.to_owned(), index));
            index
        });
        // Also if the label is the same as last time: the signal may have been set elsewhere.
        self.put(pos, Value::Enum(index), location);
        self.path.truncate(len);
    }
}

impl fmt::Debug for Sampler<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sampler")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// A field that you are recording with [`Sampler::field`]. Here you add its options, one after the other:
///
/// ```
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// rec.sample_with("", &1.25, |s, pressure| {
///     s.field("pressure", *pressure).prec(2).unit("bar").tolerance(0.05);
/// });
/// ```
///
/// `prec` and `unit` count when the field is recorded for the first time. The tolerance can be different in every cycle.
pub struct Field<'s, 'r, V: SampleValue> {
    sampler: &'s mut Sampler<'r>,
    name: &'s str,
    value: Option<V>,
    opts: Opts,
    location: &'static Location<'static>,
}

impl<V: SampleValue> Field<'_, '_, V> {
    /// Sets the number of decimal places, at most 9. An `f32` or `f64` needs it. The values are rounded before they are compared.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn prec(mut self, prec: u8) -> Self {
        self.opts.prec = Some(prec);
        self
    }

    /// Sets the unit. A [`Duration`] is converted to it.
    ///
    /// # Panics
    /// If `unit` contains control characters, or if the unit of a [`Duration`] isn't `s`, `ms`, `us` or `ns`.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    #[track_caller]
    pub fn unit(mut self, unit: &str) -> Self {
        if let Err(e) = one_line("unit", unit) {
            fail_at(Location::caller(), e);
        }
        self.opts.unit = Some(unit.into());
        self
    }

    /// Says what the bits of a whole number mean, see [`Register`]. This also works for a field of a message:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__states.svg"))]
    ///
    /// ```
    /// use wavesnap::{Recorder, Register, SequenceDiagram, Timebase, View, assert_snapshot};
    ///
    /// let status = Register::new().bit(3, "fault").states("state", [
    ///     (0x6F, 0x23, "Switched on"),
    ///     (0x6F, 0x27, "Operation enabled"),
    ///     (0x4F, 0x08, "Fault"),
    /// ]);
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// for (i, word) in (0..).zip([0x0233_u16, 0x0237, 0x1237, 0x0218]) {
    ///     rec.tick(i * 10);
    ///     rec.message_with("drive", "plc", "pdo", &word, |s, word| {
    ///         s.field("status", *word).bits(&status);
    ///     });
    /// }
    ///
    /// let sequence = SequenceDiagram::all().explain_states("pdo.status.state");
    /// assert_snapshot("states", &rec.finish(), &View::of(sequence));
    /// ```
    ///
    /// # Panics
    /// If the value isn't a whole number, if it has fewer bits than the register, or if it has a tolerance.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value"
    )]
    pub fn bits(mut self, register: &Register) -> Self {
        self.opts.register = Some(register.clone());
        self
    }

    /// Allows the value to differ from the accepted one, by at most `tolerance` in both directions. You can see what that looks
    /// like at [`Recorder::tolerance`].
    ///
    /// It can depend on the state of your system. This tank may differ more while it is filling:
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, sample};
    ///
    /// struct Tank { filling: bool, level: f64 }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let tanks = [Tank { filling: true, level: 3.1 }, Tank { filling: false, level: 4.0 }];
    /// for (t, tank) in tanks.iter().enumerate() {
    ///     rec.tick(t as u64);
    ///     rec.sample_with("tank", tank, |s, tank| {
    ///         let tolerance = if tank.filling { 0.5 } else { 0.1 };
    ///         sample!(s, tank => { filling, level: prec(1).tolerance(tolerance) });
    ///     });
    /// }
    /// let recording = rec.finish();
    /// let tolerance = &recording.decl(recording.lookup("tank.level").unwrap()).tolerance;
    /// // In units of the last decimal place.
    /// assert_eq!((tolerance.at(Tick(0)).units, tolerance.at(Tick(1)).units), (5, 1));
    /// ```
    ///
    /// In this case, also record what the tolerance depends on, like `filling` here. Otherwise nobody notices if the tank is
    /// filling for too long, and the larger tolerance with it.
    ///
    /// The tolerance can't have more decimal places than the value. For a whole number, it has to be a whole number too.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn tolerance(mut self, tolerance: impl Into<f64>) -> Self {
        self.opts.tolerance = Some(tolerance.into());
        self
    }

    /// Allows the value to differ by a percentage of the expected one, as in [`Recorder::tolerance_percent`]. With a
    /// [`tolerance`](Self::tolerance) as well, the one that allows more counts.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn tolerance_percent(mut self, percent: impl Into<f64>) -> Self {
        self.opts.percent = Some(percent.into());
        self
    }

    /// Says that a number with decimals jumps from one value to the next, as in
    /// [`Recorder::hold`](crate::Recorder::hold).
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value"
    )]
    pub fn hold(mut self) -> Self {
        self.opts.hold = true;
        self
    }
}

impl<V: SampleValue> Drop for Field<'_, '_, V> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let Some(value) = self.value.take() else {
            return;
        };
        let len = self.sampler.push(self.name);
        value.write(&mut Writer {
            sampler: self.sampler,
            opts: &self.opts,
            location: self.location,
        });
        self.sampler.path.truncate(len);
    }
}

impl<V: SampleValue> fmt::Debug for Field<'_, '_, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Field")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Writes one value at the sampler's current path. Implementation detail of [`SampleValue`].
#[doc(hidden)]
pub struct Writer<'a, 'r> {
    sampler: &'a mut Sampler<'r>,
    opts: &'a Opts,
    location: &'static Location<'static>,
}

impl Writer<'_, '_> {
    fn scalar(&mut self, kind: impl FnOnce() -> Result<Kind, String>, value: Value) {
        let pos = self.sampler.resolve(kind, self.opts, self.location);
        self.sampler.put(pos, value, self.location);
    }

    fn bool(&mut self, v: Option<bool>) {
        self.scalar(|| Ok(Kind::Bool), v.map_or(Value::Undefined, Value::Bool));
    }

    fn int(&mut self, v: Option<i128>, signed: bool, bits: u8) {
        self.scalar(
            || Ok(Kind::Int { signed, bits }),
            v.map_or(Value::Undefined, Value::Int),
        );
    }

    fn text(&mut self, v: Option<&str>) {
        self.scalar(
            || Ok(Kind::Text),
            v.map_or(Value::Undefined, |s| Value::Text(s.into())),
        );
    }

    fn real(&mut self, v: Option<f64>) {
        let opts = self.opts;
        let id = self.fixed(
            opts,
            v.map(|x| {
                move |prec, decl: &SignalDecl| {
                    quantize(x, prec).map_err(|e| format!("signal `{}`: {x}: {e}", decl.path))
                }
            }),
        );
        if let Some(x) = v {
            self.sampler.rec.keep_exact(id, x);
        }
    }

    /// A duration as a real in the field's unit and precision. Without precision, it is recorded
    /// in nanoseconds, and [`Recorder::finish`] picks the precision, and the unit if there is none.
    /// Exact: computed from the nanoseconds, rounded half to even.
    fn duration(&mut self, v: Option<Duration>) {
        let mut opts = self.opts.clone();
        let unit = opts.unit.take();
        let nanos_per_unit = unit.as_deref().map_or(Ok(NANOS_PER_SEC), |unit| {
            nanos_per(unit).ok_or_else(|| no_time_unit(&self.sampler.path, unit))
        });
        let nanos_per_unit = nanos_per_unit.unwrap_or_else(|e| fail_at(self.location, e));
        let deferred = opts.prec.is_none();
        if deferred {
            opts.prec = Some(9);
            opts.unit = Some("s".into());
            #[allow(
                clippy::cast_precision_loss,
                reason = "powers of ten up to 10^9 are exact"
            )]
            let units_per_sec = (NANOS_PER_SEC / nanos_per_unit) as f64;
            opts.tolerance = opts.tolerance.map(|t| t / units_per_sec);
        } else {
            opts.unit = Some(unit.clone().unwrap_or_else(|| "s".into()));
        }
        let id = self.fixed(
            &opts,
            v.map(|d| {
                move |prec, decl: &SignalDecl| {
                    // The declared unit: options count on the first sample only.
                    let unit = decl.unit.as_deref().unwrap_or("s");
                    let nanos = nanos_per(unit).ok_or_else(|| no_time_unit(&decl.path, unit))?;
                    duration_fixed(d, nanos, prec)
                        .ok_or_else(|| format!("signal `{}`: {d:?} is too long", decl.path))
                }
            }),
        );
        let rec = &mut *self.sampler.rec;
        let in_nanos = rec
            .builder
            .decl(id)
            .is_ok_and(|d| d.kind == Kind::Real { prec: 9 } && d.unit.as_deref() == Some("s"));
        if deferred && in_nanos {
            rec.durations.entry(id).or_insert(unit);
        }
    }

    /// A real value: declares the signal with `opts.prec` if new, then stores what `convert`
    /// makes of the signal's precision (`None`: undefined). Returns the signal.
    fn fixed(
        &mut self,
        opts: &Opts,
        convert: Option<impl FnOnce(u8, &SignalDecl) -> Result<i64, String>>,
    ) -> SignalId {
        let prec = opts.prec;
        let pos = self.sampler.resolve(
            || {
                prec.map(|prec| Kind::Real { prec })
                    .ok_or_else(|| "a real field needs .prec(n) on its first sample".to_owned())
            },
            opts,
            self.location,
        );
        let value = match convert {
            None => Value::Undefined,
            Some(convert) => {
                let id = self.sampler.state.slots[pos].id;
                let decl = self
                    .sampler
                    .rec
                    .builder
                    .decl(id)
                    .expect("resolved id exists");
                let Kind::Real { prec } = decl.kind else {
                    fail_at(
                        self.location,
                        format_args!("signal `{}` is not real", decl.path),
                    );
                };
                match convert(prec, decl) {
                    Ok(q) => Value::Real(q),
                    Err(e) => fail_at(self.location, e),
                }
            }
        };
        self.sampler.put(pos, value, self.location);
        self.sampler.state.slots[pos].id
    }

    fn element(&mut self, index: usize, f: impl FnOnce(&mut Self)) {
        let len = self.sampler.push(index);
        f(self);
        self.sampler.path.truncate(len);
    }

    /// Elements `0..len`, then `Undefined` for elements seen before but gone now.
    fn seq<T: SampleValue>(&mut self, items: &[T]) {
        for (i, item) in items.iter().enumerate() {
            self.element(i, |w| item.write(w));
        }
        let seen = self
            .sampler
            .state
            .lens
            .get(&self.sampler.path)
            .copied()
            .unwrap_or(0);
        for i in items.len()..seen {
            self.element(i, T::write_undefined);
        }
        if items.len() > seen {
            let path = self.sampler.path.clone();
            self.sampler.state.lens.insert(path, items.len());
        }
    }

    fn seq_undefined<T: SampleValue>(&mut self) {
        let seen = self
            .sampler
            .state
            .lens
            .get(&self.sampler.path)
            .copied()
            .unwrap_or(0);
        for i in 0..seen {
            self.element(i, T::write_undefined);
        }
    }
}

mod sealed {
    pub trait Sealed {}
}

/// The types that [`Sampler::field`] can record, and what they become:
///
/// | Type | Signal |
/// |---|---|
/// | `bool` | on or off |
/// | `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32`, `i64`, `i128`, `usize`, `isize` | a whole number |
/// | `u128` | a whole number. The largest values don't fit and panic |
/// | `f32`, `f64` | a number with decimals. It needs [`prec`](Field::prec) |
/// | [`Duration`] | a time in the given [`unit`](Field::unit), or in one that fits all values |
/// | `str`, `String`, `char` | a text |
/// | `Option<T>` | like `T`, and [undefined](Value::Undefined) if it is `None` |
/// | `[T; N]`, `[T]`, `Vec<T>` | a signal for each element: `name.0`, `name.1` and so on. If the list gets shorter, the signals at its end become undefined |
/// | `&T`, `Box<T>`, `Rc<T>`, `Arc<T>`, `Cow<T>` | like `T` |
///
/// For enums, use [`Sampler::debug`] or [`Sampler::label`], and for structs, [`Sampler::nest_with`]. You can't implement
/// this trait yourself.
///
/// ```
/// use wavesnap::data::Value;
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// rec.sample_with("", &vec![1u8, 2, 3], |s, v| { s.field("v", v); });
/// rec.tick(1);
/// rec.sample_with("", &vec![1u8], |s, v| { s.field("v", v); }); // shrinks
/// let w = rec.finish();
/// assert_eq!(w.value_at(w.lookup("v.2").unwrap(), Tick(0)), &Value::Int(3));
/// assert_eq!(w.value_at(w.lookup("v.2").unwrap(), Tick(1)), &Value::Undefined);
/// ```
pub trait SampleValue: sealed::Sealed {
    #[doc(hidden)]
    fn write(&self, w: &mut Writer<'_, '_>);
    #[doc(hidden)]
    fn write_undefined(w: &mut Writer<'_, '_>);
}

impl sealed::Sealed for bool {}
impl SampleValue for bool {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.bool(Some(*self));
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.bool(None);
    }
}

macro_rules! sample_int {
    ($($t:ty: $signed:expr),*) => {$(
        impl sealed::Sealed for $t {}
        impl SampleValue for $t {
            fn write(&self, w: &mut Writer<'_, '_>) {
                #[allow(clippy::cast_possible_truncation, reason = "BITS ≤ 128")]
                w.int(Some(i128::from(*self)), $signed, <$t>::BITS as u8);
            }
            fn write_undefined(w: &mut Writer<'_, '_>) {
                #[allow(clippy::cast_possible_truncation, reason = "BITS ≤ 128")]
                w.int(None, $signed, <$t>::BITS as u8);
            }
        }
    )*};
}

sample_int!(u8: false, u16: false, u32: false, u64: false, i8: true, i16: true, i32: true, i64: true, i128: true);

macro_rules! sample_size {
    ($($t:ty: $signed:expr),*) => {$(
        impl sealed::Sealed for $t {}
        impl SampleValue for $t {
            fn write(&self, w: &mut Writer<'_, '_>) {
                let v = i128::try_from(*self).expect("at most 64 bits");
                w.int(Some(v), $signed, 64);
            }
            fn write_undefined(w: &mut Writer<'_, '_>) {
                w.int(None, $signed, 64);
            }
        }
    )*};
}

sample_size!(usize: false, isize: true);

impl sealed::Sealed for u128 {}
impl SampleValue for u128 {
    fn write(&self, w: &mut Writer<'_, '_>) {
        match i128::try_from(*self) {
            Ok(v) => w.int(Some(v), false, 127),
            Err(_) => fail_at(
                w.location,
                format_args!(
                    "signal `{}`: {self} needs more than 127 bits",
                    w.sampler.path
                ),
            ),
        }
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.int(None, false, 127);
    }
}

impl sealed::Sealed for char {}
impl SampleValue for char {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.text(Some(self.encode_utf8(&mut [0; 4])));
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.text(None);
    }
}

impl sealed::Sealed for f64 {}
impl SampleValue for f64 {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.real(Some(*self));
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.real(None);
    }
}

impl sealed::Sealed for f32 {}
impl SampleValue for f32 {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.real(Some(f64::from(*self)));
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.real(None);
    }
}

impl sealed::Sealed for str {}
impl SampleValue for str {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.text(Some(self));
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.text(None);
    }
}

const NANOS_PER_SEC: i64 = 1_000_000_000;

/// The units of durations with their nanoseconds, largest first.
const TIME_UNITS: [(&str, i64); 4] = [
    ("s", NANOS_PER_SEC),
    ("ms", 1_000_000),
    ("us", 1_000),
    ("ns", 1),
];

/// The nanoseconds of a time unit; `None` for any other unit. Accepts both characters for `µ`.
pub(crate) fn nanos_per(unit: &str) -> Option<i64> {
    let unit = match unit {
        "\u{b5}s" | "\u{3bc}s" => "us",
        unit => unit,
    };
    TIME_UNITS
        .iter()
        .find(|(name, _)| *name == unit)
        .map(|(_, nanos)| *nanos)
}

fn no_time_unit(path: impl fmt::Display, unit: &str) -> String {
    format!("signal `{path}`: a Duration can't be shown in {unit:?}; use s, ms, us or ns")
}

/// The largest of s, ms, us and ns in which all `nanos` are whole: `(unit, nanoseconds per
/// unit)`.
pub(crate) fn duration_unit(nanos: impl IntoIterator<Item = i64>) -> (&'static str, i64) {
    let mut i = 0;
    for x in nanos {
        while x % TIME_UNITS[i].1 != 0 {
            i += 1;
        }
    }
    TIME_UNITS[i]
}

/// The decimals that all `nanos` need in `unit`: `(prec, nanoseconds per last decimal)`.
pub(crate) fn duration_prec(unit: &str, nanos: impl IntoIterator<Item = i64>) -> (u8, i64) {
    let mut last = nanos_per(unit).expect("checked when declared");
    let mut prec = 0;
    for x in nanos {
        while x % last != 0 {
            last /= 10;
            prec += 1;
        }
    }
    (prec, last)
}

/// `d` in units of `nanos_per_unit` × 10^prec, rounded half to even; `None` outside `i64`.
fn duration_fixed(d: Duration, nanos_per_unit: i64, prec: u8) -> Option<i64> {
    // At most 2^64 s × 10^9 × 10^9, which fits.
    let scaled = d.as_nanos() * 10u128.pow(u32::from(prec));
    let divisor = u128::try_from(nanos_per_unit).expect("units are positive");
    let (q, r) = (scaled / divisor, scaled % divisor);
    let up = r * 2 > divisor || (r * 2 == divisor && q % 2 == 1);
    i64::try_from(q + u128::from(up)).ok()
}

impl sealed::Sealed for Duration {}
/// Sampled as a real in the largest of `s`, `ms`, `us` and `ns` in which all recorded values
/// are whole. With a [`tolerance`](Field::tolerance), in the largest unit in which that is whole,
/// rounded half to even: then the unit doesn't depend on differences the tolerance allows.
///
/// [`unit`](Field::unit) sets the unit: `s`, `ms`, `us` (or `µs`) or `ns`. The value is converted, and
/// a tolerance is in this unit as well. [`prec`](Field::prec) sets the decimals, in seconds without a
/// unit; with a unit only, there are as many as the values, or else the tolerance, need.
///
/// ```
/// use std::time::Duration;
/// use wavesnap::data::Value;
/// use wavesnap::{Recorder, Tick, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// for (tick, ms) in [(0, 1500), (1, 20)] {
///     rec.tick(tick);
///     rec.sample_with("timer", &Duration::from_millis(ms), |s, d| {
///         s.field("elapsed", *d);
///     });
/// }
/// let w = rec.finish();
/// let id = w.lookup("timer.elapsed").unwrap();
/// assert_eq!(w.decl(id).unit.as_deref(), Some("ms"));
/// assert_eq!(w.value_at(id, Tick(0)), &Value::Real(1500));
/// ```
impl SampleValue for Duration {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.duration(Some(*self));
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.duration(None);
    }
}

impl sealed::Sealed for String {}
impl SampleValue for String {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.text(Some(self));
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.text(None);
    }
}

impl<T: SampleValue> sealed::Sealed for Option<T> {}
impl<T: SampleValue> SampleValue for Option<T> {
    fn write(&self, w: &mut Writer<'_, '_>) {
        match self {
            Some(v) => v.write(w),
            None => T::write_undefined(w),
        }
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        T::write_undefined(w);
    }
}

impl<T: SampleValue + ?Sized> sealed::Sealed for &T {}
impl<T: SampleValue + ?Sized> SampleValue for &T {
    fn write(&self, w: &mut Writer<'_, '_>) {
        (**self).write(w);
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        T::write_undefined(w);
    }
}

macro_rules! sample_pointer {
    ($($p:ident),*) => {$(
        impl<T: SampleValue + ?Sized> sealed::Sealed for $p<T> {}
        impl<T: SampleValue + ?Sized> SampleValue for $p<T> {
            fn write(&self, w: &mut Writer<'_, '_>) {
                (**self).write(w);
            }
            fn write_undefined(w: &mut Writer<'_, '_>) {
                T::write_undefined(w);
            }
        }
    )*};
}

sample_pointer!(Box, Rc, Arc);

impl<T: SampleValue + ToOwned + ?Sized> sealed::Sealed for Cow<'_, T> {}
impl<T: SampleValue + ToOwned + ?Sized> SampleValue for Cow<'_, T> {
    fn write(&self, w: &mut Writer<'_, '_>) {
        (**self).write(w);
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        T::write_undefined(w);
    }
}

impl<T: SampleValue, const N: usize> sealed::Sealed for [T; N] {}
impl<T: SampleValue, const N: usize> SampleValue for [T; N] {
    fn write(&self, w: &mut Writer<'_, '_>) {
        for (i, item) in self.iter().enumerate() {
            w.element(i, |w| item.write(w));
        }
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        for i in 0..N {
            w.element(i, T::write_undefined);
        }
    }
}

impl<T: SampleValue> sealed::Sealed for [T] {}
impl<T: SampleValue> SampleValue for [T] {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.seq(self);
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.seq_undefined::<T>();
    }
}

impl<T: SampleValue> sealed::Sealed for Vec<T> {}
impl<T: SampleValue> SampleValue for Vec<T> {
    fn write(&self, w: &mut Writer<'_, '_>) {
        w.seq(self);
    }
    fn write_undefined(w: &mut Writer<'_, '_>) {
        w.seq_undefined::<T>();
    }
}

/// Support for the [`sample!`](crate::sample!) macro: picks `field`, `label` or `debug` by type
/// (autoref specialization). Not public API.
#[doc(hidden)]
pub mod autoref {
    use std::fmt;

    use super::{SampleValue, Sampler};

    pub struct Wrap<'a, T: ?Sized>(pub &'a T);

    /// The signal name of a field: `r#type` is called `type`.
    #[must_use]
    pub fn name(field: &'static str) -> &'static str {
        field.strip_prefix("r#").unwrap_or(field)
    }

    /// Preferred: `T: SampleValue` → `field`.
    pub trait ViaField {
        #[track_caller]
        fn __sample(&self, s: &mut Sampler<'_>, name: &str);
    }
    impl<T: SampleValue + ?Sized> ViaField for &&Wrap<'_, T> {
        #[track_caller]
        fn __sample(&self, s: &mut Sampler<'_>, name: &str) {
            let _ = s.field(name, self.0);
        }
    }

    /// Next: `T: Display` → `label`.
    pub trait ViaDisplay {
        #[track_caller]
        fn __sample(&self, s: &mut Sampler<'_>, name: &str);
    }
    impl<T: fmt::Display + ?Sized> ViaDisplay for &Wrap<'_, T> {
        #[track_caller]
        fn __sample(&self, s: &mut Sampler<'_>, name: &str) {
            s.label(name, self.0);
        }
    }

    /// Last: `T: Debug` → `debug`.
    pub trait ViaDebug {
        #[track_caller]
        fn __sample(&self, s: &mut Sampler<'_>, name: &str);
    }
    impl<T: fmt::Debug + ?Sized> ViaDebug for Wrap<'_, T> {
        #[track_caller]
        fn __sample(&self, s: &mut Sampler<'_>, name: &str) {
            s.debug(name, self.0);
        }
    }
}

/// Records fields of a struct. You only name them, and the macro finds out from their types how to record them.
///
/// ```
/// use wavesnap::record::Sampler;
/// use wavesnap::{Recorder, Timebase, sample};
///
/// #[derive(Debug, Clone, Copy)]
/// enum State { Idle, Run }
/// struct Motor { on: bool }
/// struct Pump { level: u8, pressure: f64, state: State, motor: Motor }
///
/// fn sample_motor(s: &mut Sampler, motor: &Motor) {
///     sample!(s, motor => { on });
/// }
///
/// fn sample_pump(s: &mut Sampler, pump: &Pump) {
///     sample!(s, pump => {
///         level,
///         state,
///         pressure: prec(2).unit("bar").tolerance(0.05),
///         motor: nest(sample_motor),
///     });
/// }
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let motor = Motor { on: true };
/// let pump = Pump { level: 3, pressure: 1.25, state: State::Run, motor };
/// rec.sample_with("pump", &pump, sample_pump);
/// let recording = rec.finish();
///
/// let names: Vec<_> = recording.signals().iter().map(|d| d.path.to_string()).collect();
/// assert_eq!(names, ["pump.level", "pump.state", "pump.pressure", "pump.motor.on"]);
/// ```
///
/// After a field, you can write:
///
/// | | |
/// |---|---|
/// | `prec(2)`, `unit("bar")`, `tolerance(0.05)` | the options of [`Field`](crate::record::Field), one after the other with dots |
/// | `nest(f)` | a struct inside the struct, see [`Sampler::nest_with`](crate::record::Sampler::nest_with) |
/// | `debug`, `label` | an enum with the names from `Debug` or `Display`. Without it, `Display` comes first |
///
/// The signals have the names of the fields. For another name, or a value that isn't a field, use
/// [`Sampler::field`](crate::record::Sampler::field) next to the macro.
#[macro_export]
macro_rules! sample {
    (@field $s:ident, $p:ident; $f:ident) => {{
        #[allow(unused_imports)]
        use $crate::__private::{ViaDebug as _, ViaDisplay as _, ViaField as _};
        let name = $crate::__private::name(::core::stringify!($f));
        (&&&$crate::__private::Wrap(&$p.$f)).__sample(&mut *$s, name);
    }};
    (@field $s:ident, $p:ident; $f:ident : label) => {
        $s.label($crate::__private::name(::core::stringify!($f)), &$p.$f)
    };
    (@field $s:ident, $p:ident; $f:ident : debug) => {
        $s.debug($crate::__private::name(::core::stringify!($f)), &$p.$f)
    };
    (@field $s:ident, $p:ident; $f:ident : nest($fun:expr)) => {
        $s.nest_with($crate::__private::name(::core::stringify!($f)), &$p.$f, $fun)
    };
    (@field $s:ident, $p:ident; $f:ident : $($m:ident ( $($a:tt)* )).+) => {
        let _ = $s.field($crate::__private::name(::core::stringify!($f)), &$p.$f)$(.$m($($a)*))+;
    };
    // One call per field, not a recursion over the fields: that would hit the recursion limit for
    // large structs.
    ($s:expr, $p:expr => {
        $($f:ident $(: $m:ident $(( $($a:tt)* ))? $(. $n:ident ( $($b:tt)* ))*)?),* $(,)?
    }) => {{
        let __wavesnap_s: &mut $crate::record::Sampler<'_> = $s;
        let __wavesnap_p = &$p;
        $(
            $crate::sample!(
                @field __wavesnap_s, __wavesnap_p;
                $f $(: $m $(( $($a)* ))? $(. $n ( $($b)* ))*)?
            );
        )*
    }};
}

#[cfg(test)]
mod tests {
    use std::fmt;

    use std::time::Duration;

    use crate::data::{Kind, Value};
    use crate::record::Sampler;
    use crate::{Recorder, Recording, Tick, Timebase};

    #[test]
    fn a_label_is_written_even_if_the_slot_has_it() {
        let mut rec = Recorder::new(Timebase::ticks());
        for t in 0..4 {
            rec.tick(t);
            rec.sample_with("", &t, |s, t| {
                s.label("state", "Idle");
                if *t == 1 {
                    s.label("state", "Fault");
                }
            });
        }
        let w = rec.finish();
        let shown: Vec<Value> = (0..4).map(|t| at(&w, "state", t)).collect();
        assert_eq!(shown, [0, 1, 0, 0].map(Value::Enum));
    }

    #[test]
    #[should_panic(expected = "enum variant label is empty")]
    fn an_empty_first_label_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &(), |s, ()| s.label("state", ""));
    }

    #[test]
    fn the_unit_of_a_duration_with_tolerance_is_stable() {
        let record = |last: Duration| {
            let mut rec = Recorder::new(Timebase::ticks());
            for (t, d) in (0..).zip([Duration::ZERO, last]) {
                rec.tick(t);
                rec.sample_with("", &d, |s, d| {
                    s.field("d", *d).tolerance(0.001);
                });
            }
            rec.finish()
        };
        let ms = Duration::from_millis;
        let old = record(ms(60));
        assert_eq!(at(&old, "d", 1), Value::Real(60));
        let close = record(ms(60) + Duration::from_micros(1));
        assert!(crate::diff(&old, &close).is_empty());
        assert!(crate::diff(&old, &record(ms(61))).is_empty());
        assert!(!crate::diff(&old, &record(ms(62))).is_empty());
    }

    #[test]
    fn std_types_have_a_fixed_kind() {
        use std::borrow::Cow;
        use std::sync::Arc;

        struct S {
            count: usize,
            offset: isize,
            big: u128,
            key: char,
            boxed: Box<f64>,
            shared: Arc<str>,
            cow: Cow<'static, str>,
            r#type: u8,
        }
        let v = S {
            count: 3,
            offset: -3,
            big: 7,
            key: 'k',
            boxed: Box::new(1.5),
            shared: "s".into(),
            cow: "c".into(),
            r#type: 1,
        };
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &v, |s, v| {
            crate::sample!(s, v => {
                count, offset, big, key, boxed: prec(1), shared, cow, r#type,
            });
        });
        let w = rec.finish();
        let int = |signed, bits| Kind::Int { signed, bits };
        let kinds: Vec<_> = w
            .signals()
            .iter()
            .map(|d| (d.path.as_str(), d.kind.clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("count", int(false, 64)),
                ("offset", int(true, 64)),
                ("big", int(false, 127)),
                ("key", Kind::Text),
                ("boxed", Kind::Real { prec: 1 }),
                ("shared", Kind::Text),
                ("cow", Kind::Text),
                ("type", int(false, 8)),
            ]
        );
    }

    fn at(w: &Recording, path: &str, t: u64) -> Value {
        let id = w.lookup(path).unwrap_or_else(|| panic!("no signal {path}"));
        w.value_at(id, Tick(t)).clone()
    }

    fn labels(w: &Recording, path: &str) -> Vec<String> {
        let Kind::Enum { variants } = &w.decl(w.lookup(path).unwrap()).kind else {
            panic!("{path} is not an enum");
        };
        variants.iter().map(ToString::to_string).collect()
    }

    /// Display and Debug differ, so the chosen path is visible in the label.
    struct Both;
    impl fmt::Display for Both {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("display")
        }
    }
    impl fmt::Debug for Both {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("debug")
        }
    }

    #[derive(Debug)]
    struct OnlyDebug;

    struct Mixed {
        text: String,
        both: Both,
        only_debug: OnlyDebug,
        forced: Both,
    }

    #[test]
    fn macro_dispatch_prefers_field_then_display_then_debug() {
        let mut rec = Recorder::new(Timebase::ticks());
        let m = Mixed {
            text: "hi".into(),
            both: Both,
            only_debug: OnlyDebug,
            forced: Both,
        };
        rec.sample_with("", &m, |s, m| {
            crate::sample!(s, m => { text, both, only_debug, forced: debug });
        });
        let w = rec.finish();
        assert_eq!(at(&w, "text", 0), Value::Text("hi".into())); // String: field, not label
        assert_eq!(labels(&w, "both"), ["display"]);
        assert_eq!(labels(&w, "only_debug"), ["OnlyDebug"]);
        assert_eq!(labels(&w, "forced"), ["debug"]);
    }

    #[test]
    fn option_none_on_first_sample_still_declares_kind() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &None::<f64>, |s, v| {
            s.field("x", *v).prec(1);
        });
        rec.sample_with("", &None::<[bool; 2]>, |s, v| {
            s.field("pair", v);
        });
        let w = rec.finish();
        assert_eq!(w.decl(w.lookup("x").unwrap()).kind, Kind::Real { prec: 1 });
        assert_eq!(at(&w, "x", 0), Value::Undefined);
        assert_eq!(w.decl(w.lookup("pair.1").unwrap()).kind, Kind::Bool);
    }

    #[test]
    fn vec_grows_and_shrinks() {
        let mut rec = Recorder::new(Timebase::ticks());
        for (t, v) in [vec![1u8], vec![1, 2, 3], vec![]].iter().enumerate() {
            rec.tick(t as u64);
            rec.sample_with("", v, |s, v| {
                s.field("v", v);
            });
        }
        let w = rec.finish();
        assert_eq!(at(&w, "v.2", 1), Value::Int(3));
        assert_eq!(at(&w, "v.0", 2), Value::Undefined);
        assert_eq!(at(&w, "v.2", 2), Value::Undefined);
    }

    #[test]
    fn none_of_vec_undefines_known_elements() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &Some(vec![true, true]), |s, v| {
            s.field("v", v);
        });
        rec.tick(1);
        rec.sample_with("", &None::<Vec<bool>>, |s, v| {
            s.field("v", v);
        });
        let w = rec.finish();
        assert_eq!(at(&w, "v.1", 0), Value::Bool(true));
        assert_eq!(at(&w, "v.1", 1), Value::Undefined);
    }

    #[test]
    fn labels_change_and_return() {
        let mut rec = Recorder::new(Timebase::ticks());
        for (t, label) in ["A", "B", "A", "A"].into_iter().enumerate() {
            rec.tick(t as u64);
            rec.sample_with("", label, |s, l| s.label("state", l));
        }
        let w = rec.finish();
        assert_eq!(labels(&w, "state"), ["A", "B"]);
        let values: Vec<_> = (0..4).map(|t| at(&w, "state", t)).collect();
        assert_eq!(
            values,
            [
                Value::Enum(0),
                Value::Enum(1),
                Value::Enum(0),
                Value::Enum(0)
            ]
        );
    }

    #[test]
    fn visit_order_change_still_resolves_correctly() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &(1u8, 2u8), |s, v| {
            s.field("a", v.0);
            s.field("b", v.1);
        });
        rec.tick(1);
        rec.sample_with("", &(3u8, 4u8), |s, v| {
            s.field("b", v.1);
            s.field("a", v.0);
        });
        let w = rec.finish();
        assert_eq!(at(&w, "a", 1), Value::Int(3));
        assert_eq!(at(&w, "b", 1), Value::Int(4));
    }

    #[test]
    fn prefixes_have_separate_caches() {
        #[allow(
            clippy::trivially_copy_pass_by_ref,
            reason = "signature required by sample_with"
        )]
        fn sample(s: &mut Sampler, v: &u8) {
            s.field("v", *v);
        }
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("a", &1, sample);
        rec.sample_with("b", &2, sample);
        let w = rec.finish();
        assert_eq!(at(&w, "a.v", 0), Value::Int(1));
        assert_eq!(at(&w, "b.v", 0), Value::Int(2));
    }

    #[test]
    fn chained_tolerance() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &1.0, |s, v| {
            s.field("p", *v).prec(2).tolerance(0.05);
        });
        let w = rec.finish();
        assert_eq!(
            w.decl(w.lookup("p").unwrap()).tolerance.in_units(),
            [(Tick(0), 5)]
        );
    }

    #[test]
    fn macro_accepts_tolerance_modifier() {
        struct Values {
            p: f64,
            raw: u16,
            raws: [Option<i32>; 2],
        }
        let mut rec = Recorder::new(Timebase::ticks());
        let values = Values {
            p: 1.0,
            raw: 7,
            raws: [Some(1), None],
        };
        rec.sample_with("", &values, |s, v| {
            crate::sample!(s, v => { p: prec(1).tolerance(0.3), raw: tolerance(50), raws: tolerance(2) });
        });
        let w = rec.finish();
        let tolerances: Vec<_> = (w.signals().iter())
            .map(|d| (d.path.as_str(), d.tolerance.at(Tick(0)).units))
            .collect();
        assert_eq!(
            tolerances,
            [("p", 3), ("raw", 50), ("raws.0", 2), ("raws.1", 2)]
        );
    }

    /// Durations get the largest unit in which all that matters is whole: the tolerances, and the values
    /// that are compared exactly.
    #[test]
    fn a_duration_keeps_what_is_compared_exactly() {
        let unit = |tolerances: [f64; 2]| {
            let mut rec = Recorder::new(Timebase::ticks());
            for (t, tolerance) in (0..).zip(tolerances) {
                rec.tick(t);
                let d = Duration::from_micros(2_000_300 + 1_000_000 * t);
                rec.sample_with("", &d, |s, d| drop(s.field("d", *d).tolerance(tolerance)));
            }
            let w = rec.finish();
            let decl = &w.signals()[0];
            (
                decl.unit.as_deref().map(str::to_owned),
                decl.tolerance.in_units(),
            )
        };
        let (s, us) = (Some("s".to_owned()), Some("us".to_owned()));
        assert_eq!(unit([1.0, 2.0]), (s, vec![(Tick(0), 1), (Tick(1), 2)]));
        assert_eq!(
            unit([1.0, 0.0]),
            (us.clone(), vec![(Tick(0), 1_000_000), (Tick(1), 0)])
        );
        assert_eq!(unit([0.0, 1.0]), (us, vec![(Tick(1), 1_000_000)]));
    }

    #[test]
    #[should_panic(expected = "signal `b` is a bool, only numbers have a tolerance")]
    fn chained_tolerance_on_a_bool_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &true, |s, v| {
            s.field("b", *v).tolerance(0.1);
        });
    }

    #[test]
    fn durations_are_exact() {
        use super::super::sample::duration_fixed;
        let sec = |d, prec| duration_fixed(d, 1_000_000_000, prec);
        assert_eq!(sec(Duration::from_millis(1500), 3), Some(1500));
        assert_eq!(sec(Duration::from_micros(1500), 3), Some(2)); // tie → even
        assert_eq!(sec(Duration::from_micros(2500), 3), Some(2)); // tie → even
        assert_eq!(sec(Duration::from_nanos(2_500_001), 3), Some(3));
        assert_eq!(sec(Duration::from_nanos(7), 9), Some(7));
        assert_eq!(sec(Duration::from_secs(90), 0), Some(90));
        assert_eq!(sec(Duration::MAX, 9), None);
        assert_eq!(duration_fixed(Duration::MAX, 1, 9), None);
        assert_eq!(
            duration_fixed(Duration::from_micros(1250), 1_000_000, 1),
            Some(12)
        );
        assert_eq!(duration_fixed(Duration::from_nanos(7), 1, 2), Some(700));
    }

    /// Records `ds` as `d`, one per tick, and returns the lines about it in the snapshot file.
    fn duration_lines(ds: &[Duration], sample: fn(&mut Sampler, Duration)) -> String {
        let mut rec = Recorder::new(Timebase::ticks());
        for (t, d) in (0..).zip(ds) {
            rec.tick(t);
            rec.sample_with("", d, |s, d| sample(s, *d));
        }
        let text = crate::format::Snapshot::new(rec.finish()).to_string();
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| l.contains("signal d ") || l.starts_with("d="))
            .collect();
        lines.join(" | ")
    }

    #[test]
    fn durations_are_converted_to_their_unit() {
        let us = Duration::from_micros;
        let lines = |sample| duration_lines(&[us(50_000), us(1_500)], sample);
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).unit("ms"))),
            "signal d real prec=1 unit=ms | d=50.0 | d=1.5"
        );
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).unit("s"))),
            "signal d real prec=4 unit=s | d=0.0500 | d=0.0015"
        );
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).unit("µs"))),
            "signal d real prec=0 unit=µs | d=50000 | d=1500"
        );
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).unit("ms").prec(0))),
            "signal d real prec=0 unit=ms | d=50 | d=2"
        );
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).prec(3))),
            "signal d real prec=3 unit=s | d=0.050 | d=0.002"
        );
    }

    #[test]
    fn a_duration_tolerance_is_in_its_unit() {
        let lines = |sample| duration_lines(&[Duration::from_micros(50_260)], sample);
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).unit("ms").tolerance(0.5))),
            "signal d real prec=1 unit=ms | d=50.3 | tolerance signal d 0.5"
        );
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).unit("ms").prec(2).tolerance(0.5))),
            "signal d real prec=2 unit=ms | d=50.26 | tolerance signal d 0.50"
        );
    }

    #[test]
    #[should_panic(
        expected = "signal `d`: a Duration can't be shown in \"bar\"; use s, ms, us or ns"
    )]
    fn durations_need_a_time_unit() {
        duration_lines(&[Duration::ZERO], |s, d| drop(s.field("d", d).unit("bar")));
    }

    #[test]
    fn duration_unit_is_the_largest_with_whole_values() {
        use super::super::sample::duration_unit;
        assert_eq!(duration_unit([0, 2_000_000_000]), ("s", 1_000_000_000));
        assert_eq!(
            duration_unit([1_500_000_000, 50_000_000]),
            ("ms", 1_000_000)
        );
        assert_eq!(duration_unit([1_000, 0]), ("us", 1_000));
        assert_eq!(duration_unit([7]), ("ns", 1));
        assert_eq!(duration_unit([]), ("s", 1_000_000_000));
    }

    #[test]
    fn duration_unit_follows_all_values_and_undefined_is_ignored() {
        let mut rec = Recorder::new(Timebase::ticks());
        for (tick, d) in [
            (0, Some(Duration::from_secs(1))),
            (1, None),
            (2, Some(Duration::from_millis(50))),
        ] {
            rec.tick(tick);
            rec.sample_with("", &d, |s, d| {
                s.field("d", *d);
            });
        }
        let w = rec.finish();
        let id = w.lookup("d").unwrap();
        assert_eq!(w.decl(id).kind, Kind::Real { prec: 0 });
        assert_eq!(w.decl(id).unit.as_deref(), Some("ms"));
        let values: Vec<_> = w
            .trace(id)
            .changes()
            .iter()
            .map(|(_, v)| v.clone())
            .collect();
        assert_eq!(
            values,
            [Value::Real(1000), Value::Undefined, Value::Real(50)]
        );
    }

    #[test]
    #[should_panic(expected = "a real field needs .prec(n) on its first sample")]
    fn real_without_prec_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &1.0, |s, v| {
            s.field("p", *v);
        });
    }

    #[test]
    fn panic_names_the_field_call_site() {
        let expected = format!("{}:{}", file!(), line!() + 4);
        let result = std::panic::catch_unwind(|| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.sample_with("", &1.0, |s, v| {
                s.field("p", *v);
            });
        });
        let payload = result.unwrap_err();
        let msg = payload
            .downcast_ref::<String>()
            .expect("panic message is a String");
        assert!(msg.contains(&expected), "{msg:?} should contain {expected}");
    }

    #[test]
    #[should_panic(expected = "expected int, got bool")]
    fn kind_change_between_ticks_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &1u8, |s, v| {
            s.field("x", *v);
        });
        rec.tick(1);
        rec.sample_with("", &true, |s, v| {
            s.field("x", *v);
        });
    }

    #[test]
    #[should_panic(expected = "invalid signal path \"a-b\"")]
    fn invalid_field_name_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &true, |s, v| {
            s.field("a-b", *v);
        });
    }

    #[test]
    #[should_panic(expected = "invalid sample prefix \"a..b\"")]
    fn invalid_prefix_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("a..b", &true, |_, _| {});
    }

    /// Property tests: the sampler must produce exactly what typed handles produce.
    mod prop {
        use std::collections::HashMap;

        use proptest::collection::vec;
        use proptest::prelude::*;

        use crate::record::{Enum, Real, Sampler, Signal, Text};
        use crate::{Recorder, Recording, Timebase};

        #[derive(Debug, Clone)]
        enum Mode {
            Idle,
            Run,
            Fault(#[expect(dead_code, reason = "only read through Debug, which is the point")] u8),
        }

        #[derive(Debug, Clone)]
        struct Inner {
            on: bool,
            level: Option<u16>,
        }

        /// One field of every supported shape.
        #[derive(Debug, Clone)]
        struct State {
            flag: bool,
            small: i8,
            big: u64,
            real: Option<f64>,
            text: String,
            mode: Mode,
            arr: [bool; 2],
            list: Vec<u8>,
            nested: Inner,
        }

        const FIELDS: usize = 9;

        /// Tiny domains, so values repeat and change back often.
        fn state() -> impl Strategy<Value = State> {
            let mode = prop_oneof![
                Just(Mode::Idle),
                Just(Mode::Run),
                (0u8..2).prop_map(Mode::Fault)
            ];
            let inner = (any::<bool>(), prop::option::of(0u16..2))
                .prop_map(|(on, level)| Inner { on, level });
            (
                (
                    any::<bool>(),
                    -2i8..2,
                    prop::sample::select(vec![0, u64::MAX]),
                ),
                prop::sample::select(vec![None, Some(0.0), Some(1.25), Some(-0.125)]),
                prop::sample::select(vec!["", "a b", "x"]).prop_map(String::from),
                mode,
                any::<[bool; 2]>(),
                vec(0u8..2, 0..3),
                inner,
            )
                .prop_map(
                    |((flag, small, big), real, text, mode, arr, list, nested)| State {
                        flag,
                        small,
                        big,
                        real,
                        text,
                        mode,
                        arr,
                        list,
                        nested,
                    },
                )
        }

        /// Per step: tick advance (0 = same tick again), field visit order, state.
        fn steps() -> impl Strategy<Value = Vec<(u64, Vec<usize>, State)>> {
            vec(
                (
                    0u64..3,
                    Just((0..FIELDS).collect::<Vec<_>>()).prop_shuffle(),
                    state(),
                ),
                1..12,
            )
        }

        fn sample_state(s: &mut Sampler, st: &State, order: &[usize]) {
            for &field in order {
                match field {
                    0 => {
                        s.field("flag", st.flag);
                    }
                    1 => {
                        s.field("small", st.small);
                    }
                    2 => {
                        s.field("big", st.big);
                    }
                    3 => {
                        s.field("real", st.real).prec(2).unit("bar").tolerance(0.05);
                    }
                    4 => {
                        s.field("text", &st.text);
                    }
                    5 => s.debug("mode", &st.mode),
                    6 => {
                        s.field("arr", &st.arr);
                    }
                    7 => {
                        s.field("list", &st.list);
                    }
                    8 => s.nest("nested", |s| {
                        s.field("on", st.nested.on);
                        s.field("level", st.nested.level);
                    }),
                    _ => unreachable!(),
                }
            }
        }

        fn via_sampler(steps: &[(u64, Vec<usize>, State)]) -> Recording {
            let mut rec = Recorder::new(Timebase::ticks());
            let mut t = 0;
            for (dt, order, st) in steps {
                t += dt;
                rec.tick(t);
                rec.sample_with("st", st, |s, st| sample_state(s, st, order));
            }
            rec.finish()
        }

        enum Handle {
            Bool(Signal<bool>),
            I8(Signal<i8>),
            U8(Signal<u8>),
            U16(Signal<u16>),
            U64(Signal<u64>),
            Real(Signal<Real>),
            Text(Signal<Text>),
            Enum(Signal<Enum>),
        }

        /// The reference: typed handles, declared lazily in first-seen order.
        struct Reference {
            rec: Recorder,
            handles: HashMap<String, Handle>,
            vec_lens: HashMap<String, usize>,
        }

        macro_rules! reference_setter {
            ($name:ident, $variant:ident, $t:ty, $declare:expr) => {
                fn $name(&mut self, path: &str, value: Option<$t>) {
                    let declare: fn(&mut Recorder, &str) -> Signal<_> = $declare;
                    let handle = self
                        .handles
                        .entry(path.to_owned())
                        .or_insert_with(|| Handle::$variant(declare(&mut self.rec, path)));
                    let Handle::$variant(h) = *handle else {
                        panic!("{path}: kind changed");
                    };
                    match value {
                        Some(v) => self.rec.set(h, v),
                        None => self.rec.set_undefined(h),
                    }
                }
            };
        }

        impl Reference {
            reference_setter!(bool, Bool, bool, |r, p| r.bool(p));
            reference_setter!(i8, I8, i8, |r, p| r.int::<i8>(p));
            reference_setter!(u8, U8, u8, |r, p| r.int::<u8>(p));
            reference_setter!(u16, U16, u16, |r, p| r.int::<u16>(p));
            reference_setter!(u64, U64, u64, |r, p| r.int::<u64>(p));

            fn real(&mut self, path: &str, value: Option<f64>) {
                let rec = &mut self.rec;
                let handle = self.handles.entry(path.to_owned()).or_insert_with(|| {
                    let h = rec.real(path, 2);
                    rec.unit(h, "bar");
                    rec.tolerance(h, 0.05);
                    Handle::Real(h)
                });
                let Handle::Real(h) = *handle else {
                    panic!("{path}: kind changed")
                };
                match value {
                    Some(v) => self.rec.set(h, v),
                    None => self.rec.set_undefined(h),
                }
            }

            fn text(&mut self, path: &str, value: &str) {
                let rec = &mut self.rec;
                let handle = self
                    .handles
                    .entry(path.to_owned())
                    .or_insert_with(|| Handle::Text(rec.text(path)));
                let Handle::Text(h) = *handle else {
                    panic!("{path}: kind changed")
                };
                self.rec.set(h, value);
            }

            fn label(&mut self, path: &str, label: &str) {
                let rec = &mut self.rec;
                let handle = self
                    .handles
                    .entry(path.to_owned())
                    .or_insert_with(|| Handle::Enum(rec.enumeration(path, [] as [&str; 0])));
                let Handle::Enum(h) = *handle else {
                    panic!("{path}: kind changed")
                };
                self.rec.set(h, label);
            }

            fn state(&mut self, st: &State, order: &[usize]) {
                for &field in order {
                    match field {
                        0 => self.bool("st.flag", Some(st.flag)),
                        1 => self.i8("st.small", Some(st.small)),
                        2 => self.u64("st.big", Some(st.big)),
                        3 => self.real("st.real", st.real),
                        4 => self.text("st.text", &st.text),
                        5 => self.label("st.mode", &format!("{:?}", st.mode)),
                        6 => {
                            for (i, v) in st.arr.iter().enumerate() {
                                self.bool(&format!("st.arr.{i}"), Some(*v));
                            }
                        }
                        7 => {
                            let seen = self.vec_lens.get("st.list").copied().unwrap_or(0);
                            for (i, v) in st.list.iter().enumerate() {
                                self.u8(&format!("st.list.{i}"), Some(*v));
                            }
                            for i in st.list.len()..seen {
                                self.u8(&format!("st.list.{i}"), None);
                            }
                            self.vec_lens
                                .insert("st.list".into(), seen.max(st.list.len()));
                        }
                        8 => {
                            self.bool("st.nested.on", Some(st.nested.on));
                            self.u16("st.nested.level", st.nested.level);
                        }
                        _ => unreachable!(),
                    }
                }
            }
        }

        fn via_handles(steps: &[(u64, Vec<usize>, State)]) -> Recording {
            let mut reference = Reference {
                rec: Recorder::new(Timebase::ticks()),
                handles: HashMap::new(),
                vec_lens: HashMap::new(),
            };
            let mut t = 0;
            for (dt, order, st) in steps {
                t += dt;
                reference.rec.tick(t);
                reference.state(st, order);
            }
            reference.rec.finish()
        }

        fn via_macro(states: &[State]) -> Recording {
            fn sample_inner(s: &mut Sampler, i: &Inner) {
                crate::sample!(s, i => { on, level });
            }
            let mut rec = Recorder::new(Timebase::ticks());
            for (t, st) in (0u64..).zip(states) {
                rec.tick(t);
                rec.sample_with("st", st, |s, st| {
                    crate::sample!(s, st => {
                        flag, small, big, real: prec(2).unit("bar").tolerance(0.05), text,
                        mode, arr, list, nested: nest(sample_inner),
                    });
                });
            }
            rec.finish()
        }

        proptest! {
            #[test]
            fn sampler_matches_typed_handles(steps in steps()) {
                prop_assert_eq!(via_sampler(&steps), via_handles(&steps));
            }

            #[test]
            fn macro_matches_manual_sampler(states in vec(state(), 1..8)) {
                // Same ticks as via_macro: 0, 1, 2, …; fields in declaration order.
                let steps: Vec<_> = states
                    .iter()
                    .enumerate()
                    .map(|(i, st)| (u64::from(i > 0), (0..FIELDS).collect(), st.clone()))
                    .collect();
                prop_assert_eq!(via_sampler(&steps), via_macro(&states));
            }
        }
    }
}
