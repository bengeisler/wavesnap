//! Markers and rulers of a picture: where they stand, and what they say.
//!
//! A marker belongs to a signal and stands below its plot. A ruler between two signals stands above all
//! plots. How they look is up to the renderers.

use super::plot::{Shown, TimeLabels, Track};
use crate::annotation::{AnnotationKind, Edge, Stretch, measure, occurrences, resolve};
use crate::recording::Recording;
use crate::time::Tick;

/// Which recording a [`Run`] is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    /// From the only one, or it is the same in both.
    Same,
    /// From the accepted one.
    Gone,
    /// From the new one.
    Fresh,
}

/// Where a marker or ruler occurs in a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Run {
    pub(super) tone: Tone,
    pub(super) stretches: Vec<Stretch>,
    /// How often and how long: `7× 8 to 31 ms`. Empty for a marker that occurs once.
    pub(super) length: String,
}

/// A marker or ruler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Marker {
    pub(super) label: String,
    /// The signals of its two ends.
    pub(super) paths: [String; 2],
    /// The signal of the track below which it stands. Without, it stands above all tracks.
    pub(super) track: Option<String>,
    /// A marker has no length, a ruler has.
    pub(super) is_point: bool,
    /// One, or in a diff, the accepted and the new one if they aren't the same.
    pub(super) runs: Vec<Run>,
}

impl Marker {
    /// The markers and rulers of `view`, in its order. In a diff, those of signals that aren't in a track are
    /// left out, unless the view doesn't show these signals anyway.
    pub(super) fn all(
        view: &Shown,
        old: Option<&Recording>,
        new: &Recording,
        tracks: &[Track],
        labels: &TimeLabels,
    ) -> Vec<Self> {
        let track_of = |path: &str| {
            let is_in = |track: &&Track| {
                let sides = track.all_sides();
                (sides.iter().chain(&track.guides)).any(|s| s.decl().path.as_str() == path)
            };
            tracks.iter().find(is_in).map(|track| track.path.clone())
        };
        (view.annotations().iter())
            .filter_map(|annotation| {
                let (from, to) = match &annotation.kind {
                    AnnotationKind::Marker(at) => (at, None),
                    AnnotationKind::Ruler(from, to) => (from, Some(to)),
                };
                let paths = [from, to.unwrap_or(from)].map(|edge| edge.path().to_owned());
                let [first, second] = paths.each_ref().map(|path| track_of(path));
                let is_hidden = first.is_none() && second.is_none() && old.is_some();
                if is_hidden && paths.iter().any(|path| view.shows(path)) {
                    return None;
                }
                let run = |tone, stretches: Vec<Stretch>| Run {
                    tone,
                    length: length(&stretches, to.is_none(), labels),
                    stretches,
                };
                let gone = old.and_then(|old| stretches(old, from, to));
                let runs = match (gone, stretches(new, from, to)) {
                    (Some(old), Some(new)) if old != new => {
                        vec![run(Tone::Gone, old), run(Tone::Fresh, new)]
                    }
                    (Some(old), None) => vec![run(Tone::Gone, old)],
                    (None, Some(new)) if old.is_some() => vec![run(Tone::Fresh, new)],
                    (_, new) => vec![run(Tone::Same, new.unwrap_or_default())],
                };
                Some(Self {
                    label: annotation.label.to_string(),
                    paths,
                    track: first.filter(|track| second.as_ref() == Some(track)),
                    is_point: to.is_none(),
                    runs,
                })
            })
            .collect()
    }

    pub(super) fn is_below(&self, track: &Track) -> bool {
        self.track.as_ref() == Some(&track.path)
    }

    /// Where something starts or ends.
    pub(super) fn ticks(&self) -> impl Iterator<Item = Tick> {
        let stretches = self.runs.iter().flat_map(|run| &run.stretches);
        stretches.flat_map(|s| {
            let ends = [(s.ticks.start, s.starts), (s.ticks.end, s.ends)];
            ends.into_iter()
                .filter_map(|(tick, is_end)| is_end.then_some(tick))
        })
    }

    /// The tick whose value its curve has at the start (0) or end (1) of a stretch. The end of what a signal
    /// does itself is the last value that still belongs to it.
    pub(super) fn tick_at(&self, stretch: &Stretch, end: usize) -> Tick {
        let own = self.paths[0] == self.paths[1] && !self.is_point;
        match end {
            0 => stretch.ticks.start,
            _ if own => Tick(stretch.ticks.end.0.saturating_sub(1)),
            _ => stretch.ticks.end,
        }
    }
}

/// `None` if the recording has no such signals.
fn stretches(w: &Recording, from: &Edge, to: Option<&Edge>) -> Option<Vec<Stretch>> {
    let from = resolve(w, from).ok()?;
    Some(match to {
        Some(to) => measure(w, &from, &resolve(w, to).ok()?),
        None => occurrences(w, &from)
            .into_iter()
            .map(Stretch::point)
            .collect(),
    })
}

