//! Markers and rulers of a picture: where they stand, and what they say.
//!
//! A marker belongs to a signal and stands below its plot. A ruler between two signals stands above all
//! plots. How they look is up to the renderers.

use super::plot::{Shown, TimeLabels, Track};
use crate::annotation::{AnnotationKind, Stretch};
use crate::recording::Recording;
use crate::time::Tick;

/// Which recording a [`Run`] is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Tone {
    /// From the only one, or it is the same in both.
    Same,
    /// From the accepted one.
    Gone,
    /// From the new one.
    Fresh,
}

/// Names up to this length stand on the left, like those of signals. Others can be whole sentences.
pub(super) const MAX_NAME: usize = 24;
/// Times that don't fit into their brackets are in at most this many rows below them.
pub(super) const MAX_ROWS: usize = 3;
/// If more don't fit, none of them is shown.
const MAX_OUTSIDE: usize = 60;

/// A line with the labels of markers and rulers that don't occur.
pub(super) fn not_found(labels: &[&str]) -> Option<String> {
    let named = labels.iter().map(|label| match label.trim() {
        "" => "a marker or ruler without a label",
        label => label,
    });
    let named: Vec<&str> = named.collect();
    (!named.is_empty()).then(|| format!("not found: {}", named.join(", ")))
}

/// Where a marker or ruler occurs in a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Run {
    pub(super) tone: Tone,
    pub(super) measures: Vec<Measure>,
}

/// One occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Measure {
    pub(super) stretch: Stretch,
    /// How long it is, with the unit: `800 ms`. Empty for a marker.
    pub(super) time: String,
    /// The same without the unit, which is at the time axis.
    pub(super) number: String,
    /// Whether the other recording has the same one.
    pub(super) is_shared: bool,
}

impl Measure {
    fn new(stretch: Stretch, is_point: bool, labels: &TimeLabels) -> Self {
        let (mut time, mut number) = (String::new(), String::new());
        if !is_point {
            [time, number] = labels.between(&stretch);
        }
        Self {
            stretch,
            time,
            number,
            is_shared: false,
        }
    }
}

