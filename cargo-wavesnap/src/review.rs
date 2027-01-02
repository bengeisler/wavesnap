//! `cargo wavesnap review`: show each pending snapshot and ask what to do with it.

use std::io::{self, BufRead, Write};

use wavesnap::render::TermOptions;

use crate::pending::Pending;

/// What happened during a review.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) accepted: usize,
    pub(crate) rejected: usize,
    pub(crate) skipped: usize,
    /// Those that were rejected.
    pub(crate) wrong: Vec<String>,
}

/// Where answers come from: single keys on a terminal, lines otherwise.
pub(crate) trait Answers {
    /// The next answer; `None` when there are no more (end of input, Ctrl-C).
    fn next(&mut self) -> io::Result<Option<char>>;
}

/// Single keypresses, without Enter.
pub(crate) struct Keys(pub(crate) console::Term);

impl Answers for Keys {
    fn next(&mut self) -> io::Result<Option<char>> {
        match self.0.read_char() {
            Ok(c) => Ok(Some(c)),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// The first character of each line, for piped input and tests.
pub(crate) struct Lines<R>(pub(crate) R);

impl<R: BufRead> Answers for Lines<R> {
    fn next(&mut self) -> io::Result<Option<char>> {
        let mut line = String::new();
        if self.0.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        Ok(Some(line.trim().chars().next().unwrap_or('\n')))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Accept,
    Reject,
    Skip,
}

/// Goes through `pending` in order. For each: prints its [description](Pending::describe) and
/// asks `[a]ccept [r]eject [s]kip [q]uit`. Uppercase `A`, `R`, `S` do the same for this and
/// all remaining snapshots without asking again; `q`, end of input and Ctrl-C skip the rest.
/// Other keys ask again. A snapshot that can't be accepted or rejected is reported and counts as
/// skipped; so does one that changed on disk after it was shown.
pub(crate) fn review(
    pending: &[Pending],
    answers: &mut impl Answers,
    out: &mut impl Write,
    opts: &TermOptions,
) -> io::Result<Summary> {
    let mut summary = Summary::default();
    let mut for_all: Option<Decision> = None;
    for (i, p) in pending.iter().enumerate() {
        let mut seen = None;
        let decision = if let Some(decision) = for_all {
            decision
        } else {
            write!(out, "\n[{}/{}] ", i + 1, pending.len())?;
            // Read before drawing: a later change is noticed when accepting.
            seen = std::fs::read_to_string(&p.new).ok();
            match p.describe(opts) {
                Ok(text) => write!(out, "{text}")?,
                Err(e) => writeln!(out, "{e}")?,
            }
            loop {
                let keys = if p.compared.is_some() {
                    "[a] ok [r] not ok"
                } else if p.is_pair() {
                    "can't be accepted, [r]emove these files"
                } else {
                    "[a]ccept [r]eject"
                };
                write!(
                    out,
                    "\n{keys} [s]kip [q]uit (A/R/S: this and all remaining) "
                )?;
                out.flush()?;
                let Some(key) = answers.next()? else {
                    writeln!(out)?;
                    summary.skipped += pending.len() - i;
                    return Ok(summary);
                };
                writeln!(out, "{key}")?;
                let decision = match key {
                    'a' | 'A' => Decision::Accept,
                    'r' | 'R' => Decision::Reject,
                    's' | 'S' => Decision::Skip,
                    'q' | 'Q' => {
                        summary.skipped += pending.len() - i;
                        return Ok(summary);
                    }
                    _ => continue,
                };
                if key.is_ascii_uppercase() {
                    for_all = Some(decision);
                }
                break decision;
            }
        };
        let [accepted, rejected] = p.decisions();
        let (result, done, count) = match decision {
            Decision::Accept => (p.accept(seen.as_deref()), accepted, &mut summary.accepted),
            Decision::Reject => (p.reject(), rejected, &mut summary.rejected),
            Decision::Skip => {
                summary.skipped += 1;
                continue;
            }
        };
        match result {
            Ok(()) => {
                *count += 1;
                if decision == Decision::Reject {
                    summary.wrong.push(p.shown.clone());
                }
                writeln!(out, "{done} {}", p.shown)?;
            }
            Err(e) => {
                summary.skipped += 1;
                writeln!(out, "not {done}: {}: {e}", p.shown)?;
            }
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::pending::find;
    use crate::pending::tests::{TempDir, snapshot};

    /// Single keys, as a terminal delivers them.
    struct Scripted(std::vec::IntoIter<char>);

    impl Answers for Scripted {
        fn next(&mut self) -> io::Result<Option<char>> {
            Ok(self.0.next())
        }
    }

    fn run(dir: &TempDir, answers: &mut impl Answers) -> (Summary, String) {
        let pending = find(&dir.0).unwrap();
        let mut out = Vec::new();
        let opts = TermOptions::default().width(60);
        let summary = review(&pending, answers, &mut out, &opts).unwrap();
        (summary, String::from_utf8(out).unwrap())
    }

    fn keys(keys: &str) -> Scripted {
        Scripted(keys.chars().collect::<Vec<_>>().into_iter())
    }

    fn remaining(dir: &TempDir) -> Vec<String> {
        find(&dir.0).unwrap().into_iter().map(|p| p.shown).collect()
    }

    #[test]
    fn single_keys_accept_reject_skip() {
        let dir = TempDir::new("review");
        dir.write("s/a.wave", &snapshot(2));
        dir.write("s/a.wave.new", &snapshot(3));
        dir.write("s/b.wave.new", &snapshot(1));
        dir.write("s/c.wave.new", &snapshot(1));

        let (summary, out) = run(&dir, &mut keys("xars"));
        assert_eq!(
            summary,
            Summary {
                accepted: 1,
                rejected: 1,
                skipped: 1,
                wrong: vec!["s/b.wave".to_owned()],
            }
        );
        assert!(out.contains("[1/3] s/a.wave (changed)"), "{out}");
        assert!(out.contains("pump.on accepted"), "the diff is shown: {out}");
        assert!(out.contains("s/b.wave (new)"), "{out}");
        assert_eq!(remaining(&dir), ["s/c.wave"]);
        assert_eq!(
            std::fs::read_to_string(dir.0.join("s/a.wave")).unwrap(),
            snapshot(3)
        );
    }

    #[test]
    fn uppercase_applies_to_all_remaining() {
        let dir = TempDir::new("review-all");
        for name in ["a", "b", "c"] {
            dir.write(&format!("s/{name}.wave.new"), &snapshot(1));
        }
        let (summary, out) = run(&dir, &mut keys("sA"));
        assert_eq!(
            summary,
            Summary {
                accepted: 2,
                rejected: 0,
                skipped: 1,
                ..Summary::default()
            }
        );
        assert!(!out.contains("[3/3]"), "not asked again: {out}");
        assert_eq!(remaining(&dir), ["s/a.wave"]);

        let (summary, _) = run(&dir, &mut keys("R"));
        assert_eq!(summary.rejected, 1);
        assert_eq!(remaining(&dir), Vec::<String>::new());
    }

    #[test]
    fn quit_and_end_of_input_skip_the_rest() {
        let dir = TempDir::new("review-quit");
        dir.write("s/a.wave.new", &snapshot(1));
        dir.write("s/b.wave.new", &snapshot(1));
        let (summary, _) = run(&dir, &mut keys("q"));
        assert_eq!(summary.skipped, 2);
        let (summary, _) = run(&dir, &mut keys(""));
        assert_eq!(summary.skipped, 2);
        assert_eq!(remaining(&dir).len(), 2);
    }

    #[test]
    fn lines_for_piped_input() {
        let dir = TempDir::new("review-lines");
        dir.write("s/a.wave.new", &snapshot(1));
        dir.write("s/b.wave.new", &snapshot(1));
        let (summary, _) = run(&dir, &mut Lines(Cursor::new("\nhuh\nr\na\n")));
        assert_eq!((summary.rejected, summary.accepted), (1, 1));
    }

    #[test]
    fn unparsable_snapshots_are_reported_not_fatal() {
        let dir = TempDir::new("review-broken");
        dir.write("s/a.wave.new", "garbage\n");
        let (summary, out) = run(&dir, &mut keys("a"));
        assert!(out.contains("not accepted: s/a.wave"), "{out}");
        assert_eq!((summary.accepted, summary.skipped), (0, 1));
        let (summary, out) = run(&dir, &mut keys("r"));
        assert!(out.contains("--> s/a.wave.new:1:1"), "{out}");
        assert_eq!(summary.rejected, 1);
    }
}
