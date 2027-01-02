//! # A watchdog for cyclic telegrams
//!
//! A controller and a drive exchange data every 4 ms. If three telegrams in a row are missing, the drive stops by itself. This
//! is what PROFINET devices do by default.
//!
//! The test loses one telegram at 300 ms, which doesn't matter yet. From 600 to 640 ms the cable is unplugged, and the drive
//! stops. An arrow for each of the 480 messages would fill many pages. So wavesnap draws how long ago the last telegram was, and
//! below it only the messages at the two gaps:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__watchdog.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Recorder, SequenceDiagram, Timebase, View, assert_snapshot, sample};
//!
//! /// Cycles between two telegrams.
//! const UPDATE: u64 = 4;
//!
//! struct Setpoint {
//!     speed: f64,
//! }
//!
//! struct Actual {
//!     speed: f64,
//!     fault: bool,
//! }
//!
//! #[derive(Default)]
//! struct Drive {
//!     wanted: f64,
//!     speed: f64,
//!     fault: bool,
//!     /// Cycles since the last telegram.
//!     silence: u64,
//! }
//!
//! impl Drive {
//!     /// One cycle of 1 ms. Returns whether the watchdog has just stopped it.
//!     fn call(&mut self, received: Option<&Setpoint>, reset: bool) -> bool {
//!         self.silence += 1;
//!         if let Some(setpoint) = received {
//!             self.wanted = setpoint.speed;
//!             self.silence = 0;
//!         }
//!         let expired = self.silence >= 3 * UPDATE && !self.fault;
//!         self.fault = (self.fault || expired) && !reset;
//!         let goal = if self.fault { 0.0 } else { self.wanted };
//!         self.speed += (goal - self.speed).clamp(-15.0, 15.0);
//!         expired
//!     }
//! }
//!
//! let mut drive = Drive::default();
//! let mut knows_fault = false;
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
//! for t in 0..1000 {
//!     rec.tick(t);
//!     let connected = t != 300 && !(600..640).contains(&t);
//!     let mut setpoint = None;
//!     if t % UPDATE == 0 && connected {
//!         let speed = if t < 100 || knows_fault { 0.0 } else { 1500.0 };
//!         let sent = Setpoint { speed };
//!         rec.message_with("plc", "drive", "setpoint", &sent, |s, m| {
//!             sample!(s, m => { speed: prec(0).unit("rpm") });
//!         });
//!         setpoint = Some(sent);
//!     }
//!     let reset = t == 700;
//!     if reset {
//!         rec.message("plc", "drive", "reset");
//!         knows_fault = false;
//!     }
//!     if drive.call(setpoint.as_ref(), reset) {
//!         rec.log("watchdog stops the drive");
//!     }
//!     if t % UPDATE == 1 && connected && t != 301 {
//!         let actual = Actual { speed: drive.speed, fault: drive.fault };
//!         rec.message_with("drive", "plc", "actual", &actual, |s, m| {
//!             sample!(s, m => { speed: prec(0).unit("rpm"), fault });
//!         });
//!         knows_fault = actual.fault;
//!     }
//! }
//!
//! let view = View::of(SequenceDiagram::all()).title("Three missing telegrams stop the drive");
//! assert_snapshot("watchdog", &rec.finish(), &view);
//! ```
