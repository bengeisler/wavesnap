//! # TP, the pulse timer
//!
//! A TP makes a pulse that always has the same length, for example to open a valve for a fixed time. When `in` turns on, `q`
//! is on for exactly the time `pt`, no matter how long `in` stays on.
//!
//! In the picture, `in` is shorter than the pulse the first time, and longer the second time. Both pulses are 50 ms long:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__tp.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Default)]
//! struct Tp {
//!     r#in: bool,
//!     q: bool,
//!     et: Duration,
//!     start: Option<Duration>,
//! }
//!
//! impl Tp {
//!     /// One cycle at the time `now`.
//!     fn call(&mut self, r#in: bool, pt: Duration, now: Duration) {
//!         if r#in && !self.r#in && self.start.is_none() {
//!             self.start = Some(now);
//!         }
//!         self.r#in = r#in;
//!         self.et = self.start.map_or(Duration::ZERO, |start| (now - start).min(pt));
//!         self.q = self.start.is_some() && self.et < pt;
//!         if !r#in && self.et >= pt {
//!             self.start = None;
//!             self.et = Duration::ZERO;
//!         }
//!     }
//! }
//!
//! let ms = Duration::from_millis;
//! let pt = ms(50);
//! let mut timer = Tp::default();
//! let mut rec = Recorder::new(Timebase::cycles(ms(10)));
//! for t in 0..24 {
//!     rec.tick(t);
//!     timer.call((2..4).contains(&t) || (10..19).contains(&t), pt, ms(10 * t));
//!     rec.sample_with("", &timer, |s, t| sample!(s, t => { r#in, q, et }));
//! }
//!
//! let view = View::of(Plot::all().ruler("pt", Edge::rise("q"), Edge::fall("q")))
//!     .title("Each time that in turns on, there is a pulse of the same length");
//! assert_snapshot("tp", &rec.finish(), &view);
//! ```
