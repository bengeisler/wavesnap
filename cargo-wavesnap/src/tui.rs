//! `cargo wavesnap review` on a terminal: a list of pending snapshots and the selected one's
//! diff, with a time cursor, zoom, pan and signal focus.
//!
//! The app is a state machine ([`App::handle`] takes a [`Key`]) plus a view ([`render`]), so
//! both are tested without a terminal. [`run`] connects them to the real one.
//!
//! | Key | |
//! |---|---|
//! | `a` `r` `s` | accept, reject, skip the selected snapshot (then go to the next pending one) |
//! | `A` `R` | accept, reject the selected and all following pending snapshots |
//! | `j` `k`, Tab | next, previous snapshot |
//! | `↑` `↓` | focus the previous, next signal (the readout shows its values at the cursor) |
//! | `←` `→` | move the time cursor by one tick |
//! | `H` `L`, Shift+`←` `→` | pan by half the view |
//! | `+` `-` `0` | zoom in (around the cursor), out, fit everything |
//! | `n` `N` | cursor to the next, previous difference |
//! | `o` | accepted and new: one plot (overlay) or one above the other |
//! | `c` | show the signals that don't differ too (context) |
//! | `?` | help; `q`, Esc: quit |

use std::io;
use std::ops::Range;

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use wavesnap::render::{Drawing, TermOptions, draw, draw_diff};
use wavesnap::{Diff, Tick, Waveform};

use crate::pending::{Pending, load};
use crate::review::Summary;

/// A key, independent of the terminal library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    ShiftLeft,
    ShiftRight,
    Tab,
    BackTab,
    Esc,
}

/// What became of a pending snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Pending,
    Accepted,
    Rejected,
}

/// A loaded snapshot: the new waveform, and the accepted one with the diff if it exists.
struct Loaded {
    new: Waveform,
    old: Option<(Waveform, Diff)>,
    source: Option<String>,
}

struct Entry {
    pending: Pending,
    state: State,
    loaded: Result<Loaded, String>,
}

impl Entry {
    fn new(pending: Pending) -> Self {
        let loaded = load(&pending.new, &format!("{}.new", pending.shown)).and_then(|new| {
            let old = if pending.is_new() {
                None
            } else {
                let old = load(&pending.accepted, &pending.shown)?.waveform;
                let diff = wavesnap::diff(&old, &new.waveform);
                Some((old, diff))
            };
            Ok(Loaded {
                source: new.header.source.clone(),
                new: new.waveform,
                old,
            })
        });
        Self {
            pending,
            state: State::Pending,
            loaded,
        }
    }
}

/// The review session.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent view toggles and flags"
)]
pub(crate) struct App {
    entries: Vec<Entry>,
    selected: usize,
    /// Zoomed-in ticks; `None` shows everything (folded, windowed if needed).
    range: Option<Range<Tick>>,
    cursor: Tick,
    /// Focused signal: index into the drawing's signals.
    signal: usize,
    /// First visible plot line.
    scroll: usize,
    overlay: bool,
    context: bool,
    help: bool,
    quit: bool,
    message: Option<String>,
    /// Updated by every [`render`]; key handling needs them before the first one too.
    shown: Range<Tick>,
    signals: Vec<String>,
}

impl App {
    pub(crate) fn new(pending: Vec<Pending>) -> Self {
        let mut app = Self {
            entries: pending.into_iter().map(Entry::new).collect(),
            selected: 0,
            range: None,
            cursor: Tick(0),
            signal: 0,
            scroll: 0,
            overlay: true,
            context: false,
            help: false,
            quit: false,
            message: None,
            shown: Tick(0)..Tick(0),
            signals: Vec::new(),
        };
        app.select(0);
        app
    }

    pub(crate) fn should_quit(&self) -> bool {
        self.quit
    }

    pub(crate) fn summary(&self) -> Summary {
        let count = |s: State| self.entries.iter().filter(|e| e.state == s).count();
        Summary {
            accepted: count(State::Accepted),
            rejected: count(State::Rejected),
            skipped: count(State::Pending),
        }
    }

