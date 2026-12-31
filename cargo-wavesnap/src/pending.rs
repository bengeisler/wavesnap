//! Pending snapshots: `*.wave.new` files written by failing tests, waiting for review.

use std::fmt::{self, Write as _};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use wavesnap::format::Snapshot;
use wavesnap::render::{TermOptions, is_document, terminal, terminal_diff};
use wavesnap::review::{self, Review};
use wavesnap::{Recording, View};

/// Why a pending snapshot was not accepted or rejected.
#[derive(Debug)]
pub(crate) enum Problem {
    /// Its `.wave.new` file no longer exists: a test run removed it, or someone else decided.
    Gone,
    /// The file is not the one that was shown.
    Changed,
    /// The file is not a valid snapshot; contains the parser's report.
    Invalid(String),
    /// A file operation failed. The snapshot is still pending.
    Io(io::Error),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::Gone => f.write_str("no longer pending"),
            Problem::Changed => f.write_str("changed on disk, review it again"),
            Problem::Invalid(report) => write!(f, "not a valid snapshot\n{report}"),
            Problem::Io(e) => e.fmt(f),
        }
    }
}

impl From<io::Error> for Problem {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::NotFound {
            Problem::Gone
        } else {
            Problem::Io(e)
        }
    }
}

/// One `.wave.new` file and the accepted snapshot it would replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pending {
    /// The `.wave.new` file.
    pub(crate) new: PathBuf,
    /// The `.wave` file next to it; may not exist yet.
    pub(crate) accepted: PathBuf,
    /// `accepted` relative to the root, with `/` separators, for messages and filters.
    pub(crate) shown: String,
}

impl Pending {
    /// Whether there is no accepted snapshot yet.
    pub(crate) fn is_new(&self) -> bool {
        !self.accepted.exists()
    }

    /// The pictures the accepted snapshot may have: `<name>.svg` or `<name>.md`.
    fn pictures(&self) -> [PathBuf; 2] {
        ["svg", "md"].map(|e| self.accepted.with_extension(e))
    }

    /// The picture of the pending snapshot (`<name>.svg.new` or `<name>.md.new`) and that of the
    /// accepted one it replaces.
    fn pending_pictures(&self) -> [(PathBuf, PathBuf); 2] {
        ["svg", "md"].map(|e| {
            let new = self.accepted.with_extension(format!("{e}.new"));
            (new, self.accepted.with_extension(e))
        })
    }

    /// The pictures of the differences there may be while pending: `<name>.diff.svg` or
    /// `<name>.diff.html`.
    pub(crate) fn diff_pictures(&self) -> [PathBuf; 2] {
        ["svg", "html"].map(|e| self.accepted.with_extension(format!("diff.{e}")))
    }

    /// The file that says how the test shows it (`<name>.review`), while pending.
    fn review(&self) -> PathBuf {
        self.accepted.with_extension("review")
    }

    /// How to show the recordings: as the test does, if it left a file for this version of wavesnap,
    /// else as curves of all signals.
    pub(crate) fn shown_as(&self, old: Option<Recording>, new: Recording) -> Shown {
        let file = fs::read_to_string(self.review()).ok();
        let review = (file.as_ref()).and_then(|text| review::read(text, old.as_ref(), &new));
        match review {
            Some(Review { view, old, new }) => Shown {
                view,
                old,
                new,
                note: None,
            },
            None => Shown {
                view: View::default(),
                old,
                new,
                note: file.map(|_| NOT_AS_IN_TEST),
            },
        }
    }

    /// Replaces the accepted snapshot and its picture with the pending ones; removes that of the
    /// differences. Only valid snapshots are accepted, and with `seen` only that file content.
    ///
    /// The `.wave.new` file is moved last: whatever fails before leaves the snapshot pending.
    pub(crate) fn accept(&self, seen: Option<&str>) -> Result<(), Problem> {
        let text = fs::read_to_string(&self.new)?;
        if seen.is_some_and(|seen| seen != text) {
            return Err(Problem::Changed);
        }
        parse(&text, &self.shown_new()).map_err(Problem::Invalid)?;
        for picture in self.diff_pictures() {
            remove_if_exists(&picture).map_err(Problem::Io)?;
        }
        remove_if_exists(&self.review()).map_err(Problem::Io)?;
        for (new, accepted) in self.pending_pictures() {
            if !new.exists() {
                continue;
            }
            fs::rename(new, &accepted).map_err(Problem::Io)?;
            // The view may be of another type now.
            for other in self.pictures().iter().filter(|p| **p != accepted) {
                if fs::read_to_string(other).is_ok_and(|text| is_document(&text)) {
                    remove_if_exists(other).map_err(Problem::Io)?;
                }
            }
        }
        Ok(fs::rename(&self.new, &self.accepted)?)
    }

