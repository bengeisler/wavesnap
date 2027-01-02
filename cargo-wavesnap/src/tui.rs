//! `cargo wavesnap review` on a terminal: a list of pending snapshots and the selected one's
//! diff, with a time cursor, zoom, pan and signal focus.
//!
//! The app is a state machine ([`App::handle`] takes a [`Key`]) plus a view ([`render`]), so
//! both are tested without a terminal. [`run`] connects them to the real one.
//!
//! | Key | |
//! |---|---|
//! | `a` `r` `s` | accept, reject, skip the selected snapshot (then go to the next pending one, from the last to the first) |
//! | `A` `R` | accept, reject the selected and all following pending snapshots |
//! | `j` `k`, Tab | next, previous snapshot |
//! | `↑` `↓` | focus the previous, next signal (the readout shows its values at the cursor); scrolls through a signal taller than the screen first |
//! | `←` `→` | move the time cursor by one tick |
//! | `H` `L`, Shift+`←` `→` | pan by half the view |
//! | `+` `-` `0` | zoom in (around the cursor), out, fit everything (or as much as possible around the cursor) |
//! | `n` `N` | cursor to the next, previous difference |
//! | `o` | accepted and new: one plot (overlay) or one above the other |
//! | `c` | show the signals that don't differ too, or all rows of a table (context) |
//! | `p` | the next picture, if the view has several |
//! | `?` | help; `q`, Esc, Ctrl-C: quit |
//!
//! In a table, `↑` `↓` scroll, and the keys for the time axis do nothing.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io;
use std::ops::Range;

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use wavesnap::diff::{Diff, MessageDiff};
use wavesnap::render::{Drawing, TermOptions, draw, draw_diff};
use wavesnap::{Recording, Tick, View};

use crate::pending::{Opened, Pending, Problem, read};
use crate::review::Summary;

/// Messages that differ are one place if they are at most this many ticks apart.
const NEAR: u64 = 10;
/// The most ticks a zoomed view can show: the library draws no more.
const MOST_TICKS: u64 = 20_000;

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
    /// Quits, even with the help open.
    CtrlC,
}

/// What became of a pending snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Pending,
    Accepted,
    Rejected,
    /// Its file vanished before a decision, e.g. as the test passes again.
    Gone,
}

/// A loaded snapshot: the new recording, and the accepted one with the diff if it exists.
struct Loaded {
    /// How the test shows it: each picture with its name.
    pictures: Vec<(Option<String>, View)>,
    new: Recording,
    old: Option<(Recording, Diff)>,
    source: Option<String>,
}

struct Entry {
    pending: Pending,
    /// There was no accepted snapshot when this was loaded.
    is_new: bool,
    state: State,
    /// The content of the `.wave.new` file as loaded: only that is accepted.
    text: Option<String>,
    loaded: Result<Loaded, String>,
}

