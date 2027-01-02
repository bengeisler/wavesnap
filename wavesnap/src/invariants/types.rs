//! Everything that a test can record, with some values of each type.
//!
//! The traits [`Sampled`] and [`ByHand`] make sure that nothing is missing: only the types in this list have them, and when testing,
//! every type that wavesnap can record needs one. So if you add a type, the tests don't compile until it is here as well, and all
//! [invariants](super) are checked for it.

use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::record::{Enum, Real, SampleValue, Sampler, SignalType, Text};
use crate::{Recorder, Register};

/// Of the types that a [`Sampler`] can record.
#[cfg_attr(fuzzing, allow(dead_code))]
pub trait Sampled {}

/// Of the types that a [`Signal`](crate::record::Signal) can be.
#[cfg_attr(fuzzing, allow(dead_code))]
pub trait ByHand {}

/// Records the value with this number.
pub(super) type Record = Box<dyn Fn(&mut Recorder, usize)>;

pub(super) struct Field {
    pub(super) path: String,
    /// How many values there are.
    pub(super) count: usize,
    pub(super) start: Box<dyn Fn(&mut Recorder) -> Record>,
    /// The same for a field of a message. Only a sampler can record one.
    pub(super) sample: Option<fn(&mut Sampler, usize)>,
    /// Whether the test should fail if the second value is there instead of the first one. This is written in numbers as in a test, and not
    /// as wavesnap compares them. A list has an answer for each element.
    pub(super) fails: fn(usize, usize) -> Vec<bool>,
    pub(super) is_list: bool,
    /// How many elements a list has.
    pub(super) len: fn(usize) -> usize,
}

const GROUP: &str = "sampled";

macro_rules! sampled {
    ($($name:ident: $t:ty as [$($generics:tt)*] $for:ty = $values:expr, $fails:expr $(, .$option:ident($($arg:expr)?))*;)*) => {
        $(impl<$($generics)*> Sampled for $for {})*

        fn sampled() -> Vec<Field> {
            vec![$({
                fn values() -> Vec<$t> {
                    $values
                }
                fn sample(s: &mut Sampler, value: usize) {
                    let _ = s.field(stringify!($name), values().swap_remove(value))$(.$option($($arg)?))*;
                }
                Field {
                    path: format!("{GROUP}.{}", stringify!($name)),
                    count: values().len(),
                    start: Box::new(|_| {
                        Box::new(|rec, value| rec.sample_with(GROUP, &value, |s, value| sample(s, *value)))
                    }),
                    sample: Some(sample),
                    fails: |old, new| {
                        let fails: fn(&$t, &$t) -> bool = $fails;
                        vec![fails(&values()[old], &values()[new])]
                    },
                    is_list: false,
                    len: |_| 1,
                }
            }),*]
        }
    };
}

/// Each element is a signal of its own.
macro_rules! lists {
    ($($name:ident: $t:ty as [$($generics:tt)*] $for:ty = $values:expr;)*) => {
        $(impl<$($generics)*> Sampled for $for {})*

        fn lists() -> Vec<Field> {
            vec![$({
                fn values() -> Vec<$t> {
                    $values
                }
                fn sample(s: &mut Sampler, value: usize) {
                    let _ = s.field(stringify!($name), values().swap_remove(value));
                }
                Field {
                    path: format!("{GROUP}.{}", stringify!($name)),
                    count: values().len(),
                    start: Box::new(|_| {
                        Box::new(|rec, value| rec.sample_with(GROUP, &value, |s, value| sample(s, *value)))
                    }),
                    sample: Some(sample),
                    fails: |old, new| {
                        let values = values();
                        let (old, new) = (&values[old], &values[new]);
                        (0..old.len().max(new.len())).map(|i| old.get(i) != new.get(i)).collect()
                    },
                    is_list: true,
                    len: |value| values()[value].len(),
                }
            }),*]
        }
    };
}

