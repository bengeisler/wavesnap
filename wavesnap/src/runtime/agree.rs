//! [`assert_agree`]: compares two recordings with each other.

use std::fmt::Write as _;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::{fs, io};

use super::{Base, SnapshotFiles, UpdateMode, fail, pending_of, remove, source_of, write};
use crate::diff::{Diff, diff};
use crate::format::Snapshot;
use crate::recording::Recording;
use crate::render::{self, TermOptions, terminal_diff};
use crate::review;
use crate::signal::{SignalDecl, Tolerance};
use crate::time::Tick;
use crate::view::View;

/// Compares two recordings with each other, and fails the test if they don't agree.
///
/// A snapshot test compares a recording with an accepted one. Here, the test has both, for example the measurement of a
/// machine and its simulation, or an old and a new controller. You give each one a name for the picture.
///
/// This tank runs empty. Its level has been measured about every three seconds, and is compared with a simulation:
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Recorder, Recording, Timebase, View, assert_agree};
///
/// /// Each row has the time in seconds and the level in liters.
/// fn record(rows: &[(f64, f64)]) -> Recording {
///     let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
///     rec.sample_rows(rows, |row| Duration::from_secs_f64(row.0), |s, row| {
///         s.field("level", row.1).prec(1).unit("l").tolerance(4.0);
///     });
///     rec.finish()
/// }
///
/// let measured = [
///     (0.0, 100.9), (3.1, 84.2), (6.0, 73.5), (9.2, 58.4), (12.1, 49.3), (15.0, 38.2),
///     (18.2, 30.8), (21.1, 21.9), (24.0, 17.1), (27.1, 9.8), (30.0, 6.6),
/// ];
/// // It is empty after 40 s.
/// let level = |t: f64| 100.0 * (1.0 - t / 40.0).powi(2);
/// let simulated: Vec<(f64, f64)> = (0..=30).map(f64::from).map(|t| (t, level(t))).collect();
///
/// assert_agree(
///     "tank",
///     ("measured", &record(&measured)),
///     ("simulated", &record(&simulated)),
///     &View::default(),
/// );
/// ```
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/doc__tank.agree.svg"))]
///
/// Both curves are gray where they agree, which means that they differ by at most the tolerance. Where they don't agree, each
/// one has its own color, and the background is yellow. This is a simulation that takes 45 s:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("../snapshots/diff__tank.svg"))]
///
/// # The first one is the expected one
///
/// If one of them is the reference, such as the real machine, it comes first:
///
/// - The tolerance lies around its values.
/// - The second one needs all of its signals. What only the second one has isn't compared, and is listed below the picture.
///   This also applies to the fields of messages, and to messages and log entries if the first one has none at all.
///
/// Everything else is compared as described at [`diff()`](crate::diff()).
///
/// # The tolerance
///
/// The values are never exactly the same, so you need a [tolerance](crate::Recorder::tolerance), and for a measurement also
/// one of the [time](crate::Recorder::time_tolerance). It doesn't matter in which recording you set it. If both have one, it
/// has to be the same.
///
/// # The start
///
/// Two systems never start at exactly the same time. Let both recordings start when the same thing happens, with a
/// [trigger](crate::Recorder::trigger).
///
/// # Files
///
/// Here, nothing can be accepted: if the test fails, one of the two systems has to change, or the tolerance. So
/// `WAVESNAP_UPDATE=always` doesn't make it pass, and `cargo wavesnap review` only shows it.
///
/// Commit the first two of these files. They are in the folder `snapshots` next to the test, here for `"tank"` in
/// `tests/plant.rs`:
///
/// | File in `tests/snapshots` | |
/// |---|---|
/// | `plant__tank.agree` | the signals and their tolerances, so that a pull request shows if they change |
/// | `plant__tank.agree.svg` or `.md` | the picture from the last time when they agreed |
/// | `plant__tank.agree.diff.svg` or `.html` | the picture if the test fails |
/// | `plant__tank.agree.new` | the same for `cargo wavesnap` |
///
/// # Panics
/// - If the recordings don't agree, or if the first one is empty.
/// - If both have a tolerance of the same signal or of the time, but not the same one.
/// - If the two names are the same, or if one is empty, longer than 40 characters, or contains control characters.
/// - For the reasons listed at [`check_snapshot`](crate::check_snapshot).
#[track_caller]
pub fn assert_agree(
    name: &str,
    expected: (&str, &Recording),
    actual: (&str, &Recording),
    view: &View,
) {
    let caller = Location::caller();
    let files = AgreeFiles::of(&SnapshotFiles::for_caller(caller.file(), name));
    let source = source_of(caller.file(), caller.line());
    let pair = Pair::new(name, expected, actual, view);
    if let Some(base) = Base::from_env() {
        let snapshot = SnapshotFiles::for_caller(caller.file(), name);
        if let Some(files) = base.files(&snapshot) {
            pair.check_against(&AgreeFiles::of(&files), &source);
        }
        return;
    }
    let report = pair.check(&files, &source, UpdateMode::from_env());
    assert!(report.is_none(), "{}", report.unwrap_or_default());
}

