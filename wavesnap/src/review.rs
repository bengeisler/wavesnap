//! The file by which `cargo wavesnap` knows how a test shows its recordings: `<name>.review`, next to a
//! pending snapshot. Only the test has the [`View`]; this is what came out of it.
//!
//! It has the blocks of every section, not characters or pixels, so the tool can fit the picture to its
//! window. It is thrown away after the review, so its format can change with every version. A tool of
//! another version doesn't read it.
//!
//! One line per item, with its fields separated by tabs.

mod files;
mod less;

use std::collections::HashSet;
use std::iter;
use std::ops::Range;

pub(crate) use files::write_pictures;
pub use files::{Pictures, picture_file, pictures_of, remove_file, remove_old_pictures};
pub use less::checks_less;
pub(crate) use less::{as_strict_as, with_tolerances_of};

use crate::amount::Amount;
use crate::annotation::{Annotation, AnnotationKind, Edge};
use crate::diff::diff;
use crate::format::Snapshot;
use crate::recording::Recording;
use crate::register::{Register, State, What};
use crate::representation::{Block, CurveBlock, Form, Laid, Line, Output, XyBlock};
use crate::signal::{Kind, SignalDecl, SignalPath};
use crate::time::Tick;
use crate::view::{Interpolation, Look, Radix, Scale, View};
use crate::xy::Symbol;

/// The first line. Another version of the format gets another number.
const START: &str = "wavesnap review 1";

/// What the pictures of a view made in a test.
#[derive(Debug, Default)]
pub(crate) struct Replay(Vec<ReplayedPicture>);

/// The rows a representation made, for the recordings it made them for.
#[derive(Debug, Default)]
struct ReplayedPicture {
    name: String,
    output: Option<Output>,
    /// By the hash of the recording.
    recordings: Vec<(u64, Vec<Laid>)>,
}

impl Replay {
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|picture| &*picture.name)
    }

    pub(crate) fn output(&self, picture: usize) -> Output {
        self.0[picture].output.unwrap_or(Output::Drawing)
    }

    /// Empty for any other recording.
    pub(crate) fn rows(&self, picture: usize, recording: &Recording) -> Vec<Laid> {
        let hash = hash(recording.original());
        (self.0[picture].recordings.iter())
            .find(|(h, _)| *h == hash)
            .map_or_else(Vec::new, |(_, rows)| rows.clone())
    }
}

/// Of the snapshot file without its header: the same for the recording in the test and the one
/// read from the file.
fn hash(recording: &Recording) -> u64 {
    fnv(&Snapshot::new(recording.clone()).to_string())
}

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Six digits that identify the data of a recording. Images have them, so one can see that something changed
/// that they don't show, and whether an image belongs to a snapshot.
pub(crate) fn mark(recording: &Recording) -> String {
    let text = Snapshot::new(recording.recorded().into_owned()).to_string();
    // Tolerances aren't data.
    let data = text
        .split_once("\n\ntolerance ")
        .map_or(&*text, |(data, _)| data);
    format!("{:06x}", fnv(data.trim_end()) & 0xff_ffff)
}

