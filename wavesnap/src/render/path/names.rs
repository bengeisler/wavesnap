//! What stands at the axes of a path, and next to each line.

use std::collections::BTreeSet;

use crate::render::plot::Track;
use crate::representation::Form;

/// The names of both axes, and of what is in the plot: none if the axes say it already.
///
/// `L.re` over `L.im` and `unit.re` over `unit.im` are `L` and `unit`, over axes named `re` and `im`.
pub(super) fn of(all: &[([Track; 2], Form)]) -> ([String; 2], Vec<Option<String>>) {
    if let Some(names) = in_common(all) {
        return names;
    }
    let own = || all.iter().filter(|(_, form)| *form != Form::Reference);
    let different = |i: usize| -> Vec<&str> {
        let mut labels: Vec<&str> = Vec::new();
        for (both, _) in own() {
            if !labels.contains(&both[i].label.as_str()) {
                labels.push(&both[i].label);
            }
        }
        labels
    };
    let axes = [different(0), different(1)];
    // If they differ only in `x`, that one is the name.
    let telling = usize::from(axes[1].len() > 1 || axes[0].len() == 1);
    let is_only = own().count() == 1;
    let first = own().next();
    let names = all.iter().map(|(both, form)| {
        let is_known = is_only && *form != Form::Reference;
        let i = if *form == Form::Reference { 1 } else { telling };
        let (target, _) = first.filter(|_| !is_known)?;
        Some(both[i].name_for(&target[i]).to_owned())
    });
    (axes.map(|labels| labels.join(", ")), names.collect())
}

/// If each name consists of what it is, and the same name for an axis.
fn in_common(all: &[([Track; 2], Form)]) -> Option<([String; 2], Vec<Option<String>>)> {
    if all.len() < 2 {
        return None;
    }
    let parts = |track: &Track| -> Option<(String, String, Option<String>)> {
        let (name, unit) = match track.label.rsplit_once(" [") {
            Some((name, unit)) => (name, Some(format!(" [{unit}"))),
            None => (track.label.as_str(), None),
        };
        let (what, axis) = name.rsplit_once('.')?;
        Some((what.to_owned(), axis.to_owned(), unit))
    };
    let mut axes: [Option<(String, Option<String>)>; 2] = [None, None];
    let mut names = BTreeSet::new();
    // What isn't a reference first, as it has the right unit.
    let is_reference = |(_, form): &&([Track; 2], Form)| *form == Form::Reference;
    let own = all.iter().filter(|one| !is_reference(one));
    for (both, form) in own.chain(all.iter().filter(is_reference)) {
        let [x, y] = [parts(&both[0])?, parts(&both[1])?];
        if x.0 != y.0 || !names.insert(x.0.clone()) {
            return None;
        }
        for (axis, (_, name, unit)) in axes.iter_mut().zip([x, y]) {
            let (known, known_unit) = axis.get_or_insert((name.clone(), unit.clone()));
            if *known != name || (*form != Form::Reference && *known_unit != unit) {
                return None;
            }
        }
    }
    let [x, y] = axes.map(|axis| axis.map(|(name, unit)| name + &unit.unwrap_or_default()));
    let names = all
        .iter()
        .map(|(both, _)| Some(parts(&both[0])?.0))
        .collect();
    Some(([x?, y?], names))
}
