//! Edges of signals, and the markers and rulers of a [`Plot`](crate::Plot) attached to them.
//!
//! A view names edges, not ticks, so markers and rulers always match the recording. An [`Edge`] is
//! looked up in a recording when that is drawn ([`resolve`]).

use std::fmt;
use std::ops::Range;

use crate::record::sample::{duration_unit, nanos_per};
use crate::recording::Recording;
use crate::signal::{Kind, SignalId};
use crate::time::Tick;
use crate::value::{Value, value_from_text};

/// A moment at which a signal changes in a certain way. [`Plot::marker`](crate::Plot::marker) and
/// [`Plot::ruler`](crate::Plot::ruler) use it to find the places in a recording, and a
/// [trigger](crate::Recorder::trigger) to find its start.
///
#[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__edge.svg"))]
///
/// ```
/// use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot};
///
/// let mut rec = Recorder::new(Timebase::ticks());
/// let (on, level) = (rec.bool("on"), rec.int::<u8>("level"));
/// let mode = rec.enumeration("mode", ["Manual", "Automatic"]);
/// for t in 0..40 {
///     rec.tick(t);
///     rec.set(on, (5..30).contains(&t));
///     rec.set(level, if t < 30 { 2 * t as u8 } else { 120 - 2 * t as u8 });
///     rec.set(mode, if t < 15 { "Manual" } else { "Automatic" });
/// }
///
/// let plot = Plot::all()
///     .marker("rise", Edge::rise("on"))
///     .marker("fall", Edge::fall("on"))
///     .marker("above 45", Edge::above("level", 45))
///     .marker("below 45", Edge::below("level", 45))
///     .marker("becomes", Edge::becomes("mode", "Automatic"));
/// assert_snapshot("edge", &rec.finish(), &View::of(plot));
/// ```
///
/// If this happens several times, each time counts. The first value of a signal isn't a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    path: String,
    on: Condition,
}

/// What has to happen. [`Becomes`](Condition::Becomes) holds the value as text until the signal's
/// kind is known.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Condition {
    Rise,
    Fall,
    Change,
    Becomes(String),
    Above(String),
    Below(String),
    Defined,
    Undefined,
    /// These bits become this value, which has no others.
    Bits {
        mask: u64,
        value: u64,
    },
}

impl Edge {
    /// A bool turns on.
    #[must_use]
    pub fn rise(path: &str) -> Self {
        Self::new(path, Condition::Rise)
    }

    /// A bool turns off.
    #[must_use]
    pub fn fall(path: &str) -> Self {
        Self::new(path, Condition::Fall)
    }

    /// A signal changes, no matter how.
    #[must_use]
    pub fn change(path: &str) -> Self {
        Self::new(path, Condition::Change)
    }

    /// A signal changes to exactly this value: a bool, a number, the name of a state, or a text.
    ///
    /// ```
    /// use wavesnap::{Edge, Plot};
    ///
    /// let plot = Plot::all()
    ///     .marker("started", Edge::becomes("state", "Running"))
    ///     .marker("half full", Edge::becomes("level", 0.5));
    /// ```
    ///
    /// The value can't have more decimal places than the signal. If you sample a [`Duration`](std::time::Duration) without a
    /// unit, wavesnap chooses one. Look it up in the `.wave` file, and give the value in that unit.
    #[must_use]
    pub fn becomes(path: &str, value: impl fmt::Display) -> Self {
        Self::new(path, Condition::Becomes(value.to_string()))
    }

    /// A number becomes greater than `limit`.
    ///
    /// A noisy signal can cross a limit many times. In this case, let the ruler end at a lower limit than where it starts. It
    /// then begins once at 83 and goes on until the value is below 79:
    ///
    /// ```
    /// use wavesnap::{Edge, Plot};
    ///
    /// let plot = Plot::all().ruler("too hot", Edge::above("temp", 83.0), Edge::below("temp", 79.0));
    /// ```
    ///
    /// `limit` can't have more decimal places than the signal.
    #[must_use]
    pub fn above(path: &str, limit: impl fmt::Display) -> Self {
        Self::new(path, Condition::Above(limit.to_string()))
    }

    /// A number becomes less than `limit`, see [`above`](Self::above).
    #[must_use]
    pub fn below(path: &str, limit: impl fmt::Display) -> Self {
        Self::new(path, Condition::Below(limit.to_string()))
    }

