//! Markers and rulers in the terminal: a row each, with the times in the brackets or below them, and lines to the
//! curve through cells that are free.

use super::{BLANK, Cell, Frame, Line, Paint, TermAxis};
use crate::annotation::Stretch;
use crate::render::log::Entry;
use crate::render::markers::{Marker, Measure, Run, Tone, places};
use crate::render::plot::{Side, Track, start_of, ticks_of};
use crate::render::svg::wrap;
use crate::view::Interpolation;

/// If brackets are closer than this many cells, there are bars instead of brackets, and no lines.
const DENSE: usize = 2;

/// A curve, and where its rows start.
pub(super) struct PlotAt<'a> {
    pub(super) row: usize,
    pub(super) axis: &'a TermAxis,
    pub(super) side: Side<'a>,
    /// Whether it is the accepted one.
    pub(super) is_old: bool,
}

/// The lines of the plots, and where the curves are in them.
#[derive(Default)]
pub(super) struct Rows<'a> {
    pub(super) lines: Vec<Line>,
    pub(super) plots: Vec<PlotAt<'a>>,
}

impl<'a> Rows<'a> {
    /// The plot whose rows come next.
    pub(super) fn add_plot(
        &mut self,
        axis: &'a TermAxis,
        side: Side<'a>,
        track: &Track<'a>,
        is_old: bool,
    ) {
        self.add_plot_at(self.lines.len(), axis, side, track, is_old);
    }

    pub(super) fn add_plot_at(
        &mut self,
        row: usize,
        axis: &'a TermAxis,
        side: Side<'a>,
        track: &Track<'a>,
        is_old: bool,
    ) {
        let references = track.references.iter().filter_map(|r| r.side(is_old));
        for side in [side].into_iter().chain(references) {
            self.plots.push(PlotAt {
                row,
                axis,
                side,
                is_old,
            });
        }
    }

    /// The runs with one of `tones`, below the last row.
    /// `tagged`: say which recording they are from, as the plots don't.
    pub(super) fn add_markers(
        &mut self,
        frame: &Frame,
        markers: &[&Marker],
        tones: &[Tone],
        tagged: bool,
    ) {
        for marker in markers {
            let runs = marker.runs.iter().filter(|run| tones.contains(&run.tone));
            for (i, run) in runs.enumerate() {
                let row = self.lines.len();
                let (mut lines, ends) = rows(frame, marker, run, i == 0);
                if !tagged {
                    lines[0].tag = "";
                }
                self.lines.extend(lines);
                for end in ends {
                    let curve = self.curve(marker, run.tone, &end);
                    // Nothing to point at.
                    let Some(from) = curve else { continue };
                    self.connect(end.cell, Some(from), from + 1..row, frame, end.paint);
                }
            }
        }
    }

    /// Lines from a marker above all rows.
    pub(super) fn connect_above(
        &mut self,
        frame: &Frame,
        marker: &Marker,
        run: &Run,
        ends: &[End],
    ) {
        for end in ends {
            let curve = self.curve(marker, run.tone, end);
            let to = curve.unwrap_or(self.lines.len());
            self.connect(end.cell, curve, 0..to, frame, end.paint);
        }
    }

    /// A line through all rows where something was logged.
    pub(super) fn add_log(&mut self, frame: &Frame, log: &[Entry]) {
        for entry in log {
            let ticks = if entry.differs() {
                [(entry.old, Paint::Red), (entry.new, Paint::Green)]
            } else {
                [(entry.new, Paint::Dim), (None, Paint::Dim)]
            };
            for (tick, paint) in ticks {
                if let Some(cell) = tick.and_then(|tick| frame.cell_at(tick)) {
                    self.connect(cell, None, 0..self.lines.len(), frame, paint);
                }
            }
        }
    }

