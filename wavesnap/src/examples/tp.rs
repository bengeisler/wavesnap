//! # TP, the pulse timer
//!
//! A TP makes a pulse that always has the same length, for example to open a valve for a fixed time. When `in` turns on, `q`
//! is on for exactly the time `pt`, no matter how long `in` stays on.
//!
//! In the picture, `pt` is 30 ms, then 50 ms, then 70 ms. The ruler counts in `pt`, so you see that each pulse is exactly as
//! long. The second time, `in` stays on for longer than the pulse, and `et` stays at `pt` until `in` turns off. The other times,
//! `in` is already off at the end of the pulse, so `et` is 0 again at once:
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
//!     pt: Duration,
//!     q: bool,
//!     et: Duration,
//!     start: Option<Duration>,
//! }
//!
//! impl Tp {
//!     /// One cycle at the time `now`.
//!     fn call(&mut self, r#in: bool, pt: Duration, now: Duration) {
//!         self.pt = pt;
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
//! let mut timer = Tp::default();
//! let mut rec = Recorder::new(Timebase::cycles(ms(10)));
//! for t in 0..30 {
//!     let (r#in, pt) = match t {
//!         0..9 => ((1..3).contains(&t), ms(30)),
//!         9..19 => ((10..17).contains(&t), ms(50)),
//!         _ => ((20..22).contains(&t), ms(70)),
//!     };
//!     rec.tick(t);
//!     timer.call(r#in, pt, ms(10 * t));
//!     rec.sample_with("", &timer, |s, t| sample!(s, t => { r#in, q, et, pt }));
//! }
//!
//! let plot = Plot::all()
//!     .reference("et", "pt")
//!     .ruler_in("pt", "pulse", Edge::rise("q"), Edge::fall("q"));
//! let view = View::of(plot).title("The pulse is always as long as pt");
//! assert_snapshot("tp", &rec.finish(), &view);
//! ```
