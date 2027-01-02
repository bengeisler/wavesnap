//! A view can have several pictures of the same recording. Each of them draws what it is made for, and what none of them has is
//! shown or named in only one of them.

use std::borrow::Cow;
use std::collections::HashSet;

use super::Kind;
use super::traffic::Traffic;
use crate::diff::{Change, Diff, LogDiff, MessageDiff, SignalDiff, are_all_in_parts, of_parts};
use crate::recording::Recording;
use crate::representation::{Block, Laid, XyBlock};
use crate::signal::{SignalId, SignalPath};
use crate::view::View;

/// What one of the pictures has of two recordings.
struct Has {
    is_curves: bool,
    /// Whether it says when something happens. A path doesn't.
    tells_time: bool,
    /// `None`: all of them.
    signals: Option<HashSet<Box<str>>>,
    /// How the parts of registers differ that it shows.
    parts: Vec<SignalDiff>,
    /// The registers that it doesn't show itself, but these parts tell how they differ.
    told: HashSet<SignalPath>,
    /// The positions of messages and of log entries, in the accepted recording and in the new one.
    messages: [HashSet<usize>; 2],
    log: [HashSet<usize>; 2],
}

impl Has {
    fn of_diff(old: &Recording, new: &Recording, diff: &Diff, view: &View) -> Self {
        let rows = [view.lay_out_accepted(old, new), view.lay_out(new)];
        let is_overview = Traffic::of(Some((old, diff)), new, view).is_some();
        let mut has = Self::new([old, new], &rows, view, is_overview);
        if new.has_registers() {
            has.add_parts([old, new], diff);
        }
        has
    }

    fn add_parts(&mut self, [old, new]: [&Recording; 2], diff: &Diff) {
        let is_part = |path: &str| {
            let is_it =
                |w: &Recording| (w.lookup(path)).is_some_and(|id| w.register_of(id).is_some());
            is_it(old) || is_it(new)
        };
        let is_known = |path: &str| {
            diff.signals
                .iter()
                .any(|signal| signal.path.as_str() == path)
        };
        let paths = self.signals.iter().flatten().map(|path| &**path);
        let mut paths: Vec<&str> =
            (paths.filter(|path| is_part(path) && !is_known(path))).collect();
        paths.sort_unstable();
        self.parts = of_parts(old, new, paths);
        for signal in &diff.signals {
            let path = &signal.path;
            let Change::Changed {
                kind: None,
                unit: None,
                spans,
            } = &signal.change
            else {
                continue;
            };
            let of_it = |part: &&SignalDiff| {
                let rest = part.path.as_str().strip_prefix(path.as_str());
                rest.is_some_and(|rest| rest.starts_with('.'))
            };
            let parts: Vec<&SignalDiff> = self.parts.iter().filter(of_it).collect();
            let (Some(a), Some(b)) = (old.lookup(path.as_str()), new.lookup(path.as_str())) else {
                continue;
            };
            if !parts.is_empty()
                && !self.signal(path.as_str())
                && are_all_in_parts((old, a), (new, b), spans, &parts)
            {
                self.told.insert(path.clone());
            }
        }
    }

    fn of_recording(w: &Recording, view: &View) -> Self {
        let rows = view.lay_out(w);
        let is_overview = Traffic::of(None, w, view).is_some();
        Self::new([w, w], &[rows.clone(), rows], view, is_overview)
    }

