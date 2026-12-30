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
use crate::signal::{Interpolation, Kind, Radix, Scale, SignalDecl, SignalId, SignalPath};
use crate::value::{Value, quantize};

/// Maps a state struct to signals, one field at a time. Created by [`Recorder::sample_with`].
///
/// - [`field`](Self::field): the Rust type picks the signal kind (see [`SampleValue`]).
/// - [`label`](Self::label) / [`debug`](Self::debug): enum signals from `Display` / `Debug`.
/// - [`nest`](Self::nest) / [`nest_with`](Self::nest_with): groups for nested structs.
///
/// Signals are declared on first use. Paths are `prefix.name`, nested groups add segments.
///
/// ```
/// use wavesnap::{Recorder, Sampler, Tick, Timebase, Value};
///
/// struct Motor { on: bool, current: f64 }
/// struct Pump { motor: Motor, level: u8, state: State }
/// #[derive(Debug)]
/// enum State { Idle, Run }
///
/// fn sample_motor(s: &mut Sampler, m: &Motor) {
///     s.field("on", m.on);
///     s.field("current", m.current).prec(1).unit("A");
/// }
///
/// fn sample_pump(s: &mut Sampler, p: &Pump) {
///     s.field("level", p.level);
///     s.debug("state", &p.state);
///     s.nest_with("motor", &p.motor, sample_motor);
/// }
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let mut pump = Pump { motor: Motor { on: false, current: 0.0 }, level: 10, state: State::Idle };
/// for t in 0..4 {
///     rec.tick(t);
///     if t == 2 {
///         pump.state = State::Run;
///         pump.motor = Motor { on: true, current: 3.25 };
///     }
///     rec.sample_with("pump", &pump, sample_pump);
/// }
/// let recording = rec.finish();
///
/// let paths: Vec<_> = recording.signals().iter().map(|d| d.path.to_string()).collect();
/// assert_eq!(paths, ["pump.level", "pump.state", "pump.motor.on", "pump.motor.current"]);
///
/// let current = recording.lookup("pump.motor.current").unwrap();
/// assert_eq!(recording.value_at(current, Tick(3)), &Value::Real(32)); // 3.25 → 3.2 (tie, to even)
/// ```
///
/// # Performance
///
/// The sampler remembers which signal each call resolved to, by position in the visit order. As
/// long as fields are visited in the same order every tick, a call costs one path comparison, no
/// hashing. A different order falls back to a lookup by path.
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

/// Options set on a [`Field`] guard. Applied when the signal is declared.
#[doc(hidden)]
#[derive(Default, Clone)]
pub struct Opts {
    prec: Option<u8>,
    unit: Option<Box<str>>,
    radix: Radix,
    scale: Scale,
    interpolation: Interpolation,
    guide: Option<SignalPath>,
    tolerance: Option<f64>,
}

fn fail_at(location: &Location<'_>, msg: impl fmt::Display) -> ! {
    panic!("wavesnap: {msg} (at {location})")
}

