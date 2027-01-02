//! Several curves on one axis, see [`Plot::together`](crate::Plot::together).

use std::collections::HashSet;
use std::rc::Rc;

use super::plot::{Kin, Role, Shown, Side, Track};
use crate::recording::Recording;

/// Adds the signals that share an axis with one of `tracks`.
pub(super) fn add_peers<'a>(
    tracks: &mut Vec<Track<'a>>,
    (old, new): (&'a Recording, &'a Recording),
    view: &Shown,
) {
    let known: HashSet<String> = tracks.iter().map(|track| track.path.clone()).collect();
    for signals in &view.curves.shared {
        if !signals.iter().any(|signal| known.contains(&**signal)) {
            continue;
        }
        for signal in signals.iter().filter(|signal| !known.contains(&***signal)) {
            let Some(side) = Side::find(new, signal, view) else {
                continue;
            };
            tracks.push(match Side::find(old, signal, view) {
                Some(old) if view.names_of_sides().are_named() => Track::agreeing(old, side, view),
                _ => Track::same(old, side, view),
            });
        }
    }
}

/// Moves the signals that share an axis into one track. If several of them differ, each of these has a track with the others behind
/// it, as nobody could tell so many red and green curves apart.
pub(super) fn share_axes<'a>(
    old: Option<&'a Recording>,
    view: &Shown,
    mut tracks: Vec<Track<'a>>,
) -> Vec<Track<'a>> {
    for signals in &view.curves.shared {
        let index = |track: &Track| signals.iter().position(|signal| **signal == *track.path);
        let is_on_it = |track: &Track| index(track).is_some() && track.is_numeric();
        let Some(first) = tracks.iter().position(is_on_it) else {
            continue;
        };
        let (mut own, others): (Vec<Track>, Vec<Track>) = tracks.into_iter().partition(is_on_it);
        tracks = others;
        own.sort_by_key(index);
        let joined = match own.iter().filter(|track| track.differs()).count() {
            _ if own.len() < 2 => own,
            0 | 1 => vec![in_one_plot(old, view, own)],
            _ => one_behind_the_other(own),
        };
        tracks.splice(first..first, joined);
    }
    tracks
}

/// All of these signals in one plot. At most one of them differs.
fn in_one_plot<'a>(old: Option<&'a Recording>, view: &Shown, mut all: Vec<Track<'a>>) -> Track<'a> {
    let title = common_name(&all);
    let main = all
        .iter()
        .position(|track| track.differs() && track.changed.is_some());
    let main = main.or_else(|| all.iter().position(|track| !track.differs()));
    let place = main.unwrap_or(0);
    let mut main = all.remove(place);
    main.place = place;
    for mut peer in all {
        main.references.append(&mut peer.references);
        peer.kin = Kin::Peer;
        main.references.push(peer);
    }
    main.title = Some(title);
    main.show_both(old, view);
    main
}

/// A plot for each signal that differs, with the same axis, and the others behind it.
fn one_behind_the_other(all: Vec<Track>) -> Vec<Track> {
    let on_axis: Rc<[Track]> = all.clone().into();
    let differing = all.into_iter().filter(Track::differs);
    let plots = differing.map(|mut track| {
        let others = on_axis.iter().filter(|other| other.path != track.path);
        let behind = others.filter_map(|other| {
            let side = other.side(false)?;
            let (path, label) = (other.path.clone(), other.label.clone());
            let mut behind = Track::new(path, label, other.names.clone());
            behind.sides = vec![(side, Role::Same)];
            behind.before = other.side(true);
            behind.kin = Kin::Behind;
            Some(behind)
        });
        track.references.splice(0..0, behind);
        track.on_axis = Rc::clone(&on_axis);
        track
    });
    plots.collect()
}

