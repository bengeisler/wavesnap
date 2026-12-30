//! The test runtime: [`assert_waveform`] and [`check`]. Files and update modes are documented
//! on [`assert_waveform`].

use std::fmt::Write as _;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use crate::diff::{Diff, diff};
use crate::format::Snapshot;
use crate::render::{self, TermOptions, terminal, terminal_diff};
use crate::waveform::Waveform;

/// Compares `waveform` with the accepted snapshot `name` and panics with a drawing of the
/// differences if they differ.
///
/// # Where snapshots live
///
/// Next to the test file, in `snapshots/`. A test in `tests/pump.rs` asserting `"startup"`
/// uses:
///
/// | File | |
/// |---|---|
/// | `tests/snapshots/pump__startup.wave` | the accepted snapshot (commit it) |
/// | `tests/snapshots/pump__startup.svg` | its image, see [`render::svg()`] (commit it) |
/// | `tests/snapshots/pump__startup.wave.new`, `.svg.new` | a new snapshot waiting for review |
/// | `tests/snapshots/pump__startup.diff.svg` | an image of the differences, while pending |
///
/// Images let pull requests show the waveform; `cargo wavesnap accept` moves them along with
/// the snapshot.
///
/// In a doctest, they are in `src/snapshots/` and named `doc__startup.wave`, so a name can be used
/// once per crate. (Before the 2024 edition, and with `standalone_crate`, they are named after the
/// source file, as above.)
///
/// # What happens on a mismatch (`WAVESNAP_UPDATE`)
///
/// | `WAVESNAP_UPDATE` | no snapshot or mismatch | test |
/// |---|---|---|
/// | `new` (default) | writes `.wave.new` | fails |
/// | `always` | writes `.wave` | passes |
/// | `no` (default if `CI` is set) | writes nothing | fails |
///
/// When a snapshot matches, pending files left over from an earlier failure are removed and
/// the accepted files stay untouched, even if the test moved to another line. A missing image
/// is written then (unless `WAVESNAP_UPDATE=no`), so existing snapshots get one. The comparison
/// rules are those of [`diff()`].
///
/// # Example
///
/// ```no_run
/// use wavesnap::{Recorder, Timebase, assert_waveform};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// for t in 0..8 {
///     rec.tick(t);
///     rec.set(on, t >= 5);
/// }
/// assert_waveform("startup", &rec.finish());
/// ```
///
/// If the accepted snapshot has the pump starting at tick 3, the test fails with:
///
/// ```text
/// waveform snapshot `startup` differs (tests/pump.rs:12)
///   accepted: tests/snapshots/pump__startup.wave
///   new:      tests/snapshots/pump__startup.wave.new
///
/// pump.on accepted 1 ┤            ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒
///                  0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃
///         new      1 ┤                    ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒
///                  0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃
///                                 ━━━━━━━━
///                    └┬───┬───┬───┬───┬───┬───┬───┬───
/// tick                0   1   2   3   4   5   6   7
///
/// review with `cargo wavesnap review`, or accept all by rerunning with WAVESNAP_UPDATE=always
/// ```
///
/// # Panics
/// If the snapshot differs or doesn't exist yet (unless `WAVESNAP_UPDATE=always`), and on the
/// errors listed under [`check`].
#[track_caller]
pub fn assert_waveform(name: &str, waveform: &Waveform) {
    let outcome = check(name, waveform);
    assert!(
        outcome.passed(),
        "{}",
        outcome.report(&TermOptions::from_env())
    );
}

