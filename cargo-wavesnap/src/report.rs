//! `cargo wavesnap report`: one HTML page with everything there is to review.
//!
//! The page is an application of its own (`report/`): it draws the curves, so one can zoom and read values, and
//! shows the differences in several ways. This file gives it the data, one entry per snapshot; the pictures come
//! from [`interactive`], so they show the same as the images and the terminal.
//!
//! It has no external resources, so it works offline and can be attached to a CI run.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use wavesnap::Recording;
use wavesnap::format::Snapshot;
use wavesnap::render::interactive;

use crate::base::Comparison;
use crate::line_diff::unified;
use crate::pending::{Opened, Pending};

const TEMPLATE: &str = include_str!("report/page.html");
const CSS: &str = include_str!("report/page.css");
const PLOT: &str = include_str!("report/plot.js");
const BITS: &str = include_str!("report/bits.js");
const PAGE: &str = include_str!("report/page.js");

/// The page for a comparison with a base.
pub(crate) fn comparison(comparison: &Comparison) -> String {
    let mut entries: Vec<(String, String)> = (comparison.pending.iter())
        .map(|p| (p.shown.clone(), entry(p, &[])))
        .collect();
    for (old, new) in &comparison.renamed {
        entries.push((new.clone(), renamed(old, new)));
    }
    let remark = if comparison.tests_failed {
        "Some tests failed, so snapshots may be missing here."
    } else {
        ""
    };
    let title = format!("{}..{}", comparison.from, comparison.to);
    page(&title, [&comparison.from, &comparison.to], entries, remark)
}

/// The page with all pending snapshots.
pub(crate) fn report(pending: &[Pending]) -> String {
    let entries = pending.iter().map(|p| {
        let path = quoted(&p.shown);
        let commands =
            ["accept", "reject"].map(|name| (name, format!("cargo wavesnap {name} {path}")));
        // Two recordings that don't agree can only be looked at.
        let commands = if p.is_pair() { &[][..] } else { &commands };
        (p.shown.clone(), entry(p, commands))
    });
    let title = format!("{} pending", pending.len());
    page(&title, ["accepted", "pending"], entries.collect(), "")
}

/// A path as one argument for a shell, as the command is there to be copied. A pull request decides what its folders are called.
fn quoted(path: &str) -> String {
    let is_plain = |c: char| c.is_alphanumeric() || "/._-".contains(c);
    if path.chars().all(is_plain) && !path.starts_with('-') {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// `entries`: the path of each snapshot, by which they are sorted, and its data.
fn page(title: &str, range: [&str; 2], mut entries: Vec<(String, String)>, remark: &str) -> String {
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut message = String::new();
    if !remark.is_empty() {
        let _ = write!(message, "<p>{}</p>", escape(remark));
    }
    if entries.is_empty() {
        message.push_str("<p>Nothing to review.</p>");
    }
    let [old, new] = range.map(escape);
    let range_shown = format!("<span class=\"old\">{old}</span>..<span class=\"new\">{new}</span>");
    fill(
        TEMPLATE,
        &[
            ("title", &escape(title)),
            ("css", CSS),
            ("range", &range_shown),
            ("message", &message),
            ("names", &in_script(&strings(range))),
            (
                "entries",
                &in_script(&list(entries.into_iter().map(|(_, json)| json))),
            ),
            ("plot", PLOT),
            ("bits", BITS),
            ("page", PAGE),
        ],
    )
}

/// Replaces `{name}` in `template`, in the order of `values`. What is inserted isn't searched.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    for (name, value) in values {
        let (before, after) = (rest.split_once(&format!("{{{name}}}")))
            .expect("the template has all names, in order");
        out.push_str(before);
        out.push_str(value);
        rest = after;
    }
    out + rest
}

