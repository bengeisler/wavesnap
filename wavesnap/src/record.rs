//! Recording from test code.
//!
//! [`Recorder`] wraps the crate-private builder with a typed API: declaring a signal returns a
//! [`Signal<T>`] handle, and [`Recorder::set`] only accepts values of the matching Rust type.
//! Everything the builder rejects becomes a panic at the caller's location.

mod sample;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::marker::PhantomData;

#[doc(hidden)]
pub use sample::autoref;
pub use sample::{Field, SampleValue, Sampler};

use crate::recording::Recording;
use crate::recording::builder::RecordingBuilder;
use crate::signal::{Kind, MAX_PREC, SignalDecl, SignalId, SignalPath};
use crate::time::{Tick, Timebase};
use crate::value::{Value, quantize};

/// Records signals over time into a [`Recording`].
///
/// The workflow: declare signals, then for each step move time forward with [`tick`](Self::tick)
/// and [`set`](Self::set) values, then [`finish`](Self::finish).
///
/// - Only changes are stored: setting a signal to its current value is free.
/// - Within one tick, the last write wins; zero-width glitches are not recorded.
/// - Signals may be declared at any time; a late signal is undefined before.
///
/// # Panics
///
/// Misuse is a bug in the test and panics with the caller's location and a message starting
/// with `wavesnap:`. This covers invalid or duplicate paths, time going backwards, values out of
/// range, `NaN`/infinite reals, `prec > 9`, and handles from another recorder.
///
/// ```should_panic
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// rec.tick(5);
/// rec.tick(4); // panics: "wavesnap: time can't go backwards: from @5 to @4"
/// ```
///
/// # Example
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
/// let on = rec.bool("pump.on");
/// let pressure = rec.real("pump.pressure", 2);
/// rec.unit(pressure, "bar");
/// for t in 0..10 {
///     rec.tick(t);
///     rec.set(on, t >= 3);
///     rec.set(pressure, f64::from(u32::try_from(t).unwrap()) * 0.25);
/// }
/// let recording = rec.finish();
/// assert_eq!(recording.signals().len(), 2);
/// ```
pub struct Recorder {
    builder: RecordingBuilder,
    /// Sampler caches, per `sample_with` prefix.
    samplers: HashMap<String, sample::SamplerState>,
    /// `Duration` signals without precision, recorded in nanoseconds, with their unit if given;
    /// [`finish`](Self::finish) picks what is missing.
    durations: BTreeMap<SignalId, Option<Box<str>>>,
    /// Records the fields of messages, with their positions as ticks.
    fields: Option<Box<Recorder>>,
    /// When recording fields: the tick of the message, for panic messages.
    message_at: Option<Tick>,
}

/// A typed handle to a declared signal. Cheap to copy.
///
/// `T` decides what [`Recorder::set`] accepts: `bool` for [`Recorder::bool`], the integer type for
/// [`Recorder::int`], `f64` for [`Real`], `&str` for [`Text`] and [`Enum`].
///
/// ```compile_fail
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// rec.set(on, 1.5); // error: a Signal<bool> takes a bool
/// ```
pub struct Signal<T> {
    id: SignalId,
    _type: PhantomData<fn() -> T>,
}

impl<T> Signal<T> {
    /// The signal's id in the finished recording, for reading it back.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, true);
    /// let recording = rec.finish();
    /// assert_eq!(recording.value_at(on.id(), Tick(0)), &Value::Bool(true));
    /// assert_eq!(recording.decl(on.id()).path.as_str(), "pump.on");
    /// ```
    #[must_use]
    pub fn id(self) -> SignalId {
        self.id
    }
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Signal<T> {}

impl<T> fmt::Debug for Signal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Signal").field(&self.id.index()).finish()
    }
}

/// Marker for [`Kind::Real`] signals, set with `f64`. See [`Recorder::real`].
#[derive(Debug, Clone, Copy)]
pub struct Real;

/// Marker for [`Kind::Text`] signals, set with `&str`. See [`Recorder::text`].
#[derive(Debug, Clone, Copy)]
pub struct Text;

/// Marker for [`Kind::Enum`] signals, set with a variant label. See [`Recorder::enumeration`].
#[derive(Debug, Clone, Copy)]
pub struct Enum;

/// Seals [`SignalType`]: the trait is public, but only this crate can implement it.
mod sealed {
    pub trait Sealed {}