/// Like [`assert_waveform`] (same files and update modes), but returns the [`Outcome`] instead
/// of panicking on a mismatch.
///
/// ```no_run
/// use wavesnap::{Outcome, Recorder, Timebase, check};
///
/// let waveform = Recorder::new(Timebase::ticks()).finish();
/// match check("empty", &waveform) {
///     Outcome::Mismatch { diff, .. } => eprintln!("{} signals differ", diff.signals.len()),
///     other => assert!(other.passed()),
/// }
/// ```
///
/// # Panics
/// - `name` is empty or contains characters other than `A-Z a-z 0-9 _ -`.
/// - The test file can't be found (the runtime looks for it relative to `CARGO_MANIFEST_DIR`
///   and its parent directories).
/// - `WAVESNAP_UPDATE` has a value other than `new`, `always` or `no`.
/// - The accepted snapshot can't be read or parsed, or a snapshot can't be written.
#[track_caller]
#[must_use]
pub fn check(name: &str, waveform: &Waveform) -> Outcome {
    let caller = Location::caller();
    let files = SnapshotFiles::for_caller(caller.file(), name);
    let source = format!("{}:{}", caller.file(), caller.line());
    let mode = UpdateMode::from_vars(
        env::var("WAVESNAP_UPDATE").ok().as_deref(),
        env::var("CI").ok().as_deref(),
    );
    check_files(&files, name, &source, waveform, mode)
}

/// What [`check`] found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[allow(
    clippy::large_enum_variant,
    reason = "one per assertion; boxing the waveforms would only complicate matching"
)]
pub enum Outcome {
    /// The snapshot matches.
    Match,
    /// `WAVESNAP_UPDATE=always`: the snapshot was missing or differed and has been written.
    #[non_exhaustive]
    Accepted {
        /// The written snapshot.
        path: PathBuf,
    },
    /// There is no accepted snapshot yet.
    #[non_exhaustive]
    New {
        /// The snapshot's name.
        name: String,
        /// Where the assertion is: `file:line`.
        source: String,
        /// The waveform to review.
        new: Waveform,
        /// Where it was written for review; `None` with `WAVESNAP_UPDATE=no`.
        pending: Option<PathBuf>,
    },
    /// The snapshot differs.
    #[non_exhaustive]
    Mismatch {
        /// The snapshot's name.
        name: String,
        /// Where the assertion is: `file:line`.
        source: String,
        /// The accepted snapshot file.
        accepted: PathBuf,
        /// The accepted waveform.
        old: Waveform,
        /// The new waveform.
        new: Waveform,
        /// `diff(old, new)`.
        diff: Diff,
        /// Where `new` was written for review; `None` with `WAVESNAP_UPDATE=no`.
        pending: Option<PathBuf>,
        /// An SVG image of the differences; `None` with `WAVESNAP_UPDATE=no`.
        diff_image: Option<PathBuf>,
    },
}

impl Outcome {
    /// Whether the test passes: [`Outcome::Match`] or [`Outcome::Accepted`].
    ///
    /// ```
    /// assert!(wavesnap::Outcome::Match.passed());
    /// ```
    #[must_use]
    pub fn passed(&self) -> bool {
        matches!(self, Outcome::Match | Outcome::Accepted { .. })
    }

    /// The failure message of [`assert_waveform`]; empty if the test passed.
    ///
    /// ```
    /// use wavesnap::render::TermOptions;
    ///
    /// assert_eq!(wavesnap::Outcome::Match.report(&TermOptions::default()), "");
    /// ```
    #[must_use]
    pub fn report(&self, opts: &TermOptions) -> String {
        let mut out = String::new();
        let pending_line = |out: &mut String, label: &str, pending: &Option<PathBuf>| {
            let where_ = pending.as_ref().map_or_else(
                || "not written (WAVESNAP_UPDATE=no or CI)".to_owned(),
                |p| p.display().to_string(),
            );
            writeln!(out, "  {label}{where_}").expect("writing to a String");
        };
        match self {
            Outcome::Match | Outcome::Accepted { .. } => return out,
            Outcome::New {
                name,
                source,
                new,
                pending,
            } => {
                writeln!(out, "no accepted waveform snapshot `{name}` ({source})")
                    .expect("writing to a String");
                pending_line(&mut out, "new: ", pending);
                out.push('\n');
                out.push_str(&terminal(new, opts));
            }
            Outcome::Mismatch {
                name,
                source,
                accepted,
                old,
                new,
                diff,
                pending,
                diff_image,
            } => {
                writeln!(out, "waveform snapshot `{name}` differs ({source})")
                    .expect("writing to a String");
                writeln!(out, "  accepted: {}", accepted.display()).expect("writing to a String");
                pending_line(&mut out, "new:      ", pending);
                if let Some(image) = diff_image {
                    writeln!(out, "  image:    {}", image.display()).expect("writing to a String");
                }
                out.push('\n');
                out.push_str(&terminal_diff(old, new, diff, opts));
            }
        }
        let written = matches!(
            self,
            Outcome::New {
                pending: Some(_),
                ..
            } | Outcome::Mismatch {
                pending: Some(_),
                ..
            }
        );
        out.push_str(if written {
            "\nreview with `cargo wavesnap review`, or accept all by rerunning with WAVESNAP_UPDATE=always\n"
        } else {
            "\nto accept: rerun with WAVESNAP_UPDATE=always\n"
        });
        out
    }
}

