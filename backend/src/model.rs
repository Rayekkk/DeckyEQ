// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Versioned, bounded, portable presets and settings (DeckyEQ 1.x `deckyeq/model.py`). No process names or paths in
//! presets. The settings are JSON values as Python held them, so files keep their bytes and key order.

use std::sync::LazyLock;

use dk::Error;
use serde_json::{Map, Value, json};

use crate::py;
use crate::pyjson;

/// One source for limits shared with the frontend and the native stage.
pub static LIMITS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../deckyeq/limits.json")).expect("limits.json")
});
pub const MAX_PRESETS: usize = 64;
pub const MAX_IMPORT_BYTES: usize = 256 * 1024;
pub const SCHEMA_VERSION: i64 = 2;
pub const FILTER_TYPES: [&str; 3] = ["peaking", "lowshelf", "highshelf"];
pub const FACTORY_IDS: [&str; 5] = [
    "flat",
    "clear-voices",
    "more-bass",
    "go-s-original",
    "legion-go-2",
];
pub const MAX_GAMES: usize = 200;
const BLANKS: [char; 5] = ['\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}', '\u{2800}'];
const ZWJ: char = '\u{200d}';

/// The plugin's own error (`EQError`, a `ValueError`); its text is written for users.
pub fn eq_error(message: impl Into<String>) -> Error {
    Error::new("EQError", message)
}

/// A system audio tool could not be run or did not answer: the sound itself is unknown, not wrong.
pub fn tool_error(message: impl Into<String>) -> Error {
    Error::new("ToolError", message)
}

/// Our filter's node vanished (e.g. PipeWire restarted) while its process lives: start it again.
pub fn node_gone(message: impl Into<String>) -> Error {
    Error::new("NodeGone", message)
}

/// The output left (unplugged, or off its speaker port) while the filter started: wait for it, no error.
pub fn output_gone(message: impl Into<String>) -> Error {
    Error::new("OutputGone", message)
}

/// `isinstance(e, EQError)`.
pub fn is_eq(e: &Error) -> bool {
    matches!(
        e.name(),
        "EQError" | "ToolError" | "NodeGone" | "OutputGone"
    )
}

/// `isinstance(e, ValueError)`: the plugin's errors, damaged content, decoding errors.
pub fn is_value_error(e: &Error) -> bool {
    is_eq(e)
        || matches!(
            e.name(),
            "ValueError" | "Damaged" | "JSONDecodeError" | "UnicodeDecodeError" | "UnicodeError"
        )
}

/// A limit from limits.json: its value and its text as Python prints it (`12`, `0.2`).
#[derive(Clone)]
pub struct Limit {
    pub value: f64,
    pub text: String,
}

fn limit_of(value: &Value) -> Limit {
    Limit {
        value: py::number(value).expect("a number in limits.json"),
        text: py::str_of(value),
    }
}

/// `LIMITS[key]` of a two-number range.
pub fn span(key: &str) -> (Limit, Limit) {
    (limit_of(&LIMITS[key][0]), limit_of(&LIMITS[key][1]))
}

/// `float(LIMITS[key])`.
pub fn limit(key: &str) -> f64 {
    py::number(&LIMITS[key]).expect("a number in limits.json")
}

pub fn frequencies() -> Vec<f64> {
    LIMITS["frequencies"]
        .as_array()
        .expect("frequencies")
        .iter()
        .filter_map(py::number)
        .collect()
}

pub fn name_length() -> usize {
    LIMITS["name_length"].as_u64().expect("name_length") as usize
}

/// `number(value, low, high, label)`: a JSON number within the range, as a float.
pub fn number(value: Option<&Value>, low: &Limit, high: &Limit, label: &str) -> Result<f64, Error> {
    let inside = value
        .and_then(|v| v.as_number())
        .and_then(serde_json::Number::as_f64)
        .filter(|v| low.value <= *v && *v <= high.value);
    inside.ok_or_else(|| {
        eq_error(format!(
            "{label} must be a number between {} and {}.",
            low.text, high.text
        ))
    })
}