    /// A signal that had no value gets one, for example the position of an axis when it has found its zero.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__defined.svg"))]
    ///
    /// ```
    /// use wavesnap::{Edge, Plot, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let (homing, position) = (rec.bool("homing"), rec.real("position", 1));
    /// for t in 0..60_u32 {
    ///     rec.tick(t.into());
    ///     rec.set(homing, (10..35).contains(&t));
    ///     // Nobody knows it before.
    ///     if t >= 35 {
    ///         rec.set(position, f64::from(t - 35));
    ///     }
    /// }
    ///
    /// let plot = Plot::all().ruler("until homed", Edge::rise("homing"), Edge::defined("position"));
    /// assert_snapshot("defined", &rec.finish(), &View::of(plot));
    /// ```
    ///
    /// All other events need a value before and after them. So the first value of a signal isn't a [`change`](Self::change), and
    /// it doesn't [become](Self::becomes) anything, because nobody knows how it was before.
    #[must_use]
    pub fn defined(path: &str) -> Self {
        Self::new(path, Condition::Defined)
    }

    /// A signal loses its value, for example as its sensor is broken. See [`defined`](Self::defined), and
    /// [`set_undefined`](crate::Recorder::set_undefined).
    #[must_use]
    pub fn undefined(path: &str) -> Self {
        Self::new(path, Condition::Undefined)
    }

    /// A bit of a whole number turns on, for example the one in a controlword that resets a fault. Bit 0 is the lowest.
    ///
    #[cfg_attr(all(doc, not(doctest)), doc = include_str!("snapshots/doc__bits.svg"))]
    ///
    /// ```
    /// use wavesnap::{Edge, Plot, Radix, Recorder, Timebase, View, assert_snapshot};
    ///
    /// let mut rec = Recorder::new(Timebase::ticks());
    /// let (control, status) = (rec.int::<u16>("controlword"), rec.int::<u16>("statusword"));
    /// let words = [(0x0000, 0x0218), (0x0080, 0x0218), (0x0080, 0x0250), (0x0006, 0x0250), (0x0006, 0x0231)];
    /// for (i, (c, s)) in (0..).zip(words) {
    ///     rec.tick(i * 8);
    ///     rec.set(control, c);
    ///     rec.set(status, s);
    /// }
    /// rec.tick(40);
    ///
    /// // `Ready to switch on` is 01 0001 in the bits 0 to 3, 5 and 6, whatever the others are.
    /// let ready = Edge::bits_become("statusword", 0x006F, 0x0021);
    /// let plot = Plot::all()
    ///     .marker("reset", Edge::bit_rise("controlword", 7))
    ///     .ruler("until ready", Edge::bit_rise("controlword", 7), ready);
    /// let view = View::of(plot).radix("controlword", Radix::Hex).radix("statusword", Radix::Hex);
    /// assert_snapshot("bits", &rec.finish(), &view);
    /// ```
    ///
    /// # Panics
    /// If `bit` is greater than 63. If the signal has fewer bits, the test panics as well.
    #[must_use]
    #[track_caller]
    pub fn bit_rise(path: &str, bit: u32) -> Self {
        let mask = bit_mask(bit);
        Self::new(path, Condition::Bits { mask, value: mask })
    }

    /// A bit of a whole number turns off, see [`bit_rise`](Self::bit_rise).
    ///
    /// # Panics
    /// If `bit` is greater than 63. If the signal has fewer bits, the test panics as well.
    #[must_use]
    #[track_caller]
    pub fn bit_fall(path: &str, bit: u32) -> Self {
        let mask = bit_mask(bit);
        Self::new(path, Condition::Bits { mask, value: 0 })
    }

    /// The bits in `mask` become `value`, and all others don't matter: `number & mask == value`. See the example of
    /// [`bit_rise`](Self::bit_rise).
    ///
    /// It only counts if they weren't like this before. So nothing happens if other bits change.
    ///
    /// # Panics
    /// If `mask` is 0, or if `value` has bits that aren't in `mask`, because then it could never happen.
    #[must_use]
    #[track_caller]
    pub fn bits_become(path: &str, mask: u64, value: u64) -> Self {
        assert!(
            mask != 0,
            "wavesnap: the mask for `{path}` is 0, so there are no bits"
        );
        assert!(
            value & !mask == 0,
            "wavesnap: {value:#x} has bits that aren't in the mask {mask:#x} for `{path}`"
        );
        Self::new(path, Condition::Bits { mask, value })
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// As fields of a [review file](crate::review).
    pub(crate) fn fields(&self) -> [String; 3] {
        let (on, value) = match &self.on {
            Condition::Rise => ("rise", String::new()),
            Condition::Fall => ("fall", String::new()),
            Condition::Change => ("change", String::new()),
            Condition::Becomes(value) => ("becomes", value.clone()),
            Condition::Above(limit) => ("above", limit.clone()),
            Condition::Below(limit) => ("below", limit.clone()),
            Condition::Defined => ("defined", String::new()),
            Condition::Undefined => ("undefined", String::new()),
            Condition::Bits { mask, value } => ("bits", format!("{mask} {value}")),
        };
        [on.to_owned(), self.path.clone(), value]
    }

    pub(crate) fn from_fields([on, path, value]: [&str; 3]) -> Option<Self> {
        Some(match on {
            "rise" => Self::rise(path),
            "fall" => Self::fall(path),
            "change" => Self::change(path),
            "becomes" => Self::becomes(path, value),
            "above" => Self::above(path, value),
            "below" => Self::below(path, value),
            "defined" => Self::defined(path),
            "undefined" => Self::undefined(path),
            "bits" => {
                let (mask, value) = value.split_once(' ')?;
                let (mask, value) = (mask.parse().ok()?, value.parse().ok()?);
                Self::new(path, Condition::Bits { mask, value })
            }
            _ => return None,
        })
    }

    fn new(path: &str, on: Condition) -> Self {
        Self {
            path: path.to_owned(),
            on,
        }
    }
}

impl fmt::Display for Edge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.on {
            Condition::Rise => write!(f, "{}:rise", self.path),
            Condition::Fall => write!(f, "{}:fall", self.path),
            Condition::Change => write!(f, "{}:change", self.path),
            Condition::Becomes(value) => write!(f, "{}={value}", self.path),
            Condition::Above(limit) => write!(f, "{}>{limit}", self.path),
            Condition::Below(limit) => write!(f, "{}<{limit}", self.path),
            Condition::Defined => write!(f, "{}:defined", self.path),
            Condition::Undefined => write!(f, "{}:undefined", self.path),
            Condition::Bits { mask, value } => write!(f, "{}&{mask:#x}={value:#x}", self.path),
        }
    }
}

