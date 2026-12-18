// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Python's `json.loads` (CPython 3.14's C scanner), for preset files and the audio tools' answers: the same values
//! and the same error texts (`Expecting value: line 1 column 1 (char 0)`), positions counted in characters.
//!
//! - Integers beyond 64 bits become floats; Python keeps them whole. Every number DeckyEQ reads is checked against a
//!   range far inside 64 bits, so the answer is the same.
//! - Floats that are not finite (`1e999`, or `NaN`/`Infinity` when allowed) cannot be held by `serde_json`: they
//!   become a string marked with a NUL ([`non_finite`]), which every check here refuses as Python refuses `inf`
//!   (not a number in range, not a name, not equal to any text), and `str()` gives `inf` as Python does.
//! - A lone surrogate (`"\ud800"`) becomes U+0000: names refuse both with the same text, and Rust strings cannot hold
//!   a surrogate.
//! - Nesting deeper than [`MAX_DEPTH`] is refused; Python read on until its stack ran out.

use serde_json::{Map, Number, Value};

/// Preset files and the audio tools' answers nest a few levels; this many fit on any thread's stack.
pub const MAX_DEPTH: usize = 128;

/// What went wrong: a `JSONDecodeError`, the hook's own error, or nesting past [`MAX_DEPTH`].
#[derive(Debug, PartialEq)]
pub enum Fail {
    Decode(String),
    Hook(dk::Error),
    TooDeep,
}

impl Fail {
    /// `str(exc)`.
    pub fn text(&self) -> String {
        match self {
            Fail::Decode(text) => text.clone(),
            Fail::TooDeep => "nested too deeply".into(),
            Fail::Hook(e) => e.message().to_owned(),
        }
    }
}

/// The marked text of a non-finite float, or None.
pub fn non_finite(text: &str) -> Option<&'static str> {
    match text {
        "\0inf" => Some("inf"),
        "\0-inf" => Some("-inf"),
        "\0nan" => Some("nan"),
        _ => None,
    }
}

fn marker(f: f64) -> Value {
    Value::String(
        if f.is_nan() {
            "\0nan"
        } else if f > 0.0 {
            "\0inf"
        } else {
            "\0-inf"
        }
        .into(),
    )
}

/// `parse_constant`: called for NaN, Infinity and -Infinity.
pub type Constant = dyn Fn(&str) -> Result<Value, dk::Error>;
/// `object_pairs_hook`: called once each object is complete.
pub type Pairs = dyn Fn(Vec<(String, Value)>) -> Result<Value, dk::Error>;

/// `json.loads(text, parse_constant=..., object_pairs_hook=...)`: `constant` is called for NaN, Infinity and
/// -Infinity, `pairs` once each object is complete (it may refuse, e.g. duplicate keys).
pub struct Options<'a> {
    pub constant: Option<&'a Constant>,
    pub pairs: Option<&'a Pairs>,
}

/// `json.loads(text)`.
pub fn loads(text: &str) -> Result<Value, Fail> {
    loads_with(
        text,
        &Options {
            constant: None,
            pairs: None,
        },
    )
}

/// `json.loads(text, ...)` with hooks.
pub fn loads_with(text: &str, options: &Options) -> Result<Value, Fail> {
    let mut p = Parser {
        s: text.as_bytes(),
        text,
        options,
        depth: 0,
    };
    let start = p.ws(0);
    let (value, end) = match p.scan(start) {
        Ok(found) => found,
        Err(Stop::At(at)) => return Err(p.error("Expecting value", at)),
        Err(Stop::Fail(f)) => return Err(f),
    };
    let end = p.ws(end);
    if end != p.s.len() {
        return Err(p.error("Extra data", end));
    }
    Ok(value)
}

enum Stop {
    /// StopIteration(at): no value starts there.
    At(usize),
    Fail(Fail),
}

impl From<Fail> for Stop {
    fn from(f: Fail) -> Self {
        Stop::Fail(f)
    }
}

struct Parser<'a> {
    s: &'a [u8],
    text: &'a str,
    options: &'a Options<'a>,
    depth: usize,
}

