//! Recording from test code.
//!
//! [`Recorder`] wraps the crate-private builder with a typed API: declaring a signal returns a
//! [`Signal<T>`] handle, and [`Recorder::set`] only accepts values of the matching Rust type.
//! Everything the builder rejects becomes a panic at the caller's location.

mod sample;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::marker::PhantomData;
use std::panic::Location;

#[doc(hidden)]
pub use sample::autoref;
pub use sample::{Field, SampleValue, Sampler};

use crate::annotation::{Annotation, AnnotationKind, Edge, EdgeSpec, Event, Trigger};
use crate::recording::Recording;
use crate::recording::builder::RecordingBuilder;
use crate::signal::{Interpolation, Kind, Radix, Scale, SignalDecl, SignalId, SignalPath};
use crate::time::{Tick, Timebase};
use crate::value::{Value, quantize, value_from_text};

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
    /// Markers and rulers, resolved in [`finish`](Self::finish) when all signals are known.
    annotations: Vec<PendingAnnotation>,
    /// `Duration` signals without precision, recorded in nanoseconds, with their unit if given;
    /// [`finish`](Self::finish) picks what is missing.
    durations: BTreeMap<SignalId, Option<Box<str>>>,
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

/// Types drawn as plots: the integer types and [`Real`]. Used by [`Recorder::scale`].
pub trait NumericType: SignalType {}

impl NumericType for Real {}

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
        impl sealed::Sealed for $t {}
        impl SignalType for $t {
            type Arg<'a> = $t;
            fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
                Raw::Int(i128::from(arg))
            }
        }
        impl NumericType for $t {}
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
        impl sealed::Sealed for $t {}
        impl SignalType for $t {
            type Arg<'a> = $t;
            fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
                Raw::Int(i128::try_from(arg).expect("at most 64 bits"))
            }
        }
        impl NumericType for $t {}
        impl IntType for $t {
            const SIGNED: bool = $signed;
            const BITS: u8 = 64;
        }
    )*};
}

size_type!(usize: false, isize: true);

/// A marker or ruler as declared.
struct PendingAnnotation {
    label: Box<str>,
    events: Vec<Event>,
    location: &'static Location<'static>,
}