/// The content of the file for a pending snapshot `new`, and the accepted one, if there is one.
#[must_use]
pub fn write(view: &View, old: Option<&Recording>, new: &Recording) -> String {
    // As the pictures have them.
    let both = old.map(|old| old.sharing_registers(new));
    let (old, new) = (both.as_ref()).map_or((None, new), |[old, new]| (Some(&**old), &**new));
    let mut out = Lines(String::new());
    out.line(&[START]);
    if let Some(title) = &view.title {
        out.line(&["title", title]);
    }
    if let Some([first, second]) = &view.names {
        out.line(&["names", first, second]);
    }
    for what in &view.not_compared {
        out.line(&["not compared", what]);
    }
    for (term, text) in &view.legend {
        out.line(&["legend", term, text]);
    }
    for (name, short) in &view.abbreviations {
        out.line(&["abbreviate", name, short]);
    }
    // As the test shows them: in the order of the new recording, or if both have names, in that of the first one. What only the
    // other one has comes last.
    let (leading, other) = match old {
        Some(old) if view.names.is_some() => (old, Some(new)),
        _ => (new, old),
    };
    let order = |of: fn(&Recording) -> &[SignalDecl]| {
        let is_leading = move |decl: &&SignalDecl| of(leading).iter().any(|d| d.path == decl.path);
        let others = other.into_iter().flat_map(of);
        of(leading)
            .iter()
            .chain(others.filter(move |decl| !is_leading(decl)))
    };
    // All names of its states: the other recording can have more, or be the only one with states.
    let states = |decl: &SignalDecl, of: fn(&Recording) -> &[SignalDecl]| {
        let mut names: Vec<Box<str>> = Vec::new();
        let all = [Some(leading), other].into_iter().flatten().flat_map(of);
        for decl in all.filter(|other| other.path == decl.path) {
            if let Kind::Enum { variants } = &decl.kind {
                let more = variants.iter().filter(|name| !names.contains(name));
                let more: Vec<Box<str>> = more.cloned().collect();
                names.extend(more);
            }
        }
        names
    };
    let recordings = || [Some(leading), other].into_iter().flatten();
    for (kind, of) in [
        (
            "signal",
            Recording::signals as fn(&Recording) -> &[SignalDecl],
        ),
        ("field", Recording::fields),
    ] {
        let mut known: HashSet<&str> = HashSet::new();
        for decl in recordings().flat_map(of) {
            if let Some(register) = &decl.register
                && known.insert(decl.path.as_str())
            {
                out.register(kind, decl.path.as_str(), register);
            }
        }
    }
    for (path, radix) in view.field_radixes(new) {
        out.line(&["radix", path, radix_name(radix)]);
    }
    for decl in order(Recording::signals) {
        let path = decl.path.as_str();
        let mut fields = vec![
            "signal",
            path,
            view.chosen_radix(path).map_or("", radix_name),
        ];
        let names = states(decl, Recording::signals);
        fields.extend(names.iter().map(|name| &**name));
        out.line(&fields);
    }
    let steady = new
        .signals()
        .iter()
        .filter(|decl| decl.steady == Some(true));
    for decl in steady {
        out.line(&["steady", decl.path.as_str()]);
    }
    for decl in order(Recording::fields) {
        let mut fields = vec!["field", decl.path.as_str()];
        let names = states(decl, Recording::fields);
        fields.extend(names.iter().map(|name| &**name));
        out.line(&fields);
    }
    for (name, view) in view.pictures() {
        out.picture(name.unwrap_or_default(), &view, old, new);
    }
    out.0
}

/// The first line of the file for two recordings that don't agree.
const START_OF_PAIR: &str = "wavesnap comparison 1";

/// The content of the file for two recordings that don't agree, see [`assert_agree`](crate::assert_agree): the recordings,
/// and how to show them.
#[must_use]
pub fn write_pair(view: &View, expected: &Recording, actual: &Recording, source: &str) -> String {
    let mut out = Lines(String::new());
    out.line(&[START_OF_PAIR]);
    out.line(&["source", source]);
    for recording in [expected, actual] {
        out.line(&["data", &Snapshot::new(recording.clone()).to_string()]);
    }
    out.0 + &write(view, Some(expected), actual)
}

/// Two recordings that don't agree, from [`read_pair`].
#[derive(Debug)]
pub struct Pair {
    /// Where the test is: `file:line`.
    pub source: String,
    /// The view of the test, for these two recordings only.
    pub view: View,
    /// The expected recording.
    pub expected: Recording,
    /// The other one.
    pub actual: Recording,
}

/// What the recordings are called, if they are compared with each other.
#[must_use]
pub fn names(view: &View) -> Option<[&str; 2]> {
    let [first, second] = view.names.as_ref()?;
    Some([first, second])
}

/// Whether both agree with the tolerances of `rule`.
#[must_use]
pub fn agrees_with(pair: &Pair, rule: &Recording) -> bool {
    diff(&pair.expected, &with_tolerances_of(&pair.actual, rule)).is_empty()
}

/// What is checked less than `before`, as in [`checks_less`]. Both are rules, i.e. recordings without values, so only the
/// recordings of `pair` tell what a larger tolerance hides.
#[must_use]
pub fn pair_checks_less(pair: &Pair, before: &Recording, rule: &Recording) -> Vec<String> {
    let strict = with_tolerances_of(&pair.expected, before);
    let hides = checks_less(&strict, &with_tolerances_of(&pair.actual, rule));
    let with_reason = |line: String| {
        let found = hides.iter().find(|other| other.starts_with(&line));
        found.cloned().unwrap_or(line)
    };
    (checks_less(before, rule).into_iter())
        .map(with_reason)
        .collect()
}

/// Reads the file of two recordings that don't agree. `None` if another version of wavesnap wrote it.
#[must_use]
pub fn read_pair(text: &str) -> Option<Pair> {
    let mut parts = text.splitn(5, '\n');
    if parts.next()? != START_OF_PAIR {
        return None;
    }
    let source = unescape(parts.next()?.strip_prefix("source\t")?)?;
    let mut data = || {
        let text = unescape(parts.next()?.strip_prefix("data\t")?)?;
        Some(text.parse::<Snapshot>().ok()?.recording)
    };
    let (expected, actual) = (data()?, data()?);
    let Review { view, old, new } = read(parts.next()?, Some(&expected), &actual)?;
    Some(Pair {
        source,
        view,
        expected: old?,
        actual: new,
    })
}