/// `frequency(value, legacy)`.
pub fn frequency(value: Option<&Value>, legacy: bool) -> Result<f64, Error> {
    let (low, high) = span("stable_frequency");
    let (wide_low, wide_high) = span("frequency");
    let hz = if legacy {
        number(value, &low, &high, "Frequency")?
    } else {
        number(value, &wide_low, &wide_high, "Frequency")?
    };
    // PipeWire's float32 biquads are unstable below ~6 Hz and just under Nyquist.
    // 0 Hz and >= 24 kHz become constant gains at 44.1/48 kHz and stay valid for old presets.
    if 0.0 < hz && hz < low.value {
        return Ok(low.value);
    }
    if high.value < hz && hz < limit("passthrough_frequency") {
        return Ok(high.value);
    }
    Ok(hz)
}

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

fn band(frequency: f64, gain: f64, q: f64, kind: &str, flat_order: bool) -> Value {
    match flat_order {
        true => json!({"frequency": frequency, "gain": gain, "q": q, "type": kind}),
        false => json!({"type": kind, "frequency": frequency, "gain": gain, "q": q}),
    }
}

fn eq_of(
    bands: Vec<Value>,
    bass: f64,
    treble: f64,
    preamp: f64,
    auto_headroom: bool,
    width: f64,
) -> Value {
    json!({"bands": bands, "bass": bass, "treble": treble, "preamp": preamp, "auto_headroom": auto_headroom,
           "width": width, "limiter": true})
}

pub fn flat_eq() -> Value {
    let q = limit("flat_q");
    let bands = frequencies()
        .into_iter()
        .map(|f| band(f, 0.0, q, "peaking", true))
        .collect();
    eq_of(bands, 0.0, 0.0, 0.0, true, 1.0)
}

/// Flat, with these gains on the ten default frequencies.
pub fn shaped_eq(gains: [f64; 10]) -> Value {
    let mut eq = flat_eq();
    for (band, gain) in eq["bands"]
        .as_array_mut()
        .expect("bands")
        .iter_mut()
        .zip(gains)
    {
        band["gain"] = json!(gain);
    }
    eq
}

/// GAZuOOT's original, using values actually parsed by PipeWire 1.6.8 (see model.py).
pub fn go_s_eq() -> Value {
    let specs = [
        ("lowshelf", 31.25, -10.0),
        ("peaking", 0.0, -4.0),
        ("peaking", 125.0, 5.0),
        ("peaking", 250.0, 5.0),
        ("peaking", 500.0, -5.0),
        ("highshelf", 1000.0, -5.0),
        ("peaking", 2000.0, -5.0),
        ("peaking", 40000.0, -5.0),
        ("highshelf", 48000.0, 0.0),
        ("peaking", 16000.0, 0.0),
    ];
    let bands = specs
        .iter()
        .map(|&(kind, f, g)| band(f, g, 1.0, kind, false))
        .collect();
    eq_of(bands, 0.0, 0.0, 8.0, false, 1.0)
}

/// My speaker tuning for the Legion Go 2, made from the Go S preset on the device.
pub fn legion_go_2_eq() -> Value {
    let specs = [
        ("lowshelf", 31.5, -3.5, 1.0),
        ("peaking", 63.0, 1.5, 1.4),
        ("peaking", 125.0, 4.5, 1.0),
        ("peaking", 250.0, 4.5, 1.0),
        ("peaking", 500.0, -4.0, 1.0),
        ("highshelf", 1000.0, -4.5, 1.0),
        ("peaking", 2000.0, -4.0, 1.0),
        ("peaking", 4000.0, 1.5, 1.4),
        ("peaking", 8000.0, 1.0, 1.4),
        ("peaking", 16000.0, 1.0, 1.0),
    ];
    let bands = specs
        .iter()
        .map(|&(kind, f, g, q)| band(f, g, q, kind, false))
        .collect();
    eq_of(bands, 2.5, 1.5, 8.0, false, 1.6)
}

const EQ_KEYS: [&str; 5] = ["bands", "bass", "treble", "preamp", "auto_headroom"];
const STAGE_KEYS: [&str; 2] = ["width", "limiter"]; // Added in 1.1; older presets get width 1.0, limiter on.

