//! # Debouncing a button
//!
//! When you press a button, its contact opens and closes several times within a few milliseconds. A program would count each
//! time as a press. So it has to wait until the contact has been stable for 10 ms.
//!
//! In the picture, `contact` bounces when the button is pressed and when it is released, but `pressed` changes only once each
//! time. The rulers start at the last bounce:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__debounce.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Default)]
//! struct Debounce {
//!     contact: bool,
//!     pressed: bool,
//!     /// How long the contact has been different from `pressed`.
//!     stable: Duration,
//! }
//!
//! impl Debounce {
//!     fn call(&mut self, contact: bool, dt: Duration) {
//!         self.stable = if contact == self.contact { self.stable + dt } else { Duration::ZERO };
//!         self.contact = contact;
//!         if contact == self.pressed {
//!             self.stable = Duration::ZERO;
//!         } else if self.stable >= Duration::from_millis(10) {
//!             self.pressed = contact;
//!             self.stable = Duration::ZERO;
//!         }
//!     }
//! }
//!
//! let ms = Duration::from_millis(1);
//! let mut button = Debounce::default();
//! let mut rec = Recorder::new(Timebase::cycles(ms));
//! // When the contact changes: it bounces when it is pressed and when it is released.
//! let changes = [10, 11, 13, 14, 15, 18, 19, 50, 52, 53, 54, 55];
//! for t in 0..80 {
//!     rec.tick(t);
//!     let contact = changes.iter().filter(|change| **change <= t).count() % 2 == 1;
//!     button.call(contact, ms);
//!     rec.sample_with("", &button, |s, b| {
//!         sample!(s, b => { contact, pressed, stable: unit("ms") });
//!     });
//! }
//!
//! let plot = Plot::all()
//!     .ruler("press", Edge::rise("contact"), Edge::rise("pressed"))
//!     .ruler("release", Edge::fall("contact"), Edge::fall("pressed"));
//! let view = View::of(plot).title("pressed follows contact after 10 ms without a change");
//! assert_snapshot("debounce", &rec.finish(), &view);
//! ```