/// With the same ticks for the same points, if both were recorded [over](crate::Recorder::over) the same signal. So they
/// match the ticks of a [`Diff`](crate::diff::Diff) and of a picture. Draw and compare them as if they were the original ones.
#[must_use]
pub fn align(old: &Recording, new: &Recording) -> (Recording, Recording) {
    let (old, new) = crate::recording::over::align(old, new);
    (old.into_owned(), new.into_owned())
}

struct Lines(String);

impl Lines {
    fn line(&mut self, fields: &[&str]) {
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                self.0.push('\t');
            }
            for c in field.chars() {
                match c {
                    '\\' => self.0.push_str("\\\\"),
                    '\t' => self.0.push_str("\\t"),
                    '\n' => self.0.push_str("\\n"),
                    '\r' => self.0.push_str("\\r"),
                    c => self.0.push(c),
                }
            }
        }
        self.0.push('\n');
    }

    /// What one of the pictures of a view makes of the recordings.
    fn picture(&mut self, name: &str, view: &View, old: Option<&Recording>, new: &Recording) {
        self.line(&["picture", name]);
        self.line(&match view.output() {
            Output::Table => ["output", "text"],
            Output::Drawing => ["output", "drawing"],
        });
        for recording in old.into_iter().chain([new]) {
            self.line(&["recording", &hash(recording).to_string()]);
            let rows = match old {
                Some(old) if std::ptr::eq(old, recording) => view.lay_out_accepted(old, new),
                _ => view.lay_out(recording),
            };
            for row in rows {
                let (from, to) = (row.ticks.start.0.to_string(), row.ticks.end.0.to_string());
                self.line(&["section", &from, &to, &row.key]);
                for block in &row.blocks {
                    self.block(block);
                }
            }
        }
    }

    fn register(&mut self, kind: &str, path: &str, register: &Register) {
        self.line(&["register", kind, path]);
        for part in register.parts() {
            let what = match &part.what {
                What::Bit(bit) => vec!["bit".to_owned(), bit.to_string()],
                What::Field(first, last) => {
                    vec!["field".to_owned(), first.to_string(), last.to_string()]
                }
                What::States(states) => {
                    let of_state = |state: &State| {
                        let (mask, value) = (state.mask.to_string(), state.value.to_string());
                        [mask, value, state.name.to_string()]
                    };
                    let states = states.iter().flat_map(of_state);
                    iter::once("states".to_owned()).chain(states).collect()
                }
            };
            let fields = ["part", &part.name].into_iter();
            let fields: Vec<&str> = fields.chain(what.iter().map(String::as_str)).collect();
            self.line(&fields);
        }
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::Start => self.line(&["start"]),
            Block::After => self.line(&["after"]),
            Block::Arrow(i) => self.line(&["arrow", &i.to_string()]),
            Block::Log(i) => self.line(&["log", &i.to_string()]),
            Block::LogEntries => self.line(&["log_entries"]),
            Block::Explanation(i, field, text) => {
                self.line(&["explain", &i.to_string(), field, text]);
            }
            Block::Span(label, ends) => {
                let (from, to) = ends.map_or((None, None), |(from, to)| (Some(from), to));
                let [from, to] = [from, to].map(|i| i.map_or(String::new(), |i| i.to_string()));
                self.line(&["span", label, &from, &to]);
            }
            Block::Participants(names) => {
                let names = names.iter().map(|n| &**n);
                self.line(
                    &["participants"]
                        .into_iter()
                        .chain(names)
                        .collect::<Vec<_>>(),
                );
            }
            Block::Duration => self.line(&["duration"]),
            Block::Value(signal) => self.line(&["value", signal]),
            Block::Last(signal) => self.line(&["last", signal]),
            Block::Bar { signal, low, high } => {
                self.line(&["bar", signal, &low.to_string(), &high.to_string()]);
            }
            Block::Note { name, text } => self.line(&["note", name, text]),
            Block::Curve(curve) => {
                let range = curve.look.range.map(|ends| ends.map(|end| end.to_string()));
                let [low, high] = range.unwrap_or_default();
                let mut fields = vec![
                    "curve",
                    &curve.signal,
                    match curve.look.scale {
                        Scale::Linear => "linear",
                        Scale::SymLog => "symlog",
                    },
                    match curve.look.interpolation {
                        None => "usual",
                        Some(Interpolation::Step) => "step",
                        Some(Interpolation::Linear) => "linear",
                        Some(Interpolation::Stem) => "stem",
                    },
                    &low,
                    &high,
                    if curve.has_difference {
                        "difference"
                    } else {
                        ""
                    },
                    curve.shares_with.as_deref().unwrap_or_default(),
                ];
                let count = curve.levels.len().to_string();
                fields.push(&count);
                let names = curve.levels.iter().chain(&curve.references);
                fields.extend(names.map(|name| &**name));
                self.line(&fields);
            }
            Block::Xy(path) => {
                let ends = |range: Option<[Amount; 2]>| {
                    range.map_or(String::new(), |[low, high]| format!("{low} {high}"))
                };
                let ranges = path.ranges.map(ends);
                let window = path.window.map(|ends| ends.map(Some));
                let window = window.unwrap_or_default().map(ends);
                let ends = ranges.iter().chain(&window).map(String::as_str);
                let lines = path.lines.iter();
                let lines = lines.flat_map(|line| [form_name(line.form), &*line.x, &*line.y]);
                let name = if path.is_polar { "polar" } else { "xy" };
                let fields: Vec<&str> = [name].into_iter().chain(ends).chain(lines).collect();
                self.line(&fields);
            }
            Block::Annotation(Annotation { label, kind, unit }) => {
                let (name, edges) = match kind {
                    AnnotationKind::Marker(at) => ("marker", vec![at]),
                    AnnotationKind::Ruler(from, to) => ("ruler", vec![from, to]),
                };
                let edges: Vec<String> = edges.into_iter().flat_map(Edge::fields).collect();
                let edges = edges.iter().map(String::as_str);
                let fields = [name, label].into_iter().chain(edges);
                let fields: Vec<&str> = fields.chain(unit.as_deref()).collect();
                self.line(&fields);
            }
        }
    }
}

