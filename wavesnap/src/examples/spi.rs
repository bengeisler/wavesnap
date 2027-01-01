//! # An SPI transfer
//!
//! A controller asks a flash memory which chip it is. It sends the command `9F`, and the memory (a W25Q128) answers with
//! `EF 40 18`. Both sides change their line when the clock `sck` falls, and read the other one when it rises. This is
//! called mode 0.
//!
//! `received` is a text that shows which byte the controller has read last. So you can check the bits and the bytes in the same
//! picture:
//!
#![cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__spi.svg"))]
//!
//! ```
//! use std::time::Duration;
//! use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot, sample};
//!
//! struct Bus {
//!     cs: bool,
//!     sck: bool,
//!     mosi: bool,
//!     miso: bool,
//! }
//!
//! /// Answers the command 9F.
//! #[derive(Default)]
//! struct Flash {
//!     bits: u32,
//!     shift: u32,
//!     last_sck: bool,
//! }
//!
//! impl Flash {
//!     const ID: [u8; 3] = [0xEF, 0x40, 0x18];
//!
//!     fn call(&mut self, bus: &mut Bus) {
//!         if bus.cs {
//!             *self = Flash::default();
//!         } else if bus.sck && !self.last_sck {
//!             self.shift = self.shift << 1 | u32::from(bus.mosi);
//!             self.bits += 1;
//!         } else if !bus.sck && self.last_sck {
//!             if self.bits == 8 && self.shift == 0x9F {
//!                 let [a, b, c] = Self::ID;
//!                 self.shift = u32::from_be_bytes([a, b, c, 0]);
//!             }
//!             bus.miso = self.bits >= 8 && self.shift & 1 << 31 != 0;
//!         }
//!         self.last_sck = bus.sck;
//!     }
//! }
//!
//! let mut bus = Bus { cs: true, sck: false, mosi: false, miso: false };
//! let mut flash = Flash::default();
//! let mut rec = Recorder::new(Timebase::cycles(Duration::from_nanos(50)));
//! // The last complete byte.
//! let (mut shift, mut received) = (0_u8, "–".to_owned());
//! for t in 0..70_u32 {
//!     rec.tick(t.into());
//!     // Two cycles per bit: change at the falling edge, sample at the rising one.
//!     let bit = t.checked_sub(2).map(|t| t / 2).filter(|bit| *bit < 32);
//!     bus.cs = !(1..67).contains(&t);
//!     bus.sck = bit.is_some() && t % 2 == 1;
//!     bus.mosi = bit.is_some_and(|bit| bit < 8 && 0x9F_u8 << bit & 0x80 != 0);
//!     flash.call(&mut bus);
//!     if let Some(bit) = bit.filter(|_| bus.sck) {
//!         shift = shift << 1 | u8::from(bus.miso);
//!         if bit % 8 == 7 {
//!             received = format!("{shift:02X}");
//!         }
//!     }
//!     rec.sample_with("", &bus, |s, b| {
//!         sample!(s, b => { cs, sck, mosi, miso });
//!         s.label("received", &received);
//!     });
//! }
//!
//! let plot = Plot::all().ruler("transfer", Edge::fall("cs"), Edge::rise("cs"));
//! let view = View::of(plot).title("Read the JEDEC ID: 9F → EF 40 18");
//! assert_snapshot("spi", &rec.finish(), &view);
//! ```