/// Finds places for texts next to their lines, each `(at, width)` from left to right, between `left` and `right`:
/// the row, and whether it is on the left of its line. No text covers another one, and no line runs through one.
pub(super) fn places(texts: &[(f64, f64)], [left, right]: [f64; 2]) -> Vec<Option<(usize, bool)>> {
    let mut places = vec![None; texts.len()];
    if texts.len() > MAX_OUTSIDE {
        return places;
    }
    // The line, the text, and the row.
    let mut taken: Vec<(f64, [f64; 2], usize)> = Vec::new();
    for (i, &(at, width)) in texts.iter().enumerate().rev() {
        let all = [false, true]
            .into_iter()
            .flat_map(|is_left| (0..MAX_ROWS).map(move |row| (row, is_left)));
        let mut all = all;
        places[i] = all.find(|&(row, is_left)| {
            let [from, to] = if is_left {
                [at - width, at]
            } else {
                [at, at + width]
            };
            from >= left
                && to <= right
                && taken.iter().all(|&(line, [start, end], other)| {
                    let is_in = |x: f64, from: f64, to: f64| from < x && x < to;
                    match other.cmp(&row) {
                        std::cmp::Ordering::Equal => to <= start || end <= from,
                        std::cmp::Ordering::Less => !is_in(at, start, end),
                        std::cmp::Ordering::Greater => !is_in(line, from, to),
                    }
                })
        });
        if let Some((row, is_left)) = places[i] {
            let text = if is_left {
                [at - width, at]
            } else {
                [at, at + width]
            };
            taken.push((at, text, row));
        }
    }
    places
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
    /// One, or in a diff, the accepted and the new one if they aren't the same. Each has all of its recording.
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
            let is_in = |track: &&Track| track.signals().any(|signal| signal.path == path);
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
                let in_recording = |w| annotation.stretches(w, |path| view.name_of(path));
                let (gone, fresh) = (old.and_then(in_recording), in_recording(new));
                // If a ruler is as long as before, but this is no longer the time in which it counts, one wants to see it.
                let in_unit = annotation.unit.as_deref().and_then(track_of);
                let is_changed = || in_unit.is_some() && gone != fresh;
                let is_hidden =
                    first.is_none() && second.is_none() && old.is_some() && !is_changed();
                if is_hidden && paths.iter().any(|path| view.shows(path)) {
                    return None;
                }
                let run = |tone, stretches: Vec<Stretch>| Run {
                    tone,
                    measures: (stretches.into_iter())
                        .map(|stretch| Measure::new(stretch, to.is_none(), labels))
                        .collect(),
                };
                // Of two recordings with names, only what the tolerance doesn't allow is worth two of them.
                let agrees = view.names_of_sides().are_named() && {
                    let differs = |track: &Track| !track.fails().is_empty();
                    let of = |path: &String| {
                        let is_it = |track: &&Track| track.path == *path;
                        tracks.iter().flat_map(Track::signals).find(is_it)
                    };
                    !paths.iter().filter_map(of).any(differs)
                };
                let are_same = |old: &[Stretch], new: &[Stretch]| {
                    old.len() == new.len() && old.iter().zip(new).all(|(a, b)| a.is_same(b))
                };
                let runs = match (gone, fresh) {
                    (Some(old), Some(new)) if !are_same(&old, &new) && !agrees => {
                        let mut runs = [run(Tone::Gone, old), run(Tone::Fresh, new)];
                        mark_shared(&mut runs);
                        runs.into()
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

    /// Whether there is at least one.
    pub(super) fn occurs(&self) -> bool {
        self.runs.iter().any(|run| !run.measures.is_empty())
    }

    /// Whether its name stands on the left.
    pub(super) fn has_short_name(&self) -> bool {
        self.label.chars().count() <= MAX_NAME
    }

    pub(super) fn is_below(&self, track: &Track) -> bool {
        self.track.as_ref() == Some(&track.path)
    }

    /// Where something starts or ends.
    pub(super) fn ticks(&self) -> impl Iterator<Item = Tick> {
        let stretches = self.runs.iter().flat_map(|run| &run.measures);
        stretches.map(|measure| &measure.stretch).flat_map(|s| {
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

/// Marks what both have.
fn mark_shared(runs: &mut [Run; 2]) {
    let [old, new] = runs;
    let mut others = new.measures.iter_mut().peekable();
    for measure in &mut old.measures {
        let start = measure.stretch.ticks.start;
        while others
            .next_if(|other| other.stretch.ticks.start < start)
            .is_some()
        {}
        if let Some(other) = others.next_if(|other| other.stretch.is_same(&measure.stretch)) {
            (measure.is_shared, other.is_shared) = (true, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::render::plot::Picture;
    use crate::{Edge, Plot, Recorder, Timebase, View, diff};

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
    fn what_is_not_found_has_a_name() {
        assert_eq!(not_found(&[]), None);
        assert_eq!(not_found(&["a", "b"]).unwrap(), "not found: a, b");
        assert_eq!(
            not_found(&[" "]).unwrap(),
            "not found: a marker or ruler without a label"
        );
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
            let of = |run: &Run| (run.tone, run.measures[0].time.clone());
            marker.runs.iter().map(of).collect()
        };
        let times: Vec<_> = picture.markers.iter().map(runs).collect();
        let [accepted, new] = ["50 ms", "60 ms"].map(str::to_owned);
        assert_eq!(times[0], [(Tone::Gone, accepted), (Tone::Fresh, new)]);
        // `on` is the same in both, so it isn't shown, and neither is its marker.
        assert_eq!(times.len(), 2);
        assert_eq!(
            times[1],
            [Tone::Gone, Tone::Fresh].map(|tone| (tone, String::new()))
        );
    }

    /// A timer with the preset time `pt`, whose output comes after `delay`. Both in ms, a cycle takes 10 ms.
    fn timer(pt: u16, delay: u16) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(10)));
        let (on, out, preset) = (rec.bool("on"), rec.bool("out"), rec.int::<u16>("pt"));
        rec.unit(preset, "ms");
        for t in 0..20_u16 {
            rec.tick(t.into());
            rec.set(on, t >= 2);
            rec.set(out, 10 * t >= 20 + delay);
            rec.set(preset, pt);
        }
        rec.finish()
    }

    fn in_pt(plot: Plot) -> View {
        View::of(plot.ruler_in("pt", "delay", Edge::rise("on"), Edge::rise("out")))
    }

    /// The times of the only marker, with the sign of each recording.
    fn times_of_diff(old: &Recording, new: &Recording) -> Vec<(Tone, String)> {
        let d = diff(old, new);
        let view = in_pt(Plot::all());
        let picture = Picture::of_diff(old, new, &d, &view, false);
        let runs = picture.markers.iter().flat_map(|marker| &marker.runs);
        runs.map(|run| (run.tone, run.measures[0].time.clone()))
            .collect()
    }

    #[test]
    fn a_ruler_that_counts_in_a_signal() {
        let time = |pt, delay| {
            let view = in_pt(Plot::all());
            let w = timer(pt, delay);
            let picture = Picture::of_recording(&w, &view);
            picture.markers[0].runs[0].measures[0].time.clone()
        };
        assert_eq!(time(50, 50), "pt");
        assert_eq!(time(50, 60), "pt + 10 ms");
        assert_eq!(time(50, 30), "pt - 20 ms");
        // The output can only change with the next cycle.
        assert_eq!(time(55, 60), "pt + 5 ms");
        // It isn't there before the recording ends.
        assert_eq!(time(50, 500), "at least 180 ms");
    }

    #[test]
    fn a_ruler_in_a_signal_that_differs() {
        let both = |old: &str, new: &str| {
            vec![(Tone::Gone, old.to_owned()), (Tone::Fresh, new.to_owned())]
        };
        // A mistake, another time that the timer follows, and another time that it ignores.
        assert_eq!(
            times_of_diff(&timer(50, 50), &timer(50, 60)),
            both("pt", "pt + 10 ms")
        );
        assert_eq!(
            times_of_diff(&timer(50, 50), &timer(70, 70)),
            both("pt", "pt")
        );
        assert_eq!(
            times_of_diff(&timer(50, 50), &timer(70, 50)),
            both("pt", "pt - 20 ms")
        );
        // The accepted recording doesn't have the signal yet.
        let old = delayed(5);
        let times = times_of_diff(&old, &timer(50, 60));
        assert_eq!(times, both("50 ms", "pt + 10 ms"));
    }

    #[test]
    fn a_ruler_cannot_count_in_everything() {
        let error = |rec: Recorder| {
            let view =
                View::of(Plot::all().ruler_in("pt", "r", Edge::rise("on"), Edge::fall("on")));
            view.check(&rec.finish()).unwrap_err()
        };
        let recorder = |timebase| {
            let mut rec = Recorder::new(timebase);
            rec.bool("on");
            rec
        };
        let cycles = || recorder(Timebase::cycles(Duration::from_millis(10)));
        assert_eq!(error(cycles()), "`r`: there is no signal `pt`");
        let mut rec = cycles();
        rec.bool("pt");
        assert_eq!(
            error(rec),
            "`r`: a ruler needs a number or a duration to count in, `pt` is bool"
        );
        let mut rec = cycles();
        rec.int::<u8>("pt");
        assert_eq!(
            error(rec),
            "`r`: a ruler can only count in a time, so `pt` needs to be a duration, or the unit s, ms, us or ns"
        );
        let mut rec = recorder(Timebase::ticks());
        let pt = rec.int::<u8>("pt");
        rec.unit(pt, "ms");
        assert_eq!(
            error(rec),
            "`r`: a ruler can't count in `pt`, because the recording doesn't say how long a tick is"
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
        // A reference is in the plot of its target.
        let with_reference = || Plot::of(["level"]).reference("level", "limit");
        assert_eq!(
            track(with_reference(), "limit", "limit").as_deref(),
            Some("level")
        );
        assert_eq!(
            track(with_reference(), "limit", "level").as_deref(),
            Some("level")
        );
        // It isn't in the view.
        assert_eq!(track(with_reference(), "on", "on"), None);
        assert_eq!(track(with_reference(), "on", "level"), None);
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
    fn times() {
        let labels = TimeLabels::new(Timebase::cycles(Duration::from_millis(10)), Tick(20));
        let time = |starts, ends| {
            let ticks = Tick(2)..Tick(5);
            let stretch = Stretch {
                ticks,
                starts,
                ends,
                unit: None,
            };
            let measure = Measure::new(stretch, false, &labels);
            (measure.time, measure.number)
        };
        assert_eq!(time(true, true), ("30 ms".to_owned(), "30".to_owned()));
        let open = ("at least 30 ms".to_owned(), "at least 30".to_owned());
        assert_eq!(time(false, true), open);
        assert_eq!(time(true, false), open);
        let marker = Measure::new(Stretch::point(Tick(3)), true, &labels);
        assert!(marker.time.is_empty() && marker.number.is_empty());
    }

    #[test]
    fn what_both_have_is_shared() {
        let labels = TimeLabels::new(Timebase::ticks(), Tick(20));
        let run = |tone, stretches: &[(u64, u64)]| Run {
            tone,
            measures: (stretches.iter())
                .map(|(from, to)| Stretch {
                    ticks: Tick(*from)..Tick(*to),
                    ..Stretch::point(Tick(0))
                })
                .map(|stretch| Measure::new(stretch, false, &labels))
                .collect(),
        };
        let shared = |old: &[(u64, u64)], new: &[(u64, u64)]| {
            let mut runs = [run(Tone::Gone, old), run(Tone::Fresh, new)];
            mark_shared(&mut runs);
            runs.map(|run| run.measures.iter().map(|m| m.is_shared).collect::<Vec<_>>())
        };
        assert_eq!(
            shared(&[(1, 2), (4, 6), (8, 9)], &[(1, 2), (4, 7), (8, 9)]),
            [[true, false, true], [true, false, true]]
        );
        assert_eq!(
            shared(&[(4, 6), (8, 9)], &[(1, 2), (5, 6), (8, 9)]),
            [vec![false, true], vec![false, false, true]]
        );
        assert_eq!(shared(&[], &[(1, 2)]), [vec![], vec![false]]);
    }

    #[test]
    fn places_next_to_their_lines() {
        let all = [0.0, 100.0];
        assert_eq!(
            places(&[(10.0, 20.0), (40.0, 20.0)], all),
            [Some((0, false)); 2]
        );
        // The one on the left is further down, so that the line of the other one is free.
        let near = places(&[(10.0, 20.0), (20.0, 20.0)], all);
        assert_eq!(near, [Some((1, false)), Some((0, false))]);
        assert_eq!(places(&[(90.0, 20.0)], all), [Some((0, true))]);
        assert_eq!(places(&[(5.0, 99.0)], all), [None]);
        assert_eq!(
            places(&vec![(5.0, 1.0); MAX_OUTSIDE + 1], all),
            vec![None; MAX_OUTSIDE + 1]
        );
    }

    proptest::proptest! {
        #[test]
        fn texts_and_lines_are_free(
            texts in proptest::collection::btree_map(0_u32..300, 1_u32..40, 0..40),
        ) {
            let texts: Vec<(f64, f64)> = texts.into_iter().map(|(x, w)| (x.into(), w.into())).collect();
            let found: Vec<(f64, f64, f64, usize)> = (texts.iter().zip(places(&texts, [0.0, 310.0])))
                .filter_map(|((at, width), place)| {
                    let (row, is_left) = place?;
                    Some(if is_left { (*at, at - width, *at, row) } else { (*at, *at, at + width, row) })
                })
                .collect();
            for (i, a) in found.iter().enumerate() {
                proptest::prop_assert!(a.1 >= 0.0 && a.2 <= 310.0 && a.3 < MAX_ROWS);
                for (_, b) in found.iter().enumerate().filter(|(j, _)| *j != i) {
                    proptest::prop_assert!(a.3 != b.3 || a.2 <= b.1 || b.2 <= a.1);
                    // The line of b goes through all rows down to its own.
                    proptest::prop_assert!(b.3 <= a.3 || b.0 <= a.1 || a.2 <= b.0);
                }
            }
        }
    }
}
