//! The `cargo-wavesnap` binary end to end, on snapshot files in a temporary directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use wavesnap::format::Snapshot;
use wavesnap::{Recorder, SequenceDiagram, Timebase, View, assert_agree, assert_snapshot};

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
            .env_remove("WAVESNAP_BASE")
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
    assert!(text.contains("pump.on: differs ticks 3–4"), "{text}");
    let (_, text) = wavesnap(&dir.0, &["review", "--plain"]);
    assert!(text.contains("pump.on: differs ticks 3–4"), "{text}");
    assert!(run(3).0, "nothing accepted yet");
    assert!(!run(5).0);
    wavesnap(&dir.0, &["accept"]);
    let (passed, text) = run(5);
    assert!(passed, "{text}");
    assert!(!run(3).0, "now the old behavior is the wrong one");
}

/// Two recordings that don't agree can be looked at, but not accepted.
#[test]
fn two_recordings() {
    let dir = TempDir::new("pair");
    let record = |level: f64| {
        let mut rec = Recorder::new(Timebase::ticks());
        let signal = rec.real("level", 1);
        rec.tolerance(signal, 0.5);
        rec.set(signal, level);
        rec.tick(5);
        rec.finish()
    };
    let here = dir.0.join(file!());
    fs::create_dir_all(here.parent().unwrap()).unwrap();
    fs::write(&here, "").unwrap();
    if std::env::var_os("TWO_RECORDINGS").is_some() {
        let (one, other) = (record(1.0), record(2.0));
        assert_agree("twins", ("one", &one), ("other", &other), &View::default());
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "two_recordings", "--nocapture"])
        .env("TWO_RECORDINGS", "1")
        .env("CARGO_MANIFEST_DIR", &dir.0)
        .env("WAVESNAP_UPDATE", "always")
        .env_remove("WAVESNAP_BASE")
        .output()
        .unwrap();
    assert!(!output.status.success(), "it doesn't pass with `always`");

    let (code, out) = wavesnap(&dir.0, &["pending"]);
    let (status, shown) = out.lines().next().unwrap().split_once(' ').unwrap();
    assert_eq!((code, status), (0, "differs"), "{out}");
    assert!(shown.ends_with("/snapshots/cli__twins.agree"), "{out}");
    let (code, out) = wavesnap(&dir.0, &["accept"]);
    assert!(code == 2 && out.contains("can't be accepted"), "{out}");
    let (_, out) = wavesnap(&dir.0, &["review", "--plain"]);
    assert!(
        out.contains("one 1.0") || out.contains("level one"),
        "{out}"
    );
    assert!(
        out.contains("level: differs ticks 0–5 (by at most 1.0)"),
        "{out}"
    );
    let (_, out) = wavesnap(&dir.0, &["report"]);
    assert!(out.ends_with("(1 pending)\n"), "{out}");
    let page = fs::read_to_string(dir.0.join("target/wavesnap/report.html")).unwrap();
    assert!(page.contains(r#""names":["one","other"]"#) && page.contains(r#""commands":[]"#));
    let (code, out) = wavesnap(&dir.0, &["reject"]);
    assert_eq!((code, out.starts_with("rejected ")), (0, true), "{out}");
    let snapshots = here.parent().unwrap().join("snapshots");
    assert_eq!(fs::read_dir(snapshots).unwrap().count(), 0);
}

/// What the tests of a project do in the test below, with this binary in the role of `cargo test`.
#[test]
fn tests_of_a_project() {
    let Ok(state) = std::env::var("STATE_OF_PROJECT") else {
        return;
    };
    let is_before = state == "before";
    let pump = |start: u64, tolerance: f64, level: f64| {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("pump.on");
        let l = rec.real("level", 1);
        rec.tolerance(l, tolerance);
        for t in 0..6 {
            rec.tick(t);
            rec.set(on, t >= start);
            rec.set(l, level);
        }
        rec.finish()
    };
    let view = View::default();
    if state == "broken" {
        assert_snapshot("same", &pump(1, 0.5, 2.0), &view);
        panic!("before the others");
    }
    let (start, tolerance, level) = if is_before {
        (2, 0.5, 2.0)
    } else {
        (3, 5.0, 4.0)
    };
    assert_snapshot("same", &pump(1, 0.5, 2.0), &view);
    assert_snapshot("later", &pump(start, 0.5, 2.0), &view);
    assert_snapshot("tolerant", &pump(1, tolerance, level), &view);
    let (one, other) = (pump(1, tolerance, 2.0), pump(1, 0.0, level));
    assert_agree("twins", ("one", &one), ("other", &other), &view);
    if is_before {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.message("plc", "valve", "open");
        assert_snapshot("dropped", &rec.finish(), &View::of(SequenceDiagram::all()));
        assert_snapshot("old_name", &pump(4, 0.0, 1.0), &view);
    } else {
        assert_snapshot("new_name", &pump(4, 0.0, 1.0), &view);
        assert_snapshot("added", &pump(5, 0.0, 1.0), &view);
    }
}

/// A git repository with that test, which has accepted everything on `main` and later on `feature`.
#[cfg(unix)]
struct Project {
    dir: TempDir,
    /// Where `feature` started.
    commit: String,
}

#[cfg(unix)]
impl Project {
    fn new(test: &str) -> Self {
        let dir = TempDir::new(test);
        let root = &dir.0;
        // The test's own path, relative to the workspace, exists here as well.
        fs::create_dir_all(root.join("cargo-wavesnap/tests")).unwrap();
        fs::write(root.join("cargo-wavesnap/tests/cli.rs"), "").unwrap();
        fs::write(root.join(".gitignore"), "/target\n").unwrap();
        let mut project = Self {
            dir,
            commit: String::new(),
        };
        // `sh test --workspace …` instead of `cargo test --workspace …` runs this file.
        project.write_script(
            "CARGO_MANIFEST_DIR=\"$PWD/cargo-wavesnap\" exec \"$TEST_BINARY\" --exact tests_of_a_project\n",
        );
        project.git(&["init", "-q", "-b", "main"]);
        project.accept_all("before");
        let commit = project.git(&["rev-parse", "--short", "HEAD"]);
        commit.trim().clone_into(&mut project.commit);
        project.git(&["checkout", "-qb", "feature"]);
        project
    }

    fn write_script(&self, script: &str) {
        fs::write(self.dir.0.join("test"), script).unwrap();
    }

    /// Exit code, stdout and stderr.
    fn run(&self, command: &mut Command, state: &str) -> (i32, String, String) {
        let output = command
            .current_dir(&self.dir.0)
            .env("CARGO", "/bin/sh")
            .env("TEST_BINARY", std::env::current_exe().unwrap())
            .env("STATE_OF_PROJECT", state)
            .env("NO_COLOR", "1")
            .env("COLUMNS", "60")
            .env_remove("WAVESNAP_BASE")
            .output()
            .unwrap();
        let err = String::from_utf8(output.stderr).unwrap();
        let out = String::from_utf8(output.stdout).unwrap();
        (output.status.code().unwrap(), out, err)
    }

    fn git(&self, args: &[&str]) -> String {
        let user = ["-c", "user.name=x", "-c", "user.email=x@example.com"];
        let (code, out, err) = self.run(Command::new("git").args(user).args(args), "");
        assert_eq!(code, 0, "{err}");
        out
    }

    fn accept_all(&self, state: &str) {
        let mut sh = Command::new("/bin/sh");
        let sh = sh.arg("test").env("WAVESNAP_UPDATE", "always");
        let (code, out, err) = self.run(sh, state);
        assert_eq!(code, 0, "{out}{err}");
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", state]);
    }

    fn wavesnap(&self, args: &[&str], state: &str) -> (i32, String, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-wavesnap"));
        let command = command.arg("wavesnap").args(args);
        self.run(command.arg("--root").arg(&self.dir.0), state)
    }
}

/// Everything accepted on a branch shows up again, and what is checked less comes first.
#[cfg(unix)]
#[test]
fn compared_with_another_branch() {
    let project = Project::new("base");
    let commit = &project.commit;
    let (code, out, err) = project.wavesnap(&["pending", "--base", "main", "--strict"], "before");
    let nothing = format!("compared with main ({commit}): 6 the same\n");
    assert_eq!((code, out), (0, nothing), "{err}");

    project.accept_all("after");
    let (code, out, _) = project.wavesnap(&["pending"], "after");
    assert_eq!((code, out.as_str()), (0, "no pending snapshots\n"));
    let (code, out, err) = project.wavesnap(&["pending", "--base", "main"], "after");
    let expected = format!(
        "unchecked DIR/cli__dropped.wave\n\
         looser    DIR/cli__tolerant.wave\n\
         looser    DIR/cli__twins.agree\n\
         changed   DIR/cli__later.wave\n\
         new       DIR/cli__added.wave\n\
         compared with main ({commit}): 1 unchecked, 2 looser, 1 changed, 1 new, 1 renamed, 1 the same\n\
         renamed: DIR/cli__old_name.wave -> DIR/cli__new_name.wave\n\
         checked less than before:\n\
         \x20 DIR/cli__dropped.wave\n\
         \x20   no test checks this snapshot any more (was cargo-wavesnap/tests/cli.rs:LINE)\n\
         \x20 DIR/cli__tolerant.wave\n\
         \x20   tolerance of level: ±0.5 → ±5.0, which hides a difference of 2.0\n\
         \x20 DIR/cli__twins.agree\n\
         \x20   tolerance of level: ±0.5 → ±5.0, which hides a difference of 2.0\n",
    );
    let (_, line) = out.split_once("cli.rs:").unwrap();
    let (line, _) = line.split_once(')').unwrap();
    let expected = expected
        .replace("DIR", "cargo-wavesnap/tests/snapshots")
        .replace("LINE", line);
    assert_eq!((code, out), (0, expected), "{err}");
    let (code, ..) = project.wavesnap(&["pending", "--base", "main", "--strict"], "after");
    assert_eq!(code, 1);

    let (code, out, _) = project.wavesnap(&["report", "--base", "main", "--strict"], "after");
    assert_eq!(code, 1);
    let end = "target/wavesnap/report.html (5 to look at)\n";
    assert!(out.ends_with(end), "{out}");
    let page = fs::read_to_string(project.dir.0.join("target/wavesnap/report.html")).unwrap();
    let count = |text: &str| page.matches(text).count();
    let of_status = ["D", "A", "M", "R", "≠"].map(|s| count(&format!("\"status\":\"{s}\"")));
    assert_eq!(of_status, [1, 1, 2, 1, 1]);
    assert_eq!(count("shown with the old tolerance; the test passes"), 2);
    // The tolerance is as the test wrote it.
    assert_eq!(count(r#"["+","tolerance signal level 5.0"]"#), 1);
    let to = project.git(&["rev-parse", "--short", "HEAD"]);
    let range = format!(
        "<span class=\"old\">{commit}</span>..<span class=\"new\">{}</span>",
        to.trim()
    );
    assert!(page.contains(&range));
    assert!(!page.contains("cargo wavesnap accept"));

    // Deciding changes nothing.
    let (code, out, _) = project.wavesnap(&["review", "--base", "main"], "after");
    assert_eq!(code, 0);
    assert!(out.ends_with("0 ok, 0 not ok, 5 skipped\n"), "{out}");
    assert_eq!(project.git(&["status", "--short"]), "");
}

#[cfg(unix)]
#[test]
fn comparing_when_tests_fail() {
    let project = Project::new("failing");
    let (_, out, _) = project.wavesnap(&["pending", "--base", "main"], "broken");
    assert!(out.contains("5 unchecked, 1 the same"), "{out}");
    let why = "no test came to this snapshot: it is gone, or failed before";
    assert_eq!(out.matches(why).count(), 5, "{out}");
    project.write_script("exit 101\n");
    let (code, _, err) = project.wavesnap(&["pending", "--base", "main"], "after");
    assert_eq!((code, &*err), (2, "error: the tests didn't run\n"));
    let (code, _, err) = project.wavesnap(&["pending", "--base", "nonsense"], "after");
    assert_eq!(code, 2);
    let start = "error: can't find where this branch started from `nonsense`";
    assert!(err.starts_with(start), "{err}");
}
