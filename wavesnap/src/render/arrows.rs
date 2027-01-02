//! Messages next to curves: arrows from the row of one signal to that of another. A message from someone without a row comes
//! from outside, and its arrow is short.
//!
//! The renderers only differ in how much room a name needs. Arrows without enough room are left out and counted.

use std::collections::HashSet;

use super::markers::Tone;
use crate::diff::{Diff, MessageDiff};
use crate::recording::Recording;
use crate::time::Tick;

/// A message of one recording, or of both if it is the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Arrow {
    /// The signals of the rows. `None`: from outside.
    pub(super) from: Option<String>,
    pub(super) to: String,
    pub(super) name: String,
    /// When it was sent.
    pub(super) tick: Tick,
    /// When it arrives. `None`: never.
    pub(super) arrived: Option<Tick>,
    pub(super) tone: Tone,
    /// Its position in [`Diff::messages`], if the arrow says all about that difference.
    pub(super) difference: Option<usize>,
}

impl Arrow {
    fn of(w: &Recording, index: usize, tone: Tone, difference: Option<usize>) -> Self {
        let message = &w.messages()[index];
        Self {
            from: (message.from != message.to).then(|| message.from.to_string()),
            to: message.to.to_string(),
            name: super::plot::one_line(&message.name),
            tick: message.tick,
            arrived: message.arrived,
            tone,
            difference,
        }
    }

    /// The ticks at its ends.
    pub(super) fn ticks(&self) -> impl Iterator<Item = Tick> {
        [Some(self.tick), self.arrived].into_iter().flatten()
    }

    /// Whether it starts or ends at the row of this signal.
    pub(super) fn is_at(&self, path: &str) -> bool {
        self.to == path || self.from.as_deref() == Some(path)
    }
}

/// The messages at these positions.
pub(super) fn of_recording(w: &Recording, positions: &[usize]) -> Vec<Arrow> {
    let positions = positions.iter().filter(|i| **i < w.messages().len());
    positions
        .map(|i| Arrow::of(w, *i, Tone::Same, None))
        .collect()
}

/// The same for two recordings, each with its positions. A message that comes earlier or later has an arrow for each of them,
/// also if the tolerance allows it, unless the recordings `are_named`.
pub(super) fn of_diff(
    (old, old_positions): (&Recording, &[usize]),
    (new, new_positions): (&Recording, &[usize]),
    diff: &Diff,
    are_named: bool,
) -> Vec<Arrow> {
    let [from_old, from_new] =
        [old_positions, new_positions].map(|all| all.iter().copied().collect::<HashSet<usize>>());
    let mut arrows = Vec::new();
    let mut add = |i: Option<usize>, j: Option<usize>, difference: Option<usize>| {
        let i = i.filter(|i| from_old.contains(i));
        let j = j.filter(|j| from_new.contains(j));
        let ticks = (
            i.map(|i| (old.messages()[i].tick, old.messages()[i].arrived)),
            j.map(|j| (new.messages()[j].tick, new.messages()[j].arrived)),
        );
        // What differs in a field isn't said by an arrow.
        let is_same = ticks.0 == ticks.1 || (are_named && difference.is_none());
        if let (Some(_), Some(j), true) = (i, j, is_same) {
            arrows.push(Arrow::of(new, j, Tone::Same, None));
            return;
        }
        arrows.extend(i.map(|i| Arrow::of(old, i, Tone::Gone, difference)));
        arrows.extend(j.map(|j| Arrow::of(new, j, Tone::Fresh, difference)));
    };
    let (mut in_old, mut in_new) = (HashSet::new(), HashSet::new());
    for (k, message) in diff.messages.iter().enumerate() {
        let has_fields = |w: &Recording, i: usize| !w.message_fields(i).is_empty();
        let (i, j, is_whole) = match message {
            MessageDiff::Missing(i) => (Some(*i), None, !has_fields(old, *i)),
            MessageDiff::Extra(j) => (None, Some(*j), !has_fields(new, *j)),
            MessageDiff::Changed {
                expected,
                actual,
                fields,
            } => (Some(*expected), Some(*actual), fields.is_empty()),
        };
        in_old.extend(i);
        in_new.extend(j);
        add(i, j, is_whole.then_some(k));
    }
    // The others belong together in their order.
    let olds = (0..old.messages().len()).filter(|i| !in_old.contains(i));
    let news = (0..new.messages().len()).filter(|j| !in_new.contains(j));
    for (i, j) in olds.zip(news) {
        add(Some(i), Some(j), None);
    }
    arrows
}