/// `WAVESNAP_UPDATE`, see [`assert_waveform`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateMode {
    No,
    New,
    Always,
}

impl UpdateMode {
    /// From the values of `WAVESNAP_UPDATE` and `CI`. An empty variable counts as unset, and
    /// `CI=false` or `CI=0` as not on CI.
    fn from_vars(update: Option<&str>, ci: Option<&str>) -> Self {
        match update.filter(|v| !v.is_empty()) {
            Some("new") => UpdateMode::New,
            Some("always") => UpdateMode::Always,
            Some("no") => UpdateMode::No,
            Some(other) => {
                panic!("wavesnap: WAVESNAP_UPDATE={other:?}, expected `new`, `always` or `no`")
            }
            None if ci.is_some_and(|v| !matches!(v, "" | "0" | "false")) => UpdateMode::No,
            None => UpdateMode::New,
        }
    }
}

/// The files of one snapshot: absolute for I/O, as the caller spelled them for messages.
struct SnapshotFiles {
    accepted: PathBuf,
    pending: PathBuf,
    accepted_shown: PathBuf,
    pending_shown: PathBuf,
}

impl SnapshotFiles {
    /// The files for snapshot `name` asserted in `test_file` (as given by
    /// [`Location::file`]).
    fn for_caller(test_file: &str, name: &str) -> Self {
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        assert!(
            valid,
            "wavesnap: invalid snapshot name {name:?}: use A-Z a-z 0-9 _ -"
        );
        let doctest = doctest_file(Path::new(test_file));
        let shown = doctest.unwrap_or(Path::new(test_file));
        let found = if doctest.is_some() {
            // The file doesn't exist, but its directory does.
            let root = env::var_os("CARGO_MANIFEST_DIR")
                .expect("cargo sets CARGO_MANIFEST_DIR when it runs doctests");
            PathBuf::from(root).join(shown)
        } else {
            find_test_file(shown)
        };
        let stem = shown
            .file_stem()
            .map_or_else(|| "test".into(), |s| s.to_string_lossy());
        let file_name = format!("{stem}__{name}.wave");
        let in_dir = |file: &Path| {
            file.parent()
                .unwrap_or(Path::new(""))
                .join("snapshots")
                .join(&file_name)
        };
        let accepted = in_dir(&found);
        let accepted_shown = in_dir(shown);
        Self {
            pending: pending_of(&accepted),
            pending_shown: pending_of(&accepted_shown),
            accepted,
            accepted_shown,
        }
    }
}

impl SnapshotFiles {
    /// The image next to the accepted snapshot: `<name>.svg`.
    fn image(&self) -> PathBuf {
        self.accepted.with_extension("svg")
    }

    /// The image of the pending snapshot: `<name>.svg.new`.
    fn pending_image(&self) -> PathBuf {
        pending_of(&self.image())
    }

    /// The image of the differences, while pending: `<name>.diff.svg`.
    fn diff_image(&self) -> PathBuf {
        self.accepted.with_extension("diff.svg")
    }
}

fn pending_of(accepted: &Path) -> PathBuf {
    let mut name = accepted.as_os_str().to_owned();
    name.push(".new");
    PathBuf::from(name)
}

/// The file whose snapshots a doctest uses, if `file` is one. From the 2024 edition on, rustdoc
/// compiles doctests in a temporary directory, and only the names of that directory and of the
/// file tell. In older editions `file` is the source file, as for other tests.
fn doctest_file(file: &Path) -> Option<&'static Path> {
    let dir = file.parent()?.file_name()?.to_str()?;
    let name = file.file_stem()?.to_str()?;
    (dir.starts_with("rustdoctest") && name.starts_with("doctest_"))
        .then_some(Path::new("src/doc.rs"))
}