    /// Deletes the pending snapshot and its pictures, the `.wave.new` file last.
    pub(crate) fn reject(&self) -> Result<(), Problem> {
        let pending = self.pending_pictures().map(|(new, _)| new);
        let review = [self.review()];
        for file in self.diff_pictures().iter().chain(&pending).chain(&review) {
            remove_if_exists(file).map_err(Problem::Io)?;
        }
        Ok(fs::remove_file(&self.new)?)
    }

    /// The pending file's name for messages.
    pub(crate) fn shown_new(&self) -> String {
        format!("{}.new", self.shown)
    }

    /// What `review` shows: path, status, source, and the drawing (the
    /// diff to the accepted snapshot, or the whole recording if it is new).
    pub(crate) fn describe(&self, opts: &TermOptions) -> Result<String, String> {
        let new = load(&self.new, &self.shown_new())?;
        let mut out = format!("{} ({})\n", self.shown, self.status());
        if let Some(source) = &new.header.source {
            writeln!(out, "source:  {source}").expect("writing to a String");
        }
        for picture in self.diff_pictures().iter().filter(|p| p.exists()) {
            let shown =
                Path::new(&self.shown).with_file_name(picture.file_name().unwrap_or_default());
            writeln!(out, "picture: {}", shown.display()).expect("writing to a String");
        }
        let old = if self.is_new() {
            None
        } else {
            Some(load(&self.accepted, &self.shown)?.recording)
        };
        let shown = self.shown_as(old, new.recording);
        if let Some(note) = shown.note {
            writeln!(out, "{note}").expect("writing to a String");
        }
        out.push('\n');
        match &shown.old {
            None => out.push_str(&terminal(&shown.new, &shown.view, opts)),
            Some(old) => {
                let diff = wavesnap::diff(old, &shown.new);
                if diff.is_empty() {
                    out.push_str("no differences to the accepted snapshot\n");
                } else {
                    out.push_str(&terminal_diff(old, &shown.new, &diff, &shown.view, opts));
                }
            }
        }
        Ok(out)
    }

    /// `new` or `changed`.
    pub(crate) fn status(&self) -> &'static str {
        if self.is_new() { "new" } else { "changed" }
    }
}

/// Recordings and how to show them, see [`Pending::shown_as`].
pub(crate) struct Shown {
    pub(crate) view: View,
    pub(crate) old: Option<Recording>,
    pub(crate) new: Recording,
    /// Why it isn't shown as in the test.
    pub(crate) note: Option<&'static str>,
}

const NOT_AS_IN_TEST: &str =
    "shown as curves of all signals: the test used another version of wavesnap, or ran again";

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Reads and parses a snapshot file; errors are ready to print (`shown` names the file).
pub(crate) fn load(path: &Path, shown: &str) -> Result<Snapshot, String> {
    parse(&read(path, shown)?, shown)
}

/// Reads a file; errors are ready to print (`shown` names the file).
pub(crate) fn read(path: &Path, shown: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("can't read `{shown}`: {e}"))
}

/// Parses a snapshot; errors are ready to print (`shown` names the file).
pub(crate) fn parse(text: &str, shown: &str) -> Result<Snapshot, String> {
    text.parse::<Snapshot>()
        .map_err(|e| e.with_path(shown).to_string())
}

/// All pending snapshots under `root`, sorted by path. Skips `target` and hidden directories.
pub(crate) fn find(root: &Path) -> io::Result<Vec<Pending>> {
    let mut found = Vec::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if entry.file_type()?.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    dirs.push(path);
                }
            } else if let Some(accepted) = name.strip_suffix(".wave.new") {
                let accepted = path.with_file_name(format!("{accepted}.wave"));
                let shown = accepted
                    .strip_prefix(root)
                    .unwrap_or(&accepted)
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                found.push(Pending {
                    new: path,
                    accepted,
                    shown,
                });
            }
        }
    }
    found.sort_by(|a, b| a.shown.cmp(&b.shown));
    Ok(found)
}