impl Entry {
    fn new(pending: Pending) -> Self {
        let is_new = pending.is_new();
        // Read before the recordings: a later change is noticed when accepting.
        let text = read(&pending.new, &pending.shown_new());
        let loaded = pending.open().map(|Opened { source, shown }| {
            let source = source.filter(|_| !pending.is_unchecked());
            let (old, new) = match shown.old {
                Some(old) => {
                    let (old, new) = wavesnap::review::align(&old, &shown.new);
                    let diff = wavesnap::diff(&old, &new);
                    (Some((old, diff)), new)
                }
                None => (None, shown.new),
            };
            Loaded {
                source: shown.note.map(str::to_owned).or(source),
                pictures: (shown.view.pictures())
                    .map(|(name, view)| (name.map(str::to_owned), view))
                    .collect(),
                new,
                old,
            }
        });
        Self {
            pending,
            is_new,
            state: State::Pending,
            text: text.ok(),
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
    /// Which one of its pictures is shown.
    picture: usize,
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
    /// Paths of the drawn signals and their plot lines. Tables have none.
    signals: Vec<(String, Range<usize>)>,
    /// How many plot lines or rows there are.
    lines: usize,
    /// How many of them are above the time axis. Sequence diagrams of parts follow.
    timed: Range<usize>,
    /// Whether a table is shown: rows instead of a time axis.
    is_table: bool,
    /// Visible plot lines.
    height: usize,
}

impl App {
    pub(crate) fn new(pending: Vec<Pending>) -> Self {
        let mut app = Self {
            entries: pending.into_iter().map(Entry::new).collect(),
            selected: 0,
            picture: 0,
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
            lines: 0,
            timed: 0..0,
            is_table: false,
            height: usize::MAX,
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
            wrong: (self.entries.iter())
                .filter(|e| e.state == State::Rejected)
                .map(|e| e.pending.shown.clone())
                .collect(),
            skipped: count(State::Pending),
        }
    }

    /// Selects entry `i` and resets the view: whole range, cursor at the first difference.
    fn select(&mut self, i: usize) {
        self.selected = i;
        self.picture = 0;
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

    /// All ticks of the selected snapshot (both recordings).
    fn full(&self) -> Range<Tick> {
        self.loaded().map_or(Tick(0)..Tick(0), |l| {
            let end = l
                .old
                .as_ref()
                .map_or(l.new.end(), |(old, _)| old.end().max(l.new.end()));
            Tick(0)..end
        })
    }

    /// The differing spans of the signals in both recordings, and the ticks only one of them
    /// covers, sorted by start.
    fn spans(&self) -> Vec<Range<Tick>> {
        let Some(loaded) = self.loaded() else {
            return Vec::new();
        };
        let (new, Some((old, diff))) = (&loaded.new, &loaded.old) else {
            return Vec::new();
        };
        let mut spans: Vec<Range<Tick>> = diff
            .signals
            .iter()
            .filter_map(|s| match &s.change {
                wavesnap::diff::Change::Changed { spans, .. } => Some(spans.clone()),
                _ => None,
            })
            .flatten()
            .chain(diff.end.map(|(old, new)| old.min(new)..old.max(new)))
            .chain(message_spans(old, new, diff))
            .collect();
        spans.sort_by_key(|s| s.start);
        spans
    }

    /// The terminal options for a drawing `width` columns wide.
    fn options(&self, width: usize) -> TermOptions {
        // Two recordings with names start one above the other: in so few rows, one curve would cover the other one.
        let is_pair = self.entry().is_some_and(|e| e.pending.is_pair());
        TermOptions::default()
            .width(width)
            .color(true)
            .range(self.range.clone())
            .context(self.context)
            .overlay(self.overlay != is_pair)
            // One can zoom in.
            .close_ups(false)
    }

    pub(crate) fn handle(&mut self, key: Key) {
        self.message = None;
        if key == Key::CtrlC {
            self.quit = true;
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        if self.is_table {
            match key {
                Key::Up => self.scroll = self.scroll.saturating_sub(1),
                Key::Down => self.scroll += 1,
                Key::Char('H' | 'L' | '+' | '=' | '-' | '0' | 'n' | 'N' | 'o')
                | Key::Left
                | Key::Right
                | Key::ShiftLeft
                | Key::ShiftRight => self.message = Some("a table: ↑↓ scroll  c all rows".into()),
                _ => {}
            }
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
            Key::Up if !self.is_table => {
                if self.hidden_lines().is_some_and(|l| l.start < self.scroll) {
                    self.scroll = self.scroll.saturating_sub(self.scroll_step());
                } else {
                    self.signal = self.signal.saturating_sub(1);
                }
            }
            Key::Down if !self.is_table => {
                if self
                    .hidden_lines()
                    .is_some_and(|l| l.end > self.scroll + self.height)
                {
                    self.scroll += self.scroll_step();
                } else if self.signal + 1 < self.signals.len() {
                    self.signal += 1;
                }
            }
            Key::Char('c') => self.context = !self.context,
            Key::Char('p') => self.show_next_picture(),
            // The rest is about the time axis and signals.
            _ if self.is_table => {}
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
            Key::Char(_) | Key::CtrlC | Key::Up | Key::Down => {}
        }
    }

    /// The time stays, as it is the same recording.
    fn show_next_picture(&mut self) {
        let count = self.loaded().map_or(0, |loaded| loaded.pictures.len());
        if count < 2 {
            self.message = Some("there is only one picture".into());
            return;
        }
        self.picture = (self.picture + 1) % count;
        (self.signal, self.scroll) = (0, 0);
        self.signals.clear();
    }

    /// The lines of the focused signal if it is taller than the screen.
    fn hidden_lines(&self) -> Option<Range<usize>> {
        let (_, lines) = self.signals.get(self.signal)?;
        (lines.len() > self.height).then(|| lines.clone())
    }

    fn scroll_step(&self) -> usize {
        (self.height / 2).max(1)
    }

    /// Accept, reject or skip the selected snapshot; uppercase: and all following pending
    /// ones. Then select the next pending snapshot, or the first one that failed.
    fn decide(&mut self, key: char) {
        let all = key.is_ascii_uppercase();
        let last = if all {
            self.entries.len()
        } else {
            self.selected + 1
        };
        let mut failed: Option<(usize, String)> = None;
        let mut failures = 0;
        for i in self.selected..last {
            let entry = &mut self.entries[i];
            if entry.state != State::Pending {
                continue;
            }
            let [accepted, rejected] = entry.pending.decisions();
            let (result, state, done) = match key.to_ascii_lowercase() {
                'a' => (
                    entry.pending.accept(entry.text.as_deref()),
                    State::Accepted,
                    accepted,
                ),
                'r' => (entry.pending.reject(), State::Rejected, rejected),
                _ => break,
            };
            match result {
                Ok(()) => {
                    entry.state = state;
                    self.message = Some(format!("{done} {}", entry.pending.shown));
                }
                Err(Problem::Gone) => {
                    entry.state = State::Gone;
                    self.message = Some(format!("{}: no longer pending", entry.pending.shown));
                }
                Err(e) => {
                    // The parser's report is on screen; one line is enough here.
                    let e = e.to_string();
                    let reason = e.lines().next().unwrap_or_default();
                    let message = format!("not {done}: {}: {reason}", entry.pending.shown);
                    *entry = Entry::new(entry.pending.clone());
                    failures += 1;
                    failed.get_or_insert((i, message));
                }
            }
        }
        if let Some((i, mut message)) = failed {
            if failures > 1 {
                let _ = write!(message, " (and {} more)", failures - 1);
            }
            self.select(i);
            self.message = Some(message);
            return;
        }
        let next = (self.selected + 1..self.entries.len())
            .chain(0..self.selected)
            .find(|&i| self.entries[i].state == State::Pending);
        match next {
            Some(i) => self.select(i),
            None if self.entries.iter().all(|e| e.state != State::Pending) => self.quit = true,
            None => self.message = Some("no other pending snapshot".into()),
        }
    }

    fn move_cursor(&mut self, by: i64) {
        let full = self.full();
        if full.is_empty() || self.shown.is_empty() {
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
        let len = self.shown_len().min(MOST_TICKS);
        let start = if self.cursor < self.shown.start {
            self.cursor.0
        } else {
            self.cursor.0 + 1 - len
        };
        self.set_range(start, len);
    }

    /// From the first to the last shown tick, folded ones included.
    fn shown_len(&self) -> u64 {
        (self.shown.end.0 - self.shown.start.0).max(1)
    }

    /// Zoomed view of `len` ticks from `start`, clamped to the recording and to what the plot
    /// can show: a zoomed view has no folds.
    fn set_range(&mut self, start: u64, len: u64) {
        let full = self.full();
        let len = len
            .min(MOST_TICKS)
            .clamp(1, (full.end.0 - full.start.0).max(1));
        let start = start.clamp(full.start.0, full.end.0.saturating_sub(len));
        self.range = Some(Tick(start)..Tick(start + len));
        self.shown = Tick(start)..Tick(start + len);
    }

    fn pan(&mut self, direction: i64) {
        if self.shown.is_empty() {
            return;
        }
        if self.shown_len() > MOST_TICKS {
            // Folded: pan from the unfolded view around the cursor.
            self.show_around_cursor(MOST_TICKS);
        } else if self.shown == self.full() {
            return;
        }
        let len = self.shown_len();
        let step = (len / 2).max(1);
        let start = if direction < 0 {
            self.shown.start.0.saturating_sub(step)
        } else {
            self.shown.start.0.saturating_add(step)
        };
        self.set_range(start, len);
        self.cursor = self
            .cursor
            .clamp(self.shown.start, Tick(self.shown.end.0 - 1));
    }

    /// Zoomed view of `len` ticks around the cursor.
    fn show_around_cursor(&mut self, len: u64) {
        self.set_range(self.cursor.0.saturating_sub(len / 2), len);
    }

    /// Halves or doubles the shown ticks around the cursor. Zooming out further than the plot
    /// can show unfolded returns to the fitted view.
    fn zoom(&mut self, zoom_in: bool) {
        if self.shown.is_empty() {
            return;
        }
        let full = self.full();
        let len = if zoom_in {
            (self.shown_len() / 2).max(1)
        } else {
            self.shown_len().saturating_mul(2)
        };
        if !zoom_in && (len >= full.end.0 - full.start.0 || len > MOST_TICKS) {
            self.range = None;
            self.shown = full;
            return;
        }
        self.show_around_cursor(len);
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
                    let len = self.shown_len().min(MOST_TICKS);
                    self.set_range(t.0.saturating_sub(len / 4), len);
                }
            }
            None => self.message = Some("no more differing values".into()),
        }
    }
}

/// When messages that differ were sent and arrived. Ticks that follow each other closely are one.
fn message_spans(old: &Recording, new: &Recording, diff: &Diff) -> Vec<Range<Tick>> {
    let ends = |w: &Recording, i: usize| {
        let message = &w.messages()[i];
        [Some(message.tick), message.arrived]
            .into_iter()
            .flatten()
            .collect()
    };
    let mut ticks: Vec<Tick> = (diff.messages.iter())
        .flat_map(|m| match m {
            MessageDiff::Missing(i) => ends(old, *i),
            MessageDiff::Extra(j) => ends(new, *j),
            MessageDiff::Changed {
                expected: i,
                actual: j,
                ..
            } => [ends(old, *i), ends(new, *j)].concat(),
            _ => Vec::new(),
        })
        .collect();
    ticks.sort_unstable();
    let near = ticks.chunk_by(|a, b| b.0 - a.0 <= NEAR);
    near.map(|run| run[0]..Tick(run[run.len() - 1].0 + 1))
        .collect()
}

/// Runs the app on the real terminal until it quits.
pub(crate) fn run(pending: Vec<Pending>) -> io::Result<Summary> {
    let mut app = App::new(pending);
    ratatui::run(|terminal| {
        while !app.should_quit() {
            terminal.draw(|frame| render(&mut app, frame))?;
            if let Event::Key(event) = event::read()?
                && let Some(key) = key(event)
            {
                app.handle(key);
            }
        }
        Ok(app.summary())
    })
}

/// The app's key for a terminal event. Ctrl and Alt chords are not plain letters: Ctrl-R must
/// not reject a snapshot. Both together are `AltGr` on Windows, which types ordinary characters.
fn key(event: KeyEvent) -> Option<Key> {
    if event.kind != KeyEventKind::Press {
        return None;
    }
    let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    let shift = event.modifiers.contains(KeyModifiers::SHIFT);
    Some(match event.code {
        KeyCode::Char('c' | 'C') if ctrl && !alt => Key::CtrlC,
        KeyCode::Char(_) if ctrl != alt => return None,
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
        _ => return None,
    })
}

/// Draws the whole screen and updates the app's view state (shown ticks, signals, scroll).
pub(crate) fn render(app: &mut App, frame: &mut Frame) {
    let [main, footer] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(frame.area());
    // Mark, status and border take 7 columns.
    let list_width = list_labels(app)
        .iter()
        .map(|label| label.chars().count() + 7)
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
        let decide = if app.entry().is_some_and(|e| e.pending.compared.is_some()) {
            "ok/not ok/skip"
        } else if app.entry().is_some_and(|e| e.pending.is_pair()) {
            "-/remove/skip"
        } else {
            "accept/reject/skip"
        };
        let has_several = app.loaded().is_some_and(|l| l.pictures.len() > 1);
        key_hints(decide, has_several, footer.width.into())
    });
    frame.render_widget(
        Paragraph::new(hints).style(Style::new().add_modifier(Modifier::DIM)),
        footer,
    );
    if app.help {
        render_help(frame);
    }
}

