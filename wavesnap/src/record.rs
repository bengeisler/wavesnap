//! What you need to record the fields of a struct, and the types behind [`Recorder`].

pub(crate) mod sample;

use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Range;
use std::time::Duration;

#[doc(hidden)]
pub use sample::autoref;
pub use sample::{Field, SampleValue, Sampler};

use crate::amount::{Amount, is_exact};
use crate::annotation::{Edge, crossing, occurrences, resolve};
use crate::recording::Recording;
use crate::recording::builder::{BuildError, RecordingBuilder};
use crate::recording::over;
use crate::recording::over::Moment;
use crate::recording::part::Part;
use crate::register::Register;
use crate::signal::{Kind, MAX_PREC, SignalDecl, SignalId, SignalPath};
use crate::time::{Tick, Timebase};
use crate::value::{Value, quantize};

/// Collects what happens during a test, and makes a [`Recording`] of it.
///
/// Create one for each test. Then run your system cycle by cycle: [`tick`](Self::tick) says which cycle it is, and after it
/// you record the values. At the end, [`finish`](Self::finish) gives you the recording.
///
/// There are two ways to record values. If your system is a struct, [`sample_with`](Self::sample_with) reads its fields:
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Recorder, Timebase, sample};
///
/// struct Pump { on: bool, pressure: f64 }
///
/// let mut pump = Pump { on: false, pressure: 0.0 };
/// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
/// for t in 0..10 {
///     pump.on = t >= 3;
///     rec.tick(t);
///     rec.sample_with("pump", &pump, |s, pump| {
///         sample!(s, pump => { on, pressure: prec(2).unit("bar") });
///     });
/// }
/// let recording = rec.finish();
/// assert_eq!(recording.signals().len(), 2);
/// ```
///
/// Otherwise, declare each signal first, and then [`set`](Self::set) its values:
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
///     rec.set(pressure, if t < 3 { 0.0 } else { 1.5 });
/// }
/// let recording = rec.finish();
/// assert_eq!(recording.signals().len(), 2);
/// ```
///
/// Things that aren't signals have methods of their own: [`message`](Self::message) for what one side sends to another, and
/// [`log`](Self::log) for what the system reports.
///
/// A signal keeps its value until you set another one. If you set a signal several times in the same tick, only the last
/// value counts.
///
/// # Panics
///
/// Mistakes in a test panic, and the message names the line in your test. Examples are two signals with the same name, a
/// value that isn't a number (`NaN`), or a tick that is earlier than the one before:
///
/// ```should_panic
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// rec.tick(5);
/// rec.tick(4); // panics: "wavesnap: time can't go backwards: from @5 to @4"
/// ```
pub struct Recorder {
    builder: RecordingBuilder,
    /// Sampler caches, per `sample_with` prefix.
    samplers: HashMap<String, sample::SamplerState>,
    /// Records the fields of messages, with their positions as ticks.
    fields: Option<Box<Recorder>>,
    /// When recording fields: the tick of the message, for panic messages.
    message_at: Option<Tick>,
    /// What it is recorded over, if not over time.
    over: Option<Position>,
    /// The time stamp of each tick, if it is recorded [`at`](Self::at) times.
    times: Vec<Duration>,
    /// Whether it is recorded with [`tick`](Self::tick).
    has_ticks: bool,
    time_tolerance: Duration,
    trigger: Option<Start>,
}

struct Position {
    path: SignalPath,
    /// From one point to the next one; `None` if each tick is a point.
    step: Option<Amount>,
    /// After how much it starts again at 0, if it does.
    turn: Option<Amount>,
    /// The values before they were rounded, as the other signals are calculated from them.
    exact: Vec<(Tick, f64)>,
}

impl Position {
    /// Forgets everything else than `ticks`, and counts from the first of them.
    fn cut(&mut self, ticks: &Range<Tick>) {
        let start = self.exact.partition_point(|(tick, _)| *tick <= ticks.start);
        // The last one before is still valid.
        self.exact.drain(..start.saturating_sub(1));
        self.exact.retain(|(tick, _)| *tick < ticks.end);
        for (tick, _) in &mut self.exact {
            *tick = Tick(tick.0.saturating_sub(ticks.start.0));
        }
    }

    /// The recording over this signal, or this piece of it.
    #[track_caller]
    fn points(self, recording: Recording, piece: Option<over::Piece>) -> Recording {
        match self.step {
            Some(step) => every(&recording, self, step, piece),
            None => ok(recording.with_points_of(self.path)),
        }
    }
}

/// When a recording starts and ends.
#[derive(Debug)]
struct Start {
    edge: Edge,
    /// What ends it, if this happens after the start.
    until: Option<Edge>,
    /// In ticks; `None`: none before, and all after.
    before: Option<u64>,
    after: Option<u64>,
}

impl Start {
    /// The tick at which it starts, and the one that `after` counts from. This is `None` if the recording goes on to the last
    /// tick. Both with the part of the way from the tick before for which it hadn't occurred yet.
    /// Between two time stamps, both can occur one after the other.
    fn find(&self, w: &Recording, has_times: bool) -> Result<(Event, Option<Event>), String> {
        let trigger = resolve(w, &self.edge).map_err(|e| format!("trigger: {e}"))?;
        let start = (occurrences(w, &trigger).first().copied())
            .ok_or_else(|| format!("the trigger never occurs: {}", self.edge))?;
        let start = (start, crossing(w, &trigger, start));
        // At a time stamp, and not on the way to the next one. Without time stamps, an event is always at a tick.
        let place = |(tick, part): Event| {
            if has_times && part.is_nothing() {
                (Tick(tick.0 - 1), Part::ALL)
            } else {
                (tick, part)
            }
        };
        let Some(until) = &self.until else {
            return Ok((place(start), self.after.map(|_| place(start))));
        };
        let trigger = resolve(w, until).map_err(|e| format!("until: {e}"))?;
        // If it never comes, the picture shows what happens instead.
        let end = (occurrences(w, &trigger).into_iter())
            .map(|tick| (tick, crossing(w, &trigger, tick)))
            .find(|(tick, part)| {
                let is_later = has_times && part.compare(start.1).is_gt();
                *tick > start.0 || *tick == start.0 && is_later
            });
        Ok((place(start), end.map(place)))
    }

    /// The ticks that belong to the recording.
    fn ticks(&self, w: &Recording) -> Result<Range<Tick>, String> {
        let ((tick, _), end) = self.find(w, false)?;
        let start = tick.0.checked_sub(self.before.unwrap_or(0));
        let start = start.ok_or_else(|| self.too_short(true, tick.0))?;
        let end = match end {
            None => w.end(),
            Some((tick, _)) => (tick.0.checked_add(self.after.unwrap_or(0)))
                .filter(|last| *last < w.end().0)
                .map(|last| Tick(last + 1))
                .ok_or_else(|| self.too_short(false, w.end().0 - 1 - tick.0))?,
        };
        Ok(Tick(start)..end)
    }

    /// The same if the ticks are at these `times`. It starts between two of them, so the one before belongs to it as well.
    fn times(
        &self,
        w: &Recording,
        times: &[Duration],
        period: Duration,
        is_over: bool,
    ) -> Result<Piece, String> {
        let (trigger, until) = self.find(w, true)?;
        let time_of = |(tick, part): Event| {
            let i = usize::try_from(tick.0).expect("has a time");
            let nanos = |i: usize| i128::try_from(times[i].as_nanos()).expect("below 2^94");
            let time = part.between(nanos(i.saturating_sub(1)), nanos(i));
            let (secs, nanos) = (time / 1_000_000_000, time % 1_000_000_000);
            Duration::new(
                u64::try_from(secs).expect("between two times"),
                u32::try_from(nanos).expect("less than a second"),
            )
        };
        let long = |periods: u64| period.saturating_mul(u32::try_from(periods).unwrap_or(u32::MAX));
        let fits =
            |time: Duration| u64::try_from(time.as_nanos() / period.as_nanos()).unwrap_or(u64::MAX);
        let (first, last) = (times[0], times[times.len() - 1]);
        let (before, after) = (self.before.unwrap_or(0), self.after.unwrap_or(0));
        let at = time_of(trigger);
        let start = (at.checked_sub(long(before)))
            .filter(|start| *start >= first)
            .ok_or_else(|| self.too_short(true, fits(at.saturating_sub(first))))?;
        // The other way round. Without cycles in between, it is known exactly.
        let moment = |event: Event, cycles: u64, time: Duration| {
            if cycles == 0 {
                return event;
            }
            let i = times.partition_point(|other| *other < time);
            let nanos = |time: Duration| i128::try_from(time.as_nanos()).expect("below 2^94");
            let earlier = nanos(times[i.saturating_sub(1)]);
            (
                Tick(i as u64),
                Part::of(earlier, nanos(times[i]), nanos(time)),
            )
        };
        let first_event = moment(trigger, before, start);
        let (mut last_event, mut count) = (None, None);
        let (mut to, mut events_to) = (times.len(), times.len());
        if let Some((event, end)) = until.map(|event| (event, time_of(event))) {
            if end.saturating_add(long(after)) > last {
                return Err(self.too_short(false, fits(last.saturating_sub(end))));
            }
            // It is visible from the next even time on. A crossing is only known to the nanosecond.
            let way = end.saturating_sub(at);
            let periods = fits(way + period.saturating_sub(Duration::from_nanos(2)));
            count = Some(
                before
                    .saturating_add(periods)
                    .saturating_add(after)
                    .saturating_add(1),
            );
            let last = end.saturating_add(long(after));
            last_event = Some(moment(event, after, last));
            let last = if is_over {
                last
            } else {
                at.saturating_add(long(periods)).saturating_add(long(after))
            };
            // One after the end as well, for the values up to there.
            to = (times.partition_point(|time| *time < last) + 1).min(times.len());
            events_to = times.partition_point(|time| *time <= last);
        }
        // The time stamp before the start, as its values are still valid.
        let is_between = |(_, part): Event| u64::from(!part.is_all());
        let from = first_event.0.0 - is_between(first_event);
        let mut ticks = Tick(from)..Tick(to as u64);
        let mut events = first_event.0..Tick(events_to as u64);
        if let Some(last) = last_event.filter(|_| is_over) {
            ticks.end = Tick(last.0.0 + 1);
            events.end = Tick(last.0.0 + 1 - is_between(last));
        }
        let place = |(tick, part): Event| (Tick(tick.0 - from), part);
        Ok(Piece {
            ticks,
            events,
            ends: (place(first_event), last_event.map(place)),
            start,
            count,
        })
    }