macro_rules! by_hand {
    ($($name:ident: $t:ty = $values:expr, $fails:expr, $declare:expr;)*) => {
        $(impl ByHand for $t {})*

        /// After the values, there is one more, which is none.
        fn by_hand() -> Vec<Field> {
            vec![$({
                type Arg = <$t as SignalType>::Arg<'static>;
                fn values() -> Vec<Arg> {
                    $values
                }
                let path = concat!("by_hand.", stringify!($name));
                Field {
                    path: path.to_owned(),
                    count: values().len() + 1,
                    start: Box::new(move |rec| {
                        let declare: fn(&mut Recorder, &str) -> crate::record::Signal<$t> = $declare;
                        let signal = declare(rec, path);
                        Box::new(move |rec, value| match values().get(value) {
                            Some(value) => rec.set(signal, *value),
                            None => rec.set_undefined(signal),
                        })
                    }),
                    sample: None,
                    fails: |old, new| {
                        let fails: fn(&Arg, &Arg) -> bool = $fails;
                        let values = values();
                        vec![match (values.get(old), values.get(new)) {
                            (Some(old), Some(new)) => fails(old, new),
                            (old, new) => old.is_some() != new.is_some(),
                        }]
                    },
                    is_list: false,
                    len: |_| 1,
                }
            }),*]
        }
    };
}

/// Without a tolerance.
fn differ<T: PartialEq>(old: &T, new: &T) -> bool {
    old != new
}

const MS: Duration = Duration::from_millis(1);

/// Around a second, which changes the unit, and around the tolerance of 1 ms.
fn durations() -> Vec<Duration> {
    let nanos = [
        0,
        7,
        50_000_000,
        51_000_000,
        51_000_001,
        1_000_000_000,
        1_990_000_000,
        2_000_000_000,
    ];
    nanos.map(Duration::from_nanos).to_vec()
}

/// Around the tolerance of 0.2.
fn reals() -> Vec<f64> {
    vec![0.0, 0.2, 0.21, -0.05, 1.5, 1.7, 20_000.0]
}

#[derive(Debug, PartialEq)]
enum Mode {
    Idle,
    Run,
    Fault(u8),
}

sampled! {
    bool: bool as [] bool = vec![false, true], differ;
    u8: u8 as [] u8 = vec![0, 1, 2, u8::MAX], |a, b| a.abs_diff(*b) > 1, .tolerance(1);
    u16: u16 as [] u16 = vec![0, 0x0237, 0x0218, u16::MAX], differ, .bits(&Register::new().bit(3, "fault"));
    u32: u32 as [] u32 = vec![0, 1, u32::MAX], differ;
    u64: u64 as [] u64 = vec![0, 1, u64::MAX], differ;
    i8: i8 as [] i8 = vec![i8::MIN, 0, i8::MAX], differ;
    i16: i16 as [] i16 = vec![i16::MIN, 0, i16::MAX], differ;
    // At most 10 % of the accepted value.
    i32: i32 as [] i32 = vec![-100, -90, 0, 100, 110, 111], |a, b| (a - b).abs() * 10 > a.abs(), .tolerance_percent(10);
    i64: i64 as [] i64 = vec![i64::MIN, 0, i64::MAX], differ;
    i128: i128 as [] i128 = vec![i128::MIN, 0, i128::MAX], differ;
    usize: usize as [] usize = vec![0, 1, usize::MAX], differ;
    isize: isize as [] isize = vec![isize::MIN, 0, isize::MAX], differ;
    u128: u128 as [] u128 = vec![0, 1, i128::MAX.unsigned_abs()], differ;
    f64: f64 as [] f64 = reals(), |a, b| (a - b).abs() > 0.205, .prec(2), .unit("bar"), .tolerance(0.2);
    f32: f32 as [] f32 = vec![0.0, 0.1, -1.5, 3.25], differ, .prec(2), .hold();
    char: char as [] char = vec!['a', ' ', 'ß'], differ;
    str: &'static str as [] str = vec!["", "a b", "x", "1"], differ;
    string: String as [] String = ["", "\"", "a\nb"].map(Into::into).to_vec(), differ;
    duration: Duration as [] Duration = durations(), |a, b| a.abs_diff(*b) > MS, .tolerance(MS);
    option: Option<Duration> as [T: SampleValue] Option<T> = vec![None, Some(MS), Some(1000 * MS), Some(1990 * MS)], differ;
    reference: &'static u8 as [T: SampleValue + ?Sized] &T = vec![&1, &2], differ;
    boxed: Box<i8> as [T: SampleValue + ?Sized] Box<T> = vec![Box::new(-1), Box::new(2)], differ;
    rc: Rc<str> as [T: SampleValue + ?Sized] Rc<T> = vec!["p".into(), "q".into()], differ;
    arc: Arc<bool> as [T: SampleValue + ?Sized] Arc<T> = vec![Arc::new(false), Arc::new(true)], differ;
    cow: Cow<'static, str> as [T: SampleValue + ToOwned + ?Sized] Cow<'_, T> = vec!["p".into(), "q".into()], differ;
}

