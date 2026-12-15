// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! What DeckyEQ 1.x got from Python itself: `==` and `str()` of JSON values, `str.strip`, `str.casefold`,
//! `unicodedata.category`, `round(x, 4)` and the compensated `sum()` of floats.

use serde_json::Value;

use crate::unicode_tables::{BLANK_MARKS, CASEFOLD, CONTROL_FORMAT, DISGUISING, MARKS, SPACE};

fn within(table: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    table
        .binary_search_by(|&(a, b)| {
            if b < c {
                std::cmp::Ordering::Less
            } else if a > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `c.isspace()`.
pub fn is_space(c: char) -> bool {
    within(SPACE, c)
}

/// Category Cc, Cf, Co, Cn, Zl or Zp.
pub fn hides(c: char) -> bool {
    within(DISGUISING, c)
}

/// Category Cc or Cf.
pub fn control_or_format(c: char) -> bool {
    within(CONTROL_FORMAT, c)
}

/// Category Zs, Mn or Me.
pub fn blank_mark(c: char) -> bool {
    within(BLANK_MARKS, c)
}

/// Category Mn, Mc or Me.
pub fn mark(c: char) -> bool {
    within(MARKS, c)
}

/// `text.strip()`.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `text.casefold()`.
pub fn casefold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match CASEFOLD.binary_search_by_key(&(c as u32), |&(k, _)| k) {
            Ok(i) => out.push_str(CASEFOLD[i].1),
            Err(_) => out.push(c),
        }
    }
    out
}

/// `text[:n]` (by characters, as Python counts).
pub fn head(text: &str, n: usize) -> &str {
    match text.char_indices().nth(n) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

/// `text[-n:]`.
pub fn tail(text: &str, n: usize) -> &str {
    let count = text.chars().count();
    match count.checked_sub(n) {
        Some(skip) if skip > 0 => {
            &text[text.char_indices().nth(skip).map_or(text.len(), |(i, _)| i)..]
        }
        _ => text,
    }
}

/// `str.splitlines()`.
pub fn splitlines(text: &str) -> Vec<&str> {
    let mut lines = vec![];
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let breaks = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if breaks {
            lines.push(&text[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|&(_, n)| n == '\n') {
                chars.next();
                end += 1;
            }
            start = end;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// A JSON number as Python holds it: an int, or a float (also from a JSON float like `1.0`).
pub fn number(value: &Value) -> Option<f64> {
    value.as_number().and_then(serde_json::Number::as_f64)
}

/// `type(value) is int` (bool is not).
pub fn is_int(value: &Value) -> bool {
    value.as_number().is_some_and(|n| !n.is_f64())
}

/// `a == b` of two values Python read from JSON (`True == 1 == 1.0`, dicts in any order).
pub fn eq(a: &Value, b: &Value) -> bool {
    let numeric = |v: &Value| match v {
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| eq(v, w)))
        }
        _ => match (numeric(a), numeric(b)) {
            // integers compare exactly in Python; beyond 2**53 both sides are far outside every limit here
            (Some(x), Some(y)) => match (a.as_i64(), b.as_i64()) {
                (Some(i), Some(j)) => i == j,
                _ => match (a.as_u64(), b.as_u64()) {
                    (Some(i), Some(j)) => i == j,
                    _ => x == y,
                },
            },
            _ => false,
        },
    }
}

/// `bool(value)`.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `str(value)` of what Python read from JSON (`repr` inside lists and dicts).
pub fn str_of(value: &Value) -> String {
    match value {
        Value::String(s) => match crate::pyjson::non_finite(s) {
            Some(text) => text.to_owned(),
            None => s.clone(),
        },
        other => repr(other),
    }
}

/// `repr(value)`.
pub fn repr(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) if n.is_f64() => dk::json::float_repr(n.as_f64().unwrap_or_default()),
        Value::Number(n) => n.to_string(),
        Value::String(s) => match crate::pyjson::non_finite(s) {
            Some(text) => text.to_owned(),
            None => dk::json::py_repr(s),
        },
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", dk::json::py_repr(k), repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `round(x, 4)`: the closest multiple of 1e-4 to the exact binary value, ties to even, as Python's dtoa does.
pub fn round4(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.4}").parse().expect("a formatted float")
}

/// `sum(values)` of floats from Python 3.12 on: Neumaier's compensated sum, started from the first value as
/// `0 + x` is, the compensation added at the end only when it is non-zero and finite.
pub fn sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut values = values.into_iter();
    let Some(mut total) = values.next() else {
        return 0.0;
    };
    let mut c = 0.0;
    for x in values {
        let t = total + x;
        if total.abs() >= x.abs() {
            c += (total - t) + x;
        } else {
            c += (x - t) + total;
        }
        total = t;
    }
    if c != 0.0 && c.is_finite() {
        total += c;
    }
    total
}

