//! How log entries are written, below plots and tables.

use std::fmt::Write as _;

use super::TermOptions;
use super::diagram::{fails, pair, wash};
use super::plot::{TimeLabels, one_line};
use super::svg::{CHAR, FONT, MARGIN, n, text, wrap};
use super::table::{Mark, NEW, OLD, html_text};
use crate::align::Pair;
use crate::diff::{LogDiff, log_pairs};
use crate::recording::{LogEntry, Recording};
use crate::time::Tick;

/// A drawing has at most this many log entries.
const MAX_ENTRIES: usize = 20;

/// Of the circle around a number.
pub(super) const RADIUS: f64 = 8.0;

/// An entry of one or two recordings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    /// When it was logged in the accepted recording; the same as `new` if there is no other.
    pub(super) old: Option<Tick>,
    pub(super) new: Option<Tick>,
    text: String,
}

impl Entry {
    /// One that differs.
    pub(super) fn of_diff(old: &Recording, new: &Recording, diff: &LogDiff) -> Self {
        match *diff {
            LogDiff::Removed(i) => Self::of(Some(&old.log()[i]), None),
            LogDiff::Added(j) => Self::of(None, Some(&new.log()[j])),
            LogDiff::Moved { old: i, new: j } => Self::of(Some(&old.log()[i]), Some(&new.log()[j])),
        }
    }

    fn of(old: Option<&LogEntry>, new: Option<&LogEntry>) -> Self {
        Entry {
            old: old.map(|e| e.tick),
            new: new.map(|e| e.tick),
            text: new.or(old).map(|e| one_line(&e.text)).unwrap_or_default(),
        }
    }

    pub(super) fn mark(&self) -> Mark {
        match (self.old, self.new) {
            (Some(_), None) => Mark::Gone,
            (None, _) => Mark::New,
            _ => Mark::Same,
        }
    }

    pub(super) fn differs(&self) -> bool {
        self.old != self.new
    }

    /// Both ticks, if they aren't the same.
    pub(super) fn moved(&self) -> Option<(Tick, Tick)> {
        Some((self.old?, self.new?)).filter(|(old, new)| old != new)
    }

    /// When, as text: the accepted time if it is another one, and the time with its unit.
    fn times(&self, labels: &TimeLabels) -> (Option<String>, String) {
        let tick = self.new.or(self.old).unwrap_or(Tick(0));
        let old = self.moved().map(|(old, _)| labels.label(old));
        (old, labels.length(tick.0))
    }

    /// `1500 → 1700 ms  alarm`, or `- 1500 ms  alarm`.
    pub(super) fn terminal(&self, labels: &TimeLabels, opts: &TermOptions) -> String {
        let paint = |text: &str, code: &str| {
            if opts.color {
                format!("\x1b[{code}m{text}\x1b[0m")
            } else {
                text.to_owned()
            }
        };
        let (old, time) = self.times(labels);
        let text = &self.text;
        match (self.mark(), old) {
            (Mark::Gone, _) => paint(&format!("- {time}  {text}"), OLD),
            (Mark::New, _) => paint(&format!("+ {time}  {text}"), NEW),
            (Mark::Same, None) => format!("{time}  {text}"),
            (Mark::Same, Some(old)) => {
                let arrow = if opts.ascii { "->" } else { "→" };
                let (old, time) = (paint(&old, OLD), paint(&time, NEW));
                format!("{old} {arrow} {time}  {text}")
            }
        }
    }

    /// A paragraph.
    pub(super) fn html(&self, labels: &TimeLabels) -> String {
        let (old, time) = self.times(labels);
        let text = html_text(&self.text);
        let content = match (self.mark(), old) {
            (Mark::Gone, _) => format!("<span class=\"gone\">- {time}  {text}</span>"),
            (Mark::New, _) => format!("<span class=\"fresh\">+ {time}  {text}</span>"),
            (Mark::Same, None) => format!("{time}  {text}"),
            (Mark::Same, Some(old)) => {
                format!("<span class=\"fails\"><del>{old}</del> <ins>{time}</ins></span>  {text}")
            }
        };
        format!("<p class=\"log\">log  {content}</p>\n")
    }