    fn too_short(&self, is_before: bool, there: u64) -> String {
        let (wanted, place) = match (is_before, &self.until) {
            (true, _) => (self.before, "before the trigger"),
            (false, None) => (self.after, "after the trigger"),
            (false, Some(_)) => (self.after, "after the end"),
        };
        let wanted = wanted.unwrap_or(0);
        format!("the recording has only {there} cycles {place}, not {wanted}")
    }
}

/// A tick at which something occurs, and for which part of the way from the tick before it hadn't.
type Event = Moment;

/// The piece of data with time stamps that belongs to a recording.
struct Piece {
    ticks: Range<Tick>,
    /// When the log entries and messages that belong to it happen.
    events: Range<Tick>,
    /// Its start and its end, counted from the first of `ticks`.
    ends: over::Piece,
    /// The first even time.
    start: Duration,
    /// How many even times there are, if it doesn't go on to the end.
    count: Option<u64>,
}

/// When a recording with a trigger starts and ends, see [`Recorder::trigger`].
#[derive(Debug)]
pub struct Trigger<'a> {
    start: &'a mut Start,
}

#[allow(
    clippy::return_self_not_must_use,
    clippy::must_use_candidate,
    reason = "it sets an option of the recorder"
)]
impl Trigger<'_> {
    /// Ends the recording when something else happens. Use it if you don't know how long this takes.
    ///
    /// The first time after the trigger counts. The tick at which it happens still belongs to the recording.
    ///
    /// ```
    /// use wavesnap::{Edge, Recorder, Recording, Timebase};
    ///
    /// /// A door that opens and closes again and again. Only the first time is recorded.
    /// fn door(opens_for: u64) -> Recording {
    ///     let mut rec = Recorder::new(Timebase::ticks());
    ///     rec.trigger(Edge::rise("open")).until(Edge::fall("open"));
    ///     let open = rec.bool("open");
    ///     for t in 0..100 {
    ///         rec.tick(t);
    ///         rec.set(open, t % 20 >= 20 - opens_for);
    ///     }
    ///     rec.finish()
    /// }
    /// assert_eq!(door(5).end().0, 5 + 1);
    /// // How long it takes is still compared.
    /// assert_ne!(door(5), door(8));
    /// ```
    ///
    /// If it never happens, the recording goes on to the last cycle. So if a machine gets stuck, you see where.
    pub fn until(self, edge: Edge) -> Self {
        self.start.until = Some(edge);
        self
    }

    /// Also keeps so many cycles before the trigger. Their time is negative.
    ///
    /// The test panics if the recording doesn't have so many.
    pub fn before(self, cycles: u64) -> Self {
        self.start.before = Some(cycles);
        self
    }

    /// Ends the recording so many cycles after the trigger, or after what [`until`](Self::until) says.
    ///
    /// Without both, it goes on to the last cycle. The test panics if the recording doesn't have so many.
    pub fn after(self, cycles: u64) -> Self {
        self.start.after = Some(cycles);
        self
    }
}

/// How a recording over a signal gets its points, see [`Recorder::over`].
#[derive(Debug)]
pub struct Over<'a> {
    step: &'a mut Option<Amount>,
    turn: &'a mut Option<Amount>,
}

impl Over<'_> {
    /// Takes a point each time that the signal passes a multiple of `step`, in its unit. For a duration, `step` is a
    /// [`Duration`] as well. You go on recording every cycle as before.
    ///
    /// Such a point is usually between two cycles. Numbers with decimals are calculated for it, as if they changed steadily
    /// from one cycle to the next. If one of them jumps, say so with [`hold`](crate::record::Field::hold). Everything else
    /// keeps the value of the cycle before.
    ///
    /// # Points where they are needed
    ///
    /// If something happens between two points that one wouldn't see, it gets a point of its own, exactly where it happens:
    ///
    /// - a number that is higher or lower than at both points, by more than its tolerance,
    /// - anything else that comes and goes again, such as a short pulse,
    /// - what has changed while the signal stands still.
    ///
    /// Such a point is no difference in itself. Only its values are compared.
    ///
    /// # Limits
    ///
    /// - If the signal goes back, it passes the same points again. They are compared with the way back.
    /// - If the signal starts again at 0, such as the angle of an axis after 360°, use [`modulo`](Self::modulo).
    /// - Messages and log entries belong to the last point before them.
    ///
    /// When the recording is finished, the test panics if `step` has more decimal places than the signal, or if there is no
    /// point.
    ///
    /// # Panics
    /// If `step` isn't larger than 0.
    #[track_caller]
    #[allow(
        clippy::return_self_not_must_use,
        clippy::must_use_candidate,
        reason = "it sets an option of the recorder"
    )]
    pub fn every(self, step: impl Into<Amount>) -> Self {
        let step = step.into();
        if !step.is_positive() {
            fail(format_args!("there can't be a point every {step}"));
        }
        *self.step = Some(step);
        self
    }

    /// Says that the signal starts again at 0 after each `turn`, as a modulo axis does after 360°. Without it, wavesnap takes
    /// this for a movement back, past all points in between.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.over("angle").every(90.0).modulo(360.0);
    /// let angle = rec.real("angle", 1);
    /// for t in 0..60 {
    ///     rec.tick(t);
    ///     rec.set(angle, t as f64 * 10.0 % 360.0);
    /// }
    /// let recording = rec.finish();
    /// let angles: Vec<&Value> = (0..7).map(|t| recording.value_at(angle.id(), Tick(t))).collect();
    /// let expected = [0, 900, 1800, 2700, 0, 900, 1800].map(Value::Real);
    /// assert_eq!(angles, expected.each_ref());
    /// ```
    ///
    /// When the recording is finished, the test panics if a turn isn't a multiple of the distance between two points.
    ///
    /// # Panics
    /// If `turn` isn't larger than 0.
    #[track_caller]
    #[allow(
        clippy::return_self_not_must_use,
        clippy::must_use_candidate,
        reason = "it sets an option of the recorder"
    )]
    pub fn modulo(self, turn: impl Into<Amount>) -> Self {
        let turn = turn.into();
        if !turn.is_positive() {
            fail(format_args!("a signal can't start again after {turn}"));
        }
        *self.turn = Some(turn);
        self
    }
}

/// A signal that you have declared. You need it to [`set`](Recorder::set) values.
///
/// It knows which values fit, so the compiler finds mistakes:
///
/// ```compile_fail
/// use wavesnap::{Recorder, Timebase};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// rec.set(on, 1.5); // error: this signal takes a bool
/// ```
pub struct Signal<T> {
    id: SignalId,
    _type: PhantomData<fn() -> T>,
}

impl<T> Signal<T> {
    /// With this, you can read the values of the signal from the finished recording.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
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

/// The type of a [`Signal`] from [`Recorder::real`]. Its values are `f64`.
#[derive(Debug, Clone, Copy)]
pub struct Real;

/// The type of a [`Signal`] from [`Recorder::text`]. Its values are `&str`.
#[derive(Debug, Clone, Copy)]
pub struct Text;

/// The type of a [`Signal`] from [`Recorder::enumeration`]. Its values are the names of the states, as `&str`.
#[derive(Debug, Clone, Copy)]
pub struct Enum;

/// A message on its way, from [`Recorder::send`]. You need it to record that it [arrives](Recorder::arrive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sent(usize);

/// Seals [`SignalType`]: the trait is public, but only this crate can implement it.
mod sealed {
    #[cfg(not(test))]
    pub trait Sealed {}
    /// So that no type is forgotten when testing.
    #[cfg(test)]
    pub trait Sealed: crate::invariants::ByHand {}

    /// What a typed argument turns into before the recorder converts it to a `Value`
    /// (quantizing reals, interning enum labels).
    pub enum Raw<'a> {
        Bool(bool),
        Int(i128),
        Real(f64),
        Duration(std::time::Duration),
        Text(&'a str),
        Label(&'a str),
    }
}

use sealed::Raw;

/// What a [`Signal`] can be: `bool`, a whole number (see [`IntType`]), [`Real`], [`Duration`], [`Text`] or [`Enum`]. You can't implement
/// this trait yourself.
pub trait SignalType: sealed::Sealed {
    /// What [`Recorder::set`] accepts for this type.
    type Arg<'a>;
    #[doc(hidden)]
    fn to_raw(arg: Self::Arg<'_>) -> Raw<'_>;
}

/// The types for [`Recorder::int`]: `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32`, `i64`, `i128`, `usize` and `isize`.
///
/// `usize` and `isize` are always recorded with 64 bits, so that a recording is the same on every computer. There is no
/// `u128`, because the largest values don't fit.
pub trait IntType: SignalType {
    #[doc(hidden)]
    const SIGNED: bool;
    #[doc(hidden)]
    const BITS: u8;
    #[doc(hidden)]
    fn to_i128(self) -> i128;
}

/// The types of signals that can have a [tolerance](Recorder::tolerance): whole numbers (see [`IntType`]), [`Real`] and
/// [`Duration`].
pub trait Numeric: SignalType {
    /// What its tolerance is: a number, or a [`Duration`] for a duration.
    type Tolerance: Into<Amount>;
}

impl Numeric for Real {
    type Tolerance = f64;
}

impl Numeric for Duration {
    type Tolerance = Self;
}

/// The types of signals that change steadily unless you say that they [hold](Recorder::hold) their value: [`Real`] and
/// [`Duration`].
pub trait CanHold: Numeric {}

impl CanHold for Real {}
impl CanHold for Duration {}

impl sealed::Sealed for Duration {}
impl SignalType for Duration {
    type Arg<'a> = Self;
    fn to_raw(arg: Self::Arg<'_>) -> Raw<'_> {
        Raw::Duration(arg)
    }
}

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
        impl Numeric for $t {
            type Tolerance = f64;
        }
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
            fn to_i128(self) -> i128 {
                i128::from(self)
            }
        }
    )*};
}

