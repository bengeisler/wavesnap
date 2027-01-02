//! Numbers whose bits have names, see [`View::name_bits`]. Under the mouse, the web page shows what they mean. Images and the
//! terminal only have the number.

use crate::signal::{Kind, SignalDecl};
use crate::value::Value;
use crate::view::View;

/// What the page has to know about a number, or about an accepted and a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NamedBits {
    /// Which of the [`View::registers`] it is.
    index: usize,
    value: u128,
    /// If it differs.
    new: Option<u128>,
}

impl NamedBits {
    /// `None` if its bits have no names.
    pub(super) fn of_signal(view: &View, decl: &SignalDecl, value: &Value) -> Option<Self> {
        Self::new(view.register_of(decl.path.as_str())?, decl, value)
    }

    /// The same for a field of a message.
    pub(super) fn of_field(view: &View, decl: &SignalDecl, value: &Value) -> Option<Self> {
        Self::new(view.register_of_field(decl)?, decl, value)
    }

    fn new(index: usize, decl: &SignalDecl, value: &Value) -> Option<Self> {
        Some(Self {
            index,
            value: bits(&decl.kind, value)?,
            new: None,
        })
    }

    /// Of an accepted and a new value. If one of them is missing, it is like a value that is the same.
    pub(super) fn pair(old: Option<Self>, new: Option<Self>) -> Option<Self> {
        match (old, new) {
            (Some(old), Some(new)) if old.value != new.value => Some(Self {
                new: Some(new.value),
                ..old
            }),
            (old, new) => new.or(old),
        }
    }

    /// An attribute for the element with the number: ` data-bits="0 1591 543"`.
    pub(super) fn attribute(&self) -> String {
        let Self { index, value, new } = self;
        let new = new.map_or_else(String::new, |new| format!(" {new}"));
        format!(r#" data-bits="{index} {value}{new}""#)
    }
}

/// The bits of a whole number. A negative one is in two's complement.
pub(super) fn bits(kind: &Kind, value: &Value) -> Option<u128> {
    match (kind, value) {
        (Kind::Int { bits, .. }, Value::Int(number)) => {
            let all = u128::MAX >> (128 - u32::from(*bits));
            Some(number.cast_unsigned() & all)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::bits as named_bits;
    use super::*;

    #[test]
    fn bits_of_a_number() {
        let bits = |signed, count, number| {
            let kind = Kind::Int {
                signed,
                bits: count,
            };
            named_bits(&kind, &Value::Int(number))
        };
        assert_eq!(bits(false, 16, 0x0237), Some(0x0237));
        assert_eq!(bits(true, 8, -1), Some(0xff));
        assert_eq!(bits(true, 128, -1), Some(u128::MAX));
        assert_eq!(named_bits(&Kind::Bool, &Value::Bool(true)), None);
    }

    #[test]
    fn what_differs_has_both_values() {
        let register = |value| {
            Some(NamedBits {
                index: 2,
                value,
                new: None,
            })
        };
        let attribute = |old, new| NamedBits::pair(old, new).unwrap().attribute();
        assert_eq!(attribute(register(5), register(9)), r#" data-bits="2 5 9""#);
        assert_eq!(attribute(register(5), register(5)), r#" data-bits="2 5""#);
        assert_eq!(attribute(register(5), None), r#" data-bits="2 5""#);
        assert_eq!(attribute(None, register(9)), r#" data-bits="2 9""#);
    }
}