    /// Selects entry `i` and resets the view: whole range, cursor at the first difference.
    fn select(&mut self, i: usize) {
        self.selected = i;
        self.range = None;
        self.signal = 0;
        self.scroll = 0;
        self.shown = self.full();
        self.signals.clear();
        self.cursor = self.spans().first().map_or(self.full().start, |s| s.start);
    }

    fn entry(&self) -> Option<&Entry> {
        self.entries.get(self.selected)
    }

    fn loaded(&self) -> Option<&Loaded> {
        self.entry().and_then(|e| e.loaded.as_ref().ok())
    }

    /// All ticks of the selected snapshot (both waveforms).
    fn full(&self) -> Range<Tick> {
        self.loaded().map_or(Tick(0)..Tick(0), |l| {
            let end = l
                .old
                .as_ref()
                .map_or(l.new.end(), |(old, _)| old.end().max(l.new.end()));
            Tick(0)..end
        })
    }

    /// The differing spans of all signals, sorted by start.
    fn spans(&self) -> Vec<Range<Tick>> {
        let Some((_, diff)) = self.loaded().and_then(|l| l.old.as_ref()) else {
            return Vec::new();
        };
        let mut spans: Vec<Range<Tick>> = diff
            .signals
            .iter()
            .filter_map(|s| match &s.change {
                wavesnap::Change::Changed { spans, .. } => Some(spans.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        spans.sort_by_key(|s| s.start);
        spans
    }

    /// The terminal options for a drawing `width` columns wide.
    fn options(&self, width: usize) -> TermOptions {
        TermOptions {
            width,
            color: true,
            range: self.range.clone(),
            context: self.context,
            overlay: self.overlay,
            ..TermOptions::default()
        }
    }

    pub(crate) fn handle(&mut self, key: Key) {
        self.message = None;
        if self.help {
            self.help = false;
            return;
        }
        match key {
            Key::Char('q') | Key::Esc => self.quit = true,
            Key::Char('?') => self.help = true,
            Key::Char('j') | Key::Tab => {
                if self.selected + 1 < self.entries.len() {
                    self.select(self.selected + 1);
                }
            }
            Key::Char('k') | Key::BackTab => {
                if self.selected > 0 {
                    self.select(self.selected - 1);
                }
            }
            Key::Char(c @ ('a' | 'r' | 's' | 'A' | 'R')) => self.decide(c),
            Key::Up => self.signal = self.signal.saturating_sub(1),
            Key::Down => {
                if self.signal + 1 < self.signals.len() {
                    self.signal += 1;
                }
            }
            Key::Left => self.move_cursor(-1),
            Key::Right => self.move_cursor(1),
            Key::Char('H') | Key::ShiftLeft => self.pan(-1),
            Key::Char('L') | Key::ShiftRight => self.pan(1),
            Key::Char('+' | '=') => self.zoom(true),
            Key::Char('-') => self.zoom(false),
            Key::Char('0') => self.range = None,
            Key::Char('n') => self.jump(true),
            Key::Char('N') => self.jump(false),
            Key::Char('o') => self.overlay = !self.overlay,
            Key::Char('c') => self.context = !self.context,
            Key::Char(_) => {}
        }
    }

    /// Accept, reject or skip the selected snapshot; uppercase: and all following pending
    /// ones. Then select the next pending snapshot.
    fn decide(&mut self, key: char) {
        let all = key.is_ascii_uppercase();
        let last = if all {
            self.entries.len()
        } else {
            self.selected + 1
        };
        for i in self.selected..last {
            let entry = &mut self.entries[i];
            if entry.state != State::Pending {
                continue;
            }
            let (result, state, done) = match key.to_ascii_lowercase() {
                'a' => (entry.pending.accept(), State::Accepted, "accepted"),
                'r' => (entry.pending.reject(), State::Rejected, "rejected"),
                _ => break,
            };
            match result {
                Ok(()) => {
                    entry.state = state;
                    self.message = Some(format!("{done} {}", entry.pending.shown));
                }
                Err(e) => {
                    self.message = Some(format!("{}: {e}", entry.pending.shown));
                    return;
                }
            }
        }
        let next = (self.selected + 1..self.entries.len())
            .chain(0..self.selected)
            .find(|&i| self.entries[i].state == State::Pending);
        match next {
            Some(i) => self.select(i),
            None if self.entries.iter().all(|e| e.state != State::Pending) => self.quit = true,
            None => {}
        }
    }

    fn move_cursor(&mut self, by: i64) {
        let full = self.full();
        if full.is_empty() {
            return;
        }
        let t = self
            .cursor
            .0
            .saturating_add_signed(by)
            .clamp(full.start.0, full.end.0 - 1);
        self.cursor = Tick(t);
        self.keep_cursor_visible();
    }

    /// Shifts a zoomed view so the cursor is in it; zooms in from "everything" if the cursor
    /// left a windowed view.
    fn keep_cursor_visible(&mut self) {
        if self.shown.contains(&self.cursor) {
            return;
        }
        let len = (self.shown.end.0 - self.shown.start.0).max(1);
        let start = if self.cursor < self.shown.start {
            self.cursor.0
        } else {
            self.cursor.0 + 1 - len
        };
        self.set_range(start, len);
    }

    /// Zoomed view of `len` ticks from `start`, clamped to the waveform.
    fn set_range(&mut self, start: u64, len: u64) {
        let full = self.full();
        let len = len.clamp(1, (full.end.0 - full.start.0).max(1));
        let start = start.clamp(full.start.0, full.end.0.saturating_sub(len));
        self.range = Some(Tick(start)..Tick(start + len));
        self.shown = Tick(start)..Tick(start + len);
    }

    fn pan(&mut self, direction: i64) {
        let len = (self.shown.end.0 - self.shown.start.0).max(1);
        let step = (len / 2).max(1);
        let start = if direction < 0 {
            self.shown.start.0.saturating_sub(step)
        } else {
            self.shown.start.0 + step
        };
        self.set_range(start, len);
        self.cursor = self
            .cursor
            .clamp(self.shown.start, Tick(self.shown.end.0 - 1));
    }

    /// Halves or doubles the shown ticks around the cursor; zooming out to everything returns
    /// to the fitted view.
    fn zoom(&mut self, zoom_in: bool) {
        let full = self.full();
        let len = (self.shown.end.0 - self.shown.start.0).max(1);
        let len = if zoom_in { (len / 2).max(1) } else { len * 2 };
        if len >= full.end.0 - full.start.0 {
            self.range = None;
            self.shown = full;
            return;
        }
        self.set_range(self.cursor.0.saturating_sub(len / 2), len);
    }

    fn jump(&mut self, forward: bool) {
        let spans = self.spans();
        let target = if forward {
            spans.iter().map(|s| s.start).find(|&t| t > self.cursor)
        } else {
            spans
                .iter()
                .rev()
                .map(|s| s.start)
                .find(|&t| t < self.cursor)
        };
        match target {
            Some(t) => {
                self.cursor = t;
                if !self.shown.contains(&t) {
                    let len = (self.shown.end.0 - self.shown.start.0).max(1);
                    self.set_range(t.0.saturating_sub(len / 4), len);
                }
            }
            None => self.message = Some("no more differences".into()),
        }
    }
}

/// Runs the app on the real terminal until it quits.
pub(crate) fn run(pending: Vec<Pending>) -> io::Result<Summary> {
    let mut app = App::new(pending);
    ratatui::run(|terminal| {
        while !app.should_quit() {
            terminal.draw(|frame| render(&mut app, frame))?;
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                let key = match key.code {
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Key::Esc,
                    KeyCode::Char(c) => Key::Char(c),
                    KeyCode::Up => Key::Up,
                    KeyCode::Down => Key::Down,
                    KeyCode::Left if shift => Key::ShiftLeft,
                    KeyCode::Right if shift => Key::ShiftRight,
                    KeyCode::Left => Key::Left,
                    KeyCode::Right => Key::Right,
                    KeyCode::Tab => Key::Tab,
                    KeyCode::BackTab => Key::BackTab,
                    KeyCode::Esc => Key::Esc,
                    _ => continue,
                };
                app.handle(key);
            }
        }
        Ok(app.summary())
    })
}

/// Draws the whole screen and updates the app's view state (shown ticks, signals, scroll).
pub(crate) fn render(app: &mut App, frame: &mut Frame) {
    let [main, footer] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(frame.area());
    let list_width = app
        .entries
        .iter()
        .map(|e| e.pending.shown.chars().count() + 6)
        .max()
        .unwrap_or(10)
        .min(usize::from(main.width) / 3)
        .max(12);
    let [list, detail] = Layout::horizontal([
        Constraint::Length(u16::try_from(list_width).unwrap_or(u16::MAX)),
        Constraint::Min(20),
    ])
    .areas(main);

    render_list(app, frame, list);
    render_detail(app, frame, detail);

    let hints = app.message.clone().unwrap_or_else(|| {
        "? help  q quit  a/r/s accept/reject/skip  A/R all  j/k snapshot  ↑↓ signal  ←→ cursor  +/- zoom  n/N difference  o overlay  c context".into()
    });
    frame.render_widget(
        Paragraph::new(hints).style(Style::new().add_modifier(Modifier::DIM)),
        footer,
    );
    if app.help {
        render_help(frame);
    }
}

fn render_list(app: &App, frame: &mut Frame, area: Rect) {
    let items: Vec<ListItem> = app
        .entries
        .iter()
        .map(|e| {
            let (mark, style) = match e.state {
                State::Pending => ("•", Style::new()),
                State::Accepted => ("✓", Style::new().fg(Color::Green)),
                State::Rejected => ("✗", Style::new().fg(Color::Red)),
            };
            let status = if e.pending.is_new() || e.state == State::Accepted {
                "new"
            } else {
                "chg"
            };
            let file = e
                .pending
                .shown
                .rsplit('/')
                .next()
                .unwrap_or(&e.pending.shown);
            ListItem::new(Line::from(vec![
                Span::styled(format!("{mark} "), style),
                Span::styled(
                    format!("{status} "),
                    Style::new().add_modifier(Modifier::DIM),
                ),
                Span::styled(file.to_owned(), style),
            ]))
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(app.selected));
    frame.render_stateful_widget(
        List::new(items)
            .block(Block::new().borders(Borders::RIGHT).title(" pending "))
            .highlight_style(Style::new().add_modifier(Modifier::REVERSED)),
        area,
        &mut state,
    );
}

fn render_detail(app: &mut App, frame: &mut Frame, area: Rect) {
    let Some(entry) = app.entry() else {
        frame.render_widget(Paragraph::new("no pending snapshots"), area);
        return;
    };
    let title = format!(
        " {} ({}) ",
        entry.pending.shown,
        match entry.state {
            State::Pending => entry.pending.status(),
            State::Accepted => "accepted",
            State::Rejected => "rejected",
        }
    );
    let block = Block::new().title(title).borders(Borders::NONE);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let loaded = match &entry.loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            frame.render_widget(Paragraph::new(e.clone()).wrap(Wrap { trim: false }), inner);
            return;
        }
    };
    let opts = app.options(usize::from(inner.width).saturating_sub(1));
    let drawing = match &loaded.old {
        Some((old, diff)) => draw_diff(old, &loaded.new, diff, &opts),
        None => draw(&loaded.new, &opts),
    };
    let source = loaded.source.clone().unwrap_or_default();
    let readout = readout(app, loaded, &drawing);

    // Remember what is shown, for key handling.
    app.shown = drawing.shown.clone();
    app.signals = drawing.signals.iter().map(|(p, _)| p.clone()).collect();
    app.signal = app.signal.min(app.signals.len().saturating_sub(1));

    let notes = drawing.notes.len().min(3);
    let header = usize::from(drawing.description.is_some()) + drawing.lanes.len();
    let [
        source_area,
        header_area,
        body,
        axis,
        readout_area,
        notes_area,
    ] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(u16::try_from(header).unwrap_or(0)),
        Constraint::Min(1),
        Constraint::Length(u16::try_from(drawing.axis.len()).unwrap_or(2)),
        Constraint::Length(1),
        Constraint::Length(u16::try_from(notes).unwrap_or(0)),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(source).style(Style::new().add_modifier(Modifier::DIM)),
        source_area,
    );

