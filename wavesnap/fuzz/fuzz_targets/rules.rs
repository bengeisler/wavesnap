//! What has to be true for every test that someone writes, see `src/invariants.rs`.
#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| wavesnap::invariants::fuzz::check(data));
