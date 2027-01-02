use std::{env, fs};

use wavesnap::{Recording, View, diff, render};

/// Draws what the review shows after a change that breaks a test.
pub fn change(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let diff = diff(accepted, new);
    assert!(!diff.is_empty());
    let picture = render::document_diff(accepted, new, &diff, view);
    let path = format!("{}/changes/{name}.svg", env!("CARGO_MANIFEST_DIR"));
    if fs::read_to_string(&path).is_ok_and(|text| text == picture.text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::write(&path, picture.text).unwrap();
}