    // Keep the focused signal in view.
    let height = usize::from(body.height);
    if let Some((_, lines)) = drawing.signals.get(app.signal) {
        if lines.start < app.scroll {
            app.scroll = lines.start;
        } else if lines.end > app.scroll + height {
            app.scroll = lines.end.saturating_sub(height).min(lines.start);
        }
    }
    let cursor_columns: Vec<usize> = drawing
        .columns
        .iter()
        .enumerate()
        .filter(|(_, ticks)| ticks.contains(&app.cursor))
        .map(|(i, _)| drawing.plot_x + i)
        .collect();
    let focused = drawing.signals.get(app.signal).map(|(_, l)| l.clone());
    let lines: Vec<Line> = drawing
        .plots
        .iter()
        .enumerate()
        .skip(app.scroll)
        .take(height)
        .map(|(i, line)| {
            let label_focus = focused.as_ref().is_some_and(|l| l.start == i);
            styled(line, &cursor_columns, label_focus.then_some(drawing.plot_x))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), body);
    frame.render_widget(
        Paragraph::new(header_lines(&drawing, &cursor_columns)),
        header_area,
    );
    let axis_lines: Vec<Line> = drawing
        .axis
        .iter()
        .map(|l| styled(l, &cursor_columns, None))
        .collect();
    frame.render_widget(Paragraph::new(axis_lines), axis);
    frame.render_widget(Paragraph::new(readout), readout_area);
    render_notes(frame, &drawing.notes[..notes], notes_area);
}

