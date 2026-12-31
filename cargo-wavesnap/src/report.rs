//! `cargo wavesnap report`: one self-contained HTML page with all pending snapshots.
//!
//! Per snapshot: path, status, source, the picture (diff for changed snapshots, the recording for
//! new ones), images with zoom buttons, the line diff of the `.wave` files, and the commands to accept or
//! reject it. Images are embedded as `data:` URIs (which also keeps their CSS apart), and the
//! page has no external resources, so it works offline and can be attached to a CI run.

use std::fmt::Write as _;
use std::fs;

use wavesnap::render::{document, document_diff};

use crate::base::Comparison;
use crate::pending::{Pending, Shown, load};

/// Files with more lines than this get no line diff (the table would be too large).
const MAX_DIFF_LINES: usize = 5000;

/// The page for a comparison with a base: at the top, what is checked less than there.
pub(crate) fn comparison(comparison: &Comparison) -> String {
    let mut top = format!("<p>compared with {}</p>", escape(&comparison.base));
    if comparison.tests_failed {
        top.push_str("<p class=\"less\">Some tests failed, so snapshots may be missing here.</p>");
    }
    for pending in comparison.less() {
        for line in pending.checks_less() {
            let _ = write!(
                top,
                "<p class=\"less\"><b>{}</b> {}</p>",
                escape(&pending.shown),
                escape(line)
            );
        }
    }
    for (old, new) in &comparison.renamed {
        let (old, new) = (escape(old), escape(new));
        let _ = write!(top, "<p>renamed: {old} → {new}</p>");
    }
    let count = comparison.pending.len();
    let title = format!("{count} to look at, {} the same", comparison.same);
    page(&title, &top, &comparison.pending)
}

/// The page with all pending snapshots.
pub(crate) fn report(pending: &[Pending]) -> String {
    let s = if pending.len() == 1 { "" } else { "s" };
    let title = format!("{} pending snapshot{s}", pending.len());
    page(&title, "", pending)
}

/// `top`: HTML below the title.
fn page(title: &str, top: &str, pending: &[Pending]) -> String {
    let mut html = String::new();
    let _ = write!(
        html,
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>wavesnap: {title}</title><style>{STYLE}</style></head><body>"
    );
    let _ = write!(
        html,
        "<header><h1>wavesnap</h1><p>{title}</p>{top}</header>"
    );
    if pending.is_empty() {
        html.push_str("<p class=\"empty\">Nothing to review.</p>");
    } else {
        html.push_str("<nav><ul>");
        for (i, p) in pending.iter().enumerate() {
            let _ = write!(
                html,
                "<li><a href=\"#s{i}\"><span class=\"badge {status}\">{status}</span> {path}</a></li>",
                status = p.status(),
                path = escape(&p.shown),
            );
        }
        html.push_str("</ul></nav><main>");
        for (i, p) in pending.iter().enumerate() {
            entry(&mut html, i, p);
        }
        html.push_str("</main>");
    }
    let _ = writeln!(html, "<script>{SCRIPT}</script></body></html>");
    html
}