/// The data of one snapshot. `commands`: what can be done with it.
fn entry(p: &Pending, commands: &[(&str, String)]) -> String {
    let (opened, error) = match p.open() {
        Ok(opened) => (Some(opened), None),
        Err(error) => (None, Some(string(&error))),
    };
    let source = opened.as_ref().and_then(|opened| opened.source.clone());
    let text = |is_there: bool, path: &Path| {
        let text = is_there.then(|| fs::read_to_string(path).ok()).flatten();
        text.unwrap_or_default()
    };
    let (old_text, new_text) = match &opened {
        // Both are in one file, and the rule that they should follow isn't what one wants to see.
        Some(Opened { shown, .. }) if p.is_pair() && !p.is_unchecked() => {
            let text = |w: &Recording| Snapshot::new(w.clone()).to_string();
            (
                shown.old.as_ref().map_or_else(String::new, text),
                text(&shown.new),
            )
        }
        _ => (
            text(p.has_old() || p.is_unchecked(), &p.accepted),
            text(!p.is_unchecked(), &p.recorded()),
        ),
    };
    let wave = unified(&without_header(&old_text), &without_header(&new_text));
    let tolerance = wave.iter().filter_map(|line| {
        let (sign, text) = line.split_at_checked(1)?;
        (sign != " " && text.starts_with("tolerance ")).then(|| strings([sign, text]))
    });
    let less = short(p.checks_less());

    let mut remarks: Vec<&str> = p.tolerance_note().into_iter().collect();
    // What the page needs to draw each picture, or the images of a test that is gone.
    let mut pictures: Vec<String> = Vec::new();
    let images = p.old_images();
    if let Some(Opened { shown, .. }) = opened.as_ref().filter(|_| images.is_empty()) {
        remarks.extend(shown.note);
        let all = shown.view.pictures().map(|(name, view)| {
            let data = interactive(shown.old.as_ref(), &shown.new, &view);
            object(&[("name", name.map_or_else(null, string)), ("data", data)])
        });
        pictures = all.collect();
    }
    let status = match p.status() {
        "unchecked" => "D",
        "new" => "A",
        _ if p.is_pair() => "≠",
        _ => "M",
    };
    let commands = commands
        .iter()
        .map(|(name, command)| object(&[("name", string(name)), ("command", string(command))]));
    let mut fields = names(&p.shown, source.as_deref(), status).to_vec();
    fields.extend([
        ("less", strings(less)),
        ("tolerance", list(tolerance)),
        ("remarks", strings(remarks)),
        ("wave", string(&wave.join("\n"))),
        ("commands", list(commands)),
        ("error", error.unwrap_or_else(null)),
        ("images", strings(images)),
        ("pictures", list(pictures)),
    ]);
    object(&fields)
}

/// What is checked less: signals that are gone in one line, and no tolerances, as these have lines of their own.
fn short(less: &[String]) -> Vec<String> {
    let gone: Vec<&str> = less.iter().filter_map(|l| l.strip_suffix(GONE)).collect();
    let others = (less.iter()).filter(|l| !l.ends_with(GONE) && !l.starts_with("tolerance of "));
    let gone_line = (!gone.is_empty()).then(|| format!("no longer recorded: {}", gone.join(", ")));
    gone_line.into_iter().chain(others.cloned()).collect()
}

const GONE: &str = " is no longer recorded";

fn renamed(old: &str, new: &str) -> String {
    let mut fields = names(new, None, "R").to_vec();
    fields.push(("was", string(name_of(old))));
    for empty in [
        "less",
        "tolerance",
        "remarks",
        "commands",
        "images",
        "pictures",
    ] {
        fields.push((empty, "[]".to_owned()));
    }
    fields.push(("wave", string("")));
    object(&fields)
}

/// How a snapshot is called on the page, below the file of its test.
fn names<'a>(shown: &str, source: Option<&str>, status: &str) -> [(&'a str, String); 5] {
    let id = shown.strip_suffix(".wave").unwrap_or(shown);
    let name = name_of(shown);
    let (dir, file) = id.rsplit_once("snapshots/").unwrap_or(("", id));
    let group = match file.split_once("__") {
        Some(("doc", _)) if source.is_none_or(|source| source == "a doctest") => {
            format!("{dir}: doctests")
        }
        Some((test, _)) => format!("{dir}{test}.rs"),
        None => dir.to_owned(),
    };
    // The file is the group, so only the line is new.
    let line = source
        .and_then(|source| source.rsplit_once(':'))
        .map(|(_, line)| string(line));
    [
        ("id", string(id)),
        ("name", string(name)),
        ("group", string(&group)),
        ("line", line.unwrap_or_else(null)),
        ("status", string(status)),
    ]
}

