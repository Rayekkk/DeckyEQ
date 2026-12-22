// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! The names people give presets and Steam gives games: which ones are taken, and the file name made from one.

use dk::Error;
use serde_json::Value;

use crate::model::{eq_error, name_length};
use crate::py;

// drawn as nothing
const BLANKS: [char; 5] = ['\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}', '\u{2800}'];
const ZWJ: char = '\u{200d}';

/// `disguising(value, i)`: a control, invisible/bidi formatting, private-use, unassigned or line-break character at
/// `chars[i]`, which can disguise a name as another or break the layout; a ZWJ between two drawn characters is fine.
fn disguising(chars: &[char], i: usize) -> bool {
    let drawn = |j: Option<usize>| {
        j.and_then(|j| chars.get(j))
            .is_some_and(|&c| !py::is_space(c) && !py::control_or_format(c))
    };
    py::hides(chars[i]) && !(chars[i] == ZWJ && drawn(i.checked_sub(1)) && drawn(Some(i + 1)))
}

/// `name(value, stored)`: a preset name. New names also refuse disguising characters and names that draw as nothing;
/// names already saved keep loading.
pub fn name(value: Option<&Value>, stored: bool) -> Result<String, Error> {
    let refuse = || {
        eq_error(format!(
            "Preset names must contain 1–{} printable characters.",
            name_length()
        ))
    };
    let Some(Value::String(text)) = value else {
        return Err(refuse());
    };
    let chars: Vec<char> = text.chars().collect();
    let length = py::strip(text).chars().count();
    if !(1..=name_length()).contains(&length)
        || chars
            .iter()
            .any(|&c| (c as u32) < 32 || (c as u32 == 127 && !stored))
        || !stored
            && ((0..chars.len()).any(|i| disguising(&chars, i))
                || chars
                    .iter()
                    .all(|&c| py::is_space(c) || BLANKS.contains(&c) || py::blank_mark(c)))
    {
        return Err(refuse());
    }
    Ok(py::strip(text).to_owned())
}

fn forbidden(c: char) -> bool {
    (c as u32) < 32 || c as u32 == 127
}

/// `game_name(value, stored)`: Steam's title, cleaned like a preset name rather than refused; saved names keep loading.
pub fn game_name(value: Option<&Value>, stored: bool) -> Result<String, Error> {
    let invalid = || eq_error("Invalid game name.");
    let Some(Value::String(text)) = value else {
        return Err(invalid());
    };
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > 128 || chars.iter().any(|&c| forbidden(c)) {
        return Err(invalid());
    }
    let cleaned: String = match stored {
        true => text.clone(),
        false => (0..chars.len())
            .filter(|&i| !disguising(&chars, i))
            .map(|i| chars[i])
            .collect(),
    };
    let stripped = py::strip(&cleaned);
    if stripped.is_empty() {
        return Err(invalid());
    }
    Ok(stripped.to_owned())
}

/// A file name from a preset name: letters, digits, emoji and other safe characters kept; each run of spaces and
/// characters unsafe in file names (Linux, FAT, NTFS: / \ : * ? " < > |, control and format characters) becomes one
/// `-`; private-use and unassigned characters dropped; no leading dot or `-`; cut to 60 characters between two
/// characters as drawn (never inside an emoji or a letter with its marks), else "preset". 1.2.0 kept only A-Z, a-z,
/// 0-9, _ and -. 60 characters are at most 240 bytes, so the longest name ("-1000.json" added) stays under the
/// 255-byte limit. Not normalised to NFC: Steam's keyboard already writes NFC, and Linux keeps the bytes as given.
pub fn slug(title: &str) -> String {
    // ZWJ joins emoji (👨‍👩‍👧); other format characters (bidi overrides) could disguise the name.
    let unsafe_char = |c: char| {
        "/\\:*?\"<>|".contains(c) || py::is_space(c) || (py::control_or_format(c) && c != ZWJ)
    };
    let mut out: Vec<char> = vec![];
    let mut run = false;
    for c in title.chars() {
        if !unsafe_char(c) {
            if c == ZWJ || !py::hides(c) {
                out.push(c);
                run = false;
            }
        } else if !run {
            out.push('-');
            run = true;
        }
    }
    // a joiner or mark left without the characters it joins would draw as nothing (`/‍/` gave `‍.json`)
    loop {
        let start = out
            .iter()
            .position(|c| !['-', '.'].contains(c))
            .unwrap_or(out.len());
        out.drain(..start);
        while out.last() == Some(&'-') {
            out.pop();
        }
        let kept = attached(&out);
        if kept.len() == out.len() {
            break;
        }
        out = kept;
    }
    let end = cut(&out, 60);
    let slug: String = out[..end].iter().collect();
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "preset".into()
    } else {
        slug.into()
    }
}

/// A character drawn on its own: not our `-`, a joiner or a mark.
fn base(c: char) -> bool {
    c != '-' && c != ZWJ && !py::mark(c)
}

/// The characters with each mark (variation selectors too) kept only after the character it belongs to, and each
/// ZWJ only between two such characters.
fn attached(chars: &[char]) -> Vec<char> {
    let mut out: Vec<char> = vec![];
    for (i, &c) in chars.iter().enumerate() {
        let after = out.last().is_some_and(|&p| base(p) || py::mark(p));
        let keep = match c {
            ZWJ => after && chars.get(i + 1).is_some_and(|&n| base(n)),
            c if py::mark(c) => after,
            _ => true,
        };
        if keep {
            out.push(c);
        }
    }
    out
}

/// The longest cut of at most n characters that does not split a character as drawn: a letter with its marks, an
/// emoji with its variation selector, skin tone or ZWJ sequence, or a flag's pair of regional indicators.
/// shortcut: Hangul jamo sequences and emoji tag sequences are not kept together, when names in those need it.
fn cut(chars: &[char], n: usize) -> usize {
    let regional = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
    let joins = |c: char| c == ZWJ || py::mark(c) || ('\u{1f3fb}'..='\u{1f3ff}').contains(&c);
    let boundary = |k: usize| {
        let (a, b) = (chars[k - 1], chars[k]);
        if joins(b) || a == ZWJ {
            return false;
        }
        if regional(a) && regional(b) {
            let run = chars[..k]
                .iter()
                .rev()
                .take_while(|&&c| regional(c))
                .count();
            return run % 2 == 0;
        }
        true
    };
    if chars.len() <= n {
        return chars.len();
    }
    (1..=n).rev().find(|&k| boundary(k)).unwrap_or(0)
}

#[cfg(test)]
mod tests;