/// One snapshot's section.
fn entry(html: &mut String, i: usize, p: &Pending) {
    let _ = write!(
        html,
        "<section id=\"s{i}\"><h2><span class=\"badge {status}\">{status}</span> {path}{seen}</h2>",
        status = p.status(),
        path = escape(&p.shown),
        seen = if p.compared.is_some() { SEEN } else { "" },
    );
    for line in p.checks_less() {
        let _ = write!(html, "<p class=\"less\">{}</p>", escape(line));
    }
    if let Some(note) = p.tolerance_note() {
        let _ = write!(html, "<p class=\"source\">{note}</p>");
    }
    let new_name = format!("{}.new", p.shown);
    let new = match load(&p.new, &new_name) {
        Ok(new) => new,
        Err(e) => {
            let _ = write!(html, "<pre class=\"error\">{}</pre>", escape(&e));
            commands(html, p);
            html.push_str("</section>");
            return;
        }
    };
    if let Some(source) = (new.header.source.as_ref()).filter(|_| !p.is_unchecked()) {
        let _ = write!(html, "<p class=\"source\">{}</p>", escape(source));
    }
    let old = if p.has_old() {
        match load(&p.accepted, &p.shown) {
            Ok(old) => Some(old),
            Err(e) => {
                let _ = write!(html, "<pre class=\"error\">{}</pre>", escape(&e));
                None
            }
        }
    } else {
        None
    };
    let texts = [
        old.as_ref()
            .map(|_| fs::read_to_string(&p.accepted).unwrap_or_default()),
        fs::read_to_string(p.recorded()).ok(),
    ];
    let shown = p.shown_as(old.map(|old| old.recording), new.recording);
    if let Some(note) = shown.note {
        let _ = write!(html, "<p class=\"source\">{note}</p>");
    }
    picture(html, p, &shown);
    let [old_text, new_text] = texts.map(Option::unwrap_or_default);
    html.push_str("<details><summary>.wave file</summary>");
    line_diff(html, &old_text, &new_text);
    html.push_str("</details>");
    commands(html, p);
    html.push_str("</section>");
}

/// The recording, or its differences, as the test shows them.
fn picture(html: &mut String, p: &Pending, shown: &Shown) {
    if let Some((extension, text)) = p.old_picture() {
        return embed(html, &p.shown, extension, &text);
    }
    let picture = match &shown.old {
        Some(old) => {
            let diff = wavesnap::diff(old, &shown.new);
            if diff.is_empty() {
                let _ = write!(html, "<p>{}</p>", p.no_differences());
            }
            document_diff(old, &shown.new, &diff, &shown.view)
        }
        None => document(&shown.new, &shown.view),
    };
    embed(html, &p.shown, picture.extension, &picture.text);
}

/// A picture as part of the page.
fn embed(html: &mut String, name: &str, extension: &str, text: &str) {
    let _ = match extension {
        "svg" => write!(
            html,
            "<div class=\"zoom\"><button data-zoom=\"1\" class=\"on\">1×</button>\
             <button data-zoom=\"2\">2×</button><button data-zoom=\"4\">4×</button></div>\
             <div class=\"image\"><img alt=\"recording of {}\" src=\"data:image/svg+xml;base64,{}\"></div>",
            escape(name),
            base64(text.as_bytes())
        ),
        // A frame of its own keeps the styles apart.
        "html" => {
            let lines = text.matches("<tr").count() + text.matches("<p").count();
            write!(
                html,
                "<iframe sandbox title=\"differences of {}\" style=\"height:{}px\" srcdoc=\"{}\"></iframe>",
                escape(name),
                (40 + 28 * lines).min(800),
                escape(text)
            )
        }
        _ => write!(html, "<pre>{}</pre>", escape(text)),
    };
}

/// The accept and reject commands, with copy buttons.
fn commands(html: &mut String, p: &Pending) {
    // Nothing is pending in a comparison.
    if p.compared.is_some() {
        return;
    }
    html.push_str("<div class=\"commands\">");
    for action in ["accept", "reject"] {
        let command = format!("cargo wavesnap {action} {}", p.shown);
        let _ = write!(
            html,
            "<code>{c}</code><button class=\"copy\" data-copy=\"{c}\">copy</button>",
            c = escape(&command)
        );
    }
    html.push_str("</div>");
}

/// A line diff of two texts as a table: removed lines `-`, added `+`, unchanged ` `.
fn line_diff(html: &mut String, old: &str, new: &str) {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    html.push_str("<pre class=\"diff\">");
    match diff_lines(&old, &new) {
        Some(ops) => {
            for op in ops {
                let (class, mark, line) = match op {
                    Op::Same(l) => ("same", ' ', l),
                    Op::Removed(l) => ("removed", '-', l),
                    Op::Added(l) => ("added", '+', l),
                };
                let _ = writeln!(
                    html,
                    "<span class=\"{class}\">{mark} {}</span>",
                    escape(line)
                );
            }
        }
        None => {
            for line in &new {
                let _ = writeln!(html, "{}", escape(line));
            }
        }
    }
    html.push_str("</pre>");
}

