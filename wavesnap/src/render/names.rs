//! Abbreviations of a view, and the legend that explains them.

use std::cell::RefCell;
use std::collections::BTreeSet;

use super::plot::one_line;
use crate::diff::field_name;
use crate::recording::Recording;
use crate::signal::SignalDecl;
use crate::view::View;

/// Between the columns of a legend, in characters.
const GAP: usize = 3;

/// Shortens names, and remembers which ones, for the legend.
pub(super) struct Names<'a> {
    view: &'a View,
    recordings: Vec<&'a Recording>,
    used: RefCell<BTreeSet<&'a str>>,
}

impl<'a> Names<'a> {
    pub(super) fn new(view: &'a View, recordings: Vec<&'a Recording>) -> Self {
        Self {
            view,
            recordings,
            used: RefCell::default(),
        }
    }

    /// The abbreviation of a signal, participant or message, if it has one.
    pub(super) fn short(&self, name: &str) -> String {
        match self.view.abbreviations.iter().find(|(n, _)| **n == *name) {
            Some((name, short)) => {
                self.used.borrow_mut().insert(name);
                short.to_string()
            }
            None => name.to_owned(),
        }
    }

    /// A signal and its unit, if that isn't in the legend: `level [l]`.
    pub(super) fn signal(&self, decl: &SignalDecl) -> String {
        let path = decl.path.as_str();
        let short = self.short(path);
        match &decl.unit {
            Some(unit) if self.unit(path).is_none() => format!("{short} [{}]", one_line(unit)),
            _ => short,
        }
    }

    /// A field of a message, by its path (`open.position`) or its name, and its unit, if that isn't in
    /// the legend.
    pub(super) fn field(&self, decl: &SignalDecl) -> (String, Option<String>) {
        let (path, name) = (decl.path.as_str(), field_name(decl));
        let known = |n: &str| self.view.abbreviations.iter().any(|(full, _)| **full == *n);
        let key = if known(path) { path } else { name };
        let unit = decl.unit.as_deref().filter(|_| self.unit(key).is_none());
        (self.short(key), unit.map(one_line))
    }

    /// The unit that the legend gives for `name`: of an abbreviated signal, or of the fields of that
    /// name if they all have the same.
    fn unit(&self, name: &str) -> Option<String> {
        if !self.view.abbreviations.iter().any(|(n, _)| **n == *name) {
            return None;
        }
        let mut units = (self.recordings.iter())
            .flat_map(|w| w.signals().iter().chain(w.fields()))
            .filter(|d| d.path.as_str() == name || field_name(d) == name)
            .map(|d| d.unit.as_deref());
        let first = units.next()??;
        units.all(|u| u == Some(first)).then(|| one_line(first))
    }

    /// `(abbreviation, meaning)` of those that were used, in the order of the view.
    pub(super) fn legend(&self) -> Vec<(String, String)> {
        let used = self.used.borrow();
        (self.view.abbreviations.iter())
            .filter(|(name, _)| used.contains(&**name))
            .map(|(name, short)| {
                let unit = self
                    .unit(name)
                    .map_or_else(String::new, |u| format!(" [{u}]"));
                (short.to_string(), format!("{name}{unit}"))
            })
            .collect()
    }
}

/// Where the entries of a legend go: as many columns as fit into `width`, each as wide as its longest
/// entry, filled from top to bottom.
pub(super) struct Columns {
    /// Lines, each with the entries that stand next to each other.
    pub(super) lines: Vec<Vec<Place>>,
    /// What all of them take. More than allowed only if a single entry does.
    pub(super) width: usize,
}

/// An entry with the positions of its abbreviation and its meaning, in characters.
pub(super) struct Place {
    pub(super) x: usize,
    pub(super) short: String,
    pub(super) meaning_x: usize,
    pub(super) meaning: String,
}

impl Columns {
    pub(super) fn new(entries: &[(String, String)], width: usize) -> Self {
        let chars = |s: &str| s.chars().count();
        // Widths of the abbreviations and of the meanings, per column.
        let widths = |rows: usize| -> Vec<(usize, usize)> {
            (entries.chunks(rows))
                .map(|column| {
                    let widest = |f: fn(&(String, String)) -> &str| {
                        column.iter().map(|e| chars(f(e))).max().unwrap_or(0)
                    };
                    (widest(|e| &e.0) + 2, widest(|e| &e.1))
                })
                .collect()
        };
        let total = |widths: &[(usize, usize)]| -> usize {
            widths.iter().map(|(a, b)| a + b).sum::<usize>() + GAP * widths.len().saturating_sub(1)
        };
        let rows = (1..=entries.len())
            .find(|&rows| total(&widths(rows)) <= width)
            .unwrap_or(entries.len());
        let mut lines: Vec<Vec<Place>> = (0..rows).map(|_| Vec::new()).collect();
        if entries.is_empty() {
            return Self { lines, width: 0 };
        }
        let widths = widths(rows);
        let mut x = 0;
        for (column, (short_width, meaning_width)) in entries.chunks(rows).zip(&widths) {
            for (line, (short, meaning)) in lines.iter_mut().zip(column) {
                line.push(Place {
                    x,
                    short: short.clone(),
                    meaning_x: x + short_width,
                    meaning: meaning.clone(),
                });
            }
            x += short_width + meaning_width + GAP;
        }
        Self {
            lines,
            width: total(&widths),
        }
    }