/// The picture that [`assert_agree`](crate::assert_agree) makes of two recordings, for example for your documentation. The first
/// one says how it should be.
///
/// ```
/// use wavesnap::render::document_pair;
/// use wavesnap::{Recorder, Recording, Timebase, View};
///
/// fn step(delay: u64) -> Recording {
///     let mut rec = Recorder::new(Timebase::ticks());
///     let speed = rec.int::<u16>("speed");
///     for t in 0..20 {
///         rec.tick(t);
///         rec.set(speed, if t < delay { 0 } else { 100 });
///     }
///     rec.finish()
/// }
///
/// let (simulated, measured) = (step(5), step(8));
/// let picture = document_pair(("simulated", &simulated), ("measured", &measured), &View::default());
/// assert_eq!(picture.extension, "svg");
/// assert!(picture.text.contains(">simulated</text>"));
/// ```
///
/// # Panics
/// For the same reasons as `assert_agree`, but not if the recordings don't agree.
#[must_use]
#[track_caller]
pub fn document_pair(
    expected: (&str, &Recording),
    actual: (&str, &Recording),
    view: &View,
) -> render::Document {
    let pair = Pair::new("picture", expected, actual, view);
    render::document_diff(pair.expected, &pair.actual, &pair.diff, &pair.view)
}

/// It is next to the plots, so it can't be a sentence.
const MAX_NAME: usize = 40;

/// Two recordings that should agree, ready to be compared.
struct Pair<'a> {
    name: &'a str,
    names: [&'a str; 2],
    expected: &'a Recording,
    /// Only with what `expected` has as well, and with the tolerances of both.
    actual: Recording,
    diff: Diff,
    view: View,
}

impl<'a> Pair<'a> {
    #[track_caller]
    fn new(
        name: &'a str,
        (first, expected): (&'a str, &'a Recording),
        (second, actual): (&'a str, &'a Recording),
        view: &View,
    ) -> Self {
        let names = [first, second];
        for side in names {
            let is_valid = !side.trim().is_empty() && !side.contains(char::is_control);
            assert!(is_valid, "wavesnap: a recording can't be called {side:?}");
            assert!(
                side.chars().count() <= MAX_NAME,
                "wavesnap: the name {side:?} is too long, it can have {MAX_NAME} characters"
            );
        }
        assert!(
            first != second,
            "wavesnap: both recordings of `{name}` are called `{first}`"
        );
        let is_empty = (expected.ids()).all(|id| expected.trace(id).changes().is_empty())
            && expected.messages().is_empty()
            && expected.log().is_empty();
        assert!(
            !is_empty,
            "wavesnap: `{first}` of `{name}` is empty, so there is nothing to compare"
        );
        if let Err(e) = view.check(expected) {
            panic!("wavesnap: the view of `{name}` doesn't fit: {e}");
        }
        let (common, not_compared) = actual.common_with(expected);
        let actual = common.arranged(expected.signals(), expected.fields());
        let actual = with_both_tolerances(names, expected, &actual)
            .unwrap_or_else(|e| panic!("wavesnap: `{name}` can't be compared: {e}"));
        Self {
            name,
            names,
            diff: diff(expected, &actual),
            expected,
            actual,
            view: view.clone().comparing(names, not_compared),
        }
    }