#[track_caller]
pub(crate) fn bit_mask(bit: u32) -> u64 {
    1_u64
        .checked_shl(bit)
        .unwrap_or_else(|| panic!("wavesnap: there is no bit {bit}, the highest one is 63"))
}

/// An [`Edge`] looked up in a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Trigger {
    id: SignalId,
    on: On,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum On {
    Rise,
    Fall,
    Change,
    Defined,
    Undefined,
    Becomes(Value),
    Above(i128),
    Below(i128),
    Bits {
        mask: i128,
        value: i128,
    },
    /// The signal never has this value.
    Never,
}

/// A marker or ruler of a plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Annotation {
    pub(crate) label: Box<str>,
    pub(crate) kind: AnnotationKind,
    /// The signal in which a ruler counts, if it isn't the time.
    pub(crate) unit: Option<Box<str>>,
}

impl Annotation {
    pub(crate) fn new(label: Box<str>, kind: AnnotationKind) -> Self {
        let unit = None;
        Self { label, kind, unit }
    }

    pub(crate) fn in_unit(self, signal: &str) -> Self {
        let unit = Some(signal.into());
        Self { unit, ..self }
    }

    /// Where it occurs in `w`. `None` if there are no such signals. `name_of`: how to call a signal.
    pub(crate) fn stretches(
        &self,
        w: &Recording,
        name_of: impl Fn(&str) -> String,
    ) -> Option<Vec<Stretch>> {
        let mut all = match &self.kind {
            AnnotationKind::Marker(at) => {
                let ticks = occurrences(w, &resolve(w, at).ok()?).into_iter();
                ticks.map(Stretch::point).collect()
            }
            AnnotationKind::Ruler(from, to) => {
                measure(w, &resolve(w, from).ok()?, &resolve(w, to).ok()?)
            }
        };
        if let Some(signal) = &self.unit {
            for stretch in all.iter_mut().filter(|stretch| stretch.is_whole()) {
                let nanos = time_at(w, signal, stretch.ticks.end);
                let name = name_of(signal).into();
                stretch.unit = nanos.map(|nanos| LengthUnit { name, nanos });
            }
        }
        Some(all)
    }
}

/// The time that `signal` says at a tick, in nanoseconds.
fn time_at(w: &Recording, signal: &str, tick: Tick) -> Option<i128> {
    let id = w.lookup(signal)?;
    let decl = w.decl(id);
    let scale = 10_i128.pow(decl.kind.decimals()?.into());
    let nanos =
        number(w.value_at(id, tick))?.checked_mul(nanos_per(decl.unit.as_deref()?)?.into())?;
    Some(nanos / scale)
}