fn radix_name(radix: Radix) -> &'static str {
    match radix {
        Radix::Dec => "dec",
        Radix::Hex => "hex",
        Radix::Bin => "bin",
    }
}

fn radix_named(name: &str) -> Option<Radix> {
    [Radix::Dec, Radix::Hex, Radix::Bin]
        .into_iter()
        .find(|r| radix_name(*r) == name)
}

/// How to show a pending snapshot, from [`read`].
#[derive(Debug)]
pub struct Review {
    /// The view of the test, for these two recordings only.
    pub view: View,
    /// The accepted recording, with signals and enum labels in the order of the test.
    pub old: Option<Recording>,
    /// The new one, in the same order.
    pub new: Recording,
}

/// Reads the file of a pending snapshot `new` and the accepted one. `None` if another version of
/// wavesnap wrote it, or if it belongs to other recordings.
#[must_use]
pub fn read(text: &str, old: Option<&Recording>, new: &Recording) -> Option<Review> {
    let mut lines = text.lines();
    if lines.next()? != START {
        return None;
    }
    let mut view = View::default();
    let mut replay = Replay::default();
    let pictures = &mut replay.0;
    // Only their order counts, and that of their labels.
    let (mut signals, mut message_fields) = (Vec::new(), Vec::new());
    let mut steady: Vec<String> = Vec::new();
    let mut registers: Vec<(bool, String, Register)> = Vec::new();
    let decl = |path: &str, labels: &[&str]| {
        let variants = labels.iter().map(|&l| l.into()).collect();
        let path = SignalPath::new(path).ok()?;
        Some(SignalDecl::new(path, Kind::Enum { variants }))
    };
    for line in lines {
        let fields: Vec<String> = line.split('\t').map(unescape).collect::<Option<_>>()?;
        let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
        match fields[..] {
            ["title", title] => view.title = Some(title.into()),
            ["names", first, second] => {
                let not_compared = std::mem::take(&mut view.not_compared);
                view = view.comparing([first, second], not_compared);
            }
            ["not compared", what] => view.not_compared.push(what.to_owned()),
            ["legend", term, text] => view.legend.push((term.into(), text.into())),
            ["abbreviate", name, short] => {
                view.abbreviations.push((name.into(), short.into()));
            }
            ["register", kind @ ("signal" | "field"), path] => {
                registers.push((kind == "field", path.to_owned(), Register::new()));
            }
            ["part", name, ref what @ ..] => {
                let (_, _, register) = registers.last_mut()?;
                register.add(name, part(what)?).ok()?;
            }
            ["radix", path, radix] => view = view.radix(path, radix_named(radix)?),
            ["signal", path, radix, ref labels @ ..] => {
                // Otherwise, it follows from the signal.
                if !radix.is_empty() {
                    view = view.radix(path, radix_named(radix)?);
                }
                signals.push(decl(path, labels)?);
            }
            ["steady", path] => steady.push(path.to_owned()),
            ["field", path, ref labels @ ..] => message_fields.push(decl(path, labels)?),
            ["picture", name] => pictures.push(ReplayedPicture {
                name: name.to_owned(),
                ..ReplayedPicture::default()
            }),
            ["output", "text"] => pictures.last_mut()?.output = Some(Output::Table),
            ["output", "drawing"] => pictures.last_mut()?.output = Some(Output::Drawing),
            ["recording", hash] => {
                let recordings = &mut pictures.last_mut()?.recordings;
                recordings.push((hash.parse().ok()?, Vec::new()));
            }
            ["section", from, to, key] => {
                let ticks = Tick(from.parse().ok()?)..Tick(to.parse().ok()?);
                let (_, rows) = pictures.last_mut()?.recordings.last_mut()?;
                rows.push(row(ticks, key));
            }
            _ => {
                let (_, rows) = pictures.last_mut()?.recordings.last_mut()?;
                rows.last_mut()?.blocks.push(block(&fields)?);
            }
        }
    }
    let known = |w: &Recording| {
        let hash = hash(w);
        (pictures.iter()).all(|picture| picture.recordings.iter().any(|(h, _)| *h == hash))
    };
    let is_complete =
        !pictures.is_empty() && pictures.iter().all(|picture| picture.output.is_some());
    if !is_complete || !known(new) || !old.is_none_or(known) {
        return None;
    }
    let steady: Vec<&str> = steady.iter().map(String::as_str).collect();
    let complete = |w: &Recording| {
        let w = w.arranged(&signals, &message_fields).with_steady(&steady);
        w.with_registers(&registers)
    };
    Some(Review {
        view: view.replaying(replay),
        old: old.map(complete),
        new: complete(new),
    })
}

