//! # A handshake
//!
//! A controller opens a valve and closes it again. The valve answers twice: at once, to say that it has understood the command
//! (`ack`), and later, when it has arrived. The rulers measure how long the valve takes to move:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__handshake.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Recorder, SequenceDiagram, Timebase, View, assert_snapshot, sample};
//!
//! /// What the controller sends.
//! struct Open {
//!     position: u8,
//!     ramp: Duration,
//! }
//!
//! /// A valve that moves to its target in the time it is given.
//! #[derive(Default)]
//! struct Valve {
//!     target: u8,
//!     /// When it arrives there.
//!     arrives: Option<u64>,
//! }
//!
//! let ms = Duration::from_millis;
//! let mut valve = Valve::default();
//! let mut rec = Recorder::new(Timebase::cycles(ms(10)));
//! for t in 0..=260 {
//!     rec.tick(t);
//!     // The commands, each of which the valve acknowledges in the next cycle.
//!     match t {
//!         30 => {
//!             let open = Open { position: 80, ramp: ms(500) };
//!             rec.message_with("plc", "valve", "open", &open, |s, o| {
//!                 sample!(s, o => { position: unit("%"), ramp: unit("ms") });
//!             });
//!             valve = Valve { target: open.position, arrives: Some(t + 60) };
//!         }
//!         200 => {
//!             rec.message("plc", "valve", "close");
//!             valve = Valve { target: 0, arrives: Some(t + 50) };
//!         }
//!         31 | 201 => rec.message("valve", "plc", "ack"),
//!         _ => {}
//!     }
//!     if valve.arrives == Some(t) {
//!         rec.message_with("valve", "plc", "arrived", &valve, |s, v| {
//!             s.field("position", v.target).unit("%");
//!         });
//!     }
//! }
//!
//! let sequence = SequenceDiagram::of(["plc", "valve"])
//!     .ruler("opens", "open", "arrived")
//!     .ruler("closes", "close", "arrived");
//! let view = View::of(sequence).title("Open and close the valve");
//! assert_snapshot("handshake", &rec.finish(), &view);
//! ```
//!
//! If your names are long, [`View::abbreviate`](crate::View::abbreviate) makes the diagram narrower.