/// `validate_eq(value, legacy)`: the EQ in its stored form, or the first problem in Python's order.
pub fn validate_eq(value: Option<&Value>, legacy: bool) -> Result<Value, Error> {
    let unsupported = || eq_error("Unsupported EQ settings. Use a DeckyEQ preset.");
    let Some(Value::Object(map)) = value else {
        return Err(unsupported());
    };
    if !EQ_KEYS.iter().all(|k| map.contains_key(*k))
        || !map
            .keys()
            .all(|k| EQ_KEYS.contains(&k.as_str()) || STAGE_KEYS.contains(&k.as_str()))
    {
        return Err(unsupported());
    }
    let count = frequencies().len();
    let bands = match &map["bands"] {
        Value::Array(bands) if bands.len() == count => bands,
        _ => {
            return Err(eq_error(format!(
                "An EQ preset must contain exactly {count} bands."
            )));
        }
    };
    let (q_low, q_high) = span("q");
    let (gain_low, gain_high) = span("band_gain");
    let mut cleaned = vec![];
    for (i, item) in bands.iter().enumerate() {
        let required: &[&str] = if legacy {
            &["frequency", "gain", "q"]
        } else {
            &["frequency", "gain", "q", "type"]
        };
        let invalid = || eq_error(format!("Band {} is invalid.", i + 1));
        let Value::Object(band) = item else {
            return Err(invalid());
        };
        if band.len() != required.len() || !required.iter().all(|k| band.contains_key(*k)) {
            return Err(invalid());
        }
        let kind = match band.get("type") {
            None => "peaking", // Version 1 bands are all bells.
            Some(Value::String(k)) if FILTER_TYPES.contains(&k.as_str()) => FILTER_TYPES
                .iter()
                .find(|t| **t == k)
                .copied()
                .expect("listed"),
            Some(_) => {
                return Err(eq_error(format!(
                    "Band {} has an unsupported filter type.",
                    i + 1
                )));
            }
        };
        let mut q = number(band.get("q"), &q_low, &q_high, "Band Q")?;
        if kind != "peaking" {
            q = py::min(q, limit("shelf_q_max")); // A shelf's Q above this resonates.
        }
        let hz = frequency(band.get("frequency"), legacy)?;
        let gain = number(band.get("gain"), &gain_low, &gain_high, "Band gain")?;
        cleaned.push(band_value(kind, hz, gain, q));
    }
    let flag = |key: &str| match map.get(key) {
        None if STAGE_KEYS.contains(&key) => Some(true),
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    };
    let auto_headroom =
        flag("auto_headroom").ok_or_else(|| eq_error("Automatic headroom must be on or off."))?;
    let limiter = flag("limiter").ok_or_else(|| eq_error("The limiter must be on or off."))?;
    let (tone_low, tone_high) = span("tone_gain");
    let (pre_low, pre_high) = span("preamp");
    let pre_high = if legacy {
        Limit {
            value: 0.0,
            text: "0".into(),
        }
    } else {
        pre_high
    };
    let bass = number(map.get("bass"), &tone_low, &tone_high, "Bass")?;
    let treble = number(map.get("treble"), &tone_low, &tone_high, "Treble")?;
    let preamp = number(map.get("preamp"), &pre_low, &pre_high, "Preamp")?;
    let (width_low, width_high) = span("width");
    let width = match map.get("width") {
        None => 1.0,
        some => number(some, &width_low, &width_high, "Stereo width")?,
    };
    Ok(
        json!({"bands": cleaned, "bass": bass, "treble": treble, "preamp": preamp, "auto_headroom": auto_headroom,
              "width": width, "limiter": limiter}),
    )
}

fn band_value(kind: &str, frequency: f64, gain: f64, q: f64) -> Value {
    json!({"type": kind, "frequency": frequency, "gain": gain, "q": q})
}

/// Steam app ids, including the large ones of non-Steam shortcuts (`[0-9]{1,20}`).
pub fn is_appid(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

fn is_preset_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
}

