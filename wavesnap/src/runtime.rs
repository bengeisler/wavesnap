//! The test runtime: [`assert_snapshot`] and [`check_snapshot`]. Files and update modes are documented
//! on [`assert_snapshot`].

mod agree;
#[cfg(any(test, fuzzing))]
pub(crate) use agree::difference;

use std::fmt::Write as _;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use crate::diff::{Diff, diff};
use crate::format::Snapshot;
use crate::recording::Recording;
use crate::render::{self, Document, TermOptions, terminal, terminal_diff};
use crate::review::{self, Pictures, picture_file};
use crate::view::View;

pub use agree::{assert_agree, document_pair};

/// Compares a recording with the accepted one, and fails the test if they differ.
///
/// ```no_run
/// use wavesnap::{Recorder, Timebase, View, assert_snapshot};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let on = rec.bool("pump.on");
/// for t in 0..8 {
///     rec.tick(t);
///     rec.set(on, t >= 5);
/// }
/// assert_snapshot("startup", &rec.finish(), &View::default());
/// ```
///
/// When you run this test for the first time, there is no accepted recording yet, so it fails. Run
/// `cargo wavesnap review` to look at the recording and accept it.
///
/// If the pump once started at tick 3, and now starts at tick 5, the test fails with this message:
///
/// ```text
/// snapshot `startup` differs (tests/pump.rs:12)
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
/// What counts as a difference is explained at [`diff()`]. The `view` only changes the picture.
///
/// # Files
///
/// The accepted recording is in a folder `snapshots` next to the test. For `"startup"` in `tests/pump.rs`, there are
/// these files. Commit the first two, and add the others to your `.gitignore`:
///
/// | File in `tests/snapshots` | |
/// |---|---|
/// | `pump__startup.wave` | the accepted recording |
/// | `pump__startup.svg` | its picture, see [`render::document`] |
/// | `pump__startup.wave.new`, `.svg.new` | a new recording that waits for your review |
/// | `pump__startup.diff.svg` | a picture of the differences |
/// | `pump__startup.review` | how `cargo wavesnap` shows them |
///
/// The name stands for one recording. If two tests in the same file use it, both are compared with this one.
///
/// If the view has [several pictures](View::also), the others have their name in front of the ending:
/// `pump__startup.telegrams.svg`.
///
/// In a doctest, the files are in `src/snapshots`, and their names start with `doc__`. So use each name only once in the
/// doctests of your crate. (Before the 2024 edition, and with `standalone_crate`, they have the name of the source file,
/// as above.)
///
/// # Accept without a review
///
/// The environment variable `WAVESNAP_UPDATE` decides what happens if the recordings differ:
///
/// | `WAVESNAP_UPDATE` | The new recording | The test |
/// |---|---|---|
/// | `new` (default) | waits for your review | fails |
/// | `always` | is accepted | passes |
/// | `no` (default on CI) | is thrown away | fails |
///
/// # When a test passes
///
/// The accepted values stay as they are, even if the new ones are a bit different within their tolerance. Two things in
/// the files can still change, unless `WAVESNAP_UPDATE` is `no`: the tolerances, so that you see a new one in a pull
/// request, and the picture, if you have changed the view.
///
/// `cargo wavesnap review --base main` compares with the recordings of another branch. Then no test fails because of a
/// difference, and no file is changed.
///
/// # Panics
/// If the recordings differ, if there is no accepted one yet, and for the reasons listed at [`check_snapshot`].
#[track_caller]
pub fn assert_snapshot(name: &str, recording: &Recording, view: &View) {
    let outcome = check_snapshot(name, recording, view);
    assert!(
        outcome.passed(),
        "{}",
        outcome.report(&TermOptions::from_env())
    );
}

/// Does the same as [`assert_snapshot`], but returns what it has found instead of failing the test.
///
/// ```no_run
/// use wavesnap::{Outcome, Recorder, Timebase, View, check_snapshot};
///
/// let recording = Recorder::new(Timebase::ticks()).finish();
/// match check_snapshot("empty", &recording, &View::default()) {
///     Outcome::Mismatch { diff, .. } => eprintln!("{} signals differ", diff.signals.len()),
///     other => assert!(other.passed()),
/// }
/// ```
///
/// # Panics
/// - If `view` names a signal that isn't recorded, or has an option that doesn't fit its signal.
/// - If `name` is empty or contains characters other than `A-Z a-z 0-9 _ -`.
/// - If the file of the test can't be found. wavesnap looks for it in the folder of the crate and above.
/// - If `WAVESNAP_UPDATE` is something other than `new`, `always` or `no`.
/// - If a file can't be read or written.
#[track_caller]
#[must_use]
pub fn check_snapshot(name: &str, recording: &Recording, view: &View) -> Outcome {
    if let Err(e) = view.check(recording) {
        panic!("wavesnap: the view of `{name}` doesn't fit: {e}");
    }
    let caller = Location::caller();
    let files = SnapshotFiles::for_caller(caller.file(), name);
    let source = source_of(caller.file(), caller.line());
    if let Some(base) = Base::from_env() {
        if let Some(files) = base.files(&files) {
            check_against(&files, &source, recording, view);
        }
        return Outcome::Match;
    }
    check_files(
        &files,
        name,
        &source,
        recording,
        view,
        UpdateMode::from_env(),
    )
}

