//! Numbers whose bits have names, see [`Register`](crate::Register). Under the mouse, the web page shows what they mean. Images and
//! the terminal only have the number.

use crate::register::bits;
use crate::signal::{SignalDecl, SignalPath};
use crate::value::Value;

/// What the page has to know about a number, or about an accepted and a new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NamedBits {
    key: String,
    value: u128,
    /// If it differs.
    new: Option<u128>,
}

/// How the page finds the register of a signal or field. They can have the same path.
pub(super) fn key(path: &SignalPath, is_field: bool) -> String {
    format!("{}:{path}", if is_field { "f" } else { "s" })
}

impl NamedBits {
    /// `None` if its bits have no names.
    pub(super) fn of_signal(decl: &SignalDecl, value: &Value) -> Option<Self> {
        Self::new(decl, value, false)
    }

    /// The same for a field of a message.
    pub(super) fn of_field(decl: &SignalDecl, value: &Value) -> Option<Self> {
        Self::new(decl, value, true)
    }

    fn new(decl: &SignalDecl, value: &Value, is_field: bool) -> Option<Self> {
        decl.register.as_ref()?;
        Some(Self {
            value: bits(&decl.kind, value)?,
            key: key(&decl.path, is_field),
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

    /// An attribute for the element with the number: ` data-bits="s:statusword 1591 543"`.
    pub(super) fn attribute(&self) -> String {
        let Self { key, value, new } = self;
        let new = new.map_or_else(String::new, |new| format!(" {new}"));
        format!(r#" data-bits="{key} {value}{new}""#)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_differs_has_both_values() {
        let register = |value| {
            Some(NamedBits {
                key: "s:word".to_owned(),
                value,
                new: None,
            })
        };
        let attribute = |old, new| NamedBits::pair(old, new).unwrap().attribute();
        assert_eq!(
            attribute(register(5), register(9)),
            r#" data-bits="s:word 5 9""#
        );
        assert_eq!(
            attribute(register(5), register(5)),
            r#" data-bits="s:word 5""#
        );
        assert_eq!(attribute(register(5), None), r#" data-bits="s:word 5""#);
        assert_eq!(attribute(None, register(9)), r#" data-bits="s:word 9""#);
    }
}