    /// What a typed argument turns into before the recorder converts it to a `Value`
    /// (quantizing reals, interning enum labels).
    pub enum Raw<'a> {
        Bool(bool),
        Int(i128),
        Real(f64),
        Text(&'a str),
        Label(&'a str),
    }
}

use sealed::Raw;

/// Types a [`Signal`] can carry. Sealed: implemented for `bool`, the integer types (see
/// [`IntType`]), [`Real`], [`Text`] and [`Enum`].
pub trait SignalType: sealed::Sealed {
    /// What [`Recorder::set`] accepts for this type.
    type Arg<'a>;
    #[doc(hidden)]
    fn to_raw(arg: Self::Arg<'_>) -> Raw<'_>;
}

/// Integer types usable with [`Recorder::int`]: `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32`,
/// `i64`, `i128`, and `usize`, `isize` (always recorded with 64 bits). The type decides the
/// signal's width and signedness.
///
/// `u128` is not supported: values are stored as `i128`, so unsigned signals have at most
/// 127 bits.
pub trait IntType: SignalType {
    #[doc(hidden)]
    const SIGNED: bool;
    #[doc(hidden)]
    const BITS: u8;
}

/// Types whose signals are numbers, which can have a [tolerance](Recorder::tolerance): the integer
/// types (see [`IntType`]) and [`Real`].
pub trait Numeric: SignalType {}

impl Numeric for Real {}

impl sealed::Sealed for bool {}
impl SignalType for bool {
    type Arg<'a> = bool;
    fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
        Raw::Bool(arg)
    }
}

impl sealed::Sealed for Real {}
impl SignalType for Real {
    type Arg<'a> = f64;
    fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
        Raw::Real(arg)
    }
}

impl sealed::Sealed for Text {}
impl SignalType for Text {
    type Arg<'a> = &'a str;
    fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
        Raw::Text(arg)
    }
}

impl sealed::Sealed for Enum {}
impl SignalType for Enum {
    type Arg<'a> = &'a str;
    fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
        Raw::Label(arg)
    }
}

macro_rules! int_type {
    ($($t:ty: $signed:expr),*) => {$(
        impl Numeric for $t {}
        impl sealed::Sealed for $t {}
        impl SignalType for $t {
            type Arg<'a> = $t;
            fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
                Raw::Int(i128::from(arg))
            }
        }
        impl IntType for $t {
            const SIGNED: bool = $signed;
            #[allow(clippy::cast_possible_truncation, reason = "BITS ≤ 128")]
            const BITS: u8 = <$t>::BITS as u8;
        }
    )*};
}

int_type!(u8: false, u16: false, u32: false, u64: false, i8: true, i16: true, i32: true, i64: true, i128: true);

/// `usize` and `isize` are recorded with 64 bits on every platform, so snapshots don't depend on
/// it.
macro_rules! size_type {
    ($($t:ty: $signed:expr),*) => {$(
        impl Numeric for $t {}
        impl sealed::Sealed for $t {}
        impl SignalType for $t {
            type Arg<'a> = $t;
            fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
                Raw::Int(i128::try_from(arg).expect("at most 64 bits"))
            }
        }
        impl IntType for $t {
            const SIGNED: bool = $signed;
            const BITS: u8 = 64;
        }
    )*};
}

size_type!(usize: false, isize: true);

/// Panics at the caller with a `wavesnap:` prefix.
#[track_caller]
fn fail(err: impl fmt::Display) -> ! {
    panic!("wavesnap: {err}")
}

/// Unwraps or panics at the caller.
///
/// Exists because `#[track_caller]` doesn't pass through closures: `unwrap_or_else(|e| fail(e))`
/// would report a location inside this file instead of the test. Guarded by the test
/// `panic_location_is_the_caller`.
#[track_caller]
fn ok<T>(result: Result<T, impl fmt::Display>) -> T {
    match result {
        Ok(v) => v,
        Err(e) => fail(e),
    }
}

/// Checks a text that is shown on one line. `what` names it.
fn one_line(what: &str, text: &str) -> Result<(), String> {
    if text.contains(char::is_control) {
        Err(format!("{what} {text:?} contains control characters"))
    } else {
        Ok(())
    }
}

/// Whether `units` at `prec` decimal places are `value`, apart from what a calculation in floats is off by.
#[allow(clippy::cast_precision_loss, reason = "compared with a margin")]
fn is_exact(value: f64, units: i64, prec: u8) -> bool {
    let rounded = units as f64 / 10_f64.powi(i32::from(prec));
    (rounded - value).abs() <= value.abs() * 1e-12
}

impl Recorder {
    /// A recorder with the cursor at tick 0 and no signals.
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    /// let recording = rec.finish();
    /// assert!(recording.signals().is_empty());
    /// ```
    #[must_use]
    pub fn new(timebase: Timebase) -> Self {
        Self {
            builder: RecordingBuilder::new(timebase),
            samplers: HashMap::new(),
            durations: BTreeMap::new(),
            fields: None,
            message_at: None,
        }
    }

    #[track_caller]
    fn declare<T>(&mut self, path: &str, kind: Kind) -> Signal<T> {
        let path = match SignalPath::new(path) {
            Ok(p) => p,
            Err(e) => fail(format_args!("invalid signal path {path:?}: {e}")),
        };
        Signal {
            id: ok(self.builder.declare(SignalDecl::new(path, kind))),
            _type: PhantomData,
        }
    }