/// The fields after the name of a part.
fn part(fields: &[&str]) -> Option<What> {
    Some(match *fields {
        ["bit", bit] => What::Bit(bit.parse().ok()?),
        ["field", first, last] => What::Field(first.parse().ok()?, last.parse().ok()?),
        ["states", ref states @ ..] => {
            let state = |fields: &[&str]| match *fields {
                [mask, value, name] => Some(State {
                    mask: mask.parse().ok()?,
                    value: value.parse().ok()?,
                    name: name.into(),
                }),
                _ => None,
            };
            What::States(states.chunks(3).map(state).collect::<Option<_>>()?)
        }
        _ => return None,
    })
}

fn row(ticks: Range<Tick>, key: &str) -> Laid {
    Laid {
        ticks,
        key: key.into(),
        blocks: Vec::new(),
    }
}

/// The fields after the name of the block.
fn xy(fields: &[&str], is_polar: bool) -> Option<XyBlock> {
    let [range_x, range_y, window_x, window_y, lines @ ..] = fields else {
        return None;
    };
    let [window_x, window_y] = [window_x, window_y].map(|ends| range_of(ends));
    let (lines, []) = lines.as_chunks::<3>() else {
        return None;
    };
    let line = |&[form, x, y]: &[&str; 3]| Some(Line::new(x, y, form_of(form)?));
    let lines: Vec<Line> = lines.iter().map(line).collect::<Option<_>>()?;
    (!lines.is_empty()).then_some(XyBlock {
        ranges: [range_of(range_x)?, range_of(range_y)?],
        window: window_x?.zip(window_y?).map(|(x, y)| [x, y]),
        lines,
        is_polar,
    })
}

