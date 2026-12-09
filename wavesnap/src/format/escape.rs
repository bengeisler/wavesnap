//! Quoting of values, labels and header values.
//!
//! A token is written **bare** unless it would be ambiguous or invisible; then it is **quoted**:
//!
//! - quoted if empty, exactly `x` (bare `x` means undefined), or containing whitespace, a control
//!   character, `"`, `=` or `\`
//! - inside quotes: `\"`, `\\`, `\n`, `\t`, `\r`; other control characters and whitespace other
//!   than a plain space as `\u{hex}`. A plain space stays literal.
//!
//! Non-ASCII text such as `Störung` stays bare and readable.

use std::fmt;

/// Whether `s` must be quoted to be read back unambiguously.
pub(crate) fn needs_quotes(s: &str) -> bool {
    s.is_empty()
        || s == "x"
        || s.chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '=' | '\\'))
}

/// Writes `s` bare or quoted, see the [module docs](self).
pub(crate) fn write_escaped(out: &mut impl fmt::Write, s: &str) -> fmt::Result {
    if !needs_quotes(s) {
        return out.write_str(s);
    }
    out.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\n")?,
            '\t' => out.write_str("\\t")?,
            '\r' => out.write_str("\\r")?,
            ' ' => out.write_char(' ')?,
            c if c.is_control() || c.is_whitespace() => write!(out, "\\u{{{:x}}}", u32::from(c))?,
            c => out.write_char(c)?,
        }
    }
    out.write_char('"')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn escaped(s: &str) -> String {
        let mut out = String::new();
        write_escaped(&mut out, s).unwrap();
        out
    }

    #[test]
    fn bare_or_quoted() {
        let cases = [
            ("Idle", "Idle"),
            ("Störung", "Störung"),
            ("tests/pump.rs:42", "tests/pump.rs:42"),
            ("@12", "@12"),
            ("xx", "xx"),
            ("", r#""""#),
            ("x", r#""x""#),
            ("a b", r#""a b""#),
            ("k=v", r#""k=v""#),
            (r#"say "hi""#, r#""say \"hi\"""#),
            (r"a\b", r#""a\\b""#),
            ("line\nbreak", r#""line\nbreak""#),
            ("tab\there", r#""tab\there""#),
            ("cr\r", r#""cr\r""#),
            ("bell\u{7}", r#""bell\u{7}""#),
            ("nbsp\u{a0}", r#""nbsp\u{a0}""#),
        ];
        for (input, want) in cases {
            assert_eq!(escaped(input), want, "{input:?}");
        }
    }

    #[test]
    fn quoted_output_is_single_line() {
        for s in ["a\nb", "\r\n", "\u{2028}", "\u{85}"] {
            let out = escaped(s);
            assert!(!out.contains(['\n', '\r', '\u{2028}', '\u{85}']), "{out:?}");
        }
    }
}