/// The absolute path of a test file. [`Location::file`] is relative to the workspace root for
/// workspace members, so it's looked up from `CARGO_MANIFEST_DIR` (set by cargo and nextest
/// when running tests) and the current directory, and their parents.
fn find_test_file(file: &Path) -> PathBuf {
    if file.is_absolute() {
        return file.to_owned();
    }
    let roots = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .into_iter()
        .chain(env::current_dir().ok());
    for root in roots {
        for dir in root.ancestors() {
            let candidate = dir.join(file);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!(
        "wavesnap: can't find the test file `{}` from CARGO_MANIFEST_DIR or the current directory",
        file.display()
    );
}

/// The core of [`check`], with paths and mode resolved.
fn check_files(
    files: &SnapshotFiles,
    name: &str,
    source: &str,
    waveform: &Waveform,
    mode: UpdateMode,
) -> Outcome {
    let mut snapshot = Snapshot::new(waveform.clone());
    snapshot.header.source = Some(source.to_owned());
    let write = |path: &Path, content: &str| {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).unwrap_or_else(|e| fail("create", dir, &e));
        }
        fs::write(path, content).unwrap_or_else(|e| fail("write", path, &e));
    };
    let remove = |path: &Path| match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => fail("remove", path, &e),
    };
    let remove_pending = || {
        remove(&files.pending);
        remove(&files.pending_image());
        remove(&files.diff_image());
    };

    let old = match fs::read_to_string(&files.accepted) {
        Ok(text) => match text.parse::<Snapshot>() {
            Ok(old) => Some(old.waveform),
            Err(e) => panic!(
                "wavesnap: {}",
                e.with_path(files.accepted_shown.display().to_string())
            ),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => fail("read", &files.accepted, &e),
    };
    let diff = old.as_ref().map(|old| diff(old, waveform));
    if let (Some(old), true) = (&old, diff.as_ref().is_some_and(Diff::is_empty)) {
        remove_pending();
        // A missing or outdated image (e.g. after a renderer change) is (re)written; docs may
        // include it, so it must show the accepted snapshot as rendered today.
        if mode != UpdateMode::No {
            let image = render::svg(old);
            if fs::read_to_string(files.image()).ok().as_deref() != Some(&image) {
                write(&files.image(), &image);
            }
        }
        return Outcome::Match;
    }
    let (pending, diff_image) = match mode {
        UpdateMode::Always => {
            write(&files.accepted, &snapshot.to_string());
            write(&files.image(), &render::svg(waveform));
            remove_pending();
            return Outcome::Accepted {
                path: files.accepted_shown.clone(),
            };
        }
        UpdateMode::New => {
            write(&files.pending, &snapshot.to_string());
            write(&files.pending_image(), &render::svg(waveform));
            let diff_image = if let (Some(old), Some(diff)) = (&old, &diff) {
                write(&files.diff_image(), &render::svg_diff(old, waveform, diff));
                Some(files.accepted_shown.with_extension("diff.svg"))
            } else {
                remove(&files.diff_image());
                None
            };
            (Some(files.pending_shown.clone()), diff_image)
        }
        UpdateMode::No => (None, None),
    };
    match (old, diff) {
        (Some(old), Some(diff)) => Outcome::Mismatch {
            name: name.to_owned(),
            source: source.to_owned(),
            accepted: files.accepted_shown.clone(),
            old,
            new: waveform.clone(),
            diff,
            pending,
            diff_image,
        },
        _ => Outcome::New {
            name: name.to_owned(),
            source: source.to_owned(),
            new: waveform.clone(),
            pending,
        },
    }
}