/// `initial_state()`. scope: "" for the everyday sound, or the app id of the running game that has its own sound.
pub fn initial_state() -> Value {
    json!({"version": SCHEMA_VERSION, "enabled": false, "target": "", "speakers_only": true, "boost": 0.0,
           "selected": "flat", "working": flat_eq(), "presets": [], "scope": "", "games": {}, "outside": null})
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

/// `validate_state(value)`: the settings in the current format, or the first problem in Python's order.
pub fn validate_state(value: &Value) -> Result<Value, Error> {
    let Value::Object(map) = value else {
        return Err(eq_error("Unsupported settings version."));
    };
    let version = map
        .get("version")
        .filter(|v| py::is_int(v))
        .and_then(Value::as_i64);
    if !matches!(version, Some(1) | Some(SCHEMA_VERSION)) {
        return Err(eq_error("Unsupported settings version."));
    }
    let legacy = version == Some(1);
    let mut result = initial_state();
    for key in ["enabled", "speakers_only"] {
        let Some(Value::Bool(b)) = map.get(key) else {
            return Err(eq_error(format!("Invalid {key} setting.")));
        };
        result[key] = json!(b);
    }
    match map.get("target") {
        Some(Value::String(t))
            if t.chars().count() <= 512 && !t.chars().any(|c| (c as u32) < 32) =>
        {
            result["target"] = json!(t);
        }
        _ => return Err(eq_error("Invalid audio output.")),
    }
    let (boost_low, boost_high) = span("boost");
    let zero = json!(0.0);
    result["boost"] = json!(number(
        Some(map.get("boost").unwrap_or(&zero)),
        &boost_low,
        &boost_high,
        "Volume boost"
    )?);
    result["working"] = validate_eq(map.get("working"), legacy)?;
    let items = match map.get("presets") {
        Some(Value::Array(items)) if items.len() <= MAX_PRESETS => items,
        _ => return Err(eq_error("Invalid preset library.")),
    };
    let mut ids: Vec<String> = FACTORY_IDS.iter().map(|s| (*s).to_owned()).collect();
    let mut presets = vec![];
    for item in items {
        let id = match item.get("id") {
            Some(Value::String(id)) if item.is_object() && is_preset_id(id) => id.clone(),
            _ => return Err(eq_error("Invalid preset identity.")),
        };
        if ids.contains(&id) {
            return Err(eq_error("Duplicate preset identity."));
        }
        ids.push(id.clone());
        let name = name(item.get("name"), true)?;
        let eq = validate_eq(item.get("eq"), legacy)?;
        presets.push(json!({"id": id, "name": name, "eq": eq}));
    }
    result["presets"] = Value::Array(presets);
    match map.get("selected") {
        Some(Value::String(s)) if ids.contains(s) => result["selected"] = json!(s),
        _ => return Err(eq_error("The selected preset is missing.")),
    }
    let sound = |item: Option<&Value>| -> Result<Value, Error> {
        let selected = match item.and_then(|i| i.get("selected")) {
            Some(Value::String(s)) if item.is_some_and(Value::is_object) && ids.contains(s) => {
                s.clone()
            }
            _ => "flat".to_owned(),
        };
        let working = validate_eq(
            item.filter(|i| i.is_object())
                .and_then(|i| i.get("working")),
            legacy,
        )?;
        Ok(json!({"selected": selected, "working": working}))
    };
    let empty = json!({});
    let games = match map.get("games").unwrap_or(&empty) {
        Value::Object(games) if games.len() <= MAX_GAMES => games,
        _ => return Err(eq_error("Invalid game sounds.")),
    };
    let mut cleaned = Map::new();
    for (appid, item) in games {
        if !is_appid(appid) || !item.is_object() {
            return Err(eq_error("Invalid game sound."));
        }
        let name = game_name(item.get("name"), true)?;
        let mut game = json!({"name": name});
        let Value::Object(sound) = sound(Some(item))? else {
            unreachable!()
        };
        game.as_object_mut().expect("an object").extend(sound);
        cleaned.insert(appid.clone(), game);
    }
    result["games"] = Value::Object(cleaned);
    let scope = match map.get("scope") {
        None => "",
        Some(Value::String(s)) if s.is_empty() || result["games"].get(s).is_some() => s.as_str(),
        Some(_) => return Err(eq_error("The active game sound is missing.")),
    };
    result["scope"] = json!(scope);
    let outside = map.get("outside").filter(|o| !o.is_null());
    if outside.is_none() != scope.is_empty() {
        return Err(eq_error("The everyday sound is missing."));
    }
    result["outside"] = match outside {
        None => Value::Null,
        some => sound(some)?,
    };
    Ok(result)
}

/// `switch_scope(state, scope)`: make scope's sound the active one, putting the current one back where it belongs.
pub fn switch_scope(state: &mut Value, scope: &str) {
    if state["scope"] == scope {
        return;
    }
    let current =
        json!({"selected": state["selected"].clone(), "working": state["working"].clone()});
    let old = state["scope"].as_str().unwrap_or_default().to_owned();
    if old.is_empty() {
        state["outside"] = current;
    } else if let Some(game) = state["games"].get_mut(&old) {
        let game = game.as_object_mut().expect("a game");
        for (k, v) in current.as_object().expect("an object") {
            game.insert(k.clone(), v.clone());
        }
    }
    let sound = if scope.is_empty() {
        state["outside"].clone()
    } else {
        state["games"][scope].clone()
    };
    state["selected"] = sound["selected"].clone();
    state["working"] = sound["working"].clone();
    state["scope"] = json!(scope);
    if scope.is_empty() {
        state["outside"] = Value::Null;
    }
}

/// `presets(state)`: the factory presets, then the user's.
pub fn presets(state: &Value) -> Vec<Value> {
    let mut list = vec![
        json!({"id": "flat", "name": "Flat", "eq": flat_eq(), "factory": true}),
        json!({"id": "clear-voices", "name": "Clear voices",
               "eq": shaped_eq([0.0, 0.0, -2.0, -2.0, 0.0, 1.0, 3.0, 3.0, 1.0, 0.0]), "factory": true,
               "description": "Brings dialogue forward: a little less boom, more presence around 2–4 kHz."}),
        json!({"id": "more-bass", "name": "More bass",
               "eq": shaped_eq([0.0, 2.0, 5.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]), "factory": true,
               "description": "Fuller low end where small speakers can still play it, around 100–250 Hz."}),
        json!({"id": "go-s-original", "name": "Legion Go S", "eq": go_s_eq(), "factory": true,
               "description": "Community speaker preset by GAZuOOT for the Legion Go S. If it sounds squashed, lower Input level under Equalizer."}),
        // Also sets the (global) Volume boost it was tuned with, when chosen.
        json!({"id": "legion-go-2", "name": "Legion Go 2", "eq": legion_go_2_eq(), "factory": true, "boost": 9.0,
               "description": "Speaker tuning for the Legion Go 2. Choosing it also sets Volume boost to 9 dB."}),
    ];
    list.extend(state["presets"].as_array().cloned().unwrap_or_default());
    list
}

/// `selected_preset(state, preset_id)`: the preset with that id (the selected one when None).
pub fn selected_preset(state: &Value, id: Option<&Value>) -> Result<Value, Error> {
    let id = id.filter(|v| !v.is_null()).unwrap_or(&state["selected"]);
    presets(state)
        .into_iter()
        .find(|p| py::eq(&p["id"], id))
        .ok_or_else(|| eq_error("Preset no longer exists. Try again."))
}

/// `create_preset(state, title, eq)`: a new user preset, its name made unique.
pub fn create_preset(state: &mut Value, title: Option<&Value>, eq: &Value) -> Result<Value, Error> {
    if state["presets"].as_array().map_or(0, Vec::len) >= MAX_PRESETS {
        return Err(eq_error(
            "The preset library is full. Delete some presets first.",
        ));
    }
    let title = name(title, false)?;
    let used: Vec<String> = presets(state)
        .iter()
        .map(|p| py::casefold(p["name"].as_str().unwrap_or_default()))
        .collect();
    let (mut candidate, mut index) = (title.clone(), 2);
    while used.contains(&py::casefold(&candidate)) {
        let suffix = format!(" ({index})");
        let room = name_length().saturating_sub(suffix.chars().count());
        candidate = format!("{}{suffix}", py::head(&title, room));
        index += 1;
    }
    let item =
        json!({"id": py::uuid4_hex(), "name": candidate, "eq": validate_eq(Some(eq), false)?});
    state["presets"]
        .as_array_mut()
        .expect("presets")
        .push(item.clone());
    Ok(item)
}

/// `decode_import(text)`: the presets of a preset file or bank, as (name, eq).
pub fn decode_import(text: &str) -> Result<Vec<(String, Value)>, Error> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(eq_error(format!(
            "Preset files must be no larger than {} KiB.",
            MAX_IMPORT_BYTES / 1024
        )));
    }
    // As deep as Python reads it, on a stack that holds that: the parse and the value it builds (dropping it
    // recurses too) stay on that thread.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(pyjson::DEEP_STACK)
            .spawn_scoped(scope, || presets_of(text))
            .map(|thread| {
                thread
                    .join()
                    .expect("decoding a preset file does not panic")
            })
    })?
}

