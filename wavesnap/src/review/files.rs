//! What the pictures next to a recording are called. `startup.wave` has `startup.svg` or `startup.md`, and if its view has
//! [several](crate::View::also), such as `telegrams`, also `startup.telegrams.svg`.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::render::{Document, is_document};
use crate::view::is_picture_name;

/// Which pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pictures {
    /// Of the accepted recording.
    Accepted,
    /// Of the new one that waits for a review.
    Pending,
    /// Of the differences between both.
    Differences,
}

impl Pictures {
    fn endings(self) -> &'static [&'static str] {
        match self {
            Self::Accepted => &["svg", "md"],
            Self::Pending => &["svg.new", "md.new"],
            Self::Differences => &["diff.svg"],
        }
    }
}

/// What the names of all files next to a recording start with. Those of an `.agree` file keep this ending.
fn start_of(recording: &Path) -> &OsStr {
    let is_agree = recording.extension().is_some_and(|e| e == "agree");
    let name = if is_agree {
        recording.file_name()
    } else {
        recording.file_stem()
    };
    name.unwrap_or_default()
}

/// The file of a picture. `name`: that of [`View::also`](crate::View::also).
#[must_use]
pub fn picture_file(recording: &Path, name: Option<&str>, ending: &str) -> PathBuf {
    let mut file = start_of(recording).to_owned();
    for part in name.into_iter().chain([ending]) {
        file.push(".");
        file.push(part);
    }
    recording.with_file_name(file)
}

/// The pictures that are there for a recording, whatever the view of the test has now. The first one has no name, the others
/// follow in the order of their names.
///
/// # Errors
/// If the directory can't be read. That it doesn't exist is no error.
pub fn pictures_of(
    recording: &Path,
    which: Pictures,
) -> io::Result<Vec<(Option<String>, PathBuf)>> {
    let dir = match recording.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let start = start_of(recording).to_string_lossy();
    let mut found = Vec::new();
    for entry in entries {
        let file = entry?.file_name();
        let file = file.to_string_lossy();
        let Some(rest) = (file.strip_prefix(&*start)).and_then(|rest| rest.strip_prefix('.'))
        else {
            continue;
        };
        for ending in which.endings() {
            let name = match rest.strip_suffix(ending) {
                Some("") => None,
                Some(name) => match name.strip_suffix('.').filter(|name| is_picture_name(name)) {
                    Some(name) => Some(name.to_owned()),
                    None => continue,
                },
                None => continue,
            };
            found.push((name, recording.with_file_name(&*file)));
        }
    }
    found.sort();
    Ok(found)
}

/// Removes the accepted pictures that aren't in `kept`: the view has other ones now. What someone else wrote stays.
///
/// # Errors
/// If a file can't be removed.
pub fn remove_old_pictures(recording: &Path, kept: &[PathBuf]) -> io::Result<()> {
    for (_, file) in pictures_of(recording, Pictures::Accepted)? {
        if !kept.contains(&file) && fs::read_to_string(&file).is_ok_and(|text| is_document(&text)) {
            remove_file(&file)?;
        }
    }
    Ok(())
}

/// Removes a file, if it is there.
///
/// # Errors
/// If that isn't possible.
pub fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Writes the pictures of an accepted recording, unless they are there already, and removes old ones.
pub(crate) fn write_pictures(
    recording: &Path,
    pictures: &[(Option<&str>, Document)],
    write: impl Fn(&Path, &str),
) -> io::Result<()> {
    let mut written = Vec::new();
    for (name, picture) in pictures {
        let path = picture_file(recording, *name, picture.extension);
        if fs::read_to_string(&path).ok().as_deref() != Some(&picture.text) {
            write(&path, &picture.text);
        }
        written.push(path);
    }
    remove_old_pictures(recording, &written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::tests::TempDir;

    #[test]
    fn pictures_are_found_by_their_names() {
        let dir = TempDir::new("pictures");
        let files = [
            "a__x.wave",
            "a__x.svg",
            "a__x.telegrams.svg",
            "a__x.telegrams.svg.new",
            "a__x.telegrams.diff.svg",
            "a__x.diff.svg",
            "a__x.md.new",
            "a__x.agree",
            "a__x.agree.svg",
            "a__x.agree.b.md",
            "a__x.agree.diff.svg",
            "a__x.agree.b.diff.svg",
            "a__x.not ours.svg",
            "a__xy.svg",
        ];
        for file in files {
            fs::write(dir.0.join(file), "").unwrap();
        }
        let found = |recording: &str, which| {
            let found = pictures_of(&dir.0.join(recording), which).unwrap();
            let name = |path: &PathBuf| path.file_name().unwrap().to_str().unwrap().to_owned();
            (found.iter())
                .map(|(picture, path)| (picture.clone().unwrap_or_default(), name(path)))
                .collect::<Vec<_>>()
        };
        let all = |all: &[(&str, &str)]| -> Vec<(String, String)> {
            let owned = all.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned()));
            owned.collect()
        };
        let telegrams = "telegrams";
        assert_eq!(
            found("a__x.wave", Pictures::Accepted),
            all(&[("", "a__x.svg"), (telegrams, "a__x.telegrams.svg")])
        );
        assert_eq!(
            found("a__x.wave", Pictures::Pending),
            all(&[("", "a__x.md.new"), (telegrams, "a__x.telegrams.svg.new")])
        );
        assert_eq!(
            found("a__x.wave", Pictures::Differences),
            all(&[
                ("", "a__x.diff.svg"),
                (telegrams, "a__x.telegrams.diff.svg")
            ])
        );
        assert_eq!(
            found("a__x.agree", Pictures::Accepted),
            all(&[("", "a__x.agree.svg"), ("b", "a__x.agree.b.md")])
        );
        assert_eq!(
            found("a__x.agree", Pictures::Differences),
            all(&[("", "a__x.agree.diff.svg"), ("b", "a__x.agree.b.diff.svg")])
        );
        let nowhere = dir.0.join("nowhere/a.wave");
        assert_eq!(pictures_of(&nowhere, Pictures::Accepted).unwrap(), []);
    }
}