fn fail(action: &str, path: &Path, e: &io::Error) -> ! {
    panic!("wavesnap: can't {action} `{}`: {e}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Recorder, Timebase};

    /// A fresh directory per test, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let dir = env::temp_dir().join(format!("wavesnap-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn files(&self) -> SnapshotFiles {
            let accepted = self.0.join("snapshots/pump__startup.wave");
            SnapshotFiles {
                pending: pending_of(&accepted),
                pending_shown: PathBuf::from("tests/snapshots/pump__startup.wave.new"),
                accepted_shown: PathBuf::from("tests/snapshots/pump__startup.wave"),
                accepted,
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pump(start: u64) -> Waveform {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("pump.on");
        for t in 0..8 {
            rec.tick(t);
            rec.set(on, t >= start);
        }
        rec.finish()
    }

    fn run(files: &SnapshotFiles, w: &Waveform, mode: UpdateMode) -> Outcome {
        check_files(files, "startup", "tests/pump.rs:12", w, mode)
    }

    #[test]
    fn snapshots_of_doctests_are_in_src() {
        let doc = |file| doctest_file(Path::new(file));
        assert_eq!(
            doc("/tmp/rustdoctestAb1c2D/doctest_bundle_2024.rs"),
            Some(Path::new("src/doc.rs"))
        );
        assert_eq!(doc("tests/pump.rs"), None);
        assert_eq!(doc("rustdoctest_helpers/pump.rs"), None);
        assert_eq!(doc("pump.rs"), None);

        let files = SnapshotFiles::for_caller("/tmp/rustdoctestAb1c2D/doctest_bundle_2024.rs", "a");
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/snapshots");
        assert_eq!(files.accepted, dir.join("doc__a.wave"));
        assert_eq!(
            files.pending_shown,
            Path::new("src/snapshots/doc__a.wave.new")
        );
    }

    #[test]
    fn new_snapshot_per_mode() {
        let dir = TempDir::new("new");
        let files = dir.files();

        let outcome = run(&files, &pump(3), UpdateMode::No);
        assert!(matches!(outcome, Outcome::New { pending: None, .. }));
        assert!(!files.pending.exists() && !files.accepted.exists());

        let outcome = run(&files, &pump(3), UpdateMode::New);
        assert!(
            matches!(&outcome, Outcome::New { pending: Some(p), .. } if p == &files.pending_shown)
        );
        let written: Snapshot = fs::read_to_string(&files.pending).unwrap().parse().unwrap();
        assert_eq!(written.waveform, pump(3));
        assert_eq!(written.header.source.as_deref(), Some("tests/pump.rs:12"));
        assert!(!files.accepted.exists());

        let outcome = run(&files, &pump(3), UpdateMode::Always);
        assert!(outcome.passed());
        assert!(files.accepted.exists() && !files.pending.exists());
    }

    #[test]
    fn match_removes_stale_pending_and_keeps_accepted() {
        let dir = TempDir::new("match");
        let files = dir.files();
        run(&files, &pump(3), UpdateMode::Always);
        run(&files, &pump(5), UpdateMode::New); // leaves a .wave.new
        assert!(files.pending.exists());
        let before = fs::read_to_string(&files.accepted).unwrap();

        let outcome = check_files(
            &files,
            "startup",
            "tests/pump.rs:99",
            &pump(3),
            UpdateMode::New,
        );
        assert_eq!(outcome, Outcome::Match);
        assert!(!files.pending.exists());
        assert_eq!(
            fs::read_to_string(&files.accepted).unwrap(),
            before,
            "source line not rewritten"
        );
    }

    #[test]
    fn mismatch_per_mode() {
        let dir = TempDir::new("mismatch");
        let files = dir.files();
        run(&files, &pump(3), UpdateMode::Always);

        let outcome = run(&files, &pump(5), UpdateMode::No);
        let Outcome::Mismatch {
            diff,
            pending: None,
            old,
            ..
        } = &outcome
        else {
            panic!("{outcome:?}")
        };
        assert_eq!(old, &pump(3));
        assert_eq!(diff.signals.len(), 1);
        assert!(!files.pending.exists());

        let outcome = run(&files, &pump(5), UpdateMode::New);
        assert!(matches!(
            outcome,
            Outcome::Mismatch {
                pending: Some(_),
                ..
            }
        ));
        assert!(files.pending.exists());

        let outcome = run(&files, &pump(5), UpdateMode::Always);
        assert!(matches!(outcome, Outcome::Accepted { .. }));
        assert!(!files.pending.exists());
        assert_eq!(run(&files, &pump(5), UpdateMode::No), Outcome::Match);
    }

    #[test]
    fn images_follow_the_snapshot() {
        let dir = TempDir::new("images");
        let files = dir.files();
        let exists = |p: PathBuf| p.exists();

        // New, pending: the image of the new snapshot, no diff image.
        run(&files, &pump(3), UpdateMode::New);
        assert!(exists(files.pending_image()) && !exists(files.diff_image()));
        assert!(!exists(files.image()));

        // Accepted: image next to it, pending images gone.
        run(&files, &pump(3), UpdateMode::Always);
        let image = fs::read_to_string(files.image()).unwrap();
        assert_eq!(image, render::svg(&pump(3)));
        assert!(!exists(files.pending_image()));

        // Mismatch: pending image plus diff image; the accepted image stays.
        let outcome = run(&files, &pump(5), UpdateMode::New);
        let Outcome::Mismatch { diff_image, .. } = &outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(
            diff_image.as_deref(),
            Some(Path::new("tests/snapshots/pump__startup.diff.svg"))
        );
        assert!(exists(files.pending_image()) && exists(files.diff_image()));
        assert_eq!(fs::read_to_string(files.image()).unwrap(), image);

        // Match again: pending files and images cleaned up.
        run(&files, &pump(3), UpdateMode::New);
        assert!(!exists(files.pending_image()) && !exists(files.diff_image()));

        // A snapshot without image gets one on match, except with WAVESNAP_UPDATE=no.
        fs::remove_file(files.image()).unwrap();
        run(&files, &pump(3), UpdateMode::No);
        assert!(!exists(files.image()));
        run(&files, &pump(3), UpdateMode::New);
        assert!(exists(files.image()));
    }

    #[test]
    fn report() {
        let dir = TempDir::new("report");
        let files = dir.files();
        run(&files, &pump(3), UpdateMode::Always);
        let outcome = run(&files, &pump(5), UpdateMode::New);
        let opts = TermOptions {
            width: 50,
            ..TermOptions::default()
        };
        insta::assert_snapshot!(outcome.report(&opts));
        let outcome = run(
            &TempDir::new("report-new").files(),
            &pump(5),
            UpdateMode::No,
        );
        insta::assert_snapshot!(outcome.report(&opts));
    }

    #[test]
    #[should_panic(expected = "pump__startup.wave:1:1")]
    fn unparsable_snapshot_panics_with_its_path() {
        let dir = TempDir::new("unparsable");
        let files = dir.files();
        fs::create_dir_all(files.accepted.parent().unwrap()).unwrap();
        fs::write(&files.accepted, "garbage\n").unwrap();
        run(&files, &pump(3), UpdateMode::New);
    }

    #[test]
    fn update_mode_from_vars() {
        use UpdateMode::{Always, New, No};
        let cases = [
            (None, None, New),
            (Some(""), None, New),
            (Some("always"), None, Always),
            (Some("no"), None, No),
            (None, Some("true"), No),
            (None, Some("1"), No),
            (None, Some("false"), New),
            (None, Some(""), New),
            (Some("new"), Some("true"), New),
            (Some("always"), Some("true"), Always),
        ];
        for (update, ci, want) in cases {
            assert_eq!(UpdateMode::from_vars(update, ci), want, "{update:?} {ci:?}");
        }
    }

    #[test]
    #[should_panic(expected = "WAVESNAP_UPDATE=\"yes\"")]
    fn unknown_update_mode_panics() {
        let _ = UpdateMode::from_vars(Some("yes"), None);
    }

    #[test]
    fn snapshot_files_next_to_the_test_file() {
        let files = SnapshotFiles::for_caller(file!(), "startup");
        assert_eq!(
            files.accepted_shown,
            Path::new("wavesnap/src/snapshots/runtime__startup.wave")
        );
        assert_eq!(
            files.pending_shown,
            Path::new("wavesnap/src/snapshots/runtime__startup.wave.new")
        );
        assert!(files.accepted.is_absolute());
        assert!(
            files
                .accepted
                .ends_with("wavesnap/src/snapshots/runtime__startup.wave")
        );
    }

    #[test]
    #[should_panic(expected = "invalid snapshot name")]
    fn invalid_name_panics() {
        let _ = SnapshotFiles::for_caller(file!(), "a b");
    }
}