/// Notes below the readout, dimmed.
fn render_notes(frame: &mut Frame, notes: &[String], area: Rect) {
    let lines: Vec<Line> = notes.iter().map(|n| Line::raw(n.clone())).collect();
    frame.render_widget(
        Paragraph::new(lines).style(Style::new().add_modifier(Modifier::DIM)),
        area,
    );
}

/// The description, then the marker and ruler lanes with the cursor column.
fn header_lines(drawing: &Drawing, cursor_columns: &[usize]) -> Vec<Line<'static>> {
    drawing
        .description
        .iter()
        .map(|d| Line::raw(d.clone()))
        .chain(
            drawing
                .lanes
                .iter()
                .map(|l| styled(l, cursor_columns, None)),
        )
        .collect()
}

/// The focused signal's values at the cursor: `pump.level @12  accepted 120  new 40`.
fn readout(app: &App, loaded: &Loaded, drawing: &Drawing) -> Line<'static> {
    let Some((path, _)) = drawing
        .signals
        .get(app.signal.min(drawing.signals.len().saturating_sub(1)))
    else {
        return Line::default();
    };
    let value = |w: &Waveform| {
        w.lookup(path).map(|id| {
            let decl = w.decl(id);
            if app.cursor < w.end() {
                decl.format_value(w.value_at(id, app.cursor))
            } else {
                "(ended)".to_owned()
            }
        })
    };
    let mut spans = vec![
        Span::styled(path.clone(), Style::new().add_modifier(Modifier::BOLD)),
        Span::raw(format!(" {}  ", app.cursor)),
    ];
    let new = value(&loaded.new);
    match &loaded.old {
        Some((old, _)) => {
            let old = value(old);
            let differs = old != new;
            spans.push(Span::raw(format!(
                "accepted {}  ",
                old.unwrap_or_else(|| "—".into())
            )));
            let style = if differs {
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else {
                Style::new()
            };
            spans.push(Span::styled(
                format!("new {}", new.unwrap_or_else(|| "—".into())),
                style,
            ));
        }
        None => spans.push(Span::raw(new.unwrap_or_default())),
    }
    Line::from(spans)
}

