//! Small examples from textbooks: the timers and edges of IEC 61131-3, sequences, control engineering, motion, embedded
//! systems and a fieldbus.
//!
//! Each page shows a picture and the complete test that has made it. The tests run with all others, so the pictures always
//! show what the code does.
//!
//! | Example | What it does | What you can see of wavesnap |
//! |---|---|---|
//! | [TON](ton) | turns something on with a delay | measuring a time |
//! | [TOF](tof) | turns something off with a delay | measuring a time |
//! | [TP](tp) | makes a pulse of a fixed length | a ruler that occurs twice |
//! | [`R_TRIG`](r_trig) | finds the moment in which a signal turns on | the simplest test |
//! | [`F_TRIG`](f_trig) | finds the moment in which a signal turns off | a legend |
//! | [Debounce](debounce) | ignores the bouncing of a button | two rulers between two signals |
//! | [Step sequence](step_sequence) | fills, heats and drains a tank | a table |
//! | [Handshake](handshake) | opens and closes a valve | a sequence diagram with rulers |
//! | [PID](pid) | heats something, without and with anti-windup | groups, and a setpoint in the plot |
//! | [Motion profile](motion_profile) | moves an axis | sloped lines |
//! | [SPI](spi) | reads the ID of a flash memory | bits and bytes in one picture |
//! | [EtherCAT](ethercat) | starts a device that is configured wrongly at first | explanations, hexadecimal numbers |
//! | [Watchdog](watchdog) | stops a drive when telegrams are missing | an overview of 480 messages |
//!
//! A larger example is the
//! [servo axis](https://github.com/bengeisler/wavesnap/tree/main/examples/servo). It also shows what you see when something goes
//! wrong.
//!
//! # Pictures in your own documentation
//!
//! You can do the same in your crate. Use [`assert_snapshot`](crate::assert_snapshot) in a doctest, and include its picture
//! above the code:
//!
//! ```text
//! #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__ton.svg"))]
//! ```
//!
//! With this condition, the picture is only needed when you build the documentation. So the test can run for the first time,
//! when there is no picture yet.
//!
//! The picture becomes a part of the page. It works on docs.rs, and it is light or dark like the page. For a table, include the
//! `.md` file instead.
//!
//! Pictures of normal tests work in the same way: include the file from `tests/snapshots`. If you publish the crate, make sure
//! that this folder is part of the package.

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
