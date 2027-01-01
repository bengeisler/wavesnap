#![allow(dead_code)]

use std::{env, fs};

use wavesnap::{Recording, View, diff, render};

/// Writes a diff SVG into `changes/{name}.svg` (or checks it hasn't drifted on CI).
pub fn change(name: &str, accepted: &Recording, new: &Recording, view: &View) {
    let d = diff(accepted, new);
    assert!(!d.is_empty(), "expected a difference for `{name}`");
    let picture = render::document_diff(accepted, new, &d, view);
    write_change(name, picture.extension, &picture.text);
}

/// Writes an `assert_agree` pair SVG into `changes/{name}.svg`.
pub fn change_pair(
    name: &str,
    expected: (&str, &Recording),
    actual: (&str, &Recording),
    view: &View,
) {
    let picture = render::document_pair(expected, actual, view);
    write_change(name, picture.extension, &picture.text);
}

fn write_change(name: &str, ext: &str, text: &str) {
    let path = format!("{}/changes/{name}.{ext}", env!("CARGO_MANIFEST_DIR"));
    if fs::read_to_string(&path).is_ok_and(|existing| existing == text) {
        return;
    }
    assert!(env::var_os("CI").is_none(), "{path} is out of date");
    fs::create_dir_all(format!("{}/changes", env!("CARGO_MANIFEST_DIR"))).unwrap();
    fs::write(&path, text).unwrap();
}