impl Recorder {
    /// Samples `value` at the current tick through the mapping function `f`.
    ///
    /// Signal paths are `prefix.name`; with an empty prefix, just `name`. Call it once per tick,
    /// after [`tick`](Self::tick).
    ///
    /// ```
    /// use wavesnap::{Recorder, Sampler, Tick, Timebase, Value};
    ///
    /// struct Valve { open: bool }
    ///
    /// fn sample_valve(s: &mut Sampler, v: &Valve) {
    ///     s.field("open", v.open);
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("valve", &Valve { open: true }, sample_valve);
    /// let recording = rec.finish();
    /// let open = recording.lookup("valve.open").unwrap();
    /// assert_eq!(recording.value_at(open, Tick(0)), &Value::Bool(true));
    /// ```
    ///
    /// # Panics
    /// If `prefix` is not a valid path (or empty), or `f` misuses the sampler (see [`Sampler`]).
    #[track_caller]
    pub fn sample_with<T: ?Sized>(
        &mut self,
        prefix: &str,
        value: &T,
        f: impl FnOnce(&mut Sampler<'_>, &T),
    ) {
        if !prefix.is_empty() {
            if let Err(e) = SignalPath::new(prefix) {
                super::fail(format_args!("invalid sample prefix {prefix:?}: {e}"));
            }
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
    /// Samples a field; its Rust type picks the signal kind (see [`SampleValue`] for the table).
    ///
    /// Returns a guard to set options on; the value is written when the guard is dropped, i.e. at
    /// the end of the statement. Options apply when the signal is declared (first sample) and are
    /// ignored afterwards.
    ///
    /// ```
    /// use wavesnap::{Recorder, Sampler, Tick, Timebase, Value};
    ///
    /// struct Tank { level: u8, pressure: f64, setpoint: Option<f64>, valves: [bool; 2], note: String }
    ///
    /// fn sample_tank(s: &mut Sampler, t: &Tank) {
    ///     s.field("level", t.level);                          // int, 8 bit unsigned
    ///     s.field("pressure", t.pressure).prec(2).unit("bar"); // real: prec required
    ///     s.field("setpoint", t.setpoint).prec(1);            // None → undefined
    ///     s.field("valves", &t.valves);                       // valves.0, valves.1
    ///     s.field("note", &t.note);                           // text
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let tank = Tank { level: 7, pressure: 1.5, setpoint: None, valves: [true, false], note: "ok".into() };
    /// rec.sample_with("tank", &tank, sample_tank);
    /// let w = rec.finish();
    ///
    /// let at0 = |path| w.value_at(w.lookup(path).unwrap(), Tick(0)).clone();
    /// assert_eq!(at0("tank.level"), Value::Int(7));
    /// assert_eq!(at0("tank.pressure"), Value::Real(150));
    /// assert_eq!(at0("tank.setpoint"), Value::Undefined);
    /// assert_eq!(at0("tank.valves.1"), Value::Bool(false));
    /// assert_eq!(at0("tank.note"), Value::Text("ok".into()));
    /// ```
    ///
    /// # Panics
    /// When the guard is dropped: a real without `.prec(n)` on its first sample, an invalid path,
    /// an option that doesn't fit the type (such as a radix for a bool), or a value that doesn't
    /// fit the signal declared earlier. The message names this call's
    /// location.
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

    /// Samples an enum signal, labeled by `Display`.
    ///
    /// Labels are learned in first-seen order. Formatting reuses a buffer; the label is only
    /// looked up when it differs from the previous tick's.
    ///
    /// ```
    /// use std::fmt;
    /// use wavesnap::{Kind, Recorder, Sampler, Tick, Timebase, Value};
    ///
    /// enum Mode { Auto, Manual }
    /// impl fmt::Display for Mode {
    ///     fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    ///         f.write_str(match self { Mode::Auto => "auto", Mode::Manual => "manual" })
    ///     }
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("", &Mode::Manual, |s, m| s.label("mode", m));
    /// let w = rec.finish();
    /// let mode = w.lookup("mode").unwrap();
    /// assert_eq!(w.decl(mode).kind, Kind::Enum { variants: vec!["manual".into()] });
    /// assert_eq!(w.value_at(mode, Tick(0)), &Value::Enum(0));
    /// ```
    ///
    /// # Panics
    /// If the label is empty, the path is invalid, or the path was declared with another kind.
    #[track_caller]
    pub fn label(&mut self, name: &str, value: impl fmt::Display) {
        let location = Location::caller();
        let mut scratch = std::mem::take(&mut self.state.scratch);
        scratch.clear();
        write!(scratch, "{value}").expect("writing to a String can't fail");
        self.labeled(name, &scratch, location);
        self.state.scratch = scratch;
    }

    /// Samples an enum signal, labeled by `Debug`.
    ///
    /// Most enums derive `Debug`: data-less variants give their name, variants with data a
    /// distinct label each (`Fault(3)`).
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// #[derive(Debug)]
    /// enum State { Idle, Fault(u8) }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("", &State::Idle, |s, st| s.debug("state", st));
    /// rec.tick(1);
    /// rec.sample_with("", &State::Fault(3), |s, st| s.debug("state", st));
    /// let w = rec.finish();
    ///
    /// let state = w.lookup("state").unwrap();
    /// let wavesnap::Kind::Enum { variants } = &w.decl(state).kind else { unreachable!() };
    /// assert_eq!(variants.iter().map(|v| &**v).collect::<Vec<_>>(), ["Idle", "Fault(3)"]);
    /// assert_eq!(w.value_at(state, Tick(1)), &Value::Enum(1));
    /// ```
    ///
    /// # Panics
    /// Like [`label`](Self::label).
    #[track_caller]
    pub fn debug(&mut self, name: &str, value: impl fmt::Debug) {
        let location = Location::caller();
        let mut scratch = std::mem::take(&mut self.state.scratch);
        scratch.clear();
        write!(scratch, "{value:?}").expect("writing to a String can't fail");
        self.labeled(name, &scratch, location);
        self.state.scratch = scratch;
    }

    /// Samples nested fields under the group `name`.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// struct Pump { motor_on: bool }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("pump", &Pump { motor_on: true }, |s, p| {
    ///     s.nest("motor", |s| {
    ///         s.field("on", p.motor_on);
    ///     });
    /// });
    /// assert!(rec.finish().lookup("pump.motor.on").is_some());
    /// ```
    pub fn nest(&mut self, name: &str, f: impl FnOnce(&mut Self)) {
        let len = self.push(name);
        f(self);
        self.path.truncate(len);
    }

    /// Samples `value` under the group `name` through a mapping function, typically one written
    /// for the nested type.
    ///
    /// ```
    /// use wavesnap::{Recorder, Sampler, Timebase};
    ///
    /// struct Motor { on: bool }
    /// struct Pump { motor: Motor }
    ///
    /// fn sample_motor(s: &mut Sampler, m: &Motor) {
    ///     s.field("on", m.on);
    /// }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let pump = Pump { motor: Motor { on: true } };
    /// rec.sample_with("pump", &pump, |s, p| s.nest_with("motor", &p.motor, sample_motor));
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
            decl.display.unit.clone_from(&opts.unit);
            decl.display.radix = opts.radix;
            decl.display.scale = opts.scale;
            decl.display.interpolation = opts.interpolation;
            decl.display.guide.clone_from(&opts.guide);
            self.rec
                .declare_decl(decl, opts.tolerance)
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
            fail_at(
                location,
                format_args!("{e} at {}", self.rec.builder.cursor()),
            );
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

/// A field being sampled. Created by [`Sampler::field`]; writes its value when dropped.
///
/// Set options by chaining: `s.field("pressure", p).prec(2).unit("bar").tolerance(0.05);`
///
/// Options apply when the signal is declared, i.e. on its first sample; later ones are ignored.
pub struct Field<'s, 'r, V: SampleValue> {
    sampler: &'s mut Sampler<'r>,
    name: &'s str,
    value: Option<V>,
    opts: Opts,
    location: &'static Location<'static>,
}

impl<V: SampleValue> Field<'_, '_, V> {
    /// Decimal places for real values (`f32`/`f64`, also inside `Option`, arrays, …). Required
    /// for reals, at most [`MAX_PREC`](crate::MAX_PREC).
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn prec(mut self, prec: u8) -> Self {
        self.opts.prec = Some(prec);
        self
    }

    /// Physical unit shown in renders. A [`Duration`] is converted to it.
    ///
    /// # Panics
    /// If `unit` contains control characters, or isn't `s`, `ms`, `us` or `ns` for a [`Duration`].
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

    /// Radix integers are shown in.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn radix(mut self, radix: Radix) -> Self {
        self.opts.radix = radix;
        self
    }

    /// Y-axis of the plot of int and real values, e.g. [`Scale::SymLog`] for values spanning
    /// several orders of magnitude.
    ///
    /// ```
    /// use wavesnap::{Recorder, Scale, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("", &1500u32, |s, flow| { s.field("flow", *flow).scale(Scale::SymLog); });
    /// let w = rec.finish();
    /// assert_eq!(w.decl(w.lookup("flow").unwrap()).display.scale, Scale::SymLog);
    /// ```
    ///
    /// With the [`sample!`](crate::sample!) macro: `flow: scale(Scale::SymLog)`.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn scale(mut self, scale: Scale) -> Self {
        self.opts.scale = scale;
        self
    }

    /// How the plot of int and real values connects them, e.g. [`Interpolation::Linear`] for
    /// samples of a continuous signal.
    ///
    /// ```
    /// use wavesnap::{Interpolation, Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("", &512i16, |s, raw| {
    ///     s.field("raw", *raw).interpolation(Interpolation::Linear);
    /// });
    /// let w = rec.finish();
    /// assert_eq!(w.decl(w.lookup("raw").unwrap()).display.interpolation, Interpolation::Linear);
    /// ```
    ///
    /// With the [`sample!`](crate::sample!) macro: `raw: interpolation(Interpolation::Linear)`.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn interpolation(mut self, interpolation: Interpolation) -> Self {
        self.opts.interpolation = interpolation;
        self
    }

    /// Draws this int or real field as a dashed line in the plot of the signal at `target` (its
    /// full path) instead of in its own plot; see [`Recorder::guide`].
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("tank", &(40u16, 90u16), |s, (level, high)| {
    ///     s.field("level", *level);
    ///     s.field("high", *high).guide("tank.level");
    /// });
    /// let w = rec.finish();
    /// let high = w.decl(w.lookup("tank.high").unwrap());
    /// assert_eq!(high.display.guide.as_ref().map(|p| p.as_str()), Some("tank.level"));
    /// ```
    ///
    /// # Panics
    /// If `target` is not a valid signal path.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    #[track_caller]
    pub fn guide(mut self, target: &str) -> Self {
        match SignalPath::new(target) {
            Ok(path) => self.opts.guide = Some(path),
            Err(e) => fail_at(
                Location::caller(),
                format_args!("invalid guide target {target:?}: {e}"),
            ),
        }
        self
    }

    /// Allowed absolute difference when comparing a real signal, rounded to its `prec` (see
    /// [`Recorder::tolerance`]). The default is 0: exact match after rounding.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.sample_with("", &1.25, |s, p| { s.field("p", *p).prec(2).tolerance(0.05); });
    /// let w = rec.finish();
    /// assert_eq!(w.decl(w.lookup("p").unwrap()).compare.tolerance, 5);
    /// ```
    ///
    /// With the [`sample!`](crate::sample!) macro: `pressure: prec(2).tolerance(0.05)`.
    #[allow(
        clippy::return_self_not_must_use,
        reason = "dropping the guard writes the value; `s.field(..).prec(2);` must not warn"
    )]
    pub fn tolerance(mut self, tolerance: f64) -> Self {
        self.opts.tolerance = Some(tolerance);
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
        self.fixed(
            opts,
            v.map(|x| {
                move |prec, decl: &SignalDecl| {
                    quantize(x, prec).map_err(|e| format!("signal `{}`: {x}: {e}", decl.path))
                }
            }),
        );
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
                    let unit = decl.display.unit.as_deref().unwrap_or("s");
                    let nanos = nanos_per(unit).ok_or_else(|| no_time_unit(&decl.path, unit))?;
                    duration_fixed(d, nanos, prec)
                        .ok_or_else(|| format!("signal `{}`: {d:?} is too long", decl.path))
                }
            }),
        );
        let rec = &mut *self.sampler.rec;
        let in_nanos = rec.builder.decl(id).is_ok_and(|d| {
            d.kind == Kind::Real { prec: 9 } && d.display.unit.as_deref() == Some("s")
        });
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

