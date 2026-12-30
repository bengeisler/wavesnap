//! # R_TRIG, the rising edge
//!
//! `q` is on for one cycle when `clk` turns on.
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__r_trig.svg"))]
//!
//! ```
//! use wavesnap::{Recorder, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Default)]
//! struct RTrig {
//!     clk: bool,
//!     q: bool,
//!     m: bool,
//! }
//!
//! impl RTrig {
//!     /// One cycle.
//!     fn call(&mut self, clk: bool) {
//!         self.clk = clk;
//!         self.q = clk && !self.m;
//!         self.m = clk;
//!     }
//! }
//!
//! let mut trigger = RTrig::default();
//! let mut rec = Recorder::new(Timebase::ticks());
//! for t in 0..14 {
//!     rec.tick(t);
//!     trigger.call((3..7).contains(&t) || t == 10);
//!     rec.sample_with("", &trigger, |s, t| sample!(s, t => { clk, q }));
//! }
//!
//! let view = View::default()
//!     .title("q is on for one cycle when clk turns on");
//! assert_snapshot("r_trig", &rec.finish(), &view);
//! ```
