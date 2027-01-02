//! What has to be true for every test that someone writes with wavesnap.
//!
//! Other random tests start with a [`Recording`](crate::Recording). These start one step earlier, with what a test does: a small
//! [program](program::Program) runs twice, with one difference. What may differ then is known without looking at how wavesnap works. So
//! these tests also notice mistakes that happen while recording, and they go all the way to the pictures.
//!
//! - [`rules`] says what has to be true, for [all types](types) that can be recorded.
//! - [`exact`] checks the calculated values.
//! - `pictures` says what one has to see.
//! - [`measured`] says when two measurements have to be the same.
//! - `random` tries them with random programs, in `cargo test`.
//! - [`fuzz`] does the same with the bytes of a fuzzer, see `fuzz/` next to `src/`.
//!
//! If someone finds a bug, think about what should always have been true, and add that here.

mod exact;
pub mod fuzz;
mod measured;
#[cfg(test)]
mod pictures;
mod program;
#[cfg(test)]
mod random;
mod rules;
mod types;

#[cfg(test)]
pub use types::{ByHand, Sampled};