/// The name of all arrows from outside, if it is the same one. Then it only has to be explained once.
pub(super) fn common_name(arrows: &[Arrow]) -> Option<&str> {
    let mut outside = arrows.iter().filter(|arrow| arrow.from.is_none());
    let first = outside.next()?;
    outside
        .all(|arrow| arrow.name == first.name)
        .then_some(&first.name)
}

/// What a renderer has room for, in its own unit.
pub(super) struct Room {
    /// Two lines are at least this far apart.
    pub(super) least: f64,
    /// From a line to its name, and around a name.
    pub(super) next_to: f64,
    /// The width of a character.
    pub(super) char: f64,
    /// Where names can be.
    pub(super) ends: [f64; 2],
    /// Where an arrow goes that starts before the picture or ends after it.
    pub(super) edges: [f64; 2],
    /// Whether short arrows are below the row of the receiver, and not above it.
    pub(super) is_short_below: bool,
    /// Whether an arrow that takes time goes along it only in the last gap, as there are no slanted lines.
    pub(super) has_corners: bool,
}

/// An arrow with its place.
#[derive(Debug, PartialEq)]
pub(super) struct Placed<'a> {
    pub(super) arrow: &'a Arrow,
    /// The rows from top to bottom.
    pub(super) from: Option<usize>,
    pub(super) to: usize,
    pub(super) x: f64,
    /// Where it ends, as it takes time. One from outside only has this.
    pub(super) end: f64,
    /// It never arrives, and ends in the first gap.
    pub(super) is_lost: bool,
    /// Where its name starts.
    pub(super) name: Option<(f64, String)>,
}

impl Placed<'_> {
    /// The gaps it goes through; gap `i` is above row `i`.
    pub(super) fn gaps(&self, room: &Room) -> std::ops::RangeInclusive<usize> {
        if let Some(from) = self.from {
            match (self.is_lost, from < self.to) {
                (true, true) => from + 1..=from + 1,
                (true, false) => from..=from,
                _ => from.min(self.to) + 1..=from.max(self.to),
            }
        } else {
            let gap = self.to + usize::from(room.is_short_below);
            gap..=gap
        }
    }

    /// The gap with its head, and its name.
    pub(super) fn last_gap(&self, room: &Room) -> usize {
        match self.from {
            Some(from) if from > self.to => *self.gaps(room).start(),
            Some(_) => *self.gaps(room).end(),
            None => *self.gaps(room).start(),
        }
    }

    /// Where it enters and leaves a gap that it goes through.
    #[allow(clippy::cast_precision_loss, reason = "a few rows")]
    fn in_gap(&self, gap: usize, room: &Room) -> [f64; 2] {
        if room.has_corners {
            let is_last = gap == self.last_gap(room);
            return [self.x, if is_last { self.end } else { self.x }];
        }
        let gaps = self.gaps(room);
        let count = (gaps.end() - gaps.start() + 1) as f64;
        let before = if self.last_gap(room) == *gaps.end() {
            gap - gaps.start()
        } else {
            gaps.end() - gap
        };
        let at = |part: f64| self.x + (self.end - self.x) * part / count;
        [at(before as f64), at(before as f64 + 1.0)]
    }

    /// Whether both can be in a gap. They can cross each other, but not be next to each other all the way.
    fn is_apart(&self, other: &Self, gap: usize, room: &Room) -> bool {
        let ([a, b], [x, y]) = (self.in_gap(gap, room), other.in_gap(gap, room));
        if room.has_corners {
            let is_same_start = (self.from, self.to) == (other.from, other.to)
                && (a - x).abs() < room.least
                && (b - y).abs() >= room.least;
            return is_same_start || b + room.least <= x || y + room.least <= a;
        }
        (a - x).abs() >= room.least || (b - y).abs() >= room.least
    }
}

