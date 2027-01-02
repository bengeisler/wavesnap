//! What the bits of a number mean, see [`Register`].
//!
//! Only the number is recorded. Its parts are signals that a [`Recording`](crate::Recording) works out if someone asks for them by
//! their path. So they are in no list of signals, not in the file, and can't make a test fail.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

use crate::record::IntType;
use crate::recording::Trace;
use crate::signal::{Kind, SignalDecl, SignalPath};
use crate::time::Tick;
use crate::value::Value;

/// The highest bit that a number can have.
const HIGHEST: u32 = 127;

/// Says what the bits of a number mean, such as of a status word. You describe it once and say with [`Recorder::bits`] or
/// [`Field::bits`] which signal it is:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__register.svg"))]
///
/// ```
/// use std::time::Duration;
/// use wavesnap::{Edge, Plot, Recorder, Register, Timebase, View, assert_snapshot};
///
/// fn statusword() -> Register {
///     Register::new()
///         .bit(3, "fault")
///         .bit(10, "target_reached")
///         .states("state", [
///             (0x4F, 0x40, "Switch on disabled"),
///             (0x6F, 0x21, "Ready to switch on"),
///             (0x6F, 0x23, "Switched on"),
///             (0x6F, 0x27, "Operation enabled"),
///             (0x4F, 0x08, "Fault"),
///         ])
/// }
///
/// let mut rec = Recorder::new(Timebase::cycles(Duration::from_millis(1)));
/// let word = rec.int::<u16>("statusword");
/// rec.bits(word, &statusword());
/// for (t, value) in [(0, 0x0250), (20, 0x0231), (40, 0x0233), (60, 0x0237), (95, 0x0218)] {
///     rec.tick(t);
///     rec.set(word, value);
/// }
/// rec.tick(120);
///
/// let ready = Edge::becomes("statusword.state", "Ready to switch on");
/// let plot = Plot::of(["statusword", "statusword.state", "statusword.fault"])
///     .ruler("start", ready, Edge::becomes("statusword.state", "Operation enabled"));
/// assert_snapshot("register", &rec.finish(), &View::of(plot));
/// ```
///
/// Each part has a path like any other signal, such as `statusword.fault`. You can use it wherever you name a signal: in a plot, as
/// a column of a table, for a marker, or as the [trigger](crate::Recorder::trigger). If you don't name a part, it isn't shown.
///
/// Only the number itself is recorded and compared. So you can change the names without making a test fail, and if a bit without a
/// name differs, the test fails all the same. If the parts in a picture tell everything about a difference, the number isn't added:
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/diff__register.svg"))]
///
/// On the web page of `cargo wavesnap report`, you see all parts if you point at the number. It is shown in hexadecimal, unless
/// you choose another [`radix`](crate::View::radix).
///
/// Sometimes, a bit means something else in another mode. Then add it only in the tests with this mode:
/// `statusword().bit(12, "setpoint_ack")`.
///
/// [`Recorder::bits`]: crate::Recorder::bits
/// [`Field::bits`]: crate::record::Field::bits
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Register {
    // Each sample says it again, so a copy has to be cheap.
    parts: Arc<Vec<Part>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Part {
    pub(crate) name: Box<str>,
    pub(crate) what: What,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum What {
    Bit(u32),
    /// The first and the last bit.
    Field(u32, u32),
    States(Vec<State>),
}

/// The bits in `mask` have this `value`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct State {
    pub(crate) mask: u128,
    pub(crate) value: u128,
    pub(crate) name: Box<str>,
}

impl State {
    fn fits(&self, number: u128) -> bool {
        number & self.mask == self.value
    }
}

impl Register {
    /// A register of which nothing is known yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Names a bit. Bit 0 is the lowest. This part is a bool.
    ///
    /// # Panics
    /// If the name has other characters than letters, digits and `_`, or if it or the bit is there already. If the signal has
    /// fewer bits, the test panics as well.
    #[must_use]
    #[track_caller]
    pub fn bit(self, bit: u32, name: &str) -> Self {
        let other = (self.parts.iter()).find(|part| part.what == What::Bit(bit));
        if let Some(Part { name: other, .. }) = other {
            panic!("wavesnap: bit {bit} can't be `{name}`, it is `{other}` already");
        }
        self.with(name, What::Bit(bit))
    }

    /// Names several bits next to each other that are a number, such as a mode in the bits 8 and 9:
    ///
    /// ```
    /// use wavesnap::data::Value;
    /// use wavesnap::{Recorder, Register, Tick, Timebase};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let word = rec.int::<u16>("word");
    /// rec.bits(word, &Register::new().field(8..=9, "mode"));
    /// rec.set(word, 0x0237);
    ///
    /// let recording = rec.finish();
    /// let mode = recording.lookup("word.mode").unwrap();
    /// assert_eq!(recording.value_at(mode, Tick(0)), &Value::Int(2));
    /// ```
    ///
    /// The number is never negative. If its values have names, use [`states`](Self::states).
    ///
    /// # Panics
    /// If there are no bits, or as in [`bit`](Self::bit).
    #[must_use]
    #[track_caller]
    pub fn field(self, bits: RangeInclusive<u32>, name: &str) -> Self {
        let (first, last) = bits.into_inner();
        assert!(
            first <= last,
            "wavesnap: `{name}` has no bits, {first} is after {last}"
        );
        self.with(name, What::Field(first, last))
    }

    /// Names states that several bits have together. Each one is `(mask, value, name)`, and the register is in this state if
    /// `number & mask == value`. So the bits that aren't in the mask don't matter.
    ///
    /// This part is called `name`, and it is shown like an [enumeration](crate::Recorder::enumeration). If no state fits, you see
    /// the number instead of a name.
    ///
    /// # Panics
    /// If two states fit the same number, if a value has bits that aren't in its mask, if two states have the same name, or as in
    /// [`bit`](Self::bit).
    #[must_use]
    #[track_caller]
    pub fn states<N: IntType, S: AsRef<str>>(
        self,
        name: &str,
        states: impl IntoIterator<Item = (N, N, S)>,
    ) -> Self {
        let number = |number: N| {
            let number = u128::try_from(number.to_i128()).ok();
            number.unwrap_or_else(|| {
                panic!("wavesnap: the bits of `{name}` can't be a negative number")
            })
        };
        let mut all: Vec<State> = Vec::new();
        for (mask, value, state) in states {
            let new = State {
                mask: number(mask),
                value: number(value),
                name: state.as_ref().into(),
            };
            let State { mask, value, name } = &new;
            assert!(
                !name.is_empty() && !name.contains(char::is_control),
                "wavesnap: a state can't be called {name:?}"
            );
            assert!(
                value & !mask == 0,
                "wavesnap: `{name}` is never reached, {value:#x} has bits that aren't in the mask {mask:#x}"
            );
            for other in &all {
                assert!(
                    other.name != *name,
                    "wavesnap: there can't be two states `{name}`"
                );
                assert!(
                    (other.value ^ value) & other.mask & mask != 0,
                    "wavesnap: `{}` and `{name}` can't be told apart, as both fit {:#x}",
                    other.name,
                    other.value | value
                );
            }
            all.push(new);
        }
        assert!(!all.is_empty(), "wavesnap: `{name}` needs a state");
        self.with(name, What::States(all))
    }

    #[track_caller]
    fn with(mut self, name: &str, what: What) -> Self {
        if let Err(e) = self.add(name, what) {
            panic!("wavesnap: {e}");
        }
        self
    }

    pub(crate) fn add(&mut self, name: &str, what: What) -> Result<(), String> {
        let is_name = SignalPath::new(name).is_ok_and(|path| path.segments().count() == 1);
        if !is_name {
            return Err(format!(
                "{name:?} can't be the name of a part, as it can only have letters, digits and `_`"
            ));
        }
        if self.parts.iter().any(|part| *part.name == *name) {
            return Err(format!("there can't be two parts `{name}`"));
        }
        let part = Part {
            name: name.into(),
            what,
        };
        if part.highest() > HIGHEST {
            return Err(format!(
                "there is no bit {}, the highest one is {HIGHEST}",
                part.highest()
            ));
        }
        Arc::make_mut(&mut self.parts).push(part);
        Ok(())
    }

    pub(crate) fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// Checks that a test can say this about the signal.
    pub(crate) fn check(&self, decl: &SignalDecl) -> Result<(), String> {
        self.check_bits(decl)?;
        if decl.tolerance.is_zero() {
            Ok(())
        } else {
            Err(format!(
                "`{}` can't have a tolerance, as its bits have names",
                decl.path
            ))
        }
    }

    /// Checks that the signal has all bits.
    pub(crate) fn check_bits(&self, decl: &SignalDecl) -> Result<(), String> {
        let path = &decl.path;
        let Kind::Int { bits, .. } = decl.kind else {
            let kind = decl.kind.keyword();
            return Err(format!("only whole numbers have bits, `{path}` is {kind}"));
        };
        let highest = self.parts.iter().map(|part| (part.highest(), &part.name));
        match highest.max() {
            Some((highest, name)) if highest >= u32::from(bits) => Err(format!(
                "`{path}` has {bits} bits, so there is no bit {highest} for `{name}`"
            )),
            _ => Ok(()),
        }
    }

    /// Which bits of the `number` one knows from the parts with these names.
    pub(crate) fn known(&self, number: u128, is_shown: impl Fn(&str) -> bool) -> u128 {
        (self.parts.iter().filter(|part| is_shown(&part.name)))
            .fold(0, |known, part| known | part.known(number))
    }
}

/// So many bits from the lowest one on.
fn ones(count: u32) -> u128 {
    1_u128.checked_shl(count).map_or(u128::MAX, |one| one - 1)
}

impl Part {
    fn highest(&self) -> u32 {
        match &self.what {
            What::Bit(bit) | What::Field(_, bit) => *bit,
            What::States(states) => {
                let all = states.iter().fold(0, |all, state| all | state.mask);
                all.checked_ilog2().unwrap_or(0)
            }
        }
    }

    /// Which bits of the `number` it tells.
    fn known(&self, number: u128) -> u128 {
        match &self.what {
            What::Bit(bit) => 1 << bit,
            What::Field(first, last) => ones(last - first + 1) << first,
            What::States(states) => {
                let state = states.iter().find(|state| state.fits(number));
                // Without a state, the number itself is shown.
                state.map_or(u128::MAX, |state| state.mask)
            }
        }
    }

    /// This part of a `register` as a signal of its own.
    pub(crate) fn signal(
        &self,
        path: SignalPath,
        register: &SignalDecl,
        trace: &Trace,
    ) -> (SignalDecl, Trace) {
        let mut others = Others::default();
        let mut changes: Vec<(Tick, Value)> = Vec::new();
        for (tick, value) in trace.changes() {
            let value = bits(&register.kind, value).map_or(Value::Undefined, |number| {
                self.value(number, register, &mut others)
            });
            if changes.last().map_or(&Value::Undefined, |(_, last)| last) != &value {
                changes.push((*tick, value));
            }
        }
        let kind = match &self.what {
            What::Bit(_) => Kind::Bool,
            What::Field(first, last) => Kind::Int {
                signed: false,
                // As wide as the signal at most, so it fits.
                bits: u8::try_from(last - first + 1).unwrap_or(u8::MAX).min(127),
            },
            What::States(states) => {
                let names = states.iter().map(|state| state.name.clone());
                let variants = names.chain(others.names).collect();
                Kind::Enum { variants }
            }
        };
        (SignalDecl::new(path, kind), Trace::new(changes))
    }

    fn value(&self, number: u128, register: &SignalDecl, others: &mut Others) -> Value {
        match &self.what {
            What::Bit(bit) => Value::Bool(number >> bit & 1 == 1),
            What::Field(first, last) => {
                let part = number >> first & ones(last - first + 1);
                Value::Int(part.cast_signed())
            }
            What::States(states) => {
                let state = states.iter().position(|state| state.fits(number));
                let state =
                    state.unwrap_or_else(|| states.len() + others.position(number, register));
                Value::Enum(u32::try_from(state).expect("fewer states than changes"))
            }
        }
    }
}

/// The numbers that fit no state, in the order in which they come.
#[derive(Default)]
struct Others {
    names: Vec<Box<str>>,
    positions: HashMap<u128, usize>,
}

impl Others {
    fn position(&mut self, number: u128, register: &SignalDecl) -> usize {
        let names = &mut self.names;
        *self.positions.entry(number).or_insert_with(|| {
            let digits = hex_digits(&register.kind);
            names.push(format!("0x{number:0digits$x}").into());
            names.len() - 1
        })
    }
}

/// How many digits a register has in hexadecimal.
pub(crate) fn hex_digits(kind: &Kind) -> usize {
    match kind {
        Kind::Int { bits, .. } => usize::from(*bits).div_ceil(4),
        _ => 0,
    }
}

/// The bits of a whole number. A negative one is in two's complement.
pub(crate) fn bits(kind: &Kind, value: &Value) -> Option<u128> {
    match (kind, value) {
        (Kind::Int { bits, .. }, Value::Int(number)) => {
            Some(number.cast_unsigned() & ones((*bits).into()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::panic::catch_unwind;

    use super::*;
    use crate::format::Snapshot;
    use crate::render::{TermOptions, document, document_diff, terminal, terminal_diff};
    use crate::{
        Edge, Plot, Radix, Recorder, Recording, SequenceDiagram, Table, Timebase, View, diff,
    };

    fn statusword() -> Register {
        Register::new()
            .states(
                "state",
                [(0x6F, 0x27, "Operation enabled"), (0x4F, 0x08, "Fault")],
            )
            .bit(3, "fault")
            .field(8..=9, "mode")
    }

    /// The word is another one at every tick.
    fn recording(words: &[u16]) -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let word = rec.int::<u16>("word");
        rec.bits(word, &statusword());
        for (tick, value) in (0..).zip(words) {
            rec.tick(tick);
            rec.set(word, *value);
        }
        rec.finish()
    }

    fn values(w: &Recording, path: &str) -> Vec<(u64, String)> {
        let id = w.lookup(path).unwrap();
        let text = |value: &Value| match (value, &w.decl(id).kind) {
            (Value::Enum(i), Kind::Enum { variants }) => variants[*i as usize].to_string(),
            (Value::Int(i), _) => i.to_string(),
            (Value::Bool(on), _) => on.to_string(),
            _ => "x".to_owned(),
        };
        let changes = w.trace(id).changes().iter();
        changes.map(|(tick, v)| (tick.0, text(v))).collect()
    }

    fn message_of(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let panic = catch_unwind(f).unwrap_err();
        let text = panic.downcast_ref::<String>().cloned();
        text.unwrap_or_else(|| (*panic.downcast_ref::<&str>().unwrap()).to_owned())
    }

    #[test]
    fn parts_are_signals() {
        let w = recording(&[0x0237, 0x0637, 0x0208, 0x0003, 0x0303]);
        let of = |path| values(&w, path);
        let at = |tick: u64, text: &str| (tick, text.to_owned());
        // Nothing happens if other bits change. Without a state, one sees the number.
        assert_eq!(
            of("word.state"),
            [
                at(0, "Operation enabled"),
                at(2, "Fault"),
                at(3, "0x0003"),
                at(4, "0x0303")
            ]
        );
        assert_eq!(
            of("word.fault"),
            [at(0, "false"), at(2, "true"), at(3, "false")]
        );
        assert_eq!(of("word.mode"), [at(0, "2"), at(3, "0"), at(4, "3")]);
        // They aren't in the recording.
        assert_eq!(w.signals().len(), 1);
        assert!(w.lookup("word.nothing").is_none());
        assert!(w.lookup("word.state.x").is_none());
    }

    #[test]
    fn undefined_and_negative_numbers() {
        let mut rec = Recorder::new(Timebase::ticks());
        let word = rec.int::<i8>("word");
        rec.bits(word, &Register::new().bit(7, "high").field(0..=7, "all"));
        for (tick, value) in [(1, Some(-128_i8)), (2, None), (3, Some(-1))] {
            rec.tick(tick);
            match value {
                Some(value) => rec.set(word, value),
                None => rec.set_undefined(word),
            }
        }
        let w = rec.finish();
        let at = |tick: u64, text: &str| (tick, text.to_owned());
        assert_eq!(
            values(&w, "word.high"),
            [at(1, "true"), at(2, "x"), at(3, "true")]
        );
        assert_eq!(
            values(&w, "word.all"),
            [at(1, "128"), at(2, "x"), at(3, "255")]
        );
    }

    #[test]
    fn mistakes_in_a_register() {
        let of = |f: fn() -> Register| message_of(move || drop(f()));
        for (register, expected) in [
            (
                (|| Register::new().bit(3, "a").bit(3, "b")) as fn() -> Register,
                "wavesnap: bit 3 can't be `b`, it is `a` already",
            ),
            (
                || Register::new().bit(3, "a").field(0..=1, "a"),
                "wavesnap: there can't be two parts `a`",
            ),
            (
                || Register::new().bit(3, "a b"),
                "wavesnap: \"a b\" can't be the name of a part, as it can only have letters, digits and `_`",
            ),
            (
                || Register::new().bit(3, "a.b"),
                "wavesnap: \"a.b\" can't be the name of a part, as it can only have letters, digits and `_`",
            ),
            (
                || Register::new().bit(128, "a"),
                "wavesnap: there is no bit 128, the highest one is 127",
            ),
            (
                #[allow(clippy::reversed_empty_ranges, reason = "that's the mistake")]
                || Register::new().field(3..=2, "a"),
                "wavesnap: `a` has no bits, 3 is after 2",
            ),
            (
                || Register::new().states("s", [(0x6, 0x8, "On")]),
                "wavesnap: `On` is never reached, 0x8 has bits that aren't in the mask 0x6",
            ),
            (
                || Register::new().states("s", [(0x1, 0x1, "On"), (0x2, 0x2, "Run")]),
                "wavesnap: `On` and `Run` can't be told apart, as both fit 0x3",
            ),
            (
                || Register::new().states("s", [(0x1, 0x1, "On"), (0x1, 0x0, "On")]),
                "wavesnap: there can't be two states `On`",
            ),
            (
                || Register::new().states("s", [(-1, 0, "On")]),
                "wavesnap: the bits of `s` can't be a negative number",
            ),
            (
                || Register::new().states::<u8, &str>("s", []),
                "wavesnap: `s` needs a state",
            ),
        ] {
            assert_eq!(of(register), expected);
        }
    }

    #[test]
    fn it_has_to_fit_the_signal() {
        let record =
            |f: fn(&mut Recorder)| message_of(move || f(&mut Recorder::new(Timebase::ticks())));
        let text = record(|rec| {
            let word = rec.int::<u8>("word");
            rec.bits(word, &statusword());
        });
        assert!(
            text.contains("`word` has 8 bits, so there is no bit 9 for `mode`"),
            "{text}"
        );
        for text in [
            record(|rec| {
                let word = rec.int::<u16>("word");
                rec.tolerance(word, 1);
                rec.bits(word, &statusword());
            }),
            record(|rec| {
                let word = rec.int::<u16>("word");
                rec.bits(word, &statusword());
                rec.tolerance(word, 1);
            }),
        ] {
            assert!(
                text.contains("`word` can't have a tolerance, as its bits have names"),
                "{text}"
            );
        }
        let field = message_of(|| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.sample_with("a", &1.5_f64, |s, x| {
                s.field("x", *x).prec(1).bits(&statusword());
            });
        });
        assert!(
            field.contains("only whole numbers have bits, `a.x` is real"),
            "{field}"
        );
    }

    #[test]
    fn names_are_not_compared() {
        let named = recording(&[0x0237, 0x0208]);
        let mut rec = Recorder::new(Timebase::ticks());
        let word = rec.int::<u16>("word");
        for (tick, value) in [(0, 0x0237), (1, 0x0208)] {
            rec.tick(tick);
            rec.set(word, value);
        }
        let other = rec.finish();
        assert!(diff(&named, &other).is_empty());
        let file = |w: &Recording| Snapshot::new(w.clone()).to_string();
        assert_eq!(file(&named), file(&other));
        // The accepted recording has no names, as it is from a file. So it gets those of the new one.
        let new = recording(&[0x0237, 0x0237]);
        let view = View::of(Table::of(["word.state"]));
        let opts = TermOptions::default();
        let text = terminal_diff(&other, &new, &diff(&other, &new), &view, &opts);
        assert!(text.contains("Fault"), "{text}");
    }

    #[test]
    fn events_of_parts() {
        let w = recording(&[0x0237, 0x0637, 0x0208, 0x0237]);
        let text = |edge: Edge| {
            let view = View::of(Table::of(["word.state"]).marker("here", edge));
            let check = view
                .check(&w)
                .map(|()| terminal(&w, &view, &TermOptions::default()));
            check.map(|text| {
                let row = text.lines().find(|line| line.contains("here"));
                row.map_or(0, |row| {
                    row.trim_start()
                        .chars()
                        .next()
                        .unwrap()
                        .to_digit(10)
                        .unwrap()
                })
            })
        };
        assert_eq!(text(Edge::rise("word.fault")), Ok(2));
        assert_eq!(text(Edge::fall("word.fault")), Ok(3));
        assert_eq!(text(Edge::becomes("word.state", "Fault")), Ok(2));
        assert_eq!(
            text(Edge::becomes("word.state", "Falt")),
            Err("`here`: `word.state` has no state `Falt`".to_owned())
        );
        assert!(text(Edge::rise("word.falt")).is_err());
    }

    #[test]
    fn a_part_as_trigger() {
        let mut rec = Recorder::new(Timebase::ticks());
        let word = rec.int::<u16>("word");
        rec.bits(word, &statusword());
        rec.trigger(Edge::rise("word.fault")).before(1);
        for (tick, value) in [(0, 0x0237), (5, 0x0208), (7, 0x0237)] {
            rec.tick(tick);
            rec.set(word, value);
        }
        let w = rec.finish();
        let at = |tick: u64, text: &str| (tick, text.to_owned());
        assert_eq!(
            values(&w, "word.state"),
            [
                at(0, "Operation enabled"),
                at(1, "Fault"),
                at(3, "Operation enabled")
            ]
        );
    }

    #[test]
    fn hexadecimal_unless_one_chooses() {
        let w = recording(&[0x0237]);
        let text = |view: &View| {
            let text = terminal(&w, view, &TermOptions::default());
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let view = View::of(Table::of(["word", "word.mode"]));
        assert!(text(&view).contains("0x0237 2"), "{}", text(&view));
        let view = view
            .radix("word", Radix::Dec)
            .radix("word.mode", Radix::Bin);
        assert!(text(&view).contains("567 0b10"), "{}", text(&view));
    }

    /// A picture with parts also has the number, but only if they don't tell the difference.
    #[test]
    fn what_the_parts_tell() {
        let has_number = |old, new| {
            let (old, new) = (recording(&[old]), recording(&[new]));
            let view = View::of(Plot::of(["word.state", "word.mode"]));
            let svg = document_diff(&old, &new, &diff(&old, &new), &view).text;
            svg.contains(">word<") || svg.contains("picture: word<")
        };
        assert!(!has_number(0x0237, 0x0337));
        // Both states are about the bits 0 to 3 and 6.
        assert!(!has_number(0x0228, 0x0227));
        assert!(has_number(0x0237, 0x0637), "no part has bit 10");
        assert!(has_number(0x0237, 0x0218), "`Fault` doesn't tell bit 5");
    }

    /// Each state is next to the one of the same field.
    #[test]
    fn states_below_messages() {
        let record = |words: [u16; 2]| {
            let mut rec = Recorder::new(Timebase::ticks());
            rec.message_with("drive", "plc", "pdo", &words, |s, [a, b]| {
                s.field("a", *a).bits(&statusword());
                s.field("b", *b).bits(&statusword());
            });
            rec.finish()
        };
        let sequence = SequenceDiagram::all();
        let view = View::of(
            (sequence.clone())
                .explain_states("pdo.a.state")
                .explain_states("pdo.b.state"),
        );
        let (old, new) = (record([0x0027, 0x0008]), record([0x0008, 0x0027]));
        let d = diff(&old, &new);
        let text = terminal_diff(&old, &new, &d, &view, &TermOptions::default());
        assert!(text.contains("Operation enabled → Fault"), "{text}");
        assert!(text.contains("Fault → Operation enabled"), "{text}");
        assert!(document(&new, &view).text.contains(">Fault<"));

        let error = |field| View::of(sequence.clone().explain_states(field)).check(&new);
        assert_eq!(
            error("pdo.a"),
            Err("only an enum has states to explain, `pdo.a` is int".to_owned())
        );
        assert_eq!(
            error("pdo.x"),
            Err("there is no field `pdo.x` in a message".to_owned())
        );
    }
}
