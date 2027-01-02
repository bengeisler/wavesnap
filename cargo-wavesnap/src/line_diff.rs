//! The differences between two texts line by line, as git shows them.

/// Texts that differ in more lines than this aren't compared any closer: what they don't have in common at the start
/// and at the end counts as replaced.
const MOST: usize = 2000;
/// Lines around a difference that are shown as well.
const CONTEXT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Line<'a> {
    Same(&'a str),
    Removed(&'a str),
    Added(&'a str),
}

/// All lines of both texts, removed ones before added ones.
pub(crate) fn lines<'a>(old: &'a str, new: &'a str) -> Vec<Line<'a>> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = |(a, b): &(&&str, &&str)| a == b;
    let start = old.iter().zip(&new).take_while(same).count();
    let (a, b) = (&old[start..], &new[start..]);
    let end = a.iter().rev().zip(b.iter().rev()).take_while(same).count();
    let (a, b) = (&a[..a.len() - end], &b[..b.len() - end]);
    let mut out: Vec<Line> = old[..start].iter().map(|l| Line::Same(l)).collect();
    out.extend(middle(a, b).unwrap_or_else(|| {
        let removed = a.iter().map(|l| Line::Removed(l));
        removed.chain(b.iter().map(|l| Line::Added(l))).collect()
    }));
    out.extend(old[old.len() - end..].iter().map(|l| Line::Same(l)));
    out
}

/// The shortest way from `old` to `new` (Myers): `reached[k]` is how far one gets in `old` with a number of changes
/// if `k` more lines were removed than added. `None` if it takes too many changes.
fn middle<'a>(old: &[&'a str], new: &[&'a str]) -> Option<Vec<Line<'a>>> {
    let (old_len, new_len) = (old.len(), new.len());
    let most = (old_len + new_len).min(MOST);
    // Diagonals from -most to most.
    let at = |k: isize| k.wrapping_add_unsigned(most + 1).cast_unsigned();
    let mut reached = vec![0_usize; 2 * most + 3];
    let mut steps: Vec<Vec<usize>> = Vec::new();
    for d in 0..=most {
        steps.push(reached[at(-d.cast_signed())..=at(d.cast_signed())].to_vec());
        let d = d.cast_signed();
        for k in (-d..=d).step_by(2) {
            let is_added = k == -d || (k != d && reached[at(k - 1)] < reached[at(k + 1)]);
            let mut x = if is_added {
                reached[at(k + 1)]
            } else {
                reached[at(k - 1)] + 1
            };
            let Some(mut y) = x.checked_add_signed(-k) else {
                continue;
            };
            while x < old_len && y < new_len && old[x] == new[y] {
                (x, y) = (x + 1, y + 1);
            }
            reached[at(k)] = x;
            if x >= old_len && y >= new_len {
                return Some(way_back(old, new, &steps));
            }
        }
    }
    None
}

/// From the end to the start, along what was reached with one change less each time.
fn way_back<'a>(old: &[&'a str], new: &[&'a str], steps: &[Vec<usize>]) -> Vec<Line<'a>> {
    let (mut x, mut y) = (old.len(), new.len());
    let mut out = Vec::new();
    for (d, reached) in steps.iter().enumerate().rev() {
        let d = d.cast_signed();
        let k = x.cast_signed() - y.cast_signed();
        // `reached` has the diagonals from -d to d.
        let get = |k: isize| {
            usize::try_from(k + d)
                .ok()
                .and_then(|i| reached.get(i))
                .copied()
        };
        let before = match (get(k - 1), get(k + 1)) {
            _ if d == 0 => None,
            (left, right) if k == -d || (k != d && left < right) => right.map(|x| (x, k + 1)),
            (left, _) => left.map(|x| (x, k - 1)),
        };
        let (from_x, from_y) = before.map_or((0, 0), |(x, k)| (x, x.saturating_add_signed(-k)));
        while x > from_x && y > from_y {
            (x, y) = (x - 1, y - 1);
            out.push(Line::Same(old[x]));
        }
        if d > 0 {
            if y > from_y {
                y -= 1;
                out.push(Line::Added(new[y]));
            } else if x > from_x {
                x -= 1;
                out.push(Line::Removed(old[x]));
            }
        }
    }
    out.reverse();
    out
}

/// What `git diff` prints below the names of the files: `@@ -1,3 +1,4 @@`, then lines with ` `, `-` or `+` in front.
pub(crate) fn unified(old: &str, new: &str) -> Vec<String> {
    let lines = lines(old, new);
    let changed: Vec<usize> = (lines.iter().enumerate())
        .filter(|(_, line)| !matches!(line, Line::Same(_)))
        .map(|(i, _)| i)
        .collect();
    let mut parts: Vec<std::ops::Range<usize>> = Vec::new();
    for i in changed {
        let around = i.saturating_sub(CONTEXT)..(i + CONTEXT + 1).min(lines.len());
        match parts.last_mut() {
            Some(part) if around.start <= part.end => part.end = around.end,
            _ => parts.push(around),
        }
    }
    let mut out = Vec::new();
    // How many lines of each are before the part.
    let (mut in_old, mut in_new, mut done) = (0, 0, 0);
    for part in parts {
        let count = |lines: &[Line]| {
            let added = lines.iter().filter(|l| matches!(l, Line::Added(_))).count();
            let removed = lines
                .iter()
                .filter(|l| matches!(l, Line::Removed(_)))
                .count();
            (lines.len() - added, lines.len() - removed)
        };
        let before = count(&lines[done..part.start]);
        (in_old, in_new) = (in_old + before.0, in_new + before.1);
        let own = count(&lines[part.clone()]);
        // An empty part is after a line, not at one.
        let start = |before: usize, count: usize| before + usize::from(count > 0);
        out.push(format!(
            "@@ -{},{} +{},{} @@",
            start(in_old, own.0),
            own.0,
            start(in_new, own.1),
            own.1
        ));
        out.extend(lines[part.clone()].iter().map(|line| match line {
            Line::Same(text) => format!(" {text}"),
            Line::Removed(text) => format!("-{text}"),
            Line::Added(text) => format!("+{text}"),
        }));
        (in_old, in_new, done) = (in_old + own.0, in_new + own.1, part.end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applying the differences gives both texts again.
    fn check(old: &str, new: &str) -> usize {
        let lines = lines(old, new);
        let side = |hidden: fn(&Line) -> bool| -> Vec<&str> {
            (lines.iter().filter(|line| !hidden(line)))
                .map(|line| match line {
                    Line::Same(text) | Line::Removed(text) | Line::Added(text) => *text,
                })
                .collect()
        };
        assert_eq!(
            side(|l| matches!(l, Line::Added(_))),
            old.lines().collect::<Vec<_>>()
        );
        assert_eq!(
            side(|l| matches!(l, Line::Removed(_))),
            new.lines().collect::<Vec<_>>()
        );
        lines
            .iter()
            .filter(|line| !matches!(line, Line::Same(_)))
            .count()
    }

    #[test]
    fn shortest_differences() {
        assert_eq!(check("", ""), 0);
        assert_eq!(check("a\nb", "a\nb"), 0);
        assert_eq!(check("", "a\nb"), 2);
        assert_eq!(check("a\nb", ""), 2);
        assert_eq!(check("a\nb\nc", "a\nx\nc\nd"), 3);
        assert_eq!(
            check("a\nb\nc\na\nb\nb\na", "c\nb\na\nb\na\nc"),
            5,
            "Myers' example"
        );
        // All pairs of short texts, against the longest common subsequence.
        let texts: Vec<String> = (0..243_u32)
            .map(|i| {
                (0..5)
                    .map(|k| ["a\n", "b\n", ""][(i / 3_u32.pow(k) % 3) as usize])
                    .collect()
            })
            .collect();
        for old in texts.iter().step_by(5) {
            for new in &texts {
                let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
                let mut common = vec![vec![0; b.len() + 1]; a.len() + 1];
                for i in 0..a.len() {
                    for j in 0..b.len() {
                        common[i + 1][j + 1] = if a[i] == b[j] {
                            common[i][j] + 1
                        } else {
                            common[i][j + 1].max(common[i + 1][j])
                        };
                    }
                }
                let least = a.len() + b.len() - 2 * common[a.len()][b.len()];
                assert_eq!(check(old, new), least, "{old:?} {new:?}");
            }
        }
    }

    #[test]
    fn very_different_texts() {
        let text = |name: &str| (0..3000).fold(String::new(), |out, i| format!("{out}{name}{i}\n"));
        let (old, new) = (
            format!("start\n{}end", text("a")),
            format!("start\n{}end", text("b")),
        );
        assert_eq!(check(&old, &new), 6000);
    }

    /// As `git diff` writes them.
    #[test]
    fn unified_parts() {
        let old = (1..=20).fold(String::new(), |out, i| format!("{out}{i}\n"));
        let new = old
            .replace("\n5\n", "\nfive\n")
            .replace("\n17\n", "\n")
            .replace("20\n", "20\n21\n");
        assert_eq!(
            unified(&old, &new),
            [
                "@@ -2,7 +2,7 @@",
                " 2",
                " 3",
                " 4",
                "-5",
                "+five",
                " 6",
                " 7",
                " 8",
                "@@ -14,7 +14,7 @@",
                " 14",
                " 15",
                " 16",
                "-17",
                " 18",
                " 19",
                " 20",
                "+21",
            ]
        );
        assert_eq!(unified("", "a\nb"), ["@@ -0,0 +1,2 @@", "+a", "+b"]);
        assert_eq!(unified("a", ""), ["@@ -1,1 +0,0 @@", "-a"]);
        assert_eq!(unified("a", "a"), [""; 0]);
    }
}
