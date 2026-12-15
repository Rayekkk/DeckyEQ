// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
use super::*;
use crate::py::Scratch;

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
