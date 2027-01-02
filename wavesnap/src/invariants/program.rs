//! A small random test, and what should differ if something in it is different.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use super::types;
use crate::diff::{Change, Diff, SignalDiff};
use crate::format::Snapshot;
use crate::{Recorder, Recording, Timebase};

/// Records some fields in each cycle.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Program {
    /// Their positions in [`types::all`].
    pub(super) fields: Vec<usize>,
    /// Which of its values each field has in each cycle.
    pub(super) cycles: Vec<Vec<usize>>,
}

/// One value is another one: in this cycle, of this field. Each number counts on from the first one if it is too large.
#[derive(Debug, Clone)]
pub(super) struct Edit {
    pub(super) cycle: usize,
    pub(super) field: usize,
    pub(super) value: usize,
}

impl Program {
    pub(super) fn with(&self, edits: &[Edit]) -> Self {
        let (mut new, all) = (self.clone(), types::all());
        for edit in edits {
            let field = edit.field % self.fields.len();
            let cycle = edit.cycle % self.cycles.len();
            new.cycles[cycle][field] = edit.value % all[self.fields[field]].count;
        }
        new
    }

    /// The same, but only with what the tolerance allows.
    #[cfg(test)]
    pub(super) fn with_allowed(&self, edits: &[Edit]) -> Self {
        edits.iter().fold(self.clone(), |so_far, edit| {
            let new = so_far.with(std::slice::from_ref(edit));
            let passes = self.expected(&new).is_empty() && self.lens() == new.lens();
            if passes { new } else { so_far }
        })
    }

    #[cfg(test)]
    pub(super) fn only(&self, field: usize) -> Self {
        Self {
            fields: vec![self.fields[field]],
            cycles: self.cycles.iter().map(|cycle| vec![cycle[field]]).collect(),
        }
    }

    pub(super) fn without_field(&self, field: usize) -> Self {
        let mut new = self.clone();
        new.fields.remove(field);
        for cycle in &mut new.cycles {
            cycle.remove(field);
        }
        new
    }

    pub(super) fn up_to(&self, cycles: usize) -> Self {
        Self {
            cycles: self.cycles[..cycles].to_vec(),
            ..self.clone()
        }
    }

    pub(super) fn run(&self) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        self.record(&mut rec, 0);
        rec.finish()
    }

    /// From this tick on.
    pub(super) fn record(&self, rec: &mut Recorder, from: u64) {
        let all = types::all();
        let fields: Vec<types::Record> = self.fields.iter().map(|i| (all[*i].start)(rec)).collect();
        for (t, cycle) in (from..).zip(&self.cycles) {
            rec.tick(t);
            for (record, value) in fields.iter().zip(cycle) {
                record(rec, *value);
            }
        }
    }

    /// The signals that should differ, and when.
    pub(super) fn expected(&self, new: &Self) -> BTreeMap<String, BTreeSet<u64>> {
        let all = types::all();
        let mut out: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
        for (t, (old, new)) in (0..).zip(self.cycles.iter().zip(&new.cycles)) {
            for ((field, old), new) in self.fields.iter().zip(old).zip(new) {
                let field = &all[*field];
                for (i, fails) in (field.fails)(*old, *new).into_iter().enumerate() {
                    let path = if field.is_list {
                        format!("{}.{i}", field.path)
                    } else {
                        field.path.clone()
                    };
                    if fails {
                        out.entry(path).or_default().insert(t);
                    }
                }
            }
        }
        out
    }

    /// How many elements each list has at most, as each of them is a signal.
    pub(super) fn lens(&self) -> BTreeMap<String, usize> {
        let all = types::all();
        let lists = self
            .fields
            .iter()
            .enumerate()
            .filter(|(_, field)| all[**field].is_list);
        let most = |i: usize, field: usize| {
            self.cycles
                .iter()
                .map(|cycle| (all[field].len)(cycle[i]))
                .max()
        };
        lists
            .map(|(i, field)| (all[*field].path.clone(), most(i, *field).unwrap_or(0)))
            .collect()
    }
}

/// The signals that differ, and when. Nothing else may differ.
pub(super) fn found(d: &Diff) -> BTreeMap<String, BTreeSet<u64>> {
    assert!(
        d.messages.is_empty() && d.fields.is_empty() && d.log.is_empty(),
        "{d:#?}"
    );
    assert!(d.end.is_none() && d.notes.is_empty(), "{d:#?}");
    let of_signal = |signal: &SignalDiff| match &signal.change {
        Change::Changed {
            kind: None,
            unit: None,
            spans,
        } => (
            signal.path.to_string(),
            spans
                .iter()
                .flat_map(|span| span.start.0..span.end.0)
                .collect(),
        ),
        other => panic!("{}: {other:?}", signal.path),
    };
    d.signals.iter().map(of_signal).collect()
}

/// What the file has of each tick.
pub(super) fn ticks(w: &Recording) -> Vec<String> {
    let text = Snapshot::new(w.clone()).to_string();
    let text = text.split("\nend @").next().unwrap();
    text.split("\n@").skip(1).map(str::to_owned).collect()
}

pub(super) fn lines(w: &Recording) -> Vec<String> {
    Snapshot::new(w.clone())
        .to_string()
        .lines()
        .map(str::to_owned)
        .collect()
}
