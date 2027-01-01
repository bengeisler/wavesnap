//! # Starting an EtherCAT device
//!
//! Before an EtherCAT device exchanges data, the master takes it through the states Init, PreOp, SafeOp and Op. It writes the
//! state it wants to the register AL Control (`0x0120`), and reads from AL Status (`0x0130`) whether the device is there.
//!
//! Here, the device refuses to go to SafeOp, because its inputs are configured wrongly. It sets bit 4 in AL Status, and AL Status
//! Code (`0x0134`) says why. The master corrects the configuration, acknowledges the error and tries again. The explanations
//! below the arrows come from [`SequenceDiagram::explain`](crate::SequenceDiagram::explain):
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__ethercat.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Radix, Recorder, SequenceDiagram, Timebase, View, assert_snapshot, sample};
//!
//! const INIT: u16 = 1;
//! const PRE_OP: u16 = 2;
//! const SAFE_OP: u16 = 4;
//! const OP: u16 = 8;
//! const ERROR: u16 = 0x10;
//!
//! struct Device {
//!     /// AL Status and AL Status Code.
//!     status: u16,
//!     code: u16,
//!     /// Size of the inputs in bytes, as configured by the master. The device has 6.
//!     inputs: u16,
//! }
//!
//! impl Device {
//!     /// The master has written AL Control.
//!     fn control(&mut self, value: u16) {
//!         if value & ERROR != 0 {
//!             self.status &= !ERROR;
//!             self.code = 0;
//!         }
//!         if self.status & ERROR != 0 {
//!             return;
//!         }
//!         let refused = match (self.status, value & 0x0F) {
//!             (PRE_OP, SAFE_OP) if self.inputs != 6 => Some(0x001E),
//!             (INIT, PRE_OP) | (PRE_OP, SAFE_OP) | (SAFE_OP, OP) => None,
//!             // Back, or as it is.
//!             (from, to) if to <= from => None,
//!             // Invalid requested state change.
//!             _ => Some(0x0011),
//!         };
//!         match refused {
//!             None => self.status = value & 0x0F,
//!             Some(code) => {
//!                 self.status |= ERROR;
//!                 self.code = code;
//!             }
//!         }
//!     }
//! }
//!
//! /// What a state is called.
//! fn name(value: u16) -> &'static str {
//!     match value & 0x0F {
//!         INIT => "Init",
//!         PRE_OP => "PreOp",
//!         SAFE_OP => "SafeOp",
//!         OP => "Op",
//!         _ => "?",
//!     }
//! }
//!
//! let mut drive = Device { status: INIT, code: 0, inputs: 4 };
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
//! let mut control = |rec: &mut Recorder, t: u64, drive: &mut Device, value: u16| {
//!     rec.tick(t);
//!     rec.message_with("master", "drive", "al_control", &value, |s, value| {
//!         s.label("state", name(*value));
//!         s.field("value", *value);
//!     });
//!     drive.control(value);
//!     rec.tick(t + 2);
//!     rec.message_with("drive", "master", "al_status", drive, |s, d| {
//!         s.label("state", name(d.status));
//!         s.field("value", d.status);
//!         if d.code != 0 {
//!             s.field("code", d.code);
//!         }
//!     });
//! };
//! control(&mut rec, 0, &mut drive, PRE_OP);
//! control(&mut rec, 20, &mut drive, SAFE_OP);
//! rec.tick(25);
//! rec.message_with("master", "drive", "configure_inputs", &6_u16, |s, size| {
//!     s.field("size", *size).unit("byte");
//! });
//! drive.inputs = 6;
//! control(&mut rec, 26, &mut drive, PRE_OP | ERROR);
//! control(&mut rec, 40, &mut drive, SAFE_OP);
//! control(&mut rec, 60, &mut drive, OP);
//!
//! let sequence = SequenceDiagram::of(["master", "drive"])
//!     .explain("al_status.code", 0x1E, "Invalid input configuration: the size is wrong")
//!     .explain("configure_inputs.size", 6, "The master corrects it")
//!     .explain("al_control.value", PRE_OP | ERROR, "Bit 4 acknowledges the error");
//! let view = View::of(sequence)
//!     .title("From Init to Op, with a wrong configuration at first")
//!     .radix("value", Radix::Hex)
//!     .radix("code", Radix::Hex);
//! assert_snapshot("ethercat", &rec.finish(), &view);
//! ```