/// One drawing line as styled spans: our ANSI codes (dim, red, reset) become styles, cursor
/// columns are reversed, and with `focus_until` the label part is bold and underlined.
fn styled(line: &str, cursor: &[usize], focus_until: Option<usize>) -> Line<'static> {
    let mut cells: Vec<(char, Style)> = Vec::new();
    let mut style = Style::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            let mut code = String::new();
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
                code.push(c);
            }
            style = match code.as_str() {
                "[2" => Style::new().add_modifier(Modifier::DIM),
                "[31" => Style::new().fg(Color::Red),
                _ => Style::new(),
            };
        } else {
            cells.push((c, style));
        }
    }
    let width = cursor.iter().max().map_or(0, |m| m + 1);
    while cells.len() < width {
        cells.push((' ', Style::new()));
    }
    for &i in cursor {
        cells[i].1 = cells[i].1.add_modifier(Modifier::REVERSED);
    }
    if let Some(until) = focus_until {
        for cell in cells.iter_mut().take(until) {
            if cell.0 != ' ' {
                cell.1 = cell.1.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            }
        }
    }
    // Merge runs of equal style.
    let mut spans: Vec<Span> = Vec::new();
    let mut run = String::new();
    let mut run_style = Style::new();
    for (c, s) in cells {
        if s != run_style && !run.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut run), run_style));
        }
        run_style = s;
        run.push(c);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, run_style));
    }
    Line::from(spans)
}