    /// `is_overview`: of very many messages.
    fn new(
        [old, new]: [&Recording; 2],
        rows: &[Vec<Laid>; 2],
        view: &View,
        is_overview: bool,
    ) -> Self {
        let blocks = || rows.iter().flatten().flat_map(|row| &row.blocks);
        let is_curves = Kind::of(view, &[old, new]) == Kind::Curves;
        let signals = if is_curves && blocks().next().is_some() && !blocks().any(Block::is_curve) {
            // Such a representation is shown as curves of all signals.
            None
        } else if is_overview {
            // Its columns are only in parts of the picture.
            Some(HashSet::new())
        } else {
            Some(blocks().flat_map(signals_of).map(Into::into).collect())
        };
        let messages = [0, 1].map(|k| {
            let blocks = rows[k].iter().flat_map(|row| &row.blocks);
            let arrows = blocks.filter_map(|block| match block {
                Block::Arrow(i) => Some(*i),
                _ => None,
            });
            arrows.collect()
        });
        let log = [(old, &rows[0]), (new, &rows[1])].map(|(w, rows)| {
            if is_curves {
                (0..w.log().len()).collect()
            } else {
                log_of(w, rows)
            }
        });
        let has_only_paths = blocks().any(|block| matches!(block, Block::Xy(_)))
            && !blocks().any(|block| matches!(block, Block::Curve(_)));
        Self {
            is_curves,
            tells_time: !has_only_paths,
            signals,
            parts: Vec::new(),
            told: HashSet::new(),
            messages,
            log,
        }
    }

    fn signal(&self, path: &str) -> bool {
        let is_shown = (self.signals.as_ref()).is_none_or(|signals| signals.contains(path));
        is_shown || self.told.contains(path)
    }

    fn message(&self, message: &MessageDiff) -> bool {
        let [old, new] = &self.messages;
        match message {
            MessageDiff::Missing(i) => old.contains(i),
            MessageDiff::Extra(j) => new.contains(j),
            MessageDiff::Changed {
                expected: i,
                actual: j,
                ..
            } => old.contains(i) && new.contains(j),
        }
    }

    fn log(&self, entry: &LogDiff) -> bool {
        let [old, new] = &self.log;
        match entry {
            LogDiff::Missing(i) => old.contains(i),
            LogDiff::Extra(j) => new.contains(j),
            LogDiff::Moved {
                expected: i,
                actual: j,
            } => old.contains(i) && new.contains(j),
        }
    }
}

fn signals_of(block: &Block) -> Vec<&str> {
    match block {
        Block::Value(signal) | Block::Last(signal) | Block::Bar { signal, .. } => vec![signal],
        Block::Curve(curve) => [&curve.signal]
            .into_iter()
            .chain(&curve.references)
            .map(|signal| &**signal)
            .collect(),
        Block::Xy(path) => XyBlock::signals(path).collect(),
        _ => Vec::new(),
    }
}

fn log_of(w: &Recording, rows: &[Laid]) -> HashSet<usize> {
    let mut all = HashSet::new();
    for row in rows {
        for block in &row.blocks {
            match block {
                Block::Log(i) => {
                    all.insert(*i);
                }
                Block::LogEntries => {
                    let entries = w.log().iter().zip(0..);
                    let during = entries.filter(|(entry, _)| row.ticks.contains(&entry.tick));
                    all.extend(during.map(|(_, i)| i));
                }
                _ => {}
            }
        }
    }
    all
}

/// The differences that the picture of `view` is about: without those that only other pictures of it show. What no picture has is
/// left to the first one with curves, as it can draw all signals, or else to the first one. With the parts of registers that it
/// shows, and without the registers about which they tell everything.
pub(super) fn own<'d>(
    old: &Recording,
    new: &Recording,
    diff: &'d Diff,
    view: &View,
) -> Cow<'d, Diff> {
    let (all, this) = view.with_others();
    if all.len() == 1 && !new.has_registers() {
        return Cow::Borrowed(diff);
    }
    let (old, new) = (old.original(), new.original());
    let all: Vec<Has> = (all.iter())
        .map(|view| Has::of_diff(old, new, diff, view))
        .collect();
    let for_others = all.iter().position(|has| has.is_curves).unwrap_or(0);
    let is_own =
        |has: &dyn Fn(&Has) -> bool| has(&all[this]) || this == for_others && !all.iter().any(has);
    // Every picture has the signal on its x-axis.
    let axis = new.over().map(|id| new.decl(id).path.as_str());
    let mut own = diff.clone();
    own.signals.retain(|signal| {
        let path = signal.path.as_str();
        axis == Some(path) || is_own(&|has| has.signal(path)) && !all[this].told.contains(path)
    });
    own.signals.extend(all[this].parts.iter().cloned());
    own.messages.retain(|m| is_own(&|has| has.message(m)));
    own.log.retain(|entry| is_own(&|has| has.log(entry)));
    // Fields belong to the messages.
    let count = |has: &Has| has.messages.iter().map(HashSet::len).sum::<usize>();
    let most = all.iter().map(count).max().unwrap_or(0);
    let for_fields = match most {
        0 => for_others,
        _ => all.iter().position(|has| count(has) == most).unwrap_or(0),
    };
    if this != for_fields {
        own.fields.clear();
    }
    if this != for_others {
        own.notes.clear();
    }
    Cow::Owned(own)
}

