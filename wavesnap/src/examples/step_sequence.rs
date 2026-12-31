//! # A step sequence
//!
//! A tank fills until it is full, heats its content to 60 °C and drains. The table has a row for every
//! change of the step or an output, so it reads like the specification of the sequence.
//!
#![cfg_attr(
    all(doc, not(doctest)),
    doc = include_str!("../snapshots/doc__step_sequence.md")
)]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Recorder, Table, Timebase, View, assert_snapshot, sample};
//!
//! #[derive(Debug, Clone, Copy, PartialEq)]
//! enum Step {
//!     Idle,
//!     Fill,
//!     Heat,
//!     Drain,
//! }
//!
//! /// The outputs follow from the step.
//! struct Sequence {
//!     step: Step,
//!     inlet: bool,
//!     heater: bool,
//!     outlet: bool,
//! }
//!
//! impl Sequence {
//!     /// One cycle.
//!     fn call(&mut self, start: bool, level: f64, temp: f64) {
//!         self.step = match self.step {
//!             Step::Idle if start => Step::Fill,
//!             Step::Fill if level >= 8.0 => Step::Heat,
//!             Step::Heat if temp >= 60.0 => Step::Drain,
//!             Step::Drain if level <= 0.0 => Step::Idle,
//!             step => step,
//!         };
//!         self.inlet = self.step == Step::Fill;
//!         self.heater = self.step == Step::Heat;
//!         self.outlet = self.step == Step::Drain;
//!     }
//! }
//!
//! let mut sequence = Sequence { step: Step::Idle, inlet: false, heater: false, outlet: false };
//! // The tank: level in liters, temperature in °C.
//! let (mut level, mut temp) = (0.0, 20.0);
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(100)));
//! for t in 0..32 {
//!     rec.tick(t);
//!     sequence.call(t == 3, level, temp);
//!     level += if sequence.inlet { 1.0 } else if sequence.outlet { -2.0 } else { 0.0 };
//!     temp += if sequence.heater { 4.0 } else { 0.0 };
//!     rec.sample_with("", &sequence, |s, q| {
//!         s.label("step", &format!("{:?}", q.step));
//!         sample!(s, q => { inlet, heater, outlet });
//!     });
//!     rec.sample_with("tank", &(level, temp), |s, (level, temp)| {
//!         s.field("level", *level).prec(1).unit("l");
//!         s.field("temp", *temp).prec(1).unit("°C");
//!     });
//! }
//!
//! let view = View::of(Table::of(["step", "inlet", "heater", "outlet"]))
//!     .title("Fill, heat, drain");
//! assert_snapshot("step_sequence", &rec.finish(), &view);
//! ```
//!
//! To see the level and the temperature as curves, use a [`Plot`](crate::Plot) instead, or your own
//! [`Representation`](crate::Representation).