/// What [`check_snapshot`] has found.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[allow(
    clippy::large_enum_variant,
    reason = "one per assertion; boxing the recordings would only complicate matching"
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
        /// The recording to review.
        actual: Recording,
        /// How to show it.
        view: View,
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
        /// The accepted recording.
        expected: Recording,
        /// The new recording.
        actual: Recording,
        /// How to show them.
        view: View,
        /// `diff(expected, actual)`.
        diff: Diff,
        /// Where `actual` was written for review; `None` with `WAVESNAP_UPDATE=no`.
        pending: Option<PathBuf>,
        /// The pictures of the differences, one for each of the view; none with `WAVESNAP_UPDATE=no`.
        diff_pictures: Vec<PathBuf>,
    },
    /// The snapshot matches, but the image next to it shows another recording, and may not be written
    /// (`WAVESNAP_UPDATE=no` or CI).
    #[non_exhaustive]
    WrongPicture {
        /// The snapshot's name.
        name: String,
        /// Where the assertion is: `file:line`.
        source: String,
        /// The image.
        picture: PathBuf,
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

    /// The failure message of [`assert_snapshot`]; empty if the test passed.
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
            Outcome::WrongPicture {
                name,
                source,
                picture,
            } => {
                let picture = picture.display();
                return format!(
                    "the image of snapshot `{name}` shows another recording ({source})\n  \
                     image: {picture}\nRun the test where it may write files, and commit the image.\n"
                );
            }
            Outcome::New {
                name,
                source,
                actual,
                view,
                pending,
            } => {
                writeln!(out, "no accepted snapshot `{name}` ({source})")
                    .expect("writing to a String");
                pending_line(&mut out, "new: ", pending);
                out.push('\n');
                out.push_str(&terminal(actual, view, opts));
            }
            Outcome::Mismatch {
                name,
                source,
                accepted,
                expected,
                actual,
                view,
                diff,
                pending,
                diff_pictures,
            } => {
                writeln!(out, "snapshot `{name}` differs ({source})").expect("writing to a String");
                writeln!(out, "  accepted: {}", accepted.display()).expect("writing to a String");
                pending_line(&mut out, "new:      ", pending);
                for picture in diff_pictures {
                    writeln!(out, "  picture:  {}", picture.display())
                        .expect("writing to a String");
                }
                out.push('\n');
                out.push_str(&terminal_diff(expected, actual, diff, view, opts));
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

/// `WAVESNAP_UPDATE`, see [`assert_snapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateMode {
    No,
    New,
    Always,
}

impl UpdateMode {
    fn from_env() -> Self {
        Self::from_vars(
            env::var("WAVESNAP_UPDATE").ok().as_deref(),
            env::var("CI").ok().as_deref(),
        )
    }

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

/// Snapshots of another state of the project, such as that of the branch `main`: what `cargo wavesnap` compares
/// with if it is called with `--base`. Tests never fail because of them; everything is written next to them for
/// the tool.
struct Base {
    /// Where they are, in the same directories as in the project (`WAVESNAP_BASE`).
    dir: PathBuf,
    /// Where the project is (`WAVESNAP_BASE_ROOT`).
    root: PathBuf,
}

impl Base {
    fn from_env() -> Option<Self> {
        let var = |name| env::var_os(name).filter(|value| !value.is_empty());
        let (dir, root) = (
            var("WAVESNAP_BASE")?.into(),
            var("WAVESNAP_BASE_ROOT")?.into(),
        );
        Some(Self { dir, root })
    }

    /// The files there for a snapshot in the project. `None` for one outside of it: only a part of a
    /// workspace is compared then.
    fn files(&self, files: &SnapshotFiles) -> Option<SnapshotFiles> {
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
        // The directory of the snapshots may not exist, but that of the test does.
        let name = files.accepted.file_name().unwrap_or_default();
        let dir = files
            .accepted
            .parent()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""));
        let (dir, root) = (real(dir), real(&self.root));
        let relative = dir.strip_prefix(&root).ok()?;
        let accepted = self.dir.join(relative).join("snapshots").join(name);
        Some(SnapshotFiles {
            pending: pending_of(&accepted),
            pending_shown: files.pending_shown.clone(),
            accepted_shown: files.accepted_shown.clone(),
            accepted,
        })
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
    /// The accepted recording, if there is one, with its signals in the order of `new`. The error is the
    /// parser's report.
    fn read_accepted(&self, actual: &Recording) -> Result<Option<Recording>, String> {
        let text = match fs::read_to_string(&self.accepted) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => fail("read", &self.accepted, &e),
        };
        match text.parse::<Snapshot>() {
            Ok(expected) => Ok(Some(expected.recording.arranged_like(actual))),
            Err(e) => {
                let shown = self.accepted_shown.display().to_string();
                Err(e.with_path(shown).to_string())
            }
        }
    }

    /// Writes the accepted snapshot, of which only the tolerances have changed. Its header stays.
    fn write_tolerances(&self, recording: &Recording) {
        let text =
            fs::read_to_string(&self.accepted).unwrap_or_else(|e| fail("read", &self.accepted, &e));
        let mut snapshot: Snapshot = text.parse().expect("parsed before");
        snapshot.recording = recording.clone();
        write(&self.accepted, &snapshot.to_string());
    }

    /// Removes everything that only exists while a snapshot waits for review.
    fn remove_pending(&self) {
        // To look for pictures takes long if there are thousands of snapshots, and usually there are none.
        if self.pending.exists() || self.review().exists() {
            remove_pictures(&self.accepted, &[Pictures::Pending, Pictures::Differences]);
        }
        remove(&self.pending);
        remove(&self.review());
    }

    /// What a test recorded for it, when comparing with a [`Base`]: `<name>.wave.checked`.
    fn checked(&self) -> PathBuf {
        self.accepted.with_extension("wave.checked")
    }

    /// How `cargo wavesnap` shows it, while pending: `<name>.review`.
    fn review(&self) -> PathBuf {
        self.accepted.with_extension("review")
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

/// Where the assertion is, for messages and the snapshot's header. A doctest's own path is a temporary
/// one, different in each run.
fn source_of(file: &str, line: u32) -> String {
    if doctest_file(Path::new(file)).is_some() {
        "a doctest".to_owned()
    } else {
        format!("{file}:{line}")
    }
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

/// The core of [`check_snapshot`], with paths and mode resolved.
fn check_files(
    files: &SnapshotFiles,
    name: &str,
    source: &str,
    recording: &Recording,
    view: &View,
    mode: UpdateMode,
) -> Outcome {
    let mut snapshot = Snapshot::new(recording.clone());
    snapshot.header.source = Some(source.to_owned());
    let write_pictures = |recording: &Recording| {
        write_accepted_pictures(&files.accepted, view, |view| {
            render::document(recording, view)
        });
    };

    let expected = files.read_accepted(recording);
    let expected = expected.unwrap_or_else(|report| panic!("wavesnap: {report}"));
    let diff = expected.as_ref().map(|expected| diff(expected, recording));
    if let (Some(expected), true) = (&expected, diff.as_ref().is_some_and(Diff::is_empty)) {
        files.remove_pending();
        // A missing or outdated picture (e.g. after a renderer change) is (re)written; docs may
        // include it, so it must show the accepted snapshot as rendered today.
        if mode != UpdateMode::No {
            let updated = review::with_tolerances_of(expected, recording);
            if updated != *expected {
                files.write_tolerances(&updated);
            }
            write_pictures(&updated);
            return Outcome::Match;
        }
        return check_pictures(files, name, source, expected, view);
    }
    let (pending, diff_pictures) = match mode {
        UpdateMode::Always => {
            write(&files.accepted, &snapshot.to_string());
            write_pictures(recording);
            files.remove_pending();
            return Outcome::Accepted {
                path: files.accepted_shown.clone(),
            };
        }
        UpdateMode::New => {
            let diff_pictures = write_pending(files, &snapshot, view, expected.as_ref());
            (Some(files.pending_shown.clone()), diff_pictures)
        }
        UpdateMode::No => (None, Vec::new()),
    };
    match (expected, diff) {
        (Some(expected), Some(diff)) => Outcome::Mismatch {
            name: name.to_owned(),
            source: source.to_owned(),
            accepted: files.accepted_shown.clone(),
            expected,
            actual: recording.clone(),
            view: view.clone(),
            diff,
            pending,
            diff_pictures,
        },
        _ => Outcome::New {
            name: name.to_owned(),
            source: source.to_owned(),
            actual: recording.clone(),
            view: view.clone(),
            pending,
        },
    }
}

/// Writes everything for reviewing a snapshot. Returns the pictures of the differences, for messages.
fn write_pending(
    files: &SnapshotFiles,
    snapshot: &Snapshot,
    view: &View,
    expected: Option<&Recording>,
) -> Vec<PathBuf> {
    let actual = &snapshot.recording;
    // What is left from an earlier run may be of another type.
    files.remove_pending();
    write(&files.review(), &review::write(view, expected, actual));
    write(&files.pending, &snapshot.to_string());
    for (name, view) in view.pictures() {
        let picture = render::document(actual, &view);
        let ending = format!("{}.new", picture.extension);
        write(&picture_file(&files.accepted, name, &ending), &picture.text);
    }
    let Some(expected) = expected else {
        return Vec::new();
    };
    let diff = diff(expected, actual);
    write_differences([&files.accepted, &files.accepted_shown], view, |view| {
        render::document_diff(expected, actual, &diff, view)
    })
}

/// Writes the pictures of an accepted recording. Those that the view no longer has are removed.
fn write_accepted_pictures(recording: &Path, view: &View, draw: impl Fn(&View) -> Document) {
    let pictures: Vec<(Option<&str>, Document)> = (view.pictures())
        .map(|(name, view)| (name, draw(&view)))
        .collect();
    review::write_pictures(recording, &pictures, write)
        .unwrap_or_else(|e| fail("update the pictures of", recording, &e));
}

/// Writes the pictures of the differences. Returns their files as they are `shown`.
fn write_differences(
    [recording, shown]: [&Path; 2],
    view: &View,
    draw: impl Fn(&View) -> Document,
) -> Vec<PathBuf> {
    let files = view.pictures().map(|(name, view)| {
        write(
            &picture_file(recording, name, "diff.svg"),
            &draw(&view).text,
        );
        picture_file(shown, name, "diff.svg")
    });
    files.collect()
}

fn remove_pictures(recording: &Path, which: &[Pictures]) {
    for which in which {
        let found = review::pictures_of(recording, *which);
        for (_, file) in found.unwrap_or_else(|e| fail("find the pictures of", recording, &e)) {
            remove(&file);
        }
    }
}

/// Compares with a [`Base`]: everything that differs waits for review there, and so does what is checked
/// less, as the test passes then. That is shown with the old tolerance: with a larger one, everything looks
/// fine.
fn check_against(files: &SnapshotFiles, source: &str, recording: &Recording, view: &View) {
    let snapshot = |recording: Recording| {
        let mut snapshot = Snapshot::new(recording);
        snapshot.header.source = Some(source.to_owned());
        snapshot
    };
    let checked = snapshot(recording.clone());
    write(&files.checked(), &checked.to_string());
    // The tool tells if it can't be read: an older version of wavesnap may have written it.
    let Some(expected) = files.read_accepted(recording).unwrap_or_default() else {
        write_pending(files, &checked, view, None);
        return;
    };
    if diff(&expected, recording).is_empty() && review::checks_less(&expected, recording).is_empty()
    {
        files.remove_pending();
    } else {
        let strict = snapshot(review::as_strict_as(&expected, recording));
        write_pending(files, &strict, view, Some(&expected));
    }
}

/// Whether the images next to a matching snapshot belong to it, where they can't be written. If not, someone
/// forgot to commit it, or merged badly. One of an older renderer is fine.
fn check_pictures(
    files: &SnapshotFiles,
    name: &str,
    source: &str,
    accepted: &Recording,
    view: &View,
) -> Outcome {
    let wrong = view.pictures().map(|(name, _)| name).find(|picture| {
        let image = fs::read_to_string(picture_file(&files.accepted, *picture, "svg"));
        render::shows_another(&image.unwrap_or_default(), accepted)
    });
    let Some(wrong) = wrong else {
        return Outcome::Match;
    };
    Outcome::WrongPicture {
        name: name.to_owned(),
        source: source.to_owned(),
        picture: picture_file(&files.accepted_shown, wrong, "svg"),
    }
}

fn write(path: &Path, content: &str) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).unwrap_or_else(|e| fail("create", dir, &e));
    }
    fs::write(path, content).unwrap_or_else(|e| fail("write", path, &e));
}

