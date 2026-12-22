// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md

//! What the tests of several modules share.
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use serde_json::{Value, json};

use crate::model::{EqSettings, State};

/// Generated tests give the same inputs on every run, so a failure comes back without a saved seed file;
/// PROPTEST_CASES=100000 looks further.
pub fn generated() -> ProptestConfig {
    ProptestConfig {
        rng_seed: RngSeed::Fixed(0),
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// The start of a file whose end is missing, never all of it.
pub fn cut<'a>(text: &'a str, at: &prop::sample::Index) -> &'a str {
    &text[..text.floor_char_boundary(at.index(text.len()))]
}

pub fn flat_eq() -> Value {
    json!(EqSettings::flat())
}

pub fn bass(gain: f64) -> Value {
    let mut eq = flat_eq();
    eq["bass"] = json!(gain);
    eq
}

pub fn read_eq(eq: &Value) -> EqSettings {
    EqSettings::read(Some(eq), false).unwrap()
}

/// The settings as in the file, but with everything a file leaves out while it is not used.
pub fn full(state: &State) -> Value {
    let mut all = state.portable();
    let stage = |sound: &mut Value| {
        for (key, unused) in [("width", json!(1.0)), ("limiter", json!(true))] {
            if sound.get(key).is_none() {
                sound[key] = unused;
            }
        }
    };
    for (key, unused) in [
        ("boost", json!(0.0)),
        ("scope", json!("")),
        ("games", json!({})),
        ("outside", Value::Null),
    ] {
        if all.get(key).is_none() {
            all[key] = unused;
        }
    }
    stage(&mut all["working"]);
    all["presets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .for_each(|p| stage(&mut p["eq"]));
    all["games"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .for_each(|g| stage(&mut g["working"]));
    if all["outside"].is_object() {
        stage(&mut all["outside"]["working"]);
    }
    all
}

/// Any JSON value a damaged or foreign file could hold.
pub fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| json!(n)),
        any::<u64>().prop_map(|n| json!(n)),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(|f| json!(f)),
        any::<String>().prop_map(Value::String),
        "[\\x00-\\x1f\"\\\\]{0,4}".prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 32, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::vec(("\\PC{0,4}", inner), 0..4)
                .prop_map(|pairs| Value::Object(pairs.into_iter().collect())),
        ]
    })
}

/// A folder of its own for one test, removed afterwards.
pub struct Scratch(std::path::PathBuf);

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

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