    /// Lines from `x` on below `y`, in an image `width` wide. Returns the y of the last one.
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    pub(super) fn svg(
        &self,
        body: &mut String,
        labels: &TimeLabels,
        x: f64,
        y: f64,
        width: f64,
    ) -> f64 {
        let chars = |x: f64| ((width - MARGIN - x) / CHAR).max(20.0);
        let count = |s: &str| s.chars().count();
        let mut y = y + FONT + 6.0;
        let (old, time) = self.times(labels);
        let class = match self.mark() {
            Mark::Same => "",
            Mark::Gone => "gone",
            Mark::New => "fresh",
        };
        let mut start = x;
        let first = if let Some(old) = old {
            fails(body, x, y, count(&old) + 1 + count(&time));
            pair(body, x, y, [&old, &time], None);
            start += (count(&old) + count(&time) + 3) as f64 * CHAR;
            self.text.clone()
        } else {
            let sign = self.mark().sign().trim_start();
            format!("{sign}{time}  {}", self.text)
        };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a few characters"
        )]
        let lines = wrap(&first, chars(start) as usize);
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                y += FONT + 4.0;
            }
            if !class.is_empty() {
                wash(body, class, start, y, count(line));
            }
            text(body, start, y, class, line);
        }
        y
    }
}

/// All entries of `new`, in their order; with `old`, also those that are only there.
pub(super) fn entries(old: Option<&Recording>, new: &Recording) -> Vec<Entry> {
    let Some(old) = old else {
        return (new.log().iter())
            .map(|e| Entry::of(Some(e), Some(e)))
            .collect();
    };
    (log_pairs(old, new).into_iter())
        .map(|pair| match pair {
            Pair::Both(i, j) => Entry::of(Some(&old.log()[i]), Some(&new.log()[j])),
            Pair::Gone(i) => Entry::of(Some(&old.log()[i]), None),
            Pair::New(j) => Entry::of(None, Some(&new.log()[j])),
        })
        .collect()
}

/// Those that a drawing has room for, and a line about the others. If there are too many, those that differ
/// come first.
pub(super) fn that_fit(mut entries: Vec<Entry>) -> (Vec<Entry>, Option<String>) {
    let mut what = "log entries";
    if entries.len() > MAX_ENTRIES && entries.iter().any(Entry::differs) {
        entries.retain(Entry::differs);
        what = "log entries that differ";
    }
    let more = entries.len().saturating_sub(MAX_ENTRIES);
    entries.truncate(MAX_ENTRIES);
    (
        entries,
        (more > 0).then(|| format!("and {more} more {what}")),
    )
}