/// The arrows that there is room for, and how many others there are, except for differences, which have a line each. Arrows
/// that differ come first.
///
/// `text`: what has to stand next to an arrow, if anything. If another arrow between the same rows has the same text, that is
/// enough.
pub(super) fn place<'a>(
    arrows: &'a [Arrow],
    row_of: impl Fn(&str) -> Option<usize>,
    x_of: impl Fn(Tick) -> Option<f64>,
    text: impl Fn(&Arrow) -> Option<String>,
    room: &Room,
) -> (Vec<Placed<'a>>, usize) {
    let mut wanted: Vec<Placed> = (arrows.iter())
        .filter_map(|arrow| {
            let from = arrow.from.as_deref().and_then(&row_of);
            let end = arrow.arrived.map(&x_of);
            // If only one of its ends is in the picture, it goes up to the edge. Then one wouldn't see when it arrives, which
            // may be the difference.
            let is_whole = arrow.tone == Tone::Same;
            let (x, end) = match (x_of(arrow.tick), end) {
                (None, Some(Some(_))) | (Some(_), Some(None)) if !is_whole => return None,
                (Some(x), None) => (x, x),
                (Some(x), Some(end)) => (x, end.unwrap_or(room.edges[1])),
                (None, Some(Some(end))) => (room.edges[0], end),
                (None, _) => return None,
            };
            Some(Placed {
                arrow,
                from,
                to: row_of(&arrow.to)?,
                x: if from.is_some() { x } else { end },
                end,
                is_lost: arrow.arrived.is_none(),
                name: None,
            })
        })
        .collect();
    // Those without a line.
    let count = |all: &[Placed]| all.iter().filter(|p| p.arrow.difference.is_none()).count();
    let all = count(&wanted);
    wanted.sort_by(|a, b| {
        let rank = |p: &Placed| p.arrow.tone == Tone::Same;
        (rank(a).cmp(&rank(b))).then(a.x.total_cmp(&b.x))
    });
    let last = wanted.iter().map(|p| *p.gaps(room).end()).max();
    let mut lines: Vec<Vec<usize>> = vec![Vec::new(); last.map_or(0, |last| last + 1)];
    let fits: Vec<bool> = (wanted.iter().enumerate())
        .map(|(i, p)| {
            let is_free =
                |gap: usize| (lines[gap].iter()).all(|j| p.is_apart(&wanted[*j], gap, room));
            let fits = p.gaps(room).all(is_free);
            if fits {
                p.gaps(room).for_each(|gap| lines[gap].push(i));
            }
            fits
        })
        .collect();
    let mut fits = fits.into_iter();
    wanted.retain(|_| fits.next() == Some(true));
    loop {
        let hidden = name(&mut wanted, &text, room, lines.len());
        if hidden.is_empty() {
            break;
        }
        // Without them, there may be room for other names.
        let mut i = 0;
        wanted.retain_mut(|p| {
            p.name = None;
            i += 1;
            !hidden.contains(&(i - 1))
        });
    }
    let hidden = all - count(&wanted);
    (wanted, hidden)
}

