// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! One fixed stereo graph, with runtime controls instead of graph replacement.
//!
//! The arithmetic is DeckyEQ 1.x's step for step (the same operations in the same order, a compensated sum, rounding
//! to four places), so the automatic headroom, and with it the level the filter plays at, is the same number.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::PI;

use serde_json::{Map, Value, json};

use crate::model::{EqSettings, FilterKind, LIMITS};

/// Steam lists a virtual sink by its node name, as it has no sound card name.
pub const SINK_NAME: &str = "DeckyEQ";
/// DeckyEQ 1.0's virtual output, still recognised for recovery.
pub const LEGACY_SINK_NAME: &str = "deckyeq.sink";
pub const PLAYBACK_NAME: &str = "deckyeq.playback";
const SHELF_Q: f64 = std::f64::consts::FRAC_1_SQRT_2; // 2 ** -0.5, the same double
/// The filters of a band: the type each plays, its node's suffix and its label in PipeWire.
const VARIANTS: [(FilterKind, &str, &str); 3] = [
    (FilterKind::Peaking, "", "bq_peaking"),
    (FilterKind::Lowshelf, "_low", "bq_lowshelf"),
    (FilterKind::Highshelf, "_high", "bq_highshelf"),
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

fn nyquist() -> f64 {
    LIMITS.sample_rate / 2.0
}

/// `values` added up with Neumaier's compensation, which is added at the end only when it is non-zero and finite.
fn sum(values: impl IntoIterator<Item = f64>) -> f64 {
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

/// `x` rounded to four decimal places: the closest one to its exact binary value.
fn round4(x: f64) -> f64 {
    format!("{x:.4}").parse().expect("a formatted float")
}

/// Check points 1/24 octave apart from 10 Hz.
fn grid() -> Vec<f64> {
    let count = (24.0 * (nyquist() / 10.0).log2()) as usize + 1;
    (0..count)
        .map(|i| 10.0 * 2f64.powf(i as f64 / 24.0))
        .collect()
}

/// The golden ratio less one.
fn golden() -> f64 {
    (5f64.sqrt() - 1.0) / 2.0
}

/// A filter as configured: a biquad's (numerator, denominator), or a constant gain in dB.
#[derive(Clone, Copy)]
enum Design {
    Constant(f64),
    Biquad([f64; 3], [f64; 3]),
}

/// PipeWire's RBJ-cookbook biquad.
fn biquad(kind: FilterKind, freq: f64, q: f64, gain: f64) -> Design {
    if gain == 0.0 {
        return Design::Constant(0.0);
    }
    let w = freq / nyquist();
    if !(0.0 < w && w < 1.0) {
        // PipeWire clamps the frequency; at 0 Hz or Nyquist the filter is a constant gain.
        let constant = (kind == FilterKind::Lowshelf && w >= 1.0)
            || (kind == FilterKind::Highshelf && w <= 0.0);
        return Design::Constant(if constant { gain } else { 0.0 });
    }
    let (a, w0) = (10f64.powf(gain / 40.0), PI * w);
    let (alpha, k) = (w0.sin() / (2.0 * q), w0.cos());
    let s = 2.0 * a.sqrt() * alpha;
    match kind {
        FilterKind::Peaking => Design::Biquad(
            [1.0 + alpha * a, -2.0 * k, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * k, 1.0 - alpha / a],
        ),
        FilterKind::Lowshelf => Design::Biquad(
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
        FilterKind::Highshelf => Design::Biquad(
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
    let omega = 2.0 * PI * hz / LIMITS.sample_rate;
    let power = |c: &[f64; 3]| {
        let re = c[0] + c[1] * omega.cos() + c[2] * (2.0 * omega).cos();
        let im = c[1] * omega.sin() + c[2] * (2.0 * omega).sin();
        re * re + im * im
    };
    10.0 * (power(num) / power(den)).log10()
}

/// A filter as [`peak_gain`] lists it: (type, frequency, q, gain).
type Filter = (FilterKind, f64, f64, f64);

/// A filter list as [`peak`]'s cache key: the floats by their bits.
type PeakKey = Vec<(FilterKind, u64, u64, u64)>;

thread_local! {
    /// The panel asks for the same curve again and again.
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
    let total = |hz: f64| sum(designs.iter().map(|d| gain_db(d, hz)));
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
    let mut best = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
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
            best = best.max(fc).max(fd);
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

/// The highest gain, in dB, of all filters together (bands and tone shelves; not the preamp).
pub fn peak_gain(eq: &EqSettings) -> f64 {
    let mut filters: Vec<Filter> = eq
        .bands
        .iter()
        .map(|b| (b.kind, b.frequency, b.q, b.gain))
        .collect();
    filters.push((
        FilterKind::Lowshelf,
        LIMITS.bass_frequency,
        SHELF_Q,
        eq.bass,
    ));
    filters.push((
        FilterKind::Highshelf,
        LIMITS.treble_frequency,
        SHELF_Q,
        eq.treble,
    ));
    filters.retain(|f| f.3 != 0.0);
    if filters.is_empty() {
        0.0
    } else {
        peak(&filters)
    }
}

/// The level drops by the part of the filters' combined peak above the limiter's allowance; it never takes back the
/// input level, the volume boost or stereo widening. Both in dB.
#[derive(Debug, PartialEq)]
pub struct Headroom {
    pub compensation: f64,
    /// The input level with the compensation.
    pub effective_preamp: f64,
}

pub fn headroom(eq: &EqSettings) -> Headroom {
    let excess = peak_gain(eq) + eq.preamp.min(0.0) - LIMITS.limiter_allowance;
    let compensation = if excess > 0.0 { -excess } else { 0.0 };
    // The stage cannot go below MUTED: report what is really applied.
    let compensation = compensation.max(MUTED - eq.preamp);
    Headroom {
        compensation: round4(compensation),
        effective_preamp: round4(eq.preamp + compensation),
    }
}

/// Live controls in their order: every filter once per channel, then the stereo stage.
pub type Controls = Vec<(String, f64)>;

pub fn controls(eq: &EqSettings, boost: f64) -> Controls {
    let mut mono: Vec<(String, f64)> = vec![
        ("bass:Freq".into(), LIMITS.bass_frequency),
        ("bass:Q".into(), SHELF_Q),
        ("bass:Gain".into(), eq.bass),
        ("treble:Freq".into(), LIMITS.treble_frequency),
        ("treble:Q".into(), SHELF_Q),
        ("treble:Gain".into(), eq.treble),
    ];
    for (i, band) in eq.bands.iter().enumerate() {
        for (kind, suffix, _) in VARIANTS {
            let gain = if band.kind == kind { band.gain } else { 0.0 };
            mono.push((format!("band{i}{suffix}:Freq"), band.frequency));
            mono.push((format!("band{i}{suffix}:Q"), band.q));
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
    result.push((LEVEL.into(), headroom(eq).effective_preamp));
    result.push(("stage:width".into(), eq.width));
    result.push(("stage:gain".into(), boost));
    result
}

pub fn get(controls: &Controls, key: &str) -> Option<f64> {
    controls.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
}

/// The text for pw-cli: SPA_PROP_params is a struct of alternating names and values.
pub fn control_payload(values: &[(String, f64)]) -> String {
    let params: Vec<Value> = values
        .iter()
        .flat_map(|(k, v)| [json!(k), json!(v)])
        .collect();
    dk::json::dumps(&json!({"params": params}), None)
}

/// Controls that leave the sound as it is: the filter starts and ends here.
pub fn neutral() -> Controls {
    controls(&EqSettings::flat(), 0.0)
}

/// PipeWire's configuration of the filter process.
pub fn filter_config(eq: &EqSettings, target: &str, owner: &str, stage: &str, boost: f64) -> Value {
    let values = controls(eq, boost);
    // Each slot has three serial native filters; inactive types have 0 dB gain, so a type change is a live update.
    let mut specs = vec![("bass".to_owned(), "bq_lowshelf")];
    for i in 0..eq.bands.len() {
        for (_, suffix, label) in VARIANTS {
            specs.push((format!("band{i}{suffix}"), label));
        }
    }
    specs.push(("treble".to_owned(), "bq_highshelf"));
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
    stage_control.insert("ceiling".into(), json!(LIMITS.limiter_ceiling));
    stage_control.insert("release".into(), json!(LIMITS.limiter_release));
    nodes.push(
        json!({"type": "ladspa", "name": "stage", "plugin": stage, "label": "deckyeq_stage",
                      "control": stage_control}),
    );
    let inputs: Vec<String> = CHANNELS.iter().map(|c| format!("bass_{c}:In")).collect();
    let outputs: Vec<String> = CHANNELS.iter().map(|c| format!("stage:out_{c}")).collect();
    json!({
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
        }}]})
}

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// The node's Props as numbers (pw-dump writes SPA structs as a dict or a flat list).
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
            if let (Some(key), Some(number)) = (key, value.as_f64()) {
                match result.iter_mut().find(|(k, _)| k == key) {
                    Some(entry) => entry.1 = number,
                    None => result.push((key.to_owned(), number)),
                }
            }
        }
    }
    result
}

/// pw-dump prints SPA floats with six decimal places: within half a final decimal unit.
fn close(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= (2e-5 * a.abs().max(b.abs())).max(5.1e-7)
}

/// Whether the filter has the controls it should: PipeWire clamps every filter's Freq to the graph's sample rate.
pub fn same_controls(actual: &Controls, expected: &Controls) -> bool {
    let mut rate = f64::INFINITY;
    for (k, v) in expected {
        if let Some(a) = get(actual, k)
            && k.ends_with(":Freq")
            && a < *v
            && !close(a, *v)
        {
            rate = rate.min(a);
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
                    v.min(rate)
                } else {
                    *v
                },
            )
        })
    })
}

#[cfg(test)]
mod tests;