    /// The failure message, or `None` if they agree.
    fn check(&self, files: &AgreeFiles, source: &str, mode: UpdateMode) -> Option<String> {
        if self.diff.is_empty() {
            files.remove_pending();
            if mode != UpdateMode::No {
                self.write_rule(&files.rule, source);
                self.write_picture(files);
            }
            return None;
        }
        let picture = (mode != UpdateMode::No).then(|| self.write_pending(files, source));
        Some(self.report(source, picture))
    }

    fn report(&self, source: &str, picture: Option<PathBuf>) -> String {
        let [first, second] = self.names;
        let mut out = format!(
            "`{}`: {second} doesn't agree with {first} ({source})\n",
            self.name
        );
        let is_written = picture.is_some();
        if let Some(picture) = picture {
            let _ = writeln!(out, "  picture: {}", picture.display());
        }
        out.push('\n');
        // One above the other: in so few rows, one curve would cover the other one.
        let opts = TermOptions::from_env().overlay(false);
        out += &terminal_diff(self.expected, &self.actual, &self.diff, &self.view, &opts);
        if is_written {
            out += "\nlook at it with `cargo wavesnap review`\n";
        }
        out
    }

    /// What is compared, without any values.
    fn rule(&self, source: &str) -> Snapshot {
        let mut rule = Snapshot::new(self.actual.without_values());
        rule.header.source = Some(source.to_owned());
        for (key, name) in ["expected", "actual"].into_iter().zip(self.names) {
            rule.header.insert_extra(key, name).expect("a valid key");
        }
        rule
    }

    /// Only if it has changed. The line of the test alone doesn't count, as it changes with every edit above it.
    fn write_rule(&self, path: &Path, source: &str) {
        let rule = self.rule(source);
        let before = fs::read_to_string(path).ok();
        let before = before.and_then(|text| text.parse::<Snapshot>().ok());
        let is_same = before.is_some_and(|mut before| {
            before.header.source.clone_from(&rule.header.source);
            before.to_string() == rule.to_string()
        });
        if !is_same {
            write(path, &rule.to_string());
        }
    }

    fn write_picture(&self, files: &AgreeFiles) {
        let picture =
            render::document_agreeing(self.expected, &self.actual, &self.diff, &self.view);
        let path = files.picture(picture.extension);
        if fs::read_to_string(&path).ok().as_deref() != Some(&picture.text) {
            write(&path, &picture.text);
        }
        for other in ["svg", "md"] {
            let path = files.picture(other);
            let is_ours = || fs::read_to_string(&path).is_ok_and(|text| render::is_document(&text));
            if other != picture.extension && is_ours() {
                remove(&path);
            }
        }
    }

    /// Returns the picture, for messages.
    fn write_pending(&self, files: &AgreeFiles, source: &str) -> PathBuf {
        files.remove_pending();
        let text = review::write_pair(&self.view, self.expected, &self.actual, source);
        write(&pending_of(&files.rule), &text);
        let picture = render::document_diff(self.expected, &self.actual, &self.diff, &self.view);
        write(&files.diff_picture(picture.extension), &picture.text);
        files
            .shown
            .with_extension(format!("agree.diff.{}", picture.extension))
    }