#[derive(Debug, PartialEq, Eq)]
enum Op<'a> {
    Same(&'a str),
    Removed(&'a str),
    Added(&'a str),
}

/// Longest-common-subsequence line diff; `None` for files over [`MAX_DIFF_LINES`].
fn diff_lines<'a>(old: &[&'a str], new: &[&'a str]) -> Option<Vec<Op<'a>>> {
    if old.len() > MAX_DIFF_LINES || new.len() > MAX_DIFF_LINES {
        return None;
    }
    let (n, m) = (old.len(), new.len());
    // lcs[i][j]: length of the LCS of old[i..] and new[j..].
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if old[i] == new[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut ops = Vec::new();
    while i < n || j < m {
        if i < n && j < m && old[i] == new[j] {
            ops.push(Op::Same(old[i]));
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            ops.push(Op::Added(new[j]));
            j += 1;
        } else {
            ops.push(Op::Removed(old[i]));
            i += 1;
        }
    }
    Some(ops)
}

/// HTML text and attribute escaping.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// Standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for (k, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if k <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> shift & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// To keep track in a long report.
const SEEN: &str = "<label><input type=\"checkbox\"> looked at</label>";

const STYLE: &str = "\
:root{--bg:#fff;--fg:#1f2328;--muted:#656d76;--line:#d8dee4;--panel:#f6f8fa;--new:#1a7f37;--changed:#9a6700;--add:#dafbe1;--del:#ffebe9}\
@media (prefers-color-scheme:dark){:root{--bg:#0d1117;--fg:#e6edf3;--muted:#8d96a0;--line:#30363d;--panel:#161b22;--new:#3fb950;--changed:#d29922;--add:#12261e;--del:#25171c}}\
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.5 system-ui,sans-serif}\
header,main,nav,.empty{max-width:1200px;margin:0 auto;padding:0 24px}header{padding-top:24px}h1{margin:0;font-size:22px}\
header p,.source{color:var(--muted);margin:4px 0}nav ul{list-style:none;padding:0}nav a{color:inherit;text-decoration:none;font-family:ui-monospace,monospace}\
iframe{display:block;width:100%;border:1px solid var(--line);border-radius:6px;margin:8px 0;resize:vertical}section{border:1px solid var(--line);border-radius:8px;padding:16px;margin:24px 0}h2{font:600 15px ui-monospace,monospace;margin:0 0 4px}\
.badge{display:inline-block;font:600 11px system-ui;padding:1px 6px;border-radius:10px;color:var(--bg);vertical-align:middle}\
.badge.new{background:var(--new)}.badge.changed{background:var(--changed)}.badge.unchecked,.badge.looser{background:#cf222e}\
.less{border-left:4px solid #cf222e;background:var(--del);color:var(--fg);padding:4px 10px;margin:6px 0}label{float:right;font:13px system-ui;color:var(--muted)}\
.image{overflow-x:auto;border:1px solid var(--line);border-radius:6px;margin:8px 0}.image img{display:block;max-width:100%}\
.zoom button,.copy{font:12px system-ui;background:var(--panel);color:var(--fg);border:1px solid var(--line);border-radius:6px;padding:2px 8px;cursor:pointer}\
.zoom button.on{border-color:var(--fg)}details{margin:8px 0}summary{cursor:pointer;color:var(--muted)}\
pre{background:var(--panel);border-radius:6px;padding:8px;overflow-x:auto;font:12px/1.45 ui-monospace,monospace}\
.diff span{display:block}.diff .added{background:var(--add)}.diff .removed{background:var(--del)}.diff .same{color:var(--muted)}\
.commands{display:grid;grid-template-columns:1fr auto;gap:6px;align-items:center;margin-top:8px}code{font:12px ui-monospace,monospace}\
.error{color:#cf222e}";

const SCRIPT: &str = "\
document.querySelectorAll('.zoom button').forEach(b=>b.addEventListener('click',()=>{\
const s=b.closest('section');s.querySelectorAll('.zoom button').forEach(x=>x.classList.toggle('on',x===b));\
const i=s.querySelector('.image img');i.style.width='';i.style.maxWidth='';\
if(b.dataset.zoom>1){const w=i.clientWidth*b.dataset.zoom;i.style.maxWidth='none';i.style.width=w+'px';}}));\
document.querySelectorAll('.copy').forEach(b=>b.addEventListener('click',()=>{\
navigator.clipboard.writeText(b.dataset.copy).then(()=>{b.textContent='copied';setTimeout(()=>b.textContent='copy',1500);});}));";

#[cfg(test)]
mod tests {
    use wavesnap::format::Snapshot;
    use wavesnap::{Recorder, Timebase};

    use super::*;
    use crate::pending::find;
    use crate::pending::tests::{TempDir, table_review};

    fn snapshot(start: u64) -> String {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("pump.on");
        for t in 0..6 {
            rec.tick(t);
            rec.set(on, t >= start);
        }
        Snapshot::new(rec.finish()).to_string()
    }

    #[test]
    fn base64_matches_rfc_4648() {
        let cases = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (input, want) in cases {
            assert_eq!(base64(input.as_bytes()), want, "{input}");
        }
    }

    #[test]
    fn line_diffs() {
        let ops = diff_lines(&["a", "b", "c"], &["a", "x", "c", "d"]).unwrap();
        assert_eq!(
            ops,
            [
                Op::Same("a"),
                Op::Added("x"),
                Op::Removed("b"),
                Op::Same("c"),
                Op::Added("d")
            ]
        );
        assert_eq!(diff_lines(&[], &[]).unwrap(), []);
    }

    #[test]
    fn page_lists_and_shows_every_pending_snapshot() {
        let dir = TempDir::new("report");
        dir.write("s/a&b.wave", &snapshot(2));
        dir.write("s/a&b.wave.new", &snapshot(3));
        dir.write("s/c.wave.new", &snapshot(1));
        dir.write("s/broken.wave.new", "garbage\n");
        let html = report(&find(&dir.0).unwrap());

        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("3 pending snapshots"));
        assert!(html.contains("s/a&amp;b.wave"), "paths are escaped");
        assert_eq!(html.matches("<section").count(), 3);
        assert_eq!(html.matches("data:image/svg+xml;base64,").count(), 2);
        assert!(html.contains("<span class=\"removed\">- @2</span>"));
        assert!(html.contains("<span class=\"added\">+ @3</span>"));
        assert!(html.contains("cargo wavesnap accept s/c.wave"));
        assert!(html.contains("<pre class=\"error\">error: expected `---`"));
        assert!(
            !html.contains("http://") && !html.contains("https://"),
            "no external resources"
        );
    }

    /// The report shows what the test shows.
    #[test]
    fn tables_are_shown_as_tables() {
        let dir = TempDir::new("report-table");
        dir.write("s/a.wave", &snapshot(2));
        dir.write("s/a.wave.new", &snapshot(3));
        dir.write("s/a.review", &table_review(Some(2), 3));
        dir.write("s/b.wave.new", &snapshot(3));
        dir.write("s/b.review", &table_review(None, 3));
        dir.write("s/c.wave.new", &snapshot(3));
        dir.write("s/c.review", "from the future");
        let html = report(&find(&dir.0).unwrap());
        assert!(html.contains("<iframe sandbox title=\"differences of s/a.wave\""));
        assert!(html.contains("&lt;del&gt;2&lt;/del&gt; &lt;ins&gt;3&lt;/ins&gt;"));
        assert!(html.contains("| 0 | 3 | 0 |"), "{html}");
        assert_eq!(html.matches("<img").count(), 1, "only c");
        assert_eq!(html.matches("another version of wavesnap").count(), 1);
    }

    #[test]
    fn empty_report() {
        let html = report(&[]);
        assert!(html.contains("Nothing to review."));
    }
}