/// A number in a circle around `(x, y)`.
pub(super) fn number(body: &mut String, class: &str, x: f64, y: f64, number: usize) {
    let _ = write!(
        body,
        r#"<circle class="number {class}" cx="{}" cy="{}" r="{}"/>"#,
        n(x),
        n(y),
        n(RADIUS),
    );
    let _ = write!(
        body,
        r#"<text class="{class}" x="{}" y="{}" text-anchor="middle">{number}</text>"#,
        n(x),
        n(y + FONT * 0.35),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{document, document_diff, terminal, terminal_diff};
    use crate::{Recorder, Sequence, Table, Timebase, View, diff};

    /// A signal and `entries` in 30 cycles of 100 ms.
    fn record(entries: &[(u64, &str)]) -> Recording {
        let period = std::time::Duration::from_millis(100);
        let mut rec = Recorder::new(Timebase::cycles(period));
        let on = rec.bool("on");
        rec.set(on, false);
        rec.message("a", "b", "m");
        for (tick, text) in entries {
            rec.tick(*tick);
            rec.log(text);
        }
        rec.tick(29);
        rec.finish()
    }

    /// One that stays, one that is late, one that is gone, and one that is new.
    fn changed() -> (Recording, Recording) {
        let old = record(&[(4, "start"), (15, "alarm"), (25, "ack")]);
        (old, record(&[(4, "start"), (17, "alarm"), (28, "stop")]))
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn a_plot_has_numbers_and_texts() {
        let (old, new) = changed();
        let (view, opts) = (View::default(), TermOptions::default().width(41));
        let text = terminal(&old, &view, &opts);
        assert_eq!(
            lines(&text),
            [
                "log                     1    2    3",
                "on               1 ┤",
                "                 0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                   └┬──────⋯─┬──⋯─┬────",
                "ms (100ms/cycle)    0        1500 2500",
                "1  400 ms  start",
                "2  1500 ms  alarm",
                "3  2500 ms  ack",
                "0 ms  a -> b: m",
            ],
            "{text}"
        );
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &view, &opts);
        assert_eq!(
            lines(&text),
            [
                "log                    2 2       3  4",
                "on               1 ┤",
                "                 0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                   └─⋯─┬────┬─────────",
                "ms (100ms/cycle)       1500 2000",
                "showing 600–3000 ms of 0–3000 ms",
                "1  400 ms  start",
                "2  1500 → 1700 ms  alarm",
                "3  - 2500 ms  ack",
                "4  + 2800 ms  stop",
            ],
            "{text}"
        );
    }

    #[test]
    fn a_table_lists_what_differs() {
        let (old, new) = changed();
        let d = diff(&old, &new);
        let view = View::of(Table::of(["on"]));
        let listed = |opts: &TermOptions| -> Vec<String> {
            let text = terminal_diff(&old, &new, &d, &view, opts);
            let log = text.lines().filter(|l| l.starts_with("log"));
            log.map(str::to_owned).collect()
        };
        let opts = TermOptions::default();
        assert_eq!(
            listed(&opts),
            [
                "log  1500 → 1700 ms  alarm",
                "log  - 2500 ms  ack",
                "log  + 2800 ms  stop"
            ]
        );
        assert_eq!(
            listed(&opts.clone().ascii(true))[0],
            "log  1500 -> 1700 ms  alarm"
        );
        assert_eq!(
            listed(&opts.color(true))[..2],
            [
                "log  \x1b[31m1500\x1b[0m → \x1b[32m1700 ms\x1b[0m  alarm",
                "log  \x1b[31m- 2500 ms  ack\x1b[0m"
            ]
        );
        let html = document_diff(&old, &new, &d, &view).text;
        for line in [
            "<p class=\"log\">log  <span class=\"fails\"><del>1500</del> <ins>1700 ms</ins></span>  alarm</p>",
            "<p class=\"log\">log  <span class=\"gone\">- 2500 ms  ack</span></p>",
            "<p class=\"log\">log  <span class=\"fresh\">+ 2800 ms  stop</span></p>",
        ] {
            assert!(html.contains(line), "{html}");
        }
    }

    /// In a sequence diagram, the order counts.
    #[test]
    fn a_sequence_diagram_has_a_row_for_each() {
        let (old, new) = changed();
        let view = View::of(Sequence::all());
        let opts = TermOptions::default();
        assert_eq!(
            lines(&terminal(&old, &view, &opts)),
            [
                "@ [ms]  Δ [ms]   a           b",
                "0       0        │     m     │",
                "                 │──────────►│",
                "400     400      ┄┄┄ start ┄┄┄",
                "1500    1100     ┄┄┄ alarm ┄┄┄",
                "2500    1000     ┄┄┄┄ ack ┄┄┄┄",
                "3000    500      ┴           ┴",
                "constant: on = 0",
            ]
        );
        let text = terminal_diff(
            &old,
            &new,
            &diff(&old, &new),
            &view,
            &opts.clone().ascii(true),
        );
        assert_eq!(
            lines(&text),
            [
                "  @ [ms]  dt [ms]        a           b",
                "  0       0              |     m     |",
                "                         |---------->|",
                "  400     400            ... start ...",
                "  1700    1100 -> 1300   ... alarm ...",
                "- 2500    1000           .... ack ....",
                "+ 2800    1100           ... stop ....",
                "  3000    500 -> 200     +           +",
            ]
        );
        // Without a period, times are ticks.
        let entry = |old, new| Entry {
            old: Some(Tick(old)),
            new: Some(Tick(new)),
            text: "x".to_owned(),
        };
        let labels = TimeLabels::new(Timebase::ticks(), Tick(9));
        assert_eq!(entry(3, 3).terminal(&labels, &opts), "3 ticks  x");
        assert_eq!(entry(3, 5).terminal(&labels, &opts), "3 → 5 ticks  x");
        // It is only late.
        let late = record(&[(4, "start"), (16, "alarm"), (26, "ack")]);
        let text = terminal_diff(&old, &late, &diff(&old, &late), &view, &opts);
        assert_eq!(
            lines(&text),
            [
                "@ [ms]  Δ [ms]        a           b",
                "0       0             │     m     │",
                "                      │──────────►│",
                "400     400           ┄┄┄ start ┄┄┄",
                "1600    1100 → 1200   ┄┄┄ alarm ┄┄┄",
                "2600    1000          ┄┄┄┄ ack ┄┄┄┄",
                "3000    500 → 400     ┴           ┴",
            ]
        );
    }

    /// A representation of one's own chooses its entries. Those without a row are listed.
    #[test]
    fn only_alarms() {
        #[derive(Debug)]
        struct Alarms;
        impl crate::Representation for Alarms {
            fn output(&self) -> crate::Output {
                crate::Output::Drawing
            }
            fn sections(&self, _: &Recording) -> Vec<crate::Cut> {
                vec![crate::Cut::new(Tick(10), "later")]
            }
            fn draw(&self, section: &crate::Section, row: &mut crate::Row) {
                for (index, entry) in section.log().filter(|(_, e)| e.text.contains("alarm")) {
                    assert_eq!(entry, &section.recording().log()[index]);
                    row.start();
                    row.log(index);
                }
            }
        }
        let (view, opts) = (View::of(Alarms), TermOptions::default());
        let old = record(&[(4, "alarm 1"), (15, "start"), (25, "alarm 2")]);
        assert_eq!(view.check(&old), Ok(()));
        // There is no participant, so there is no line either.
        assert_eq!(
            lines(&terminal(&old, &view, &opts)),
            [
                "@ [ms]",
                "400     ┄┄ alarm 1 ┄┄",
                "2500    ┄┄ alarm 2 ┄┄",
                "3000",
                "constant: on = 0",
                "not shown: 1 message",
                "1500 ms  start",
            ]
        );
        let new = record(&[(4, "alarm 1"), (16, "start"), (25, "alarm 3")]);
        let d = diff(&old, &new);
        assert_eq!(
            lines(&terminal_diff(&old, &new, &d, &view, &opts)),
            [
                "  @ [ms]",
                "  400     ┄┄ alarm 1 ┄┄",
                "- 2500    ┄┄ alarm 2 ┄┄",
                "+ 2500    ┄┄ alarm 3 ┄┄",
                "  3000",
                "log  1500 → 1600 ms  start",
            ]
        );
        let svg = document_diff(&old, &new, &d, &view).text;
        assert!(
            svg.contains(">1500</text>") && svg.contains(">log</text>"),
            "{svg}"
        );
    }

    #[test]
    fn one_participant() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.message("plc", "plc", "m");
        rec.log("started");
        let w = rec.finish();
        let (view, opts) = (View::of(Sequence::all()), TermOptions::default());
        assert_eq!(
            lines(&terminal(&w, &view, &opts)),
            [
                "@ [tick]  Δ [tick]   plc",
                "0         0           │   m",
                "                      │◄─┘",
                "0         0         ┄┄ started ┄┄",
                "1         1           ┴",
            ]
        );
    }

    #[test]
    fn numbers_in_an_image() {
        let (old, new) = changed();
        let svg = document_diff(&old, &new, &diff(&old, &new), &View::default()).text;
        let count = |what: &str| svg.matches(what).count();
        // Next to the lines and next to the texts.
        assert_eq!(count("class=\"number blue\""), 2);
        assert_eq!(count("class=\"number gone\""), 2 + 1);
        assert_eq!(count("class=\"number fresh\""), 2 + 1);
        assert_eq!(count("class=\"number \""), 1);
        assert_eq!(
            count("class=\"gone-line\" d=\"M"),
            1 + 2,
            "one in the legend"
        );
        assert_eq!(count("class=\"fresh-line\" d=\"M"), 1 + 2);
        assert_eq!(count("class=\"differs\""), 1 + 1);
        assert!(svg.contains(">fails<"));
        // Without a log, the image doesn't change.
        assert!(
            !document(&record(&[]), &View::default())
                .text
                .contains("number")
        );
    }

    /// A line starts below all numbers that it would cross.
    #[test]
    fn numbers_at_the_same_time_are_below_each_other() {
        let svg = document(
            &record(&[(4, "a"), (4, "b"), (15, "c"), (4 + 20, "d")]),
            &View::default(),
        );
        let number = |text: &str| text.parse::<f64>().unwrap();
        let attribute = |element: &str, name: &str| {
            let (_, rest) = element.split_once(&format!(" {name}=\"")).unwrap();
            number(rest.split_once('"').unwrap().0)
        };
        let circles: Vec<(f64, f64)> = (svg.text.split("<circle").skip(1))
            .map(|c| (attribute(c, "cx"), attribute(c, "cy")))
            .take(4)
            .collect();
        let starts: Vec<f64> = (svg.text.split("log-line\" d=\"M").skip(1))
            .map(|d| number(d.split_once(' ').unwrap().1.split_once('V').unwrap().0))
            .collect();
        let [a, b, c, d] = circles[..] else {
            panic!("{circles:?}")
        };
        assert!(
            (a.0 - b.0).abs() < 0.1 && b.1 - a.1 >= 2.0 * RADIUS,
            "{circles:?}"
        );
        assert!(
            (a.1 - c.1).abs() < 0.1 && (a.1 - d.1).abs() < 0.1,
            "{circles:?}"
        );
        let below = |y: f64| y + RADIUS;
        assert_eq!(starts, [below(b.1), below(b.1), below(c.1), below(d.1)]);
    }

    #[test]
    fn a_picture_has_room_for_some() {
        let log = |count: u64, odd: u64| {
            let texts: Vec<String> = (0..count)
                .map(|i| format!("entry {}", if i == odd { 99 } else { i }))
                .collect();
            let entries: Vec<(u64, &str)> = texts.iter().map(|t| (3, t.as_str())).collect();
            record(&entries)
        };
        let fit = |old: Option<&Recording>, new: &Recording| {
            let (entries, more) = that_fit(entries(old, new));
            (entries.len(), more)
        };
        assert_eq!(fit(None, &log(20, 99)), (20, None));
        assert_eq!(
            fit(None, &log(23, 99)),
            (20, Some("and 3 more log entries".to_owned()))
        );
        // Those that differ come first.
        assert_eq!(fit(Some(&log(23, 99)), &log(23, 7)), (2, None));
        assert_eq!(
            fit(Some(&record(&[])), &log(22, 99)),
            (20, Some("and 2 more log entries that differ".to_owned()))
        );
    }
}
