//! wavesnap tests how a system behaves over time, for example a motor, a valve or a protocol.
//!
//! A test runs the system cycle by cycle and records some of its signals. The first time, you look at the
//! picture and accept it. After that, the test compares every new recording with the accepted one. If
//! something has changed, it fails and draws both, so you can see what is different and when.
//!
//! Most snapshot tools compare what they show you, a text or an image. wavesnap keeps the two apart: it compares
//! the recorded data, and the picture is only there for you. So you can rely on two things:
//!
//! - **If only the picture changes, no test fails.** You can choose another view or a better title at any time.
//! - **If the data changes, you always see it.** The change is drawn, enlarged if it is too small, or written below
//!   the picture.
//!
//! So if you approve the picture, you approve the data.
//!
//! # Example
//!
//! A boiler keeps its water between 60 and 65 °C. The heater turns on when the water is too cold, and
//! off when it is warm enough. This is the picture of the test below:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__boiler.svg"))]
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
//! Now somebody changes the boiler, and the heater turns off at 67 instead of 65 °C. The test fails and draws the
//! accepted recording in red and the new one in green:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__boiler.svg"))]
//!
//! The [servo axis](https://github.com/bengeisler/wavesnap/tree/main/examples/servo) is a larger example.
//! It goes through all of the topics below, and shows many more pictures. The [small examples](examples) show
//! one thing each, such as timers, a PID controller or SPI.
//!
//! By default, wavesnap compares what happened at the same time. With [`over`](Recorder::over), it compares a press at
//! the same position, a cam at the same angle, or a Bode plot at the same frequency. There is
//! [an example for these](https://github.com/bengeisler/wavesnap/tree/main/examples/over) as well.
//!
//! # Record signals
//!
//! A [`Recorder`] collects what happens. [`tick`](Recorder::tick) says which cycle it is, and a
//! [`Timebase`] how long a cycle takes. There are two ways to record a signal:
//!
//! - [`sample!`] reads the fields of a struct, as above. The struct itself doesn't have to know wavesnap.
//! - If there is no struct, declare each signal, for example with [`Recorder::bool`], and
//!   [`set`](Recorder::set) its values.
//!
//! Not everything that happens is a signal. This table helps you choose:
//!
//! | What happens | For example | Record it with |
//! |---|---|---|
//! | something has a value all the time | a temperature, a state, "fault is active" | a signal |
//! | one participant sends something to another | a command and its answer | [`Recorder::message`] |
//! | the system reports something once | "recipe loaded", an error code | [`Recorder::log`] |
//!
//! # Accept and compare
//!
//! [`assert_snapshot`] compares the recording with the accepted one, which is a text file next to the
//! test. When you run a test for the first time, there is no such file yet, so the test fails. Look at the
//! picture with `cargo wavesnap review`, accept it, and commit the files. When a later change makes the test
//! fail, you review it in the same way: either it is a mistake, or you accept the new recording.
//!
//! `cargo wavesnap` is a program of its own, which you get with `cargo install cargo-wavesnap`.
//!
//! # Allow small differences
//!
//! Measured or calculated values may differ a little each time. With a
//! [tolerance](Field::tolerance), the test only fails if a value is further away than that.
//!
//! # Choose how to show it
//!
//! The recording is the data, and a [`View`] is a picture of it. Without further settings, wavesnap draws all signals as
//! curves. The same recording of the boiler can also be a table. Now you don't see the temperature, but how long the
//! heater is on and off:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__boiler_table.md"))]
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
//! A view can't make a test fail, so you can change it at any time. It can't hide anything either: what it leaves out is
//! listed below, and if the temperature changes, the test still fails and says so.
//!
//! - [`Plot`] draws curves. You can choose the signals, draw a setpoint into the plot of the actual value, and
//!   measure the time between two events.
//! - [`Table`] has a row for each change, which suits step sequences.
//! - [`Sequence`] draws messages as arrows between the participants.
//! - If none of them fits, write your own [`Representation`].
//!
//! # Work on wavesnap itself
//!
//! The private parts have documentation too. Build it with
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
    Enum, Field, IntType, Numeric, Over, Real, Recorder, SampleValue, Sampler, Signal, SignalType,
    Text,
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