fn presets_of(text: &str) -> Result<Vec<(String, Value)>, Error> {
    let constant = |_: &str| -> Result<Value, Error> {
        Err(eq_error("Non-finite JSON values are not allowed."))
    };
    let pairs = |pairs: Vec<(String, Value)>| -> Result<Value, Error> {
        let mut map = Map::new();
        for (key, value) in pairs {
            if map.contains_key(&key) {
                return Err(eq_error("Duplicate JSON keys are not allowed."));
            }
            map.insert(key, value);
        }
        Ok(Value::Object(map))
    };
    let options = pyjson::Options {
        constant: Some(&constant),
        pairs: Some(&pairs),
        max_depth: pyjson::MAX_DEPTH,
    };
    let value = pyjson::loads_with(text.trim_start_matches('\u{feff}'), &options)
        .map_err(|e| eq_error(format!("Invalid preset JSON: {}", py::head(&e.text(), 160))))?;
    let version = value
        .get("version")
        .filter(|v| py::is_int(v))
        .and_then(Value::as_i64);
    if !value.is_object() || !matches!(version, Some(1) | Some(SCHEMA_VERSION)) {
        return Err(eq_error("Unsupported preset file version."));
    }
    let legacy = version == Some(1);
    let single;
    let items = match value.get("format").and_then(Value::as_str) {
        Some("deckyeq-preset") => {
            single = vec![value.get("preset").cloned().unwrap_or(Value::Null)];
            Some(&single)
        }
        Some("deckyeq-bank") => value.get("presets").and_then(Value::as_array),
        _ => return Err(eq_error("This is not a DeckyEQ preset file.")),
    };
    let items = items
        .filter(|items| (1..=MAX_PRESETS).contains(&items.len()))
        .ok_or_else(|| {
            eq_error(format!(
                "A preset bank must contain 1–{MAX_PRESETS} presets."
            ))
        })?;
    let mut output = vec![];
    for item in items {
        if !item.is_object() {
            return Err(eq_error("Invalid preset entry."));
        }
        let name = name(item.get("name"), false)?;
        output.push((name, validate_eq(item.get("eq"), legacy)?));
    }
    Ok(output)
}

