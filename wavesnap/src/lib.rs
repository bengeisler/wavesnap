//! Snapshot tests for systems that change over time, such as controllers, drives and protocols.
//!
//! This page explains the concepts one after the other. Each one only needs those before it. At the end, a complete
//! [example](#example) puts them together.
//!
//! # Time
//!
//! wavesnap counts time in ticks. A [tick](Tick) is the smallest step of your system, such as a cycle of a PLC. A
//! [`Timebase`] says how long it takes, so that pictures can show ms or s.
//!
//! A measurement has time stamps instead. With [`Recorder::at`], wavesnap works out the values at even ticks from them. Only
//! the time since the first one counts, so the clock can start anywhere.
//!
//! # Signals
//!
//! A signal has one value at each tick. It keeps this value until it gets another one. Each signal has a name and a
//! [type](data::Kind), and a number can also have a unit and decimal places.
//!
//! Two things happen in a system that aren't signals, because they have no value in between:
//!
//! | | For example | Method |
//! |---|---|---|
//! | A message goes from one participant to another | a command and its answer | [`Recorder::message`] |
//! | The system reports something | "recipe loaded", an error code | [`Recorder::log`] |
//!
//! # Recording
//!
//! A [`Recording`] contains all signals, messages and log entries from the first tick to the last one. This is the data,
//! and nothing else is ever compared.
//!
//! A [`Recorder`] makes it. In each cycle, you call [`tick`](Recorder::tick) and then record the values. If they are fields of
//! a struct, [`sample!`] reads them. Otherwise, declare each signal, for example with [`Recorder::bool`], and
//! [`set`](Recorder::set) it.
//!
//! The data can also come from somewhere else, such as a file with a measurement. [`Recorder::sample_rows`] records it row by
//! row, and wavesnap doesn't need to know the format.
//!
//! A recording can also start when something happens, for example when a motor gets its command. This event is its
//! [trigger](Recorder::trigger), and the time counts from there.
//! It can end in the same way.
//!
//! # Comparing
//!
//! A comparison has two recordings. The expected one says what is right, and the actual one is checked. Where the expected one
//! comes from depends on the test:
//!
//! | The expected recording | Function |
//! |---|---|
//! | comes from an earlier run of the same test, and a person has accepted it | [`assert_snapshot`] |
//! | is a second one that the test makes, such as the measurement of a machine that is compared with its simulation | [`assert_agree`] |
//!
//! Both follow the same rules. Two recordings are the same if all values are the same at each tick. If something happens one
//! tick later, they differ. [`diff()`] lists all rules. You can loosen them in three ways:
//!
//! - **With a [tolerance](Recorder::tolerance)**, a number may differ a little. This is for measured and calculated values. It
//!   can also be a [percentage](Recorder::tolerance_percent) of the value.
//! - **With a [tolerance of the time](Recorder::time_tolerance)**, everything may happen a little earlier or later. This is for
//!   measurements.
//! - **Over another signal than the time.** A press has to have the right force at the right position, no matter when it gets
//!   there. [`Recorder::over`] compares where a signal has the same value, instead of at the same tick.
//!
//! # Accepting
//!
//! This is only for [`assert_snapshot`]. If the test has both recordings, there is nothing to accept.
//!
//! The first recording can't be compared with anything, so a person has to look at it and accept it. It is then stored as a
//! text file next to the test. [`assert_snapshot`] compares each new recording with this file, and fails the test if they
//! differ. Then a person decides again: either it is a mistake, or the new recording becomes the accepted one.
//!
//! The program for this is `cargo wavesnap review`. You get it with `cargo install cargo-wavesnap`.
//!
//! # Pictures
//!
//! A [`View`] says how to draw a recording:
//!
//! - [`Plot`] draws signals as curves. This is the default.
//! - [`XyPlot`] draws one signal over another, such as the path of a gantry, also around a center, and single points, such as poles and zeros.
//! - [`Table`] has a row for each change. It suits step sequences.
//! - [`SequenceDiagram`] draws messages as arrows between the participants.
//! - With [`Representation`](representation::Representation), you can write your own.
//!
//! If one picture can't show everything, a view can have [several](View::also).
//!
//! The picture is made from the data, and isn't compared. This gives you two guarantees:
//!
//! - **If only the picture changes, no test fails.** You can choose another view at any time.
//! - **If the data changes, you always see it.** The change is drawn in the picture, enlarged if it is too small. What can't
//!   be drawn is written below it, also for signals that the picture leaves out.
//!
//! So if you accept the picture, you accept the data.
//!
//! # Example
//!
//! A boiler keeps its water between 60 and 65 °C. A tick is one second, and the signals are its two fields:
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Recorder, Timebase, View, assert_snapshot, sample};
//!
//! struct Boiler {
//!     heater: bool,
//!     temperature: f64,
//! }
//!
//! impl Boiler {
//!     /// One cycle of a second.
//!     fn cycle(&mut self) {
//!         if self.temperature < 60.0 {
//!             self.heater = true;
//!         } else if self.temperature > 65.0 {
//!             self.heater = false;
//!         }
//!         self.temperature += if self.heater { 0.2 } else { -0.1 };
//!     }
//! }
//!
//! let mut boiler = Boiler { heater: false, temperature: 62.0 };
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
//! for t in 0..180 {
//!     boiler.cycle();
//!     rec.tick(t);
//!     rec.sample_with("", &boiler, |s, boiler| {
//!         sample!(s, boiler => { heater, temperature: prec(1).unit("°C") });
//!     });
//! }
//!
//! let view = View::default().title("The heater keeps the water between 60 and 65 °C");
//! assert_snapshot("boiler", &rec.finish(), &view);
//! ```
//!
//! This is the picture that you review and accept:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__boiler.svg"))]
//!
//! Now somebody changes the boiler, and the heater turns off at 67 instead of 65 °C. The test fails, and draws the accepted
//! recording in red and the new one in green:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__boiler.svg"))]
//!
//! The same recording can also be a table, which shows how long the heater is on and off. It leaves out the temperature, and
//! says so:
//!
//! ```
//! # use std::time::Duration;
//! # use wavesnap::{Recorder, Timebase, assert_snapshot};
//! use wavesnap::{Table, View};
//!
//! # let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
//! # let (on, celsius) = (rec.bool("heater"), rec.real("temperature", 1));
//! # rec.unit(celsius, "°C");
//! # let (mut heater, mut temperature) = (false, 62.0);
//! # for t in 0..180 {
//! #     if temperature < 60.0 { heater = true } else if temperature > 65.0 { heater = false }
//! #     temperature += if heater { 0.2 } else { -0.1 };
//! #     rec.tick(t);
//! #     rec.set(on, heater);
//! #     rec.set(celsius, temperature);
//! # }
//! # let recording = rec.finish();
//! let view = View::of(Table::of(["heater"]));
//! assert_snapshot("boiler_table", &recording, &view);
//! ```
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__boiler_table.svg"))]
//!
//! # More examples
//!
//! - [Small ones](examples), such as timers, a PID controller or SPI
//! - [A servo axis](https://github.com/bengeisler/wavesnap/tree/main/examples/servo), which uses everything that wavesnap
//!   can do
//! - [A press, a cam, a gantry and a Bode plot](https://github.com/bengeisler/wavesnap/tree/main/examples/over), which are compared
//!   over a position, an angle, a path and a frequency
//! - [A motor and its simulation](https://github.com/bengeisler/wavesnap/tree/main/examples/simulation), which compares a
//!   measurement from a CSV or JSON Lines file with a simulation
//!
//! # Work on wavesnap itself
//!
//! The private parts have documentation too. Build it with
//! `cargo doc -p wavesnap --document-private-items --open`.
#![warn(missing_docs)]

