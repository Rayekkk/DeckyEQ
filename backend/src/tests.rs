// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
use proptest::prelude::*;
use proptest::test_runner::RngSeed;

use super::*;
use crate::py::Scratch;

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

#[test]
fn the_version_comes_from_package_json() {
    let dir = Scratch::new();
    assert_eq!(package_version(dir.path()), env!("CARGO_PKG_VERSION"));
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name": "deckyeq", "version": "2.0.1"}"#,
    )
    .unwrap();
    assert_eq!(package_version(dir.path()), "2.0.1");
}

#[test]
fn calls_before_the_start_ask_to_try_again() {
    let dir = Scratch::new();
    let eq = Eq::new(
        dir.path().into(),
        dir.path().into(),
        dir.path().join("settings"),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let refusal = runtime.block_on(eq.wait()).err().unwrap();
    assert_eq!(
        dk::json::dumps(&refusal, None),
        r#"{"ok": false, "error": "DeckyEQ is still starting. Try again.", "starting": true}"#
    );
    eq.started.set(true);
    eq.ready.set(true);
    *eq.startup_error.borrow_mut() = Some("DeckyEQ is unloading.".into());
    let refusal = runtime.block_on(eq.wait()).err().unwrap();
    assert_eq!(
        dk::json::dumps(&refusal, None),
        r#"{"ok": false, "error": "DeckyEQ is unloading."}"#
    );
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, future)
}

fn eq(dir: &Path) -> Rc<Eq> {
    Rc::new(Eq::new(dir.into(), dir.into(), dir.join("settings")))
}

#[test]
fn settings_that_cannot_be_loaded_are_named_in_every_answer_and_kept() {
    let dir = Scratch::new();
    std::fs::create_dir_all(dir.path().join("settings")).unwrap();
    let file = dir.path().join("settings/settings.json");
    std::fs::write(&file, r#"{"version": 99}"#).unwrap();
    let eq = eq(dir.path());
    let refusal = block_on(async {
        eq.start().await;
        eq.wait().await.err().unwrap()
    });
    let error = refusal["error"].as_str().unwrap();
    assert!(error.starts_with("Settings could not be read."), "{error}");
    assert_eq!(refusal.get("starting"), None);
    let kept = std::fs::read_dir(dir.path().join("settings")).unwrap();
    assert!(
        kept.flatten().any(|f| {
            std::fs::read_to_string(f.path()).is_ok_and(|t| t == r#"{"version": 99}"#)
        })
    );
}

#[test]
fn a_call_waits_for_the_start_and_an_unload_before_it_starts_no_audio() {
    let dir = Scratch::new();
    let started = eq(dir.path());
    block_on(async {
        let this = started.clone();
        let call = tokio::task::spawn_local(async move { this.wait().await.is_ok() });
        started.start().await;
        assert!(call.await.unwrap());
        started.unload().await;
    });
    let eq = eq(dir.path());
    let refusal = block_on(async {
        eq.unload().await;
        eq.start().await;
        eq.wait().await.err().unwrap()
    });
    assert_eq!(refusal["error"], "DeckyEQ is unloading.");
    assert!(eq.service.borrow().is_none());
}

/// Needs root: `--ignored owners` as root (check-rust.sh).
#[cfg(unix)]
#[test]
#[ignore = "needs root"]
fn owners_of_the_settings_stay_the_user_as_root_is_refused() {
    let dir = Scratch::new();
    let eq = eq(dir.path());
    let refusal = block_on(async {
        eq.start().await;
        eq.wait().await.err().unwrap()
    });
    let error = refusal["error"].as_str().unwrap();
    assert!(
        error.starts_with("DeckyEQ must not run as root."),
        "{error}"
    );
    assert!(!dir.path().join("settings").exists());
}