/// What several signals have in common, or the names of all of them: `i [A]` for `i.u [A]` and `i.v [A]`.
fn common_name(all: &[Track]) -> String {
    let parts = all.iter().map(|track| match track.label.rsplit_once(" [") {
        Some((name, unit)) => (name, format!(" [{unit}")),
        None => (track.label.as_str(), String::new()),
    });
    let (names, units): (Vec<&str>, Vec<String>) = parts.unzip();
    let groups: Option<Vec<&str>> = (names.iter())
        .map(|name| Some(name.rsplit_once('.')?.0))
        .collect();
    let name = match groups.as_deref() {
        Some([first, rest @ ..]) if rest.iter().all(|other| other == first) => (*first).to_owned(),
        _ => names.join(", "),
    };
    name + units.first().map_or("", String::as_str)
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::time::Duration;

    use crate::render::{TermOptions, document, document_diff, terminal, terminal_diff};
    use crate::{Edge, Interpolation, Plot, Recorder, Recording, Timebase, View, diff};

    /// The currents of a motor, with the amplitude of each phase in the second half, and a limit.
    fn motor(amplitudes: [f64; 3], end: u32) -> Recording {
        let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
        let phases = ["i.u", "i.v", "i.w"].map(|name| rec.real(name, 1));
        let limit = rec.real("limit", 1);
        for signal in phases.into_iter().chain([limit]) {
            rec.unit(signal, "A");
        }
        for phase in phases {
            rec.tolerance(phase, 1.0);
        }
        for t in 0..end {
            rec.tick(t.into());
            for (i, phase) in (0_u8..).zip(phases) {
                let height = if t < 20 {
                    10.0
                } else {
                    amplitudes[usize::from(i)]
                };
                let angle = TAU * (f64::from(t) / 20.0 - f64::from(i) / 3.0);
                rec.set(phase, height * angle.sin());
            }
            rec.set(limit, 16.0);
        }
        rec.finish()
    }

    fn plot() -> Plot {
        Plot::of(["i"]).together(["i"])
    }

    fn accepted() -> Recording {
        motor([10.0; 3], 40)
    }

    fn svg_of(new: &Recording, plot: Plot) -> String {
        let old = accepted();
        document_diff(&old, new, &diff(&old, new), &View::of(plot)).text
    }

    fn plain() -> TermOptions {
        TermOptions::default().width(80)
    }

    /// What stands next to the plots.
    fn headings(svg: &str) -> Vec<&str> {
        let texts = svg.split("<text x=\"12\" ").skip(1);
        let texts = texts.filter_map(|text| text.split_once('>')?.1.split('<').next());
        texts.filter(|text| text.ends_with(" [A]")).collect()
    }

    fn count(svg: &str, class: &str) -> usize {
        svg.matches(&format!("<path class=\"{class}\"")).count()
    }

    #[test]
    fn a_recording_has_one_plot() {
        let view = View::of(plot());
        let svg = document(&accepted(), &view).text;
        assert_eq!(headings(&svg), ["i [A]"]);
        for name in [">i.u<", ">i.v<", ">i.w<"] {
            assert!(svg.contains(name), "{svg}");
        }
        insta::assert_snapshot!(terminal(&accepted(), &view, &plain()));
    }

    #[test]
    fn one_that_differs_is_among_the_others() {
        let svg = svg_of(&motor([10.0, 6.0, 10.0], 40), plot());
        assert_eq!(headings(&svg), ["i [A]"]);
        assert!(!svg.contains("\"behind\""), "{svg}");
        assert!(svg.contains("class=\"gone\"") && svg.contains("class=\"fresh\""));
    }

    #[test]
    fn each_of_several_that_differ_has_a_plot() {
        let (old, new) = (accepted(), motor([10.0, 6.0, 14.0], 40));
        let svg = svg_of(&new, plot());
        assert_eq!(headings(&svg), ["i.v [A]", "i.w [A]"]);
        assert_eq!(count(&svg, "behind"), 4);
        let d = diff(&old, &new);
        insta::assert_snapshot!(terminal_diff(&old, &new, &d, &View::of(plot()), &plain()));
    }

    /// Nothing else is different, so there is no reason for several plots.
    #[test]
    fn a_longer_recording_has_one_plot() {
        let svg = svg_of(&motor([10.0; 3], 50), plot());
        assert_eq!(headings(&svg), ["i [A]"]);
        // The accepted curves don't end at the right edge.
        for name in ["i.u", "i.v", "i.w"] {
            assert_eq!(svg.matches(&format!(">{name}<")).count(), 1, "{svg}");
        }
    }

    /// Each signal keeps its reference and its difference.
    #[test]
    fn options_of_the_signals() {
        let plot = plot().reference("i.v", "limit").difference("i.v");
        let svg = svg_of(&motor([10.0, 6.0, 10.0], 40), plot.clone());
        assert_eq!(headings(&svg), ["i [A]", "Δ i.v [A]"]);
        assert!(svg.contains(">limit<"), "{svg}");
        let svg = svg_of(&motor([14.0, 6.0, 10.0], 40), plot);
        assert_eq!(headings(&svg), ["i.u [A]", "i.v [A]", "Δ i.v [A]"]);
        assert_eq!(svg.matches(">limit<").count(), 1, "{svg}");
    }

    /// From one curve to another one in the same plot, there is no room for a line.
    #[test]
    fn a_message_inside_a_plot_is_a_short_arrow() {
        let mut rec = Recorder::new(Timebase::ticks());
        let [a, b] = ["a", "b"].map(|name| rec.int::<u8>(name));
        let mut sent = None;
        for t in 0..10 {
            rec.tick(t);
            rec.set(a, 1);
            rec.set(b, 5);
            match t {
                2 => sent = Some(rec.send("a", "b", "sync")),
                4 => rec.arrive(sent.take().unwrap()),
                _ => {}
            }
        }
        let view = View::of(Plot::all().together(["a", "b"]));
        let svg = document(&rec.finish(), &view).text;
        assert!(svg.contains(">sync<"), "{svg}");
    }

    /// Not below another plot, where the signal is only behind.
    #[test]
    fn a_ruler_is_below_its_signal() {
        let plot = plot().ruler("high", Edge::above("i.w", 5.0), Edge::below("i.w", 5.0));
        let svg = svg_of(&motor([10.0, 6.0, 14.0], 40), plot);
        let at = |text: &str| svg.find(text).unwrap();
        assert!(at(">i.w [A]<") < at(">high<"), "{svg}");
    }

    #[test]
    fn what_does_not_fit_together() {
        let recording = accepted();
        let error = |plot: Plot| View::of(plot).check(&recording).unwrap_err();
        assert_eq!(View::of(plot()).check(&recording), Ok(()));
        assert_eq!(
            error(Plot::of(["i.u"]).together(["i.u", "i.v"])),
            "`i.v` isn't in this plot, so it can't be together with others"
        );
        assert_eq!(
            error(Plot::all().together(["i.u"])),
            "`i.u` is alone, but `together` needs at least two signals"
        );
        assert_eq!(error(plot().together(["i"])), "`i.u` can't be on two axes");
        assert_eq!(
            error(plot().interpolation("i.w", Interpolation::Stem)),
            "`i.w` shares an axis, so it can't have stems"
        );
        assert_eq!(
            error(Plot::all().together(["i"]).reference("limit", "i.u")),
            "`i.u` is a reference, so it can't share an axis"
        );
        let mut rec = Recorder::new(Timebase::ticks());
        let (speed, _) = (rec.real("speed", 1), rec.real("torque", 1));
        rec.unit(speed, "rpm");
        rec.bool("on");
        let recording = rec.finish();
        let error = |with: &str| {
            let plot = Plot::all().together(["speed", with]);
            View::of(plot).check(&recording).unwrap_err()
        };
        assert_eq!(
            error("torque"),
            "curves on one axis need the same unit, but `torque` has none and `speed` has `rpm`"
        );
        assert_eq!(
            error("on"),
            "a shared axis needs a number or a duration, `on` is bool"
        );
    }
}