impl Parser<'_> {
    fn at(&self, i: usize) -> Option<u8> {
        self.s.get(i).copied()
    }

    fn ws(&self, mut i: usize) -> usize {
        while matches!(self.at(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            i += 1;
        }
        i
    }

    /// `JSONDecodeError(msg, doc, pos)`: positions and line/column in characters, as Python counts them.
    fn error(&self, message: &str, byte: usize) -> Fail {
        let before = &self.text[..byte.min(self.text.len())];
        let pos = before.chars().count();
        let line = before.matches('\n').count() + 1;
        let column = match before.rfind('\n') {
            Some(nl) => before[nl + 1..].chars().count() + 1,
            None => pos + 1,
        };
        Fail::Decode(format!(
            "{message}: line {line} column {column} (char {pos})"
        ))
    }

    fn scan(&mut self, i: usize) -> Result<(Value, usize), Stop> {
        let Some(c) = self.at(i) else {
            return Err(Stop::At(i));
        };
        let word = |w: &str| self.s[i..].starts_with(w.as_bytes());
        match c {
            b'"' => {
                let (text, end) = self.string(i + 1)?;
                Ok((Value::String(text), end))
            }
            b'{' => self.nested(|p| p.object(i + 1)),
            b'[' => self.nested(|p| p.array(i + 1)),
            b'n' if word("null") => Ok((Value::Null, i + 4)),
            b't' if word("true") => Ok((Value::Bool(true), i + 4)),
            b'f' if word("false") => Ok((Value::Bool(false), i + 5)),
            b'N' if word("NaN") => Ok((self.constant("NaN", f64::NAN)?, i + 3)),
            b'I' if word("Infinity") => Ok((self.constant("Infinity", f64::INFINITY)?, i + 8)),
            b'-' if word("-Infinity") => {
                Ok((self.constant("-Infinity", f64::NEG_INFINITY)?, i + 9))
            }
            _ => self.number(i).ok_or(Stop::At(i)),
        }
    }

    fn nested(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<(Value, usize), Stop>,
    ) -> Result<(Value, usize), Stop> {
        if self.depth >= MAX_DEPTH {
            return Err(Fail::TooDeep.into());
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    fn constant(&self, name: &str, value: f64) -> Result<Value, Stop> {
        match self.options.constant {
            Some(hook) => hook(name).map_err(|e| Fail::Hook(e).into()),
            None => Ok(marker(value)),
        }
    }

    fn number(&self, start: usize) -> Option<(Value, usize)> {
        let digits = |mut i: usize| {
            while self.at(i).is_some_and(|c| c.is_ascii_digit()) {
                i += 1;
            }
            i
        };
        let mut i = start;
        if self.at(i) == Some(b'-') {
            i += 1;
        }
        match self.at(i) {
            Some(b'0') => i += 1,
            Some(b'1'..=b'9') => i = digits(i),
            _ => return None,
        }
        let mut float = false;
        if self.at(i) == Some(b'.') && self.at(i + 1).is_some_and(|c| c.is_ascii_digit()) {
            i = digits(i + 1);
            float = true;
        }
        if matches!(self.at(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(self.at(j), Some(b'+' | b'-')) {
                j += 1;
            }
            if self.at(j).is_some_and(|c| c.is_ascii_digit()) {
                i = digits(j);
                float = true;
            }
        }
        let text = &self.text[start..i];
        let value = if float {
            let f: f64 = text.parse().ok()?;
            Number::from_f64(f).map_or_else(|| marker(f), Value::Number)
        } else if let Ok(n) = text.parse::<i64>() {
            Value::Number(n.into())
        } else if let Ok(n) = text.parse::<u64>() {
            Value::Number(n.into())
        } else {
            // shortcut: an integer beyond 64 bits is a float here, Python keeps it whole; every use is a range check
            let f: f64 = text.parse().ok()?;
            Number::from_f64(f).map_or_else(|| marker(f), Value::Number)
        };
        Some((value, i))
    }

    fn hex4(&self, i: usize) -> Option<u32> {
        let digits = self.s.get(i..i + 4)?;
        let text = std::str::from_utf8(digits).ok()?;
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(text, 16).ok()
    }

    /// The C scanner's scanstring: `end` is the index after the opening quote.
    fn string(&self, end: usize) -> Result<(String, usize), Fail> {
        let begin = end - 1;
        let mut out = String::new();
        let mut i = end;
        loop {
            let mut next = i;
            while let Some(c) = self.at(next) {
                if c == b'"' || c == b'\\' {
                    break;
                }
                if c <= 0x1f {
                    return Err(self.error("Invalid control character at", next));
                }
                next += 1;
            }
            let Some(c) = self.at(next) else {
                return Err(self.error("Unterminated string starting at", begin));
            };
            out.push_str(&self.text[i..next]);
            next += 1;
            if c == b'"' {
                return Ok((out, next));
            }
            let Some(escape) = self.at(next) else {
                return Err(self.error("Unterminated string starting at", begin));
            };
            if escape != b'u' {
                let decoded = match escape {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'b' => '\u{8}',
                    b'f' => '\u{c}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    _ => return Err(self.error("Invalid \\escape", next - 1)),
                };
                out.push(decoded);
                i = next + 1;
                continue;
            }
            // next is at 'u'
            let first = next + 1;
            let mut end = first + 4;
            if end >= self.s.len() {
                return Err(self.error("Invalid \\uXXXX escape", next));
            }
            let Some(mut c) = self.hex4(first) else {
                return Err(self.error("Invalid \\uXXXX escape", end - 5));
            };
            if (0xd800..=0xdbff).contains(&c)
                && end + 6 < self.s.len()
                && self.at(end) == Some(b'\\')
                && self.at(end + 1) == Some(b'u')
            {
                let Some(low) = self.hex4(end + 2) else {
                    return Err(self.error("Invalid \\uXXXX escape", end + 1));
                };
                if (0xdc00..=0xdfff).contains(&low) {
                    c = 0x10000 + (((c - 0xd800) << 10) | (low - 0xdc00));
                    end += 6;
                }
            }
            out.push(char::from_u32(c).unwrap_or('\0'));
            i = end;
        }
    }

    fn object(&mut self, start: usize) -> Result<(Value, usize), Stop> {
        let mut pairs: Vec<(String, Value)> = vec![];
        let mut i = self.ws(start);
        if self.at(i) != Some(b'}') {
            loop {
                if self.at(i) != Some(b'"') {
                    return Err(self
                        .error("Expecting property name enclosed in double quotes", i)
                        .into());
                }
                let (key, next) = self.string(i + 1)?;
                i = self.ws(next);
                if self.at(i) != Some(b':') {
                    return Err(self.error("Expecting ':' delimiter", i).into());
                }
                i = self.ws(i + 1);
                let (value, next) = match self.scan(i) {
                    Ok(found) => found,
                    Err(Stop::At(at)) => return Err(self.error("Expecting value", at).into()),
                    Err(e) => return Err(e),
                };
                pairs.push((key, value));
                i = self.ws(next);
                if self.at(i) == Some(b'}') {
                    break;
                }
                if self.at(i) != Some(b',') {
                    return Err(self.error("Expecting ',' delimiter", i).into());
                }
                let comma = i;
                i = self.ws(i + 1);
                if self.at(i) == Some(b'}') {
                    return Err(self
                        .error("Illegal trailing comma before end of object", comma)
                        .into());
                }
            }
        }
        let value = match self.options.pairs {
            Some(hook) => hook(pairs).map_err(Fail::Hook)?,
            None => Value::Object(pairs.into_iter().collect::<Map<_, _>>()),
        };
        Ok((value, i + 1))
    }

    fn array(&mut self, start: usize) -> Result<(Value, usize), Stop> {
        let mut values = vec![];
        let mut i = self.ws(start);
        if self.at(i) != Some(b']') {
            loop {
                let (value, next) = match self.scan(i) {
                    Ok(found) => found,
                    Err(Stop::At(at)) => return Err(self.error("Expecting value", at).into()),
                    Err(e) => return Err(e),
                };
                values.push(value);
                i = self.ws(next);
                if self.at(i) == Some(b']') {
                    break;
                }
                if self.at(i) != Some(b',') {
                    return Err(self.error("Expecting ',' delimiter", i).into());
                }
                let comma = i;
                i = self.ws(i + 1);
                if self.at(i) == Some(b']') {
                    return Err(self
                        .error("Illegal trailing comma before end of array", comma)
                        .into());
                }
            }
        }
        Ok((Value::Array(values), i + 1))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;
    use crate::tests::{any_json, cut, generated};

    fn error(text: &str) -> String {
        loads(text).unwrap_err().text()
    }

    #[test]
    fn values_as_python_reads_them() {
        assert_eq!(
            loads(" {\"a\": [1, 2.5, -0, 1E2, true, null, \"\\u00e9\\ud83d\\ude00\"]} ").unwrap(),
            json!({"a": [1, 2.5, 0, 100.0, true, null, "é😀"]})
        );
        assert_eq!(loads("1e999").unwrap(), json!("\0inf"));
        assert_eq!(
            loads("[NaN, -Infinity]").unwrap(),
            json!(["\0nan", "\0-inf"])
        );
        assert_eq!(loads("\"\\ud800x\"").unwrap(), json!("\0x"));
        assert_eq!(loads("{\"a\": 1, \"a\": 2}").unwrap(), json!({"a": 2}));
    }

    #[test]
    fn errors_as_python_words_them() {
        // each checked against python3.14 -c 'import json; json.loads(...)'
        assert_eq!(error(""), "Expecting value: line 1 column 1 (char 0)");
        assert_eq!(
            error("{\"a\":1,}"),
            "Illegal trailing comma before end of object: line 1 column 7 (char 6)"
        );
        assert_eq!(
            error("[1,]"),
            "Illegal trailing comma before end of array: line 1 column 3 (char 2)"
        );
        assert_eq!(
            error("\"\\u12\""),
            "Invalid \\uXXXX escape: line 1 column 3 (char 2)"
        );
        assert_eq!(
            error("{\"a\" 1}"),
            "Expecting ':' delimiter: line 1 column 6 (char 5)"
        );
        assert_eq!(error("[1] x"), "Extra data: line 1 column 5 (char 4)");
        assert_eq!(
            error("\n\"żó\n"),
            "Invalid control character at: line 2 column 4 (char 4)"
        );
    }

    proptest! {
        #![proptest_config(generated())]

        #[test]
        fn any_text_is_read_or_refused(text in any::<String>()) {
            let _ = loads(&text);
        }

        #[test]
        fn json_like_text_is_read_or_refused(
            text in "([\\[\\]{}\":,0-9eE.+\\- \n\\\\żó🎧]|\\\\u|\\\\ud83d|\\\\udfa7|null|true|NaN|-?Infinity){0,24}",
        ) {
            let _ = loads(&text);
            let _ = loads(&format!("\"{text}\""));
        }

        #[test]
        fn written_values_read_back(value in any_json()) {
            let plain = dk::json::dumps(&value, None);
            let escaped = plain.chars().fold(String::new(), |text, c| match c.is_ascii() {
                true => text + &c.to_string(),
                false => c.encode_utf16(&mut [0; 2]).iter().fold(text, |t, u| format!("{t}\\u{u:04x}")),
            });
            for text in [plain, escaped, dk::json::dumps(&value, Some(2))] {
                prop_assert_eq!(loads(&text).unwrap(), value.clone(), "{}", text);
            }
        }

        #[test]
        fn a_cut_file_is_refused(value in any_json(), at in any::<prop::sample::Index>()) {
            let text = json!([value]).to_string();
            prop_assert!(matches!(loads(cut(&text, &at)), Err(Fail::Decode(_))));
        }

        #[test]
        fn nesting_is_read_to_the_limit_and_refused_past_it(
            lists in prop::collection::vec(any::<bool>(), 1..3 * MAX_DEPTH),
        ) {
            let open: String = lists.iter().map(|l| if *l { "[" } else { "{\"a\":" }).collect();
            let close: String = lists.iter().rev().map(|l| if *l { "]" } else { "}" }).collect();
            let read = loads(&format!("{open}1{close}"));
            if lists.len() <= MAX_DEPTH {
                prop_assert!(read.is_ok());
            } else {
                prop_assert_eq!(read, Err(Fail::TooDeep));
            }
        }
    }
}