    /// Applies `tolerance` from the current tick on, or from the start if there is no value yet.
    fn apply_tolerance(&mut self, id: SignalId, tolerance: f64) -> Result<(), String> {
        let decl = self.builder.decl(id).map_err(|e| e.to_string())?;
        let Some(decimals) = decl.kind.decimals() else {
            return Err(format!(
                "signal `{}` is a {}, only numbers have a tolerance",
                decl.path,
                decl.kind.keyword()
            ));
        };
        // Rounded, it would be another one than the test says, or none at all.
        if matches!(decl.kind, Kind::Int { .. })
            && tolerance.is_finite()
            && tolerance.fract() != 0.0
        {
            return Err(format!(
                "signal `{}` is an int, its tolerance must be a whole number, got {tolerance}",
                decl.path
            ));
        }
        let units =
            quantize(tolerance, decimals).map_err(|e| format!("tolerance {tolerance}: {e}"))?;
        if units < 0 {
            return Err(format!("tolerance must not be negative, got {tolerance}"));
        }
        // Rounded, it would be another one than the test says, or none at all.
        if !is_exact(tolerance, units, decimals) {
            let path = &decl.path;
            let enough = (decimals + 1..=MAX_PREC).find(|&prec| {
                quantize(tolerance, prec).is_ok_and(|u| is_exact(tolerance, u, prec))
            });
            return Err(match enough {
                Some(prec) => format!(
                    "signal `{path}` has prec({decimals}), its tolerance {tolerance} needs prec({prec})"
                ),
                None => {
                    format!("signal `{path}`: tolerance {tolerance} has too many decimal places")
                }
            });
        }
        // Before the first value, there is nothing to compare, and the file is shorter.
        let from = if self.builder.has_past(id) {
            self.builder.cursor()
        } else {
            Tick(0)
        };
        self.builder
            .set_tolerance(id, from, units)
            .map_err(|e| e.to_string())
    }

    /// Declares a bool signal.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, true);
    /// assert_eq!(rec.finish().value_at(on.id(), Tick(0)), &Value::Bool(true));
    /// ```
    ///
    /// # Panics
    /// If the path is invalid, already declared, or conflicts with a group.
    #[track_caller]
    pub fn bool(&mut self, path: &str) -> Signal<bool> {
        self.declare(path, Kind::Bool)
    }

    /// Declares an int signal with the width and signedness of `T`.
    ///
    /// ```
    /// use wavesnap::{Kind, Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let level = rec.int::<u8>("tank.level");
    /// let offset = rec.int::<i16>("sensor.offset");
    /// rec.set(level, 200);
    /// rec.set(offset, -12);
    /// let recording = rec.finish();
    ///
    /// assert_eq!(recording.decl(level.id()).kind, Kind::Int { signed: false, bits: 8 });
    /// assert_eq!(recording.value_at(offset.id(), Tick(0)), &Value::Int(-12));
    /// ```
    ///
    /// # Panics
    /// If the path is invalid, already declared, or conflicts with a group.
    #[track_caller]
    pub fn int<T: IntType>(&mut self, path: &str) -> Signal<T> {
        self.declare(
            path,
            Kind::Int {
                signed: T::SIGNED,
                bits: T::BITS,
            },
        )
    }

    /// Declares a real signal with `prec` decimal places (at most [`MAX_PREC`](crate::MAX_PREC)).
    ///
    /// Values are rounded to `prec` places when set: half to even, based on the exact binary
    /// value of the `f64`. They are stored as integers (value × 10^prec).
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let p = rec.real("pump.pressure", 2);
    /// rec.set(p, 1.234);
    /// rec.tick(1);
    /// rec.set(p, 0.125); // a tie: rounds to even
    /// let recording = rec.finish();
    ///
    /// assert_eq!(recording.value_at(p.id(), Tick(0)), &Value::Real(123)); // 1.23
    /// assert_eq!(recording.value_at(p.id(), Tick(1)), &Value::Real(12)); // 0.12
    /// ```
    ///
    /// # Panics
    /// If the path is invalid, already declared, conflicts with a group, or `prec > 9`.
    #[track_caller]
    pub fn real(&mut self, path: &str, prec: u8) -> Signal<Real> {
        self.declare(path, Kind::Real { prec })
    }

    /// Declares a text signal, e.g. for alarm messages.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let alarm = rec.text("alarm.message");
    /// rec.set(alarm, "motor overload");
    /// let recording = rec.finish();
    /// assert_eq!(recording.value_at(alarm.id(), Tick(0)), &Value::Text("motor overload".into()));
    /// ```
    ///
    /// # Panics
    /// If the path is invalid, already declared, or conflicts with a group.
    #[track_caller]
    pub fn text(&mut self, path: &str) -> Signal<Text> {
        self.declare(path, Kind::Text)
    }

