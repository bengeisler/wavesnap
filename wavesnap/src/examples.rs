//! Textbook examples: the timers and the edge detection of IEC 61131-3, sequences and handshakes, control
//! engineering, motion, embedded systems and a fieldbus.
//!
//! Each page has the code, its test, and the picture that belongs to the accepted snapshot. The tests
//! are doctests, so the pictures can't be out of date.
//!
//! | | |
//! |---|---|
//! | [TON](ton) | on-delay timer |
//! | [TOF](tof) | off-delay timer |
//! | [TP](tp) | pulse timer |
//! | [`R_TRIG`](r_trig) | rising edge |
//! | [`F_TRIG`](f_trig) | falling edge |
//! | [Step sequence](step_sequence) | fill, heat, drain; as a table |
//! | [Handshake](handshake) | commands to a valve and its answers; as a sequence diagram |
//! | [PID](pid) | a controller at its limit, with and without anti-windup |
//! | [Motion profile](motion_profile) | acceleration, speed and position of an axis |
//! | [SPI](spi) | reading the ID of a flash memory |
//! | [Debounce](debounce) | a button that bounces |
//! | [EtherCAT](ethercat) | starting a device that is configured wrongly at first; as a sequence diagram |
//! | [Watchdog](watchdog) | a drive stops if cyclic telegrams are missing; as an overview of 480 messages |
//!
//! # Pictures in your own documentation
//!
//! Use [`assert_snapshot`](crate::assert_snapshot) in a doctest, and include the picture above it:
//!
//! ```text
//! #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__ton.svg"))]
//! ```
//!
//! With this condition, the test also runs when there is no picture yet, and normal builds don't need
//! it. The picture is part of the page, so it works on docs.rs and follows the light or dark theme.
//! It is an image (`.svg`) or a table (`.md`), depending on the view.

pub mod debounce;
pub mod ethercat;
pub mod f_trig;
pub mod handshake;
pub mod motion_profile;
pub mod pid;
pub mod r_trig;
pub mod spi;
pub mod step_sequence;
pub mod tof;
pub mod ton;
pub mod tp;
pub mod watchdog;