    /// The row where a curve is at the end of a stretch.
    fn curve(&self, marker: &Marker, tone: Tone, end: &End) -> Option<usize> {
        let path = &marker.paths[end.index];
        let plot = (self.plots.iter())
            .filter(|plot| plot.is_old == (tone == Tone::Gone))
            .find(|plot| plot.side.decl().path.as_str() == path)?;
        let is_linear = plot.side.look.interpolation == Interpolation::Linear;
        let tick = if is_linear {
            [end.stretch.ticks.start, end.stretch.ticks.end][end.index]
        } else {
            marker.tick_at(&end.stretch, end.index)
        };
        let value = plot.side.value_at(tick)?;
        let position = plot.axis.y.position(plot.side.decl(), value)?;
        Some(plot.row + plot.axis.dot_row(position) / 4)
    }

    fn connect(
        &mut self,
        cell: usize,
        dot: Option<usize>,
        rows: std::ops::Range<usize>,
        frame: &Frame,
        paint: Paint,
    ) {
        for line in &mut self.lines[rows] {
            line.cells.resize(line.cells.len().max(frame.cells), BLANK);
            if line.cells[cell].is_free() {
                line.cells[cell] = Cell {
                    ch: frame.glyphs.line,
                    paint,
                };
            }
        }
        if let Some(row) = dot {
            self.lines[row].cells[cell] = Cell {
                ch: frame.glyphs.dot,
                paint,
            };
        }
    }
}

/// An end that has a line to its curve.
pub(super) struct End {
    cell: usize,
    stretch: Stretch,
    /// 0 for the start, 1 for the end.
    index: usize,
    paint: Paint,
}

fn paint(tone: Tone) -> Paint {
    match tone {
        Tone::Same => Paint::Marker,
        Tone::Gone => Paint::Red,
        Tone::Fresh => Paint::Green,
    }
}

fn tag(tone: Tone) -> &'static str {
    match tone {
        Tone::Same => "",
        Tone::Gone => "accepted",
        Tone::Fresh => "new",
    }
}

/// A stretch that is shown.
struct Piece<'a> {
    measure: &'a Measure,
    cells: [usize; 2],
    /// Whether an end is shown. Otherwise it goes on outside.
    shown: [bool; 2],
}

/// The rows of a run, `with_name` or below another one that has it, and the ends to draw lines to.
pub(super) fn rows(
    frame: &Frame,
    marker: &Marker,
    run: &Run,
    with_name: bool,
) -> (Vec<Line>, Vec<End>) {
    let own = paint(run.tone);
    let paint = |measure: &Measure| {
        if measure.is_shared {
            Paint::Marker
        } else {
            own
        }
    };
    let mut cells = vec![BLANK; frame.cells];
    let pieces = pieces(frame, &run.measures);
    let is_dense = is_dense(&pieces);
    let mut outside = Vec::new();
    for piece in &pieces {
        let paint = paint(piece.measure);
        let [from, to] = piece.cells;
        let bracket = if is_dense && !marker.is_point {
            // An end is where the next one may start.
            frame.glyphs.bar.to_string().repeat((to - from).max(1))
        } else {
            bracket(frame, piece, marker.is_point)
        };
        write(&mut cells, from, &bracket, paint);
        let Measure { time, number, .. } = piece.measure;
        if is_dense || time.is_empty() {
            continue;
        }
        let room = (to - from).saturating_sub(1);
        let fits = |text: &&String| text.chars().count() + 2 <= room;
        if let Some(text) = [time, number].into_iter().find(fits) {
            let at = from + 1 + (room - text.chars().count() - 2) / 2;
            write(&mut cells, at, &format!(" {text} "), paint);
        } else {
            outside.push((usize::midpoint(from, to), piece.measure));
        }
    }
    if pieces.is_empty() {
        elsewhere(frame, run, &mut cells);
    }
    let mut first = line(cells);
    first.tag = tag(run.tone);
    let mut lines = vec![first];
    lines.extend(times_below(frame, &outside, paint).into_iter().map(line));
    if with_name && marker.has_short_name() {
        lines[0].label.clone_from(&marker.label);
    } else if with_name {
        lines.extend(wrap(&marker.label, frame.cells.max(1)).iter().map(|part| {
            let mut cells = vec![BLANK; frame.cells];
            write(&mut cells, 0, part, own);
            line(cells)
        }));
    }
    let ends = pieces.iter().filter(|_| !is_dense).flat_map(|piece| {
        let stretch = &piece.measure.stretch;
        let is_end = [stretch.starts, stretch.ends && !marker.is_point];
        (0..2)
            .filter(move |&i| is_end[i] && piece.shown[i])
            .map(|index| End {
                cell: piece.cells[index],
                stretch: stretch.clone(),
                index,
                paint: paint(piece.measure),
            })
    });
    (lines, ends.collect())
}

