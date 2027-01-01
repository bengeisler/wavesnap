//! `--base <REV>`: compares with the snapshots of another state of the project instead of the accepted ones.
//!
//! What is on the branch `main` has been approved by someone. What a branch has accepted hasn't, above all if
//! an agent wrote it. So the tests run once more against the snapshots where the branch started. They get
//! these in a directory of their own and write everything next to them ([`wavesnap::assert_snapshot`] has no
//! other effect then), so the project isn't touched, and reviewing works as for any pending snapshot.
//!
//! In addition, it tells what is checked less than before, as the tests pass then: larger tolerances,
//! signals that are gone, and snapshots that no test uses any more.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use wavesnap::Recording;
use wavesnap::format::Snapshot;
use wavesnap::review::{agrees_with, checks_less, pair_checks_less};

use crate::pending::{Compared, Pending, find_files as find, load};

/// The new snapshots compared with those of the base.
pub(crate) struct Comparison {
    /// `main (c070514)`.
    pub(crate) base: String,
    /// The commit of the base, and what is compared with it: a commit, or `working tree` if not everything is
    /// committed.
    pub(crate) from: String,
    pub(crate) to: String,
    /// What is worth a look: first what is checked less, then what changed, then what is new.
    pub(crate) pending: Vec<Pending>,
    /// Old and new name of snapshots that are only called differently.
    pub(crate) renamed: Vec<(String, String)>,
    /// How many are the same.
    pub(crate) same: usize,
    /// Some tests failed for other reasons. They may not have come to all snapshots.
    pub(crate) tests_failed: bool,
}

impl Comparison {
    /// Those that are checked less than before.
    pub(crate) fn less(&self) -> impl Iterator<Item = &Pending> {
        self.pending.iter().filter(|p| !p.checks_less().is_empty())
    }

    /// `compared with main (c070514): 2 changed, 1 unchecked, 14 the same`, then what is checked less.
    pub(crate) fn summary(&self) -> String {
        let mut counts: Vec<String> = Vec::new();
        for status in ["unchecked", "looser", "changed", "new"] {
            let count = self.pending.iter().filter(|p| p.status() == status).count();
            if count > 0 {
                counts.push(format!("{count} {status}"));
            }
        }
        if !self.renamed.is_empty() {
            counts.push(format!("{} renamed", self.renamed.len()));
        }
        counts.push(format!("{} the same", self.same));
        let mut out = format!("compared with {}: {}\n", self.base, counts.join(", "));
        for (old, new) in &self.renamed {
            let _ = writeln!(out, "renamed: {old} -> {new}");
        }
        if self.tests_failed {
            out.push_str("some tests failed, so snapshots may be missing here\n");
        }
        if self.less().next().is_some() {
            out.push_str("checked less than before:\n");
        }
        for pending in self.less() {
            let _ = writeln!(out, "  {}", pending.shown);
            for line in pending.checks_less() {
                let _ = writeln!(out, "    {line}");
            }
        }
        out
    }
}

/// Runs the tests of the project in `root` against the snapshots of `rev`, or rather of the commit where this
/// branch started from it. `args` are for `cargo test`.
pub(crate) fn compare(root: &Path, rev: &str, args: &[String]) -> Result<Comparison, String> {
    let commit = git(root, ["merge-base", rev, "HEAD"]).map_err(|e| {
        format!("can't find where this branch started from `{rev}`: {e}\nIn CI, fetch the whole history.")
    })?;
    let commit = commit.trim();
    let dir = root.join("target/wavesnap/base");
    let fails = |e: std::io::Error| format!("can't write `{}`: {e}", dir.display());
    match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(fails(e)),
        _ => {}
    }
    fs::create_dir_all(&dir).map_err(fails)?;
    extract(root, commit, &dir)?;
    let is_ok = test(root, &dir, args)?;
    let short = git(root, ["rev-parse", "--short", commit])?;
    let mut comparison = evaluate(&dir, format!("{rev} ({})", short.trim()), !is_ok)?;
    short.trim().clone_into(&mut comparison.from);
    let is_committed = git(root, ["status", "--porcelain"])?.trim().is_empty();
    comparison.to = if is_committed {
        git(root, ["rev-parse", "--short", "HEAD"])?
            .trim()
            .to_owned()
    } else {
        "working tree".to_owned()
    };
    let is_checked = |p: &Pending| p.status() != "unchecked";
    if !is_ok && comparison.same == 0 && !comparison.pending.iter().any(is_checked) {
        return Err("the tests didn't run".to_owned());
    }
    Ok(comparison)
}

