//! Textbook examples of automation: the timers and the edge detection of IEC 61131-3.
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
//!
//! # Pictures in your own documentation
//!
//! Use [`assert_snapshot`](crate::assert_snapshot) in a doctest, and include the image above it:
//!
//! ```text
//! #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__ton.svg"))]
//! ```
//!
//! With this condition, the test also runs when there is no image yet, and normal builds don't need
//! it. The image is part of the page, so it works on docs.rs and follows the light or dark theme.

pub mod f_trig;
pub mod r_trig;
pub mod tof;
pub mod ton;
pub mod tp;
