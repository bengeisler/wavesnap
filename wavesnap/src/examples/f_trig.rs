//! # F_TRIG, the falling edge
//!
//! This is the counterpart of [`R_TRIG`](super::r_trig): `q` is on for one cycle when `clk` turns off.
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__f_trig.svg"))]
//!
//! Look at the first cycle: `q` is on, although `clk` hasn't turned off. This isn't a mistake in the example. The standard
//! IEC 61131-3 defines the block as `Q := NOT CLK AND NOT M; M := NOT CLK;`, and `M` is off at the beginning. Some
//! manufacturers do it differently. It is easy to miss this in the code, but not in the picture.
//!
//! ```
//! use wavesnap::{Recorder, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Default)]
//! struct FTrig {
//!     clk: bool,
//!     q: bool,
//!     m: bool,
//! }
//!
//! impl FTrig {
//!     /// One cycle.
//!     fn call(&mut self, clk: bool) {
//!         self.clk = clk;
//!         self.q = !clk && !self.m;
//!         self.m = !clk;
//!     }
//! }
//!
//! let mut trigger = FTrig::default();
//! let mut rec = Recorder::new(Timebase::ticks());
//! for t in 0..14 {
//!     rec.tick(t);
//!     trigger.call((3..7).contains(&t) || t == 10);
//!     rec.sample_with("", &trigger, |s, t| sample!(s, t => { clk, q }));
//! }
//!
//! let view = View::default()
//!     .title("q is on for one cycle when clk turns off")
//!     .explain("cycle 0", "q is on, as clk is off in the first cycle");
//! assert_snapshot("f_trig", &rec.finish(), &view);
//! ```