int_type!(u8: false, u16: false, u32: false, u64: false, i8: true, i16: true, i32: true, i64: true, i128: true);

/// `usize` and `isize` are recorded with 64 bits on every platform, so snapshots don't depend on
/// it.
macro_rules! size_type {
    ($($t:ty: $signed:expr),*) => {$(
        impl Numeric for $t {
            type Tolerance = f64;
        }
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
            fn to_i128(self) -> i128 {
                i128::try_from(self).expect("at most 64 bits")
            }
        }
    )*};
}

size_type!(usize: false, isize: true);

/// The bits of a register can't be near the accepted ones.
fn no_register(decl: &SignalDecl) -> Result<(), String> {
    match decl.register {
        None => Ok(()),
        Some(_) => Err(format!(
            "`{}` can't have a tolerance, as its bits have names",
            decl.path
        )),
    }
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

/// How often `period` fits into `time`, if this is a whole number.
fn periods(time: Duration, period: Duration) -> Result<u64, String> {
    let (time_ns, period_ns) = (time.as_nanos(), period.as_nanos());
    (period_ns > 0 && time_ns.is_multiple_of(period_ns))
        .then(|| u64::try_from(time_ns / period_ns).ok())
        .flatten()
        .ok_or_else(|| {
            format!("the tolerance of the time, {time:?}, isn't a multiple of {period:?}")
        })
}

/// What is left of `recording` if there is a point every `step`.
#[track_caller]
fn every(
    recording: &Recording,
    position: Position,
    step: Amount,
    piece: Option<over::Piece>,
) -> Recording {
    let Position {
        path, turn, exact, ..
    } = position;
    let id = recording.lookup(path.as_str());
    let Some(id) = id.filter(|id| recording.decl(*id).kind.decimals().is_some()) else {
        fail(BuildError::Over(path))
    };
    let decl = recording.decl(id);
    let units = ok(step.units_in(decl)).filter(|units| *units > 0);
    let Some(units) = units else {
        let prec = decl.kind.decimals().unwrap_or(0);
        fail(format_args!(
            "`{path}` has {prec} decimal places, so it can't have a point every {step}"
        ))
    };
    let turn = turn.map(|turn| {
        let all = ok(turn.units_in(decl)).filter(|all| all % units == 0);
        all.map_or_else(
            || {
                fail(format_args!(
                    "`{path}` starts again after {turn}, which isn't a multiple of {step}"
                ))
            },
            |all| all / units,
        )
    });
    match over::every(recording, id, units, &exact, turn, piece) {
        Ok(recording) => recording,
        Err(e) => fail(format_args!("a point every {step} of `{path}`: {e}")),
    }
}

impl Recorder {
    /// Starts a recording at tick 0. The [`Timebase`] says how long a tick is, so that pictures can show the time.
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    /// ```
    #[must_use]
    pub fn new(timebase: Timebase) -> Self {
        Self {
            builder: RecordingBuilder::new(timebase),
            samplers: HashMap::new(),
            fields: None,
            message_at: None,
            over: None,
            times: Vec::new(),
            has_ticks: false,
            time_tolerance: Duration::ZERO,
            trigger: None,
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

    /// Applies a tolerance of `percent` like [`apply_tolerance`](Self::apply_tolerance).
    fn apply_tolerance_percent(&mut self, id: SignalId, percent: f64) -> Result<(), String> {
        let decl = self.builder.decl(id).map_err(|e| e.to_string())?;
        no_register(decl)?;
        let path = &decl.path;
        if decl.kind.decimals().is_none() {
            return Err(format!(
                "signal `{path}` is a {}, only numbers have a tolerance",
                decl.kind.keyword()
            ));
        }
        if !(0.0..=100.0).contains(&percent) {
            return Err(format!(
                "signal `{path}`: a tolerance has 0 to 100 %, got {percent}"
            ));
        }
        let hundredths = quantize(percent, 2).unwrap_or_default();
        if !is_exact(percent, hundredths, 2) {
            return Err(format!(
                "signal `{path}`: a tolerance of {percent} % has more than 2 decimal places"
            ));
        }
        let hundredths = u16::try_from(hundredths).map_err(|e| e.to_string())?;
        let from = self.tolerance_from(id);
        (self.builder)
            .change_tolerance(id, from, |deviation| deviation.hundredths = hundredths)
            .map_err(|e| e.to_string())
    }

    /// From when on a new tolerance applies. Before the first value, there is nothing to compare, and the file is shorter.
    fn tolerance_from(&self, id: SignalId) -> Tick {
        if self.builder.has_past(id) {
            self.builder.cursor()
        } else {
            Tick(0)
        }
    }

    /// Applies `tolerance` from the current tick on, or from the start if there is no value yet.
    fn apply_tolerance(&mut self, id: SignalId, tolerance: Amount) -> Result<(), String> {
        let decl = self.builder.decl(id).map_err(|e| e.to_string())?;
        no_register(decl)?;
        let Some(decimals) = decl.kind.decimals() else {
            return Err(format!(
                "signal `{}` is a {}, only numbers have a tolerance",
                decl.path,
                decl.kind.keyword()
            ));
        };
        let units = tolerance
            .units_in(decl)
            .map_err(|e| format!("tolerance {tolerance}: {e}"))?;
        // Rounded, it would be another one than the test says, or none at all.
        let Some(units) = units else {
            let path = &decl.path;
            if matches!(decl.kind, Kind::Int { .. }) {
                return Err(format!(
                    "signal `{path}` is an int, its tolerance must be a whole number, got {tolerance}"
                ));
            }
            let enough = (decimals + 1..=MAX_PREC).find(|&prec| {
                let finer = SignalDecl {
                    kind: Kind::Real { prec },
                    ..decl.clone()
                };
                matches!(tolerance.units_in(&finer), Ok(Some(_)))
            });
            return Err(match enough {
                Some(prec) => format!(
                    "signal `{path}` has prec({decimals}), its tolerance {tolerance} needs prec({prec})"
                ),
                None => {
                    format!("signal `{path}`: tolerance {tolerance} has too many decimal places")
                }
            });
        };
        if units < 0 {
            return Err(format!("tolerance must not be negative, got {tolerance}"));
        }
        let from = self.tolerance_from(id);
        (self.builder)
            .change_tolerance(id, from, |deviation| deviation.units = units)
            .map_err(|e| e.to_string())
    }

    /// Declares a signal that is on or off.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, true);
    /// assert_eq!(rec.finish().value_at(on.id(), Tick(0)), &Value::Bool(true));
    /// ```
    ///
    /// # Panics
    /// If the name isn't valid (see [`SignalPath`]), or if there is such a signal or group already.
    #[track_caller]
    pub fn bool(&mut self, path: &str) -> Signal<bool> {
        self.declare(path, Kind::Bool)
    }

    /// Declares a signal with whole numbers. Its type is part of the recording: if an `u8` becomes an `u16`, the test fails.
    ///
    /// ```
    /// use wavesnap::data::{Kind, Value};
    /// use wavesnap::{Recorder, Tick, Timebase};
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
    /// If the name isn't valid (see [`SignalPath`]), or if there is such a signal or group already.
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

    /// Declares a signal with decimal numbers. `prec` is the number of decimal places, at most 9.
    ///
    /// Each value is rounded when you set it. This hides most tiny differences between two computers, but not
    /// those exactly where it rounds up or down. So give a calculated value a [tolerance](Self::tolerance). You also see
    /// in the recording exactly what is compared.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let pressure = rec.real("pump.pressure", 2);
    /// rec.set(pressure, 1.234);
    /// rec.tick(1);
    /// rec.set(pressure, 0.125); // exactly in the middle: rounds to the even digit
    /// let recording = rec.finish();
    ///
    /// // Values are stored in units of the last decimal place.
    /// assert_eq!(recording.value_at(pressure.id(), Tick(0)), &Value::Real(123)); // 1.23
    /// assert_eq!(recording.value_at(pressure.id(), Tick(1)), &Value::Real(12)); // 0.12
    /// ```
    ///
    /// # Panics
    /// If `prec` is more than 9, if the name isn't valid (see [`SignalPath`]), or if there is such a signal
    /// or group already.
    #[track_caller]
    pub fn real(&mut self, path: &str, prec: u8) -> Signal<Real> {
        self.declare(path, Kind::Real { prec })
    }

    /// Declares a signal with durations, such as the elapsed time of a timer. It is exact, and needs no unit: a picture shows
    /// the one that fits.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__duration.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let ms = Duration::from_millis;
    /// let mut rec = Recorder::new(Timebase::cycles(ms(10)));
    /// let (start, elapsed) = (rec.bool("start"), rec.duration("elapsed"));
    /// rec.tolerance(elapsed, ms(1));
    /// for t in 0..14 {
    ///     rec.tick(t);
    ///     rec.set(start, t >= 2);
    ///     rec.set(elapsed, ms(10 * t.saturating_sub(2)).min(ms(80)));
    /// }
    ///
    /// let plot = Plot::all().marker("half", Edge::above("elapsed", ms(40)));
    /// assert_snapshot("duration", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// Everything that you compare it with is a [`Duration`] as well: a tolerance, a limit, the range of an axis.
    ///
    /// "No limit" is no duration. So don't record `Duration::MAX`, but [no value](Self::set_undefined). If you sample a struct,
    /// this is an `Option` that is `None`.
    ///
    /// # Panics
    /// Like [`real`](Self::real).
    #[track_caller]
    pub fn duration(&mut self, path: &str) -> Signal<Duration> {
        self.declare(path, Kind::Duration)
    }

    /// Declares a signal with texts, such as the line on a display. For something that happens only once, [`log`](Self::log) is
    /// a better choice, and for states, [`enumeration`](Self::enumeration).
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let display = rec.text("display");
    /// rec.set(display, "please wait");
    /// let recording = rec.finish();
    /// let value = recording.value_at(display.id(), Tick(0));
    /// assert_eq!(value, &Value::Text("please wait".into()));
    /// ```
    ///
    /// # Panics
    /// If the name isn't valid (see [`SignalPath`]), or if there is such a signal or group already.
    #[track_caller]
    pub fn text(&mut self, path: &str) -> Signal<Text> {
        self.declare(path, Kind::Text)
    }

    /// Declares a signal with states, such as those of a state machine. You set it with the name of a state.
    ///
    /// `states` has the names that you know already, in the order in which you want to see them. Other names are added when they
    /// first occur. You can also pass an empty list: `[] as [&str; 0]`.
    ///
    /// ```
    /// use wavesnap::data::{Kind, Value};
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let state = rec.enumeration("pump.state", ["Idle", "Run"]);
    /// rec.set(state, "Run");
    /// rec.tick(1);
    /// rec.set(state, "Fault"); // a new one
    /// let recording = rec.finish();
    ///
    /// let Kind::Enum { variants } = &recording.decl(state.id()).kind else { unreachable!() };
    /// assert_eq!(variants.iter().map(|v| &**v).collect::<Vec<_>>(), ["Idle", "Run", "Fault"]);
    /// // A value is the position of the name.
    /// assert_eq!(recording.value_at(state.id(), Tick(1)), &Value::Enum(2));
    /// ```
    ///
    /// # Panics
    /// If `states` has an empty name or the same name twice, if the name of the signal isn't valid (see
    /// [`SignalPath`]), or if there is such a signal or group already.
    #[track_caller]
    pub fn enumeration<S: AsRef<str>>(
        &mut self,
        path: &str,
        states: impl IntoIterator<Item = S>,
    ) -> Signal<Enum> {
        let variants = states.into_iter().map(|s| s.as_ref().into()).collect();
        self.declare(path, Kind::Enum { variants })
    }

    /// Sets the unit of a signal. It is shown next to the name, and it is part of the recording: with another unit, the test
    /// fails.
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let pressure = rec.real("pump.pressure", 2);
    /// rec.unit(pressure, "bar");
    /// assert_eq!(rec.finish().decl(pressure.id()).unit.as_deref(), Some("bar"));
    /// ```
    ///
    /// # Panics
    /// If `unit` contains control characters, or if `signal` is from another recorder.
    #[track_caller]
    pub fn unit<T>(&mut self, signal: Signal<T>, unit: &str) {
        ok(one_line("unit", unit));
        let decl = self.decl(signal.id);
        if decl.kind == Kind::Duration {
            fail(format_args!(
                "`{}` is a duration. Don't give it a unit, as a picture shows the one that fits",
                decl.path
            ));
        }
        let current = ok(self.builder.unit_mut(signal.id));
        *current = Some(unit.into());
    }

    /// Says what the bits of a whole number mean, see [`Register`]. Like a [tolerance](Self::tolerance), this comes from the test
    /// and isn't compared.
    ///
    /// # Panics
    /// If the signal has fewer bits than the register, if it has a tolerance, or if it is from another recorder.
    #[track_caller]
    pub fn bits<T: IntType>(&mut self, signal: Signal<T>, register: &Register) {
        ok(self.builder.set_register(signal.id, register));
    }

    /// Allows a number to differ from the accepted one, by at most `tolerance` in both directions. Without a tolerance, the
    /// values have to be the same.
    ///
    /// In a picture, the blue band shows what is allowed. Here the pressure may differ by 0.2 bar. At first it stays within the
    /// band, and where it leaves it, the test fails:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__tolerance.svg"))]
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let pressure = rec.real("pressure", 2);
    /// rec.tolerance(pressure, 0.2);
    /// ```
    ///
    /// Like a value, a tolerance applies until you set another one. So you can allow more while something is moving:
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let pressure = rec.real("pressure", 2);
    /// for t in 0..30 {
    ///     rec.tick(t);
    ///     rec.tolerance(pressure, if (4..14).contains(&t) { 0.2 } else { 0.05 });
    ///     rec.set(pressure, 1.5);
    /// }
    /// let recording = rec.finish();
    ///
    /// // Like the values, it is stored in units of the last decimal place.
    /// let tolerance = &recording.decl(pressure.id()).tolerance;
    /// assert_eq!((tolerance.at(Tick(3)).units, tolerance.at(Tick(4)).units), (5, 20));
    /// ```
    ///
    /// For large and small values, a [percentage](Self::tolerance_percent) can fit better.
    ///
    /// If you change a tolerance, the test doesn't fail, but the `.wave` file changes. So you see it in a pull request.
    ///
    /// # Panics
    /// If `tolerance` is negative or not a number, if it has more decimal places than the signal, or if `signal` is from another
    /// recorder.
    #[track_caller]
    pub fn tolerance<T: Numeric>(&mut self, signal: Signal<T>, tolerance: impl Into<T::Tolerance>) {
        ok(self.apply_tolerance(signal.id, tolerance.into().into()));
    }

    /// Allows a number to differ by a percentage of the expected value. So the tolerance is larger where the values are larger.
    ///
    /// Near zero, a percentage allows almost nothing. So give it a [fixed tolerance](Self::tolerance) as well: for each value, the
    /// one that allows more counts. This speed may differ by 5 %, or by 20 rpm if that is more:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__tolerance_percent.svg"))]
    ///
    /// ```
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let speed = rec.real("speed", 0);
    /// rec.unit(speed, "rpm");
    /// rec.tolerance(speed, 20.0);
    /// rec.tolerance_percent(speed, 5.0);
    /// ```
    ///
    /// Apart from that, it works like a fixed tolerance.
    ///
    /// # Panics
    /// If `percent` isn't between 0 and 100, if it has more than 2 decimal places, or if `signal` is from another recorder.
    #[track_caller]
    pub fn tolerance_percent<T: Numeric>(&mut self, signal: Signal<T>, percent: impl Into<f64>) {
        ok(self.apply_tolerance_percent(signal.id, percent.into()));
    }

    /// Compares where `signal` has the same value, instead of at the same tick.
    ///
    /// Use this if it doesn't matter when something happens, but where: for a press at which position, for a cam at which angle
    /// of the master, for a Bode plot at which frequency. The signal has to be a number. All pictures then have it along their
    /// x-axis.
    ///
    /// The recording then consists of points instead of ticks. There are two ways to get them:
    ///
    /// - [`every`](Over::every) takes a point each time that the signal passes a multiple of a step. You go on recording over
    ///   time.
    /// - Without it, each tick is a point. This is for measurements that aren't made over time, such as one frequency after
    ///   the other.
    ///
    /// # Which points are compared
    ///
    /// Points with the same value are compared with each other, no matter which tick they have. If the signal goes up and down
    /// again, the way up is compared with the way up, and the way down with the way down.
    ///
    /// If only one of the recordings has a point, the test fails. In the picture, the curve of the other one goes on straight
    /// between its own points, and has a gap where it never was.
    ///
    /// # A tolerance along the axis
    ///
    /// The signal itself can have a [tolerance](Self::tolerance). A value is then fine if it fits the accepted curve somewhere
    /// within this distance. This helps where a curve is steep, because a small shift there already makes a large difference.
    ///
    /// # Example
    ///
    /// This press goes 50 mm down and up again. There is a point every 0.5 mm:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__over.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, Recording, Timebase, View, assert_snapshot, diff};
    ///
    /// /// `cycles` is how long the press needs for one way. The part is as high as the press is at `contact`.
    /// fn press(cycles: u32, contact: f64) -> Recording {
    ///     let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    ///     rec.over("position").every(0.5);
    ///     let (position, force) = (rec.real("position", 1), rec.real("force", 1));
    ///     rec.unit(position, "mm");
    ///     rec.unit(force, "kN");
    ///     rec.tolerance(force, 0.5);
    ///     for t in 0..=2 * cycles {
    ///         let way = f64::from(t) / f64::from(cycles);
    ///         let now = 50.0 * if way < 1.0 { way } else { 2.0 - way };
    ///         let down = (now - contact).max(0.0);
    ///         rec.tick(t.into());
    ///         rec.set(position, now);
    ///         rec.set(force, if way <= 1.0 { down } else { (down - 3.0 * (50.0 - now)).max(0.0) });
    ///     }
    ///     rec.finish()
    /// }
    ///
    /// let accepted = press(1000, 38.0);
    /// assert_snapshot("over", &accepted, &View::default());
    ///
    /// // It doesn't matter how fast the press is, only how high the part is.
    /// assert!(diff(&accepted, &press(700, 38.0)).is_empty());
    /// assert!(!diff(&accepted, &press(700, 36.0)).is_empty());
    /// ```
    ///
    /// # Panics
    /// If `signal` isn't a valid name, or already has values.
    #[track_caller]
    pub fn over(&mut self, signal: &str) -> Over<'_> {
        let path = match SignalPath::new(signal) {
            Ok(path) => path,
            Err(e) => fail(format_args!("invalid signal path {signal:?}: {e}")),
        };
        let id = self.builder.lookup(signal);
        if id.is_some_and(|id| self.builder.has_values(id)) {
            fail(format_args!(
                "call `over` before you record values of `{signal}`"
            ));
        }
        let position = self.over.insert(Position {
            path,
            step: None,
            turn: None,
            exact: Vec::new(),
        });
        Over {
            step: &mut position.step,
            turn: &mut position.turn,
        }
    }

    /// Says that a number jumps from one value to the next, such as a setpoint or a limit that a program sets.
    ///
    /// This matters where wavesnap calculates values between two cycles: for recordings [`over`](Self::over) a signal, and for
    /// those with [time stamps](Self::at). There, numbers with decimals and durations change steadily by default. For one that
    /// jumps, this would give values that it never had.
    #[track_caller]
    pub fn hold<T: CanHold>(&mut self, signal: Signal<T>) {
        ok(self.hold_id(signal.id));
    }

    fn hold_id(&mut self, id: SignalId) -> Result<(), String> {
        let decl = self.builder.decl(id).map_err(|e| e.to_string())?;
        if !decl.kind.can_be_steady() {
            return Err(format!(
                "signal `{}` is {}, and only numbers with decimals and durations change steadily without `hold`",
                decl.path,
                decl.kind.keyword()
            ));
        }
        self.builder
            .set_steady(id, false)
            .map_err(|e| e.to_string())
    }

    /// Goes to tick `t`. What you record after this happens at this tick. You can skip ticks: the signals keep their values.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, false);
    /// rec.tick(100);
    /// rec.set(on, true);
    /// let recording = rec.finish();
    /// assert_eq!(recording.value_at(on.id(), Tick(99)), &Value::Bool(false));
    /// assert_eq!(recording.value_at(on.id(), Tick(100)), &Value::Bool(true));
    /// ```
    ///
    /// # Panics
    /// If `t` is earlier than the current tick.
    #[track_caller]
    pub fn tick(&mut self, t: u64) {
        if !self.times.is_empty() {
            fail("use either `tick` or `at`, not both");
        }
        self.has_ticks = true;
        ok(self.builder.advance(Tick(t)));
    }

    /// Starts the recording when something happens, and counts the time from there.
    ///
    /// Everything before is forgotten, unless you ask for some cycles [`before`](Trigger::before) it. The recording goes on to
    /// the last cycle, or ends some cycles [`after`](Trigger::after) the trigger, or when
    /// [something else](Trigger::until) happens.
    ///
    /// Use a trigger if a system
    /// takes a different time to get ready, or to give two recordings a common start. `edge` can be about any recorded signal.
    /// It counts only if it happens during the recording, and only the first time.
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Edge, Recorder, Recording, Timebase, diff};
    ///
    /// /// A motor that starts 20 ms after its command. Before this, the system has to get ready.
    /// fn motor(ready_after: u64) -> Recording {
    ///     let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    ///     rec.trigger(Edge::rise("command")).before(1).after(5);
    ///     let (command, motor) = (rec.bool("command"), rec.bool("motor"));
    ///     for t in 0..100 {
    ///         rec.tick(t);
    ///         rec.set(command, t >= ready_after);
    ///         rec.set(motor, t >= ready_after + 2);
    ///     }
    ///     rec.finish()
    /// }
    /// assert_eq!(motor(7), motor(40));
    /// assert_eq!(motor(7).end().0, 1 + 1 + 5);
    /// ```
    ///
    /// # The cause, not the effect
    ///
    /// The time before the trigger isn't compared. So choose what sets everything off, such as a command or a setpoint. If you
    /// choose the reaction to it, such as the speed of the motor, nobody notices when this reaction comes later.
    ///
    /// # In a measurement
    ///
    /// Use a limit on a ramp, such as `Edge::above("setpoint", 150)`, and not the moment when the ramp begins. This moment is
    /// somewhere between two time stamps, and nobody knows where. But wavesnap can calculate when the ramp was at the limit. The
    /// [example with a simulation](https://github.com/bengeisler/wavesnap/tree/main/examples/simulation) explains it in detail.
    ///
    /// Recorded [over a signal](Self::over), it starts exactly there as well, and not at the next multiple. The same is true for
    /// [`until`](Trigger::until). So it makes no difference at which positions something was measured.
    ///
    /// When the recording is finished, the test panics if the trigger never occurs.
    pub fn trigger(&mut self, edge: Edge) -> Trigger<'_> {
        let start = self.trigger.insert(Start {
            edge,
            until: None,
            before: None,
            after: None,
        });
        Trigger { start }
    }

    /// Goes to a time. Use it instead of [`tick`](Self::tick) for data with time stamps, such as a measurement.
    ///
    /// Only the time since the first call counts, so the clock can start anywhere. The time stamps don't have to be evenly
    /// spaced. When the recording is finished, wavesnap works out the values at even times: one for each period of the
    /// [`Timebase`]. Numbers with decimals are calculated, as if they changed steadily from one time stamp to the next.
    /// Everything else keeps its value until the next time stamp. The last values are also valid at the next even time.
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    /// let speed = rec.real("speed", 0);
    /// // In seconds, and not evenly spaced.
    /// for (time, rpm) in [(7.200, 0.0), (7.212, 120.0), (7.234, 340.0)] {
    ///     rec.at(Duration::from_secs_f64(time));
    ///     rec.set(speed, rpm);
    /// }
    /// let recording = rec.finish();
    /// let values: Vec<&Value> = (0..5).map(|t| recording.value_at(speed.id(), Tick(t))).collect();
    /// assert_eq!(values, [0, 100, 200, 300, 340].map(Value::Real).each_ref());
    /// ```
    ///
    /// If a number is higher or lower between two of these even times than at both of them, or something comes and goes again,
    /// the nearest even time gets this value. So a short peak isn't lost, but there is only room for one. Choose a period that
    /// is at most as long as the time between two time stamps, and this won't happen.
    ///
    /// # Panics
    /// If `time` is earlier than the one before, or if you also use [`tick`](Self::tick).
    #[track_caller]
    pub fn at(&mut self, time: Duration) {
        if self.has_ticks {
            fail("use either `tick` or `at`, not both");
        }
        match self.times.last() {
            Some(last) if *last == time => return,
            Some(last) if *last > time => fail(format_args!(
                "time can't go backwards: from {last:?} to {time:?}"
            )),
            Some(_) => ok(self.builder.advance(Tick(self.builder.cursor().0 + 1))),
            None => {}
        }
        self.times.push(time);
    }

    /// Records data that you have already, row by row: a file with measurements, the result of a simulation, or a query.
    ///
    /// wavesnap only has to know two things about a row: its time stamp, for which the rules of [`at`](Self::at) apply, and what
    /// to record of it. `f` does the latter, as in [`sample_with`](Self::sample_with). Here you can also give signals other
    /// names and units.
    ///
    /// The rows can come from anything that is an iterator. So any crate that reads your format will do, such as `csv` or
    /// `serde_json`. You can copy both from the
    /// [example with a measurement](https://github.com/bengeisler/wavesnap/tree/main/examples/simulation#read-the-measurement).
    /// This one takes a file apart itself:
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, Timebase};
    ///
    /// // Time in s, speed in revolutions per second.
    /// let file = "0.000;0.0\n0.011;5.5\n0.019;9.5\n0.030;15.0";
    /// let rows = file.lines().map(|line| {
    ///     let (time, speed) = line.split_once(';').unwrap();
    ///     (time.parse::<f64>().unwrap(), speed.parse::<f64>().unwrap())
    /// });
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
    /// rec.sample_rows(
    ///     rows,
    ///     |(time, _)| Duration::from_secs_f64(*time),
    ///     |s, (_, speed)| {
    ///         s.field("speed", speed * 60.0).prec(0).unit("rpm");
    ///     },
    /// );
    /// assert_eq!(rec.finish().end().0, 4);
    /// ```
    #[track_caller]
    pub fn sample_rows<R>(
        &mut self,
        rows: impl IntoIterator<Item = R>,
        time: impl Fn(&R) -> Duration,
        mut f: impl FnMut(&mut Sampler<'_>, &R),
    ) {
        for row in rows {
            self.at(time(&row));
            self.sample_with("", &row, &mut f);
        }
    }

    /// Allows everything to happen earlier or later than in the accepted recording, by at most `tolerance`.
    ///
    /// Without it, cycles are compared exactly, and this is right for a program that always does the same. Two measurements
    /// are never that exact. A value is then fine if it fits the accepted curve somewhere within this time. This also applies
    /// to messages, log entries and the end of the recording.
    ///
    /// The other way round, each accepted value has to be there in the new recording within this time. So a short peak can't get
    /// lost.
    ///
    /// Keep the tolerance as small as possible, and choose a quiet moment for the end:
    ///
    /// - Two things that are closer to each other than this may also happen in the other order.
    /// - If something is still changing when the recording ends, nobody knows whether the last values are late or missing. Then
    ///   the test fails.
    ///
    /// A recording [`over`](Self::over) a signal has no time. Give the signal a tolerance instead.
    ///
    /// When the recording is finished, the test panics if the tolerance isn't a multiple of the period.
    pub fn time_tolerance(&mut self, tolerance: Duration) {
        self.time_tolerance = tolerance;
    }

    /// Sets the value of a signal from the current tick on.
    ///
    /// You can call it in every cycle, because only changes are stored. Within a tick, only the last value counts:
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let on = rec.bool("pump.on");
    /// rec.set(on, false);
    /// rec.tick(1);
    /// rec.set(on, true);
    /// rec.set(on, false); // off again in the same tick: the signal hasn't changed
    /// let recording = rec.finish();
    /// assert_eq!(recording.trace(on.id()).changes(), [(Tick(0), Value::Bool(false))]);
    /// ```
    ///
    /// # Panics
    /// If the value is too large for the signal, if it isn't a number (`NaN`) or infinite, or if `signal` is from another
    /// recorder.
    #[track_caller]
    pub fn set<T: SignalType>(&mut self, signal: Signal<T>, value: T::Arg<'_>) {
        let value = match T::to_raw(value) {
            Raw::Bool(b) => Value::Bool(b),
            Raw::Int(i) => Value::Int(i),
            Raw::Text(s) => Value::Text(s.into()),
            Raw::Duration(time) => Value::Duration(time),
            Raw::Real(x) => {
                let prec = self.real_prec(signal.id);
                match quantize(x, prec) {
                    Ok(v) => {
                        self.keep_exact(signal.id, x);
                        Value::Real(v)
                    }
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

    /// Says that a signal has no value from the current tick on, for example because the sensor is broken. A plot has a gap
    /// there.
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let temperature = rec.real("temperature", 1);
    /// rec.set(temperature, 21.5);
    /// rec.tick(1);
    /// rec.set_undefined(temperature);
    /// let recording = rec.finish();
    /// assert_eq!(recording.value_at(temperature.id(), Tick(1)), &Value::Undefined);
    /// ```
    ///
    /// If you sample a struct, an `Option` that is `None` does the same.
    ///
    /// # Panics
    /// If `signal` is from another recorder.
    #[track_caller]
    pub fn set_undefined<T>(&mut self, signal: Signal<T>) {
        self.apply(signal.id, Value::Undefined);
    }

    /// Records something that happens once and isn't a signal: the program reports an error or loads a recipe, or an operator
    /// acknowledges an alarm. If your code already writes a log, you can record its lines.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__log.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
    /// let (motor, current) = (rec.bool("motor"), rec.real("current", 1));
    /// rec.unit(current, "A");
    /// for t in 0..30 {
    ///     rec.tick(t);
    ///     if t == 2 {
    ///         rec.log("operator: start");
    ///     }
    ///     if t == 20 {
    ///         rec.log("fault: overcurrent");
    ///     }
    ///     rec.set(motor, (3..20).contains(&t));
    ///     rec.set(current, match t {
    ///         3..15 => 2.5,
    ///         15..20 => 9.8,
    ///         _ => 0.0,
    ///     });
    /// }
    /// assert_snapshot("log", &rec.finish(), &View::default());
    /// ```
    ///
    /// The log is compared. The test fails if an entry is missing, comes later or says something else. So don't use it to
    /// explain your test. A [marker](crate::Plot::marker) does that, and it isn't compared.
    ///
    /// # Panics
    /// If `text` is empty, starts or ends with a space, or contains a line break or another control character.
    #[track_caller]
    pub fn log(&mut self, text: &str) {
        ok(self.builder.log(text));
    }

    /// Records that `from` sends the message `name` to `to`, for example a telegram or a command. Use a
    /// [`SequenceDiagram`](crate::SequenceDiagram) to draw it.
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
    /// If a message has content, use [`message_with`](Self::message_with). If it takes time until it arrives, use
    /// [`send`](Self::send).
    ///
    /// The test fails if a message is missing, if there is one more, or if it comes at another time. Here the controller has
    /// to repeat its command before the valve answers:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__sequence.svg"))]
    ///
    /// # Panics
    /// If one of the names isn't valid. The rules are those of [`SignalPath`], and `name` can't have a dot.
    #[track_caller]
    pub fn message(&mut self, from: &str, to: &str, name: &str) {
        self.message_with(from, to, name, &(), |_, ()| {});
    }

    /// Records a message with its content. `f` reads the fields from `value`, as in [`sample_with`](Self::sample_with):
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, Timebase, sample};
    ///
    /// struct Open { position: u8, ramp: Duration }
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let open = Open { position: 80, ramp: Duration::from_millis(500) };
    /// rec.message_with("plc", "valve", "open", &open, |s, open| {
    ///     sample!(s, open => { position: unit("%").tolerance(2), ramp });
    /// });
    /// let recording = rec.finish();
    /// assert_eq!(recording.fields()[0].path.as_str(), "open.position");
    /// ```
    ///
    /// A field always has the same type and unit in all messages with this name. It can be missing in some of them: leave it
    /// out, or make it an `Option`.
    ///
    /// # Panics
    /// Like [`message`](Self::message), and if `f` makes one of the mistakes that [`sample_with`](Self::sample_with) doesn't
    /// allow.
    #[track_caller]
    pub fn message_with<T: ?Sized>(
        &mut self,
        from: &str,
        to: &str,
        name: &str,
        value: &T,
        f: impl FnOnce(&mut Sampler<'_>, &T),
    ) {
        let sent = self.send_with(from, to, name, value, f);
        self.arrive(sent);
    }

    /// Records that `from` sends a message that takes time to arrive, for example over a fieldbus or a queue. Call
    /// [`arrive`](Self::arrive) when it does:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__send.svg"))]
    ///
    /// ```
    /// use std::time::Duration;
    /// use wavesnap::{Recorder, SequenceDiagram, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
    /// let target = rec.send("plc", "drive", "target");
    /// rec.tick(2);
    /// let actual = rec.send("drive", "plc", "actual");
    /// rec.tick(3);
    /// rec.arrive(actual);
    /// rec.tick(4);
    /// rec.arrive(target);
    /// rec.tick(8);
    /// let _lost = rec.send("plc", "drive", "heartbeat");
    /// rec.tick(12);
    ///
    /// let view = View::of(SequenceDiagram::all());
    /// assert_snapshot("send", &rec.finish(), &view);
    /// ```
    ///
    /// Here, `actual` overtakes `target`. `heartbeat` never arrives: it got lost, or was still on its way when the recording
    /// ended.
    ///
    /// The test fails if a message is sent or arrives at another time. In the difference, it is still one message, with the
    /// accepted arrow and the new one:
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__send.svg"))]
    ///
    /// # Panics
    /// Like [`message`](Self::message).
    #[must_use = "pass it to `arrive` when the message arrives, otherwise the message is lost"]
    #[track_caller]
    pub fn send(&mut self, from: &str, to: &str, name: &str) -> Sent {
        self.send_with(from, to, name, &(), |_, ()| {})
    }

    /// The same for a message with content, see [`message_with`](Self::message_with).
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let target = rec.send_with("plc", "drive", "target", &80_u8, |s, position| {
    ///     s.field("position", *position).unit("mm");
    /// });
    /// rec.tick(3);
    /// rec.arrive(target);
    /// assert_eq!(rec.finish().messages()[0].arrived, Some(Tick(3)));
    /// ```
    ///
    /// # Panics
    /// Like [`message_with`](Self::message_with).
    #[must_use = "pass it to `arrive` when the message arrives, otherwise the message is lost"]
    #[track_caller]
    pub fn send_with<T: ?Sized>(
        &mut self,
        from: &str,
        to: &str,
        name: &str,
        value: &T,
        f: impl FnOnce(&mut Sampler<'_>, &T),
    ) -> Sent {
        let index = ok(self.builder.message(from, to, name));
        let fields = self
            .fields
            .get_or_insert_with(|| Box::new(Recorder::new(Timebase::ticks())));
        fields.message_at = Some(self.builder.cursor());
        fields.tick(index as u64);
        fields.builder.clear_group(name);
        fields.sample_with(name, value, f);
        Sent(index)
    }

    /// Records that a message from [`send`](Self::send) arrives now.
    ///
    /// # Panics
    /// If it has already arrived, or if it is from another recorder.
    #[track_caller]
    pub fn arrive(&mut self, sent: Sent) {
        let now = self.builder.cursor();
        ok(self.builder.arrive(sent.0, now));
    }

    /// The current tick, for panic messages.
    fn now(&self) -> Tick {
        self.message_at.unwrap_or(self.builder.cursor())
    }

    /// Ends the recording after the current tick.
    ///
    /// ```
    /// use wavesnap::{Recorder, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// rec.tick(41);
    /// assert_eq!(rec.finish().end(), Tick(42)); // ticks 0 to 41
    /// ```
    ///
    /// If a test runs longer or shorter than the accepted one, it fails, even if no signal differs.
    ///
    /// # Panics
    /// If the current tick is `u64::MAX`.
    #[must_use]
    #[track_caller]
    pub fn finish(mut self) -> Recording {
        if let Some(fields) = self.fields.take() {
            self.builder.set_fields(fields.finish());
        }
        let Some(end) = self.builder.cursor().0.checked_add(1) else {
            fail("can't end a recording after tick u64::MAX")
        };
        let end = Tick(end);
        let period = self.builder.timebase().period;
        let time_tolerance = match period {
            _ if self.time_tolerance.is_zero() => 0,
            Some(period) => ok(periods(self.time_tolerance, period)),
            None => {
                fail("a tolerance of the time needs a `Timebase` that says how long a cycle is")
            }
        };
        self.builder.set_time_tolerance(time_tolerance);
        let mut recording = ok(self.builder.finish(end));
        let mut over = self.over.take();
        if let Some(Position { path, .. }) = over.as_ref().filter(|_| time_tolerance > 0) {
            fail(format_args!(
                "recorded over `{path}`, so there is no time: give `{path}` a tolerance instead"
            ));
        }
        let Some(mut start) = self.times.first().copied() else {
            if let Some(trigger) = self.trigger.take() {
                let ticks = ok(trigger.ticks(&recording));
                let zero = Tick(trigger.before.unwrap_or(0));
                recording = recording.cut(&ticks, &ticks);
                match &mut over {
                    Some(position) => position.cut(&ticks),
                    None => recording = recording.with_zero(zero),
                }
            }
            return match over {
                Some(position) => position.points(recording, None),
                None => recording,
            };
        };
        let (Some(period), false) = (period, period.is_some_and(|p| p.is_zero())) else {
            fail("recorded at times, so the `Timebase` has to say how long a cycle is")
        };
        let (mut count, mut ends) = (None, None);
        if let Some(trigger) = self.trigger.take() {
            let piece = ok(trigger.times(&recording, &self.times, period, over.is_some()));
            let ticks = piece.ticks;
            let first = usize::try_from(ticks.start.0).unwrap_or(usize::MAX);
            let last = usize::try_from(ticks.end.0).unwrap_or(usize::MAX);
            recording = recording.cut(&ticks, &piece.events);
            if over.is_none() {
                recording = recording.with_zero(Tick(trigger.before.unwrap_or(0)));
            }
            if let Some(position) = &mut over {
                position.cut(&ticks);
            }
            self.times = self.times[first..last].to_vec();
            (start, count, ends) = (piece.start, piece.count, Some(piece.ends));
        }
        match over {
            Some(Position {
                path, step: None, ..
            }) => fail(format_args!(
                "recorded at times, so `{path}` needs a distance between its points: use `every`"
            )),
            Some(position) => position.points(recording, ends),
            None => ok(over::even(&recording, &self.times, period, start, count)),
        }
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

    /// Keeps what was recorded before rounding, if the signal is the one for the x-axis.
    fn keep_exact(&mut self, id: SignalId, value: f64) {
        let Some(position) = self.over.as_mut().filter(|over| over.step.is_some()) else {
            return;
        };
        if !self
            .builder
            .decl(id)
            .is_ok_and(|decl| decl.path == position.path)
        {
            return;
        }
        let tick = self.builder.cursor();
        if position.exact.last().is_some_and(|(last, _)| *last == tick) {
            position.exact.pop();
        }
        position.exact.push((tick, value));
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

    const MS: Duration = Duration::from_millis(1);

    /// A signal that rises by 10 per ms from the time `at` on, and things that happen.
    fn ramp(times: &[u32], at: u32, prepare: impl Fn(&mut Recorder)) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(MS * 2));
        prepare(&mut rec);
        let y = rec.real("y", 0);
        for &time in times {
            rec.at(MS * time);
            rec.set(y, 10.0 * f64::from(time.saturating_sub(at)));
            rec.log(&format!("at {time}"));
        }
        rec.finish()
    }

    fn reals(w: &Recording, path: &str) -> Vec<i64> {
        let id = w.lookup(path).unwrap();
        let real = |t| match w.value_at(id, Tick(t)) {
            Value::Real(units) => *units,
            other => panic!("{other:?}"),
        };
        (0..w.end().0).map(real).collect()
    }

    /// The trigger is between two time stamps, and the recordings fit all the same.
    #[test]
    fn a_trigger_gives_a_common_start() {
        let trigger = |rec: &mut Recorder| {
            rec.trigger(Edge::above("y", 20)).before(3).after(5);
        };
        let every: Vec<u32> = (0..40).collect();
        let uneven = [0, 3, 7, 12, 13, 18, 22, 25, 31, 39];
        let (a, b) = (ramp(&every, 6, trigger), ramp(&uneven, 12, trigger));
        // It is above 20 after 2 ms.
        assert_eq!(reals(&a, "y"), [0, 0, 0, 20, 40, 60, 80, 100, 120]);
        assert_eq!(reals(&b, "y"), reals(&a, "y"));
        assert_eq!((a.zero(), a.end()), (Tick(3), Tick(9)));
        // Only from 2 ms on, which is 6 ms before.
        assert_eq!(&*a.log()[0].text, "at 2");
        let text = crate::format::Snapshot::new(a.clone()).to_string();
        assert!(text.contains("period: 2ms\nzero: 3\n---"), "{text}");
        let view = crate::View::default();
        let text = crate::render::terminal(&a, &view, &crate::render::TermOptions::default());
        assert!(text.contains(" -6 ") && text.contains(" 10"), "{text}");
        let late = ramp(&every, 6, |rec| {
            rec.trigger(Edge::above("y", 20)).before(1).after(5);
        });
        let d = crate::diff(&a, &late);
        assert!(!d.notes.is_empty(), "{d:?}");
    }

    /// Then there are also cycles between the time stamp before and the start.
    #[test]
    fn a_trigger_between_two_time_stamps_that_are_far_apart() {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        rec.trigger(Edge::above("y", 20)).before(1).after(2);
        let y = rec.real("y", 0);
        for (time, value) in [(0, 0.0), (10, 100.0), (20, 100.0)] {
            rec.at(Duration::from_millis(time));
            rec.set(y, value);
        }
        let w = rec.finish();
        assert_eq!(reals(&w, "y"), [10, 20, 30, 40]);
        assert_eq!((w.zero(), w.end()), (Tick(1), Tick(4)));
    }

    /// The same stroke of a press, measured at other times. It starts and ends between two of them.
    #[test]
    fn a_piece_over_a_signal() {
        let record = |positions: &[u32], start: f64, is_log: bool| {
            let mut rec = Recorder::new(Timebase::cycles(MS));
            rec.over("x").every(1.0);
            let trigger = rec.trigger(Edge::above("x", start));
            trigger.until(Edge::above("x", 8.5));
            let (x, y, stroke) = (rec.real("x", 1), rec.real("y", 1), rec.int::<u8>("stroke"));
            rec.set(stroke, 1);
            for position in positions {
                rec.at(MS * *position);
                let position = f64::from(*position) / 10.0;
                rec.set(x, position);
                rec.set(y, (position * 2.0).max(position * 8.0 - 36.0));
                if is_log {
                    rec.log(&format!("at {position}"));
                }
            }
            rec.finish()
        };
        let all: Vec<u32> = (0..=120).collect();
        let w = record(&all, 5.5, false);
        assert_eq!(reals(&w, "x"), [55, 60, 70, 80, 85]);
        assert_eq!(reals(&w, "y"), [110, 120, 200, 280, 320]);
        for some in [
            &[0, 30, 60, 90, 120][..],
            &[0, 54, 60, 87, 110],
            &[55, 60, 85, 90],
        ] {
            assert_eq!(record(some, 5.5, false), w, "{some:?}");
        }
        // Both are between the same two.
        let w = record(&[0, 60, 120], 6.5, false);
        assert_eq!(reals(&w, "x"), [65, 70, 80, 85]);
        // The start is at a point.
        for some in [&all[..], &[0, 60, 90], &[0, 50, 60, 85, 100]] {
            assert_eq!(reals(&record(some, 5.0, false), "x"), [50, 60, 70, 80, 85]);
        }
        // Only what happens in this piece.
        let w = record(&[0, 50, 60, 80, 90, 100], 5.0, true);
        let log: Vec<&str> = w.log().iter().map(|entry| &*entry.text).collect();
        assert_eq!(log, ["at 5", "at 6", "at 8"]);
    }

    /// It was at 0.0 just before the start, and passes it once more afterwards.
    #[test]
    fn a_point_that_was_passed_before_the_start() {
        let record = |start: f64| {
            let mut rec = Recorder::new(Timebase::cycles(MS));
            rec.over("x").every(1.0);
            rec.trigger(Edge::below("x", start));
            let x = rec.real("x", 1);
            for (time, position) in [(0, 0.5), (10, -0.5), (20, 2.5)] {
                rec.at(MS * time);
                rec.set(x, position);
            }
            rec.finish()
        };
        assert_eq!(reals(&record(-0.2), "x"), [-2, 0, 10, 20]);
        // Here the first time belongs to it as well, and one isn't shown twice.
        assert_eq!(reals(&record(0.0), "x"), [0, 10, 20]);
    }

    /// Without time stamps, it starts at the cycle that is above the limit, even if the one before is exactly at it.
    #[test]
    fn a_trigger_without_time_stamps() {
        let record = |is_over: bool| {
            let mut rec = Recorder::new(Timebase::cycles(MS));
            if is_over {
                rec.over("x").every(1.0);
            }
            let trigger = rec.trigger(Edge::above("x", 2.0));
            trigger.until(Edge::above("x", 4.0));
            let x = rec.real("x", 1);
            for t in 0..10_u32 {
                rec.tick(t.into());
                rec.set(x, f64::from(t));
            }
            rec.finish()
        };
        assert_eq!(reals(&record(false), "x"), [30, 40, 50]);
        assert_eq!(reals(&record(true), "x"), [30, 40, 50]);
    }

    /// What happens after the end isn't part of the recording either.
    #[test]
    fn nothing_happens_after_the_end() {
        let w = ramp(&[0, 10, 20, 40], 0, |rec| {
            rec.trigger(Edge::above("y", 50))
                .until(Edge::above("y", 250));
        });
        let log: Vec<&str> = w.log().iter().map(|entry| &*entry.text).collect();
        assert_eq!(log, ["at 10", "at 20"]);
        // The start and the end are between the same two time stamps, and a cycle is 2 ms.
        let w = ramp(&[0, 10, 20, 40], 0, |rec| {
            rec.trigger(Edge::above("y", 220))
                .until(Edge::above("y", 300));
        });
        assert_eq!(reals(&w, "y"), [220, 240, 260, 280, 300]);
        assert_eq!(w.log(), []);
    }

    /// The end is between two time stamps as well.
    #[test]
    fn a_recording_until_something_happens() {
        let until = |limit: u32, after: Option<u64>| {
            move |rec: &mut Recorder| {
                let trigger = rec.trigger(Edge::above("y", 20));
                let trigger = trigger.until(Edge::above("y", limit)).before(1);
                if let Some(after) = after {
                    trigger.after(after);
                }
            }
        };
        let every: Vec<u32> = (0..40).collect();
        let uneven = [0, 3, 7, 12, 13, 18, 22, 25, 31, 39];
        // It is above 60 after 6 ms, which is 4 ms after the start, and above 70 in the middle of a period.
        for (limit, after, expected) in [
            (60, None, &[0, 20, 40, 60][..]),
            (70, None, &[0, 20, 40, 60, 80]),
            (60, Some(0), &[0, 20, 40, 60]),
            (70, Some(2), &[0, 20, 40, 60, 80, 100, 120]),
        ] {
            let a = ramp(&every, 6, until(limit, after));
            let b = ramp(&uneven, 12, until(limit, after));
            assert_eq!(reals(&a, "y"), expected, "{limit} {after:?}");
            assert_eq!(reals(&b, "y"), expected, "{limit} {after:?}");
        }
        // It never comes, so nothing is cut off.
        let all = ramp(&every, 6, until(900, Some(3)));
        let usual = ramp(&every, 6, |rec| {
            rec.trigger(Edge::above("y", 20)).before(1);
        });
        assert_eq!(all, usual);
    }

    /// One of many strokes of a press, over its position. What ends it can be true before the start.
    #[test]
    fn one_of_many_strokes() {
        let record = |wait: u32, step: u32| {
            let mut rec = rec();
            rec.over("x").every(1.0);
            let trigger = rec.trigger(Edge::above("x", 0.0)).before(1);
            trigger.until(Edge::becomes("x", 0.0));
            let (x, stroke) = (rec.real("x", 1), rec.int::<u32>("stroke"));
            let mut t = 0;
            for i in 1..5 {
                let ways = (0..41_i32).step_by(step as usize);
                let positions = std::iter::repeat_n(0, wait as usize)
                    .chain(ways.clone())
                    .chain(ways.rev());
                for position in positions {
                    rec.tick(t);
                    rec.set(x, f64::from(position) / 10.0);
                    rec.set(stroke, i);
                    t += 1;
                }
            }
            rec.finish()
        };
        let w = record(5, 1);
        assert_eq!(reals(&w, "x"), [0, 10, 20, 30, 40, 30, 20, 10, 0]);
        let stroke = w.lookup("stroke").unwrap();
        assert_eq!(w.trace(stroke).changes(), [(Tick(0), Value::Int(1))]);
        assert_eq!(w, record(30, 2));
    }

    /// Then the end never comes, and the test fails, over time and over the position.
    #[test]
    fn a_machine_that_gets_stuck() {
        let record = |is_over: bool, stuck_at: u32| {
            let mut rec = rec();
            if is_over {
                rec.over("x").every(1.0);
            }
            rec.trigger(Edge::above("x", 0.0))
                .until(Edge::becomes("x", 0.0));
            let x = rec.real("x", 1);
            for t in 0..50_u32 {
                rec.tick(t.into());
                let t = t.min(stuck_at);
                rec.set(x, f64::from(t.min(20_u32.saturating_sub(t))) / 2.0);
            }
            rec.finish()
        };
        for is_over in [false, true] {
            let (accepted, stuck) = (record(is_over, 50), record(is_over, 15));
            let d = crate::diff(&accepted, &stuck);
            assert!(!d.is_empty());
            assert!(crate::diff(&accepted, &record(is_over, 50)).is_empty());
        }
    }

    /// It starts at 0.04 and ends at 1.96.
    #[test]
    fn a_recording_starts_and_ends_at_a_point() {
        let mut rec = rec();
        rec.over("x").every(1.0);
        let x = rec.real("x", 1);
        for t in 0..9_u32 {
            rec.tick(t.into());
            rec.set(x, 0.04 + 0.24 * f64::from(t));
        }
        assert_eq!(reals(&rec.finish(), "x"), [0, 10, 20]);
    }

    #[test]
    fn a_trigger_forgets_what_was_before() {
        let mut rec = rec();
        rec.trigger(Edge::rise("on"));
        let (on, n) = (rec.bool("on"), rec.int::<u8>("n"));
        for t in 0..8_u8 {
            rec.tick(t.into());
            rec.set(on, t == 4 || t == 6);
            rec.set(n, t / 3);
            rec.tolerance(n, t / 5);
            rec.message_with("a", "b", "m", &t, |s, t| {
                s.field("t", *t);
            });
            rec.log(&format!("{t}"));
        }
        let w = rec.finish();
        assert_eq!((w.end(), w.zero()), (Tick(4), Tick(0)));
        let (on, n) = (w.lookup("on").unwrap(), w.lookup("n").unwrap());
        assert_eq!(w.value_at(on, Tick(0)), &Value::Bool(true));
        assert_eq!(
            w.trace(n).changes(),
            [(Tick(0), Value::Int(1)), (Tick(2), Value::Int(2))]
        );
        assert_eq!(w.decl(n).tolerance.in_units(), [(Tick(1), 1)]);
        assert_eq!(messages(&w), ["m t=4", "m t=5", "m t=6", "m t=7"]);
        let log: Vec<&str> = w.log().iter().map(|e| &*e.text).collect();
        assert_eq!(log, ["4", "5", "6", "7"]);
    }

    /// The press of a machine that waits first.
    #[test]
    fn a_trigger_for_a_recording_over_a_signal() {
        let record = |wait: u32| {
            let mut rec = rec();
            rec.over("x").every(1.0);
            rec.trigger(Edge::rise("go"));
            let (go, x, y) = (rec.bool("go"), rec.real("x", 1), rec.real("y", 0));
            for t in 0..wait + 20 {
                let after = f64::from(t.saturating_sub(wait));
                rec.tick(t.into());
                rec.set(go, t >= wait);
                // Before, it is somewhere else.
                rec.set(x, if t < wait { 7.0 } else { after / 4.0 });
                rec.set(y, after);
            }
            rec.finish()
        };
        // It ends at 4.8 mm.
        assert_eq!(reals(&record(5), "x"), [0, 10, 20, 30, 40, 48]);
        assert_eq!(reals(&record(5), "y"), [0, 4, 8, 12, 16, 19]);
        assert_eq!(record(5), record(33));
    }

    #[test]
    fn a_trigger_that_does_not_fit() {
        let text = |prepare: fn(&mut Recorder)| {
            let f = || ramp(&(0..20).collect::<Vec<u32>>(), 6, prepare);
            *std::panic::catch_unwind(f)
                .unwrap_err()
                .downcast::<String>()
                .unwrap()
        };
        assert_eq!(
            text(|rec| {
                rec.trigger(Edge::above("y", 900));
            }),
            "wavesnap: the trigger never occurs: y>900"
        );
        assert_eq!(
            text(|rec| {
                rec.trigger(Edge::rise("z"));
            }),
            "wavesnap: trigger: there is no signal `z`"
        );
        assert_eq!(
            text(|rec| {
                rec.trigger(Edge::above("y", 20)).before(9);
            }),
            "wavesnap: the recording has only 4 cycles before the trigger, not 9"
        );
        assert_eq!(
            text(|rec| {
                rec.trigger(Edge::above("y", 20)).after(9);
            }),
            "wavesnap: the recording has only 5 cycles after the trigger, not 9"
        );
        assert_eq!(
            text(|rec| {
                let trigger = rec.trigger(Edge::above("y", 20));
                trigger.until(Edge::above("y", 40)).after(9);
            }),
            "wavesnap: the recording has only 4 cycles after the end, not 9"
        );
        assert_eq!(
            text(|rec| {
                rec.trigger(Edge::above("y", 20)).until(Edge::rise("z"));
            }),
            "wavesnap: until: there is no signal `z`"
        );
    }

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
        assert_eq!(w.decl(p.id()).tolerance.in_units(), [(Tick(0), 5)]);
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
            r.apply_tolerance(p.id, tolerance.into())?;
            Ok(r.finish().signals()[0].tolerance.at(Tick(0)).units)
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
    fn a_percentage_of_the_expected_value() {
        let record = |speeds: [f64; 3]| {
            let mut r = Recorder::new(Timebase::ticks());
            let speed = r.real("speed", 1);
            r.tolerance(speed, 0.5);
            r.tolerance_percent(speed, 2.0);
            for (t, value) in (0..).zip(speeds) {
                r.tick(t);
                r.set(speed, value);
            }
            r.finish()
        };
        let expected = record([1.0, 100.0, -1000.0]);
        let spans = |actual| {
            let d = crate::diff(&expected, &record(actual));
            let spans = d.signals.into_iter().map(|signal| match signal.change {
                crate::diff::Change::Changed { spans, .. } => spans,
                _ => unreachable!("it is in both"),
            });
            spans.flatten().collect::<Vec<_>>()
        };
        assert_eq!(spans([1.5, 102.0, -1020.0]), []);
        assert_eq!(spans([0.5, 98.0, -980.0]), []);
        assert_eq!(
            spans([1.6, 102.1, -1020.1]),
            [Tick(0)..Tick(3)],
            "2 % of 102.1 would be enough"
        );
        let error = |percent: f64| {
            let mut r = Recorder::new(Timebase::ticks());
            let id = r.real("p", 1).id();
            r.apply_tolerance_percent(id, percent).unwrap_err()
        };
        assert_eq!(
            error(-1.0),
            "signal `p`: a tolerance has 0 to 100 %, got -1"
        );
        assert!(error(f64::NAN).ends_with("got NaN"));
        assert!(error(0.125).ends_with("0.125 % has more than 2 decimal places"));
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
            tolerance.in_units(),
            [(Tick(0), 5), (Tick(4), 30), (Tick(8), 0)]
        );
        let at = |t| tolerance.at(Tick(t)).units;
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
    #[should_panic(expected = "message `go` has already arrived at @3")]
    fn panics_if_a_message_arrives_twice() {
        let mut rec = rec();
        let go = rec.send("a", "b", "go");
        rec.tick(3);
        rec.arrive(go);
        rec.tick(4);
        rec.arrive(go);
    }

    #[test]
    #[should_panic(expected = "unknown message (from another recorder?)")]
    fn panics_if_a_message_of_another_recorder_arrives() {
        let go = rec().send("a", "b", "go");
        rec().arrive(go);
    }

    #[test]
    fn messages_arrive_later_or_never() {
        let mut rec = rec();
        let slow = rec.send("a", "b", "slow");
        let _lost = rec.send("a", "b", "lost");
        rec.message("a", "b", "fast");
        rec.tick(2);
        let at_once = rec.send("a", "b", "at_once");
        rec.arrive(at_once);
        rec.arrive(slow);
        let recording = rec.finish();
        let arrived = recording.messages().iter().map(|m| m.arrived);
        let expected = [Some(Tick(2)), None, Some(Tick(0)), Some(Tick(2))];
        assert_eq!(arrived.collect::<Vec<_>>(), expected);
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