/// Gives the arrows their names, and returns those that can't be drawn.
fn name(
    arrows: &mut [Placed],
    text: impl Fn(&Arrow) -> Option<String>,
    room: &Room,
    gaps: usize,
) -> HashSet<usize> {
    let keys: Vec<_> = (arrows.iter())
        .map(|p| text(p.arrow).map(|text| (p.from, p.to, text)))
        .collect();
    let lines: Vec<Vec<(usize, [f64; 2])>> = (arrows.iter())
        .map(|p| {
            let gaps = p.gaps(room);
            gaps.map(|gap| (gap, p.in_gap(gap, room))).collect()
        })
        .collect();
    // The arrows that go through a name that starts there.
    let through = |gap: usize, [from, to]: [f64; 2]| -> Vec<usize> {
        let [from, to] = [from - room.next_to / 2.0, to + room.next_to / 2.0];
        let is_in =
            |(g, [a, b]): &(usize, [f64; 2])| *g == gap && a.max(*b) > from && a.min(*b) < to;
        (0..lines.len())
            .filter(|i| lines[*i].iter().any(is_in))
            .collect()
    };
    let mut names: Vec<Vec<[f64; 2]>> = vec![Vec::new(); gaps];
    // Where there is room for the name of an arrow, apart from other arrows: on its right, or on its left.
    let places = |p: &Placed, text: &str, names: &[Vec<[f64; 2]>]| -> Vec<[f64; 2]> {
        #[allow(clippy::cast_precision_loss, reason = "a few characters")]
        let width = text.chars().count() as f64 * room.char;
        let gap = p.last_gap(room);
        let others = &names[gap];
        let [left, right] = p.in_gap(gap, room);
        let is_free = |[from, to]: &[f64; 2]| {
            let is_apart = |[a, b]: &[f64; 2]| {
                to + room.next_to / 2.0 <= *a || *b <= from - room.next_to / 2.0
            };
            *from >= room.ends[0] && *to <= room.ends[1] && others.iter().all(is_apart)
        };
        [right + room.next_to, left - room.next_to - width]
            .map(|start| [start, start + width])
            .into_iter()
            .filter(is_free)
            .collect()
    };
    let mut told = HashSet::new();
    for (p, key) in arrows.iter_mut().zip(&keys) {
        let Some(key) = key else { continue };
        let gap = p.last_gap(room);
        let place =
            (places(p, &key.2, &names).into_iter()).find(|place| through(gap, *place).is_empty());
        if let Some(place) = place {
            names[gap].push(place);
            p.name = Some((place[0], key.2.clone()));
            told.insert(key);
        }
    }
    // If all of them are too close, one name takes the place of as few of them as possible.
    let mut hidden = HashSet::new();
    for key in keys.iter().flatten() {
        if !told.insert(key) {
            continue;
        }
        let of_key = |i: &usize| keys[*i].as_ref() == Some(key);
        let least = (0..arrows.len())
            .filter(of_key)
            .flat_map(|i| {
                let p = &arrows[i];
                let places = places(p, &key.2, &names).into_iter();
                places.map(move |place| (i, place, p.last_gap(room)))
            })
            .map(|(i, place, gap)| (i, place, gap, through(gap, place)))
            .filter(|(.., covered)| covered.iter().all(of_key))
            .min_by_key(|(.., covered)| covered.len());
        if let Some((i, place, gap, covered)) = least {
            names[gap].push(place);
            arrows[i].name = Some((place[0], key.2.clone()));
            hidden.extend(covered);
        } else {
            hidden.extend((0..arrows.len()).filter(of_key));
        }
    }
    hidden
}

/// The positions of the differences that one sees: all their arrows are there.
pub(super) fn seen(placed: &[Placed], arrows: &[Arrow]) -> HashSet<usize> {
    let is_placed = |arrow: &Arrow| placed.iter().any(|p| std::ptr::eq(p.arrow, arrow));
    let missing: HashSet<_> = (arrows.iter())
        .filter(|arrow| !is_placed(arrow))
        .filter_map(|arrow| arrow.difference)
        .collect();
    (placed.iter())
        .filter_map(|p| p.arrow.difference)
        .filter(|i| !missing.contains(i))
        .collect()
}

