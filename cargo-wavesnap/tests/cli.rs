//! The `cargo-wavesnap` binary end to end, on snapshot files in a temporary directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use wavesnap::format::Snapshot;
use wavesnap::{Recorder, Timebase, View, assert_snapshot};

/// A fresh directory per test, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("cargo-wavesnap-cli-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("tests/snapshots")).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn snapshot(start: u64) -> String {
    let mut rec = Recorder::new(Timebase::ticks());
    let on = rec.bool("pump.on");
    for t in 0..6 {
        rec.tick(t);
        rec.set(on, t >= start);
    }
    Snapshot::new(rec.finish()).to_string()
}

fn wavesnap(root: &Path, args: &[&str]) -> (i32, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(env!("CARGO_BIN_EXE_cargo-wavesnap"))
        .arg("wavesnap")
        .args(args)
        .arg("--root")
        .arg(root)
        .env("NO_COLOR", "1")
        .env("COLUMNS", "60")
        .output()
        .unwrap();
    let text = String::from_utf8(stdout).unwrap() + &String::from_utf8(stderr).unwrap();
    (status.code().unwrap(), text)
}

#[test]
fn pending_accept_reject() {
    let dir = TempDir::new("flow");
    let s = dir.0.join("tests/snapshots");
    fs::write(s.join("pump__a.wave"), snapshot(2)).unwrap();
    fs::write(s.join("pump__a.wave.new"), snapshot(3)).unwrap();
    fs::write(s.join("pump__b.wave.new"), snapshot(1)).unwrap();

    let (code, out) = wavesnap(&dir.0, &["pending"]);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "changed tests/snapshots/pump__a.wave\n\
         new     tests/snapshots/pump__b.wave\n\
         \n2 pending; review with `cargo wavesnap review`\n"
    );

    let (code, out) = wavesnap(&dir.0, &["accept", "pump__a"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "accepted tests/snapshots/pump__a.wave\n")
    );
    assert_eq!(
        fs::read_to_string(s.join("pump__a.wave")).unwrap(),
        snapshot(3)
    );

    let (code, out) = wavesnap(&dir.0, &["reject"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "rejected tests/snapshots/pump__b.wave\n")
    );
    let (_, out) = wavesnap(&dir.0, &["pending"]);
    assert_eq!(out, "no pending snapshots\n");
}

#[test]
fn show_and_diff() {
    let dir = TempDir::new("show");
    let (old, new) = (dir.0.join("old.wave"), dir.0.join("new.wave"));
    fs::write(&old, snapshot(2)).unwrap();
    fs::write(&new, snapshot(3)).unwrap();
    let p = |p: &Path| p.to_str().unwrap().to_owned();

    let (code, out) = wavesnap(&dir.0, &["show", &p(&old)]);
    assert_eq!(code, 0);
    assert!(out.starts_with("pump.on 1 ┤"), "{out}");

    let (code, out) = wavesnap(&dir.0, &["diff", &p(&old), &p(&new)]);
    assert_eq!(code, 1, "differences → exit code 1");
    assert!(out.contains("pump.on accepted"), "{out}");
    let (code, out) = wavesnap(&dir.0, &["diff", &p(&old), &p(&old)]);
    assert_eq!((code, out.as_str()), (0, "no differences\n"));
}

#[test]
fn errors_exit_with_2() {
    let dir = TempDir::new("errors");
    let broken = dir.0.join("broken.wave");
    fs::write(&broken, "garbage\n").unwrap();
    let (code, out) = wavesnap(&dir.0, &["show", broken.to_str().unwrap()]);
    assert_eq!(code, 2);
    assert!(out.starts_with("error: expected `---`"), "{out}");
    assert!(out.contains("broken.wave:1:1"), "{out}");
    let (code, out) = wavesnap(&dir.0, &["show", "missing.wave"]);
    assert_eq!(code, 2);
    assert!(out.starts_with("error: can't read `missing.wave`"), "{out}");
}

#[test]
fn report_writes_a_page() {
    let dir = TempDir::new("report");
    let s = dir.0.join("tests/snapshots");
    fs::write(s.join("pump__a.wave.new"), snapshot(1)).unwrap();
    let (code, out) = wavesnap(&dir.0, &["report"]);
    assert_eq!(code, 0, "{out}");
    let page = dir.0.join("target/wavesnap/report.html");
    assert_eq!(out, format!("wrote {} (1 pending)\n", page.display()));
    let html = fs::read_to_string(page).unwrap();
    assert!(html.contains("tests/snapshots/pump__a.wave"));
}

/// The test of a user, run by [`from_failing_to_accepted`] in a process of its own.
#[test]
#[ignore = "not a test, but part of one"]
fn a_users_test() {
    let start: u64 = std::env::var("PUMP_START").unwrap().parse().unwrap();
    let mut rec = Recorder::new(Timebase::ticks());
    let on = rec.bool("pump.on");
    for t in 0..10 {
        rec.tick(t);
        rec.set(on, t >= start);
    }
    assert_snapshot("cycle", &rec.finish(), &View::default());
}

/// The whole cycle: a test fails and says what changed, the snapshot is accepted, the test passes.
#[test]
fn from_failing_to_accepted() {
    let dir = TempDir::new("cycle");
    // The library looks for the test file, and puts `snapshots` next to it.
    let here = dir.0.join(file!());
    fs::create_dir_all(here.parent().unwrap()).unwrap();
    fs::write(&here, "").unwrap();
    let run = |start: u64| -> (bool, String) {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_users_test", "--ignored", "--nocapture"])
            .env("CARGO_MANIFEST_DIR", &dir.0)
            .env("PUMP_START", start.to_string())
            .env("COLUMNS", "80")
            .env_remove("CI")
            .env_remove("WAVESNAP_UPDATE")
            .output()
            .unwrap();
        let text = [out.stdout, out.stderr].map(|t| String::from_utf8(t).unwrap());
        (out.status.success(), text.concat())
    };

    let (passed, text) = run(3);
    assert!(
        !passed && text.contains("no accepted snapshot `cycle`"),
        "{text}"
    );
    let (code, text) = wavesnap(&dir.0, &["accept"]);
    assert!(code == 0 && text.contains("cli__cycle.wave"), "{text}");
    let (passed, text) = run(3);
    assert!(passed, "{text}");

    let (passed, text) = run(5);
    assert!(!passed, "{text}");
    assert!(
        text.contains("2 ticks later: pump.on from tick 3"),
        "{text}"
    );
    let (_, text) = wavesnap(&dir.0, &["review", "--plain"]);
    assert!(
        text.contains("2 ticks later: pump.on from tick 3"),
        "{text}"
    );
    assert!(run(3).0, "nothing accepted yet");
    assert!(!run(5).0);
    wavesnap(&dir.0, &["accept"]);
    let (passed, text) = run(5);
    assert!(passed, "{text}");
    assert!(!run(3).0, "now the old behavior is the wrong one");
}