fn render_help(frame: &mut Frame) {
    let text = "\
a  r  s     accept, reject, skip this snapshot
A  R        accept, reject this and all following
j  k  Tab   next, previous snapshot
↑  ↓        focus signal (readout at the bottom)
←  →        move the time cursor
H  L        pan by half a view (also Shift+←/→)
+  -  0     zoom in, out, fit everything
n  N        next, previous difference
o           overlay accepted and new / one above the other
c           show unchanged signals too
q  Esc      quit

any key closes this help";
    let area = frame.area();
    let width = 58.min(area.width);
    let height = 15.min(area.height);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(text).block(Block::bordered().title(" keys ")),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use wavesnap::format::Snapshot;
    use wavesnap::{Recorder, Timebase};

    use super::*;
    use crate::pending::find;
    use crate::pending::tests::TempDir;

    /// A pump that starts at `start`, with a level ramp, over 40 ticks.
    fn snapshot(start: u64) -> String {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("pump.on");
        let level = rec.int::<u16>("pump.level");
        let state = rec.enumeration("pump.state", ["Idle", "Run"]);
        for t in 0..40 {
            rec.tick(t);
            rec.set(on, t >= start);
            rec.set(
                level,
                if t >= start {
                    u16::try_from((t - start).min(5)).unwrap() * 20
                } else {
                    0
                },
            );
            rec.set(state, "Idle");
        }
        Snapshot::new(rec.finish()).to_string()
    }

    fn app(dir: &TempDir) -> App {
        App::new(find(&dir.0).unwrap())
    }

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(app, f)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                let line: String = (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect();
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn two_pending() -> TempDir {
        let dir = TempDir::new("tui");
        dir.write("s/a.wave", &snapshot(10));
        dir.write("s/a.wave.new", &snapshot(14));
        dir.write("s/b.wave.new", &snapshot(5));
        dir
    }

    #[test]
    fn screen_shows_list_diff_axis_and_readout() {
        let dir = two_pending();
        let mut app = app(&dir);
        insta::assert_snapshot!(screen(&mut app, 110, 30));
    }

    #[test]
    fn cursor_starts_at_the_first_difference_and_jumps() {
        let dir = two_pending();
        let mut app = app(&dir);
        assert_eq!(app.cursor, Tick(10));
        app.handle(Key::Char('n'));
        assert_eq!(app.cursor, Tick(11), "level differs from 11 on");
        app.handle(Key::Char('N'));
        assert_eq!(app.cursor, Tick(10));
        app.handle(Key::Char('N'));
        assert_eq!(app.message.as_deref(), Some("no more differences"));
    }

    #[test]
    fn zoom_pan_and_fit() {
        let dir = two_pending();
        let mut app = app(&dir);
        let _ = screen(&mut app, 110, 30);
        assert_eq!(app.shown, Tick(0)..Tick(40));
        app.handle(Key::Char('+'));
        assert_eq!(
            app.range,
            Some(Tick(0)..Tick(20)),
            "20 ticks around the cursor at 10"
        );
        app.handle(Key::Char('+'));
        assert_eq!(app.range, Some(Tick(5)..Tick(15)));
        app.handle(Key::Char('L'));
        assert_eq!(app.range, Some(Tick(10)..Tick(20)));
        assert_eq!(app.cursor, Tick(10));
        for _ in 0..12 {
            app.handle(Key::Right);
        }
        assert_eq!(app.cursor, Tick(22));
        assert_eq!(
            app.range,
            Some(Tick(13)..Tick(23)),
            "the view follows the cursor"
        );
        app.handle(Key::Char('-'));
        app.handle(Key::Char('-'));
        assert_eq!(app.range, None, "zoomed out to everything");
        app.handle(Key::Char('+'));
        app.handle(Key::Char('0'));
        assert_eq!(app.range, None);
    }

    #[test]
    fn decisions_move_on_and_finish() {
        let dir = two_pending();
        let mut app = app(&dir);
        app.handle(Key::Char('r'));
        assert_eq!(app.selected, 1);
        assert_eq!(app.message.as_deref(), Some("rejected s/a.wave"));
        assert!(!app.should_quit());
        app.handle(Key::Char('a'));
        assert!(app.should_quit(), "nothing left to review");
        assert_eq!(
            app.summary(),
            Summary {
                accepted: 1,
                rejected: 1,
                skipped: 0
            }
        );
        assert_eq!(find(&dir.0).unwrap(), []);
        assert!(dir.0.join("s/b.wave").exists() && !dir.0.join("s/a.wave.new").exists());
    }

    #[test]
    fn uppercase_decides_for_all_following() {
        let dir = two_pending();
        let mut app = app(&dir);
        app.handle(Key::Char('A'));
        assert!(app.should_quit());
        assert_eq!(app.summary().accepted, 2);
    }

    #[test]
    fn signal_focus_and_toggles() {
        let dir = two_pending();
        let mut app = app(&dir);
        let screen_text = screen(&mut app, 110, 30);
        assert_eq!(
            app.signals,
            ["pump.on", "pump.level"],
            "differing signals only"
        );
        assert!(screen_text.contains("pump.on @10"), "{screen_text}");
        app.handle(Key::Down);
        let screen_text = screen(&mut app, 110, 30);
        assert!(
            screen_text.contains("pump.level @10  accepted 0  new 0"),
            "{screen_text}"
        );
        app.handle(Key::Char('c'));
        let _ = screen(&mut app, 110, 30);
        assert_eq!(app.signals, ["pump.on", "pump.level", "pump.state"]);
        app.handle(Key::Char('?'));
        assert!(screen(&mut app, 110, 30).contains("any key closes this help"));
        app.handle(Key::Char('x'));
        assert!(!app.help);
    }

    #[test]
    fn ansi_codes_become_styles() {
        let line = styled("ab\x1b[31mcd\x1b[0me", &[1], None);
        let spans: Vec<(String, Style)> = line
            .spans
            .iter()
            .map(|s| (s.content.to_string(), s.style))
            .collect();
        assert_eq!(
            spans,
            [
                ("a".to_owned(), Style::new()),
                (
                    "b".to_owned(),
                    Style::new().add_modifier(Modifier::REVERSED)
                ),
                ("cd".to_owned(), Style::new().fg(Color::Red)),
                ("e".to_owned(), Style::new()),
            ]
        );
    }
}
