// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Versioned, bounded, portable presets and settings. No process names or paths in presets.
//!
//! Every [`EqSettings`] is within the limits: it is read by [`EqSettings::read`] or built in. Files keep the format of
//! DeckyEQ 1.x, and keys this version does not know stay in the settings file.

use std::sync::LazyLock;

use dk::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::names::{folded, game_name, name};

/// limits.json, shared with the frontend and the native stage.
#[derive(Deserialize)]
pub struct Limits {
    pub frequencies: Vec<f64>,
    frequency: [f64; 2],
    stable_frequency: [f64; 2],
    passthrough_frequency: f64,
    band_gain: [f64; 2],
    q: [f64; 2],
    pub shelf_q_max: f64,
    tone_gain: [f64; 2],
    pub bass_frequency: f64,
    pub treble_frequency: f64,
    preamp: [f64; 2],
    pub name_length: usize,
    flat_q: f64,
    pub sample_rate: f64,
    width: [f64; 2],
    pub boost: [f64; 2],
    pub limiter_allowance: f64,
    pub limiter_ceiling: f64,
    pub limiter_release: f64,
}

pub static LIMITS: LazyLock<Limits> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../deckyeq/limits.json")).expect("limits.json")
});
pub const MAX_PRESETS: usize = 64;
pub const MAX_IMPORT_BYTES: usize = 256 * 1024;
pub const SCHEMA_VERSION: i64 = 2;
pub const MAX_GAMES: usize = 200;
/// The preset a sound falls back to.
pub const FLAT: &str = "flat";

/// A number within the range, both ends included.
pub fn in_range(value: Option<f64>, [low, high]: [f64; 2], label: &str) -> Result<f64, Error> {
    value.filter(|v| low <= *v && *v <= high).ok_or_else(|| {
        Error::refusal(format!(
            "{label} must be a number between {low} and {high}."
        ))
    })
}

fn number(object: &Map<String, Value>, key: &str) -> Option<f64> {
    object.get(key).and_then(Value::as_f64)
}