    /// Compares what is checked with a [`Base`]. If it is less, it waits for a review there, with the old tolerance: with a
    /// larger one, everything looks fine.
    fn check_against(&self, files: &AgreeFiles, source: &str) {
        let rule = self.rule(source);
        write(
            &files.rule.with_extension("agree.checked"),
            &rule.to_string(),
        );
        let before = match fs::read_to_string(&files.rule) {
            Ok(text) => text.parse::<Snapshot>().ok(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => fail("read", &files.rule, &e),
        };
        let less =
            (before.as_ref()).map(|before| review::checks_less(&before.recording, &rule.recording));
        if less.is_some_and(|less| less.is_empty()) && self.diff.is_empty() {
            files.remove_pending();
            return;
        }
        let actual = match &before {
            Some(before) => review::as_strict_as(&before.recording, &self.actual),
            None => self.actual.clone(),
        };
        let strict = Pair {
            diff: diff(self.expected, &actual),
            actual,
            view: self.view.clone(),
            ..*self
        };
        strict.write_pending(files, source);
    }
}

/// `actual` with the tolerances that one of them has. The error says which one isn't the same in both.
fn with_both_tolerances(
    names: [&str; 2],
    expected: &Recording,
    actual: &Recording,
) -> Result<Recording, String> {
    let [first, second] = names;
    let time = match (expected.time_tolerance(), actual.time_tolerance()) {
        (0, ticks) | (ticks, 0) => ticks,
        (a, b) if a == b => a,
        _ => {
            return Err(format!(
                "{first} and {second} have different tolerances of the time"
            ));
        }
    };
    let find = |decl: &SignalDecl| {
        let mut all = expected.signals().iter().chain(expected.fields());
        all.find(|other| other.path == decl.path)
    };
    for decl in actual.signals().iter().chain(actual.fields()) {
        let other = find(decl).filter(|other| other.kind == decl.kind);
        let has_both = |other: &SignalDecl| !other.tolerance.is_zero() && !decl.tolerance.is_zero();
        // Those of fields change with the messages, which needn't be as many.
        let is_field = actual.fields().iter().any(|field| field.path == decl.path);
        let are_same = |a: &Tolerance, b: &Tolerance| {
            if is_field {
                a.at(Tick(0)) == b.at(Tick(0))
            } else {
                a == b
            }
        };
        if let Some(other) = other.filter(|other| has_both(other))
            && !are_same(&other.tolerance, &decl.tolerance)
        {
            let path = &decl.path;
            return Err(format!(
                "`{path}` has different tolerances in {first} and {second}"
            ));
        }
    }
    Ok(actual.with_tolerances(time, |decl| {
        let theirs = find(decl).map(|other| &other.tolerance);
        match theirs {
            Some(theirs) if decl.tolerance.is_zero() => theirs.clone(),
            _ => decl.tolerance.clone(),
        }
    }))
}

/// The files of one comparison, next to where those of a snapshot with this name would be.
struct AgreeFiles {
    /// What is compared: `<name>.agree`.
    rule: PathBuf,
    /// The same, as the test spells it.
    shown: PathBuf,
}

impl AgreeFiles {
    fn of(files: &SnapshotFiles) -> Self {
        Self {
            rule: files.accepted.with_extension("agree"),
            shown: files.accepted_shown.with_extension("agree"),
        }
    }

    fn picture(&self, extension: &str) -> PathBuf {
        self.rule.with_extension(format!("agree.{extension}"))
    }

    fn diff_picture(&self, extension: &str) -> PathBuf {
        self.rule.with_extension(format!("agree.diff.{extension}"))
    }

