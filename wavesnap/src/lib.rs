//! Snapshot testing for recordings.
//!
//! A test records signals over time into a [`Recording`]. The recording is compared against an
//! accepted snapshot; on a mismatch the accepted trace is shown with the new one overlaid, and
//! `cargo wavesnap` lets you review and accept the change.
//!
//! # Example
//!
//! A pump that starts at tick 3 and builds up pressure:
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Recorder, Tick, Timebase, Value};
//!
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
//! let on = rec.bool("pump.on");
//! let pressure = rec.real("pump.pressure", 2); // 2 decimal places
//! let state = rec.enumeration("pump.state", ["Idle", "Run"]);
//!
//! for t in 0..8 {
//!     rec.tick(t);
//!     let running = t >= 3;
//!     rec.set(on, running);
//!     rec.set(state, if running { "Run" } else { "Idle" });
//!     rec.set(pressure, if running { 1.5 } else { 0.0 });
//! }
//! let recording = rec.finish();
//!
//! // Only changes are stored: `on` changed at tick 0 (to false) and tick 3 (to true).
//! let on_trace = recording.trace(on.id());
//! assert_eq!(on_trace.changes().len(), 2);
//! assert_eq!(recording.value_at(on.id(), Tick(2)), &Value::Bool(false));
//! assert_eq!(recording.value_at(on.id(), Tick(5)), &Value::Bool(true));
//!
//! // Reals are fixed point: 1.5 with 2 decimal places is stored as 150.
//! assert_eq!(recording.value_at(pressure.id(), Tick(5)), &Value::Real(150));
//!
//! // The recording covers ticks 0..8.
//! assert_eq!(recording.end(), Tick(8));
//! ```
//!
//! # Concepts
//!
//! - **Time** is discrete: [`Tick`]s, starting at 0. A [`Timebase`] says what a tick means in
//!   real time, for display.
//! - **Signals** have a name ([`SignalPath`], dots form groups), a [`Kind`] and display/compare
//!   hints, bundled in a [`SignalDecl`].
//! - **Values** ([`Value`]) are stored as change points only (sample-and-hold). Every signal
//!   starts [`Value::Undefined`] at tick 0.
//! - **Reals** are fixed-point numbers. Floats are rounded once, when recorded (half to even,
//!   based on the exact binary value), so comparisons and files are exact and platform-independent.
//! - A [`Recording`] is immutable and always **canonical**: the same signal history always has
//!   exactly one representation. [`diff()`] compares two recordings the way a snapshot test does.
//!
//! # Recording
//!
//! [`Recorder`] is the only way to build a recording from code. Misuse such as time going
//! backwards panics, because it is a bug in the test. Two ways to feed it:
//!
//! - **Typed handles:** declare each signal, get a [`Signal`] handle, [`Recorder::set`] values.
//! - **State structs:** describe once how a struct maps to signals, then sample it every tick with
//!   [`Recorder::sample_with`]. The mapping lives in test code, production types stay untouched.
//!   The [`sample!`] macro derives names from field names and kinds from field types:
//!
//! ```
//! use wavesnap::{Recorder, Sampler, Timebase, sample};
//!
//! #[derive(Debug)]
//! enum State { Idle, Run }
//! struct Pump { on: bool, pressure: f64, state: State }
//!
//! fn sample_pump(s: &mut Sampler, p: &Pump) {
//!     sample!(s, p => { on, pressure: prec(2).unit("bar").tolerance(0.05), state });
//! }
//!
//! let mut rec = Recorder::new(Timebase::ticks());
//! let mut pump = Pump { on: false, pressure: 0.0, state: State::Idle };
//! for t in 0..10 {
//!     rec.tick(t);
//!     if t == 3 {
//!         pump = Pump { on: true, pressure: 1.5, state: State::Run };
//!     }
//!     rec.sample_with("pump", &pump, sample_pump);
//! }
//! let recording = rec.finish();
//! assert_eq!(recording.signals().len(), 3);
//! ```
//!
//! # Snapshot tests
//!
//! [`assert_snapshot`] compares a recording with the accepted snapshot of that name, stored next
//! to the test in `snapshots/<test file>__<name>.wave`:
//!
//! ```no_run
//! use wavesnap::{Recorder, Timebase, assert_snapshot};
//!
//! let mut rec = Recorder::new(Timebase::ticks());
//! let on = rec.bool("pump.on");
//! for t in 0..8 {
//!     rec.tick(t);
//!     rec.set(on, t >= 3);
//! }
//! assert_snapshot("startup", &rec.finish());
//! ```
//!
//! The first run fails and writes `startup.wave.new` for review. `cargo wavesnap review` shows
//! each pending snapshot and accepts or rejects it (see the `cargo-wavesnap` crate);
//! `WAVESNAP_UPDATE=always` accepts all instead. From then on, a difference fails the test with
//! a drawing of the accepted and the new recording. Every accepted snapshot has an SVG image
//! next to it (`startup.svg`), and a failing one also writes an image of the differences
//! (`startup.diff.svg`).
//!
//! # Reading the internals
//!
//! Crate-private parts (the builder that owns all recording invariants) are documented too:
//! `cargo doc -p wavesnap --document-private-items --open`.
#![warn(missing_docs)]

mod annotation;
mod diff;
pub mod format;
mod record;
mod recording;
pub mod render;
mod runtime;
mod signal;
mod time;
mod value;

pub use annotation::Event;
pub use diff::{Change, Diff, Note, SignalDiff, diff};
#[doc(hidden)]
pub use record::autoref as __private;
pub use record::{
    Enum, Field, IntType, NumericType, Real, Recorder, SampleValue, Sampler, Signal, SignalType,
    Text,
};
pub use recording::{LogEntry, Recording, Trace};
pub use runtime::{Outcome, assert_snapshot, check};
pub use signal::{
    CompareHint, DisplayHint, Interpolation, Kind, MAX_PREC, PathError, Radix, Scale, SignalDecl,
    SignalId, SignalPath,
};
pub use time::{Tick, TimeUnit, Timebase};
pub use value::Value;
