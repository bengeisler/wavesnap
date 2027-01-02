//! What the two recordings of a picture are called, and with which colors.
//!
//! In a snapshot test, one replaces the other. So they are `accepted` and `new`, and as in any diff, what is gone is red and
//! what is new is green. If a test compares two recordings with each other, nothing is gone or new. They have the names
//! from the test and neutral colors, and what agrees within the tolerance is gray.

use std::sync::Arc;

use super::table::Mark;
use crate::view::View;

/// Terminal colors of what is gone and new, and of two recordings with names.
const GONE_AND_NEW: [&str; 2] = ["31", "32"];
const FIRST_AND_SECOND: [&str; 2] = ["94", "35"];

/// The names of two recordings, or none if one is accepted and the other one new.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Sides(Option<[Arc<str>; 2]>);

impl Sides {
    pub(super) fn of(view: &View) -> Self {
        Self(view.names.as_ref().map(|names| {
            let [old, new] = names.each_ref();
            [Arc::from(&**old), Arc::from(&**new)]
        }))
    }

    /// Whether they are compared with each other, so that none of them replaces the other one.
    pub(super) fn are_named(&self) -> bool {
        self.0.is_some()
    }

    /// Of the expected and the actual recording.
    pub(super) fn names(&self) -> [&str; 2] {
        match &self.0 {
            Some([old, new]) => [old, new],
            None => ["accepted", "new"],
        }
    }

    /// How many characters the longer name has.
    pub(super) fn widest(&self) -> usize {
        let chars = self.names().map(|name| name.chars().count());
        chars[0].max(chars[1])
    }

    pub(super) fn name(&self, is_old: bool) -> &str {
        self.names()[usize::from(!is_old)]
    }

    /// What is said next to something that only one of them has.
    pub(super) fn alone(&self, is_old: bool) -> String {
        match (&self.0, is_old) {
            (Some(_), _) => format!("only in {}", self.name(is_old)),
            (None, true) => "removed".to_owned(),
            (None, false) => "added".to_owned(),
        }
    }

    /// In front of a row that only one of them has: a sign as in any diff, or the name. All are equally long.
    pub(super) fn sign(&self, mark: Mark) -> String {
        match (&self.0, mark) {
            (None, Mark::Same) => "  ".to_owned(),
            (None, Mark::Gone) => "- ".to_owned(),
            (None, Mark::New) => "+ ".to_owned(),
            (Some([old, new]), mark) => {
                let chars = |name: &str| name.chars().count();
                let width = chars(old).max(chars(new)) + 2;
                let name = match mark {
                    Mark::Same => "",
                    Mark::Gone => old,
                    Mark::New => new,
                };
                format!("{name:<width$}")
            }
        }
    }

    /// The same in a line of text, where nothing has to be below each other.
    pub(super) fn before(&self, mark: Mark) -> String {
        let sign = self.sign(mark);
        if self.are_named() && mark != Mark::Same {
            sign.trim_end().to_owned() + " "
        } else {
            sign
        }
    }

    /// Two values, in a line of text that doesn't say anywhere else which is which.
    pub(super) fn both(&self, old: &str, new: &str) -> String {
        match &self.0 {
            Some([first, second]) => format!("{first} {old}, {second} {new}"),
            None => format!("{old} → {new}"),
        }
    }