/// A line about the arrows that there is no room for.
pub(super) fn no_room(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("no room for 1 message".to_owned()),
        _ => Some(format!("no room for {count} messages")),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::recording::arbitrary;
    use crate::render::summary::ELSEWHERE;
    use crate::render::{
        TermOptions, document, document_diff, interactive, terminal, terminal_diff,
    };
    use crate::{Plot, Recorder, Timebase, View, diff};

    /// Three tasks, and a message from `from` to `to` at each of the ticks.
    fn tasks(sent: &[(u64, &str, &str)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let states = ["a", "b", "c"].map(|name| rec.enumeration(name, ["off", "on"]));
        for t in 0..40 {
            rec.tick(t);
            for (state, start) in states.into_iter().zip([10, 20, 30]) {
                rec.set(state, if t < start { "off" } else { "on" });
            }
            for (_, from, to) in sent.iter().filter(|(tick, ..)| *tick == t) {
                rec.message(from, to, "go");
            }
        }
        rec.finish()
    }

    fn view() -> View {
        let plot = Plot::all();
        let plot = ["a", "b", "c"]
            .into_iter()
            .fold(plot, |plot, signal| plot.levels(signal, ["off", "on"]));
        View::of(plot)
    }

    fn options() -> TermOptions {
        TermOptions::default().width(50)
    }

    /// The lines up to the time axis.
    fn rows(text: &str) -> Vec<&str> {
        let end = text.lines().position(|line| line.contains("└┬")).unwrap();
        text.lines().take(end).collect()
    }

    #[test]
    fn up_down_and_from_outside() {
        let w = tasks(&[(5, "x", "b"), (10, "c", "a"), (20, "a", "b")]);
        assert_eq!(
            rows(&terminal(&w, &view(), &options())),
            [
                "█ on    off  ↑ go",
                "a               ██████████████████████████████",
                "                ↑ go      ↓ go",
                "b               │         ████████████████████",
                "           ↑    │",
                "c                                   ██████████",
            ]
        );
    }

    #[test]
    fn a_message_that_moved() {
        let (old, new) = (tasks(&[(10, "c", "a")]), tasks(&[(14, "c", "a")]));
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &view(), &options());
        assert!(
            text.contains("- go  ↑") && text.contains("↑ + go"),
            "{text}"
        );
        assert!(
            !text.contains("isn't shown") && !text.contains("message "),
            "{text}"
        );
        let svg = document_diff(&old, &new, &d, &view()).text;
        assert!(svg.contains("class=\"event gone\"") && svg.contains("class=\"event fresh\""));
        let page = interactive(Some(&old), &new, &view());
        assert!(
            page.contains(r#""arrows":[[10,2,0,"go","-",10],[14,2,0,"go","+",14]]"#),
            "{page}"
        );
        assert!(page.contains(r#""heights":["off","on"]"#), "{page}");
        // All three rows are there, although their signals are the same.
        for name in ["a", "b", "c"] {
            assert!(svg.contains(&format!(">{name}</text>")), "{svg}");
        }
    }

    /// Messages that take time: when they are sent, and when they arrive.
    fn on_way(sent: &[(u64, &str, &str, Option<u64>)]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let states = ["a", "b", "c"].map(|name| rec.enumeration(name, ["off", "on"]));
        let mut on_way = Vec::new();
        for t in 0..40 {
            rec.tick(t);
            for (state, start) in states.into_iter().zip([10, 20, 30]) {
                rec.set(state, if t < start { "off" } else { "on" });
            }
            for (_, from, to, arrives) in sent.iter().filter(|(tick, ..)| *tick == t) {
                on_way.push((*arrives, rec.send(from, to, "go")));
            }
            for (_, message) in on_way.extract_if(.., |(at, _)| *at == Some(t)) {
                rec.arrive(message);
            }
        }
        rec.finish()
    }

    #[test]
    fn messages_that_take_time() {
        let w = on_way(&[
            (2, "a", "c", Some(8)),
            (20, "c", "b", Some(28)),
            (30, "a", "b", None),
            (34, "x", "a", Some(36)),
        ]);
        insta::assert_snapshot!(rows(&terminal(&w, &view(), &options())).join("\n"), @r"
        █ on    off  ↑ go
        a               ██████████████████████████████
                │                           ✕ go  ↑
        b       │                 ████████████████████
                └─────↓ go        ┌───────↑ go
        c                                   ██████████
        ");
        let ascii = options().ascii(true);
        let text = terminal(&w, &view(), &ascii);
        assert!(
            text.contains("+-----v go") && text.contains("+-------^ go"),
            "{text}"
        );
        let svg = document(&w, &view()).text;
        // Two that aren't vertical, and a cross.
        assert!(
            svg.contains(r#"d="M112.8 76L251 169.1"/>"#)
                && svg.contains(r#"d="M544.8 174L729.9 138.3"/>"#)
        );
        assert_eq!(svg.matches("class=\"event lost\"").count(), 1);
    }

    #[test]
    fn an_arrival_that_moved() {
        let at = |arrives| on_way(&[(14, "a", "b", arrives)]);
        let (old, new) = (at(Some(18)), at(Some(30)));
        let drawn = |old: &Recording, new: &Recording| {
            let d = diff(old, new);
            assert_eq!(d.messages.len(), 1);
            let text = terminal_diff(old, new, &d, &view(), &options());
            assert!(!text.contains("a -> b"), "{text}");
            rows(&text).join("\n")
        };
        insta::assert_snapshot!(drawn(&old, &new), @r"
        █ on    off
        a               ██████████████████████████████
                      - go  └───↓───────────↓ + go
        b                         ████████████████████

        c                                   ██████████
        ");
        insta::assert_snapshot!(drawn(&new, &old), @r"
        █ on    off
        a               ██████████████████████████████
                      + go  └───↓───────────↓ - go
        b                         ████████████████████

        c                                   ██████████
        ");
        insta::assert_snapshot!(drawn(&old, &at(None)), @r"
        █ on    off
        a               ██████████████████████████████
                      + go  ✕───↓ - go
        b                         ████████████████████

        c                                   ██████████
        ");
        insta::assert_snapshot!(drawn(&at(None), &new), @r"
        █ on    off
        a               ██████████████████████████████
                      - go  ✕───────────────↓ + go
        b                         ████████████████████

        c                                   ██████████
        ");
        let page = interactive(Some(&old), &at(None), &view());
        assert!(
            page.contains(r#""arrows":[[14,0,1,"go","-",18],[14,0,1,"go","+",null]]"#),
            "{page}"
        );
    }

    #[test]
    fn names_that_have_no_room() {
        // One name is enough, as all of them are the same.
        let sent: Vec<_> = (0..40).step_by(2).map(|t| (t, "c", "a")).collect();
        let text = terminal(&tasks(&sent), &view(), &options());
        assert!(text.contains(" go"), "{text}");
        assert!(text.contains("no room for 1 message\n"), "{text}");
        // At the same time, they cover each other.
        let w = tasks(&[(5, "c", "a"), (5, "b", "a"), (5, "c", "b")]);
        let text = terminal(&w, &view(), &options());
        assert!(text.contains("no room for 2 messages"), "{text}");
        let svg = document(&w, &view()).text;
        assert!(svg.contains("no room for 2 messages"), "{svg}");
    }

    /// What an arrow can't say has a line, and a message to someone without a row isn't shown.
    #[test]
    fn what_an_arrow_does_not_say() {
        let with = |speed: u8, to: &str| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.bool("a");
            rec.message_with("x", to, "go", &speed, |s, speed| {
                s.field("speed", speed);
            });
            rec.tick(5);
            rec.finish()
        };
        let text = terminal(&with(1, "a"), &View::default(), &options());
        assert!(
            text.contains("not shown: the fields of the messages"),
            "{text}"
        );
        assert!(!text.contains("1 message"), "{text}");
        let text = terminal(&with(1, "b"), &View::default(), &options());
        assert!(text.contains("not shown: 1 message"), "{text}");
        let (old, new) = (with(1, "a"), with(2, "a"));
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &View::default(), &options());
        assert!(text.contains("x -> a: go at tick 0: speed 1 → 2"), "{text}");
    }

    proptest! {
        /// Each message that differs has an arrow, or a line says that it does.
        #[test]
        fn no_message_is_hidden(
            (old, new) in arbitrary::recording_with_one_event_changed(),
            is_all in any::<bool>(),
            width in 30..120_usize,
        ) {
            let d = diff(&old, &new);
            let plot = if is_all { Plot::all() } else { Plot::of(["sig0", "sig*"]) };
            let view = View::of(plot);
            let svg = document_diff(&old, &new, &d, &view).text.replace("&gt;", ">");
            let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default().width(width));
            let count = |text: &str, signs: &[&str]| signs.iter().map(|sign| text.matches(sign).count()).sum::<usize>();
            // Names of the participants, if their messages aren't in this picture.
            let is_elsewhere = |text: &str| {
                text.contains("messages that differ") || (text.lines()).any(|line| line.contains(ELSEWHERE) && line.contains("messages"))
            };
            let in_svg = count(&svg, &["\"tip gone", "\"tip fresh", "\"event gone lost", "\"event fresh lost", " -> "]);
            prop_assert!(in_svg >= d.messages.len() || is_elsewhere(&svg), "{svg}");
            let in_text = count(&text, &["- ", "+ ", " -> "]);
            prop_assert!(in_text >= d.messages.len() || is_elsewhere(&text), "{text}");
        }
    }
}