/// Panics for a marker or ruler, naming where it was declared.
fn fail_at(location: &Location, label: &str, err: impl fmt::Display) -> ! {
    panic!("wavesnap: `{label}` (at {location}): {err}")
}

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
            annotations: Vec::new(),
        }
    }

    #[track_caller]
    fn declare<T>(&mut self, path: &str, kind: Kind) -> Signal<T> {
        let path = match SignalPath::new(path) {
            Ok(p) => p,
            Err(e) => fail(format_args!("invalid signal path {path:?}: {e}")),
        };
        Signal {
            id: ok(self.declare_decl(SignalDecl::new(path, kind), None)),
            _type: PhantomData,
        }
    }

    /// Declares through the builder, then applies `tolerance` (a chained `.tolerance()`).
    /// The one declaration path for both typed handles and the sampler.
    fn declare_decl(
        &mut self,
        decl: SignalDecl,
        tolerance: Option<f64>,
    ) -> Result<SignalId, String> {
        let id = self.builder.declare(decl).map_err(|e| e.to_string())?;
        if let Some(tolerance) = tolerance {
            self.apply_tolerance(id, tolerance)?;
        }
        Ok(id)
    }

    fn apply_tolerance(&mut self, id: SignalId, tolerance: f64) -> Result<(), String> {
        let decl = self.builder.decl(id).map_err(|e| e.to_string())?;
        let Kind::Real { prec } = decl.kind else {
            return Err(format!(
                "signal `{}` is a {}, tolerance needs a real signal",
                decl.path,
                decl.kind.keyword()
            ));
        };
        let units = quantize(tolerance, prec).map_err(|e| format!("tolerance {tolerance}: {e}"))?;
        if units < 0 {
            return Err(format!("tolerance must not be negative, got {tolerance}"));
        }
        let (_, compare) = self.builder.hints_mut(id).map_err(|e| e.to_string())?;
        compare.tolerance = units;
        Ok(())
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

    /// Sets the physical unit shown in renders. Display only.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let p = rec.real("pump.pressure", 2);
    /// rec.unit(p, "bar");
    /// assert_eq!(rec.finish().decl(p.id()).display.unit.as_deref(), Some("bar"));
    /// ```
    ///
    /// # Panics
    /// If `unit` contains control characters, or `signal` belongs to another recorder.
    #[track_caller]
    pub fn unit<T>(&mut self, signal: Signal<T>, unit: &str) {
        ok(one_line("unit", unit));
        let (display, _) = ok(self.builder.hints_mut(signal.id));
        display.unit = Some(unit.into());
    }

    /// Sets the radix integers are shown in. Display only; files always store decimal.
    ///
    /// ```
    /// use wavesnap::{Radix, Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let status = rec.int::<u16>("plc.status_word");
    /// rec.radix(status, Radix::Hex);
    /// assert_eq!(rec.finish().decl(status.id()).display.radix, Radix::Hex);
    /// ```
    ///
    /// # Panics
    /// If `signal` belongs to another recorder.
    #[track_caller]
    pub fn radix<T: IntType>(&mut self, signal: Signal<T>, radix: Radix) {
        let (display, _) = ok(self.builder.hints_mut(signal.id));
        display.radix = radix;
    }

    /// Sets the y-axis of the signal's plot, e.g. [`Scale::SymLog`] for values spanning several
    /// orders of magnitude. Display only.
    ///
    /// ```
    /// use wavesnap::{Recorder, Scale, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let flow = rec.real("pump.flow", 3);
    /// rec.scale(flow, Scale::SymLog);
    /// assert_eq!(rec.finish().decl(flow.id()).display.scale, Scale::SymLog);
    /// ```
    ///
    /// # Panics
    /// If `signal` belongs to another recorder.
    #[track_caller]
    pub fn scale<T: NumericType>(&mut self, signal: Signal<T>, scale: Scale) {
        let (display, _) = ok(self.builder.hints_mut(signal.id));
        display.scale = scale;
    }

    /// Sets how the signal's plot connects its values, e.g. [`Interpolation::Linear`] for samples
    /// of a continuous signal. Display only.
    ///
    /// ```
    /// use wavesnap::{Interpolation, Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let raw = rec.int::<i16>("ai.raw");
    /// rec.interpolation(raw, Interpolation::Linear);
    /// assert_eq!(rec.finish().decl(raw.id()).display.interpolation, Interpolation::Linear);
    /// ```
    ///
    /// # Panics
    /// If `signal` belongs to another recorder.
    #[track_caller]
    pub fn interpolation<T: NumericType>(
        &mut self,
        signal: Signal<T>,
        interpolation: Interpolation,
    ) {
        let (display, _) = ok(self.builder.hints_mut(signal.id));
        display.interpolation = interpolation;
    }

    /// Draws `guide` as a dashed line in the plot of `target` instead of in its own plot, e.g. a
    /// limit or setpoint next to the measured value. Display only.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let level = rec.int::<u16>("tank.level");
    /// let high = rec.int::<u16>("tank.high");
    /// rec.guide(high, level);
    /// let w = rec.finish();
    /// assert_eq!(w.decl(high.id()).display.guide.as_ref().map(|p| p.as_str()), Some("tank.level"));
    /// ```
    ///
    /// # Panics
    /// If a signal belongs to another recorder.
    #[track_caller]
    pub fn guide<T: NumericType, U: NumericType>(&mut self, guide: Signal<T>, target: Signal<U>) {
        let path = self.decl(target.id).path.clone();
        let (display, _) = ok(self.builder.hints_mut(guide.id));
        display.guide = Some(path);
    }

    /// Sets the allowed absolute difference when comparing, rounded to the signal's `prec`.
    ///
    /// Values within the tolerance of the accepted snapshot count as equal. The default is 0:
    /// exact match after rounding. See [`CompareHint`](crate::CompareHint) for why the test code,
    /// not the snapshot file, is the authority.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let p = rec.real("pump.pressure", 2);
    /// rec.tolerance(p, 0.05);
    /// assert_eq!(rec.finish().decl(p.id()).compare.tolerance, 5); // in units of 0.01
    /// ```
    ///
    /// # Panics
    /// If `tolerance` is negative, NaN or infinite, or `signal` belongs to another recorder.
    #[track_caller]
    pub fn tolerance(&mut self, signal: Signal<Real>, tolerance: f64) {
        ok(self.apply_tolerance(signal.id, tolerance));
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

    /// Describes what the recording shows, in one line. Shown above the plots and in the
    /// snapshot file's header.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.describe("pump starts after 3 cycles");
    /// assert_eq!(rec.finish().description(), Some("pump starts after 3 cycles"));
    /// ```
    ///
    /// # Panics
    /// If `text` contains a line break or other control character.
    #[track_caller]
    pub fn describe(&mut self, text: &str) {
        ok(one_line("description", text));
        self.builder.describe(text);
    }

    /// Logs what happened at the current tick, such as an alarm or an operator command. The
    /// snapshot file lists it under its tick, after the changes; images list it below the
    /// plots. A difference in the log fails the comparison like a difference in values.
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

    /// Marks every occurrence of `at` with a labelled line.
    ///
    /// The signal may be declared later; it's looked up in [`finish`](Self::finish).
    ///
    /// ```
    /// use wavesnap::{Event, Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.marker("start", Event::rise("pump.on"));
    /// rec.set(on, false);
    /// rec.tick(3);
    /// rec.set(on, true);
    /// let _ = rec.finish();
    /// ```
    ///
    /// # Panics
    /// If `label` contains control characters. In [`finish`](Self::finish), if the signal doesn't
    /// exist or the event doesn't fit it.
    #[track_caller]
    pub fn marker(&mut self, label: &str, at: Event) {
        ok(one_line("label", label));
        self.annotations.push(PendingAnnotation {
            label: label.into(),
            events: vec![at],
            location: Location::caller(),
        });
    }

    /// Measures from each occurrence of `from` to the next occurrence of `to`, unless `from`
    /// occurs again first. Shown as a labelled distance, in time if the period is known.
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Event, Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    /// let (input, output) = (rec.bool("input"), rec.bool("output"));
    /// rec.ruler("delay", Event::rise("input"), Event::rise("output"));
    /// for cycle in 0..10 {
    ///     rec.tick(cycle);
    ///     rec.set(input, cycle >= 2);
    ///     rec.set(output, cycle >= 7); // delay: 50 ms
    /// }
    /// let _ = rec.finish();
    /// ```
    ///
    /// # Panics
    /// If `label` contains control characters. In [`finish`](Self::finish), if a signal doesn't
    /// exist or an event doesn't fit it.
    #[track_caller]
    pub fn ruler(&mut self, label: &str, from: Event, to: Event) {
        ok(one_line("label", label));
        self.annotations.push(PendingAnnotation {
            label: label.into(),
            events: vec![from, to],
            location: Location::caller(),
        });
    }

    /// The trigger for `event`, or why there is none.
    fn trigger(&mut self, event: &Event) -> Result<Trigger, String> {
        let id = self
            .builder
            .lookup(&event.path)
            .ok_or_else(|| format!("unknown signal `{}`", event.path))?;
        let edge =
            match &event.edge {
                EdgeSpec::Rise => Edge::Rise,
                EdgeSpec::Fall => Edge::Fall,
                EdgeSpec::Change => Edge::Change,
                EdgeSpec::Becomes(text) => {
                    // An enum label that never occurred is declared, so the marker can stay empty.
                    if matches!(self.decl(id).kind, Kind::Enum { .. }) {
                        self.builder
                            .intern_variant(id, text)
                            .map_err(|e| e.to_string())?;
                    }
                    let decl = self.decl(id);
                    Edge::Becomes(value_from_text(&decl.kind, text).ok_or_else(|| {
                        format!("`{text}` is not a {} value", decl.kind.keyword())
                    })?)
                }
            };
        Ok(Trigger { id, edge })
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
    /// If the current tick is `u64::MAX`, or for a [`marker`](Self::marker) or
    /// [`ruler`](Self::ruler) that doesn't fit the recorded signals.
    #[must_use]
    #[track_caller]
    pub fn finish(mut self) -> Recording {
        // First, as events refer to values in the final unit.
        for (id, unit) in std::mem::take(&mut self.durations) {
            // With a tolerance, the values don't matter: tiny differences must not change the file.
            let nanos: Vec<i64> = match self.decl(id).compare.tolerance {
                0 => self.builder.reals(id).collect(),
                tolerance => vec![tolerance],
            };
            let (unit, prec, divisor) = if let Some(unit) = unit {
                let (prec, divisor) = sample::duration_prec(&unit, nanos);
                (unit, prec, divisor)
            } else {
                let (unit, divisor) = sample::duration_unit(nanos);
                (unit.into(), 0, divisor)
            };
            self.builder.rescale_real(id, prec, divisor);
            let (display, _) = ok(self.builder.hints_mut(id));
            display.unit = Some(unit);
        }
        for pending in std::mem::take(&mut self.annotations) {
            let resolved: Result<Vec<Trigger>, String> =
                pending.events.iter().map(|e| self.trigger(e)).collect();
            let kind = match resolved.as_deref() {
                Ok([at]) => AnnotationKind::Marker(at.clone()),
                Ok([from, to]) => AnnotationKind::Ruler(from.clone(), to.clone()),
                Ok(_) => unreachable!("markers have one event, rulers two"),
                Err(e) => fail_at(pending.location, &pending.label, e),
            };
            let annotation = Annotation {
                label: pending.label.clone(),
                kind,
            };
            if let Err(e) = self.builder.annotate(annotation) {
                fail_at(pending.location, &pending.label, e);
            }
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
        let cursor = self.builder.cursor();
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

    fn rec() -> Recorder {
        Recorder::new(Timebase::ticks())
    }

    #[test]
    #[should_panic(expected = "description \"two\\nlines\" contains control characters")]
    fn descriptions_are_one_line() {
        rec().describe("two\nlines");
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
    fn hints() {
        let mut r = rec();
        let p = r.real("p", 2);
        let n = r.int::<u16>("n");
        r.unit(p, "bar");
        r.tolerance(p, 0.05);
        r.radix(n, Radix::Hex);
        let w = r.finish();
        assert_eq!(w.decl(p.id()).display.unit.as_deref(), Some("bar"));
        assert_eq!(w.decl(p.id()).compare.tolerance, 5);
        assert_eq!(w.decl(n.id()).display.radix, Radix::Hex);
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
    fn markers_and_rulers_resolve_at_finish() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.marker("on", Event::rise("a")); // `a` doesn't exist yet
        rec.ruler(
            "run",
            Event::becomes("s", "Run"),
            Event::becomes("s", "Stop"),
        );
        let a = rec.bool("a");
        let s = rec.enumeration("s", ["Idle"]);
        rec.set(a, false);
        rec.set(s, "Idle");
        let w = rec.finish();
        assert_eq!(w.annotations().len(), 2);
        // Labels used only by a ruler are declared, so the ruler can stay empty.
        let Kind::Enum { variants } = &w.decl(s.id()).kind else {
            panic!()
        };
        assert_eq!(variants.as_slice(), ["Idle", "Run", "Stop"].map(Into::into));
    }

    #[test]
    #[should_panic(expected = "`start` (at wavesnap/src/record.rs:")]
    fn unknown_marker_signal_panics_at_its_declaration() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.marker("start", Event::rise("missing"));
        let _ = rec.finish();
    }

    #[test]
    #[should_panic(expected = "rise and fall need a bool signal, `n` is int")]
    fn rise_on_an_int_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        let n = rec.int::<u8>("n");
        rec.set(n, 1);
        rec.marker("start", Event::rise("n"));
        let _ = rec.finish();
    }

    #[test]
    #[should_panic(expected = "`2.5` is not a int value")]
    fn becomes_with_a_wrong_value_panics() {
        let mut rec = Recorder::new(Timebase::ticks());
        let n = rec.int::<u8>("n");
        rec.set(n, 1);
        rec.marker("half", Event::becomes("n", 2.5));
        let _ = rec.finish();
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
