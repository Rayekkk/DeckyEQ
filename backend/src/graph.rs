// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! One fixed stereo graph, with runtime controls instead of graph replacement (DeckyEQ 1.x `deckyeq/graph.py`).
//!
//! The arithmetic is Python's step for step (the same operations in the same order, `sum()` with its compensation,
//! `round(x, 4)`), so the automatic headroom, and with it the level the filter plays at, is the same number.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::PI;

use dk::Error;
use serde_json::{Map, Value, json};

use crate::model::{self, flat_eq, limit, validate_eq};
use crate::py;

/// Steam lists a virtual sink by its node name, as it has no sound card name.
pub const SINK_NAME: &str = "DeckyEQ";
/// DeckyEQ 1.0's virtual output, still recognised for recovery.
pub const LEGACY_SINK_NAME: &str = "deckyeq.sink";
pub const PLAYBACK_NAME: &str = "deckyeq.playback";
const SHELF_Q: f64 = std::f64::consts::FRAC_1_SQRT_2; // 2 ** -0.5, the same double
const VARIANTS: [(&str, &str); 3] = [
    ("peaking", ""),
    ("lowshelf", "_low"),
    ("highshelf", "_high"),
];
const CHANNELS: [&str; 2] = ["l", "r"];
/// The input level in dB, including headroom; the stage glides it.
pub const LEVEL: &str = "stage:level";
/// The stage's lowest level.
pub const MUTED: f64 = -96.0;
const REFINE_STEPS: usize = 18;
/// Graph rates PipeWire runs at: a lower read-back Freq is taken as the clamp only at one of these.
const RATES: [f64; 12] = [
    8000.0, 11025.0, 16000.0, 22050.0, 24000.0, 32000.0, 44100.0, 48000.0, 88200.0, 96000.0,
    176400.0, 192000.0,
];

fn rate() -> f64 {
    limit("sample_rate")
}

fn nyquist() -> f64 {
    rate() / 2.0
}

/// Check points 1/24 octave apart from 10 Hz (`GRID`).
fn grid() -> Vec<f64> {
    let count = (24.0 * (nyquist() / 10.0).log2()) as usize + 1;
    (0..count)
        .map(|i| 10.0 * 2f64.powf(i as f64 / 24.0))
        .collect()
}

/// `(sqrt(5) - 1) / 2`.
fn golden() -> f64 {
    (5f64.sqrt() - 1.0) / 2.0
}

/// A filter as configured: a biquad's (numerator, denominator), or a constant gain in dB.
#[derive(Clone, Copy)]
enum Design {
    Constant(f64),
    Biquad([f64; 3], [f64; 3]),
}

/// PipeWire's RBJ-cookbook biquad (`biquad(kind, freq, q, gain)`).
fn biquad(kind: &str, freq: f64, q: f64, gain: f64) -> Design {
    if gain == 0.0 {
        return Design::Constant(0.0);
    }
    let w = freq / nyquist();
    if !(0.0 < w && w < 1.0) {
        // PipeWire clamps the frequency; at 0 Hz or Nyquist the filter is a constant gain.
        let constant = (kind == "lowshelf" && w >= 1.0) || (kind == "highshelf" && w <= 0.0);
        return Design::Constant(if constant { gain } else { 0.0 });
    }
    let (a, w0) = (10f64.powf(gain / 40.0), PI * w);
    let (alpha, k) = (w0.sin() / (2.0 * q), w0.cos());
    let s = 2.0 * a.sqrt() * alpha;
    match kind {
        "peaking" => Design::Biquad(
            [1.0 + alpha * a, -2.0 * k, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * k, 1.0 - alpha / a],
        ),
        "lowshelf" => Design::Biquad(
            [
                a * ((a + 1.0) - (a - 1.0) * k + s),
                2.0 * a * ((a - 1.0) - (a + 1.0) * k),
                a * ((a + 1.0) - (a - 1.0) * k - s),
            ],
            [
                (a + 1.0) + (a - 1.0) * k + s,
                -2.0 * ((a - 1.0) + (a + 1.0) * k),
                (a + 1.0) + (a - 1.0) * k - s,
            ],
        ),
        _ => Design::Biquad(
            [
                a * ((a + 1.0) + (a - 1.0) * k + s),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * k),
                a * ((a + 1.0) + (a - 1.0) * k - s),
            ],
            [
                (a + 1.0) - (a - 1.0) * k + s,
                2.0 * ((a - 1.0) - (a + 1.0) * k),
                (a + 1.0) - (a - 1.0) * k - s,
            ],
        ),
    }
}