/// `portable(eq)`: the EQ as written to disk, width and limiter only when changed, so DeckyEQ 1.0 still reads it.
pub fn portable(eq: &Value) -> Value {
    let defaults = [("width", json!(1.0)), ("limiter", json!(true))];
    let map = eq.as_object().expect("an EQ");
    Value::Object(
        map.iter()
            .filter(|(k, v)| {
                !defaults
                    .iter()
                    .any(|(d, default)| d == k && py::eq(v, default))
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

/// `portable_state(state)`: unused keys left out (1.0 ignores unknown ones anyway).
pub fn portable_state(state: &Value) -> Value {
    let map = state.as_object().expect("settings");
    let mut kept: Map<String, Value> = map
        .iter()
        .filter(|(k, v)| match k.as_str() {
            "boost" | "scope" | "games" => py::truthy(v),
            "outside" => !v.is_null(),
            _ => true,
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    kept.insert("working".into(), portable(&state["working"]));
    let presets = state["presets"].as_array().cloned().unwrap_or_default();
    kept.insert(
        "presets".into(),
        Value::Array(
            presets
                .into_iter()
                .map(|mut p| {
                    p["eq"] = portable(&p["eq"]);
                    p
                })
                .collect(),
        ),
    );
    if py::truthy(&state["games"]) {
        let games = state["games"].as_object().expect("games");
        let games = games
            .iter()
            .map(|(k, g)| {
                let mut g = g.clone();
                g["working"] = portable(&g["working"]);
                (k.clone(), g)
            })
            .collect();
        kept.insert("games".into(), Value::Object(games));
    }
    if py::truthy(&state["outside"]) {
        let mut outside = state["outside"].clone();
        outside["working"] = portable(&outside["working"]);
        kept.insert("outside".into(), outside);
    }
    Value::Object(kept)
}

/// `export_document(state, all_presets)`.
pub fn export_document(state: &Value, all: bool) -> Result<Value, Error> {
    if all {
        // A bank contains the saved library; include Flat so an empty library is portable too.
        let saved = state["presets"].as_array().cloned().unwrap_or_default();
        let items = match saved.is_empty() {
            true => vec![selected_preset(&initial_state(), None)?],
            false => saved,
        };
        let presets: Vec<Value> = items
            .iter()
            .map(|p| json!({"name": p["name"].clone(), "eq": portable(&p["eq"])}))
            .collect();
        return Ok(
            json!({"format": "deckyeq-bank", "version": SCHEMA_VERSION, "presets": presets}),
        );
    }
    let name = selected_preset(state, None)?["name"].clone();
    Ok(
        json!({"format": "deckyeq-preset", "version": SCHEMA_VERSION,
              "preset": {"name": name, "eq": portable(&state["working"])}}),
    )
}

#[cfg(test)]
mod tests;