fn frequency(value: Option<f64>, legacy: bool) -> Result<f64, Error> {
    let stable = LIMITS.stable_frequency;
    let range = if legacy { stable } else { LIMITS.frequency };
    let hz = in_range(value, range, "Frequency")?;
    // PipeWire's float32 biquads are unstable below ~6 Hz and just under Nyquist.
    // 0 Hz and >= 24 kHz become constant gains at 44.1/48 kHz and stay valid for old presets.
    Ok(if hz > 0.0 && hz < LIMITS.passthrough_frequency {
        hz.clamp(stable[0], stable[1])
    } else {
        hz
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterKind {
    Peaking,
    Lowshelf,
    Highshelf,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Band {
    #[serde(rename = "type")]
    pub kind: FilterKind,
    pub frequency: f64,
    pub gain: f64,
    pub q: f64,
}

/// What the equalizer does to a sound; a preset without its name.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EqSettings {
    pub bands: Vec<Band>,
    pub bass: f64,
    pub treble: f64,
    /// The input level.
    pub preamp: f64,
    /// Kept for DeckyEQ 1.0, which reads it; the headroom is always automatic.
    pub auto_headroom: bool,
    pub width: f64,
    /// Kept for DeckyEQ 1.1, like auto_headroom.
    pub limiter: bool,
}

const EQ_KEYS: [&str; 5] = ["bands", "bass", "treble", "preamp", "auto_headroom"];
const STAGE_KEYS: [&str; 2] = ["width", "limiter"]; // Added in 1.1; older presets get width 1.0, limiter on.

impl EqSettings {
    pub fn flat() -> Self {
        Self::shaped([0.0; 10])
    }

    /// Flat, with these gains on the ten default frequencies.
    fn shaped(gains: [f64; 10]) -> Self {
        let bands = LIMITS.frequencies.iter().zip(gains);
        let bands = bands.map(|(&frequency, gain)| Band {
            kind: FilterKind::Peaking,
            frequency,
            gain,
            q: LIMITS.flat_q,
        });
        Self {
            bands: bands.collect(),
            bass: 0.0,
            treble: 0.0,
            preamp: 0.0,
            auto_headroom: true,
            width: 1.0,
            limiter: true,
        }
    }

    /// GAZuOOT's original, using values actually parsed by PipeWire 1.6.8.
    fn go_s() -> Self {
        use FilterKind::{Highshelf, Lowshelf, Peaking};
        let bands = [
            (Lowshelf, 31.25, -10.0),
            (Peaking, 0.0, -4.0),
            (Peaking, 125.0, 5.0),
            (Peaking, 250.0, 5.0),
            (Peaking, 500.0, -5.0),
            (Highshelf, 1000.0, -5.0),
            (Peaking, 2000.0, -5.0),
            (Peaking, 40000.0, -5.0),
            (Highshelf, 48000.0, 0.0),
            (Peaking, 16000.0, 0.0),
        ];
        let bands = bands.map(|(kind, frequency, gain)| Band {
            kind,
            frequency,
            gain,
            q: 1.0,
        });
        Self {
            bands: bands.into(),
            preamp: 8.0,
            auto_headroom: false,
            ..Self::flat()
        }
    }

    /// My speaker tuning for the Legion Go 2, made from the Go S preset on the device.
    fn legion_go_2() -> Self {
        use FilterKind::{Highshelf, Lowshelf, Peaking};
        let bands = [
            (Lowshelf, 31.5, -3.5, 1.0),
            (Peaking, 63.0, 1.5, 1.4),
            (Peaking, 125.0, 4.5, 1.0),
            (Peaking, 250.0, 4.5, 1.0),
            (Peaking, 500.0, -4.0, 1.0),
            (Highshelf, 1000.0, -4.5, 1.0),
            (Peaking, 2000.0, -4.0, 1.0),
            (Peaking, 4000.0, 1.5, 1.4),
            (Peaking, 8000.0, 1.0, 1.4),
            (Peaking, 16000.0, 1.0, 1.0),
        ];
        let bands = bands.map(|(kind, frequency, gain, q)| Band {
            kind,
            frequency,
            gain,
            q,
        });
        Self {
            bands: bands.into(),
            bass: 2.5,
            treble: 1.5,
            preamp: 8.0,
            auto_headroom: false,
            width: 1.6,
            limiter: true,
        }
    }

    /// The EQ of a file or of the panel, or the first problem in it. `legacy`: format 1, whose bands are all bells.
    pub fn read(value: Option<&Value>, legacy: bool) -> Result<Self, Error> {
        let map = value
            .and_then(Value::as_object)
            .filter(|map| {
                let known = |k: &String| [&EQ_KEYS[..], &STAGE_KEYS].concat().contains(&k.as_str());
                EQ_KEYS.iter().all(|k| map.contains_key(*k)) && map.keys().all(known)
            })
            .ok_or_else(|| Error::refusal("Unsupported EQ settings. Use a DeckyEQ preset."))?;
        let count = LIMITS.frequencies.len();
        let bands = map["bands"]
            .as_array()
            .filter(|bands| bands.len() == count)
            .ok_or_else(|| {
                Error::refusal(format!("An EQ preset must contain exactly {count} bands."))
            })?;
        let bands = (1..)
            .zip(bands)
            .map(|(number, band)| Band::read(band, number, legacy))
            .collect::<Result<_, _>>()?;
        let flag = |key: &str| match map.get(key) {
            None => Some(true), // auto_headroom is there: checked above
            Some(value) => value.as_bool(),
        };
        let auto_headroom = flag("auto_headroom")
            .ok_or_else(|| Error::refusal("Automatic headroom must be on or off."))?;
        let limiter =
            flag("limiter").ok_or_else(|| Error::refusal("The limiter must be on or off."))?;
        let [low, high] = LIMITS.preamp;
        let preamp = [low, if legacy { 0.0 } else { high }];
        Ok(Self {
            bands,
            bass: in_range(number(map, "bass"), LIMITS.tone_gain, "Bass")?,
            treble: in_range(number(map, "treble"), LIMITS.tone_gain, "Treble")?,
            preamp: in_range(number(map, "preamp"), preamp, "Preamp")?,
            auto_headroom,
            width: match map.get("width") {
                None => 1.0,
                Some(width) => in_range(width.as_f64(), LIMITS.width, "Stereo width")?,
            },
            limiter,
        })
    }

    /// As written to disk: width and limiter only when changed, so DeckyEQ 1.0 still reads it.
    pub fn portable(&self) -> Value {
        let mut value = json!(self);
        let map = value.as_object_mut().expect("a struct");
        if self.width == 1.0 {
            map.shift_remove("width");
        }
        if self.limiter {
            map.shift_remove("limiter");
        }
        value
    }
}

impl Band {
    fn read(value: &Value, number_of: usize, legacy: bool) -> Result<Self, Error> {
        let keys: &[&str] = match legacy {
            true => &["frequency", "gain", "q"],
            false => &["frequency", "gain", "q", "type"],
        };
        let band = value
            .as_object()
            .filter(|band| band.len() == keys.len() && keys.iter().all(|k| band.contains_key(*k)))
            .ok_or_else(|| Error::refusal(format!("Band {number_of} is invalid.")))?;
        let kind = match band.get("type") {
            None => FilterKind::Peaking,
            Some(kind) => Some(kind)
                .filter(|kind| kind.is_string())
                .and_then(|kind| FilterKind::deserialize(kind).ok())
                .ok_or_else(|| {
                    Error::refusal(format!("Band {number_of} has an unsupported filter type."))
                })?,
        };
        let mut q = in_range(number(band, "q"), LIMITS.q, "Band Q")?;
        if kind != FilterKind::Peaking {
            q = q.min(LIMITS.shelf_q_max); // A shelf's Q above this resonates.
        }
        Ok(Self {
            kind,
            q,
            frequency: frequency(number(band, "frequency"), legacy)?,
            gain: in_range(number(band, "gain"), LIMITS.band_gain, "Band gain")?,
        })
    }
}

/// What a built-in preset has beyond a user's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Builtin {
    description: Option<&'static str>,
    /// The Volume boost it was tuned with, set when it is chosen.
    pub boost: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub eq: EqSettings,
    pub builtin: Option<Builtin>,
    /// Keys of the settings file this version does not know.
    rest: Map<String, Value>,
}

impl Preset {
    /// A preset of the user's.
    pub fn new(id: String, name: String, eq: EqSettings) -> Self {
        Self {
            id,
            name,
            eq,
            builtin: None,
            rest: Map::new(),
        }
    }

    fn read(value: &Value, legacy: bool) -> Result<Self, Error> {
        let id = text(value, "id").filter(|id| is_preset_id(id));
        let (Some(id), Some(map)) = (id, value.as_object()) else {
            return Err(Error::refusal("Invalid preset identity."));
        };
        let name = name(text(value, "name").unwrap_or_default(), true)?;
        let eq = EqSettings::read(map.get("eq"), legacy)?;
        Ok(Self {
            rest: unknown(map, &["id", "name", "eq"]),
            ..Self::new(id.to_owned(), name, eq)
        })
    }

    fn portable(&self) -> Value {
        let known = json!({"id": self.id, "name": self.name, "eq": self.eq.portable()});
        with_unknown(known, &self.rest)
    }

    /// As the panel shows it.
    pub fn json(&self) -> Value {
        let mut preset = json!({"id": self.id, "name": self.name, "eq": self.eq});
        if let Some(builtin) = self.builtin {
            preset["factory"] = json!(true);
            if let Some(boost) = builtin.boost {
                preset["boost"] = json!(boost);
            }
            if let Some(description) = builtin.description {
                preset["description"] = json!(description);
            }
        }
        preset
    }
}

static BUILTINS: LazyLock<Vec<Preset>> = LazyLock::new(|| {
    let builtin = |id: &str, name: &str, eq, boost, description| Preset {
        builtin: Some(Builtin { description, boost }),
        ..Preset::new(id.into(), name.into(), eq)
    };
    vec![
        builtin(FLAT, "Flat", EqSettings::flat(), None, None),
        builtin(
            "clear-voices",
            "Clear voices",
            EqSettings::shaped([0.0, 0.0, -2.0, -2.0, 0.0, 1.0, 3.0, 3.0, 1.0, 0.0]),
            None,
            Some("Brings dialogue forward: a little less boom, more presence around 2–4 kHz."),
        ),
        builtin(
            "more-bass",
            "More bass",
            EqSettings::shaped([0.0, 2.0, 5.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            None,
            Some("Fuller low end where small speakers can still play it, around 100–250 Hz."),
        ),
        builtin(
            "go-s-original",
            "Legion Go S",
            EqSettings::go_s(),
            None,
            Some(
                "Community speaker preset by GAZuOOT for the Legion Go S. If it sounds squashed, lower Input level under Equalizer.",
            ),
        ),
        builtin(
            "legion-go-2",
            "Legion Go 2",
            EqSettings::legion_go_2(),
            Some(9.0),
            Some(
                "Speaker tuning for the Legion Go 2. Choosing it also sets Volume boost to 9 dB, except in a game's own sound.",
            ),
        ),
    ]
});

/// What plays: an EQ and the preset it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// The preset's id.
    pub selected: String,
    pub working: EqSettings,
}

impl Sound {
    /// `known`: the ids of all presets; a sound whose preset is gone falls back to Flat's name, not to its sound.
    fn read(value: &Value, legacy: bool, known: &[&str]) -> Result<Self, Error> {
        let selected = text(value, "selected").filter(|id| known.contains(id));
        Ok(Self {
            selected: selected.unwrap_or(FLAT).to_owned(),
            working: EqSettings::read(value.get("working"), legacy)?,
        })
    }
}

/// A game with its own sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub appid: String,
    pub name: String,
    /// Its sound when it last ended; while it runs, [`State::sound`] is newer.
    pub sound: Sound,
    /// Switched off: the sound is kept, the game plays the everyday one.
    pub off: bool,
    /// Keys of the settings file this version does not know.
    rest: Map<String, Value>,
}

impl Game {
    pub fn new(appid: String, name: String, sound: Sound) -> Self {
        Self {
            appid,
            name,
            sound,
            off: false,
            rest: Map::new(),
        }
    }
}

/// The settings.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub enabled: bool,
    /// The name of the output, "" before the first choice.
    pub target: String,
    pub speakers_only: bool,
    /// The Volume boost, in no preset: the device is quiet, not the sound.
    pub boost: f64,
    /// The user's Volume boost, while the everyday sound's preset has set its own and nobody has moved it since.
    pub boost_before: Option<f64>,
    /// What plays now: the everyday sound, or that of the game in `scope`.
    pub sound: Sound,
    pub presets: Vec<Preset>,
    /// "" for the everyday sound, or the app id of the running game that has its own sound.
    pub scope: String,
    pub games: Vec<Game>,
    /// The everyday sound while a game's plays.
    pub outside: Option<Sound>,
    /// Keys of the settings file this version does not know.
    rest: Map<String, Value>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            enabled: false,
            target: String::new(),
            speakers_only: true,
            boost: 0.0,
            boost_before: None,
            sound: Sound {
                selected: FLAT.into(),
                working: EqSettings::flat(),
            },
            presets: vec![],
            scope: String::new(),
            games: vec![],
            outside: None,
            rest: Map::new(),
        }
    }
}