/// The most important keys, as many as there is room for. `?` shows all of them.
fn key_hints(decide: &str, has_several_pictures: bool, width: usize) -> String {
    let decide = format!("a/r/s {decide}");
    let hints = [
        "? help",
        "q quit",
        &decide,
        if has_several_pictures {
            "p picture"
        } else {
            ""
        },
        "A/R all",
        "j/k snapshot",
        "↑↓ signal",
        "←→ cursor",
        "+/- zoom",
        "n/N difference",
        "o overlay",
        "c context",
    ];
    let mut line = String::new();
    for hint in hints.into_iter().filter(|hint| !hint.is_empty()) {
        let space = if line.is_empty() { "" } else { "  " };
        if line.chars().count() + space.len() + hint.chars().count() > width {
            break;
        }
        line.push_str(space);
        line.push_str(hint);
    }
    line
}

/// What the list calls each snapshot: its file name, followed by the directory if several
/// have the same name.
fn list_labels(app: &App) -> Vec<String> {
    let split = |e: &Entry| {
        let shown = &e.pending.shown;
        let (dir, file) = shown.rsplit_once('/').unwrap_or(("", shown));
        (dir.to_owned(), file.to_owned())
    };
    let mut count: HashMap<String, usize> = HashMap::new();
    for e in &app.entries {
        *count.entry(split(e).1).or_default() += 1;
    }
    app.entries
        .iter()
        .map(|e| match split(e) {
            (dir, file) if count[&file] > 1 => format!("{file}  {dir}"),
            (_, file) => file,
        })
        .collect()
}