lists! {
    array: [Duration; 2] as [T: SampleValue, const N: usize] [T; N] = vec![[MS, 2 * MS], [MS, 1500 * MS]];
    slice: &'static [bool] as [T: SampleValue] [T] = vec![&[], &[true], &[false, true]];
    vec: Vec<u8> as [T: SampleValue] Vec<T> = vec![vec![], vec![1], vec![1, 2], vec![2, 2, 0]];
}

by_hand! {
    bool: bool = vec![false, true], differ, |rec, path| rec.bool(path);
    u8: u8 = vec![0, 1, u8::MAX], differ, |rec, path| rec.int(path);
    u16: u16 = vec![0, 1, u16::MAX], differ, |rec, path| {
        let word = rec.int(path);
        rec.bits(word, &Register::new().field(0..=3, "low").bit(15, "high"));
        word
    };
    u32: u32 = vec![0, 1, u32::MAX], differ, |rec, path| rec.int(path);
    u64: u64 = vec![0, 1, u64::MAX], differ, |rec, path| rec.int(path);
    i8: i8 = vec![-1, 0, i8::MAX], differ, |rec, path| rec.int(path);
    i16: i16 = vec![0, 1, 2, 3], |a, b| (a - b).abs() > 1, |rec, path| {
        let raw = rec.int(path);
        rec.tolerance(raw, 1);
        raw
    };
    i32: i32 = vec![-1, 0, i32::MAX], differ, |rec, path| rec.int(path);
    i64: i64 = vec![-1, 0, i64::MAX], differ, |rec, path| rec.int(path);
    i128: i128 = vec![i128::MIN, 0, i128::MAX], differ, |rec, path| rec.int(path);
    usize: usize = vec![0, 1, usize::MAX], differ, |rec, path| rec.int(path);
    isize: isize = vec![isize::MIN, 0, 1], differ, |rec, path| rec.int(path);
    real: Real = reals(), |a, b| (a - b).abs() > 0.205, |rec, path| {
        let real = rec.real(path, 2);
        rec.unit(real, "mm");
        rec.tolerance(real, 0.2);
        real
    };
    duration: Duration = durations(), |a, b| a.abs_diff(*b) > MS, |rec, path| {
        let time = rec.duration(path);
        rec.tolerance(time, MS);
        time
    };
    text: Text = vec!["", "a b", "x", "Störung"], differ, |rec, path| rec.text(path);
    state: Enum = vec!["Idle", "Run", "a b"], differ, |rec, path| rec.enumeration(path, ["Run", "Idle"]);
}

/// What isn't a type: the states of an enum, and a struct within a struct.
fn others() -> Vec<Field> {
    fn mode(value: usize) -> Mode {
        vec![Mode::Idle, Mode::Run, Mode::Fault(1), Mode::Fault(2)].swap_remove(value)
    }
    fn debug(s: &mut Sampler, value: usize) {
        s.nest("inner", |s| s.debug("debug", mode(value)));
    }
    fn label(s: &mut Sampler, value: usize) {
        s.label("label", ["x", "1", "a b", "é"][value]);
    }
    let field = |path: &str, sample: fn(&mut Sampler, usize)| Field {
        path: format!("{GROUP}.{path}"),
        count: 4,
        start: Box::new(move |_| {
            Box::new(move |rec, value| rec.sample_with(GROUP, &value, |s, value| sample(s, *value)))
        }),
        sample: Some(sample),
        fails: |old, new| vec![old != new],
        is_list: false,
        len: |_| 1,
    };
    vec![field("inner.debug", debug), field("label", label)]
}

pub(super) fn all() -> Vec<Field> {
    [sampled(), lists(), by_hand(), others()]
        .into_iter()
        .flatten()
        .collect()
}
