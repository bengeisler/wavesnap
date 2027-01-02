//! # A trapezoidal motion profile
//!
//! An axis moves by 100 mm: it accelerates, runs at a constant speed, and brakes. The curve of its speed is a trapezoid. Then it
//! moves by 16 mm. This is too short to reach the full speed, so it brakes right after accelerating, and the trapezoid
//! becomes a triangle.
//!
//! The speed and the position change steadily. So they are drawn with sloped lines instead of steps, see
//! [`Plot::interpolation`](crate::Plot::interpolation):
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__motion_profile.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Edge, Interpolation, Plot, Recorder, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Debug, Clone, Copy, PartialEq)]
//! enum Phase {
//!     Rest,
//!     Accelerate,
//!     Run,
//!     Brake,
//! }
//!
//! struct Setpoint {
//!     phase: Phase,
//!     acceleration: f64,
//!     speed: f64,
//!     position: f64,
//! }
//!
//! /// A move from rest to rest.
//! struct Move {
//!     distance: f64,
//!     acceleration: f64,
//!     /// The highest speed that is reached.
//!     speed: f64,
//! }
//!
//! impl Move {
//!     fn new(distance: f64, speed: f64, acceleration: f64) -> Self {
//!         // Accelerating and braking takes v²/a.
//!         let speed = speed.min((distance * acceleration).sqrt());
//!         Move { distance, acceleration, speed }
//!     }
//!
//!     /// The setpoint `t` seconds after the start.
//!     fn at(&self, t: f64) -> Setpoint {
//!         let &Move { distance, acceleration: a, speed: v } = self;
//!         let ramp = v / a;
//!         let run = distance / v - ramp;
//!         let left = 2.0 * ramp + run - t;
//!         let (phase, acceleration, speed, position) = if t < 0.0 {
//!             (Phase::Rest, 0.0, 0.0, 0.0)
//!         } else if t < ramp {
//!             (Phase::Accelerate, a, a * t, a * t * t / 2.0)
//!         } else if t < ramp + run {
//!             (Phase::Run, 0.0, v, v * (t - ramp / 2.0))
//!         } else if left > 1e-9 {
//!             (Phase::Brake, -a, a * left, distance - a * left * left / 2.0)
//!         } else {
//!             (Phase::Rest, 0.0, 0.0, distance)
//!         };
//!         Setpoint { phase, acceleration, speed, position }
//!     }
//! }
//!
//! // 100 mm and 16 mm, at 50 mm/s and 100 mm/s². The second one is too short: 50²/100 = 25 mm.
//! let (long, short) = (Move::new(100.0, 50.0, 100.0), Move::new(16.0, 50.0, 100.0));
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(25)));
//! for t in 0..180_u32 {
//!     rec.tick(t.into());
//!     let seconds = f64::from(t) * 0.025;
//!     let mut axis = long.at(seconds - 0.25);
//!     if seconds >= 3.25 {
//!         axis = short.at(seconds - 3.25);
//!         axis.position += long.distance;
//!     }
//!     rec.sample_with("", &axis, |s, a| {
//!         sample!(s, a => {
//!             phase,
//!             acceleration: prec(1).unit("mm/s²"),
//!             speed: prec(2).unit("mm/s"),
//!             position: prec(2).unit("mm"),
//!         });
//!     });
//! }
//!
//! let plot = Plot::all()
//!     .interpolation("speed", Interpolation::Linear)
//!     .interpolation("position", Interpolation::Linear)
//!     .ruler("move", Edge::becomes("phase", "Accelerate"), Edge::becomes("phase", "Rest"));
//! let view = View::of(plot).title("100 mm, then 16 mm");
//! assert_snapshot("motion_profile", &rec.finish(), &view);
//! ```
