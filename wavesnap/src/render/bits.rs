//! Rows for the bits of a register, see [`Plot::bits`](crate::Plot::bits).
//!
//! They belong to the picture only: what is recorded and compared is the whole number. So they have recordings of their own, and
//! their rows are added to a finished [`Picture`].

use std::ops::Range;

use super::plot::{Picture, Role, Shown, Side, Track};
use crate::diff::{Diff, deviations};
use crate::recording::Recording;
use crate::recording::builder::RecordingBuilder;
use crate::signal::{Kind, SignalDecl, SignalId, SignalPath};
use crate::time::Tick;
use crate::value::Value;
use crate::view::{Look, View};

/// The bits of all registers for which a view wants rows.
pub(super) struct Bits(Vec<Register>);

struct Register {
    path: Box<str>,
    bits: Vec<Bit>,
    /// A bool for each of the bits, in the accepted recording and in the new one. `None` if that one doesn't have the register.
    sides: [Option<Recording>; 2],
}

struct Bit {
    path: String,
    name: String,
    /// Where the test fails because of it: the register differs, and this bit does.
    fails: Vec<Range<Tick>>,
    /// Whether it isn't the same everywhere.
    differs: bool,
}

impl Bits {
    /// `old`: the accepted recording, if there are two.
    pub(super) fn of(old: Option<(&Recording, &Diff)>, new: &Recording, view: &View) -> Self {
        let shown = Shown::new(view, new, old.map(|(old, _)| old));
        let all = shown.bits().map(|(path, names)| {
            let numbers: Vec<u32> = names.iter().map(|(bit, _)| *bit).collect();
            let sides = [old.map(|(old, _)| old), Some(new)]
                .map(|w| w.and_then(|w| split(w, path, &numbers)));
            let fails = old.map_or(&[][..], |(_, diff)| diff.spans_of(path));
            let bits = names.iter().enumerate().map(|(i, (bit, name))| {
                let id = SignalId::from_index(i);
                let differing = match &sides {
                    [Some(old), Some(new)] => deviations((old, id), (new, id)),
                    _ => Vec::new(),
                };
                Bit {
                    path: format!("{path} bit {bit}"),
                    name: name.to_string(),
                    fails: in_both(&differing, fails),
                    differs: !differing.is_empty(),
                }
            });
            Register {
                path: path.into(),
                bits: bits.collect(),
                sides,
            }
        });
        Self(all.collect())
    }
}

impl Register {
    /// The rows below that of the register. Without `context`, only of the bits that differ.
    fn tracks<'a>(&'a self, register: &Track, context: bool) -> Vec<Track<'a>> {
        let role = register.sides.first().map(|(_, role)| *role);
        // The register itself is there for context.
        let context = context || register.changed.is_some() && register.apart().is_empty();
        let ends = self
            .sides
            .each_ref()
            .map(|w| w.as_ref().map(Recording::end));
        let rows = self.bits.iter().enumerate().filter_map(|(i, bit)| {
            let side = |w: &'a Recording| Side {
                w,
                id: SignalId::from_index(i),
                look: Look::default(),
            };
            let [old, new] = self.sides.each_ref().map(|w| w.as_ref().map(side));
            let (sides, changed) = match (role, old, new) {
                (Some(Role::Removed), Some(old), _) => (vec![(old, Role::Removed)], None),
                (Some(role), _, Some(new)) => (vec![(new, role)], None),
                // Both curves, as they have names.
                (None, Some(old), Some(new))
                    if bit.differs
                        || register.names.are_named()
                        || context && ends[0] != ends[1] =>
                {
                    (Vec::new(), Some((old, new, &bit.fails[..])))
                }
                (None, Some(_), Some(new)) if context => (vec![(new, Role::Same)], None),
                _ => return None,
            };
            let names = register.names.clone();
            let mut track = Track::new(bit.path.clone(), bit.name.clone(), names);
            track.rest = register.rest.clone().filter(|_| changed.is_some());
            (track.sides, track.changed) = (sides, changed);
            Some(track)
        });
        rows.collect()
    }
}

impl<'a> Picture<'a> {
    /// With the rows of bits, below those of their registers. In a diff without `context`, only of bits that differ.
    pub(super) fn with_bits(mut self, bits: &'a Bits, context: bool) -> Self {
        for register in &bits.0 {
            let is_it = |track: &Track| track.path == *register.path && track.difference.is_none();
            let row = (self.tracks.iter()).position(|track| track.signals().any(is_it));
            if let Some(row) = row {
                let found = self.tracks[row].signals().find(|track| is_it(track));
                let rows = found.map_or_else(Vec::new, |track| register.tracks(track, context));
                let below = row + 1;
                self.tracks.splice(below..below, rows);
            }
        }
        self
    }
}