    /// Removes everything that only exists while the test fails.
    fn remove_pending(&self) {
        remove(&pending_of(&self.rule));
        for extension in ["svg", "html"] {
            remove(&self.diff_picture(extension));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::tests::TempDir;
    use super::*;
    use crate::{Plot, Recorder, Timebase};

    /// A level that rises by 1.0 per cycle of 10 ms from `start` on, up to 5.0 and `more`. It has a tolerance if `own` is set.
    fn tank(start: u32, more: f64, own: Option<(f64, u64)>) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let (on, level) = (rec.bool("on"), rec.real("level", 1));
        if let Some((tolerance, ticks)) = own {
            rec.tolerance(level, tolerance);
            rec.time_tolerance(Duration::from_millis(10 * ticks));
        }
        for t in 0..20 {
            rec.tick(t.into());
            rec.set(on, t >= start);
            let level_now = f64::from(t.saturating_sub(start).min(5));
            rec.set(
                level,
                if level_now >= 5.0 {
                    5.0 + more
                } else {
                    level_now
                },
            );
        }
        rec.finish()
    }

    fn pair<'a>(expected: &'a Recording, actual: &'a Recording) -> Pair<'a> {
        Pair::new(
            "startup",
            ("measured", expected),
            ("simulated", actual),
            &View::default(),
        )
    }

    fn files_in(dir: &TempDir) -> Vec<String> {
        let all = fs::read_dir(dir.0.join("snapshots")).map(|files| {
            let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<String> = names.collect();
            names.sort();
            names
        });
        all.unwrap_or_default()
    }

    #[test]
    fn from_agreeing_to_failing_and_back() {
        let dir = TempDir::new("agree");
        let files = AgreeFiles::of(&dir.files());
        let check = |actual: &Recording, mode| {
            let expected = tank(3, 0.0, Some((0.5, 1)));
            pair(&expected, actual).check(&files, "tests/pump.rs:12", mode)
        };
        let good = tank(4, 0.4, None);
        assert_eq!(check(&good, UpdateMode::No), None);
        assert_eq!(files_in(&dir), [""; 0]);
        assert_eq!(check(&good, UpdateMode::New), None);
        let committed = ["pump__startup.agree", "pump__startup.agree.svg"];
        assert_eq!(files_in(&dir), committed);
        let rule = fs::read_to_string(&files.rule).unwrap();
        assert_eq!(
            rule,
            "---\nversion: 1\nsource: tests/pump.rs:12\ntime-unit: cycle\nperiod: 10ms\n\
             expected: measured\nactual: simulated\n---\n\
             signal level real prec=1\nsignal on bool\n\nend @20\n\n\
             tolerance time 1\ntolerance signal level 0.5\n"
        );
        let picture = fs::read_to_string(files.picture("svg")).unwrap();

        // Nothing can be accepted, and the picture stays as it was when they agreed.
        let bad = tank(4, 0.6, None);
        for mode in [UpdateMode::New, UpdateMode::Always] {
            let report = check(&bad, mode).unwrap();
            assert!(
                report.starts_with(
                    "`startup`: simulated doesn't agree with measured (tests/pump.rs:12)\n  \
                     picture: tests/snapshots/pump__startup.agree.diff.svg\n"
                ),
                "{report}"
            );
            assert!(!report.contains("accept"), "{report}");
            let all = [
                committed[0],
                "pump__startup.agree.diff.svg",
                "pump__startup.agree.new",
                committed[1],
            ];
            assert_eq!(files_in(&dir), all);
        }
        assert_eq!(fs::read_to_string(files.picture("svg")).unwrap(), picture);
        assert_eq!(fs::read_to_string(&files.rule).unwrap(), rule);
        // What `cargo wavesnap` reads is the same.
        let pending = fs::read_to_string(pending_of(&files.rule)).unwrap();
        let read = review::read_pair(&pending).unwrap();
        assert_eq!(read.source, "tests/pump.rs:12");
        assert_eq!(review::names(&read.view), Some(["measured", "simulated"]));
        assert_eq!(read.expected, tank(3, 0.0, Some((0.5, 1))));
        assert_eq!(
            diff(&read.expected, &read.actual),
            pair(&tank(3, 0.0, None), &tank(4, 0.6, Some((0.5, 1)))).diff
        );

        let report = check(&bad, UpdateMode::No).unwrap();
        assert!(!report.contains("picture:") && !report.contains("cargo wavesnap"));
        assert_eq!(check(&good, UpdateMode::New), None);
        assert_eq!(files_in(&dir), committed);
    }

    /// The line of the test is in the file, but it changes with every edit above it.
    #[test]
    fn the_rule_changes_only_with_what_it_says() {
        let dir = TempDir::new("agree-rule");
        let files = AgreeFiles::of(&dir.files());
        let check = |source: &str, tolerance: f64| {
            let expected = tank(3, 0.0, Some((tolerance, 1)));
            pair(&expected, &tank(3, 0.0, None)).check(&files, source, UpdateMode::New);
            fs::read_to_string(&files.rule).unwrap()
        };
        let first = check("a.rs:1", 0.5);
        assert_eq!(check("a.rs:2", 0.5), first);
        let second = check("a.rs:3", 0.6);
        assert!(second.contains("a.rs:3") && second.contains("level 0.6"));
    }

    #[test]
    fn a_tolerance_of_either_side() {
        let with = Some((0.5, 1));
        for (first, second) in [(with, None), (None, with), (with, with)] {
            let (expected, actual) = (tank(3, 0.0, first), tank(4, 0.4, second));
            assert!(pair(&expected, &actual).diff.is_empty());
            let actual = tank(5, 0.4, second);
            assert!(!pair(&expected, &actual).diff.is_empty());
        }
        let different = |other| {
            let (expected, actual) = (tank(3, 0.0, with), tank(3, 0.0, Some(other)));
            with_both_tolerances(["a", "b"], &expected, &actual).unwrap_err()
        };
        assert_eq!(
            different((0.6, 1)),
            "`level` has different tolerances in a and b"
        );
        assert_eq!(
            different((0.5, 2)),
            "a and b have different tolerances of the time"
        );
    }

    /// What the second one has in addition isn't compared, but said. What it doesn't have fails.
    #[test]
    fn only_what_the_first_one_has() {
        let record = |is_more: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            if is_more {
                let more = rec.bool("more");
                rec.set(more, true);
                rec.log("started");
            }
            let on = rec.bool("on");
            rec.set(on, true);
            rec.message_with("a", "b", "m", &is_more, |s, is_more| {
                s.field("x", 1_u8);
                if *is_more {
                    s.field("y", 2_u8);
                }
            });
            rec.finish()
        };
        let (less, more) = (record(false), record(true));
        let agreeing = pair(&less, &more);
        assert!(agreeing.diff.is_empty());
        let picture =
            render::document_agreeing(&less, &agreeing.actual, &agreeing.diff, &agreeing.view);
        let line = "not compared: more, field m.y, log entries (only in simulated)";
        assert!(picture.text.contains(line), "{}", picture.text);

        let failing = pair(&more, &less);
        let report = failing.report("a.rs:1", None);
        assert!(report.contains("more: only in measured\n"), "{report}");
        // The field belongs to a message that isn't in the picture.
        assert!(
            report.contains("picture: messages between a and b\n"),
            "{report}"
        );
        assert!(report.contains("measured 0 ticks  started\n"), "{report}");
    }

    /// For example, because the file with the measurement is empty.
    #[test]
    #[should_panic(expected = "`a` of `startup` is empty, so there is nothing to compare")]
    fn nothing_to_compare() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.bool("on");
        let w = rec.finish();
        let _ = Pair::new("startup", ("a", &w), ("b", &w), &View::default());
    }

    #[test]
    #[should_panic(expected = "is too long, it can have 40 characters")]
    fn a_name_is_short() {
        let w = tank(3, 0.0, None);
        let _ = Pair::new(
            "startup",
            (&"a".repeat(41), &w),
            ("b", &w),
            &View::default(),
        );
    }

    #[test]
    #[should_panic(expected = "both recordings of `startup` are called `a`")]
    fn two_names() {
        let w = tank(3, 0.0, None);
        let _ = Pair::new("startup", ("a", &w), ("a", &w), &View::default());
    }

    #[test]
    #[should_panic(expected = "the view of `startup` doesn't fit")]
    fn a_view_of_what_only_the_second_one_has() {
        let w = tank(3, 0.0, None);
        let view = View::of(Plot::of(["other"]));
        let _ = Pair::new("startup", ("a", &w), ("b", &w), &view);
    }
}
