//! Verifies that every code snippet, snapshot excerpt, table and image link in the tutorial
//! matches the real source code and accepted snapshots.

use std::fs;
use std::path::Path;

fn compact(text: &str) -> String {
    text.split_whitespace().collect()
}

fn check_markdown(md_path: &Path, sources: &str, snapshots: &str) {
    let text = fs::read_to_string(md_path).unwrap_or_else(|e| panic!("{}: {e}", md_path.display()));
    let dir = md_path.parent().unwrap();

    // 1. Every Rust code block must come verbatim from the crate's `src/` or `tests/`.
    let all_code = compact(sources);
    for block in text.split("```rust\n").skip(1) {
        let (code, _) = block.split_once("```").expect("unclosed rust fence");
        assert!(
            all_code.contains(&compact(code)),
            "{}: rust block not found in src/ or tests/:\n{code}",
            md_path.display()
        );
    }

    // 2. Every text block must come from a committed `.wave` or `.agree` snapshot.
    let all_snaps = compact(snapshots);
    for block in text.split("```text\n").skip(1) {
        let (excerpt, _) = block.split_once("```").expect("unclosed text fence");
        assert!(
            all_snaps.contains(&compact(excerpt)),
            "{}: text block not found in snapshots:\n{excerpt}",
            md_path.display()
        );
    }

    // 3. Every Markdown image link `![](path)` must point to an existing file.
    for part in text.split("![](").skip(1) {
        let (rel, _) = part.split_once(')').expect("unclosed image link");
        let target = dir.join(rel);
        assert!(
            target.is_file(),
            "{}: missing image `{rel}` ({})",
            md_path.display(),
            target.display()
        );
    }
}

#[test]
fn all_chapters_match_code_and_snapshots() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    let mut sources = String::new();
    for folder in ["src", "tests"] {
        for entry in fs::read_dir(root.join(folder)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") {
                sources.push_str(&fs::read_to_string(&path).unwrap());
                sources.push('\n');
            }
        }
    }

    let mut snapshots = String::new();
    for entry in fs::read_dir(root.join("tests/snapshots")).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_some_and(|e| e == "wave" || e == "agree" || e == "md")
        {
            snapshots.push_str(&fs::read_to_string(&path).unwrap());
            snapshots.push('\n');
        }
    }

    check_markdown(&root.join("README.md"), &sources, &snapshots);
    let mut chapters: Vec<_> = fs::read_dir(root.join("chapters"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    chapters.sort();
    assert_eq!(chapters.len(), 10, "expected 10 chapter files");
    for chapter in &chapters {
        check_markdown(chapter, &sources, &snapshots);
    }

    // Also check that every accepted `.md` snapshot table quoted in chapters matches verbatim.
    for (chapter_file, snap_file) in [
        (
            "chapters/01-state-machine.md",
            "ch01_state_machine__power_on.md",
        ),
        (
            "chapters/01-state-machine.md",
            "ch01_state_machine__statusword_bits.md",
        ),
        ("chapters/02-handshake.md", "ch02_handshake__boot.md"),
        (
            "chapters/07-profile-position.md",
            "ch07_profile_position__pp_buffered.md",
        ),
    ] {
        let chapter = fs::read_to_string(root.join(chapter_file)).unwrap();
        let snap = fs::read_to_string(root.join("tests/snapshots").join(snap_file)).unwrap();
        let (_, table) = snap.split_once("| @").unwrap();
        let table = table
            .split("\n\nnot shown:")
            .next()
            .unwrap()
            .split("\n\nshown in part:")
            .next()
            .unwrap()
            .trim_end();
        assert!(
            chapter.contains(&format!("| @{table}")),
            "{chapter_file} does not contain up-to-date table from {snap_file}"
        );
    }
}