    /// Declares an enum signal, e.g. for state machines.
    ///
    /// `seed` variants come first; labels not in the seed are appended in first-seen order when
    /// set. Values store the variant's index, the declaration holds the labels.
    ///
    /// ```
    /// use wavesnap::{Kind, Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let state = rec.enumeration("pump.state", ["Idle", "Run"]);
    /// rec.set(state, "Run");
    /// rec.tick(1);
    /// rec.set(state, "Fault"); // not in the seed: appended
    /// let recording = rec.finish();
    ///
    /// assert_eq!(recording.value_at(state.id(), Tick(1)), &Value::Enum(2));
    /// let Kind::Enum { variants } = &recording.decl(state.id()).kind else { unreachable!() };
    /// assert_eq!(variants.iter().map(|v| &**v).collect::<Vec<_>>(), ["Idle", "Run", "Fault"]);
    /// ```
    ///
    /// Without a seed, pass an empty array: `rec.enumeration("s", [] as [&str; 0])`.
    ///
    /// # Panics
    /// If the path is invalid, already declared, conflicts with a group, or `seed` contains an
    /// empty or duplicate label.
    #[track_caller]
    pub fn enumeration<S: AsRef<str>>(
        &mut self,
        path: &str,
        seed: impl IntoIterator<Item = S>,
    ) -> Signal<Enum> {
        let variants = seed.into_iter().map(|s| s.as_ref().into()).collect();
        self.declare(path, Kind::Enum { variants })
    }

    /// Sets the physical unit. It is part of the data: another unit fails the test.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let p = rec.real("pump.pressure", 2);
    /// rec.unit(p, "bar");
    /// assert_eq!(rec.finish().decl(p.id()).unit.as_deref(), Some("bar"));
    /// ```
    ///
    /// # Panics
    /// If `unit` contains control characters, or `signal` belongs to another recorder.
    #[track_caller]
    pub fn unit<T>(&mut self, signal: Signal<T>, unit: &str) {
        ok(one_line("unit", unit));
        let current = ok(self.builder.unit_mut(signal.id));
        *current = Some(unit.into());
    }

    /// Sets the allowed absolute difference of an int or real signal when comparing: at each tick, the
    /// new value may differ from the accepted one by at most this, in either direction. Reals are rounded
    /// to the signal's `prec` before they are compared. The default is 0: exact match, for reals after
    /// rounding.
    ///
    /// Like a value, it applies from the current tick until another one is set. Set before the first
    /// value and never again, it is the same for the whole recording. The test, not the snapshot file, is
    /// the authority, see [`SignalDecl::tolerance`](crate::SignalDecl::tolerance).
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let p = rec.real("pump.pressure", 2);
    /// rec.tolerance(p, 0.05);
    /// for t in 0..30 {
    ///     rec.tick(t);
    ///     // Loose while the pressure rises.
    ///     rec.tolerance(p, if (4..14).contains(&t) { 0.2 } else { 0.05 });
    ///     rec.set(p, 1.5);
    /// }
    /// let recording = rec.finish();
    /// let tolerance = &recording.decl(p.id()).tolerance;
    /// assert_eq!(tolerance.at(Tick(3)), 5); // in units of 0.01
    /// assert_eq!(tolerance.at(Tick(4)), 20);
    /// ```
    ///
    /// # Panics
    /// If `tolerance` is negative, NaN or infinite, has more decimal places than the signal (none for an
    /// int), or `signal` belongs to another recorder.
    #[track_caller]
    pub fn tolerance<T: Numeric>(&mut self, signal: Signal<T>, tolerance: impl Into<f64>) {
        ok(self.apply_tolerance(signal.id, tolerance.into()));
    }

    /// Moves the cursor to tick `t`. Staying at the current tick is a no-op, and ticks may be
    /// skipped: values hold until they change.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, false);
    /// rec.tick(100); // skip ticks 1..100
    /// rec.set(on, true);
    /// let recording = rec.finish();
    /// assert_eq!(recording.value_at(on.id(), Tick(99)), &Value::Bool(false));
    /// assert_eq!(recording.value_at(on.id(), Tick(100)), &Value::Bool(true));
    /// ```
    ///
    /// # Panics
    /// If `t` is before the current tick.
    #[track_caller]
    pub fn tick(&mut self, t: u64) {
        ok(self.builder.advance(Tick(t)));
    }

    /// Sets a signal's value at the current tick.
    ///
    /// Setting the current value again stores nothing. Within one tick, the last write wins;
    /// writing a value and then reverting it within the same tick leaves no trace.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, false);
    /// rec.tick(1);
    /// rec.set(on, true);
    /// rec.set(on, false); // reverted within tick 1: no change recorded
    /// rec.tick(2);
    /// rec.set(on, false); // unchanged: nothing stored
    /// let recording = rec.finish();
    /// assert_eq!(recording.trace(on.id()).changes(), [(Tick(0), Value::Bool(false))]);
    /// ```
    ///
    /// # Panics
    /// If the value is out of range for the signal, a real value is NaN, infinite or too large,
    /// or `signal` belongs to another recorder.
    #[track_caller]
    pub fn set<T: SignalType>(&mut self, signal: Signal<T>, value: T::Arg<'_>) {
        let value = match T::to_raw(value) {
            Raw::Bool(b) => Value::Bool(b),
            Raw::Int(i) => Value::Int(i),
            Raw::Text(s) => Value::Text(s.into()),
            Raw::Real(x) => {
                let prec = self.real_prec(signal.id);
                match quantize(x, prec) {
                    Ok(v) => Value::Real(v),
                    Err(e) => {
                        let path = &self.decl(signal.id).path;
                        fail(format_args!("signal `{path}`: {x}: {e}"))
                    }
                }
            }
            Raw::Label(label) => Value::Enum(ok(self.builder.intern_variant(signal.id, label))),
        };
        self.apply(signal.id, value);
    }