fn block(fields: &[&str]) -> Option<Block> {
    Some(match *fields {
        ["start"] => Block::Start,
        ["after"] => Block::After,
        ["arrow", i] => Block::Arrow(i.parse().ok()?),
        ["log", i] => Block::Log(i.parse().ok()?),
        ["log_entries"] => Block::LogEntries,
        ["span", label, "", ""] => Block::Span(label.into(), None),
        ["span", label, from, to] => {
            let to = match to {
                "" => None,
                to => Some(to.parse().ok()?),
            };
            Block::Span(label.into(), Some((from.parse().ok()?, to)))
        }
        ["explain", i, field, text] => {
            Block::Explanation(i.parse().ok()?, field.into(), text.into())
        }
        ["participants", ref names @ ..] => {
            Block::Participants(names.iter().map(|&n| n.into()).collect())
        }
        ["duration"] => Block::Duration,
        ["value", signal] => Block::Value(signal.into()),
        ["last", signal] => Block::Last(signal.into()),
        ["bar", signal, low, high] => Block::Bar {
            signal: signal.into(),
            low: Amount::parse(low)?,
            high: Amount::parse(high)?,
        },
        ["note", name, text] => Block::Note {
            name: name.into(),
            text: text.into(),
        },
        [
            "curve",
            signal,
            scale,
            interpolation,
            low,
            high,
            difference,
            shares_with,
            count,
            ref names @ ..,
        ] => Block::Curve(CurveBlock {
            signal: signal.into(),
            look: Look {
                radix: Radix::default(),
                range: match (low, high) {
                    ("", "") => None,
                    (low, high) => Some([Amount::parse(low)?, Amount::parse(high)?]),
                },
                scale: match scale {
                    "linear" => Scale::Linear,
                    "symlog" => Scale::SymLog,
                    _ => return None,
                },
                interpolation: match interpolation {
                    "usual" => None,
                    "step" => Some(Interpolation::Step),
                    "linear" => Some(Interpolation::Linear),
                    "stem" => Some(Interpolation::Stem),
                    _ => return None,
                },
                is_word: false,
                has_levels: false,
            },
            has_difference: difference == "difference",
            levels: (names.get(..count.parse().ok()?)?.iter())
                .map(|&state| state.into())
                .collect(),
            references: (names[count.parse().ok()?..].iter())
                .map(|&name| name.into())
                .collect(),
            shares_with: (!shares_with.is_empty()).then(|| shares_with.into()),
        }),
        [kind @ ("xy" | "polar"), ref rest @ ..] => Block::Xy(xy(rest, kind == "polar")?),
        [kind @ ("marker" | "ruler"), label, ref rest @ ..] => {
            Block::Annotation(annotation(kind, label, rest)?)
        }
        _ => return None,
    })
}

fn annotation(kind: &str, label: &str, fields: &[&str]) -> Option<Annotation> {
    let (edges, unit) = fields.as_chunks::<3>();
    let edges: Option<Vec<Edge>> = edges.iter().map(|edge| Edge::from_fields(*edge)).collect();
    let mut edges = edges?.into_iter();
    let kind = match (kind, edges.next()?, edges.next()) {
        ("marker", at, None) => AnnotationKind::Marker(at),
        ("ruler", from, Some(to)) => AnnotationKind::Ruler(from, to),
        _ => return None,
    };
    let annotation = Annotation::new(label.into(), kind);
    match (edges.next(), unit) {
        (None, []) => Some(annotation),
        (None, [signal]) => Some(annotation.in_unit(signal)),
        _ => None,
    }
}

fn form_name(form: Form) -> &'static str {
    match form {
        Form::Path => "path",
        Form::Reference => "reference",
        Form::Points(Symbol::Cross) => "cross",
        Form::Points(Symbol::Circle) => "circle",
        Form::Points(Symbol::Dot) => "dot",
    }
}

fn form_of(name: &str) -> Option<Form> {
    Some(match name {
        "path" => Form::Path,
        "reference" => Form::Reference,
        "cross" => Form::Points(Symbol::Cross),
        "circle" => Form::Points(Symbol::Circle),
        "dot" => Form::Points(Symbol::Dot),
        _ => return None,
    })
}

/// `0 10`, or nothing. The outer one is `None` if it is something else.
#[allow(
    clippy::option_option,
    reason = "a broken file isn't one without a range"
)]
fn range_of(field: &str) -> Option<Option<[Amount; 2]>> {
    let Some((low, high)) = field.split_once(' ') else {
        return Some(None);
    };
    Some(Some([Amount::parse(low)?, Amount::parse(high)?]))
}

