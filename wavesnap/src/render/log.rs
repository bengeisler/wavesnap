//! How log entries are written, below plots and tables.

use std::fmt::{Display, Write as _};

use super::TermOptions;
use super::diagram::{Pair as PairOf, pair, wash};
use super::plot::{TimeLabels, one_line};
use super::sides::Sides;
use super::svg::{CHAR, FONT, MARGIN, n, text, wrap};
use super::table::Mark;
use crate::align::Pair;
use crate::diff::{Diff, LogDiff, log_pairs};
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
    pub(super) text: String,
}

impl Entry {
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
        (old, labels.since_start(tick))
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
        let sign = opts.sides.before(self.mark());
        let [first, second] = opts.sides.colors();
        match (self.mark(), old) {
            (Mark::Gone, _) => paint(&format!("{sign}{time}  {text}"), first),
            (Mark::New, _) => paint(&format!("{sign}{time}  {text}"), second),
            (Mark::Same, None) => format!("{time}  {text}"),
            (Mark::Same, Some(old)) => {
                let between = opts.sides.between(opts.ascii);
                let (old, time) = (paint(&old, first), paint(&time, second));
                format!("{old}{between}{time}  {text}")
            }
        }
    }

    /// Lines from `x` on below `y`, in an image `width` wide. Returns the y of the last one.
    #[allow(clippy::cast_precision_loss, reason = "pixel positions")]
    pub(super) fn svg(
        &self,
        body: &mut String,
        labels: &TimeLabels,
        sides: &Sides,
        [x, y]: [f64; 2],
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
            pair(body, [x, y], [&old, &time], None, PairOf::Fails);
            start += (count(&old) + count(&time) + 3) as f64 * CHAR;
            self.text.clone()
        } else {
            let sign = sides.before(self.mark());
            format!("{}{time}  {}", sign.trim_start(), self.text)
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

/// All entries of `new`, in their order; with `old`, also those that are only there. Of two recordings with names, one that
/// comes earlier or later within the tolerance is the same.
pub(super) fn entries(
    old: Option<(&Recording, &Diff)>,
    new: &Recording,
    sides: &Sides,
) -> Vec<Entry> {
    let Some((old, diff)) = old else {
        return (new.log().iter())
            .map(|e| Entry::of(Some(e), Some(e)))
            .collect();
    };
    let has_moved = |j: usize| {
        let is_it = |d: &LogDiff| matches!(d, LogDiff::Moved { actual, .. } if *actual == j);
        diff.log.iter().any(is_it)
    };
    (log_pairs(old, new).into_iter())
        .map(|pair| match pair {
            Pair::Both(_, j) if sides.are_named() && !has_moved(j) => {
                Entry::of(Some(&new.log()[j]), Some(&new.log()[j]))
            }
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

/// A line of the list below a plot.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Listed {
    /// The entry at this position.
    Entry(usize),
    /// So many entries that are the same, or only all earlier or later by the same time.
    Others(String),
}

/// The list of these entries. If some differ, those that say nothing new are summed up, unless `all` are wanted.
pub(super) fn listed(
    entries: &[Entry],
    labels: &TimeLabels,
    sides: &Sides,
    all: bool,
) -> Vec<Listed> {
    const LEAST: usize = 3;
    if all || !entries.iter().any(Entry::differs) {
        return (0..entries.len()).map(Listed::Entry).collect();
    }
    // By how many ticks an entry is later. `None`: only one recording has it.
    let later = |entry: &Entry| Some(i128::from(entry.new?.0) - i128::from(entry.old?.0));
    let mut out = Vec::new();
    let mut next = 0;
    for run in entries.chunk_by(|a, b| later(a).is_some() && later(a) == later(b)) {
        let positions = next..next + run.len();
        next = positions.end;
        let Some(by) = later(&run[0]).filter(|_| run.len() >= LEAST) else {
            out.extend(positions.map(Listed::Entry));
            continue;
        };
        let count = run.len();
        out.push(Listed::Others(if by == 0 {
            if sides.are_named() {
                format!("{count} entries agree")
            } else {
                format!("{count} unchanged entries")
            }
        } else {
            let length = labels.length(u64::try_from(by.unsigned_abs()).unwrap_or(u64::MAX));
            let how = if by > 0 { "later" } else { "earlier" };
            format!("{count} entries, {length} {how}")
        }));
    }
    out
}

/// A number or letter in a circle around `(x, y)`.
pub(super) fn number(body: &mut String, class: &str, x: f64, y: f64, number: impl Display) {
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
    use crate::{Recorder, SequenceDiagram, Table, Timebase, View, diff};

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
                "on               1 ┤    ┊    ┊    ┊",
                "                 0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                   └┬──────⋯─┬──⋯─┬────",
                "ms (100ms/cycle)    0        1500 2500",
                "1  400 ms  start",
                "2  1500 ms  alarm",
                "3  2500 ms  ack",
                "not shown: 1 message",
            ],
            "{text}"
        );
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &view, &opts);
        assert_eq!(
            lines(&text),
            [
                "log                   1       2      3 4",
                "                               2",
                "on               1 ┤  ┊       ┊┊     ┊ ┊",
                "                 0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                   └┬──────┬──────┬──────",
                "ms (100ms/cycle)    0      1000   2000",
                "1  400 ms  start",
                "2  1500 → 1700 ms  alarm",
                "3  - 2500 ms  ack",
                "4  + 2800 ms  stop",
            ],
            "{text}"
        );
    }

    /// A machine fills three bottles. If the second one is `bad`, it takes longer, and so the third one comes later.
    fn bottles(bad: bool, late: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(std::time::Duration::from_millis(10)));
        let step = rec.text("step");
        let mut t = 0;
        for bottle in 1..=3 {
            let is_bad = bad && bottle == 2;
            rec.tick(t);
            rec.set(step, "fill");
            rec.tick(t + 30);
            rec.set(step, "check");
            rec.tick(t + 34 + late);
            if is_bad {
                rec.log("too light");
                rec.log("removed");
            } else {
                rec.log(&format!("bottle {bottle} filled"));
            }
            t += if is_bad { 60 } else { 40 };
        }
        rec.tick(t);
        rec.finish()
    }

    #[test]
    fn a_table_has_a_column() {
        let view = View::of(Table::of(["step"]));
        let opts = TermOptions::default();
        let (old, new) = (bottles(false, 0), bottles(true, 0));
        let markdown = document(&old, &view).text;
        assert!(
            markdown.contains("| 300 | 100 | check | bottle 1 filled |"),
            "{markdown}"
        );
        assert!(!markdown.contains("\n340 ms"), "only once: {markdown}");
        let d = diff(&old, &new);
        assert_eq!(
            lines(&terminal_diff(&old, &new, &d, &view, &opts)),
            [
                "     @ [ms]   for [ms]  step   log",
                "          0        300  fill",
                "        300        100  check  bottle 1 filled",
                "        400        300  fill",
                "        700  100 → 300  check  - bottle 2 filled",
                "                               + too light",
                "                               + removed",
                "       1000        300  fill",
                "       1300        110  check  bottle 3 filled",
                "1210 → 1410          ■",
            ],
            "the last one is later only because its row is"
        );
        let html = document_diff(&old, &new, &d, &view).text;
        let cell = "<td class=\"log\"><div class=\"gone\">- bottle 2 filled</div><div class=\"fresh\">+ too light</div>";
        assert!(html.contains(cell), "{html}");

        let late = bottles(false, 2);
        let text = terminal_diff(&old, &late, &diff(&old, &late), &view, &opts);
        assert!(
            text.contains("check  after 40 → 60 ms: bottle 1 filled\n"),
            "{text}"
        );
    }

    /// Below a plot, entries that say nothing new are summed up, unless one wants to see all.
    #[test]
    fn a_plot_sums_up_what_says_nothing_new() {
        let (old, new) = (bottles(false, 0), bottles(true, 0));
        let record = |late: u64, more: &[(u64, &str)]| {
            let texts = ["a", "b", "c", "d", "e", "f", "g"];
            let all = (0..)
                .zip(texts)
                .map(|(i, text)| (i + if i < 3 { 0 } else { late }, text));
            let mut all: Vec<(u64, &str)> = all.chain(more.iter().copied()).collect();
            all.sort_unstable();
            record(&all)
        };
        let listed = |old: &Recording, new: &Recording, opts: &TermOptions| {
            let text = terminal_diff(old, new, &diff(old, new), &View::default(), opts);
            let lines = text.lines().skip_while(|line| !line.starts_with("ms"));
            lines.skip(1).take(4).map(str::to_owned).collect::<Vec<_>>()
        };
        let opts = TermOptions::default();
        let (a, b) = (record(0, &[]), record(5, &[(20, "alarm")]));
        assert_eq!(
            listed(&a, &b, &opts)[..3],
            [
                "⋯  3 unchanged entries",
                "⋯  4 entries, 500 ms later",
                "8  + 2000 ms  alarm"
            ]
        );
        assert_eq!(listed(&b, &a, &opts)[1], "⋯  4 entries, 500 ms earlier");
        assert_eq!(
            listed(&a, &b, &opts.clone().ascii(true))[0],
            ":  3 unchanged entries"
        );
        assert_eq!(listed(&a, &b, &opts.clone().context(true))[0], "1  0 ms  a");
        let svg = document_diff(&a, &b, &diff(&a, &b), &View::default()).text;
        assert!(svg.contains(">⋯ 4 entries, 500 ms later</text>"), "{svg}");
        // Two are not worth it.
        let few = listed(&old, &new, &opts);
        assert!(!few.iter().any(|line| line.contains('⋯')), "{few:?}");
    }

    /// One of two entries with the same text is missing, and not any of them.
    #[test]
    fn the_same_text_twice() {
        let (old, new) = (
            record(&[(3, "retry"), (8, "retry")]),
            record(&[(8, "retry")]),
        );
        let view = View::of(Table::of(["on"]));
        for (a, b, sign) in [(&old, &new, "- retry"), (&new, &old, "+ retry")] {
            let text = terminal_diff(a, b, &diff(a, b), &view, &TermOptions::default());
            assert_eq!(text.matches(sign).count(), 1, "{text}");
            assert!(
                text.matches("retry").count() == 2 && !text.contains("after"),
                "{text}"
            );
        }
    }

    #[test]
    fn very_many_in_one_row() {
        let entries: Vec<String> = (0..12).map(|i| format!("entry {i}")).collect();
        let record = |last: &str| {
            let mut entries: Vec<(u64, &str)> =
                (0..).zip(entries.iter().map(String::as_str)).collect();
            entries.push((20, last));
            record(&entries)
        };
        let (old, new) = (record("done"), record("failed"));
        let view = View::of(Table::of(["on"]));
        let text = terminal_diff(
            &old,
            &new,
            &diff(&old, &new),
            &view,
            &TermOptions::default(),
        );
        let log: Vec<&str> = text
            .lines()
            .skip(1)
            .filter_map(|l| l.rsplit("  ").next())
            .collect();
        assert_eq!(
            log[3..8],
            ["entry 3", "entry 4", "- done", "+ failed", "7 more"],
            "{text}"
        );
    }

    /// If a table of one's own has no column for it, the log is named, and the page shows it.
    #[test]
    fn a_table_without_the_column() {
        #[derive(Debug)]
        struct Steps;
        impl crate::representation::Representation for Steps {
            fn sections(&self, recording: &Recording) -> Vec<crate::representation::Cut> {
                recording.cuts_at_changes(["step"])
            }
            fn draw(
                &self,
                _: &crate::representation::Section,
                row: &mut crate::representation::Row,
            ) {
                row.value("step");
                row.duration();
            }
        }
        let (old, new, view) = (bottles(false, 0), bottles(true, 0), View::of(Steps));
        let text = terminal_diff(
            &old,
            &new,
            &diff(&old, &new),
            &view,
            &TermOptions::default(),
        );
        assert!(
            text.contains("\nalso differs, not in this picture: log\n"),
            "{text}"
        );
        let page = crate::render::interactive(Some(&old), &new, &view);
        let (_, elsewhere) = page.split_once("\"elsewhere\":{").unwrap();
        assert!(elsewhere.contains("bottle 2 filled"), "{elsewhere}");
    }

    /// In a sequence diagram, the order counts.
    #[test]
    fn a_sequence_diagram_has_a_row_for_each() {
        let (old, new) = changed();
        let view = View::of(SequenceDiagram::all());
        let opts = TermOptions::default();
        assert_eq!(
            lines(&terminal(&old, &view, &opts)),
            [
                "@ [ms]  Δ [ms]   a           b",
                "0       0        │──── m ───►│",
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
                "  0       0              |---- m --->|",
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
                "0       0             │──── m ───►│",
                "400     400           ┄┄┄ start ┄┄┄",
                "1600    1100 → 1200   ┄┄┄ alarm ┄┄┄",
                "2600    1000          ┄┄┄┄ ack ┄┄┄┄",
                "3000    500 → 400     ┴           ┴",
            ]
        );
    }

    /// A representation of one's own chooses its entries. Those without a row are only counted, and named if they differ.
    #[test]
    fn only_alarms() {
        #[derive(Debug)]
        struct Alarms;
        impl crate::representation::Representation for Alarms {
            fn output(&self) -> crate::representation::Output {
                crate::representation::Output::Drawing
            }
            fn sections(&self, _: &Recording) -> Vec<crate::representation::Cut> {
                vec![crate::representation::Cut::new(Tick(10), "later")]
            }
            fn draw(
                &self,
                section: &crate::representation::Section,
                row: &mut crate::representation::Row,
            ) {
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
                "not shown: 1 message, 1 log entry",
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
                "also differs, not in this picture: log",
            ]
        );
        let svg = document_diff(&old, &new, &d, &view).text;
        assert!(
            svg.contains(">also differs, not in this picture: log</text>"),
            "{svg}"
        );
    }

    #[test]
    fn one_participant() {
        let mut rec = Recorder::new(Timebase::ticks());
        rec.message("plc", "plc", "m");
        rec.log("started");
        let w = rec.finish();
        let (view, opts) = (View::of(SequenceDiagram::all()), TermOptions::default());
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
        // Only the signals have a background, but the texts below do as well.
        assert_eq!(count("class=\"differs\""), 1, "in the legend");
        assert!(svg.contains(">fails<"));
        // Without a log, the image doesn't change.
        assert!(
            !document(&record(&[]), &View::default())
                .text
                .contains("number")
        );
    }

    /// Texts of an image as `(left, right, baseline, content)`.
    #[allow(clippy::cast_precision_loss, reason = "short texts")]
    fn texts(svg: &str) -> Vec<(f64, f64, f64, String)> {
        (svg.split("<text").skip(1))
            .map(|t| {
                let (attributes, rest) = t.split_once('>').unwrap();
                let content = rest.split_once("</text>").unwrap().0.to_owned();
                let of = |name: &str| -> f64 {
                    let (_, rest) = attributes.split_once(&format!(" {name}=\"")).unwrap();
                    rest.split_once('"').unwrap().0.parse().unwrap()
                };
                let width = content.chars().count() as f64 * CHAR;
                let x = match attributes {
                    a if a.contains("middle") => of("x") - width / 2.0,
                    a if a.contains("\"end\"") => of("x") - width,
                    _ => of("x"),
                };
                (x, x + width, of("y"), content)
            })
            .collect()
    }

    /// Below a plot: the number, both times, and the text, in as many lines as it needs.
    #[test]
    fn texts_below_a_plot_have_their_place() {
        let long = "a long text with many words ".repeat(12);
        let old = record(&[(4, "start"), (15, long.trim_end()), (25, "gone")]);
        let new = record(&[(4, "start"), (17, long.trim_end())]);
        let svg = document_diff(&old, &new, &diff(&old, &new), &View::default()).text;
        let near = |a: f64, b: f64| (a - b).abs() < 0.3;
        let all = texts(&svg);
        let (_, width) = svg.split_once(" width=\"").unwrap();
        let width: f64 = width.split_once('"').unwrap().0.parse().unwrap();
        let (_, height) = svg.split_once(" height=\"").unwrap();
        let height: f64 = height.split_once('"').unwrap().0.parse().unwrap();
        for (left, right, y, content) in &all {
            assert!(
                *left >= 0.0 && *right <= width + 0.1 && *y < height,
                "{content}"
            );
        }
        // Two rows of numbers: above, and next to the texts. The latter are at the margin.
        let numbers: Vec<_> = (all.iter())
            .filter(|t| ["1", "2", "3"].contains(&&*t.3) && t.0 < 40.0)
            .collect();
        assert_eq!(numbers.len(), 3);
        for number in &numbers {
            assert!(
                near(f64::midpoint(number.0, number.1), MARGIN + RADIUS),
                "{number:?}"
            );
        }
        let line = |y: f64| -> Vec<_> { all.iter().filter(|t| (t.2 - y).abs() < 1.0).collect() };
        let start = MARGIN + 24.0;
        let first = line(numbers[0].2);
        assert!(
            near(first[1].0, start) && first[1].3 == "400 ms  start",
            "{first:?}"
        );
        let second = line(numbers[1].2);
        assert_eq!((&*second[1].3, &*second[2].3), ("1500", "1700 ms"));
        assert!(
            near(second[1].0, start) && near(second[2].0, second[1].1 + CHAR),
            "{second:?}"
        );
        assert!(near(second[3].0, second[2].1 + 2.0 * CHAR), "{second:?}");
        // As long as the image allows, and the next one below it, neither closer nor further.
        let lines: Vec<_> = all.iter().filter(|t| t.3.contains("words")).collect();
        assert!(
            lines.len() >= 2 && lines[0].1 > width - 12.0 * CHAR,
            "{lines:?}"
        );
        for pair in lines.windows(2) {
            assert!(near(pair[1].2 - pair[0].2, FONT + 4.0) && near(pair[1].0, pair[0].0));
        }
        let distance = FONT + 6.0;
        assert!(near(second[1].2 - first[1].2, distance));
        let third = line(numbers[2].2);
        assert_eq!(third[1].3, "- 2500 ms  gone");
        assert!(
            near(third[1].2 - lines[lines.len() - 1].2, distance),
            "{third:?}"
        );
        // Behind each of them is as much color as text.
        let washes = svg.matches("class=\"area gone\"").count();
        assert_eq!(
            (washes, svg.matches("class=\"area fresh\"").count()),
            (2, 1)
        );
    }

    /// The numbers and their lines are at the ticks, from the first row down to the axis.
    #[test]
    fn numbers_are_where_it_happened() {
        let svg = document(&record(&[(3, "a"), (3, "b"), (15, "c")]), &View::default()).text;
        let numbers_of = |element: &str, names: [&str; 2]| {
            names.map(|name| {
                let (_, rest) = element.split_once(&format!(" {name}=\"")).unwrap();
                rest.split_once('"').unwrap().0.parse::<f64>().unwrap()
            })
        };
        let axis = svg.split("<line class=\"axis\"").nth(1).unwrap();
        let ([x1, x2], [axis_y, _]) = (
            numbers_of(axis, ["x1", "x2"]),
            numbers_of(axis, ["y1", "y2"]),
        );
        let circles: Vec<[f64; 2]> = (svg.split("<circle").skip(1).take(3))
            .map(|c| numbers_of(c, ["cx", "cy"]))
            .collect();
        let near = |a: f64, b: f64| (a - b).abs() < 0.2;
        for (circle, tick) in circles.iter().zip([3.0, 3.0, 15.0]) {
            assert!(near(circle[0], x1 + (x2 - x1) * tick / 30.0), "{circle:?}");
        }
        // No title: they start at the margin, 20 pixels per row.
        let rows = circles.iter().map(|c| c[1] - MARGIN).collect::<Vec<_>>();
        assert!(
            near(rows[0], 10.0) && near(rows[1], 30.0) && near(rows[2], 10.0),
            "{rows:?}"
        );
        for line in svg.split("log-line\" d=\"M").skip(1) {
            let end = line.split_once('V').unwrap().1.split_once('"').unwrap().0;
            assert!(near(end.parse().unwrap(), axis_y), "{end}");
        }
        // The plots are below all rows.
        let grid = svg.split("class=\"grid\"").nth(1).unwrap();
        assert!(numbers_of(grid, ["y1", "y2"])[0] > MARGIN + 40.0);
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
            let d = old.map(|old| diff(old, new));
            let old = old.zip(d.as_ref());
            let (entries, more) = that_fit(entries(old, new, &Sides::default()));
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