    /// Sets a signal to [`Value::Undefined`] at the current tick, e.g. for a sensor fault.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase, Value};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let temp = rec.real("greenhouse.temp", 1);
    /// rec.set(temp, 21.5);
    /// rec.tick(1);
    /// rec.set_undefined(temp); // sensor fault
    /// let recording = rec.finish();
    /// assert_eq!(recording.value_at(temp.id(), Tick(1)), &Value::Undefined);
    /// ```
    ///
    /// # Panics
    /// If `signal` belongs to another recorder.
    #[track_caller]
    pub fn set_undefined<T>(&mut self, signal: Signal<T>) {
        self.apply(signal.id, Value::Undefined);
    }

    /// Logs what happened at the current tick, such as an alarm or an operator command. The
    /// snapshot file lists it under its tick, after the changes. A plot has a numbered line where it was, with
    /// the text below, and a [`Sequence`](crate::Sequence) a row. A difference in the log fails the comparison like a difference in values.
    ///
    /// ```
    /// use wavesnap::format::Snapshot;
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, false);
    /// rec.tick(2);
    /// rec.log("operator: start");
    /// rec.tick(3);
    /// rec.set(on, true);
    /// rec.log("raised alarms.noise");
    /// let text = Snapshot::new(rec.finish()).to_string();
    /// assert!(text.ends_with("\
    /// @0
    ///   pump.on=0
    /// @2
    ///   * operator: start
    /// @3
    ///   pump.on=1
    ///   * raised alarms.noise
    /// end @4
    /// "));
    /// ```
    ///
    /// # Panics
    /// If `text` is empty, starts or ends with whitespace, or contains a line break or other
    /// control character.
    #[track_caller]
    pub fn log(&mut self, text: &str) {
        ok(self.builder.log(text));
    }

    /// Records a message without fields at the current tick, from one participant to another, such as a
    /// telegram or a call. [`message_with`](Self::message_with) records one with fields.
    ///
    /// Messages keep their order, also within a tick, and in relation to [log](Self::log) entries. A
    /// message is one moment. If sending and receiving matter separately, record two.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.message("plc", "valve", "open");
    /// rec.tick(2);
    /// rec.message("valve", "plc", "opened");
    /// assert_eq!(rec.finish().messages().len(), 2);
    /// ```
    ///
    /// # Panics
    /// If `from` or `to` is no valid name (they are named like signals), or `name` isn't, or contains a
    /// dot.
    #[track_caller]
    pub fn message(&mut self, from: &str, to: &str, name: &str) {
        self.message_with(from, to, name, &(), |_, ()| {});
    }

    /// Records a message with the fields that `f` samples from `value`, see
    /// [`sample_with`](Self::sample_with). Fields are typed like signals: with the same kinds, units
    /// and tolerances. A field has one kind for all messages of that name. Some of them may lack it: one
    /// that isn't sampled, or is `None`.
    ///
    /// ```
    /// use wavesnap::format::Snapshot;
    /// use wavesnap::{Recorder, Timebase, sample};
    ///
    /// struct Open { position: u8, ramp: std::time::Duration }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let open = Open { position: 80, ramp: std::time::Duration::from_millis(500) };
    /// rec.message_with("plc", "valve", "open", &open, |s, o| {
    ///     sample!(s, o => { position: unit("%").tolerance(2), ramp: unit("ms") });
    /// });
    /// let text = Snapshot::new(rec.finish()).to_string();
    /// assert!(text.ends_with("\
    /// field open.position int u8 unit=%
    /// field open.ramp real prec=0 unit=ms
    ///
    /// @0
    ///   plc -> valve: open position=80 ramp=500
    /// end @1
    ///
    /// tolerance field open.position 2
    /// "));
    /// ```
    ///
    /// # Panics
    /// Like [`message`](Self::message), and if `f` misuses the sampler (see [`Sampler`]).
    #[track_caller]
    pub fn message_with<T: ?Sized>(
        &mut self,
        from: &str,
        to: &str,
        name: &str,
        value: &T,
        f: impl FnOnce(&mut Sampler<'_>, &T),
    ) {
        let index = ok(self.builder.message(from, to, name));
        let fields = self
            .fields
            .get_or_insert_with(|| Box::new(Recorder::new(Timebase::ticks())));
        fields.message_at = Some(self.builder.cursor());
        fields.tick(index as u64);
        fields.builder.clear_group(name);
        fields.sample_with(name, value, f);
    }

    /// The current tick, for panic messages.
    fn now(&self) -> Tick {
        self.message_at.unwrap_or(self.builder.cursor())
    }

    /// Finishes recording. The recording ends after the current tick: `end = cursor + 1`.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.tick(41);
    /// assert_eq!(rec.finish().end(), Tick(42)); // covers ticks 0..=41
    /// ```
    ///
    /// # Panics
    /// If the current tick is `u64::MAX`.
    #[must_use]
    #[track_caller]
    pub fn finish(mut self) -> Recording {
        for (id, unit) in std::mem::take(&mut self.durations) {
            // Where there is a tolerance, the values don't matter: tiny differences must not change the
            // file.
            let tolerances = self
                .decl(id)
                .tolerance
                .changes()
                .iter()
                .map(|(_, units)| *units);
            let mut nanos: Vec<i64> = tolerances.filter(|units| *units != 0).collect();
            nanos.extend(self.builder.exact_reals(id));
            let (unit, prec, divisor) = if let Some(unit) = unit {
                let (prec, divisor) = sample::duration_prec(&unit, nanos);
                (unit, prec, divisor)
            } else {
                let (unit, divisor) = sample::duration_unit(nanos);
                (unit.into(), 0, divisor)
            };
            self.builder.rescale_real(id, prec, divisor);
            let current = ok(self.builder.unit_mut(id));
            *current = Some(unit);
        }
        if let Some(fields) = self.fields.take() {
            self.builder.set_fields(fields.finish());
        }
        let Some(end) = self.builder.cursor().0.checked_add(1) else {
            fail("can't end a recording after tick u64::MAX")
        };
        ok(self.builder.finish(Tick(end)))
    }

    #[track_caller]
    fn decl(&self, id: SignalId) -> &SignalDecl {
        ok(self.builder.decl(id))
    }

    #[track_caller]
    fn real_prec(&self, id: SignalId) -> u8 {
        match self.decl(id).kind {
            Kind::Real { prec } => prec,
            _ => unreachable!("Signal<Real> always refers to a real signal"),
        }
    }

    #[track_caller]
    fn apply(&mut self, id: SignalId, value: Value) {
        let cursor = self.now();
        if let Err(e) = self.builder.set(id, value) {
            fail(format_args!("{e} at {cursor}"));
        }
    }
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recorder")
            .field("cursor", &self.builder.cursor())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::Event;

    fn rec() -> Recorder {
        Recorder::new(Timebase::ticks())
    }

    /// The fields of each message, as in the snapshot file.
    fn messages(w: &Recording) -> Vec<String> {
        let text = crate::format::Snapshot::new(w.clone()).to_string();
        let lines = text.lines().filter_map(|l| l.split_once(": "));
        lines
            .filter(|(who, _)| who.contains("->"))
            .map(|(_, m)| m.to_owned())
            .collect()
    }

    #[test]
    fn a_message_only_has_its_own_fields() {
        let mut rec = rec();
        let two = |rec: &mut Recorder, name: &str, a: Option<u8>, b: u8| {
            rec.message_with("x", "y", name, &(a, b), |s, (a, b)| {
                s.field("a", *a);
                if *b > 0 {
                    s.field("b", *b);
                }
            });
        };
        two(&mut rec, "m", Some(1), 1);
        two(&mut rec, "other", Some(9), 9);
        two(&mut rec, "m", Some(1), 0); // not sampled
        two(&mut rec, "m", None, 1);
        rec.message("x", "y", "m");
        two(&mut rec, "m", Some(1), 1);
        assert_eq!(
            messages(&rec.finish()),
            [
                "m a=1 b=1",
                "other a=9 b=9",
                "m a=1",
                "m b=1",
                "m",
                "m a=1 b=1"
            ]
        );
    }

    #[test]
    fn messages_and_log_entries_keep_their_order() {
        let mut rec = rec();
        rec.log("first");
        rec.message("x", "y", "a");
        rec.message("x.1", "x.1", "b");
        rec.log("then");
        rec.message("x", "y", "c");
        rec.tick(1);
        rec.log("last");
        let w = rec.finish();
        let events: Vec<_> = (w.events().iter())
            .map(|e| match e {
                Event::Message(_, m) => &*m.name,
                Event::Log(e) => &*e.text,
            })
            .collect();
        assert_eq!(events, ["first", "a", "b", "then", "c", "last"]);
        assert_eq!(w.fields(), []);
    }

    #[test]
    #[should_panic(expected = "signal `m.a`: int value 300 out of range 0..=255 at @7")]
    fn panics_name_the_tick_of_the_message() {
        let mut rec = rec();
        rec.message("x", "y", "other");
        rec.tick(7);
        rec.message_with("x", "y", "m", &(), |s, ()| {
            s.field("a", 3_u8);
        });
        rec.message_with("x", "y", "m", &(), |s, ()| {
            s.field("a", 300_u16);
        });
    }

    #[test]
    #[should_panic(expected = "invalid message name \"a.b\": use A-Z a-z 0-9 _")]
    fn message_names_have_no_dots() {
        rec().message("x", "y", "a.b");
    }

    #[test]
    #[should_panic(expected = "invalid receiver \"y z\": use A-Z a-z 0-9 _ and dots")]
    fn participants_are_named_like_signals() {
        rec().message("x.1", "y z", "a");
    }

    #[test]
    #[should_panic(expected = "contains control characters")]
    fn units_are_one_line() {
        let mut rec = rec();
        let p = rec.real("p", 1);
        rec.unit(p, "\u{1b}[31m");
    }

    #[test]
    fn typed_conversions() {
        let mut recorder = rec();
        let flag = recorder.bool("b");
        let byte = recorder.int::<u8>("u");
        let signed = recorder.int::<i64>("i");
        let pressure = recorder.real("x", 2);
        let message = recorder.text("t");
        let state = recorder.enumeration("e", ["Idle"]);
        recorder.set(flag, true);
        recorder.set(byte, 255);
        recorder.set(signed, -5);
        recorder.set(pressure, 1.005);
        recorder.set(message, "hello world");
        recorder.set(state, "Run");
        let recording = recorder.finish();

        assert_eq!(recording.value_at(flag.id(), Tick(0)), &Value::Bool(true));
        assert_eq!(recording.value_at(byte.id(), Tick(0)), &Value::Int(255));
        assert_eq!(recording.value_at(signed.id(), Tick(0)), &Value::Int(-5));
        assert_eq!(
            recording.value_at(pressure.id(), Tick(0)),
            &Value::Real(100)
        );
        assert_eq!(
            recording.value_at(message.id(), Tick(0)),
            &Value::Text("hello world".into())
        );
        assert_eq!(recording.value_at(state.id(), Tick(0)), &Value::Enum(1));
        assert_eq!(
            recording.decl(byte.id()).kind,
            Kind::Int {
                signed: false,
                bits: 8
            }
        );
        assert_eq!(
            recording.decl(state.id()).kind,
            Kind::Enum {
                variants: vec!["Idle".into(), "Run".into()]
            }
        );
    }

    #[test]
    fn end_is_after_last_tick() {
        let mut r = rec();
        r.tick(41);
        assert_eq!(r.finish().end(), Tick(42));
        assert_eq!(rec().finish().end(), Tick(1));
    }

    #[test]
    fn unit_and_tolerance() {
        let mut r = rec();
        let p = r.real("p", 2);
        r.unit(p, "bar");
        r.tolerance(p, 0.05);
        let w = r.finish();
        assert_eq!(w.decl(p.id()).unit.as_deref(), Some("bar"));
        assert_eq!(w.decl(p.id()).tolerance.changes(), [(Tick(0), 5)]);
    }

    #[test]
    fn last_write_in_tick_wins() {
        let mut r = rec();
        let n = r.int::<u8>("n");
        r.set(n, 1);
        r.set(n, 2);
        r.tick(1);
        r.set(n, 3);
        r.set(n, 2);
        let w = r.finish();
        assert_eq!(w.trace(n.id()).changes(), [(Tick(0), Value::Int(2))]);
    }

    #[test]
    #[should_panic(expected = "wavesnap: time can't go backwards: from @5 to @4")]
    fn panics_on_backwards_tick() {
        let mut r = rec();
        r.tick(5);
        r.tick(4);
    }

    #[test]
    #[should_panic(expected = "wavesnap: invalid signal path \"a-b\": invalid character '-'")]
    fn panics_on_invalid_path() {
        rec().bool("a-b");
    }

    #[test]
    #[should_panic(expected = "wavesnap: signal `a` is already declared")]
    fn panics_on_duplicate() {
        let mut r = rec();
        r.bool("a");
        r.bool("a");
    }

    #[test]
    #[should_panic(expected = "wavesnap: signal `a.b` conflicts with `a`")]
    fn panics_on_group_conflict() {
        let mut r = rec();
        r.bool("a");
        r.bool("a.b");
    }

    #[test]
    #[should_panic(expected = "wavesnap: signal `x`: prec must be at most 9, got 10")]
    fn panics_on_prec() {
        rec().real("x", 10);
    }

    #[test]
    #[should_panic(expected = "wavesnap: signal `x`: NaN: value is NaN or infinite")]
    fn panics_on_nan() {
        let mut r = rec();
        let x = r.real("x", 2);
        r.set(x, f64::NAN);
    }

    #[test]
    #[should_panic(expected = "wavesnap: signal `x`: inf: value is NaN or infinite")]
    fn panics_on_infinity() {
        let mut r = rec();
        let x = r.real("x", 2);
        r.set(x, f64::INFINITY);
    }

    #[test]
    #[should_panic(expected = "value is out of range for fixed point")]
    fn panics_on_real_overflow() {
        let mut r = rec();
        let x = r.real("x", 9);
        r.set(x, 1e12);
    }

    #[test]
    #[should_panic(expected = "wavesnap: signal `e`: enum variant label is empty")]
    fn panics_on_empty_label() {
        let mut r = rec();
        let e = r.enumeration("e", [] as [&str; 0]);
        r.set(e, "");
    }

    #[test]
    #[should_panic(
        expected = "signal `raw` is an int, its tolerance must be a whole number, got 0.5"
    )]
    fn panics_on_a_fractional_tolerance_of_an_int() {
        let mut r = Recorder::new(Timebase::ticks());
        let raw = r.int::<u16>("raw");
        r.tolerance(raw, 0.5);
    }

    /// Rounded, a tolerance could silently become 0.
    #[test]
    fn a_tolerance_fits_the_precision() {
        let tolerance = |prec, tolerance: f64| {
            let mut r = Recorder::new(Timebase::ticks());
            let p = r.real("p", prec);
            r.apply_tolerance(p.id, tolerance)?;
            Ok(r.finish().signals()[0].tolerance.at(Tick(0)))
        };
        let error = |text: &str| Err(text.to_owned());
        assert_eq!(tolerance(2, 0.05), Ok(5));
        assert_eq!(tolerance(1, 0.1 + 0.2), Ok(3), "calculated in floats");
        assert_eq!(tolerance(9, 0.000_000_001), Ok(1));
        assert_eq!(tolerance(0, 0.0), Ok(0));
        assert_eq!(
            tolerance(1, 0.04),
            error("signal `p` has prec(1), its tolerance 0.04 needs prec(2)")
        );
        assert_eq!(
            tolerance(0, 2.125),
            error("signal `p` has prec(0), its tolerance 2.125 needs prec(3)")
        );
        assert_eq!(
            tolerance(2, 1.0 / 3.0),
            error("signal `p`: tolerance 0.3333333333333333 has too many decimal places")
        );
    }

    #[test]
    fn a_tolerance_applies_until_the_next_one() {
        let mut r = Recorder::new(Timebase::ticks());
        r.tick(2);
        let p = r.real("p", 2);
        r.tolerance(p, 0.05); // before the first value: from the start
        r.set(p, 1.0);
        r.tick(4);
        r.tolerance(p, 0.2);
        r.tolerance(p, 0.3); // the last one counts
        r.tick(6);
        r.tolerance(p, 0.3); // no change
        r.tick(8);
        r.tolerance(p, 0);
        let w = r.finish();
        let tolerance = &w.decl(p.id()).tolerance;
        assert_eq!(
            tolerance.changes(),
            [(Tick(0), 5), (Tick(4), 30), (Tick(8), 0)]
        );
        let at = |t| tolerance.at(Tick(t));
        assert_eq!(
            (at(0), at(3), at(4), at(7), at(8), at(99)),
            (5, 5, 30, 30, 0, 0)
        );
        // Back to the one before is no change either.
        let mut r = Recorder::new(Timebase::ticks());
        let n = r.int::<u8>("n");
        r.set(n, 1);
        r.tick(1);
        r.tolerance(n, 2);
        r.tolerance(n, 0);
        assert!(r.finish().decl(n.id()).tolerance.is_zero());
    }

    #[test]
    #[should_panic(expected = "tolerance must not be negative, got -3")]
    fn panics_on_a_negative_tolerance_of_an_int() {
        let mut r = Recorder::new(Timebase::ticks());
        let raw = r.int::<u16>("raw");
        r.tolerance(raw, -3);
    }

    #[test]
    #[should_panic(expected = "tolerance must not be negative")]
    fn panics_on_negative_tolerance() {
        let mut r = rec();
        let x = r.real("x", 2);
        r.tolerance(x, -0.1);
    }

    #[test]
    #[should_panic(expected = "handle from another recorder")]
    fn panics_on_foreign_handle() {
        let mut other = rec();
        other.bool("a");
        let b = other.bool("b");
        rec().set(b, true);
    }

    #[test]
    fn panic_location_is_the_caller() {
        let mut r = rec();
        r.tick(5);
        std::panic::set_hook(Box::new(|info| {
            let location = info.location().map(|l| (l.file().to_owned(), l.line()));
            LOCATION.with(|l| *l.borrow_mut() = location);
        }));
        let expected_line = line!() + 1;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.tick(4)));
        let _ = std::panic::take_hook();
        assert!(result.is_err());
        let location = LOCATION.with(|l| l.borrow().clone());
        assert_eq!(location, Some((file!().to_owned(), expected_line)));
    }

    thread_local! {
        static LOCATION: std::cell::RefCell<Option<(String, u32)>> =
            const { std::cell::RefCell::new(None) };
    }
}