/// What no picture of a view shows of a recording.
#[derive(Default)]
pub(super) struct Hidden {
    pub(super) signals: Vec<SignalId>,
    pub(super) messages: usize,
    pub(super) log: usize,
    /// Whether none of them has a time axis.
    pub(super) time: bool,
}

/// If the view has several pictures: what none of them shows, for the first one, and nothing for the others.
pub(super) fn hidden(w: &Recording, view: &View) -> Option<Hidden> {
    let (all, this) = view.with_others();
    if all.len() == 1 {
        return None;
    }
    if this > 0 {
        return Some(Hidden::default());
    }
    let all: Vec<Has> = (all.iter())
        .map(|view| Has::of_recording(w, view))
        .collect();
    let is_shown = |id: &SignalId| {
        let path = w.decl(*id).path.as_str();
        all.iter().any(|has| has.signal(path))
    };
    let count = |len: usize, is_in: &dyn Fn(&Has, usize) -> bool| {
        let is_hidden = |i: &usize| !all.iter().any(|has| is_in(has, *i));
        (0..len).filter(is_hidden).count()
    };
    let messages = count(w.messages().len(), &|has, i| has.messages[1].contains(&i));
    let log = count(w.log().len(), &|has, i| has.log[1].contains(&i));
    Some(Hidden {
        signals: (w.ids().filter(|id| !is_shown(id) && w.over() != Some(*id))).collect(),
        messages,
        log,
        time: !all.iter().any(|has| has.tells_time),
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Tick;
    use crate::diff::tests::pair;
    use crate::recording::arbitrary::with_registers;
    use crate::register::bits;
    use crate::render::{TermOptions, document_diff, draw, draw_diff, terminal, terminal_diff};
    use crate::representation::selects;
    use crate::{Plot, Recorder, SequenceDiagram, Table, Timebase, diff};

    fn record(start: u64, text: &str, level: i64) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let (on, state) = (rec.bool("on"), rec.enumeration("state", ["Off", "On"]));
        let other = rec.int::<i64>("other");
        for t in 0..8 {
            rec.tick(t);
            rec.set(on, t >= start);
            rec.set(state, if t >= start { "On" } else { "Off" });
            rec.set(other, if t == 6 { level } else { 0 });
            if t == 2 {
                rec.message("plc", "pump", text);
            }
        }
        rec.finish()
    }

    fn notes(old: &Recording, new: &Recording, view: &View) -> Vec<Vec<String>> {
        let opts = TermOptions::default();
        let d = diff(old, new);
        let notes = |view: &View| draw_diff(old, new, &d, view, &opts).notes;
        view.pictures().map(|(_, view)| notes(&view)).collect()
    }

    #[test]
    fn only_what_no_picture_has_is_named() {
        let (old, new) = (record(3, "start", 0), record(5, "open", 1));
        let table = || View::of(Table::of(["state"]));
        let elsewhere = |what: &str| vec![format!("also differs, not in this picture: {what}")];
        let alone = elsewhere("on, other, messages between plc and pump");
        assert_eq!(notes(&old, &new, &table()), [alone]);
        let both = table().also("messages", SequenceDiagram::all());
        let first = elsewhere("on, other");
        assert_eq!(notes(&old, &new, &both), [first, vec![]]);
        // A plot draws it.
        let all = both.also("curves", Plot::of(["on"]));
        assert!(notes(&old, &new, &all).iter().all(Vec::is_empty));
        let curves = all.pictures().last().unwrap().1;
        let svg = document_diff(&old, &new, &diff(&old, &new), &curves).text;
        assert!(svg.contains(">on</text>") && svg.contains(">other</text>"));
        assert!(!svg.contains(">state</text>"), "the table has it");
    }

    #[test]
    fn only_what_no_picture_shows_is_listed() {
        let w = record(3, "start", 1);
        let notes = |view: &View| -> Vec<Vec<String>> {
            let notes = |view: &View| draw(&w, view, &TermOptions::default()).notes;
            view.pictures().map(|(_, view)| notes(&view)).collect()
        };
        let table = View::of(Table::of(["state"]));
        assert_eq!(notes(&table), [["not shown: on, other, 1 message"]]);
        let both = table.also("messages", SequenceDiagram::all());
        assert_eq!(notes(&both), [vec!["not shown: on, other"], vec![]]);
        let all = both.also("curves", Plot::all());
        assert!(notes(&all).iter().all(Vec::is_empty));
    }

    #[test]
    fn they_are_below_each_other_in_the_terminal() {
        let view = View::of(Table::of(["state"]))
            .title("The pump starts")
            .explain("state", "of the pump")
            .also("messages", SequenceDiagram::all());
        let (old, new) = (record(3, "start", 0), record(5, "start", 0));
        let opts = TermOptions::default().ascii(true);
        for text in [
            terminal(&old, &view, &opts),
            terminal_diff(&old, &new, &diff(&old, &new), &view, &opts),
        ] {
            assert!(text.starts_with("The pump starts\n"), "{text}");
            assert_eq!(text.matches("The pump starts").count(), 1, "{text}");
            assert_eq!(text.matches("of the pump").count(), 1, "{text}");
            assert!(text.contains("\n\nmessages\n"), "{text}");
        }
        // Each one alone is like any other view, and has no name.
        let (_, messages) = view.pictures().last().unwrap();
        let text = terminal(&old, &messages, &opts);
        assert!(text.starts_with("The pump starts\n") && !text.contains("\nmessages\n"));
        assert_eq!(messages.pictures().count(), 1);
    }

    /// Tick by tick: whether the parts of a register that `own` has differ where the register does, and all bits that differ are in
    /// one of them.
    fn parts_tell(old: &Recording, new: &Recording, signal: &SignalDiff, own: &Diff) -> bool {
        let path = signal.path.as_str();
        let Change::Changed { spans, .. } = &signal.change else {
            return false;
        };
        let (a, b) = (old.lookup(path).unwrap(), new.lookup(path).unwrap());
        let Some(register) = &new.decl(b).register else {
            return false;
        };
        let parts = own.signals.iter().filter_map(|part| match &part.change {
            Change::Changed { spans, .. } if selects(path, part.path.as_str()) => {
                Some((&part.path.as_str()[path.len() + 1..], spans))
            }
            _ => None,
        });
        let parts: Vec<_> = parts.collect();
        let known = |w: &Recording, id, tick| {
            let number = bits(&w.decl(id).kind, w.value_at(id, tick));
            let known = |number| register.known(number, |name| parts.iter().any(|p| p.0 == name));
            number.map(|number| (number, known(number)))
        };
        let changes = |w: &Recording, id| w.trace(id).changes().to_vec();
        let ticks = changes(old, a).into_iter().chain(changes(new, b));
        let ticks = ticks
            .map(|(tick, _)| tick)
            .chain(spans.iter().map(|span| span.start));
        ticks
            .filter(|tick| spans.iter().any(|span| span.contains(tick)))
            .all(|tick| {
                let fails = parts
                    .iter()
                    .any(|(_, spans)| spans.iter().any(|s| s.contains(&tick)));
                let is_known = match (known(old, a, tick), known(new, b, tick)) {
                    (Some((x, of_x)), Some((y, of_y))) => (x ^ y) & !(of_x & of_y) == 0,
                    _ => true,
                };
                fails && is_known
            })
    }

    proptest! {
        /// The parts only show what the register has: they don't differ where it agrees.
        #[test]
        fn a_part_differs_only_with_its_register((old, new) in pair(), ticks in 0_u64..4) {
            let with_time = |w: &Recording| {
                with_registers(&w.with_tolerances(ticks, |decl| decl.tolerance.clone()))
            };
            let (old, new) = (with_time(&old), with_time(&new));
            let [old, new] = &old.sharing_registers(&new);
            let d = diff(old, new);
            let paths = new.with_parts().filter(|(id, _)| new.register_of(*id).is_some());
            for part in of_parts(old, new, paths.map(|(_, path)| path.as_str())) {
                let register = part.path.as_str().rsplit_once('.').unwrap().0;
                let Change::Changed { spans, .. } = &part.change else {
                    prop_assert!(d.signals.iter().any(|s| s.path.as_str() == register));
                    continue;
                };
                // In another type, a number without a state has other digits.
                let kind = |w: &Recording| w.decl(w.lookup(register).unwrap()).kind.clone();
                let spans = spans.iter().filter(|_| kind(old) == kind(new));
                for span in spans {
                    let fails = |tick| d.spans_of(register).iter().any(|s| s.contains(&tick));
                    if ticks > 0 {
                        // One marks what is wrong, and only otherwise what is missing. That isn't at the same time.
                        prop_assert!(!d.spans_of(register).is_empty(), "{} at {span:?}", part.path);
                        continue;
                    }
                    prop_assert!(fails(span.start), "{} at {span:?}", part.path);
                    prop_assert!(fails(Tick(span.end.0 - 1)), "{} at {span:?}", part.path);
                }
            }
        }

        /// Who accepts all pictures has seen all differences: each one is left to at least one of them.
        #[test]
        fn nothing_is_left_out(
            (old, new) in pair(),
            picks in prop::collection::vec((0_usize..4, 0_usize..16), 1..4),
        ) {
            let (old, new) = (with_registers(&old), with_registers(&new));
            let d = diff(&old, &new);
            let paths: Vec<&str> = new.with_parts().map(|(_, path)| path.as_str()).collect();
            let mut view = View::of(Table::of([0; 0].map(|_: i32| "")));
            for (i, (kind, signal)) in picks.iter().enumerate() {
                let some = paths.get(*signal).copied();
                let name = format!("p{i}");
                view = match kind {
                    0 => view.also(&name, Table::of(some)),
                    1 => view.also(&name, Plot::of(some)),
                    2 => view.also(&name, SequenceDiagram::all()),
                    _ => view.also(&name, Plot::all()),
                };
            }
            let pictures: Vec<View> = view.pictures().map(|(_, view)| view).collect();
            let all: Vec<Diff> = (pictures.iter())
                .map(|view| own(&old, &new, &d, view).into_owned())
                .collect();
            for signal in &d.signals {
                let is_told = |own: &Diff| parts_tell(&old, &new, signal, own);
                let is_in = |own: &Diff| own.signals.contains(signal) || is_told(own);
                prop_assert!(all.iter().any(is_in), "{signal:?}");
            }
            for message in &d.messages {
                prop_assert!(all.iter().any(|own| own.messages.contains(message)));
            }
            for entry in &d.log {
                prop_assert!(all.iter().any(|own| own.log.contains(entry)));
            }
            for field in &d.fields {
                prop_assert!(all.iter().any(|own| own.fields.contains(field)));
            }
            for note in &d.notes {
                prop_assert!(all.iter().any(|own| own.notes.contains(note)));
            }
            prop_assert!(all.iter().all(|own| own.end == d.end));
            // What a picture leaves out is in another one, so none of them names it.
            let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default());
            let has_all = picks.iter().any(|(kind, _)| *kind > 2);
            let has_messages = picks.iter().any(|(kind, _)| *kind == 2);
            if has_all && has_messages {
                prop_assert!(!text.contains("also differs"), "{text}");
            }
        }
    }
}