fn render_list(app: &App, frame: &mut Frame, area: Rect) {
    let items: Vec<ListItem> = app
        .entries
        .iter()
        .zip(list_labels(app))
        .map(|(e, label)| {
            let (mark, style) = match e.state {
                State::Pending => ("•", Style::new()),
                State::Accepted => ("✓", Style::new().fg(Color::Green)),
                State::Rejected => ("✗", Style::new().fg(Color::Red)),
                State::Gone => ("-", Style::new().add_modifier(Modifier::DIM)),
            };
            let status = match e.pending.status() {
                _ if e.is_new => "new",
                "unchecked" => "off",
                "looser" => "tol",
                "differs" => " ≠ ",
                _ => "chg",
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{mark} "), style),
                Span::styled(
                    format!("{status} "),
                    Style::new().add_modifier(Modifier::DIM),
                ),
                Span::styled(label, style),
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

/// Draws the selected snapshot and updates what key handling needs to know about the drawing.
/// The cursor is always in it: if the fitted view has no room for it or the terminal shrank,
/// as many ticks around the cursor as fit are drawn instead.
fn draw_selected(app: &mut App, width: usize) -> Option<Drawing> {
    let draw_now = |app: &App| {
        let opts = app.options(width);
        app.loaded().map(|loaded| {
            let (_, view) = &loaded.pictures[app.picture];
            match &loaded.old {
                Some((old, diff)) => draw_diff(old, &loaded.new, diff, view, &opts),
                None => draw(&loaded.new, view, &opts),
            }
        })
    };
    let mut drawing = draw_now(app)?;
    if !drawing.shown.is_empty() && !drawing.shown.contains(&app.cursor) {
        app.show_around_cursor(MOST_TICKS);
        drawing = draw_now(app)?;
    }
    app.shown = drawing.shown.clone();
    // Paths scroll like the curves, but they have no time.
    let paths = drawing.paths.len();
    drawing
        .plots
        .splice(0..0, std::mem::take(&mut drawing.paths));
    for (_, lines) in &mut drawing.signals {
        *lines = lines.start + paths..lines.end + paths;
    }
    app.timed = paths..drawing.plots.len();
    if !drawing.close_ups.is_empty() {
        drawing.plots.append(&mut drawing.close_ups);
        let parts = app.timed.end..drawing.plots.len();
        drawing.signals.push(("messages".to_owned(), parts));
    }
    // Other signals may be shown than before (`c`): keep the focus on the same one.
    let focused = app.signals.get(app.signal).map(|(path, _)| path);
    app.signal = focused
        .and_then(|path| drawing.signals.iter().position(|(p, _)| p == path))
        .unwrap_or(app.signal)
        .min(drawing.signals.len().saturating_sub(1));
    app.signals.clone_from(&drawing.signals);
    app.lines = drawing.plots.len();
    // Rows have no columns of time.
    app.is_table = drawing.columns.is_empty() && drawing.signals.is_empty() && app.lines > 0;
    Some(drawing)
}

/// At most `room` lines (at least one) of the notes; the last one tells how many are missing.
fn notes_that_fit(notes: &[String], room: usize) -> Vec<String> {
    if notes.len() <= room {
        return notes.to_vec();
    }
    let kept = room.saturating_sub(1);
    let mut out = notes[..kept].to_vec();
    out.push(format!(
        "… {} more, see `cargo wavesnap review --plain`",
        notes.len() - kept
    ));
    out
}

fn render_detail(app: &mut App, frame: &mut Frame, area: Rect) {
    let Some(entry) = app.entry() else {
        frame.render_widget(Paragraph::new("no pending snapshots"), area);
        return;
    };
    let pictures = entry.loaded.as_ref().map_or(&[][..], |l| &l.pictures);
    let picture = match pictures {
        [] | [_] => String::new(),
        all => {
            let name = all[app.picture].0.as_ref();
            let name = name.map_or_else(String::new, |name| format!(": {name}"));
            format!(" picture {}/{}{name} ", app.picture + 1, all.len())
        }
    };
    let title = format!(
        " {} ({}) {picture}",
        entry.pending.shown,
        match entry.state {
            State::Pending if entry.is_new => "new",
            State::Pending => entry.pending.status(),
            State::Accepted => entry.pending.decisions()[0],
            State::Rejected => entry.pending.decisions()[1],
            State::Gone => "no longer pending",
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
    let source = loaded.source.clone().unwrap_or_default();
    // What is checked less than before comes first.
    let less = entry.pending.checks_less().iter();
    let less: Vec<Line> = less
        .map(|line| Line::styled(line.clone(), Style::new().fg(Color::Red)))
        .chain(entry.pending.tolerance_note().map(Line::from))
        .collect();
    let is_diff = loaded.old.is_some();
    let Some(drawing) = draw_selected(app, usize::from(inner.width).saturating_sub(1)) else {
        return;
    };
    let readout = readout(app, &drawing);

    let notes = notes_that_fit(&drawing.notes, usize::from(inner.height / 3).max(3));
    let header = usize::from(drawing.title.is_some()) + drawing.legend.len() + drawing.lanes.len();
    let [
        source_area,
        header_area,
        body,
        axis,
        readout_area,
        notes_area,
    ] = Layout::vertical([
        Constraint::Length(u16::try_from(less.len() + 1).unwrap_or(1)),
        Constraint::Length(u16::try_from(header).unwrap_or(0)),
        Constraint::Min(1),
        Constraint::Length(u16::try_from(drawing.axis.len()).unwrap_or(2)),
        Constraint::Length(1),
        Constraint::Length(u16::try_from(notes.len()).unwrap_or(0)),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(
            less.into_iter()
                .chain([Line::styled(
                    source,
                    Style::new().add_modifier(Modifier::DIM),
                )])
                .collect::<Vec<_>>(),
        ),
        source_area,
    );

    let cursor_columns: Vec<usize> = drawing
        .columns
        .iter()
        .enumerate()
        .filter(|(_, ticks)| ticks.contains(&app.cursor))
        .map(|(i, _)| drawing.plot_x + i)
        .collect();
    render_plots(app, frame, &drawing, &cursor_columns, is_diff, body);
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
    render_notes(frame, &notes, notes_area);
}

/// The plots of the drawing, scrolled so that the focused signal is in view.
fn render_plots(
    app: &mut App,
    frame: &mut Frame,
    drawing: &Drawing,
    cursor_columns: &[usize],
    is_diff: bool,
    body: Rect,
) {
    // Keep the focused signal in view.
    let height = usize::from(body.height);
    app.height = height;
    if let Some((_, lines)) = drawing.signals.get(app.signal) {
        if lines.len() > height {
            app.scroll = app.scroll.clamp(lines.start, lines.end - height);
        } else if lines.start < app.scroll {
            app.scroll = lines.start;
        } else if lines.end > app.scroll + height {
            app.scroll = lines.end.saturating_sub(height).min(lines.start);
        }
    }
    if app.is_table {
        app.scroll = app.scroll.min(app.lines.saturating_sub(height));
    }
    let focused = drawing.signals.get(app.signal).map(|(_, l)| l.clone());
    let lines: Vec<Line> = drawing
        .plots
        .iter()
        .enumerate()
        .skip(app.scroll)
        .take(height)
        .map(|(i, line)| {
            let label_focus = focused.as_ref().is_some_and(|l| l.start == i);
            let cursor = if app.timed.contains(&i) {
                cursor_columns
            } else {
                &[]
            };
            styled(line, cursor, label_focus.then_some(drawing.plot_x))
        })
        .collect();
    if drawing.signals.is_empty() && !app.is_table {
        let text = match (is_diff, app.context) {
            (true, false) => "no signal differs, see below (c: show all signals)",
            _ => "no signals",
        };
        frame.render_widget(Paragraph::new(text), body);
    } else {
        frame.render_widget(Paragraph::new(lines), body);
    }
}

/// Notes below the readout, dimmed.
fn render_notes(frame: &mut Frame, notes: &[String], area: Rect) {
    let lines: Vec<Line> = notes.iter().map(|n| styled(n, &[], None)).collect();
    frame.render_widget(
        Paragraph::new(lines).style(Style::new().add_modifier(Modifier::DIM)),
        area,
    );
}

/// The title, then the marker and ruler lanes with the cursor column.
fn header_lines(drawing: &Drawing, cursor_columns: &[usize]) -> Vec<Line<'static>> {
    drawing
        .title
        .iter()
        .chain(&drawing.legend)
        .map(|line| styled(line, &[], None))
        .chain(
            drawing
                .lanes
                .iter()
                .map(|l| styled(l, cursor_columns, None)),
        )
        .collect()
}

/// `@12`, or `12.5 mm` if it is recorded over another signal than the time.
fn position(loaded: &Loaded, cursor: Tick) -> String {
    let old = loaded.old.as_ref().map(|(old, _)| old);
    // At the end, only one of them may go on.
    let recordings = [Some(&loaded.new), old].into_iter().flatten();
    let position = recordings.filter(|w| cursor < w.end()).find_map(|w| {
        let id = w.over()?;
        let decl = w.decl(id);
        let value = decl.format_value(w.value_at(id, cursor));
        let unit = decl.unit.as_deref().unwrap_or_default();
        Some(format!("{value} {unit}").trim_end().to_owned())
    });
    position.unwrap_or_else(|| cursor.to_string())
}

/// The focused signal's values at the cursor: `pump.level @12  accepted 120  new 40`.
fn readout(app: &App, drawing: &Drawing) -> Line<'static> {
    let (Some((path, _)), Some(loaded)) = (drawing.signals.get(app.signal), app.loaded()) else {
        return Line::default();
    };
    let value = |w: &Recording| {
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
        Span::raw(format!(" {}  ", position(loaded, app.cursor))),
    ];
    let new = value(&loaded.new);
    let is_known = |w: &Recording| w.lookup(path).is_some();
    if !is_known(&loaded.new) && !loaded.old.as_ref().is_some_and(|(old, _)| is_known(old)) {
        // Made from messages.
        return Line::from(spans);
    }
    match &loaded.old {
        Some((old, _)) => {
            let old = value(old);
            let differs = old != new;
            // Red is gone, green is new, as in the plots.
            let style = |color| {
                if differs {
                    Style::new().fg(color).add_modifier(Modifier::BOLD)
                } else {
                    Style::new()
                }
            };
            let (names, colors) = match wavesnap::review::names(&loaded.pictures[app.picture].1) {
                Some(names) => (names, [Color::LightBlue, Color::Magenta]),
                None => (["accepted", "new"], [Color::Red, Color::Green]),
            };
            spans.push(Span::styled(
                format!("{} {}  ", names[0], old.unwrap_or_else(|| "—".into())),
                style(colors[0]),
            ));
            spans.push(Span::styled(
                format!("{} {}", names[1], new.unwrap_or_else(|| "—".into())),
                style(colors[1]),
            ));
        }
        None => spans.push(Span::raw(new.unwrap_or_default())),
    }
    Line::from(spans)
}

/// One drawing line as styled spans: our ANSI codes (dim and a few colors) become styles, cursor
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
                "[32" => Style::new().fg(Color::Green),
                "[33" => Style::new().fg(Color::Yellow),
                "[35" => Style::new().fg(Color::Magenta),
                "[94" => Style::new().fg(Color::LightBlue),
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
↑  ↓        focus signal, scroll tall ones
←  →        move the time cursor
H  L        pan by half a view (also Shift+←/→)
+  -  0     zoom in, out, fit everything
n  N        next, previous differing value
o           overlay accepted and new / one above the other
c           show unchanged signals or rows too
p           next picture, if there are several
q  Esc      quit (also Ctrl-C)

any key closes this help";
    let area = frame.area();
    let width = 58.min(area.width);
    let height = 16.min(area.height);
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

    fn paths(app: &App) -> Vec<&str> {
        app.signals.iter().map(|(path, _)| path.as_str()).collect()
    }

    /// `ticks` ticks of a counter that differs from `other` at each of `differs`.
    fn long(ticks: u64, differs: &[u64]) -> String {
        let mut rec = Recorder::new(Timebase::ticks());
        let n = rec.int::<u16>("n");
        for t in 0..ticks {
            rec.tick(t);
            let bump = if differs.contains(&t) { 500 } else { 0 };
            rec.set(n, u16::try_from(t / 3 % 100).unwrap() + bump);
        }
        Snapshot::new(rec.finish()).to_string()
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

    /// Many rows, of which two differ.
    fn table_app(dir: &TempDir) -> App {
        let count = |odd: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let (n, x) = (rec.int::<u64>("n"), rec.bool("x"));
            for t in 0..60 {
                rec.tick(t);
                rec.set(n, t);
                rec.set(x, t == odd);
            }
            rec.finish()
        };
        let (old, new) = (count(10), count(40));
        let view = View::of(wavesnap::Table::of(["n", "x"])).title("counting");
        dir.write("s/a.wave", &Snapshot::new(old.clone()).to_string());
        dir.write("s/a.wave.new", &Snapshot::new(new.clone()).to_string());
        dir.write(
            "s/a.review",
            &wavesnap::review::write(&view, Some(&old), &new),
        );
        App::new(find(&dir.0).unwrap())
    }

    #[test]
    fn key_hints_are_never_cut_off() {
        for has_several in [false, true] {
            let all = key_hints("accept/reject/skip", has_several, 200);
            assert!(
                all.starts_with("? help  q quit  a/r/s accept/reject/skip")
                    && all.ends_with("  c context")
            );
            for width in 0..all.chars().count() {
                let some = key_hints("accept/reject/skip", has_several, width);
                assert!(
                    some.chars().count() <= width && all.starts_with(&some),
                    "{some}"
                );
                assert!(
                    some.is_empty() || all[some.len()..].starts_with("  "),
                    "{some}"
                );
            }
            assert_eq!(all.contains("p picture"), has_several);
        }
    }

    #[test]
    fn several_pictures() {
        let dir = TempDir::new("pictures");
        let record = |start: u64| {
            let mut rec = Recorder::new(Timebase::ticks());
            let on = rec.bool("on");
            for t in 0..30 {
                rec.tick(t);
                rec.set(on, t >= start);
                if t == start {
                    rec.message("plc", "pump", "start");
                }
            }
            rec.finish()
        };
        let (old, new) = (record(10), record(14));
        let view = View::of(wavesnap::Plot::all())
            .also("steps", wavesnap::Table::of(["on"]))
            .also("messages", wavesnap::SequenceDiagram::all());
        for (name, view) in [("a", view), ("b", View::default())] {
            dir.write(
                &format!("s/{name}.wave"),
                &Snapshot::new(old.clone()).to_string(),
            );
            dir.write(
                &format!("s/{name}.wave.new"),
                &Snapshot::new(new.clone()).to_string(),
            );
            let review = wavesnap::review::write(&view, Some(&old), &new);
            dir.write(&format!("s/{name}.review"), &review);
        }
        let mut app = App::new(find(&dir.0).unwrap());
        let first = screen(&mut app, 100, 24);
        assert!(first.contains("s/a.wave (changed)  picture 1/3"), "{first}");
        assert!(first.contains("p picture") && !app.is_table, "{first}");
        app.handle(Key::Right);
        let cursor = app.cursor;
        app.handle(Key::Char('p'));
        let second = screen(&mut app, 100, 24);
        assert!(second.contains("picture 2/3: steps"), "{second}");
        assert!(second.contains("for [tick]") && app.is_table, "{second}");
        app.handle(Key::Char('p'));
        let third = screen(&mut app, 100, 24);
        assert!(
            third.contains("picture 3/3: messages") && third.contains("start"),
            "{third}"
        );
        app.handle(Key::Char('p'));
        screen(&mut app, 100, 24);
        assert_eq!((app.picture, app.cursor), (0, cursor));
        // The next snapshot starts with its first one.
        app.handle(Key::Char('p'));
        app.handle(Key::Char('j'));
        let other = screen(&mut app, 100, 24);
        assert!(!other.contains("picture 1/"), "{other}");
        app.handle(Key::Char('p'));
        assert_eq!(app.message.as_deref(), Some("there is only one picture"));
    }

    #[test]
    fn messages_that_arrive_at_another_time() {
        let sent = |arrives: Option<u64>| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.tick(100);
            let ask = rec.send("plc", "drive", "ask");
            if let Some(tick) = arrives {
                rec.tick(tick);
                rec.arrive(ask);
            }
            rec.tick(1999);
            rec.finish()
        };
        let spans = |a: &Recording, b: &Recording| message_spans(a, b, &wavesnap::diff(a, b));
        let (soon, late, never) = (sent(Some(500)), sent(Some(900)), sent(None));
        let [start, old, new] = [100, 500, 900].map(|t| Tick(t)..Tick(t + 1));
        assert_eq!(spans(&soon, &late), [start.clone(), old.clone(), new]);
        assert_eq!(spans(&soon, &never), [start, old]);
    }

    /// The sequence diagrams follow the curves, and `n` goes to the messages that differ.
    #[test]
    fn very_many_messages() {
        let polled = |lost: &[u64]| {
            let mut rec = Recorder::new(Timebase::ticks());
            for t in (0..2000).step_by(10).filter(|t| !lost.contains(t)) {
                rec.tick(t);
                rec.message("plc", "drive", "ask");
            }
            rec.tick(1999);
            rec.finish()
        };
        let (old, new) = (polled(&[]), polled(&[500, 1500]));
        let view = View::of(wavesnap::SequenceDiagram::all());
        let dir = TempDir::new("tui-messages");
        dir.write("s/a.wave", &Snapshot::new(old.clone()).to_string());
        dir.write("s/a.wave.new", &Snapshot::new(new.clone()).to_string());
        let review = wavesnap::review::write(&view, Some(&old), &new);
        dir.write("s/a.review", &review);
        let mut app = App::new(find(&dir.0).unwrap());
        assert_eq!(app.cursor, Tick(500));
        let text = screen(&mut app, 90, 16);
        assert!(
            text.contains("ask Δ [tick]") && !text.contains("- 500"),
            "{text}"
        );
        assert!(
            !text.contains("accepted —"),
            "a curve has no recorded value\n{text}"
        );
        app.handle(Key::Char('n'));
        assert_eq!(app.cursor, Tick(1500));
        app.handle(Key::Char('+'));
        let text = screen(&mut app, 90, 16);
        assert!(app.shown.contains(&Tick(1500)) && app.shown.end.0 - app.shown.start.0 <= 1000);
        assert!(text.contains("ask Δ [tick]"), "{text}");
        for _ in 0..10 {
            app.handle(Key::Down);
            let _ = screen(&mut app, 90, 16);
        }
        let text = screen(&mut app, 90, 16);
        assert!(text.contains("- 500") && text.contains("ask ──"), "{text}");
    }

    #[test]
    fn a_table_is_shown_as_in_the_test_and_scrolls() {
        let dir = TempDir::new("tui-table");
        let mut app = table_app(&dir);
        let text = screen(&mut app, 70, 16);
        for part in [
            "counting",
            "@ [tick]  for [tick]",
            "│      10           1  10 ",
            "1 → 0",
            "0 → 1",
            "⋯ 8 unchanged rows",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(!text.contains("│20 "), "far from a difference\n{text}");

        app.handle(Key::Char('c'));
        // The number of the first row on the screen.
        let rows = |app: &mut App| -> u64 {
            let text = screen(app, 70, 16);
            assert!(
                text.contains("@ [tick]  for [tick]"),
                "the headings stay\n{text}"
            );
            let mut lines = text.lines().skip_while(|l| !l.contains("@ [tick]"));
            let (_, row) = lines.nth(1).unwrap().split_once('│').unwrap();
            row.split_whitespace().next().unwrap().parse().unwrap()
        };
        assert_eq!(rows(&mut app), 0);
        app.handle(Key::Up);
        assert_eq!(rows(&mut app), 0);
        app.handle(Key::Down);
        app.handle(Key::Down);
        assert_eq!(rows(&mut app), 2);
        app.handle(Key::Up);
        assert_eq!(rows(&mut app), 1);
        for _ in 0..100 {
            app.handle(Key::Down);
        }
        let end = rows(&mut app);
        assert!((40..59).contains(&end), "{end}");
        app.handle(Key::Up);
        assert_eq!(rows(&mut app), end - 1, "no scrolling beyond the end");

        for key in [Key::Char('+'), Key::Left, Key::Char('n'), Key::ShiftRight] {
            app.handle(key);
            assert_eq!(app.range, None);
            assert!(app.message.as_deref().unwrap().starts_with("a table"));
        }
        app.handle(Key::Char('a'));
        assert_eq!(app.summary().accepted, 1);
        assert!(!dir.0.join("s/a.review").exists());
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
        assert_eq!(app.message.as_deref(), Some("no more differing values"));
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
    fn the_cursor_stays_visible_in_long_recordings() {
        let dir = TempDir::new("tui-long");
        dir.write("s/a.wave", &long(5000, &[]));
        dir.write("s/a.wave.new", &long(5000, &[2500, 4500]));
        for keys in [
            "+", "H", "L", "n", "nN", "n0", "n+0", "++++----", "+-+-", "HHHH", "LLLLLL", "n+LL-",
        ] {
            let mut app = app(&dir);
            let _ = screen(&mut app, 110, 30);
            for key in keys.chars() {
                app.handle(Key::Char(key));
                let _ = screen(&mut app, 110, 30);
                assert!(
                    app.shown.contains(&app.cursor),
                    "{keys:?} at {key:?}: {} not in {:?}",
                    app.cursor,
                    app.shown
                );
            }
        }
        // A smaller terminal shows fewer ticks, still around the cursor.
        let mut app = app(&dir);
        let _ = screen(&mut app, 200, 30);
        app.handle(Key::Char('n'));
        let _ = screen(&mut app, 200, 30);
        let _ = screen(&mut app, 60, 30);
        assert_eq!(app.cursor, Tick(4500));
        assert!(app.shown.contains(&app.cursor));
    }

    #[test]
    fn huge_recordings_dont_overflow() {
        let dir = TempDir::new("tui-huge");
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        rec.set(on, true);
        rec.tick(u64::MAX - 1);
        rec.set(on, false);
        dir.write("s/a.wave.new", &Snapshot::new(rec.finish()).to_string());
        let mut app = app(&dir);
        for key in "-+-LH0-".chars() {
            let _ = screen(&mut app, 110, 30);
            app.handle(Key::Char(key));
        }
    }

    #[test]
    fn chords_are_not_letters() {
        let press = |c, modifiers| key(KeyEvent::new(KeyCode::Char(c), modifiers));
        assert_eq!(press('r', KeyModifiers::NONE), Some(Key::Char('r')));
        assert_eq!(press('R', KeyModifiers::SHIFT), Some(Key::Char('R')));
        assert_eq!(press('r', KeyModifiers::CONTROL), None);
        assert_eq!(press('a', KeyModifiers::ALT), None);
        assert_eq!(press('c', KeyModifiers::CONTROL), Some(Key::CtrlC));
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        assert_eq!(press('+', alt_gr), Some(Key::Char('+')));

        let dir = two_pending();
        let mut app = app(&dir);
        app.handle(Key::Char('?'));
        app.handle(Key::CtrlC);
        assert!(app.should_quit(), "quits with the help open");
    }

    #[test]
    fn only_what_was_shown_is_accepted() {
        let dir = two_pending();
        let mut app = app(&dir);
        dir.write("s/a.wave.new", &snapshot(20));
        app.handle(Key::Char('a'));
        assert_eq!(app.selected, 0);
        assert_eq!(
            app.message.as_deref(),
            Some("not accepted: s/a.wave: changed on disk, review it again")
        );
        assert_eq!(app.cursor, Tick(10));
        app.handle(Key::Char('a'));
        assert_eq!(app.summary().accepted, 1, "the reloaded content");
    }

    #[test]
    fn all_goes_past_vanished_and_broken_snapshots() {
        let dir = two_pending();
        dir.write("s/c.wave", &snapshot(3));
        dir.write("s/c.wave.new", "garbage\n");
        dir.write("s/d.wave.new", &snapshot(3));
        let mut app = app(&dir);
        std::fs::remove_file(dir.0.join("s/a.wave.new")).unwrap();
        app.handle(Key::Char('A'));
        let states: Vec<State> = app.entries.iter().map(|e| e.state).collect();
        assert_eq!(
            states,
            [
                State::Gone,
                State::Accepted,
                State::Pending,
                State::Accepted
            ]
        );
        assert_eq!(app.selected, 2, "the broken one");
        assert_eq!(
            app.message.as_deref(),
            Some("not accepted: s/c.wave: not a valid snapshot")
        );
        app.handle(Key::Char('r'));
        assert!(app.should_quit());
    }

    #[test]
    fn the_focus_stays_on_its_signal() {
        let dir = TempDir::new("tui-focus");
        let two = |b: bool| {
            let mut rec = Recorder::new(Timebase::ticks());
            let same = rec.bool("a.same");
            let differs = rec.bool("b.differs");
            rec.set(same, true);
            rec.set(differs, b);
            Snapshot::new(rec.finish()).to_string()
        };
        dir.write("s/a.wave", &two(false));
        dir.write("s/a.wave.new", &two(true));
        let mut app = app(&dir);
        let _ = screen(&mut app, 80, 20);
        app.handle(Key::Char('c'));
        assert!(screen(&mut app, 80, 20).contains("b.differs @0"));
    }

    #[test]
    fn tall_signals_scroll() {
        let dir = TempDir::new("tui-tall");
        let mut rec = Recorder::new(Timebase::ticks());
        // Too many short ones for a strip.
        let labels = [0, 1, 2, 3, 4, 5, 6, 7].map(|i| format!("state{i}"));
        let state = rec.enumeration("state", &labels);
        let on = rec.bool("on");
        for (t, label) in (0..).zip(&labels) {
            rec.tick(t);
            rec.set(state, label);
            rec.set(on, true);
        }
        dir.write("s/a.wave.new", &Snapshot::new(rec.finish()).to_string());
        let mut app = app(&dir);
        let mut seen = String::new();
        for _ in 0..8 {
            seen += &screen(&mut app, 80, 11);
            app.handle(Key::Down);
        }
        for label in labels {
            assert!(seen.contains(&format!("{label} ┤")), "{label}: {seen}");
        }
        assert_eq!(app.signal, 1, "then goes on to the next signal");
        for _ in 0..8 {
            app.handle(Key::Up);
            let _ = screen(&mut app, 80, 11);
        }
        assert_eq!((app.signal, app.scroll), (0, 0));
    }

    #[test]
    fn missing_notes_are_counted() {
        let notes: Vec<String> = (1..=5).map(|i| format!("note {i}")).collect();
        assert_eq!(notes_that_fit(&notes, 5), notes);
        let cut = notes_that_fit(&notes, 3);
        assert_eq!(cut[..2], notes[..2]);
        assert_eq!(cut[2], "… 3 more, see `cargo wavesnap review --plain`");
    }

    #[test]
    fn equal_file_names_show_their_directory() {
        let dir = TempDir::new("tui-names");
        for path in ["one/s/a", "two/s/a", "two/s/b"] {
            dir.write(&format!("{path}.wave.new"), &snapshot(3));
        }
        let labels = list_labels(&app(&dir));
        assert_eq!(labels, ["a.wave  one/s", "a.wave  two/s", "b.wave"]);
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
                skipped: 0,
                wrong: vec!["s/a.wave".to_owned()],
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
            paths(&app),
            ["pump.level", "pump.on"],
            "differing signals only"
        );
        assert!(
            screen_text.contains("pump.level @10  accepted 0  new 0"),
            "{screen_text}"
        );
        app.handle(Key::Down);
        let screen_text = screen(&mut app, 110, 30);
        assert!(screen_text.contains("pump.on @10"), "{screen_text}");
        app.handle(Key::Char('c'));
        let _ = screen(&mut app, 110, 30);
        assert_eq!(paths(&app), ["pump.level", "pump.on", "pump.state"]);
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
