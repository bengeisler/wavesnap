//! # A step sequence
//!
//! A tank is filled, its content is heated to 60 °C, and then it is drained. What matters here is the order of the steps, and
//! which outputs are on in each of them. A [`Table`](crate::Table) shows this better than curves. You can compare it with the
//! specification line by line:
//!
#![cfg_attr(
    all(doc, not(doctest)),
    doc = include_str!("../snapshots/doc__step_sequence.svg")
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
//! struct SequenceDiagram {
//!     step: Step,
//!     inlet: bool,
//!     heater: bool,
//!     outlet: bool,
//! }
//!
//! impl SequenceDiagram {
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
//! let mut sequence = SequenceDiagram { step: Step::Idle, inlet: false, heater: false, outlet: false };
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
//! The test also records the level and the temperature. To see them as curves, use a [`Plot`](crate::Plot). For a table with
//! other columns, write your own [`Representation`](crate::representation::Representation).