/// A recording with a bool for each of these bits of the signal. `None` if it has no such whole number.
fn split(w: &Recording, path: &str, bits: &[u32]) -> Option<Recording> {
    let id = w.lookup(path)?;
    if !matches!(w.decl(id).kind, Kind::Int { .. }) {
        return None;
    }
    let mut builder = RecordingBuilder::new(w.timebase());
    let signals: Vec<SignalId> = (bits.iter().enumerate())
        .map(|(i, _)| {
            let path = SignalPath::new(&format!("bit{i}")).expect("valid");
            let decl = SignalDecl::new(path, Kind::Bool);
            builder.declare(decl).expect("each name is new")
        })
        .collect();
    for (tick, value) in w.trace(id).changes() {
        builder.advance(*tick).expect("one after the other");
        for (signal, bit) in signals.iter().zip(bits) {
            let value = match value {
                // Negative numbers are in two's complement.
                Value::Int(number) => Value::Bool(number >> bit & 1 == 1),
                _ => Value::Undefined,
            };
            builder.set(*signal, value).expect("of this type");
        }
    }
    let split = builder.finish(w.end()).expect("nothing is later");
    // So that what it allows is drawn as such.
    Some(split.with_tolerances(w.time_tolerance(), |decl| decl.tolerance.clone()))
}

/// Where both lists have a range. Each one is in order.
fn in_both(a: &[Range<Tick>], b: &[Range<Tick>]) -> Vec<Range<Tick>> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        let both = x.start.max(y.start)..x.end.min(y.end);
        if both.start < both.end {
            out.push(both);
        }
        if x.end < y.end {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::diff::tests::pair;
    use crate::render::{TermOptions, document, document_diff, interactive, terminal_diff};
    use crate::{Plot, Recorder, Timebase, diff};

    /// Each tick one value.
    fn word(values: &[i8], tolerance: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_secs(1)));
        rec.time_tolerance(Duration::from_secs(tolerance));
        let word = rec.int::<i8>("word");
        for (t, value) in values.iter().enumerate() {
            rec.tick(t as u64);
            rec.set(word, *value);
        }
        rec.finish()
    }

    fn view() -> View {
        View::of(Plot::all().bits("word", [(0, "ready"), (7, "sign")]))
    }

    /// The names of the rows in a picture of the differences, each with the spans in which the test fails.
    fn rows(old: &Recording, new: &Recording, context: bool) -> Vec<(String, Vec<[u64; 2]>)> {
        let (view, diff) = (view(), diff(old, new));
        let bits = Bits::of(Some((old, &diff)), new, &view);
        let picture = Picture::of_diff(old, new, &diff, &view, context).with_bits(&bits, context);
        let spans = |track: &Track| {
            let spans = track.changed.map_or(&[][..], |(_, _, spans)| spans);
            spans.iter().map(|s| [s.start.0, s.end.0]).collect()
        };
        let rows = picture.tracks.iter();
        rows.map(|track| (track.label.clone(), spans(track)))
            .collect()
    }

    #[test]
    fn only_bits_that_differ_are_in_a_difference() {
        let (old, new) = (word(&[0, 1, 1, 3], 0), word(&[0, 0, 1, 1], 0));
        let word = ("word".to_owned(), vec![[1, 2], [3, 4]]);
        // Bit 1 has no name, and differs in the last tick.
        let ready = ("ready".to_owned(), vec![[1, 2]]);
        assert_eq!(rows(&old, &new, false), [word.clone(), ready.clone()]);
        let sign = ("sign".to_owned(), vec![]);
        assert_eq!(rows(&old, &new, true), [word, ready, sign]);
    }

    #[test]
    fn negative_numbers_are_in_twos_complement() {
        let (old, new) = (word(&[0, 0], 0), word(&[0, -2], 0));
        let expected = [("word", vec![[1, 2]]), ("sign", vec![[1, 2]])];
        let expected = expected.map(|(name, spans)| (name.to_owned(), spans));
        assert_eq!(rows(&old, &new, false), expected);
    }

    #[test]
    fn what_the_time_tolerance_allows_does_not_fail() {
        let (old, new) = (word(&[0, 1, 1, 1], 1), word(&[0, 0, 1, 1], 1));
        assert!(diff(&old, &new).is_empty());
        let expected = ["word", "ready"].map(|name| (name.to_owned(), vec![]));
        assert_eq!(rows(&old, &new, false), expected);
    }

    #[test]
    fn a_register_with_names_for_its_bits_is_not_a_curve() {
        let svg = document(&word(&[0, 1, 3], 0), &view()).text;
        for text in [">0<", ">1<", ">3<", ">ready<", ">sign<"] {
            assert!(svg.contains(text), "{text}: {svg}");
        }
    }

    proptest! {
        /// Also if a recording doesn't have the register, or has another type there.
        #[test]
        fn rows_fit_any_recordings((old, new) in pair(), bit in 0_u32..8) {
            let names: Vec<_> = new.signals().iter().map(|d| d.path.to_string()).collect();
            let plot = names.iter().fold(Plot::all(), |plot, name| {
                plot.bits(name, [(bit, "name of a bit")])
            });
            let (view, diff) = (View::of(plot), diff(&old, &new));
            let _ = document_diff(&old, &new, &diff, &view);
            let _ = terminal_diff(&old, &new, &diff, &view, &TermOptions::default());
            let _ = interactive(Some(&old), &new, &view);
        }
    }
}
