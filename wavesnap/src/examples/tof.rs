//! # TOF, the off-delay timer
//!
//! A TOF lets something run on for a while, for example a fan after the lamp is off. `q` turns on at once together with `in`,
//! and it turns off when `in` has been off for the time `pt`.
//!
//! In the picture, `in` is off for a short time first. It comes back before `pt` is over, so `q` stays on. After the second
//! time, `et` reaches `pt`, and `q` turns off:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__tof.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Default)]
//! struct Tof {
//!     r#in: bool,
//!     pt: Duration,
//!     q: bool,
//!     et: Duration,
//!     /// When `in` turned off; `None` before it was on for the first time.
//!     start: Option<Duration>,
//! }
//!
//! impl Tof {
//!     /// One cycle at the time `now`.
//!     fn call(&mut self, r#in: bool, pt: Duration, now: Duration) {
//!         self.pt = pt;
//!         if self.r#in && !r#in {
//!             self.start = Some(now);
//!         } else if r#in {
//!             self.start = None;
//!         }
//!         self.r#in = r#in;
//!         self.et = self.start.map_or(Duration::ZERO, |start| (now - start).min(pt));
//!         self.q = r#in || (self.start.is_some() && self.et < pt);
//!     }
//! }
//!
//! let ms = Duration::from_millis;
//! let pt = ms(50);
//! let mut timer = Tof::default();
//! let mut rec = Recorder::new(Timebase::cycles(ms(10)));
//! for t in 0..24 {
//!     rec.tick(t);
//!     timer.call((2..6).contains(&t) || (9..12).contains(&t), pt, ms(10 * t));
//!     rec.sample_with("", &timer, |s, t| sample!(s, t => { r#in, q, et, pt }));
//! }
//!
//! let plot = Plot::all()
//!     .reference("et", "pt")
//!     .ruler_in("pt", "runs on", Edge::fall("in"), Edge::fall("q"));
//! let view = View::of(plot).title("q stays on for pt after in has turned off");
//! assert_snapshot("tof", &rec.finish(), &view);
//! ```