fn gain_db(design: &Design, hz: f64) -> f64 {
    let (num, den) = match design {
        Design::Constant(gain) => return *gain,
        Design::Biquad(num, den) => (num, den),
    };
    let omega = 2.0 * PI * hz / rate();
    let power = |c: &[f64; 3]| {
        let re = c[0] + c[1] * omega.cos() + c[2] * (2.0 * omega).cos();
        let im = c[1] * omega.sin() + c[2] * (2.0 * omega).sin();
        re * re + im * im
    };
    10.0 * (power(num) / power(den)).log10()
}

/// A filter as `peak_gain` lists it: (type, frequency, q, gain).
type Filter = (&'static str, f64, f64, f64);

/// A filter list as `_peak`'s cache key: the floats by their bits.
type PeakKey = Vec<(&'static str, u64, u64, u64)>;

thread_local! {
    /// `functools.lru_cache` of `_peak`: the panel asks for the same curve again and again.
    static PEAKS: RefCell<HashMap<PeakKey, f64>> = RefCell::new(HashMap::new());
}

fn peak(filters: &[Filter]) -> f64 {
    let key: Vec<_> = filters
        .iter()
        .map(|f| (f.0, f.1.to_bits(), f.2.to_bits(), f.3.to_bits()))
        .collect();
    if let Some(found) = PEAKS.with(|p| p.borrow().get(&key).copied()) {
        return found;
    }
    let designs: Vec<Design> = filters.iter().map(|f| biquad(f.0, f.1, f.2, f.3)).collect();
    let total = |hz: f64| py::sum(designs.iter().map(|d| gain_db(d, hz)));
    let nyquist = nyquist();
    let mut points = vec![0.0, nyquist];
    points.extend(grid());
    points.extend(
        filters
            .iter()
            .map(|f| f.1)
            .filter(|&f| 0.0 < f && f < nyquist),
    );
    points.sort_by(f64::total_cmp);
    points.dedup();
    let values: Vec<f64> = points.iter().map(|&hz| total(hz)).collect();
    let mut best = values.iter().copied().fold(f64::NEG_INFINITY, py::max);
    let golden = golden();
    for i in 1..points.len() - 1 {
        if values[i] >= values[i - 1] && values[i] >= values[i + 1] {
            // Golden-section search for the true maximum between the neighbouring points.
            let (mut lo, mut hi) = (points[i - 1], points[i + 1]);
            let (mut c, mut d) = (hi - (hi - lo) * golden, lo + (hi - lo) * golden);
            let (mut fc, mut fd) = (total(c), total(d));
            for _ in 0..REFINE_STEPS {
                if fc < fd {
                    (lo, c, fc) = (c, d, fd);
                    d = lo + (hi - lo) * golden;
                    fd = total(d);
                } else {
                    (hi, d, fd) = (d, c, fc);
                    c = hi - (hi - lo) * golden;
                    fc = total(c);
                }
            }
            best = py::max(py::max(best, fc), fd);
        }
    }
    PEAKS.with(|p| {
        let mut p = p.borrow_mut();
        if p.len() >= 128 {
            p.clear();
        }
        p.insert(key, best);
    });
    best
}

fn kind_of(value: &Value) -> &'static str {
    match value.as_str() {
        Some("lowshelf") => "lowshelf",
        Some("highshelf") => "highshelf",
        _ => "peaking",
    }
}

fn f(value: &Value) -> f64 {
    py::number(value).unwrap_or_default()
}

/// `peak_gain(eq)`: the highest gain, in dB, of all filters together (bands and tone shelves; not the preamp).
pub fn peak_gain(eq: &Value) -> f64 {
    let mut filters: Vec<Filter> = eq["bands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| f(&b["gain"]) != 0.0)
        .map(|b| {
            (
                kind_of(&b["type"]),
                f(&b["frequency"]),
                f(&b["q"]),
                f(&b["gain"]),
            )
        })
        .collect();
    let shelves = [
        ("lowshelf", limit("bass_frequency"), SHELF_Q, f(&eq["bass"])),
        (
            "highshelf",
            limit("treble_frequency"),
            SHELF_Q,
            f(&eq["treble"]),
        ),
    ];
    filters.extend(shelves.into_iter().filter(|s| s.3 != 0.0));
    if filters.is_empty() {
        0.0
    } else {
        peak(&filters)
    }
}

/// `headroom(eq)`: the level drops by the part of the filters' combined peak above the limiter's allowance; it never
/// takes back the input level, the volume boost or stereo widening. (compensation, effective_preamp).
pub fn headroom(eq: &Value) -> (f64, f64) {
    let preamp = f(&eq["preamp"]);
    let excess = peak_gain(eq) + py::min(0.0, preamp) - limit("limiter_allowance");
    let mut compensation = if excess > 0.0 { -excess } else { 0.0 };
    // The stage cannot go below MUTED: report what is really applied.
    compensation = py::max(compensation, MUTED - preamp);
    (py::round4(compensation), py::round4(preamp + compensation))
}

/// `headroom(eq)` as the panel gets it.
pub fn headroom_json(eq: &Value) -> Map<String, Value> {
    let (compensation, effective) = headroom(eq);
    let mut map = Map::new();
    map.insert("compensation".into(), json!(compensation));
    map.insert("effective_preamp".into(), json!(effective));
    map
}

/// Live controls in their order: every filter once per channel, then the stereo stage.
pub type Controls = Vec<(String, f64)>;

/// `controls(eq, boost)`.
pub fn controls(eq: &Value, boost: f64) -> Result<Controls, Error> {
    let eq = validate_eq(Some(eq), false)?;
    let mut mono: Vec<(String, f64)> = vec![
        ("bass:Freq".into(), limit("bass_frequency")),
        ("bass:Q".into(), SHELF_Q),
        ("bass:Gain".into(), f(&eq["bass"])),
        ("treble:Freq".into(), limit("treble_frequency")),
        ("treble:Q".into(), SHELF_Q),
        ("treble:Gain".into(), f(&eq["treble"])),
    ];
    for (i, band) in eq["bands"].as_array().expect("bands").iter().enumerate() {
        for (kind, suffix) in VARIANTS {
            let gain = if band["type"] == kind {
                f(&band["gain"])
            } else {
                0.0
            };
            mono.push((format!("band{i}{suffix}:Freq"), f(&band["frequency"])));
            mono.push((format!("band{i}{suffix}:Q"), f(&band["q"])));
            mono.push((format!("band{i}{suffix}:Gain"), gain));
        }
    }
    let mut result = Controls::new();
    for (key, value) in mono {
        let (node, port) = key.split_once(':').expect("node:port");
        for c in CHANNELS {
            result.push((format!("{node}_{c}:{port}"), value));
        }
    }
    result.push((LEVEL.into(), headroom(&eq).1));
    result.push(("stage:width".into(), f(&eq["width"])));
    result.push(("stage:gain".into(), boost));
    Ok(result)
}

pub fn get(controls: &Controls, key: &str) -> Option<f64> {
    controls.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
}

/// `json.dumps(control_payload(values))`: SPA_PROP_params is a struct of alternating names and values.
pub fn control_payload(values: &[(String, f64)]) -> String {
    let params: Vec<Value> = values
        .iter()
        .flat_map(|(k, v)| [json!(k), json!(v)])
        .collect();
    dk::json::dumps(&json!({"params": params}), None)
}

/// Controls that leave the sound as it is: the filter starts and ends here.
pub fn neutral() -> Controls {
    controls(&flat_eq(), 0.0).expect("flat is valid")
}

/// `filter_config(eq, target, owner, stage, boost)`: PipeWire's configuration of the filter process.
pub fn filter_config(
    eq: &Value,
    target: &str,
    owner: &str,
    stage: &str,
    boost: f64,
) -> Result<Value, Error> {
    let values = controls(eq, boost)?;
    // Each slot has three serial native filters; inactive types have 0 dB gain, so a type change is a live update.
    let mut specs: Vec<(String, String)> = vec![("bass".into(), "bq_lowshelf".into())];
    for i in 0..model::frequencies().len() {
        for (kind, suffix) in VARIANTS {
            specs.push((format!("band{i}{suffix}"), format!("bq_{kind}")));
        }
    }
    specs.push(("treble".into(), "bq_highshelf".into()));
    let control = |node: &str| -> Map<String, Value> {
        let prefix = format!("{node}:");
        values
            .iter()
            .filter_map(|(name, value)| {
                name.strip_prefix(&prefix)
                    .map(|port| (port.to_owned(), json!(value)))
            })
            .collect()
    };
    let (mut nodes, mut links) = (vec![], vec![]);
    for c in CHANNELS {
        for (key, label) in &specs {
            nodes.push(
                json!({"type": "builtin", "name": format!("{key}_{c}"), "label": label,
                              "control": control(&format!("{key}_{c}"))}),
            );
        }
        for pair in specs.windows(2) {
            links.push(json!({"output": format!("{}_{c}:Out", pair[0].0), "input": format!("{}_{c}:In", pair[1].0)}));
        }
        links.push(json!({"output": format!("treble_{c}:Out"), "input": format!("stage:in_{c}")}));
    }
    let mut stage_control = control("stage");
    stage_control.insert("ceiling".into(), json!(limit("limiter_ceiling")));
    stage_control.insert("release".into(), json!(limit("limiter_release")));
    nodes.push(
        json!({"type": "ladspa", "name": "stage", "plugin": stage, "label": "deckyeq_stage",
                      "control": stage_control}),
    );
    let inputs: Vec<String> = CHANNELS.iter().map(|c| format!("bass_{c}:In")).collect();
    let outputs: Vec<String> = CHANNELS.iter().map(|c| format!("stage:out_{c}")).collect();
    Ok(json!({
    "context.properties": {"core.daemon": false, "log.level": 1},
    "context.spa-libs": {"audio.convert.*": "audioconvert/libspa-audioconvert", "support.*": "support/libspa-support"},
    "context.modules": [
        {"name": "libpipewire-module-rt", "flags": ["ifexists", "nofail"]},
        {"name": "libpipewire-module-protocol-native"},
        {"name": "libpipewire-module-client-node"},
        {"name": "libpipewire-module-adapter"},
        {"name": "libpipewire-module-filter-chain", "args": {
            "node.description": "DeckyEQ", "media.name": "DeckyEQ", "audio.channels": 2,
            "audio.position": ["FL", "FR"],
            "filter.graph": {"nodes": nodes, "links": links, "inputs": inputs, "outputs": outputs},
            // A WirePlumber (0.5+) smart filter: playback aimed at the target output is linked through it first.
            "capture.props": {"node.name": SINK_NAME, "media.class": "Audio/Sink",
                              "node.description": "DeckyEQ", "deckyeq.owner": owner,
                              "filter.smart": true, "filter.smart.name": "deckyeq",
                              "filter.smart.target": {"node.name": target},
                              // No node.always-process: the filter suspends with the output.
                              "priority.session": 0, "node.virtual": true},
            "playback.props": {"node.name": PLAYBACK_NAME, "node.description": "DeckyEQ Playback",
                               "media.name": "DeckyEQ Playback", "deckyeq.owner": owner,
                               "node.passive": true}
        }}]}))
}

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// `read_controls(node)`: the node's Props as numbers (pw-dump writes SPA structs as a dict or a flat list).
pub fn read_controls(node: &Value) -> Controls {
    let mut result = Controls::new();
    let props = object(Some(node))
        .and_then(|n| object(n.get("info")))
        .and_then(|i| object(i.get("params")))
        .and_then(|p| p.get("Props"))
        .and_then(Value::as_array);
    for props in props.into_iter().flatten() {
        let items: Vec<(Option<&str>, &Value)> = match props.get("params") {
            Some(Value::Object(map)) => map.iter().map(|(k, v)| (Some(k.as_str()), v)).collect(),
            Some(Value::Array(list)) if list.len() % 2 == 0 => list
                .chunks(2)
                .map(|pair| (pair[0].as_str(), &pair[1]))
                .collect(),
            _ => continue,
        };
        for (key, value) in items {
            // a marked non-finite float is a string here, so math.isfinite is kept too
            if let (Some(key), Some(number)) =
                (key, value.as_number().and_then(serde_json::Number::as_f64))
            {
                match result.iter_mut().find(|(k, _)| k == key) {
                    Some(entry) => entry.1 = number,
                    None => result.push((key.to_owned(), number)),
                }
            }
        }
    }
    result
}

fn close(a: f64, v: f64) -> bool {
    // pw-dump prints SPA floats with six decimal places: half a final decimal unit.
    py::isclose(a, v, 2e-5, 5.1e-7)
}

/// `same_controls(actual, expected)`: PipeWire clamps every filter's Freq to the graph's sample rate.
pub fn same_controls(actual: &Controls, expected: &Controls) -> bool {
    let mut rate = f64::INFINITY;
    for (k, v) in expected {
        if let Some(a) = get(actual, k)
            && k.ends_with(":Freq")
            && a < *v
            && !close(a, *v)
        {
            rate = py::min(rate, a);
        }
    }
    if !RATES.contains(&rate) {
        rate = f64::INFINITY;
    }
    expected.iter().all(|(k, v)| {
        get(actual, k).is_some_and(|a| {
            close(
                a,
                if k.ends_with(":Freq") {
                    py::min(*v, rate)
                } else {
                    *v
                },
            )
        })
    })
}

#[cfg(test)]
mod tests;
