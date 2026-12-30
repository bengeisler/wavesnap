//! # F_TRIG, the falling edge
//!
//! `q` is on for one cycle when `clk` turns off.
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__f_trig.svg"))]
//!
//! **Mind the first cycle:** if `clk` is off when the program starts, `q` is on, although nothing has
//! fallen. This follows from the code in IEC 61131-3, `Q := NOT CLK AND NOT M; M := NOT CLK;`, as `M` is
//! off at first. Some manufacturers deviate from it. In the code it is easy to miss, in the picture it
//! isn't.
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
//!     .legend("cycle 0", "q is on, as clk is off in the first cycle");
//! assert_snapshot("f_trig", &rec.finish(), &view);
//! ```