fn line(cells: Vec<Cell>) -> Line {
    Line::new(String::new(), "", String::new(), cells)
}

/// Text has a space on each side, so that no line touches it.
fn write(cells: &mut [Cell], at: usize, text: &str, paint: Paint) {
    let at = at.min(cells.len());
    for (cell, ch) in cells[at..].iter_mut().zip(text.chars()) {
        *cell = Cell { ch, paint };
    }
    let after = at + text.chars().count();
    for i in at.checked_sub(1).into_iter().chain([after]) {
        if let Some(cell) = cells.get_mut(i).filter(|cell| cell.is_free()) {
            cell.paint = Paint::Text;
        }
    }
}

/// Instead of brackets: that there are none, or that they are before or after what is shown.
fn elsewhere(frame: &Frame, run: &Run, cells: &mut [Cell]) {
    let paint = paint(run.tone);
    let [before_it, after_it] = frame.glyphs.arrows;
    let shown_end = frame.columns.last().map(|column| ticks_of(column).end);
    let is_after = |m: &&Measure| shown_end.is_some_and(|end| m.stretch.ticks.start >= end);
    let next = run.measures.iter().find(is_after);
    match (next, run.measures.last()) {
        (Some(next), _) => {
            let text = format!("{} {after_it}", next.time);
            let text = text.trim_start();
            write(
                cells,
                cells.len().saturating_sub(text.chars().count()),
                text,
                paint,
            );
        }
        (None, Some(last)) => {
            write(
                cells,
                0,
                format!("{before_it} {}", last.time).trim_end(),
                paint,
            );
        }
        (None, None) => write(cells, 0, "never", paint),
    }
}

/// The rows of times that don't fit into their brackets, each at a line from the middle of its bracket.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a few hundred cells"
)]
fn times_below(
    frame: &Frame,
    times: &[(usize, &Measure)],
    paint: impl Fn(&Measure) -> Paint,
) -> Vec<Vec<Cell>> {
    let of = |text: fn(&Measure) -> &str| {
        // With the line, a space, and one after it.
        let texts: Vec<(f64, f64)> = (times.iter())
            .map(|(at, measure)| (*at as f64, (text(measure).chars().count() + 3) as f64))
            .collect();
        // On the left, the line is part of the text.
        let found = places(&texts, [-1.0, frame.cells as f64 + 1.0]);
        let times = times
            .iter()
            .zip(found)
            .filter_map(|(&(at, measure), place)| {
                let (row, is_left) = place?;
                Some((at, measure, text(measure), row, is_left))
            });
        times.collect::<Vec<_>>()
    };
    let (with_unit, without) = (of(|m| &m.time), of(|m| &m.number));
    let placed = if with_unit.len() < without.len() {
        without
    } else {
        with_unit
    };
    let count = placed.iter().map(|(.., row, _)| row + 1).max().unwrap_or(0);
    let mut rows = vec![vec![BLANK; frame.cells]; count];
    for (at, measure, text, row, is_left) in placed {
        let paint = paint(measure);
        for cells in &mut rows[..=row] {
            cells[at] = Cell {
                ch: frame.glyphs.state[0],
                paint,
            };
        }
        let len = text.chars().count();
        let start = if is_left {
            at.saturating_sub(len + 1)
        } else {
            at + 2
        };
        write(&mut rows[row], start, text, paint);
    }
    rows
}

