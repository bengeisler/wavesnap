//! # A PID controller with anti-windup
//!
//! A controller heats something from 20 to 80 °C. At first it wants more power than the heater has, so the heater is at its
//! limit of 100 %. Meanwhile, the integral of the controller goes on growing. Without a countermeasure, it becomes much too
//! large, and the temperature overshoots. This is called windup.
//!
//! The test runs the same controller twice, without and with a countermeasure: whatever goes beyond 100 % is taken off the
//! integral again. The thin line is the setpoint:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__pid.svg"))]
//!
//! ```
//! use std::collections::VecDeque;
//! use std::time::Duration;
//! use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot, sample};
//!
//! /// Seconds per cycle.
//! const DT: f64 = 0.5;
//!
//! struct Pid {
//!     kp: f64,
//!     /// Integral and derivative time in seconds.
//!     ti: f64,
//!     td: f64,
//!     /// Time in which the integral is reset at a limit; `None`: no anti-windup.
//!     tt: Option<f64>,
//!     integral: f64,
//!     last: f64,
//! }
//!
//! impl Pid {
//!     /// One cycle. The output is from 0 to 100 %.
//!     fn call(&mut self, setpoint: f64, actual: f64) -> f64 {
//!         let error = setpoint - actual;
//!         // Of the actual value, so that a new setpoint gives no peak.
//!         let derivative = (self.last - actual) / DT;
//!         self.last = actual;
//!         let wanted = self.kp * (error + self.td * derivative) + self.integral;
//!         let output = wanted.clamp(0.0, 100.0);
//!         self.integral += self.kp / self.ti * error * DT;
//!         if let Some(tt) = self.tt {
//!             self.integral += (output - wanted) / tt * DT;
//!         }
//!         output
//!     }
//! }
//!
//! /// A controller and what it heats: 1 K per % in the end, with a time constant of 30 s and a dead time
//! /// of 2 s.
//! struct Loop {
//!     pid: Pid,
//!     delayed: VecDeque<f64>,
//!     heater: f64,
//!     temp: f64,
//! }
//!
//! impl Loop {
//!     fn new(tt: Option<f64>) -> Self {
//!         let pid = Pid { kp: 4.0, ti: 20.0, td: 0.5, tt, integral: 0.0, last: 20.0 };
//!         Loop { pid, delayed: [0.0; 4].into(), heater: 0.0, temp: 20.0 }
//!     }
//!
//!     fn call(&mut self, setpoint: f64) {
//!         self.heater = self.pid.call(setpoint, self.temp);
//!         self.delayed.push_back(self.heater);
//!         let heat = self.delayed.pop_front().unwrap();
//!         self.temp += (20.0 + heat - self.temp) / 30.0 * DT;
//!     }
//! }
//!
//! let (mut without, mut with) = (Loop::new(None), Loop::new(Some(5.0)));
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(500)));
//! for t in 0..240 {
//!     rec.tick(t);
//!     let setpoint = if t < 10 { 20.0 } else { 80.0 };
//!     for (name, controlled) in [("without", &mut without), ("with", &mut with)] {
//!         controlled.call(setpoint);
//!         rec.sample_with(name, controlled, |s, c| {
//!             s.field("setpoint", setpoint).prec(1).unit("°C");
//!             sample!(s, c => { temp: prec(1).unit("°C"), heater: prec(1).unit("%") });
//!         });
//!     }
//! }
//!
//! let plot = Plot::of(["without", "with"])
//!     .reference("without.temp", "without.setpoint")
//!     .reference("with.temp", "with.setpoint")
//!     .ruler(
//!         "The integral is too large: the temperature overshoots",
//!         Edge::above("without.temp", 81.0),
//!         Edge::below("without.temp", 81.0),
//!     )
//!     .ruler(
//!         "At its limit, but the integral goes on growing",
//!         Edge::becomes("without.heater", 100.0),
//!         Edge::change("without.heater"),
//!     )
//!     .ruler(
//!         "At its limit, and the integral is held back",
//!         Edge::becomes("with.heater", 100.0),
//!         Edge::change("with.heater"),
//!     );
//! let view = View::of(plot).title("From 20 to 80 °C, without and with anti-windup");
//! assert_snapshot("pid", &rec.finish(), &view);
//! ```