    /// What stands between two values that are next to each other.
    pub(super) fn between(&self, ascii: bool) -> &'static str {
        match (&self.0, ascii) {
            (Some(_), _) => " / ",
            (None, true) => " -> ",
            (None, false) => " → ",
        }
    }

    /// What it is called if a value is outside of its tolerance.
    pub(super) fn fails(&self) -> &'static str {
        if self.are_named() { "outside" } else { "fails" }
    }

    /// `measured / simulated`, for a picture that has both next to each other.
    pub(super) fn key(&self, color: bool) -> Option<String> {
        let (names, codes) = (self.0.as_ref()?, self.colors());
        let name = |i: usize| {
            if color {
                format!("\x1b[{}m{}\x1b[0m", codes[i], names[i])
            } else {
                names[i].to_string()
            }
        };
        Some(format!("{} / {}", name(0), name(1)))
    }

    /// The codes of their colors in the terminal.
    pub(super) fn colors(&self) -> [&'static str; 2] {
        if self.are_named() {
            FIRST_AND_SECOND
        } else {
            GONE_AND_NEW
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use crate::diff::tests::pair;
    use crate::render::{TermOptions, document_diff, interactive, terminal_diff};
    use crate::representation::{Cut, Representation, Row, Section};
    use crate::{
        Interpolation, Plot, Recorder, Recording, SequenceDiagram, Table, Timebase, View, diff,
    };

    fn named(view: View) -> View {
        view.comparing(["measured", "simulated"], Vec::new())
    }

    /// A speed that goes up to `to`, and a state, which changes `late` cycles later. The tolerances are 2 and 1 cycle.
    fn motor(to: u32, late: u32) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let state = rec.enumeration("state", ["Off", "On"]);
        let speed = rec.int::<u32>("speed");
        rec.tolerance(speed, 2);
        rec.time_tolerance(Duration::from_millis(10));
        for t in 0..40 {
            rec.tick(t.into());
            rec.set(state, if t < 10 + late { "Off" } else { "On" });
            rec.set(speed, t.saturating_sub(10).min(20) * to / 20);
        }
        rec.finish()
    }

    /// A row for each state, with the last speed in it.
    #[derive(Debug)]
    struct Steps;

    impl Representation for Steps {
        fn sections(&self, recording: &Recording) -> Vec<Cut> {
            recording.cuts_at_changes(["state"])
        }

        fn draw(&self, _: &Section, row: &mut Row) {
            row.start();
            row.duration();
            row.value("state");
            row.last("speed");
        }
    }

    /// The classes of all curves and areas of an image, without its legend.
    fn classes<'a>(svg: &'a str, after: &str) -> Vec<&'a str> {
        let (_, plots) = svg.split_once(after).unwrap();
        plots
            .split("class=\"")
            .skip(1)
            .map(|rest| rest.split_once('"').unwrap().0)
            .filter(|class| !matches!(*class, "grid" | "axis" | "muted" | ""))
            .collect()
    }

    /// What agrees is there twice, but gray. States are one strip then.
    #[test]
    fn only_what_does_not_agree_has_colors() {
        let linear = Plot::all().interpolation("speed", Interpolation::Linear);
        let view = named(View::of(linear));
        let image =
            |old: &Recording, new: &Recording| document_diff(old, new, &diff(old, new), &view).text;
        let svg = image(&motor(100, 0), &motor(101, 1));
        let agree = ">measured and simulated agree</text>";
        let curves = classes(&svg, agree);
        let own: Vec<&str> = curves
            .into_iter()
            .filter(|c| !c.starts_with("to-name"))
            .collect();
        assert_eq!(own, ["tolerance", "new", "tolerance", "new", "new"]);
        assert!(!svg.contains("accepted") && !svg.contains(">simulated</text>"));

        let svg = image(&motor(100, 0), &motor(140, 1));
        let own = classes(&svg, ">both agree</text>");
        let expected = [
            "differs",
            "tolerance",
            "new",
            "differs",
            "tolerance",
            "new",
            "gone-line",
            "new",
            "fresh-line",
        ];
        assert_eq!(own, expected, "first those of the legend");
        // A state that is too late.
        let svg = image(&motor(100, 0), &motor(100, 5));
        assert!(svg.contains(">measured</text>") && svg.contains("<rect class=\"differs"));
    }

    /// The legend needs more lines then, as nothing is cut off.
    #[test]
    fn long_names() {
        let (old, new) = (motor(100, 0), motor(140, 5));
        let names = ["a".repeat(40), "b".repeat(40)];
        for view in [
            View::default(),
            View::of(Steps),
            View::of(SequenceDiagram::all()),
        ] {
            let view = view.comparing([&names[0], &names[1]], Vec::new());
            let svg = document_diff(&old, &new, &diff(&old, &new), &view).text;
            let Some((_, rest)) = svg.split_once("width=\"") else {
                continue;
            };
            let Ok(width) = rest.split_once('"').unwrap().0.parse::<f64>() else {
                continue;
            };
            for text in svg.split("<text ").skip(1) {
                let (tag, content) = text.split_once('>').unwrap();
                let x = tag.split_once("x=\"").unwrap().1.split_once('"').unwrap().0;
                let (x, content) = (
                    x.parse::<f64>().unwrap(),
                    content.split_once('<').unwrap().0,
                );
                let length = f64::from(u32::try_from(content.chars().count()).unwrap()) * 7.2;
                let end = if tag.contains("\"end\"") {
                    x
                } else {
                    x + length
                };
                assert_fits(end, width, content);
            }
        }
    }

    fn assert_fits(end: f64, width: f64, text: &str) {
        assert!(end <= width, "`{text}` ends at {end} of {width}");
    }

    #[test]
    fn the_terminal_says_which_is_which() {
        let (old, new) = (motor(100, 0), motor(140, 1));
        let (d, view) = (diff(&old, &new), named(View::default()));
        let opts = TermOptions::default().width(60).plot_rows(2);
        let text = terminal_diff(&old, &new, &d, &view, &opts);
        let lines: Vec<&str> = text.lines().collect();
        let starts =
            |line: &str, words: &[&str]| line.split_whitespace().take(3).eq(words.iter().copied());
        assert!(starts(lines[0], &["speed", "measured", "140"]), "{text}");
        assert!(starts(lines[2], &["simulated", "140", "┤"]), "{text}");
        assert!(!text.contains("state"), "it agrees");
        // With the others, they are there once.
        let opts = opts.context(true);
        let text = terminal_diff(&old, &new, &d, &view, &opts);
        assert_eq!(text.matches("state").count(), 1, "{text}");
        let colored = terminal_diff(&old, &new, &d, &view, &opts.color(true));
        let key = "\x1b[94mmeasured\x1b[0m / \x1b[35msimulated\x1b[0m\n";
        assert!(colored.starts_with(key), "{colored}");
        assert!(!colored.contains("\x1b[31m") && !colored.contains("\x1b[32m"));
    }

    #[test]
    fn tables_and_messages() {
        let (old, new) = (motor(100, 0), motor(140, 1));
        let d = diff(&old, &new);
        let view = named(View::of(Steps));
        let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default());
        let lines: Vec<&str> = text.lines().take(5).collect();
        assert_eq!(
            lines,
            [
                "measured / simulated",
                "@ [ms]         for [ms]  state      speed at end",
                "     0  100 / 110 (±10)  Off                   0",
                "   110  300 / 290 (±10)  On     100 / 140 (±2) ✗",
                "   400                ■",
            ]
        );
        let svg = document_diff(&old, &new, &d, &view).text;
        // What agrees has the same color in both.
        assert!(
            svg.contains(">100</text>") && svg.contains(">110</text>"),
            "{svg}"
        );
        assert_eq!(svg.matches("<text class=\"blue\"").count(), 4, "{svg}");
        assert!(
            svg.contains(">140</text>") && svg.contains("class=\"gone struck\""),
            "{svg}"
        );
        let (good, d) = (motor(101, 1), diff(&old, &motor(101, 1)));
        let image = document_diff(&old, &good, &d, &view).text;
        assert!(image.contains(">110</text>") && image.contains(">(±10)</text>"));
        // Only in the key, as they agree.
        assert_eq!(image.matches("class=\"gone struck\"").count(), 1, "{image}");

        let message = |at: u64, is_there: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.message("plc", "drive", "on");
            rec.tick(at);
            if is_there {
                rec.message("drive", "plc", "ready");
            }
            rec.tick(9);
            rec.finish()
        };
        let (old, new) = (message(3, true), message(3, false));
        let (d, view) = (diff(&old, &new), named(View::of(SequenceDiagram::all())));
        let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default());
        let row = text.lines().find(|line| line.contains("ready")).unwrap();
        assert!(row.starts_with("measured   3  "), "{text}");
        let svg = document_diff(&old, &new, &d, &view).text;
        assert!(svg.contains("class=\"gone\" x=\"12\"") && svg.contains(">measured</text>"));
    }

    /// Cyclic messages have curves with the time between them. It may differ by twice the tolerance of the time.
    #[test]
    fn cyclic_messages_with_jitter() {
        let cyclic = |jitter: u64, lost: u64| {
            let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
            rec.time_tolerance(Duration::from_millis(2));
            for i in (0..200).filter(|i| *i != lost) {
                rec.tick(i * 10 + i * 7 % 3 * jitter);
                rec.message("plc", "drive", "telegram");
            }
            rec.tick(2000);
            rec.finish()
        };
        let view = named(View::of(SequenceDiagram::all()));
        let image =
            |old: &Recording, new: &Recording| document_diff(old, new, &diff(old, new), &view).text;
        let expected = cyclic(1, 999);
        let svg = image(&expected, &cyclic(0, 999));
        assert!(svg.contains(">measured and simulated agree<") && !svg.contains("\"differs"));
        let svg = image(&expected, &cyclic(0, 120));
        assert!(svg.contains(">both agree<") && svg.contains(">measured</text>"));
        assert_eq!(svg.matches("class=\"area gone\"").count(), 1, "one is lost");
    }

    proptest! {
        /// Whatever differs, it can be drawn, and nothing calls it accepted or new.
        #[test]
        fn draws_anything((old, new) in pair(), color in any::<bool>()) {
            let d = diff(&old, &new);
            for view in [View::default(), View::of(Table::of(new.signals().iter().map(|d| d.path.as_str()))), View::of(SequenceDiagram::all())] {
                let view = named(view);
                let image = document_diff(&old, &new, &d, &view).text;
                prop_assert!(!image.contains(">accepted") && !image.contains(">unchanged"));
                let all = [
                    terminal_diff(&old, &new, &d, &view, &TermOptions::default().color(color)),
                    document_diff(&old, &new, &d, &view).text,
                    interactive(Some(&old), &new, &view),
                ];
                prop_assert!(all.iter().all(|text| !text.contains("accepted")));
                if !d.signals.is_empty() {
                    prop_assert!(["differs", "fails"].iter().any(|class| image.contains(class)));
                }
            }
        }
    }
}
