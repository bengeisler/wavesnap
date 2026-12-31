//! Snapshot testing for what a system does over time.
//!
//! A test records signals into a [`Recording`]. It is compared with an accepted snapshot; on a
//! mismatch the test shows what changed, and `cargo wavesnap` lets you review and accept it.
//!
//! **The recording decides whether a test passes, a [`View`] only how it is shown.** So what you give
//! the recorder can fail the test, and what you give the view can't.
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
//!   real time.
//! - **Signals** have a name ([`SignalPath`], dots form groups), a [`Kind`], and if you like a
//!   unit and a tolerance, bundled in a [`SignalDecl`].
//! - **Values** ([`Value`]) are stored as change points only (sample-and-hold). Every signal
//!   starts [`Value::Undefined`] at tick 0.
//! - **Reals** are fixed-point numbers. Floats are rounded once, when recorded (half to even,
//!   based on the exact binary value), so comparisons and files are exact and platform-independent.
//! - A [`Recording`] is immutable and always **canonical**: the same signal history always has
//!   exactly one representation. [`diff()`] compares two recordings the way a snapshot test does.
//! - A [`View`] says how a recording is shown: as curves ([`Plot`]), as a [`Table`] with a row per
//!   change, as a [`Sequence`] of messages, or by a [`Representation`] of your own.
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
//! use wavesnap::{Recorder, Timebase, View, assert_snapshot};
//!
//! let mut rec = Recorder::new(Timebase::ticks());
//! let on = rec.bool("pump.on");
//! for t in 0..8 {
//!     rec.tick(t);
//!     rec.set(on, t >= 3);
//! }
//! assert_snapshot("startup", &rec.finish(), &View::default());
//! ```
//!
//! The first run fails and writes `startup.wave.new` for review. `cargo wavesnap review` shows
//! each pending snapshot and accepts or rejects it (see the `cargo-wavesnap` crate);
//! `WAVESNAP_UPDATE=always` accepts all instead. From then on, a difference fails the test with
//! a drawing of the accepted and the new recording. Every accepted snapshot has a picture
//! next to it (`startup.svg`, or `startup.md` for a table), and a failing one also writes a picture
//! of the differences (`startup.diff.svg` or `startup.diff.html`).
//!
//! # Reading the internals
//!
//! Crate-private parts (the builder that owns all recording invariants) are documented too:
//! `cargo doc -p wavesnap --document-private-items --open`.
#![warn(missing_docs)]

mod align;
mod annotation;
mod diff;
#[cfg(any(doc, doctest))]
pub mod examples;
pub mod format;
mod record;
mod recording;
pub mod render;
mod representation;
#[doc(hidden)]
pub mod review;
mod runtime;
mod sequence;
mod signal;
mod table;
mod time;
mod value;
mod view;

pub use annotation::Edge;
pub use diff::{Change, Diff, LogDiff, MessageDiff, Note, SignalDiff, diff};
#[doc(hidden)]
pub use record::autoref as __private;
pub use record::{
    Enum, Field, IntType, Numeric, Real, Recorder, SampleValue, Sampler, Signal, SignalType, Text,
};
pub use recording::{LogEntry, Message, Recording, Trace};
pub use representation::{Curve, Cut, Output, Representation, Row, Section};
pub use runtime::{Outcome, assert_snapshot, check};
pub use sequence::Sequence;
pub use signal::{Kind, MAX_PREC, PathError, SignalDecl, SignalId, SignalPath, Tolerance};
pub use table::Table;
pub use time::{Tick, TimeUnit, Timebase};
pub use value::Value;
pub use view::{Interpolation, Plot, Radix, Scale, View};
