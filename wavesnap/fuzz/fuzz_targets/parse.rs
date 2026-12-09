//! The parser never panics, and whatever it accepts round-trips: writing the parsed snapshot
//! and parsing that again gives the same snapshot.
#![no_main]

use libfuzzer_sys::fuzz_target;
use wavesnap::format::Snapshot;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(snapshot) = text.parse::<Snapshot>() {
        let written = snapshot.to_string();
        assert_eq!(written.parse::<Snapshot>().as_ref(), Ok(&snapshot));
    }
});