/// See [`Run::length`].
fn length(stretches: &[Stretch], is_point: bool, labels: &TimeLabels) -> String {
    match (stretches, is_point) {
        ([], _) => return "never".to_owned(),
        ([_], true) => return String::new(),
        (all, true) => return format!("{}×", all.len()),
        ([only], _) if !only.is_whole() => {
            return format!("at least {}", labels.length(only.len()));
        }
        _ => {}
    }
    let whole = stretches.iter().filter(|s| s.is_whole()).map(Stretch::len);
    let count = whole.clone().count();
    let mut text = String::new();
    if let Some((shortest, longest)) = whole.clone().min().zip(whole.max()) {
        if count > 1 {
            text = format!("{count}× ");
        }
        text.push_str(&labels.lengths(shortest, longest));
    }
    match stretches.len() - count {
        0 => text,
        open if text.is_empty() => format!("{open} open"),
        open => format!("{text}, {open} open"),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::render::plot::Picture;
    use crate::{Plot, Recorder, Timebase, View, diff};

    /// A 10 ms cycle recording: `on` rises at 2, `out` rises `delay` cycles later. `limit` is always 5.
    fn delayed(delay: u64) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let (on, out) = (rec.bool("on"), rec.bool("out"));
        let (level, limit) = (rec.int::<u8>("level"), rec.int::<u8>("limit"));
        rec.set(limit, 5);
        for t in 0..20 {
            rec.tick(t);
            rec.set(on, t >= 2);
            rec.set(out, t >= 2 + delay);
            rec.set(level, u8::try_from(t / 2).unwrap());
        }
        rec.finish()
    }

    #[test]
    fn accepted_and_new_lengths() {
        let (old, new) = (delayed(5), delayed(6));
        let plot = Plot::all()
            .ruler("delay", Edge::rise("on"), Edge::rise("out"))
            .marker("start", Edge::rise("on"))
            .marker("out", Edge::rise("out"));
        let (d, view) = (diff(&old, &new), View::of(plot));
        let picture = Picture::of_diff(&old, &new, &d, &view, false);
        let runs = |marker: &Marker| -> Vec<_> {
            marker
                .runs
                .iter()
                .map(|run| (run.tone, run.length.clone()))
                .collect()
        };
        let lengths: Vec<_> = picture.markers.iter().map(runs).collect();
        assert_eq!(
            lengths[0],
            [
                (Tone::Gone, "50 ms".to_owned()),
                (Tone::Fresh, "60 ms".to_owned())
            ]
        );
        // `on` is the same in both, so it isn't shown, and neither is its marker.
        assert_eq!(lengths.len(), 2);
        assert_eq!(
            lengths[1],
            [(Tone::Gone, String::new()), (Tone::Fresh, String::new())]
        );
    }

    #[test]
    fn where_markers_stand() {
        let w = delayed(5);
        let track = |plot: Plot, from: &str, to: &str| {
            let plot = plot.ruler("r", Edge::change(from), Edge::change(to));
            let view = View::of(plot);
            Picture::of_recording(&w, &view).markers[0].track.clone()
        };
        assert_eq!(track(Plot::all(), "on", "on").as_deref(), Some("on"));
        assert_eq!(track(Plot::all(), "on", "out"), None);
        // A guide is in the plot of its target.
        let guided = || Plot::of(["level"]).guide("limit", "level");
        assert_eq!(track(guided(), "limit", "limit").as_deref(), Some("level"));
        assert_eq!(track(guided(), "limit", "level").as_deref(), Some("level"));
        // It isn't in the view.
        assert_eq!(track(guided(), "on", "on"), None);
        assert_eq!(track(guided(), "on", "level"), None);
    }

    /// Signals that aren't in the view can have markers in a diff too.
    #[test]
    fn markers_of_other_signals_in_a_diff() {
        let (old, new) = (delayed(5), delayed(6));
        let count = |plot: Plot| {
            let (d, view) = (
                diff(&old, &new),
                View::of(plot.marker("m", Edge::rise("on"))),
            );
            Picture::of_diff(&old, &new, &d, &view, false).markers.len()
        };
        assert_eq!(count(Plot::of(["out"])), 1);
        assert_eq!(count(Plot::of(["out", "on"])), 0);
    }

    #[test]
    fn how_often_and_how_long() {
        let labels = TimeLabels::new(Timebase::cycles(Duration::from_millis(10)), Tick(20));
        let stretch = |start, end, starts, ends| Stretch {
            ticks: Tick(start)..Tick(end),
            starts,
            ends,
        };
        let whole = |start, end| stretch(start, end, true, true);
        let of = |stretches: &[Stretch]| length(stretches, false, &labels);
        assert_eq!(of(&[]), "never");
        assert_eq!(of(&[whole(2, 5)]), "30 ms");
        assert_eq!(of(&[whole(2, 5), whole(7, 10)]), "2× 30 ms");
        assert_eq!(
            of(&[whole(2, 5), whole(7, 9), whole(12, 17)]),
            "3× 20 to 50 ms"
        );
        assert_eq!(of(&[stretch(0, 5, false, true)]), "at least 50 ms");
        assert_eq!(
            of(&[stretch(0, 5, false, true), stretch(7, 20, true, false)]),
            "2 open"
        );
        assert_eq!(
            of(&[whole(2, 5), stretch(7, 20, true, false)]),
            "30 ms, 1 open"
        );
        let points = |count| length(&vec![Stretch::point(Tick(3)); count], true, &labels);
        assert_eq!([0, 1, 2].map(points), ["never", "", "2×"]);
    }
}