fn git<const N: usize>(root: &Path, args: [&str; N]) -> Result<String, String> {
    let bytes = git_bytes(root, &args)?;
    String::from_utf8(bytes).map_err(|_| "git wrote something that isn't UTF-8".to_owned())
}

fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git").arg("-C").arg(root).args(args).output();
    let output = output.map_err(|e| format!("can't run git: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Writes all snapshots of a commit into `dir`, with their pictures: only these show how a test that is gone
/// showed them.
fn extract(root: &Path, commit: &str, dir: &Path) -> Result<(), String> {
    // Paths are relative to `root`, and only those in it.
    let files = git(root, ["ls-tree", "-r", "-z", "--name-only", commit])?;
    for file in files
        .split('\0')
        .filter(|file| is_snapshot(Path::new(file)))
    {
        let content = git_bytes(root, &["show", &format!("{commit}:./{file}")])?;
        let path = dir.join(file);
        let written = fs::create_dir_all(path.parent().unwrap_or(dir))
            .and_then(|()| fs::write(&path, content));
        written.map_err(|e| format!("can't write `{}`: {e}", path.display()))?;
    }
    Ok(())
}

/// What tests keep in `snapshots/`, also that of two recordings that should agree. Other `.wave` files don't belong to a test.
fn is_snapshot(file: &Path) -> bool {
    let extension = file.extension().and_then(OsStr::to_str);
    let dir = file.parent().and_then(Path::file_name);
    matches!(extension, Some("wave" | "agree" | "svg" | "md"))
        && dir == Some(OsStr::new("snapshots"))
}

/// Returns whether all tests passed. What they write goes to stderr, as stdout is for the result.
fn test(root: &Path, dir: &Path, args: &[String]) -> Result<bool, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let real = |path: &Path| {
        path.canonicalize()
            .map_err(|e| format!("can't find `{}`: {e}", path.display()))
    };
    let status = Command::new(cargo)
        .current_dir(root)
        .args(["test", "--workspace", "--no-fail-fast", "--quiet"])
        .args(args)
        .env("WAVESNAP_BASE", real(dir)?)
        .env("WAVESNAP_BASE_ROOT", real(root)?)
        .stdout(Stdio::from(std::io::stderr()))
        .status();
    let status = status.map_err(|e| format!("can't run cargo: {e}"))?;
    Ok(status.success())
}

/// What is different about a snapshot that waits for a review. For two recordings that should agree, `before` and `now` only
/// have the signals and their tolerances.
fn compared(p: &Pending, before: &Recording, now: &Recording) -> Result<Compared, String> {
    if p.is_pair() {
        let pair = p.pair()?;
        let less = pair_checks_less(&pair, before, now);
        return Ok(Compared {
            is_same: agrees_with(&pair, now),
            // Otherwise, its tolerances are those of the test.
            is_strict: !less.is_empty(),
            less,
            is_unchecked: false,
        });
    }
    Ok(Compared {
        less: checks_less(before, now),
        is_same: wavesnap::diff(before, now).is_empty(),
        is_strict: load(&p.new, &p.shown)?.recording != *now,
        is_unchecked: false,
    })
}

/// What the tests left in `dir`.
fn evaluate(dir: &Path, base: String, tests_failed: bool) -> Result<Comparison, String> {
    // Snapshots, and two recordings that should agree.
    let search = |extension: &str| {
        let all = [".wave", ".agree"].map(|kind| find(dir, &format!("{kind}{extension}")));
        let all: Result<Vec<_>, _> = all.into_iter().collect();
        all.map(|all| all.concat())
            .map_err(|e| format!("can't search `{}`: {e}", dir.display()))
    };
    let mut pending: BTreeMap<String, Pending> = search(".new")?
        .into_iter()
        .map(|p| (p.shown.clone(), p))
        .collect();
    let checked = search(".checked")?;
    let mut new: BTreeMap<String, Snapshot> = BTreeMap::new();
    for p in &checked {
        new.insert(p.shown.clone(), load(&p.new, &p.shown)?);
    }
    let mut renamed = Vec::new();
    let mut same = 0;
    for mut old in search("")? {
        let before = load(&old.accepted, &old.shown).ok();
        if let (None, Some(p)) = (&before, pending.get_mut(&old.shown)) {
            // Someone has to look at the new one as a whole. What is shown says why.
            p.compared = Some(Compared {
                less: vec!["not compared, as the old snapshot can't be read".to_owned()],
                ..Compared::default()
            });
            continue;
        }
        if let (Some(before), Some(now)) = (&before, new.get(&old.shown)) {
            match pending.get_mut(&old.shown) {
                Some(p) => p.compared = Some(compared(p, &before.recording, &now.recording)?),
                None => same += 1,
            }
            continue;
        }
        let is_it = |(name, now): &(&String, &Snapshot)| {
            !old.is_pair()
                && pending.get(*name).is_some_and(Pending::is_new)
                && before.as_ref().is_some_and(|before| {
                    wavesnap::diff(&before.recording, &now.recording).is_empty()
                        && checks_less(&before.recording, &now.recording).is_empty()
                })
        };
        if let Some((name, _)) = new.iter().find(is_it) {
            let name = name.clone();
            pending.remove(&name);
            renamed.push((old.shown, name));
            continue;
        }
        let source = before.and_then(|before| before.header.source);
        let source = source.map_or_else(String::new, |source| format!(" (was {source})"));
        let why = if tests_failed {
            "no test came to this snapshot: it is gone, or failed before"
        } else {
            "no test checks this snapshot any more"
        };
        old.compared = Some(Compared {
            less: vec![format!("{why}{source}")],
            is_unchecked: true,
            ..Compared::default()
        });
        old.new.clone_from(&old.accepted);
        pending.insert(old.shown.clone(), old);
    }
    let mut pending: Vec<Pending> = pending.into_values().collect();
    for p in &mut pending {
        p.compared.get_or_insert_default();
    }
    let order = |p: &Pending| {
        (
            p.checks_less().is_empty(),
            p.status() == "new",
            p.shown.clone(),
        )
    };
    pending.sort_by_key(order);
    Ok(Comparison {
        base,
        from: String::new(),
        to: String::new(),
        pending,
        renamed,
        same,
        tests_failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pending::tests::{TempDir, snapshot};

    /// Nothing gets lost: a snapshot that can't be read is listed, with a test or without.
    #[test]
    fn unreadable_snapshots() {
        let dir = TempDir::new("unreadable");
        dir.write("s/a.wave", "wavesnap from long ago");
        dir.write("s/a.wave.new", &snapshot(2));
        dir.write("s/a.wave.checked", &snapshot(2));
        dir.write("s/b.wave", "wavesnap from long ago");
        dir.write("s/c.wave", &snapshot(2));
        dir.write("s/c.wave.checked", &snapshot(2));
        let comparison = evaluate(&dir.0, "main (123)".to_owned(), false).unwrap();
        assert_eq!(
            comparison.summary(),
            "compared with main (123): 1 unchecked, 1 changed, 1 the same\n\
             checked less than before:\n\
             \x20 s/a.wave\n\
             \x20   not compared, as the old snapshot can't be read\n\
             \x20 s/b.wave\n\
             \x20   no test checks this snapshot any more\n"
        );
    }

    #[test]
    fn only_snapshots_of_tests() {
        let is = |file: &str| is_snapshot(Path::new(file));
        assert!(is("tests/snapshots/a.wave") && is("tests/snapshots/a.svg"));
        assert!(is("snapshots/a.md"));
        assert!(!is("tests/a.wave") && !is("tests/snapshots/a.snap") && !is("README.md"));
    }
}