/// Types [`Sampler::field`] accepts. The type picks the signal kind:
///
/// | Type | Signal |
/// |---|---|
/// | `bool` | bool |
/// | `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32`, `i64`, `i128` | int, width from the type |
/// | `usize`, `isize` | int, 64 bits on every platform |
/// | `u128` | int with 127 bits; panics for larger values |
/// | `f32`, `f64` | real; needs [`.prec(n)`](Field::prec) |
/// | [`Duration`] | real; the largest of `s`, `ms`, `us`, `ns` in which all values are whole, or in which the [`tolerance`](Field::tolerance) is; or in the given [`unit`](Field::unit) |
/// | `str`, `String`, `char` | text |
/// | `Option<T>` | as `T`; `None` → [`Value::Undefined`] |
/// | `[T; N]`, `[T]`, `Vec<T>` | one signal per element: `name.0`, `name.1`, …; elements that disappear become undefined |
/// | `&T`, `Box<T>`, `Rc<T>`, `Arc<T>`, `Cow<T>` | as `T` |
///
/// Sealed. Enums go through [`Sampler::label`] / [`Sampler::debug`], nested structs through
/// [`Sampler::nest_with`].
///
/// ```
/// use wavesnap::{Recorder, Tick, Timebase, Value};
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
fn nanos_per(unit: &str) -> Option<i64> {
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
/// use wavesnap::{Recorder, Tick, Timebase, Value};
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
/// assert_eq!(w.decl(id).display.unit.as_deref(), Some("ms"));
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

/// Samples struct fields by name, picking the signal kind from each field's type.
///
/// ```text
/// sample!(sampler, value => { field, field: modifiers, … })
/// ```
///
/// - `field` alone: a [`SampleValue`] type → [`Sampler::field`]; else `Display` →
///   [`Sampler::label`]; else `Debug` → [`Sampler::debug`].
/// - `field: prec(2).unit("bar")` → [`Sampler::field`] with these options
///   (`prec`, `unit`, `radix`, `scale`, `interpolation`, `guide`, `tolerance`).
/// - `field: label` / `field: debug` → force [`Sampler::label`] / [`Sampler::debug`].
/// - `field: nest(f)` → [`Sampler::nest_with`] with mapping function `f`.
///
/// Signal names are the field names. Only named fields visible at the call site work.
///
/// ```
/// use wavesnap::{Recorder, Sampler, Tick, Timebase, Value, sample};
///
/// #[derive(Debug, Clone, Copy)]
/// enum State { Idle, Run }
/// struct Motor { on: bool }
/// struct Pump { on: bool, level: u8, pressure: f64, state: State, motor: Motor }
///
/// fn sample_motor(s: &mut Sampler, m: &Motor) {
///     sample!(s, m => { on });
/// }
///
/// fn sample_pump(s: &mut Sampler, p: &Pump) {
///     sample!(s, p => {
///         on,                              // bool → field
///         level,                           // u8 → field
///         pressure: prec(2).unit("bar"),   // field with options
///         state,                           // Debug only → debug
///         motor: nest(sample_motor),
///     });
/// }
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let pump = Pump { on: true, level: 3, pressure: 1.25, state: State::Run, motor: Motor { on: true } };
/// rec.sample_with("pump", &pump, sample_pump);
/// let w = rec.finish();
///
/// let paths: Vec<_> = w.signals().iter().map(|d| d.path.to_string()).collect();
/// assert_eq!(paths, ["pump.on", "pump.level", "pump.pressure", "pump.state", "pump.motor.on"]);
/// assert_eq!(w.value_at(w.lookup("pump.pressure").unwrap(), Tick(0)), &Value::Real(125));
/// ```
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
        let __wavesnap_s: &mut $crate::Sampler<'_> = $s;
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

    use crate::{Kind, Recorder, Recording, Sampler, Tick, Timebase, Value};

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
    #[should_panic(expected = "signal `on`: radix needs an int signal, this one is bool")]
    fn options_must_fit_the_type() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &true, |s, on| {
            s.field("on", *on).radix(crate::Radix::Hex);
        });
    }

    #[test]
    fn events_on_durations_use_the_final_unit() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.marker("m", crate::Event::becomes("d", 50));
        for (t, ms) in (0..).zip([0, 50, 70]) {
            rec.tick(t);
            rec.sample_with("", &Duration::from_millis(ms), |s, d| {
                s.field("d", *d);
            });
        }
        let text = crate::format::Snapshot::new(rec.finish()).to_string();
        assert!(text.contains("signal d real prec=0 unit=ms"), "{text}");
        assert!(text.contains("\nmarker m d=50\n"), "{text}");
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
        assert_eq!(w.decl(w.lookup("p").unwrap()).compare.tolerance, 5);
    }

    #[test]
    fn macro_accepts_tolerance_modifier() {
        struct P {
            p: f64,
        }
        let mut rec = Recorder::new(Timebase::ticks());
        rec.sample_with("", &P { p: 1.0 }, |s, v| {
            crate::sample!(s, v => { p: prec(1).tolerance(0.3) });
        });
        let w = rec.finish();
        assert_eq!(w.decl(w.lookup("p").unwrap()).compare.tolerance, 3);
    }

    #[test]
    #[should_panic(expected = "signal `b` is a bool, tolerance needs a real signal")]
    fn chained_tolerance_on_non_real_panics() {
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
            .filter(|l| l.starts_with("signal d") || l.starts_with("d="))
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
            "signal d real prec=1 unit=ms tol=0.5 | d=50.3"
        );
        assert_eq!(
            lines(|s, d| drop(s.field("d", d).unit("ms").prec(2).tolerance(0.5))),
            "signal d real prec=2 unit=ms tol=0.50 | d=50.26"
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
        assert_eq!(w.decl(id).display.unit.as_deref(), Some("ms"));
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

        use crate::{Enum, Real, Recorder, Recording, Sampler, Signal, Text, Timebase};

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