/// `startup` for `tests/snapshots/pump__startup.wave`.
fn name_of(shown: &str) -> &str {
    let file = shown.rsplit('/').next().unwrap_or(shown);
    let file = [".wave", ".agree"]
        .iter()
        .find_map(|end| file.strip_suffix(end))
        .unwrap_or(file);
    file.split_once("__").map_or(file, |(_, name)| name)
}

/// Without the line of the test, which changes with every edit above it.
fn without_header(text: &str) -> String {
    let lines = text.lines().filter(|line| !line.starts_with("source: "));
    lines.fold(String::new(), |out, line| out + line + "\n")
}

fn null() -> String {
    "null".to_owned()
}

fn string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list(items: impl IntoIterator<Item = String>) -> String {
    let items: Vec<String> = items.into_iter().collect();
    format!("[{}]", items.join(","))
}

fn strings<S: AsRef<str>>(texts: impl IntoIterator<Item = S>) -> String {
    list(texts.into_iter().map(|text| string(text.as_ref())))
}

fn object(fields: &[(&str, String)]) -> String {
    let fields: Vec<String> = (fields.iter())
        .map(|(name, json)| format!("{}:{json}", string(name)))
        .collect();
    format!("{{{}}}", fields.join(","))
}

/// JSON has `<` only in strings. Written like this, none of them can end the script.
fn in_script(json: &str) -> String {
    json.replace('<', "\\u003c")
}