/// Removes a file, if it is there.
fn remove(path: &Path) {
    review::remove_file(path).unwrap_or_else(|e| fail("remove", path, &e));
}

fn fail(action: &str, path: &Path, e: &io::Error) -> ! {
    panic!("wavesnap: can't {action} `{}`: {e}", path.display())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Plot, Recorder, SequenceDiagram, Table, Timebase};

    /// A fresh directory per test, removed on drop.
    pub(crate) struct TempDir(pub(crate) PathBuf);

    impl TempDir {
        pub(crate) fn new(test: &str) -> Self {
            let dir = env::temp_dir().join(format!("wavesnap-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(super) fn files(&self) -> SnapshotFiles {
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

    fn pump(start: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("pump.on");
        for t in 0..8 {
            rec.tick(t);
            rec.set(on, t >= start);
        }
        rec.finish()
    }

    fn run(files: &SnapshotFiles, w: &Recording, mode: UpdateMode) -> Outcome {
        check_files(
            files,
            "startup",
            "tests/pump.rs:12",
            w,
            &View::default(),
            mode,
        )
    }

    /// Not the same as no snapshot at all.
    #[test]
    #[should_panic(expected = "wavesnap: can't read `")]
    fn a_snapshot_that_cannot_be_read() {
        let dir = TempDir::new("unreadable");
        let files = dir.files();
        fs::create_dir_all(&files.accepted).unwrap();
        let _ = files.read_accepted(&pump(3));
    }

    /// Compared with another state, tests write next to its snapshots, and only what is worth a look.
    #[test]
    fn comparing_with_a_base() {
        let dir = TempDir::new("base");
        let base = Base {
            dir: dir.0.join("base"),
            root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        };
        let files = SnapshotFiles::for_caller("src/runtime.rs", "startup");
        let outside = Base {
            dir: dir.0.clone(),
            root: dir.0.clone(),
        };
        assert!(outside.files(&files).is_none());
        let files = base.files(&files).unwrap();
        let accepted = dir.0.join("base/src/snapshots/runtime__startup.wave");
        assert_eq!(files.accepted, accepted);
        let view = View::default();
        let check = |w: &Recording| check_against(&files, "src/runtime.rs:1", w, &view);
        let written = || {
            let names = fs::read_dir(accepted.parent().unwrap()).unwrap();
            let mut names: Vec<String> = names
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .map(|name| name.replace("runtime__startup.", ""))
                .collect();
            names.sort();
            names.join(" ")
        };
        // It is new.
        check(&pump(3));
        assert_eq!(written(), "review svg.new wave.checked wave.new");
        write(&files.accepted, "wavesnap from long ago");
        check(&pump(3));
        assert_eq!(written(), "review svg.new wave wave.checked wave.new");
        write(&files.accepted, &Snapshot::new(pump(3)).to_string());
        check(&pump(3));
        assert_eq!(written(), "wave wave.checked");
        check(&pump(5));
        assert_eq!(
            written(),
            "diff.svg review svg.new wave wave.checked wave.new"
        );
        let checked = fs::read_to_string(files.checked()).unwrap();
        assert!(checked.contains("source: src/runtime.rs:1"), "{checked}");
        assert_eq!(checked, fs::read_to_string(&files.pending).unwrap());
        // Another tolerance alone passes, but a larger one is worth a look.
        let level = |tolerance: f64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let level = rec.int::<u8>("level");
            rec.tolerance(level, tolerance);
            rec.set(level, 7);
            rec.finish()
        };
        write(&files.accepted, &Snapshot::new(level(1.0)).to_string());
        check(&level(1.0));
        assert_eq!(written(), "wave wave.checked");
        check(&level(2.0));
        assert_eq!(
            written(),
            "diff.svg review svg.new wave wave.checked wave.new"
        );
        // What is shown has the old tolerance.
        let tolerance = |path: &Path| {
            let text = fs::read_to_string(path).unwrap();
            text.lines().last().unwrap().to_owned()
        };
        assert_eq!(tolerance(&files.pending), "tolerance signal level 1");
        assert_eq!(tolerance(&files.checked()), "tolerance signal level 2");
        check(&level(0.0));
        assert_eq!(written(), "wave wave.checked", "stricter is fine");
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
        let bundle = "/tmp/rustdoctestAb1c2D/doctest_bundle_2024.rs";
        assert_eq!(source_of(bundle, 141), "a doctest");
        assert_eq!(source_of("tests/pump.rs", 12), "tests/pump.rs:12");

        let files = SnapshotFiles::for_caller(bundle, "a");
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
        assert_eq!(written.recording, pump(3));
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
            &View::default(),
            UpdateMode::New,
        );
        assert!(matches!(outcome, Outcome::Match));
        assert!(!files.pending.exists());
        assert_eq!(
            fs::read_to_string(&files.accepted).unwrap(),
            before,
            "source line not rewritten"
        );
    }

    #[test]
    fn a_passing_test_updates_only_the_tolerances() {
        let dir = TempDir::new("tolerances");
        let files = dir.files();
        let level = |value: f64, tolerance: &[(u64, f64)]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let level = rec.real("level", 1);
            rec.set(level, value);
            for &(tick, tolerance) in tolerance {
                rec.tick(tick);
                rec.tolerance(level, tolerance);
            }
            rec.tick(9);
            rec.finish()
        };
        let text = || fs::read_to_string(&files.accepted).unwrap();
        let check = |recording: &Recording, mode| {
            let view = View::default();
            check_files(
                &files,
                "startup",
                "tests/pump.rs:99",
                recording,
                &view,
                mode,
            )
        };
        run(&files, &level(2.0, &[(0, 0.5)]), UpdateMode::Always);
        let before = text();
        assert!(
            before.ends_with("\ntolerance signal level 0.5\n"),
            "{before}"
        );

        let looser = level(2.4, &[(0, 1.0), (4, 3.0)]);
        assert!(check(&looser, UpdateMode::No).passed());
        assert_eq!(text(), before, "CI writes nothing");

        // Neither the value nor the line of the test.
        assert!(check(&looser, UpdateMode::New).passed());
        let after = before.replace("level 0.5\n", "level 1.0 @4 3.0\n");
        assert_eq!(text(), after);
        // The test decides, not the file.
        assert!(!check(&level(2.4, &[]), UpdateMode::No).passed());

        assert!(check(&level(2.0, &[]), UpdateMode::Always).passed());
        assert_eq!(text(), before.replace("\ntolerance signal level 0.5\n", ""));

        // What fails, waits for the review.
        assert!(!check(&level(9.0, &[(0, 0.5)]), UpdateMode::New).passed());
        assert!(!text().contains("tolerance"));
    }

    /// What you give the view can't fail the test: only the image follows it.
    #[test]
    fn a_changed_view_passes_and_redraws_the_image() {
        let dir = TempDir::new("view");
        let files = dir.files();
        let run =
            |view: &View, mode| check_files(&files, "startup", "a.rs:1", &pump(3), view, mode);
        run(&View::default(), UpdateMode::Always);
        let read = || {
            let read = |path: &Path| fs::read_to_string(path).unwrap();
            (
                read(&files.accepted),
                read(&picture_file(&files.accepted, None, "svg")),
            )
        };
        let (snapshot, image) = read();

        let view = View::of(Plot::of([] as [&str; 0]))
            .title("Nothing to see")
            .explain("pump.on", "the main pump");
        assert!(matches!(run(&view, UpdateMode::No), Outcome::Match));
        assert_eq!(read(), (snapshot.clone(), image.clone()), "nothing written");
        assert!(matches!(run(&view, UpdateMode::New), Outcome::Match));
        let (snapshot_after, image_after) = read();
        assert_eq!(snapshot_after, snapshot);
        assert_ne!(image_after, image);
        assert!(image_after.contains("not shown: pump.on"), "{image_after}");
    }

    /// Another view has another picture. Files that wavesnap didn't write stay.
    #[test]
    fn files_next_to_a_recording() {
        let dir = TempDir::new("types");
        let files = dir.files();
        let table = View::of(Table::of(["pump.on"]));
        let run = |start, view: &View| {
            check_files(
                &files,
                "startup",
                "a.rs:1",
                &pump(start),
                view,
                UpdateMode::New,
            )
        };
        let there = || {
            let mut names: Vec<String> = fs::read_dir(files.accepted.parent().unwrap())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .map(|name| name.replace("pump__startup.", ""))
                .collect();
            names.sort();
            names
        };
        run(3, &table);
        assert_eq!(there(), ["review", "svg.new", "wave.new"]);
        run(3, &View::default());
        assert_eq!(there(), ["review", "svg.new", "wave.new"]);
        check_files(
            &files,
            "startup",
            "a.rs:1",
            &pump(3),
            &table,
            UpdateMode::Always,
        );
        assert_eq!(there(), ["svg", "wave"]);

        let outcome = run(5, &table);
        assert_eq!(
            there(),
            ["diff.svg", "review", "svg", "svg.new", "wave", "wave.new"]
        );
        let report = outcome.report(&TermOptions::default());
        assert!(report.contains("  picture:  tests/snapshots/pump__startup.diff.svg\n"));
        assert!(report.contains("0       3 → 5"), "{report}");

        fs::write(picture_file(&files.accepted, None, "md"), "# My notes").unwrap();
        assert!(run(3, &View::default()).passed());
        assert_eq!(there(), ["md", "svg", "wave"]);
        // One of another recording, for example after a bad merge. Tables say it as well.
        let image = picture_file(&files.accepted, None, "svg");
        fs::write(&image, render::document(&pump(4), &table).text).unwrap();
        let outcome = check_files(
            &files,
            "startup",
            "a.rs:1",
            &pump(3),
            &table,
            UpdateMode::No,
        );
        assert!(matches!(outcome, Outcome::WrongPicture { .. }));
    }

    #[test]
    #[should_panic(expected = "wavesnap: can't remove")]
    fn a_file_that_cannot_be_removed_is_an_error() {
        let dir = TempDir::new("remove");
        remove(&dir.0.join("isn't there"));
        remove(&dir.0); // a directory
    }

    /// The file has neither the order of signals nor that of labels; the accepted image keeps the
    /// one of the test.
    #[test]
    fn accepted_images_keep_the_order_of_the_test() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (z, a) = (rec.enumeration("z", ["Run", "Idle"]), rec.bool("a"));
        rec.set(z, "Idle");
        rec.set(a, true);
        rec.tick(1);
        rec.set(z, "Run");
        let w = rec.finish();
        let dir = TempDir::new("order");
        let files = dir.files();
        run(&files, &w, UpdateMode::Always);
        let image = fs::read_to_string(picture_file(&files.accepted, None, "svg")).unwrap();
        fs::remove_file(picture_file(&files.accepted, None, "svg")).unwrap();
        assert!(matches!(run(&files, &w, UpdateMode::New), Outcome::Match));
        assert_eq!(
            fs::read_to_string(picture_file(&files.accepted, None, "svg")).unwrap(),
            image
        );
    }

    /// The file doesn't say either which signals change steadily.
    #[test]
    fn accepted_images_keep_their_slopes() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.over("x").every(1.0);
        let (x, y, limit) = (rec.real("x", 1), rec.real("y", 0), rec.real("limit", 0));
        rec.hold(limit);
        for t in 0..9_u32 {
            rec.tick(t.into());
            rec.set(x, f64::from(t));
            rec.set(y, f64::from(t * t));
            rec.set(limit, if t < 5 { 10.0 } else { 20.0 });
        }
        let w = rec.finish();
        let dir = TempDir::new("slopes");
        let files = dir.files();
        run(&files, &w, UpdateMode::Always);
        let image = fs::read_to_string(picture_file(&files.accepted, None, "svg")).unwrap();
        assert!(matches!(run(&files, &w, UpdateMode::New), Outcome::Match));
        assert_eq!(
            fs::read_to_string(picture_file(&files.accepted, None, "svg")).unwrap(),
            image
        );
    }

    #[test]
    #[should_panic(expected = "the view of `a` doesn't fit: there is no signal or group `pmup`")]
    fn a_view_with_a_typo_panics() {
        let _ = check_snapshot("a", &pump(3), &View::of(Plot::of(["pmup"])));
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
            expected,
            ..
        } = &outcome
        else {
            panic!("{outcome:?}")
        };
        assert_eq!(expected, &pump(3));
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
        assert!(matches!(
            run(&files, &pump(5), UpdateMode::No),
            Outcome::Match
        ));
    }

    /// Where nothing may be written, an image of another recording fails the test.
    #[test]
    fn an_image_must_belong_to_its_snapshot() {
        let dir = TempDir::new("mark");
        let files = dir.files();
        run(&files, &pump(3), UpdateMode::Always);
        let path = picture_file(&files.accepted, None, "svg");
        let passes = |image: &str| {
            fs::write(&path, image).unwrap();
            run(&files, &pump(3), UpdateMode::No)
        };
        let own = render::document(&pump(3), &View::default()).text;
        assert!(passes(&own).passed());
        // Drawn in another way, such as by an older version, which may not even have a mark.
        assert!(passes(&own.replace("stroke-width:1", "stroke-width:2")).passed());
        assert!(passes("<svg></svg>\n").passed());
        let outcome = passes(&render::document(&pump(5), &View::default()).text);
        assert!(!outcome.passed());
        assert_eq!(
            outcome.report(&TermOptions::default()),
            "the image of snapshot `startup` shows another recording (tests/pump.rs:12)\n  \
             image: tests/snapshots/pump__startup.svg\n\
             Run the test where it may write files, and commit the image.\n"
        );
        // Where it may, it is written.
        assert!(run(&files, &pump(3), UpdateMode::New).passed());
        assert_eq!(fs::read_to_string(&path).unwrap(), own);
    }

    #[test]
    fn images_follow_the_snapshot() {
        let dir = TempDir::new("images");
        let files = dir.files();
        let exists = |p: PathBuf| p.exists();

        // New, pending: the image of the new snapshot, no diff image.
        run(&files, &pump(3), UpdateMode::New);
        assert!(
            exists(picture_file(&files.accepted, None, "svg.new"))
                && !exists(picture_file(&files.accepted, None, "diff.svg"))
        );
        assert!(!exists(picture_file(&files.accepted, None, "svg")));

        // Accepted: image next to it, pending images gone.
        run(&files, &pump(3), UpdateMode::Always);
        let image = fs::read_to_string(picture_file(&files.accepted, None, "svg")).unwrap();
        assert_eq!(image, render::document(&pump(3), &View::default()).text);
        assert!(!exists(picture_file(&files.accepted, None, "svg.new")));

        // Mismatch: pending image plus diff image; the accepted image stays.
        let outcome = run(&files, &pump(5), UpdateMode::New);
        let Outcome::Mismatch { diff_pictures, .. } = &outcome else {
            panic!("{outcome:?}")
        };
        assert_eq!(
            diff_pictures[..],
            [Path::new("tests/snapshots/pump__startup.diff.svg")]
        );
        assert!(
            exists(picture_file(&files.accepted, None, "svg.new"))
                && exists(picture_file(&files.accepted, None, "diff.svg"))
        );
        assert_eq!(
            fs::read_to_string(picture_file(&files.accepted, None, "svg")).unwrap(),
            image
        );

        // Match again: pending files and images cleaned up.
        run(&files, &pump(3), UpdateMode::New);
        assert!(
            !exists(picture_file(&files.accepted, None, "svg.new"))
                && !exists(picture_file(&files.accepted, None, "diff.svg"))
        );

        // A snapshot without image gets one on match, except with WAVESNAP_UPDATE=no.
        fs::remove_file(picture_file(&files.accepted, None, "svg")).unwrap();
        run(&files, &pump(3), UpdateMode::No);
        assert!(!exists(picture_file(&files.accepted, None, "svg")));
        run(&files, &pump(3), UpdateMode::New);
        assert!(exists(picture_file(&files.accepted, None, "svg")));
    }

    /// A view with several pictures has one recording, and everything happens to all of its pictures.
    #[test]
    fn several_pictures() {
        let dir = TempDir::new("several");
        let files = dir.files();
        let record = |start: u64, text: &str| {
            let mut rec = Recorder::new(Timebase::ticks());
            let on = rec.bool("on");
            for t in 0..8 {
                rec.tick(t);
                rec.set(on, t >= start);
                if t == 2 {
                    rec.message("plc", "pump", text);
                }
            }
            rec.finish()
        };
        let view = || View::of(Table::of(["on"]));
        let both = view().also("messages", SequenceDiagram::all());
        let check = |w: &Recording, view: &View, mode| {
            check_files(&files, "startup", "tests/pump.rs:12", w, view, mode)
        };
        let there = || {
            let all = fs::read_dir(dir.0.join("snapshots")).unwrap();
            let name = |entry: io::Result<fs::DirEntry>| entry.unwrap().file_name();
            let mut all: Vec<String> = all
                .map(|entry| name(entry).into_string().unwrap())
                .map(|name| name.replace("pump__startup.", ""))
                .collect();
            all.sort();
            all
        };
        let old = record(3, "start");
        check(&old, &both, UpdateMode::New);
        assert_eq!(
            there(),
            ["messages.svg.new", "review", "svg.new", "wave.new"]
        );
        check(&old, &both, UpdateMode::Always);
        let accepted = ["messages.svg", "svg", "wave"];
        assert_eq!(there(), accepted);

        let new = record(5, "open");
        let outcome = check(&new, &both, UpdateMode::New);
        let pending = [
            "diff.svg",
            "messages.diff.svg",
            "messages.svg",
            "messages.svg.new",
            "review",
            "svg",
            "svg.new",
            "wave",
            "wave.new",
        ];
        assert_eq!(there(), pending);
        let report = outcome.report(&TermOptions::default().width(60));
        let start = "snapshot `startup` differs (tests/pump.rs:12)
  accepted: tests/snapshots/pump__startup.wave
  new:      tests/snapshots/pump__startup.wave.new
  picture:  tests/snapshots/pump__startup.diff.svg
  picture:  tests/snapshots/pump__startup.messages.diff.svg

@ [tick]  for [tick]  on
";
        assert!(report.starts_with(start), "{report}");
        assert!(report.contains("\n\nmessages\n"), "{report}");
        assert!(!report.contains("also differs"), "{report}");

        // Passing again, also for images that may not be written.
        assert!(check(&old, &both, UpdateMode::New).passed());
        assert_eq!(there(), accepted);
        let path = picture_file(&files.accepted, Some("messages"), "svg");
        let own = fs::read_to_string(&path).unwrap();
        let other = render::document(&new, &View::of(SequenceDiagram::all())).text;
        fs::write(&path, other).unwrap();
        let outcome = check(&old, &both, UpdateMode::No);
        let Outcome::WrongPicture { picture, .. } = &outcome else {
            panic!("{outcome:?}")
        };
        assert!(picture.ends_with("pump__startup.messages.svg"));
        fs::write(&path, own).unwrap();

        // The view no longer has it, or calls it differently.
        let renamed = view().also("telegrams", SequenceDiagram::all());
        assert!(check(&old, &renamed, UpdateMode::New).passed());
        assert_eq!(there(), ["svg", "telegrams.svg", "wave"]);
        assert!(check(&old, &view(), UpdateMode::New).passed());
        assert_eq!(there(), ["svg", "wave"]);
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