/// Whether a ruler can count in `signal`, or why not.
pub(crate) fn check_unit(w: &Recording, signal: &str) -> Result<(), String> {
    let id = w
        .lookup(signal)
        .ok_or_else(|| format!("there is no signal `{signal}`"))?;
    let decl = w.decl(id);
    if decl.kind.decimals().is_none() {
        let kind = decl.kind.keyword();
        return Err(format!(
            "a ruler needs an int or real signal to count in, `{signal}` is {kind}"
        ));
    }
    if decl.unit.as_deref().and_then(nanos_per).is_none() {
        return Err(format!(
            "a ruler can only count in a time, so `{signal}` needs the unit s, ms, us or ns"
        ));
    }
    if w.over().is_some() || w.timebase().period.is_none() {
        return Err(format!(
            "a ruler can't count in `{signal}`, because the recording doesn't say how long a tick is"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AnnotationKind {
    /// A labelled line at every occurrence.
    Marker(Edge),
    /// The distance from each occurrence of the first edge to the next one of the second.
    Ruler(Edge, Edge),
}

/// Looks up `edge` in `w`, or says why it doesn't fit: there is no such signal, or it has another
/// kind.
pub(crate) fn resolve(w: &Recording, edge: &Edge) -> Result<Trigger, String> {
    let id = w
        .lookup(&edge.path)
        .ok_or_else(|| format!("there is no signal `{}`", edge.path))?;
    let kind = &w.decl(id).kind;
    let value = |kind: &Kind, text: &str| match value_from_text(kind, text) {
        Some(value) => match value.check_fits(kind) {
            Ok(()) => Ok(Some(value)),
            Err(e) => Err(format!("signal `{}`: {e}", edge.path)),
        },
        None if matches!(kind, Kind::Enum { .. }) => Ok(None),
        None => Err(format!(
            "`{text}` is not a value of `{}`, which is {}",
            edge.path,
            kind.keyword()
        )),
    };
    let on = match &edge.on {
        Condition::Rise | Condition::Fall if *kind != Kind::Bool => {
            return Err(format!(
                "rise and fall need a bool signal, `{}` is {}",
                edge.path,
                kind.keyword()
            ));
        }
        Condition::Rise => On::Rise,
        Condition::Fall => On::Fall,
        Condition::Change => On::Change,
        Condition::Defined => On::Defined,
        Condition::Undefined => On::Undefined,
        Condition::Becomes(text) => match value(kind, text)? {
            Some(value) => On::Becomes(value),
            // Labels are known only once they have occurred.
            None => On::Never,
        },
        Condition::Bits { mask, value } => {
            let Kind::Int { bits, .. } = kind else {
                return Err(format!(
                    "only an int signal has bits, `{}` is {}",
                    edge.path,
                    kind.keyword()
                ));
            };
            let highest = 63 - mask.leading_zeros().min(63);
            if highest >= u32::from(*bits) {
                return Err(format!(
                    "`{}` has {bits} bits, so there is no bit {highest}",
                    edge.path
                ));
            }
            On::Bits {
                mask: (*mask).into(),
                value: (*value).into(),
            }
        }
        Condition::Above(text) | Condition::Below(text) => {
            let limit = value(kind, text)?.as_ref().and_then(number);
            match (limit, &edge.on) {
                (Some(limit), Condition::Above(_)) => On::Above(limit),
                (Some(limit), _) => On::Below(limit),
                (None, _) => {
                    return Err(format!(
                        "above and below need an int or real signal, `{}` is {}",
                        edge.path,
                        kind.keyword()
                    ));
                }
            }
        }
    };
    Ok(Trigger { id, on })
}

/// The messages with a field, such as `open.position`, that is as `edge` says, by their positions.
pub(crate) fn messages_with(w: &Recording, edge: &Edge) -> Result<Vec<usize>, String> {
    let field = edge.path();
    let none = || format!("there is no field `{field}` in a message");
    let fields = w.fields_recording().ok_or_else(none)?;
    fields.lookup(field).ok_or_else(none)?;
    let wanted = resolve(fields, edge)?;
    let has_it = |i: &usize| {
        let of_message = w.message_fields(*i);
        (of_message.iter())
            .any(|(decl, value)| decl.path.as_str() == field && wanted.is_met_by(value))
    };
    Ok((0..w.messages().len()).filter(has_it).collect())
}

/// An int or real in units of its last decimal.
fn number(value: &Value) -> Option<i128> {
    match value {
        Value::Int(i) => Some(*i),
        Value::Real(units) => Some(i128::from(*units)),
        _ => None,
    }
}

impl Trigger {
    /// Whether a signal that has always had this value could have got it by this edge.
    fn is_met_by(&self, value: &Value) -> bool {
        match &self.on {
            On::Rise => *value == Value::Bool(true),
            On::Fall => *value == Value::Bool(false),
            On::Becomes(target) => value == target,
            On::Above(limit) => number(value).is_some_and(|x| x > *limit),
            On::Below(limit) => number(value).is_some_and(|x| x < *limit),
            // A negative number has the same bits as in the register.
            On::Bits {
                mask,
                value: wanted,
            } => {
                matches!(value, Value::Int(i) if i & mask == *wanted)
            }
            On::Defined => !value.is_undefined(),
            On::Undefined => value.is_undefined(),
            On::Change | On::Never => false,
        }
    }
}

/// Where `trigger` occurs in `w`.
pub(crate) fn occurrences(w: &Recording, trigger: &Trigger) -> Vec<Tick> {
    let changes = w.trace(trigger.id).changes();
    changes
        .iter()
        .enumerate()
        .filter(|&(i, (tick, value))| {
            let before = match i.checked_sub(1) {
                Some(j) => &changes[j].1,
                // It had no value until then.
                None if *tick > Tick(0) => &Value::Undefined,
                None => return false,
            };
            let is_edge = matches!(trigger.on, On::Defined | On::Undefined)
                || !before.is_undefined() && !value.is_undefined();
            // Every change is to another value, but not always to the other side of a limit, or to other bits.
            let is_new = matches!(trigger.on, On::Change) || !trigger.is_met_by(before);
            is_edge && is_new && (trigger.on == On::Change || trigger.is_met_by(value))
        })
        .map(|(_, (tick, _))| *tick)
        .collect()
}

/// For which part of the way from the tick before to `tick` the trigger hasn't occurred yet, if the signal changes steadily.
#[allow(clippy::cast_precision_loss, reason = "a part of a way")]
pub(crate) fn crossing(w: &Recording, trigger: &Trigger, tick: Tick) -> f64 {
    let (On::Above(limit) | On::Below(limit)) = trigger.on else {
        return 1.0;
    };
    let before = tick
        .0
        .checked_sub(1)
        .map(|before| w.value_at(trigger.id, Tick(before)));
    let (Some(Value::Real(a)), Value::Real(b)) = (before, w.value_at(trigger.id, tick)) else {
        return 1.0;
    };
    let (a, b) = (*a as f64, *b as f64);
    if w.decl(trigger.id).steady == Some(false) || a.total_cmp(&b).is_eq() {
        return 1.0;
    }
    ((limit as f64 - a) / (b - a)).clamp(0.0, 1.0)
}

/// One measurement of a ruler, or an occurrence of a marker, which has no length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stretch {
    pub(crate) ticks: Range<Tick>,
    /// Whether it starts there. If not, it was already so when the recording began.
    pub(crate) starts: bool,
    /// Whether it ends there. If not, the recording ended first.
    pub(crate) ends: bool,
    /// What its length is counted in, if it isn't the time.
    pub(crate) unit: Option<LengthUnit>,
}

/// A time with a name, such as the preset time of a timer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LengthUnit {
    name: Box<str>,
    nanos: i128,
}

impl LengthUnit {
    /// A length of so many nanoseconds: `pt`, or `pt + 10 ms`.
    pub(crate) fn length(&self, nanos: i128) -> Option<String> {
        let rest = i64::try_from(nanos.checked_sub(self.nanos)?).ok()?;
        let sign = match rest {
            0 => return Some(self.name.to_string()),
            1.. => '+',
            _ => '-',
        };
        let (unit, scale) = duration_unit([rest]);
        let amount = rest.unsigned_abs() / scale.unsigned_abs();
        Some(format!("{} {sign} {amount} {unit}", self.name))
    }
}

impl Stretch {
    pub(crate) fn point(tick: Tick) -> Self {
        Self {
            ticks: tick..tick,
            starts: true,
            ends: true,
            unit: None,
        }
    }

    /// Whether another recording has the same one. An older one may not know the unit yet.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        let units = self.unit.as_ref().zip(other.unit.as_ref());
        (&self.ticks, self.starts, self.ends) == (&other.ticks, other.starts, other.ends)
            && units.is_none_or(|(a, b)| a == b)
    }

    pub(crate) fn is_whole(&self) -> bool {
        self.starts && self.ends
    }
}

/// A ruler's measurements: from each occurrence of `from` to the first occurrence of `to` at or after it.
///
/// - If both are of the same signal, it ends at a later change than the one it starts with. It can then also
///   start with the recording.
/// - If `from` occurs again before `to`, it starts there instead, except if `from` is a limit: between two
///   limits, only the first time counts.
/// - The last one is still open at the end of the recording if `to` doesn't occur, unless it is already so when
///   it starts, and except for a period, where `from` and `to` are the same.
pub(crate) fn measure(w: &Recording, from: &Trigger, to: &Trigger) -> Vec<Stretch> {
    let is_period = from == to;
    let one_signal = from.id == to.id;
    let is_limit = matches!(from.on, On::Above(_) | On::Below(_));
    let first = w.trace(from.id).changes().first();
    let is_unknown = from.on == On::Undefined && first.is_none_or(|(tick, _)| *tick > Tick(0));
    let unknown = (Tick(0), Value::Undefined);
    let at_first = (if is_unknown { Some(&unknown) } else { first })
        .filter(|(_, value)| one_signal && !is_period && from.is_met_by(value));
    let mut starts: Vec<(Tick, bool)> = at_first
        .map(|(tick, _)| (*tick, false))
        .into_iter()
        .collect();
    starts.extend(occurrences(w, from).into_iter().map(|tick| (tick, true)));
    let ends = occurrences(w, to);
    let mut out: Vec<Stretch> = Vec::new();
    for (i, &(start, has_start)) in starts.iter().enumerate() {
        if is_limit
            && out
                .last()
                .is_some_and(|last| !last.ends || start < last.ticks.end)
        {
            continue;
        }
        let next = (starts.get(i + 1))
            .filter(|_| !is_limit)
            .map(|(tick, _)| *tick);
        let before = |&end: &Tick| {
            if one_signal {
                end <= start
            } else {
                end < start
            }
        };
        let end = (ends.get(ends.partition_point(before)).copied())
            .filter(|&end| next.is_none_or(|next| end < next || (one_signal && end == next)));
        // It doesn't wait for what is already so.
        let is_waiting = || !to.is_met_by(w.value_at(to.id, start));
        if end.is_none() && (next.is_some() || is_period || !is_waiting()) {
            continue;
        }
        out.push(Stretch {
            ticks: start..end.unwrap_or(w.end()),
            starts: has_start,
            ends: end.is_some(),
            unit: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Recorder, Timebase};

    /// `on` is 0 1 1 0 1 0 0 1 (ticks 0..8), `n` counts 0 1 2 0 1 2 0 1.
    fn recording() -> Recording {
        let mut rec = Recorder::new(Timebase::ticks());
        let on = rec.bool("on");
        let n = rec.int::<u8>("n");
        for (t, (b, v)) in [
            (0, 0),
            (1, 1),
            (1, 2),
            (0, 0),
            (1, 1),
            (0, 2),
            (0, 0),
            (1, 1),
        ]
        .into_iter()
        .enumerate()
        {
            rec.tick(t as u64);
            rec.set(on, b == 1);
            rec.set(n, v);
        }
        rec.finish()
    }

    fn ticks(ts: &[u64]) -> Vec<Tick> {
        ts.iter().map(|&t| Tick(t)).collect()
    }

    #[test]
    fn values_that_nobody_knows() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (x, ready) = (rec.int::<u8>("x"), rec.bool("ready"));
        for (t, value) in (0..).zip([None, None, Some(1), Some(2), None, Some(2)]) {
            rec.tick(t);
            rec.set(ready, t > 0);
            match value {
                Some(value) => rec.set(x, value),
                None => rec.set_undefined(x),
            }
        }
        let w = rec.finish();
        let trigger = |edge: Edge| resolve(&w, &edge).unwrap();
        let at = |edge: Edge| occurrences(&w, &trigger(edge));
        assert_eq!(at(Edge::defined("x")), ticks(&[2, 5]));
        assert_eq!(at(Edge::undefined("x")), ticks(&[4]));
        // Nobody knows what it was before.
        assert_eq!(at(Edge::change("x")), ticks(&[3]));
        assert_eq!(at(Edge::becomes("x", 2)), ticks(&[3]));
        // `ready` always has a value.
        assert_eq!(at(Edge::defined("ready")), []);
        let measured = measure(
            &w,
            &trigger(Edge::undefined("x")),
            &trigger(Edge::defined("x")),
        );
        let ticks: Vec<_> = measured
            .iter()
            .map(|m| (m.ticks.clone(), m.starts))
            .collect();
        // It was unknown from the beginning.
        assert_eq!(ticks, [(Tick(0)..Tick(2), false), (Tick(4)..Tick(5), true)]);
        for edge in [Edge::defined("x"), Edge::undefined("x")] {
            let fields = edge.fields();
            let fields = [&*fields[0], &*fields[1], &*fields[2]];
            assert_eq!(Edge::from_fields(fields), Some(edge));
        }
    }

    #[test]
    fn bits_of_a_register() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (word, signed) = (rec.int::<u16>("word"), rec.int::<i8>("signed"));
        let on = rec.bool("on");
        rec.set(on, true);
        let words = [0x0231, 0x0233, 0x1233, 0x0237, 0x1237, 0x0218, 0x0237];
        for (t, value) in (0..).zip(words) {
            rec.tick(t);
            rec.set(word, value);
            rec.set(signed, if t < 3 { 1 } else { -2 });
        }
        let w = rec.finish();
        let at = |edge: Edge| occurrences(&w, &resolve(&w, &edge).unwrap());
        // Other bits don't matter: nothing happens at tick 4.
        assert_eq!(at(Edge::bits_become("word", 0x6F, 0x27)), ticks(&[3, 6]));
        assert_eq!(at(Edge::bit_rise("word", 12)), ticks(&[2, 4]));
        assert_eq!(at(Edge::bit_fall("word", 12)), ticks(&[3, 5]));
        assert_eq!(at(Edge::bit_fall("word", 0)), ticks(&[5]));
        // -2 is 1111 1110.
        assert_eq!(at(Edge::bit_rise("signed", 7)), ticks(&[3]));
        assert_eq!(at(Edge::bit_fall("signed", 0)), ticks(&[3]));
        let error = |edge: Edge| resolve(&w, &edge).unwrap_err();
        assert_eq!(
            error(Edge::bit_rise("word", 16)),
            "`word` has 16 bits, so there is no bit 16"
        );
        assert_eq!(
            error(Edge::bit_rise("on", 0)),
            "only an int signal has bits, `on` is bool"
        );
        let edge = Edge::bits_become("word", 0x6F, 0x27);
        assert_eq!(edge.to_string(), "word&0x6f=0x27");
        let fields = edge.fields();
        let fields = [&*fields[0], &*fields[1], &*fields[2]];
        assert_eq!(Edge::from_fields(fields), Some(edge));
    }

    #[test]
    #[should_panic(expected = "wavesnap: 0x8 has bits that aren't in the mask 0x6 for `word`")]
    fn bits_outside_of_the_mask() {
        let _ = Edge::bits_become("word", 0x6, 0x8);
    }

    #[test]
    #[should_panic(expected = "wavesnap: there is no bit 64, the highest one is 63")]
    fn no_such_bit() {
        let _ = Edge::bit_rise("word", 64);
    }

    #[test]
    fn occurrences_skip_the_first_value() {
        let w = recording();
        let at = |edge| occurrences(&w, &resolve(&w, &edge).unwrap());
        assert_eq!(at(Edge::rise("on")), ticks(&[1, 4, 7]));
        assert_eq!(at(Edge::fall("on")), ticks(&[3, 5]));
        assert_eq!(at(Edge::change("on")), ticks(&[1, 3, 4, 5, 7]));
        assert_eq!(at(Edge::becomes("n", 0)), ticks(&[3, 6]));
    }

    #[test]
    fn rulers_pair_each_start_with_the_next_end_before_the_next_start() {
        let w = recording();
        let at = |edge: Edge| resolve(&w, &edge).unwrap();
        let measure = |from, to| -> Vec<Range<Tick>> {
            let whole = measure(&w, &at(from), &at(to))
                .into_iter()
                .filter(Stretch::is_whole);
            whole.map(|stretch| stretch.ticks).collect()
        };
        let rise = || Edge::rise("on");
        let fall = || Edge::fall("on");
        assert_eq!(
            measure(rise(), fall()),
            [Tick(1)..Tick(3), Tick(4)..Tick(5)]
        );
        // Same trigger: from one occurrence to the next.
        assert_eq!(
            measure(rise(), rise()),
            [Tick(1)..Tick(4), Tick(4)..Tick(7)]
        );
        // `n` becomes 2 at 2 and 5; a fall at the same tick counts.
        let two = Edge::becomes("n", 2);
        assert_eq!(measure(two, fall()), [Tick(2)..Tick(3), Tick(5)..Tick(5)]);
    }

    /// An end at the tick of the next start belongs to that one: from tick 1 there is no end before
    /// `from` occurs again.
    #[test]
    fn an_end_at_the_next_start_belongs_to_it() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (from, to) = (rec.bool("from"), rec.bool("to"));
        for t in 0..5 {
            rec.tick(t);
            rec.set(from, t == 1 || t == 3);
            rec.set(to, t >= 3);
        }
        let w = rec.finish();
        let at = |path| resolve(&w, &Edge::rise(path)).unwrap();
        assert_eq!(
            measure(&w, &at("from"), &at("to")),
            [Stretch::point(Tick(3))]
        );
    }

    /// `(start, end)`, with `None` where it is open.
    fn spans(w: &Recording, from: &Edge, to: &Edge) -> Vec<(Option<u64>, Option<u64>)> {
        let at = |edge| resolve(w, edge).unwrap();
        let stretches = measure(w, &at(from), &at(to)).into_iter();
        let ends = |s: Stretch| {
            (
                s.starts.then_some(s.ticks.start.0),
                s.ends.then_some(s.ticks.end.0),
            )
        };
        stretches.map(ends).collect()
    }

    #[test]
    fn rulers_can_be_open() {
        let w = recording();
        let (rise, fall) = (Edge::rise("on"), Edge::fall("on"));
        // Off from the start, and on at the end.
        assert_eq!(
            spans(&w, &fall, &rise),
            [(None, Some(1)), (Some(3), Some(4)), (Some(5), Some(7))]
        );
        assert_eq!(spans(&w, &rise, &fall)[2..], [(Some(7), None)]);
        // A period isn't.
        assert_eq!(spans(&w, &fall, &fall), [(Some(3), Some(5))]);
        // Nor does one start with the recording if another signal ends it.
        let zero = Edge::becomes("n", 0);
        assert_eq!(
            spans(&w, &fall, &zero),
            [(Some(3), Some(3)), (Some(5), Some(6))]
        );
        // `n` never becomes 3, so all but the last start are given up.
        assert_eq!(spans(&w, &rise, &Edge::becomes("n", 3)), [(Some(7), None)]);
        let one = Edge::becomes("n", 1);
        assert_eq!(
            spans(&w, &rise, &one),
            [(Some(1), Some(1)), (Some(4), Some(4)), (Some(7), Some(7))]
        );
        let is_zero = Edge::below("n", 1);
        assert_eq!(
            spans(&w, &fall, &is_zero),
            [(Some(3), Some(3)), (Some(5), Some(6))]
        );
        // All of the time.
        let never = Edge::becomes("n", 9);
        let less = Edge::below("n", 5);
        assert_eq!(spans(&w, &less, &never), [(None, None)]);
    }

    /// `motor` is still on when `start` is pressed again, so nothing is waited for.
    #[test]
    fn rulers_dont_wait_for_what_is_so() {
        let mut rec = Recorder::new(Timebase::ticks());
        let (start, motor) = (rec.bool("start"), rec.bool("motor"));
        for t in 0..20 {
            rec.tick(t);
            rec.set(start, t % 10 == 5);
            rec.set(motor, t >= 7);
        }
        let w = rec.finish();
        let (start, motor) = (Edge::rise("start"), Edge::rise("motor"));
        assert_eq!(spans(&w, &start, &motor), [(Some(5), Some(7))]);
        let off = Edge::fall("motor");
        assert_eq!(spans(&w, &start, &off), [(Some(15), None)]);
    }

    /// The change that starts one doesn't end it.
    #[test]
    fn from_a_value_to_the_next_change() {
        let w = recording();
        let two = Edge::becomes("n", 2);
        let change = Edge::change("n");
        assert_eq!(
            spans(&w, &two, &change),
            [(Some(2), Some(3)), (Some(5), Some(6))]
        );
        // The end of one is also the start of the next.
        assert_eq!(
            spans(&w, &change, &two),
            [(Some(1), Some(2)), (Some(4), Some(5)), (Some(7), None)]
        );
    }

    #[test]
    fn limits() {
        let mut rec = Recorder::new(Timebase::ticks());
        let temp = rec.real("temp", 1);
        for (t, x) in (0..).zip([7.0, 8.1, 8.0, 8.2, 7.9, 8.4, 6.0, 9.0]) {
            rec.tick(t);
            rec.set(temp, x);
        }
        let w = rec.finish();
        let at = |edge| occurrences(&w, &resolve(&w, &edge).unwrap());
        assert_eq!(at(Edge::above("temp", 8)), ticks(&[1, 3, 5, 7]));
        assert_eq!(at(Edge::below("temp", 8.0)), ticks(&[4, 6]));
        // 8.0 is neither above nor below.
        let limit =
            |high: f64, low: f64| spans(&w, &Edge::above("temp", high), &Edge::below("temp", low));
        assert_eq!(
            limit(8.0, 8.0),
            [(Some(1), Some(4)), (Some(5), Some(6)), (Some(7), None)]
        );
        // Going above it again doesn't matter.
        assert_eq!(limit(8.0, 7.0), [(Some(1), Some(6)), (Some(7), None)]);
        assert_eq!(limit(6.5, 7.0), [(None, Some(6)), (Some(7), None)]);
        assert_eq!(limit(6.5, 1.0), [(None, None)]);
        assert_eq!(Edge::above("temp", 8.5).to_string(), "temp>8.5");
        assert_eq!(Edge::below("temp", 8.5).to_string(), "temp<8.5");
    }

    #[test]
    fn edges_must_fit_the_signal() {
        let w = recording();
        let error = |edge| resolve(&w, &edge).unwrap_err();
        assert_eq!(error(Edge::rise("off")), "there is no signal `off`");
        assert_eq!(
            error(Edge::fall("n")),
            "rise and fall need a bool signal, `n` is int"
        );
        assert_eq!(
            error(Edge::becomes("on", "yes")),
            "`yes` is not a value of `on`, which is bool"
        );
        assert_eq!(
            error(Edge::becomes("n", 0.5)),
            "`0.5` is not a value of `n`, which is int"
        );
        assert!(error(Edge::becomes("n", 256)).starts_with("signal `n`: "));
        assert!(error(Edge::above("n", 256)).starts_with("signal `n`: "));
        assert_eq!(
            error(Edge::below("on", 1)),
            "above and below need an int or real signal, `on` is bool"
        );
    }

    #[test]
    fn labels_that_never_occur_match_nothing() {
        let mut rec = Recorder::new(Timebase::ticks());
        let state = rec.enumeration("state", ["Idle"]);
        rec.set(state, "Idle");
        let w = rec.finish();
        let trigger = resolve(&w, &Edge::becomes("state", "Fault")).unwrap();
        assert_eq!(occurrences(&w, &trigger), []);
    }
}