mod align;
mod amount;
mod annotation;
pub mod diff;
#[cfg(any(doc, doctest))]
pub mod examples;
pub mod format;
#[cfg(fuzzing)]
#[doc(hidden)]
pub mod invariants;
#[cfg(all(test, not(fuzzing)))]
mod invariants;
pub mod record;
mod recording;
mod register;
pub mod render;
pub mod representation;
#[doc(hidden)]
pub mod review;
mod runtime;
mod sequence;
mod signal;
mod table;
mod time;
mod value;
mod view;
mod xy;

/// What a [`Recording`] consists of. You need it to read a recording yourself, for example in your own
/// [representation].
pub mod data {
    pub use crate::amount::Amount;
    pub use crate::recording::{LogEntry, Message, Trace};
    pub use crate::signal::{
        Deviation, Kind, MAX_PREC, PathError, SignalDecl, SignalId, SignalPath, Tolerance,
    };
    pub use crate::time::TimeUnit;
    pub use crate::value::Value;
}

pub use annotation::Edge;
#[doc(inline)]
pub use diff::diff;
#[doc(inline)]
pub use record::Recorder;
#[doc(hidden)]
pub use record::autoref as __private;
pub use recording::Recording;
pub use register::Register;
pub use runtime::{Outcome, assert_agree, assert_snapshot, check_snapshot};
pub use sequence::SequenceDiagram;
pub use table::Table;
pub use time::{Tick, Timebase};
pub use view::{Interpolation, Plot, Radix, Scale, View};
pub use xy::{Symbol, XyPlot};
