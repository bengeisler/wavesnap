//! Pending snapshots: `*.wave.new` files written by failing tests, waiting for review.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use wavesnap::format::Snapshot;
use wavesnap::render::{TermOptions, terminal, terminal_diff};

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

    /// The image next to the accepted snapshot (`<name>.svg`).
    fn image(&self) -> PathBuf {
        self.accepted.with_extension("svg")
    }

    /// The image of the pending snapshot (`<name>.svg.new`).
    fn pending_image(&self) -> PathBuf {
        self.accepted.with_extension("svg.new")
    }

    /// The image of the differences (`<name>.diff.svg`), while pending.
    pub(crate) fn diff_image(&self) -> PathBuf {
        self.accepted.with_extension("diff.svg")
    }

    /// Replaces the accepted snapshot and its image with the pending ones; removes the diff
    /// image.
    pub(crate) fn accept(&self) -> io::Result<()> {
        fs::rename(&self.new, &self.accepted)?;
        if self.pending_image().exists() {
            fs::rename(self.pending_image(), self.image())?;
        }
        remove_if_exists(&self.diff_image())
    }

    /// Deletes the pending snapshot and its images.
    pub(crate) fn reject(&self) -> io::Result<()> {
        fs::remove_file(&self.new)?;
        remove_if_exists(&self.pending_image())?;
        remove_if_exists(&self.diff_image())
    }

    /// What `review` shows: path, status, source, and the drawing (the
    /// diff to the accepted snapshot, or the whole waveform if it is new).
    pub(crate) fn describe(&self, opts: &TermOptions) -> Result<String, String> {
        let new = load(&self.new, &format!("{}.new", self.shown))?;
        let mut out = format!("{} ({})\n", self.shown, self.status());
        if let Some(source) = &new.header.source {
            writeln!(out, "source: {source}").expect("writing to a String");
        }
        let diff_image = self.diff_image();
        if diff_image.exists() {
            let shown = self.shown.trim_end_matches(".wave");
            writeln!(out, "image:  {shown}.diff.svg").expect("writing to a String");
        }
        out.push('\n');
        if self.is_new() {
            out.push_str(&terminal(&new.waveform, opts));
        } else {
            let old = load(&self.accepted, &self.shown)?;
            let diff = wavesnap::diff(&old.waveform, &new.waveform);
            if diff.is_empty() {
                out.push_str("no differences to the accepted snapshot\n");
            } else {
                out.push_str(&terminal_diff(&old.waveform, &new.waveform, &diff, opts));
            }
        }
        Ok(out)
    }

    /// `new` or `changed`.
    pub(crate) fn status(&self) -> &'static str {
        if self.is_new() { "new" } else { "changed" }
    }
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Reads and parses a snapshot file; errors are ready to print (`shown` names the file).
pub(crate) fn load(path: &Path, shown: &str) -> Result<Snapshot, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("can't read `{shown}`: {e}"))?;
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
    use super::*;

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
        dir.write("s/a.wave.new", "new a");
        dir.write("s/a.svg.new", "image a");
        dir.write("s/a.diff.svg", "diff a");
        dir.write("s/b.wave.new", "new b");
        dir.write("s/b.svg.new", "image b");
        dir.write("s/b.diff.svg", "diff b");
        let found = find(&dir.0).unwrap();
        assert_eq!(found.len(), 2, "images are not pending snapshots");
        found[0].accept().unwrap();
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
        dir.write("s/a.wave.new", "new a");
        dir.write("s/a.wave", "old a");
        dir.write("s/b.wave.new", "new b");
        let found = find(&dir.0).unwrap();
        found[0].accept().unwrap();
        found[1].reject().unwrap();
        assert_eq!(fs::read_to_string(dir.0.join("s/a.wave")).unwrap(), "new a");
        assert!(!dir.0.join("s/b.wave").exists() && !dir.0.join("s/b.wave.new").exists());
        assert_eq!(find(&dir.0).unwrap(), []);
    }
}