fn unescape(field: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next()? {
                '\\' => '\\',
                't' => '\t',
                'n' => '\n',
                'r' => '\r',
                _ => return None,
            },
            c => c,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::diff::tests::pair;
    use crate::recording::arbitrary;
    use crate::render::{TermOptions, document, document_diff, terminal_diff};
    use crate::representation::{Representation, Row, Section};
    use crate::{Plot, Recorder, SequenceDiagram, Table, Timebase, diff};

    /// The recording as the tool reads it from the file.
    fn from_file(w: &Recording) -> Recording {
        let text = Snapshot::new(w.clone()).to_string();
        text.parse::<Snapshot>().unwrap().recording
    }

    #[derive(Debug)]
    struct Custom;

    impl Representation for Custom {
        fn draw(&self, _: &Section, row: &mut Row) {
            row.start();
            row.duration();
            row.value("a");
            row.last("a");
            row.bar("a", -0.5, 1e9);
            row.note("tab", "\\ and \\t");
        }
    }

    fn small(value: u8) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let state = rec.enumeration("z", ["Run", "Idle", "tab\t\n\r\\"]);
        let a = rec.int::<u8>("a");
        rec.set(a, value);
        rec.set(state, "Idle");
        rec.finish()
    }

    #[test]
    fn a_mark_is_of_the_data() {
        let record = |value: i16, tolerance: i32| {
            let mut rec = Recorder::new(Timebase::ticks());
            let n = rec.int::<i16>("n");
            rec.tolerance(n, tolerance);
            rec.set(n, value);
            rec.finish()
        };
        assert_eq!(mark(&record(1, 0)).len(), 6);
        assert_eq!(mark(&record(1, 0)), mark(&record(1, 5)));
        assert_ne!(mark(&record(1, 5)), mark(&record(2, 5)));
        // The same as from the file.
        assert_eq!(mark(&from_file(&record(1, 5))), mark(&record(1, 5)));
    }

    #[test]
    fn a_file_for_each_block() {
        let view = View::of(Custom)
            .title("it's a title")
            .explain("a", "b")
            .radix("a", Radix::Hex);
        let text = write(&view, None, &small(1));
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with("recording"))
            .collect();
        assert_eq!(
            lines,
            [
                "wavesnap review 1",
                "title\tit's a title",
                "legend\ta\tb",
                "signal\tz\t\tRun\tIdle\ttab\\t\\n\\r\\\\",
                "signal\ta\thex",
                "picture\t",
                "output\ttext",
                "section\t0\t1\t",
                "start",
                "duration",
                "value\ta",
                "last\ta",
                "bar\ta\t-0.5\t1000000000",
                "note\ttab\t\\\\ and \\\\t",
            ]
        );
        let new = small(1);
        let review = read(&text, None, &from_file(&new)).unwrap();
        assert_eq!(document(&review.new, &review.view), document(&new, &view));
    }

    #[test]
    fn rulers_of_messages() {
        let mut rec = Recorder::new(Timebase::ticks());
        for (tick, name) in (0..).zip(["ask", "tell", "ask"]) {
            rec.tick(3 * tick);
            rec.message("a", "b", name);
        }
        let w = rec.finish();
        let sequence = SequenceDiagram::all()
            .ruler("answer", "ask", "tell")
            .ruler("none", "x", "y");
        let view = View::of(sequence);
        let text = write(&view, None, &w);
        let spans: Vec<&str> = text.lines().filter(|l| l.starts_with("span")).collect();
        assert_eq!(
            spans,
            ["span\tanswer\t0\t1", "span\tanswer\t2\t", "span\tnone\t\t"]
        );
        let review = read(&text, None, &from_file(&w)).unwrap();
        assert_eq!(document(&review.new, &review.view), document(&w, &view));
        for broken in ["span\tanswer\tx\t1", "span\tanswer\t0\tx"] {
            let text = text.replace(spans[0], broken);
            assert!(read(&text, None, &from_file(&w)).is_none(), "{broken}");
        }
    }

    #[test]
    fn only_its_own_recordings() {
        let view = View::of(Table::of(["a"]));
        let (old, new, other) = (small(1), small(2), small(3));
        let text = write(&view, Some(&old), &new);
        assert!(read(&text, Some(&old), &new).is_some());
        assert!(read(&text, Some(&old), &other).is_none());
        assert!(read(&text, Some(&other), &new).is_none());
        // Accepted snapshots may be gone, but not come from nowhere.
        assert!(read(&text, None, &new).is_some());
        assert!(read(&write(&view, None, &new), Some(&old), &new).is_none());
    }

    #[test]
    fn what_it_does_not_know_is_not_read() {
        let new = small(1);
        let view = View::of(Table::of(["a"])).radix("a", Radix::Hex);
        let text = write(&view, None, &new);
        let reads = |text: &str| read(text, None, &new).is_some();
        assert!(reads(&text));
        assert!(!reads(""));
        assert!(!reads(&text.replace("review 1", "review 2")));
        assert!(!reads(&text.replace("start\n", "begin\n")));
        assert!(!reads(&text.replace("output\ttext\n", "")));
        assert!(!reads(&text.replace("hex", "oct")));
        assert!(!reads(&format!("{text}curve\ta\tcubic\tstep\n")));
        assert!(!reads(&format!("{text}curve\ta\tlinear\tcubic\n")));
        assert!(!reads(&format!("{text}marker\tm\tfloats\ta\t\n")));
        assert!(!reads(&format!("{text}note\ta\t\\x\n")));
        assert!(!reads("wavesnap review 1\nstart\n"), "not in a section");
    }

    /// Only one of them has states, or they have others. The tool shows all of them in the same order.
    #[test]
    fn a_pair_keeps_all_states() {
        let record = |names: &[&str]| {
            let mut rec = Recorder::new(Timebase::ticks());
            let state = rec.enumeration("state", names);
            rec.set(state, names[1]);
            rec.finish()
        };
        let mut rec = Recorder::new(Timebase::ticks());
        let _ = rec.int::<u8>("state");
        let number = rec.finish();
        let new = record(&["Off", "On", "Fault"]);
        for (old, expected) in [
            (number, vec!["Off", "On", "Fault"]),
            (record(&["Idle", "On"]), vec!["Idle", "On", "Off", "Fault"]),
        ] {
            let new = new.arranged(old.signals(), &[]);
            let view = View::default().comparing(["a", "b"], Vec::new());
            let pair = read_pair(&write_pair(&view, &old, &new, "a.rs:1")).unwrap();
            let Kind::Enum { variants } = &pair.actual.signals()[0].kind else {
                panic!("{:?}", pair.actual);
            };
            let names: Vec<&str> = variants.iter().map(|name| &**name).collect();
            assert_eq!(names, expected);
        }
    }

    /// The same with a tolerance of the time, with a trigger, or over its first signal if that is a number.
    fn measured(w: Recording, how: u8) -> Recording {
        match how {
            0 => w.with_tolerances(2, |decl| decl.tolerance.clone()),
            1 if w.end() > Tick(1) => w.with_zero(Tick(1)),
            2 | 3 => {
                let first = w.signals().first().map(|decl| decl.path.clone());
                let points = first.and_then(|path| w.clone().with_points_of(path).ok());
                points.unwrap_or(w)
            }
            _ => w,
        }
    }

    proptest! {
        /// The tool shows exactly what the test shows, as a picture and in the terminal.
        #[test]
        fn the_tool_shows_the_same(
            (new, view) in arbitrary::recording_and_view(),
            (old, _) in pair(),
            table in any::<bool>(),
            several in any::<bool>(),
            how in 0..6_u8,
        ) {
            let [old, new] = [old, new].map(|w| measured(w, how));
            let view = if table {
                let table = Table::of(["sig0", "grp"])
                    .ruler("r", Edge::change("sig0"), Edge::change("sig2"))
                    .marker("m", Edge::change("grp.sig1"));
                View::of(table).title("t")
            } else {
                view
            };
            let view = if several {
                view.also("messages", SequenceDiagram::all()).also("curves", Plot::all())
            } else {
                view
            };
            // The test arranges what it reads like its own recording.
            let old = from_file(&old).arranged_like(&new);
            let d = diff(&old, &new);
            let text = write(&view, Some(&old), &new);
            let review = read(&text, Some(&from_file(&old)), &from_file(&new)).unwrap();
            let (theirs_old, theirs) = (review.old.unwrap(), review.new);
            prop_assert_eq!(document(&theirs, &review.view), document(&new, &view));
            let their_diff = diff(&theirs_old, &theirs);
            prop_assert_eq!(view.pictures().count(), review.view.pictures().count());
            let their_pictures = review.view.pictures();
            for ((name, view), (their_name, theirs_view)) in view.pictures().zip(their_pictures) {
                prop_assert_eq!(name, their_name);
                prop_assert_eq!(
                    document_diff(&theirs_old, &theirs, &their_diff, &theirs_view),
                    document_diff(&old, &new, &d, &view)
                );
            }
            let opts = TermOptions::default().color(true);
            prop_assert_eq!(
                terminal_diff(&theirs_old, &theirs, &their_diff, &review.view, &opts),
                terminal_diff(&old, &new, &d, &view, &opts)
            );
        }
    }

    proptest! {
        /// What `cargo wavesnap` shows of two recordings is what the test shows.
        #[test]
        fn a_pair_looks_the_same((a, b) in pair(), (_, view) in arbitrary::recording_and_view()) {
            let (a, b) = (arbitrary::with_registers(&a), arbitrary::with_registers(&b));
            let (common, gone) = b.common_with(&a);
            let b = common.arranged(a.signals(), a.fields());
            let view = view.comparing(["a|b <i>&\"'", "`*_ä→"], gone);
            let read = read_pair(&write_pair(&view, &a, &b, "a\tb.rs:1")).unwrap();
            prop_assert_eq!(read.source, "a\tb.rs:1");
            let show = |a: &Recording, b: &Recording, view: &View| {
                terminal_diff(a, b, &diff(a, b), view, &TermOptions::default().context(true))
            };
            prop_assert_eq!(show(&read.expected, &read.actual, &read.view), show(&a, &b, &view));
        }
    }
}