fn pieces<'a>(frame: &Frame, measures: &'a [Measure]) -> Vec<Piece<'a>> {
    let (Some(first), Some(last)) = (frame.columns.first(), frame.columns.last()) else {
        return Vec::new();
    };
    let shown = start_of(first)..ticks_of(last).end;
    (measures.iter())
        .filter(|m| m.stretch.ticks.start < shown.end && m.stretch.ticks.end >= shown.start)
        .map(|measure| {
            let stretch = &measure.stretch;
            let [start, end] = [stretch.ticks.start, stretch.ticks.end];
            Piece {
                measure,
                cells: [
                    frame.cell_at(start).unwrap_or(0),
                    frame.cell_at(end).unwrap_or(frame.cells - 1),
                ],
                shown: [
                    start >= shown.start,
                    // What ends with the recording has no cell of its own.
                    end < shown.end || (end == shown.end && !stretch.ends),
                ],
            }
        })
        .collect()
}

/// `├───┤`, with an arrow where the recording is too short, and without an end where that isn't shown.
fn bracket(frame: &Frame, piece: &Piece, is_point: bool) -> String {
    let [open, fill, close, single] = frame.glyphs.ruler;
    let [before_it, after_it] = frame.glyphs.arrows;
    let len = piece.cells[1] - piece.cells[0] + 1;
    let stretch = &piece.measure.stretch;
    if is_point || (len == 1 && stretch.is_whole()) {
        return single.to_string();
    }
    let mut chars = vec![fill; len];
    if piece.shown[1] {
        chars[len - 1] = if stretch.ends { close } else { after_it };
    }
    if piece.shown[0] {
        chars[0] = if stretch.starts { open } else { before_it };
    }
    chars.into_iter().collect()
}

/// Whether brackets would be hard to tell apart: they cover each other, or many are next to each other. One may
/// start where another ends.
fn is_dense(pieces: &[Piece]) -> bool {
    let ends = |pair: &[Piece]| {
        let [a, b] = [&pair[0], &pair[1]];
        let is_same = a.measure.stretch.ticks.end == b.measure.stretch.ticks.start;
        (!is_same).then_some((a.cells[1], b.cells[0]))
    };
    let pairs = pieces.windows(2).filter_map(ends);
    let near = pairs
        .clone()
        .filter(|(end, start)| *start < end + DENSE)
        .count();
    near * 4 > pieces.len() || pairs.clone().any(|(end, start)| start <= end)
}

#[cfg(test)]
mod tests {
    use crate::render::{TermOptions, terminal, terminal_diff};
    use crate::{Edge, Plot, Recorder, Recording, Tick, Timebase, View};

