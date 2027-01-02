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

fn collect_rs(dir: &Path, out: &mut String) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push_str(&fs::read_to_string(&path).unwrap());
            out.push('\n');
        }
    }
}

#[test]
fn all_chapters_match_code_and_snapshots() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    let mut sources = String::new();
    collect_rs(&root.join("src"), &mut sources);
    collect_rs(&root.join("tests"), &mut sources);

    let mut snapshots = String::new();
    for entry in fs::read_dir(root.join("tests/snapshots")).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_some_and(|e| e == "wave" || e == "agree")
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
}