/// `max(a, b)`: `a` unless `b` is greater.
pub fn max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// `min(a, b)`: `a` unless `b` is smaller.
pub fn min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// `math.isclose(a, b, rel_tol=rel, abs_tol=abs)`.
pub fn isclose(a: f64, b: f64, rel: f64, abs: f64) -> bool {
    if a == b {
        return true;
    }
    if a.is_infinite() || b.is_infinite() {
        return false;
    }
    let diff = (b - a).abs();
    diff <= (rel * b).abs() || diff <= (rel * a).abs() || diff <= abs
}

/// `uuid.uuid4().hex`.
pub fn uuid4_hex() -> String {
    let hex = dk::fs::token(16);
    let mut bytes: Vec<u8> = (0..16)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex digits"))
        .collect();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    dk::fs::hex(&bytes)
}

/// A folder of its own for one test, removed afterwards.
#[cfg(test)]
pub struct Scratch(std::path::PathBuf);

#[cfg(test)]
impl Scratch {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("deckyeq-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn python_text_rules() {
        assert_eq!(strip("\u{3000} a b\u{85}\n"), "a b");
        assert_eq!(casefold("Straße ΣΑΣ"), "strasse σασ");
        assert_eq!(head("żółw", 2), "żó");
        assert_eq!(tail("żółw", 2), "łw");
        assert_eq!(tail("ab", 5), "ab");
        assert_eq!(
            splitlines("a\r\nb\rc\n\nd\u{2028}"),
            ["a", "b", "c", "", "d"]
        );
        assert!(hides('\u{200b}') && hides('\u{e000}') && hides('\u{378}') && !hides('a'));
        assert!(blank_mark('\u{301}') && blank_mark(' ') && !blank_mark('a'));
    }

    #[test]
    fn python_values() {
        assert!(eq(&json!(1), &json!(1.0)) && eq(&json!(true), &json!(1)));
        assert!(eq(
            &json!({"a": 1, "b": [2.0]}),
            &json!({"b": [2], "a": 1.0})
        ));
        assert!(!eq(&json!("1"), &json!(1)) && !eq(&json!(null), &json!(false)));
        assert_eq!(
            repr(&json!({"a": [1, 2.5, null, true, "x"]})),
            "{'a': [1, 2.5, None, True, 'x']}"
        );
        assert_eq!(str_of(&json!("x")), "x");
        assert!(!truthy(&json!(-0.0)) && truthy(&json!(0.1)));
    }

    #[test]
    fn rounding_and_sums_as_python() {
        assert_eq!(round4(0.00005), 0.0001); // 5.00000000000000023960868e-05: above the tie
        assert_eq!(round4(1.00005), 1.0001); // 1.00005000000000010551...
        assert_eq!(round4(2.675), 2.675);
        assert_eq!(round4(0.00015), 0.0001); // 1.49999999999999993...e-4
        assert_eq!(round4(-0.00001).to_bits(), (-0.0f64).to_bits());
        // math.fsum-like for these: plain addition gives 0.30000000000000004 + ..., Python's sum gives
        assert_eq!(sum([0.1, 0.2, 0.3]), 0.6);
        assert_eq!(sum([1e100, 1.0, -1e100]), 1.0);
        assert_eq!(sum([-0.0]).to_bits(), (-0.0f64).to_bits());
    }
}
