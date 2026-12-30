//! Corpus tests for the `.wave` parser and writer: one test per file.
//!
//! - `format/valid/*.wave`: parse, then write; the result must be byte-identical.
//! - `format/compat/v*/*.wave`: same, one directory per format version. These files are frozen
//!   once released: every future wavesnap must keep reading them.
//! - `format/invalid/*.wave`: parsing must fail. The rendered error is an insta snapshot next to
//!   the file (`<name>.snap`); review changes with `cargo insta review`. File names start with
//!   the error kind they exercise (checked by a unit test in `format/parse.rs`).
#![allow(
    clippy::needless_pass_by_value,
    reason = "datatest-stable passes the file content by value"
)]

use datatest_stable::Utf8Path;
use wavesnap::format::Snapshot;

fn round_trip(path: &Utf8Path, text: String) -> datatest_stable::Result<()> {
    let snapshot: Snapshot = text
        .parse()
        .map_err(|e: wavesnap::format::ParseError| format!("\n{}", e.with_path(path.as_str())))?;
    assert_eq!(snapshot.to_string(), text, "write(parse(file)) differs");
    Ok(())
}

fn invalid(path: &Utf8Path, text: String) -> datatest_stable::Result<()> {
    let name = path.file_stem().expect("file name");
    let file = path.file_name().expect("file name");
    let err = match text.parse::<Snapshot>() {
        Ok(_) => return Err(format!("{path} parsed, but should fail").into()),
        Err(e) => e.with_path(file),
    };
    insta::with_settings!({
        snapshot_path => "format/invalid",
        prepend_module_to_snapshot => false,
        omit_expression => true,
        input_file => path.as_std_path(),
    }, {
        insta::assert_snapshot!(name, err.to_string());
    });
    Ok(())
}

datatest_stable::harness! {
    { test = round_trip, root = "tests/format/valid", pattern = r"\.wave$" },
    { test = round_trip, root = "tests/format/compat", pattern = r"\.wave$" },
    { test = invalid, root = "tests/format/invalid", pattern = r"\.wave$" },
}