    /// `level` goes up by 1 per tick from tick 10 until it is `top`, and down again.
    fn ramp(top: u32) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let level = rec.int::<u32>("level");
        for t in 0..100_u32 {
            rec.tick(t.into());
            let up = t.saturating_sub(10);
            rec.set(level, up.min((2 * top).saturating_sub(up)));
        }
        rec.finish()
    }

    fn high(label: &str, limit: u32) -> (String, Edge, Edge) {
        (
            label.to_owned(),
            Edge::above("level", limit),
            Edge::below("level", limit),
        )
    }

    fn view(rulers: impl IntoIterator<Item = (String, Edge, Edge)>) -> View {
        let rulers = rulers.into_iter();
        View::of(rulers.fold(Plot::all(), |plot, (label, from, to)| {
            plot.ruler(&label, from, to)
        }))
    }

    fn opts() -> TermOptions {
        TermOptions::default().width(60)
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().collect()
    }

    #[test]
    fn times_go_where_there_is_room() {
        let view = view([
            high("inside", 10),
            high("on the right", 28),
            high("this text has to go below", 5),
            high("too high", 90),
        ]);
        let text = terminal(&ramp(30), &view, &opts());
        assert_eq!(
            lines(&text),
            [
                "level        30 ┤              ⣀⡴●⠉●⢤⣀",
                "             20 ┤          ⢀⣠⠖⠋⠁ ┊ ┊ ⠈⠙⠦⣄⡀",
                "             10 ┤       ⣀⡤●⠉     ┊ ┊     ⠙⠲●⣀",
                "              0 ┤⣀⣀⣀⣀⣠⠴●⠁ ┊      ┊ ┊       ┊⠈●⠦⣄⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "inside                 ┊  ├─── 40 ticks ───┤ ┊",
                "on the right           ┊         ├─┤         ┊",
                "                       ┊          │ 4 ticks  ┊",
                "                       ├───── 50 ticks ──────┤",
                "                 this text has to go below",
                "too high         never",
                "                └┬───────┬────────┬───────┬────────┬────────",
                "tick             0       20       40      60       80",
            ]
        );
        let ascii = terminal(&ramp(30), &view, &opts().ascii(true));
        assert!(ascii.contains("|--- 40 ticks ---|"), "{ascii}");
        assert!(
            ascii.contains('o') && ascii.contains(':') && ascii.is_ascii(),
            "{ascii}"
        );
    }

    #[test]
    fn names_are_on_the_left() {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        for t in 0..50 {
            rec.tick(t);
            rec.set(on, (40..46).contains(&t));
        }
        let plot = Plot::all()
            .ruler("on", Edge::rise("on"), Edge::fall("on"))
            .marker("start", Edge::rise("on"));
        let text = terminal(&rec.finish(), &View::of(plot), &opts());
        assert_eq!(
            lines(&text),
            [
                "on    1 ┤                                        ●⠒⠒⠒⠒⠒●",
                "      0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃     ⠓⠒⠒⠒",
                "on                                               ├─ 6 ─┤",
                "start                                            │",
                "        └┬────┬────┬────┬────┬────┬────┬────┬────┬────┬────",
                "tick     0    5    10   15   20   25   30   35   40   45",
            ]
        );
    }

    /// Of what isn't shown, an arrow says where it is.
    #[test]
    fn a_part_of_the_recording() {
        let view = view([high("high", 10), high("at the top", 28)]);
        let part = |from, to| {
            let opts = opts().range(Tick(from)..Tick(to)).plot_rows(2);
            terminal(&ramp(30), &view, &opts)
        };
        assert_eq!(
            lines(&part(10, 25)),
            [
                "level      30 ┤",
                "            0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⡤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒●⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉",
                "high                                            ├ 40 ticks ─",
                "at the top                                         4 ticks →",
                "              └┬─────┬─────┬─────┬─────┬─────┬─────┬─────┬──",
                "tick           10    12    14    16    18    20    22    24",
                "showing ticks 10–24 of ticks 0–99",
            ]
        );
        assert_eq!(
            lines(&part(45, 95)),
            [
                "level      30 ┤⠒⠲⠤⠤⠤⣄⣀⣀⣀⣀",
                "            0 ┤         ⠈⠉⠉⠉⠙●⠒⠒⠦⠤⠤⢤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "high           ── 40 ticks ──┤",
                "at the top     ← 4 ticks",
                "              └┬───┬────────┬────────┬────────┬────────┬────",
                "tick           45  50       60       70       80       90",
                "showing ticks 45–94 of ticks 0–99",
            ]
        );
    }

    #[test]
    fn open_and_dense() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (on, slow) = (rec.bool("on"), rec.bool("slow"));
        for t in 0..200 {
            rec.tick(t);
            rec.set(on, t % 5 == 0);
            rec.set(slow, t % 80 > 40);
        }
        let plot = Plot::all()
            .ruler("on", Edge::rise("on"), Edge::fall("on"))
            .marker("start", Edge::rise("on"))
            .ruler("off", Edge::fall("slow"), Edge::rise("slow"));
        let text = terminal(&rec.finish(), &View::of(plot), &opts());
        assert_eq!(
            lines(&text),
            [
                "on    1 ┤⡆⣶⢰⢰⡆⡆⣶⢰⢰⡆⡆⣶⢰⡆⡆⣶⢰⢰⡆⡆⣶⢰⢰⡆⡆⢰⢰⡆⡆⣶⢰⢰⡆⡆⣶⢰⢰⡆⣶⢰⢰⡆⡆⣶⢰⢰⡆⡆⣶⢰",
                "      0 ┤⠓⠛⠚⠚⠓⠓⠛⠚⠚⠓⠓⠛⠚⠓⠓⠛⠚⠚⠓⠓⠛⠚⠚⠓⠓⠚⠚⠓⠓⠛⠚⠚⠓⠓⠛⠚⠚⠓⠛⠚⠚⠓⠓⠛⠚⠚⠓⠓⠛⠚⠒",
                "on       ▄▄▄▄ ▄▄▄▄ ▄▄▄ ▄▄▄▄ ▄▄▄▄ ▄▄▄ ▄▄▄▄ ▄▄▄▄ ▄▄▄ ▄▄▄▄ ▄▄▄",
                "start     │││ ││││ │││ ││││ ││││ │││ ││││ ││││ │││ ││││ │││",
                "",
                "slow  1 ┤          ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⡆         ⢰⠒⠒⠒⠒⠒⠒⠒⠒⠒⢲",
                "      0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒●         ●⠒⠒⠒⠒⠒⠒⠒⠒⠒●         ●⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "off      ←─────────┤         ├── 41 ───┤         ├─────────→",
                "              │ at least 41 ticks   at least 40 ticks │",
                "        └┬────┬────┬────┬────┬────┬────┬────┬────┬────┬─────",
                "tick     0    20   40   60   80   100  120  140  160  180",
            ]
        );
    }

    #[test]
    fn a_diff_with_and_without_colors() {
        let (old, new) = (ramp(30), ramp(20));
        let view = view([high("high", 10)]);
        let d = crate::diff(&old, &new);
        let draw = |opts: TermOptions| terminal_diff(&old, &new, &d, &view, &opts.plot_rows(2));
        assert_eq!(
            lines(&draw(opts())),
            [
                "level accepted 30 ┤          ⣀⣀⡤⠴⠒⠚⠉⠙⠒⠦⢤⣀⣀",
                "                0 ┤⣀⣀⣀⣀⣀⡤⠴⠒●⠉⠁           ⠈⠉⠙●⠦⢤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "high                       ├─── 40 ticks ───┤",
                "      new      30 ┤          ⣀⣀⣤⣀⣀",
                "                0 ┤⣀⣀⣀⣀⣀⡤⠴⠒●⠉⠁   ⠈⠉●⠒⠦⢤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "                           ┊   ━━━━━━━━━━━━━━━━━",
                "high                       ├─ 20 ──┤",
                "                  └┬───────┬───────┬───────┬───────┬────────",
                "tick               0       20      40      60      80",
                "level: differs ticks 31–69",
            ]
        );
        // In one plot, a tag says which is which, for those who can't tell the colors apart.
        let colored = draw(opts().color(true));
        let row = |tag: &str| {
            colored
                .lines()
                .find(|l| l.contains(tag) && l.contains('├'))
                .unwrap()
        };
        assert!(row("accepted").contains("\x1b[31m├"), "{colored}");
        assert!(row("new").contains("\x1b[32m├"), "{colored}");
    }

    /// The lines of a ruler between two signals go through free cells down to the curves.
    #[test]
    fn between_signals() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (start, valve, motor) = (rec.bool("start"), rec.bool("valve"), rec.bool("motor"));
        for t in 0..40 {
            rec.tick(t);
            rec.set(start, t >= 5);
            rec.set(valve, (10..15).contains(&t));
            rec.set(motor, t >= 30);
        }
        let plot = Plot::all()
            .ruler("delay", Edge::rise("start"), Edge::rise("motor"))
            .ruler("open", Edge::rise("valve"), Edge::fall("valve"));
        let text = terminal(&rec.finish(), &View::of(plot), &opts());
        assert_eq!(
            lines(&text),
            [
                "delay         ├─────── 25 ticks ───────┤",
                "start 1 ┤     ●⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "      0 ┤⠒⠒⠒⠒⠒⠃                        ┊",
                "                                       ┊",
                "valve 1 ┤          ●⠒⠒⠒⠒●              ┊",
                "      0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃    ⠓⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "open               ├ 5 ─┤              ┊",
                "                                       ┊",
                "motor 1 ┤                              ●⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "      0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃",
                "        └┬────┬────┬────┬────┬────┬────┬────┬────",
                "tick     0    5    10   15   20   25   30   35",
            ]
        );
    }

    /// A pulse of 3 of 3000 ticks is a line in the overview, and has a close-up.
    #[test]
    fn close_ups() {
        let record = |pulse: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let level = rec.int::<u16>("level");
            for t in 0..3000_u16 {
                rec.tick(t.into());
                let is_pulse = pulse && (1200..1203).contains(&t);
                rec.set(level, if is_pulse { 900 } else { (t % 1000).min(500) });
            }
            rec.finish()
        };
        let (old, new) = (record(false), record(true));
        let plot = Plot::all()
            .ruler(
                "too high",
                Edge::above("level", 800),
                Edge::below("level", 800),
            )
            .ruler("full", Edge::becomes("level", 500), Edge::change("level"));
        let (d, view) = (crate::diff(&old, &new), View::of(plot));
        let draw = |opts: &TermOptions| terminal_diff(&old, &new, &d, &view, opts);
        let opts = opts().plot_rows(2);
        assert_eq!(
            lines(&draw(&opts)),
            [
                "                                     A",
                "level    accepted 900 ┤     ⢀⣀⣀⣀⣀⣀⣀⡀    ⢀⣀⣀⣀⣀⣀⣀⣀     ⣀⣀⣀⣀⣀⣀⣀",
                "                    0 ┤⣠⠤⠖⠚⠉⠉      ⣇⡤⠴⠒⠋⠉      ⢸⡤⠤⠖⠚⠉⠁",
                "too high               never",
                "         new      900 ┤     ⢀●⣀⣀⣀⣀⣀● ●  ⢀●⣀⣀⣀⣀⣀●     ●⣀⣀⣀⣀⣀⣀",
                "                    0 ┤⣠⠤⠖⠚⠉⠉┊     ⣇⡤⠼⠒⠋⠉┊     ⢸⡤⠤⠖⠚⠉⠁",
                "                             ┊     ┊ ━   ┊     ┊     ┊",
                "too high                     ┊     ┊ │   ┊     ┊     ┊",
                "                             ┊     ┊ │ 3 ticks ┊     ┊",
                "full                         ├ 500 ┤     ├ 500 ┤     ├─────→",
                "                                     at least 500 ticks │",
                "                      └┬─────┬─────┬─────┬─────┬─────┬──────",
                "tick                   0     500   1000  1500  2000  2500",
                "level: differs ticks 1200–1202",
                "",
                "A",
                "level    accepted 900 ┤",
                "                    0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "too high               never",
                "         new      900 ┤            ●⠉⠉⠉⠉⠉⠉⠉⠉●",
                "                    0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃        ⠓⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                                   ━━━━━━━━━┊",
                "too high                           ├── 3 ───┤",
                "                      └┬─────┬─────┬─────┬─────┬────────",
                "tick                   1196  1198  1200  1202  1204",
            ]
        );
        let count = |opts: &TermOptions| draw(opts).matches("too high").count();
        assert_eq!(count(&opts), 4);
        assert_eq!(count(&opts.clone().close_ups(false)), 2);
        assert_eq!(count(&opts.range(Tick(0)..Tick(3000))), 2);
    }
}