const STATE_KEYS: [&str; 12] = [
    "version",
    "enabled",
    "target",
    "speakers_only",
    "boost",
    "boost_before",
    "selected",
    "working",
    "presets",
    "scope",
    "games",
    "outside",
];

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn unknown(map: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    let rest = map.iter().filter(|(k, _)| !known.contains(&k.as_str()));
    rest.map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn with_unknown(mut known: Value, rest: &Map<String, Value>) -> Value {
    let map = known.as_object_mut().expect("an object");
    map.extend(rest.clone());
    known
}

/// Whether the file is of format 1 (`Some(true)`) or 2; `None` for any other.
fn legacy(file: &Value) -> Option<bool> {
    match file.get("version").and_then(Value::as_i64) {
        Some(1) => Some(true),
        Some(SCHEMA_VERSION) => Some(false),
        _ => None,
    }
}

/// Steam app ids, including the large ones of non-Steam shortcuts.
pub fn is_appid(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

fn is_preset_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
}

/// The name of an audio output.
pub fn output_name(name: Option<&str>) -> Result<String, Error> {
    name.filter(|n| n.chars().count() <= 512 && n.chars().all(|c| c >= ' '))
        .map(str::to_owned)
        .ok_or_else(|| Error::refusal("Invalid audio output."))
}

impl State {
    /// The settings of a file of either format, or the first problem in it.
    pub fn read(value: &Value) -> Result<Self, Error> {
        let (Some(map), Some(legacy)) = (value.as_object(), legacy(value)) else {
            return Err(Error::refusal("Unsupported settings version."));
        };
        let flag = |key: &str| {
            let flag = map.get(key).and_then(Value::as_bool);
            flag.ok_or_else(|| Error::refusal(format!("Invalid {key} setting.")))
        };
        let (enabled, speakers_only) = (flag("enabled")?, flag("speakers_only")?);
        let target = output_name(text(value, "target"))?;
        let number = |key: &str| map.get(key).and_then(Value::as_f64);
        let boost = match map.get("boost") {
            None => 0.0,
            Some(boost) => in_range(boost.as_f64(), LIMITS.boost, "Volume boost")?,
        };
        let working = EqSettings::read(map.get("working"), legacy)?;
        let items = map
            .get("presets")
            .and_then(Value::as_array)
            .filter(|items| items.len() <= MAX_PRESETS)
            .ok_or_else(|| Error::refusal("Invalid preset library."))?;
        let mut presets: Vec<Preset> = vec![];
        for item in items {
            let preset = Preset::read(item, legacy)?;
            if presets.iter().any(|p| p.id == preset.id) {
                return Err(Error::refusal("Duplicate preset identity."));
            }
            presets.push(preset);
        }
        let ids: Vec<&str> = BUILTINS
            .iter()
            .chain(&presets)
            .map(|p| p.id.as_str())
            .collect();
        let selected = text(value, "selected")
            .filter(|id| ids.contains(id))
            .ok_or_else(|| Error::refusal("The selected preset is missing."))?
            .to_owned();
        let games = match map.get("games") {
            None => vec![],
            Some(Value::Object(games)) if games.len() <= MAX_GAMES => games
                .iter()
                .map(|(appid, game)| {
                    let Some(map) = game.as_object().filter(|_| is_appid(appid)) else {
                        return Err(Error::refusal("Invalid game sound."));
                    };
                    let name = game_name(text(game, "name").unwrap_or_default(), true)?;
                    Ok(Game {
                        off: map.get("off") == Some(&json!(true)),
                        rest: unknown(map, &["name", "selected", "working", "off"]),
                        ..Game::new(appid.clone(), name, Sound::read(game, legacy, &ids)?)
                    })
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(Error::refusal("Invalid game sounds.")),
        };
        let scope = match map.get("scope") {
            None => Some(""),
            Some(scope) => scope
                .as_str()
                .filter(|s| s.is_empty() || games.iter().any(|g| g.appid == *s)),
        };
        let scope = scope
            .ok_or_else(|| Error::refusal("The active game sound is missing."))?
            .to_owned();
        let outside = map.get("outside").filter(|o| !o.is_null());
        if outside.is_none() != scope.is_empty() {
            return Err(Error::refusal("The everyday sound is missing."));
        }
        let outside = outside.map(|o| Sound::read(o, legacy, &ids)).transpose()?;
        Ok(Self {
            enabled,
            target,
            speakers_only,
            boost,
            boost_before: in_range(number("boost_before"), LIMITS.boost, "Volume boost").ok(),
            sound: Sound { selected, working },
            presets,
            scope,
            games,
            outside,
            rest: unknown(map, &STATE_KEYS),
        })
    }

    /// As written to disk: what is not used is left out.
    pub fn portable(&self) -> Value {
        let mut state = json!({"version": SCHEMA_VERSION, "enabled": self.enabled, "target": self.target,
                               "speakers_only": self.speakers_only});
        if self.boost != 0.0 {
            state["boost"] = json!(self.boost);
        }
        if let Some(before) = self.boost_before {
            state["boost_before"] = json!(before);
        }
        state["selected"] = json!(self.sound.selected);
        state["working"] = self.sound.working.portable();
        state["presets"] = self.presets.iter().map(Preset::portable).collect();
        if !self.scope.is_empty() {
            state["scope"] = json!(self.scope);
        }
        if !self.games.is_empty() {
            let games = self.games.iter().map(|game| {
                let mut sound = json!({"name": game.name, "selected": game.sound.selected,
                                       "working": game.sound.working.portable()});
                if game.off {
                    sound["off"] = json!(true);
                }
                (game.appid.clone(), with_unknown(sound, &game.rest))
            });
            state["games"] = Value::Object(games.collect());
        }
        if let Some(outside) = &self.outside {
            state["outside"] =
                json!({"selected": outside.selected, "working": outside.working.portable()});
        }
        with_unknown(state, &self.rest)
    }

    pub fn game(&self, appid: &str) -> Option<&Game> {
        self.games.iter().find(|g| g.appid == appid)
    }

    /// Makes the sound of `scope`, a game in `games` or "", the one that plays, putting the current one back where it
    /// belongs.
    pub fn switch_scope(&mut self, scope: &str) {
        if self.scope == scope {
            return;
        }
        let next = match scope {
            "" => self.outside.take(),
            game => self.game(game).map(|g| g.sound.clone()),
        };
        let current = std::mem::replace(&mut self.sound, next.expect("a sound of its own"));
        let old = std::mem::replace(&mut self.scope, scope.to_owned());
        if old.is_empty() {
            self.outside = Some(current);
        } else if let Some(game) = self.games.iter_mut().find(|g| g.appid == old) {
            game.sound = current;
        }
    }

    /// Drops the game's own sound; when it plays, the everyday one is back.
    pub fn forget(&mut self, appid: &str) {
        if self.scope == appid {
            self.switch_scope("");
        }
        self.games.retain(|g| g.appid != appid);
    }

    /// The built-in presets, then the user's.
    pub fn all_presets(&self) -> impl Iterator<Item = &Preset> {
        BUILTINS.iter().chain(&self.presets)
    }

    pub fn preset(&self, id: &str) -> Result<&Preset, Error> {
        self.all_presets()
            .find(|p| p.id == id)
            .ok_or_else(|| Error::refusal("Preset no longer exists. Try again."))
    }

    /// The preset the sound came from.
    pub fn selected_preset(&self) -> Result<&Preset, Error> {
        self.preset(&self.sound.selected)
    }

    /// Whether a preset other than `except` has this name.
    pub fn name_taken(&self, name: &str, except: Option<&str>) -> bool {
        let folded_name = folded(name);
        self.all_presets()
            .any(|p| Some(p.id.as_str()) != except && folded(&p.name) == folded_name)
    }

    /// Adds a user preset, its name made unique; its id.
    pub fn create_preset(&mut self, title: &str, eq: EqSettings) -> Result<String, Error> {
        if self.presets.len() >= MAX_PRESETS {
            return Err(Error::refusal(
                "The preset library is full. Delete some presets first.",
            ));
        }
        let title = name(title, false)?;
        let (mut candidate, mut index) = (title.clone(), 2);
        while self.name_taken(&candidate, None) {
            let suffix = format!(" ({index})");
            let room = LIMITS.name_length.saturating_sub(suffix.len());
            candidate = title.chars().take(room).chain(suffix.chars()).collect();
            index += 1;
        }
        let id = dk::fs::token(16);
        self.presets.push(Preset::new(id.clone(), candidate, eq));
        Ok(id)
    }

    /// A preset file of the sound as it is now, or of the whole library.
    pub fn export(&self, all: bool) -> Result<Value, Error> {
        let entry = |name: &str, eq: &EqSettings| json!({"name": name, "eq": eq.portable()});
        if all {
            if self.presets.is_empty() {
                return Err(Error::refusal(
                    "You have no saved presets yet. Save one first, or use Export this sound.",
                ));
            }
            let presets = self.presets.iter().map(|p| entry(&p.name, &p.eq));
            let presets: Vec<Value> = presets.collect();
            return Ok(
                json!({"format": "deckyeq-bank", "version": SCHEMA_VERSION, "presets": presets}),
            );
        }
        let preset = entry(&self.selected_preset()?.name, &self.sound.working);
        Ok(json!({"format": "deckyeq-preset", "version": SCHEMA_VERSION, "preset": preset}))
    }
}

/// The names and EQs in the text of a preset file or bank.
pub fn decode_import(file: &str) -> Result<Vec<(String, EqSettings)>, Error> {
    if file.len() > MAX_IMPORT_BYTES {
        return Err(Error::refusal(format!(
            "Preset files must be no larger than {} KiB.",
            MAX_IMPORT_BYTES / 1024
        )));
    }
    let file = dk::json::parse(file.as_bytes(), None).map_err(|e| {
        let why: String = e.message().chars().take(160).collect();
        Error::refusal(format!("Invalid preset JSON: {why}"))
    })?;
    let legacy = legacy(&file).ok_or_else(|| Error::refusal("Unsupported preset file version."))?;
    let items = match text(&file, "format") {
        Some("deckyeq-preset") => Some(std::slice::from_ref(&file["preset"])),
        Some("deckyeq-bank") => file
            .get("presets")
            .and_then(Value::as_array)
            .map(Vec::as_slice),
        _ => return Err(Error::refusal("This is not a DeckyEQ preset file.")),
    };
    let items = items
        .filter(|items| (1..=MAX_PRESETS).contains(&items.len()))
        .ok_or_else(|| {
            Error::refusal(format!(
                "A preset bank must contain 1–{MAX_PRESETS} presets."
            ))
        })?;
    let read = |item: &Value| {
        if !item.is_object() {
            return Err(Error::refusal("Invalid preset entry."));
        }
        let name = name(text(item, "name").unwrap_or_default(), false)?;
        Ok((name, EqSettings::read(item.get("eq"), legacy)?))
    };
    items.iter().map(read).collect()
}

#[cfg(test)]
mod tests;
