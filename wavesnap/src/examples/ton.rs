//! # TON, the on-delay timer
//!
//! A TON switches something on with a delay, for example a motor that may only start after a warning. `q` turns on when `in`
//! has been on for the time `pt`. `et` counts how long that has been so far.
//!
//! In the picture, the first pulse of `in` is too short, so nothing happens. The second one is long enough, and the ruler
//! shows that the delay is 50 ms:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__ton.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Default)]
//! struct Ton {
//!     r#in: bool,
//!     q: bool,
//!     et: Duration,
//!     start: Option<Duration>,
//! }
//!
//! impl Ton {
//!     /// One cycle at the time `now`.
//!     fn call(&mut self, r#in: bool, pt: Duration, now: Duration) {
//!         self.r#in = r#in;
//!         self.start = r#in.then(|| self.start.unwrap_or(now));
//!         self.et = self.start.map_or(Duration::ZERO, |start| (now - start).min(pt));
//!         self.q = r#in && self.et >= pt;
//!     }
//! }
//!
//! let ms = Duration::from_millis;
//! let pt = ms(50);
//! let mut timer = Ton::default();
//! let mut rec = Recorder::new(Timebase::cycles(ms(10)));
//! for t in 0..24 {
//!     rec.tick(t);
//!     timer.call((2..5).contains(&t) || (8..18).contains(&t), pt, ms(10 * t));
//!     rec.sample_with("", &timer, |s, t| sample!(s, t => { r#in, q, et }));
//! }
//!
//! let view = View::of(Plot::all().ruler("pt", Edge::rise("in"), Edge::rise("q")))
//!     .title("q turns on when in has been on for pt");
//! assert_snapshot("ton", &rec.finish(), &view);
//! ```
