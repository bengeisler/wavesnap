//! Markers and rulers in the terminal: a row each, with the text next to or in the bracket, and lines to the
//! curve through cells that are free.

use super::{BLANK, Cell, Frame, Line, Paint, TermAxis};
use crate::annotation::Stretch;
use crate::render::log::Entry;
use crate::render::markers::{Marker, Run, Tone};
use crate::render::plot::{Side, Track, start_of, ticks_of};
use crate::render::svg::wrap;
use crate::view::Interpolation;

/// If ends are closer than this many cells, there are bars instead of brackets, and no lines.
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
        for side in [side].into_iter().chain(track.guides.iter().copied()) {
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
            for run in marker.runs.iter().filter(|run| tones.contains(&run.tone)) {
                let row = self.lines.len();
                let (mut lines, ends) = rows(frame, marker, run);
                if !tagged {
                    lines[0].tag = "";
                }
                self.lines.extend(lines);
                for end in ends {
                    let curve = self.curve(marker, run.tone, &end);
                    // Nothing to point at.
                    let Some(from) = curve else { continue };
                    self.connect(end.cell, Some(from), from + 1..row, frame, paint(run.tone));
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
            self.connect(end.cell, curve, 0..to, frame, paint(run.tone));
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
    stretch: &'a Stretch,
    cells: [usize; 2],
    /// Whether an end is shown. Otherwise it goes on outside.
    shown: [bool; 2],
}

/// The rows of a run, and the ends to draw lines to.
pub(super) fn rows(frame: &Frame, marker: &Marker, run: &Run) -> (Vec<Line>, Vec<End>) {
    let paint = paint(run.tone);
    let text = format!("{} {}", marker.label, run.length);
    let text = text.trim_end();
    let mut cells = vec![BLANK; frame.cells];
    // Text has a space on each side, so that no line touches it.
    let mut write = |cells: &mut Vec<Cell>, at: usize, text: &str| {
        for (cell, ch) in cells[at.min(frame.cells)..].iter_mut().zip(text.chars()) {
            *cell = Cell { ch, paint };
        }
        let after = at + text.chars().count();
        for i in at.checked_sub(1).into_iter().chain([after]) {
            if let Some(cell) = cells.get_mut(i).filter(|cell| cell.is_free()) {
                cell.paint = Paint::Text;
            }
        }
    };
    let line = |cells: Vec<Cell>| Line::new(String::new(), "", String::new(), cells);
    let pieces = pieces(frame, &run.stretches);
    let len = text.chars().count();
    let mut below = Vec::new();
    let mut wrapped = |write: &mut dyn FnMut(&mut Vec<Cell>, usize, &str), at: usize| {
        let parts = wrap(text, frame.cells.max(1));
        let longest = parts.iter().map(|part| part.chars().count()).max();
        let at = at.min(frame.cells.saturating_sub(longest.unwrap_or(0)));
        for part in parts {
            let mut cells = vec![BLANK; frame.cells];
            write(&mut cells, at, &part);
            below.push(line(cells));
        }
    };
    let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else {
        // Before or after what is shown, or nowhere.
        let after = (frame.columns.last()).is_some_and(|c| {
            run.stretches
                .iter()
                .any(|s| s.ticks.start >= ticks_of(c).end)
        });
        let [before_it, after_it] = frame.glyphs.arrows;
        if len + 2 > frame.cells {
            wrapped(&mut write, 0);
            return (below, Vec::new());
        }
        match (run.stretches.is_empty(), after) {
            (true, _) => write(&mut cells, 0, text),
            (_, true) => write(
                &mut cells,
                frame.cells - len - 2,
                &format!("{text} {after_it}"),
            ),
            (_, false) => write(&mut cells, 0, &format!("{before_it} {text}")),
        }
        let mut only = line(cells);
        only.tag = tag(run.tone);
        return (vec![only], Vec::new());
    };
    let is_dense = is_dense(&pieces);
    for piece in &pieces {
        let bracket = if is_dense && !marker.is_point {
            let [from, to] = piece.cells;
            // An end is where the next one may start.
            let len = (to - from).max(1);
            frame.glyphs.bar.to_string().repeat(len)
        } else {
            bracket(frame, piece, marker.is_point)
        };
        write(&mut cells, piece.cells[0], &bracket);
    }
    let [from, to] = [first.cells[0], last.cells[1]];
    if pieces.len() == 1 && to - from >= len + 4 {
        let at = from + 1 + (to - from - 1 - (len + 2)) / 2;
        write(&mut cells, at, &format!(" {text} "));
    } else if to + 2 + len <= frame.cells {
        write(&mut cells, to + 2, text);
    } else if from > len {
        write(&mut cells, from - 1 - len, text);
    } else {
        wrapped(&mut write, from);
    }
    let mut lines = vec![line(cells)];
    lines.append(&mut below);
    lines[0].tag = tag(run.tone);
    let ends = pieces.iter().filter(|_| !is_dense).flat_map(|piece| {
        let is_end = [piece.stretch.starts, piece.stretch.ends && !marker.is_point];
        (0..2)
            .filter(move |&i| is_end[i] && piece.shown[i])
            .map(|index| End {
                cell: piece.cells[index],
                stretch: piece.stretch.clone(),
                index,
            })
    });
    (lines, ends.collect())
}

fn pieces<'a>(frame: &Frame, stretches: &'a [Stretch]) -> Vec<Piece<'a>> {
    let (Some(first), Some(last)) = (frame.columns.first(), frame.columns.last()) else {
        return Vec::new();
    };
    let shown = start_of(first)..ticks_of(last).end;
    (stretches.iter())
        .filter(|s| s.ticks.start < shown.end && s.ticks.end >= shown.start)
        .map(|stretch| {
            let [start, end] = [stretch.ticks.start, stretch.ticks.end];
            Piece {
                stretch,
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
    if is_point || (len == 1 && piece.stretch.is_whole()) {
        return single.to_string();
    }
    let mut chars = vec![fill; len];
    if piece.shown[1] {
        chars[len - 1] = if piece.stretch.ends { close } else { after_it };
    }
    if piece.shown[0] {
        chars[0] = if piece.stretch.starts {
            open
        } else {
            before_it
        };
    }
    chars.into_iter().collect()
}

/// Whether brackets would be hard to tell apart.
fn is_dense(pieces: &[Piece]) -> bool {
    let mut ends: Vec<_> = (pieces.iter())
        .flat_map(|p| {
            [
                (p.stretch.ticks.start, p.cells[0]),
                (p.stretch.ticks.end, p.cells[1]),
            ]
        })
        .collect();
    ends.dedup_by_key(|(tick, _)| *tick);
    pieces.len() > 1 && ends.windows(2).any(|pair| pair[1].1 < pair[0].1 + DENSE)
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
    fn text_goes_where_there_is_room() {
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
                "level 30 ┤                ⢀⣠⠴●⠉●⠦⣄⡀",
                "      20 ┤            ⢀⣠⠴⠚⠉  ┊ ┊  ⠉⠓⠦⣄⡀",
                "      10 ┤        ⢀⣠●⠚⠉      ┊ ┊      ⠉⠓●⣄⡀",
                "       0 ┤⣀⣀⣀⣀⣀⣠⠴⠚● ┊        ┊ ┊        ┊ ⠉●⠦⣄⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "                  ┊ ├─ inside 40 ticks ─┤  ┊",
                "                  ┊          ├─┤ on the right 4 ticks",
                "                  ├────────────────────────┤",
                "                  this text has to go below 50 ticks",
                "          too high never",
                "         └┬────┬────┬────┬────┬────┬────┬────┬────┬────┬────",
                "tick      0    10   20   30   40   50   60   70   80   90",
            ]
        );
        let ascii = terminal(&ramp(30), &view, &opts().ascii(true));
        assert!(ascii.contains("|- inside 40 ticks -|"), "{ascii}");
        assert!(
            ascii.contains('o') && ascii.contains(':') && ascii.is_ascii(),
            "{ascii}"
        );
    }

    #[test]
    fn text_can_go_to_the_left() {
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
                "on   1 ┤                                        ●⠒⠒⠒⠒⠒●",
                "     0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃     ⠓⠒⠒⠒",
                "                                     on 6 ticks ├─────┤",
                "                                                │ start",
                "       └┬────┬────┬────┬────┬────┬────┬────┬────┬────┬────",
                "tick    0    5    10   15   20   25   30   35   40   45",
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
                "level 30 ┤",
                "       0 ┤⣀⣀⣀⣀⣀⣀⣀⣀⣀⡤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠤⠖⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒●⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉⠉",
                "                             high 40 ticks ├───────────",
                "                                   at the top 4 ticks →",
                "         └┬─────┬─────┬─────┬─────┬─────┬─────┬─────┬──",
                "tick      10    12    14    16    18    20    22    24",
                "showing ticks 10–24 of ticks 0–99",
            ]
        );
        assert_eq!(
            lines(&part(45, 95)),
            [
                "level 30 ┤⠒⠒⠦⠤⠤⠤⣄⣀⣀⣀⣀⡀",
                "       0 ┤           ⠉⠉⠉⠉⠓●⠒⠒⠦⠤⠤⠤⣄⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "          ────────────────┤ high 40 ticks",
                "          ← at the top 4 ticks",
                "         └┬────┬────┬────┬────┬────┬────┬────┬────┬────┬────",
                "tick      45   50   55   60   65   70   75   80   85   90",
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
                "on   1 ┤⡆⣶⢰⢰⡆⡆⢰⢰⡆⡆⣶⢰ ⡆⣶⢰⢰⡆⡆⢰⢰⡆⡆⣶⢰ ⡆⣶⢰⢰⡆⡆⢰⢰⡆⡆⣶⢰ ⡆⣶⢰⢰⡆⡆⢰⢰⡆⡆⣶⢰",
                "     0 ┤⠓⠛⠚⠚⠓⠓⠚⠚⠓⠓⠛⠚⠒⠓⠛⠚⠚⠓⠓⠚⠚⠓⠓⠛⠚⠒⠓⠛⠚⠚⠓⠓⠚⠚⠓⠓⠛⠚⠒⠓⠛⠚⠚⠓⠓⠚⠚⠓⠓⠛⠚⠒",
                "        ▄▄▄▄ ▄▄▄ ▄▄▄ ▄▄▄▄ ▄▄▄ ▄▄▄ ▄▄▄▄ ▄▄▄ ▄▄▄ ▄▄▄▄ ▄▄▄ ▄▄▄",
                "        on 39× 1 tick, 1 open",
                "         │││ │││ │││ ││││ │││ │││ ││││ │││ │││ ││││ │││ │││",
                "         start 39×",
                "",
                "slow 1 ┤          ⢰⠒⠒⠒⠒⠒⠒⠒⠒⠒⢲          ⡖⠒⠒⠒⠒⠒⠒⠒⠒⠒⢲",
                "     0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒●         ●⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒●         ●⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "        ←─────────┤         ├──────────┤         ├─────────→",
                "        off 41 ticks, 2 open",
                "       └┬────┬────┬────┬────┬─────┬────┬────┬────┬────┬─────",
                "tick    0    20   40   60   80    100  120  140  160  180",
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
                "                           ├ high 40 ticks ─┤",
                "      new      30 ┤          ⣀⣀⣤⣀⣀",
                "                0 ┤⣀⣀⣀⣀⣀⡤⠴⠒●⠉⠁   ⠈⠉●⠒⠦⢤⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀",
                "                           ┊   ━━━━━━━━━━━━━━━━━",
                "                           ├───────┤ high 20 ticks",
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
                .find(|l| l.contains(tag) && l.contains("high"))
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
                "              ├──── delay 25 ticks ────┤",
                "start 1 ┤     ●⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "      0 ┤⠒⠒⠒⠒⠒⠃                        ┊",
                "                                       ┊",
                "valve 1 ┤          ●⠒⠒⠒⠒●              ┊",
                "      0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃    ⠓⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                   ├────┤ open 5 ticks ┊",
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
                "                                    A",
                "level accepted 900 ┤      ⣀⣀⣀⣀⣀⣀⣀⡀     ⣀⣀⣀⣀⣀⣀⣀⣀     ⢀⣀⣀⣀⣀⣀⣀⣀",
                "                 0 ┤⣠⠤⠴⠒⠋⠉⠁      ⣇⡤⠴⠒⠚⠉⠁      ⢸⣠⠤⠖⠚⠉⠉",
                "                    too high never",
                "      new      900 ┤      ●⣀⣀⣀⣀⣀⣀●  ●  ⣀●⣀⣀⣀⣀⣀●     ⢀●⣀⣀⣀⣀⣀⣀",
                "                 0 ┤⣠⠤⠴⠒⠋⠉⠁      ⣇⡤⠴⠓⠚⠉⠁┊     ⢸⣠⠤⠖⠚⠉⠉┊",
                "                          ┊      ┊  ━   ┊     ┊      ┊",
                "                          ┊      ┊  │ too high 3 ticks",
                "                          ├──────┤      ├─────┤      ├─────→",
                "                          full 2× 500 ticks, 1 open",
                "                   └┬─────┬──────┬──────┬─────┬──────┬──────",
                "tick                0     500    1000   1500  2000   2500",
                "level: differs ticks 1200–1202",
                "",
                "A",
                "level accepted 900 ┤",
                "                 0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                    too high never",
                "      new      900 ┤            ●⠉⠉⠉⠉⠉⠉⠉⠉●",
                "                 0 ┤⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠃        ⠓⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒⠒",
                "                                ━━━━━━━━━┊",
                "                                ├────────┤",
                "                                too high 3 ticks",
                "                   └┬─────┬─────┬─────┬─────┬────────",
                "tick                1196  1198  1200  1202  1204",
            ]
        );
        let count = |opts: &TermOptions| draw(opts).matches("too high").count();
        assert_eq!(count(&opts), 4);
        assert_eq!(count(&opts.clone().close_ups(false)), 2);
        assert_eq!(count(&opts.range(Tick(0)..Tick(3000))), 2);
    }
}