/// HTML text.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use wavesnap::{Recorder, Timebase};

    use super::*;
    use crate::pending::Compared;
    use crate::pending::find;
    use crate::pending::tests::{TempDir, table_review};

    fn snapshot(start: u64, tolerance: f64) -> String {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("pump.on");
        let level = rec.int::<u8>("level");
        rec.tolerance(level, tolerance);
        for t in 0..6 {
            rec.tick(t);
            rec.set(on, t >= start);
            rec.set(level, 3);
        }
        Snapshot::new(rec.finish()).to_string()
    }

    /// The data that the page has.
    fn entries(html: &str) -> Value {
        let (_, rest) = html.split_once("id=\"entries\">").unwrap();
        let (json, _) = rest.split_once("</script>").unwrap();
        assert!(!json.contains('<'), "nothing can end the script");
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_path_is_one_argument() {
        assert_eq!(quoted("tests/snapshots/a.wave"), "tests/snapshots/a.wave");
        assert_eq!(quoted("my crate/a.wave"), "'my crate/a.wave'");
        assert_eq!(quoted("$(x)/it's.wave"), r"'$(x)/it'\''s.wave'");
        assert_eq!(quoted("--root/a.wave"), "'--root/a.wave'");
    }

    #[test]
    fn every_pending_snapshot_has_an_entry() {
        let dir = TempDir::new("report");
        dir.write("tests/snapshots/pump__a.wave", &snapshot(2, 0.0));
        dir.write("tests/snapshots/pump__a.wave.new", &snapshot(3, 1.0));
        dir.write("tests/snapshots/pump__<!--.wave.new", &snapshot(1, 0.0));
        dir.write("tests/snapshots/broken.wave.new", "garbage\n");
        let html = report(&find(&dir.0).unwrap());
        assert!(html.starts_with("<!doctype html>"));
        let html_without = html.replace("http://www.w3.org/2000/svg", "");
        assert!(!html_without.contains("://"), "no external resources");
        let all = entries(&html);
        let names = |field: &str| -> Vec<Value> {
            all.as_array()
                .unwrap()
                .iter()
                .map(|e| e[field].clone())
                .collect()
        };
        assert_eq!(names("name"), ["broken", "<!--", "a"]);
        assert_eq!(names("status"), ["A", "A", "M"]);
        assert_eq!(names("group"), ["tests/", "tests/pump.rs", "tests/pump.rs"]);
        assert!(
            all[0]["error"]
                .as_str()
                .unwrap()
                .starts_with("error: expected `---`")
        );
        assert_eq!(all[0]["pictures"], json!([]));
        let a = &all[2];
        assert_eq!(
            a["pictures"][0]["data"]["tracks"][1]["fails"],
            json!([[2, 3]])
        );
        assert_eq!(a["tolerance"], json!([["+", "tolerance signal level 1"]]));
        let wave: Vec<&str> = a["wave"].as_str().unwrap().lines().collect();
        assert!(wave[0].starts_with("@@ -") && wave.contains(&"-@2") && wave.contains(&"+@3"));
        assert_eq!(
            a["commands"][0],
            json!({"name": "accept", "command": "cargo wavesnap accept tests/snapshots/pump__a.wave"})
        );
    }

    /// The report shows what the test shows.
    #[test]
    fn shown_as_in_the_test() {
        let dir = TempDir::new("report-table");
        let pump = |start| {
            let mut rec = Recorder::new(Timebase::ticks());
            let on = rec.bool("pump.on");
            for t in 0..6 {
                rec.tick(t);
                rec.set(on, t >= start);
            }
            Snapshot::new(rec.finish()).to_string()
        };
        dir.write("s/a.wave", &pump(2));
        dir.write("s/a.wave.new", &pump(3));
        dir.write("s/a.review", &table_review(Some(2), 3));
        dir.write("s/c.wave.new", &pump(3));
        dir.write("s/c.review", "from the future");
        let all = entries(&report(&find(&dir.0).unwrap()));
        let table = all[0]["pictures"][0]["data"]["content"]["rows"].to_string();
        assert!(table.contains("<del>2</del> <ins>3</ins>"), "{table}");
        assert_eq!(all[0]["remarks"], json!([]));
        assert_eq!(all[1]["pictures"][0]["data"]["kind"], "curves");
        let remark = all[1]["remarks"][0].as_str().unwrap();
        assert!(remark.contains("another version of wavesnap"));
    }

    #[test]
    fn compared_with_a_base() {
        let dir = TempDir::new("report-base");
        dir.write("tests/snapshots/pump__gone.wave", &snapshot(2, 0.0));
        dir.write("tests/snapshots/pump__gone.wave.new", &snapshot(2, 0.0));
        let mut gone = find(&dir.0).unwrap().remove(0);
        let less = [
            "a is no longer recorded",
            "tolerance of level: …",
            "no test checks this",
            "b is no longer recorded",
        ];
        let less = less.map(str::to_owned).to_vec();
        gone.compared = Some(Compared {
            less,
            is_unchecked: true,
            ..Compared::default()
        });
        let result = Comparison {
            base: String::new(),
            from: "1234567".to_owned(),
            to: "working tree".to_owned(),
            pending: vec![gone],
            renamed: vec![(
                "t/snapshots/a__b.wave".to_owned(),
                "t/snapshots/a__c.wave".to_owned(),
            )],
            same: 3,
            tests_failed: true,
        };
        let html = comparison(&result);
        assert!(html.contains(
            "<span class=\"old\">1234567</span>..<span class=\"new\">working tree</span>"
        ));
        assert!(html.contains("Some tests failed"));
        let all = entries(&html);
        assert_eq!(
            (&all[0]["was"], &all[0]["name"]),
            (&json!("b"), &json!("c"))
        );
        assert_eq!(
            (&all[0]["status"], &all[1]["status"]),
            (&json!("R"), &json!("D"))
        );
        assert_eq!(
            all[1]["less"],
            json!(["no longer recorded: a, b", "no test checks this"])
        );
        assert_eq!(all[1]["commands"], json!([]));
        let wave = all[1]["wave"].as_str().unwrap();
        assert!(wave.lines().skip(1).all(|line| line.starts_with('-')));
    }

    #[test]
    fn nothing_to_review() {
        let html = report(&[]);
        assert!(html.contains("Nothing to review."));
        assert_eq!(entries(&html), json!([]));
    }
}