    /// For the terminal.
    pub(super) fn text(&self) -> Vec<String> {
        (self.lines.iter())
            .map(|line| {
                let mut out = String::new();
                for place in line {
                    for (x, text) in [(place.x, &place.short), (place.meaning_x, &place.meaning)] {
                        let gap = x.saturating_sub(out.chars().count());
                        out.push_str(&" ".repeat(gap));
                        out.push_str(text);
                    }
                }
                out
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::{Recorder, Timebase};

    fn entries(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        (pairs.iter())
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn a_legend_uses_the_width() {
        let entries = entries(&[
            ("PLC", "controller"),
            ("n", "speed [rpm]"),
            ("STW", "control"),
        ]);
        let text = |width| Columns::new(&entries, width).text();
        assert_eq!(
            text(80),
            ["PLC  controller   n  speed [rpm]   STW  control"]
        );
        assert_eq!(
            text(40),
            ["PLC  controller    STW  control", "n    speed [rpm]"]
        );
        assert_eq!(text(5).len(), 3, "one below the other");
        assert_eq!(Columns::new(&[], 10).text(), [""; 0]);
    }

    /// A unit is in the legend or with the value, never in both and never in neither.
    #[test]
    fn units_are_in_the_legend_if_they_are_clear() {
        let mut rec = Recorder::new(Timebase::ticks());
        let speed = rec.int::<u8>("speed");
        rec.unit(speed, "rpm");
        for (name, unit) in [("a", "ms"), ("b", "s")] {
            rec.message_with("x", "y", name, &(), |s, ()| {
                s.field("time", 1_u8).unit(unit);
                s.field("ramp", 1_u8).unit("ms");
                s.field("count", 1_u8);
            });
        }
        let w = rec.finish();
        let field = |path: &str| w.fields().iter().find(|d| d.path.as_str() == path).unwrap();
        let plain = View::default();
        let names = Names::new(&plain, vec![&w]);
        assert_eq!(names.signal(&w.signals()[0]), "speed [rpm]");
        assert_eq!(
            names.field(field("a.ramp")),
            ("ramp".into(), Some("ms".into()))
        );
        assert_eq!(names.legend(), []);

        let view = View::default()
            .abbreviate("speed", "n")
            .abbreviate("time", "t")
            .abbreviate("ramp", "r")
            .abbreviate("b.count", "c")
            .abbreviate("x", "unused");
        let names = Names::new(&view, vec![&w]);
        assert_eq!(names.signal(&w.signals()[0]), "n");
        // Two messages have it in different units.
        assert_eq!(
            names.field(field("a.time")),
            ("t".into(), Some("ms".into()))
        );
        assert_eq!(names.field(field("a.ramp")), ("r".into(), None));
        // Only that of one message is abbreviated.
        assert_eq!(names.field(field("a.count")), ("count".into(), None));
        assert_eq!(names.field(field("b.count")), ("c".into(), None));
        assert_eq!(
            names.legend(),
            entries(&[
                ("n", "speed [rpm]"),
                ("t", "time"),
                ("r", "ramp [ms]"),
                ("c", "b.count")
            ])
        );
    }

    proptest! {
        /// Entries never overlap, and only a single one can be wider than allowed.
        #[test]
        fn no_entry_overflows(lens in prop::collection::vec((1..9usize, 1..40usize), 1..30), width in 1..160usize) {
            let entries: Vec<_> = lens.iter().map(|(a, b)| ("a".repeat(*a), "b".repeat(*b))).collect();
            let columns = Columns::new(&entries, width);
            prop_assert_eq!(columns.lines.iter().map(Vec::len).sum::<usize>(), entries.len());
            let mut right = 0;
            for line in &columns.lines {
                let mut free = 0;
                for p in line {
                    prop_assert!(p.x >= free && p.meaning_x > p.x + p.short.len());
                    free = p.meaning_x + p.meaning.len() + 1;
                    right = right.max(free - 1);
                }
            }
            prop_assert_eq!(right, columns.width);
            prop_assert!(columns.width <= width || columns.lines.iter().all(|l| l.len() == 1));
        }
    }
}