/// Those of `all` whose path contains `filter` (all if `None`). A filter that is the whole path
/// of one snapshot selects only that one, even if other paths contain it: `tests/snapshots/a.wave`
/// doesn't select `crates/b/tests/snapshots/a.wave`.
pub(crate) fn matching(all: Vec<Pending>, filter: Option<&str>) -> Vec<Pending> {
    let Some(filter) = filter else { return all };
    let exact = all.iter().any(|p| p.shown == filter);
    all.into_iter()
        .filter(|p| {
            if exact {
                p.shown == filter
            } else {
                p.shown.contains(filter)
            }
        })
        .collect()
}

/// The workspace root from `cargo locate-project --workspace`, else the current directory.
pub(crate) fn workspace_root() -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let located = Command::new(cargo)
        .args(["locate-project", "--workspace", "--message-format", "plain"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| PathBuf::from(s.trim()))
        .and_then(|manifest| manifest.parent().map(Path::to_owned));
    located
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
pub(crate) mod tests {
    use wavesnap::{Recorder, Timebase};

    use super::*;

    /// A snapshot file: a pump that is on from tick `start` of 6.
    pub(crate) fn snapshot(start: u64) -> String {
        Snapshot::new(pump(start)).to_string()
    }

    /// The review file of a test that shows these pumps as a table.
    pub(crate) fn table_review(old: Option<u64>, new: u64) -> String {
        let view = View::of(wavesnap::Table::of(["pump.on"]));
        review::write(&view, old.map(pump).as_ref(), &pump(new))
    }

    fn pump(start: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("pump.on");
        for t in 0..6 {
            rec.tick(t);
            rec.set(on, t >= start);
        }
        rec.finish()
    }

    /// A fresh directory per test, removed on drop.
    pub(crate) struct TempDir(pub(crate) PathBuf);

    impl TempDir {
        /// A fresh directory for `test`: unique per call, as tests run in parallel and
        /// several may share a name.
        pub(crate) fn new(test: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("cargo-wavesnap-{}-{test}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(crate) fn write(&self, path: &str, content: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn finds_pending_snapshots_and_skips_target_and_hidden_dirs() {
        let dir = TempDir::new("find");
        dir.write("tests/snapshots/a__x.wave.new", "");
        dir.write("tests/snapshots/a__x.wave", "");
        dir.write("crates/b/tests/snapshots/b__y.wave.new", "");
        dir.write("target/debug/c__z.wave.new", "");
        dir.write(".git/d.wave.new", "");
        dir.write("tests/snapshots/a__accepted_only.wave", "");

        let found = find(&dir.0).unwrap();
        let shown: Vec<_> = found
            .iter()
            .map(|p| (p.shown.as_str(), p.status()))
            .collect();
        assert_eq!(
            shown,
            [
                ("crates/b/tests/snapshots/b__y.wave", "new"),
                ("tests/snapshots/a__x.wave", "changed"),
            ]
        );
        let only_a = matching(found, Some("a__"));
        assert_eq!(only_a.len(), 1);
    }

    #[test]
    fn a_whole_path_selects_only_that_snapshot() {
        let dir = TempDir::new("exact");
        dir.write("s/a.wave.new", "");
        dir.write("crates/b/s/a.wave.new", "");
        let found = find(&dir.0).unwrap();
        let selected = |filter| {
            matching(found.clone(), Some(filter))
                .into_iter()
                .map(|p| p.shown)
                .collect::<Vec<_>>()
        };
        assert_eq!(selected("s/a.wave"), ["s/a.wave"]);
        assert_eq!(selected("a.wave"), ["crates/b/s/a.wave", "s/a.wave"]);
    }

    #[test]
    fn images_move_with_the_snapshot() {
        let dir = TempDir::new("images");
        dir.write("s/a.wave.new", &snapshot(1));
        dir.write("s/a.svg.new", "image a");
        dir.write("s/a.diff.svg", "diff a");
        dir.write("s/b.wave.new", "new b");
        dir.write("s/b.svg.new", "image b");
        dir.write("s/b.diff.svg", "diff b");
        let found = find(&dir.0).unwrap();
        assert_eq!(found.len(), 2, "images are not pending snapshots");
        found[0].accept(None).unwrap();
        found[1].reject().unwrap();
        let mut files: Vec<_> = fs::read_dir(dir.0.join("s"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        assert_eq!(files, ["a.svg", "a.wave"]);
        assert_eq!(
            fs::read_to_string(dir.0.join("s/a.svg")).unwrap(),
            "image a"
        );
    }

    #[test]
    fn accept_and_reject() {
        let dir = TempDir::new("accept");
        dir.write("s/a.wave.new", &snapshot(3));
        dir.write("s/a.wave", &snapshot(2));
        dir.write("s/b.wave.new", "new b");
        let found = find(&dir.0).unwrap();
        found[0].accept(Some(&snapshot(3))).unwrap();
        found[1].reject().unwrap();
        assert_eq!(
            fs::read_to_string(dir.0.join("s/a.wave")).unwrap(),
            snapshot(3)
        );
        assert!(!dir.0.join("s/b.wave").exists() && !dir.0.join("s/b.wave.new").exists());
        assert_eq!(find(&dir.0).unwrap(), []);
    }

    #[test]
    fn only_valid_and_seen_content_is_accepted() {
        let dir = TempDir::new("refuse");
        dir.write("s/a.wave", &snapshot(2));
        dir.write("s/a.wave.new", "garbage\n");
        let a = find(&dir.0).unwrap().remove(0);
        assert!(matches!(a.accept(None), Err(Problem::Invalid(_))));
        dir.write("s/a.wave.new", &snapshot(4));
        let seen = snapshot(3);
        assert!(matches!(a.accept(Some(&seen)), Err(Problem::Changed)));
        let accepted = || fs::read_to_string(dir.0.join("s/a.wave")).unwrap();
        assert_eq!(accepted(), snapshot(2), "untouched");

        a.accept(Some(&snapshot(4))).unwrap();
        assert_eq!(accepted(), snapshot(4));
        assert!(matches!(a.accept(None), Err(Problem::Gone)));
        assert!(matches!(a.reject(), Err(Problem::Gone)));
    }

    #[test]
    fn snapshots_are_described_as_in_the_test() {
        let dir = TempDir::new("describe");
        dir.write("s/a.wave", &snapshot(2));
        dir.write("s/a.wave.new", &snapshot(3));
        dir.write("s/a.review", &table_review(Some(2), 3));
        let a = find(&dir.0).unwrap().remove(0);
        let describe = || a.describe(&TermOptions::default()).unwrap();
        assert!(describe().contains("2 ticks → 3 ticks"), "{}", describe());
        assert!(!describe().contains("another version"));
        // It belongs to other recordings: the test ran again in the meantime.
        dir.write("s/a.wave.new", &snapshot(4));
        let text = describe();
        assert!(
            text.contains("another version of wavesnap, or ran again"),
            "{text}"
        );
        assert!(text.contains("pump.on: differs ticks 2–3"), "{text}");
        a.reject().unwrap();
        assert!(!dir.0.join("s/a.review").exists());
    }

    #[test]
    fn a_picture_of_another_type_replaces_the_old_one() {
        let dir = TempDir::new("types");
        let (curves, table) = (View::default(), View::of(wavesnap::Table::of(["pump.on"])));
        let recording = snapshot(1).parse::<Snapshot>().unwrap().recording;
        let ours = |view| wavesnap::render::document(&recording, view).text;
        for name in ["a", "b", "c"] {
            dir.write(&format!("s/{name}.wave.new"), &snapshot(1));
            dir.write(&format!("s/{name}.diff.html"), "differences");
            dir.write(&format!("s/{name}.review"), "how to show it");
        }
        dir.write("s/a.md.new", &ours(&table));
        dir.write("s/a.svg", &ours(&curves));
        dir.write("s/b.svg.new", &ours(&curves));
        dir.write("s/b.md", "# My notes about b");
        dir.write("s/c.md.new", &ours(&table));
        let found = find(&dir.0).unwrap();
        found[0].accept(None).unwrap();
        found[1].accept(None).unwrap();
        found[2].reject().unwrap();
        let mut files: Vec<_> = fs::read_dir(dir.0.join("s"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        assert_eq!(files, ["a.md", "a.wave", "b.md", "b.svg", "b.wave"]);
    }

    #[test]
    fn a_failed_accept_can_be_retried() {
        let dir = TempDir::new("retry");
        dir.write("s/a.wave.new", &snapshot(1));
        dir.write("s/a.svg.new", "image");
        dir.write("s/a.svg/in-the-way", "");
        let a = find(&dir.0).unwrap().remove(0);
        assert!(matches!(a.accept(None), Err(Problem::Io(_))));
        assert_eq!(find(&dir.0).unwrap().len(), 1, "still pending");
        fs::remove_dir_all(dir.0.join("s/a.svg")).unwrap();
        a.accept(None).unwrap();
        assert!(dir.0.join("s/a.wave").exists() && dir.0.join("s/a.svg").is_file());
    }
}
