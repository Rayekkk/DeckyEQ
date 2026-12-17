// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_contract.py; tests/diff replays the actions against 1.2.0.
use super::*;
use crate::py::Scratch;

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, future)
}

/// A service whose audio session lists a speaker and a headset; EQ stays off, so no tool runs.
fn service(dir: &std::path::Path) -> Rc<Service> {
    let mut runtime = Runtime::new(&dir.join("runtime"), dir).unwrap();
    runtime.supported = true;
    runtime.reason = None;
    *runtime.fake.borrow_mut() = Some(Rc::new(|tool: &str, _: &[String]| {
        panic!("{tool} must not run")
    }));
    runtime.set_outputs_for_tests(
        json!([{"name": "alsa_output.speakers", "description": "Speakers", "speaker": true, "port": "analog-output-speaker"},
               {"name": "bluez_output.headset", "description": "Bluetooth", "speaker": false, "port": ""}]),
        "alsa_output.speakers",
    );
    let files = PresetFiles::new(&dir.join("home"));
    Service::new(
        Store::new(&dir.join("settings")).unwrap(),
        Rc::new(runtime),
        files,
        "0.0.0".into(),
    )
    .unwrap()
}

#[test]
fn the_frontend_fixture_is_the_backend_snapshot() {
    let dir = Scratch::new();
    let service = service(dir.path());
    let snapshot = block_on(async {
        let mut eq = flat_eq();
        eq["bands"][0]["type"] = json!("lowshelf");
        eq["bands"][0]["gain"] = json!(-3);
        let ok = |answer: Value| assert_eq!(answer["ok"], json!(true), "{answer}");
        ok(service
            .action(&json!("edit"), &json!({"eq": eq}), &json!(0))
            .await
            .unwrap());
        ok(service
            .action(&json!("save_as"), &json!({"name": "Warm"}), &json!(1))
            .await
            .unwrap());
        ok(service
            .action(&json!("select"), &json!({"id": "flat"}), &json!(2))
            .await
            .unwrap());
        ok(service
            .set_game(&json!("1145360"), &json!("Hades"))
            .await
            .unwrap());
        ok(service
            .action(
                &json!("own_sound"),
                &json!({"enabled": true, "appid": "1145360"}),
                &json!(3),
            )
            .await
            .unwrap());
        service.snapshot()
    });
    let id = snapshot["presets"][5]["id"].as_str().unwrap().to_owned();
    let mut snapshot: Value =
        serde_json::from_str(&snapshot.to_string().replace(&id, &"0".repeat(32))).unwrap();
    snapshot["home"] = json!("/home/deck");
    snapshot["export_directory"] = json!("/home/deck/Documents/DeckyEQ");
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/snapshot.json")).unwrap();
    assert_eq!(snapshot, fixture);
}

#[test]
fn stale_revisions_unknown_actions_and_bad_payloads_are_refused() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let refused = |answer: Value, text: &str| {
            assert_eq!(answer["ok"], json!(false));
            assert_eq!(answer["error"], json!(text), "{answer}");
        };
        refused(
            service
                .action(&json!("reset"), &json!({}), &json!(5))
                .await
                .unwrap(),
            "Settings changed meanwhile. Check them and try again.",
        );
        refused(
            service
                .action(&json!("nope"), &json!({}), &json!(0))
                .await
                .unwrap(),
            "Unknown DeckyEQ action.",
        );
        refused(
            service
                .action(&json!("reset"), &json!([]), &json!(0))
                .await
                .unwrap(),
            "Invalid request.",
        );
        refused(
            service
                .action(&json!("save"), &json!({}), &json!(0))
                .await
                .unwrap(),
            "Built-in presets are read-only. Use Save as new… to keep your changes.",
        );
        refused(
            service
                .action(&json!(["edit"]), &json!({}), &json!(0))
                .await
                .unwrap(),
            "Unknown DeckyEQ action.",
        );
        refused(
            service.set_game(&json!("12x"), &Value::Null).await.unwrap(),
            "Invalid game.",
        );
    });
}

#[test]
fn handled_actions_match_the_panel() {
    // Built in, so the Linux tests (run in WSL from a Windows build) read them too; the shared about page's controller.run("check" |
    // "download") is not a backend action.
    let code = [
        include_str!("../../../src/App.tsx"),
        include_str!("../../../src/controller.ts"),
        include_str!("../../../src/editor.tsx"),
        include_str!("../../../src/index.tsx"),
        include_str!("../../../src/shared.tsx"),
    ]
    .concat();
    for name in HANDLERS.iter().chain(&["refresh", "export"]) {
        assert!(code.contains(&format!("\"{name}\"")), "{name}");
    }
}

#[test]
fn a_failed_draft_save_sets_the_warning_and_keeps_the_edit() {
    let dir = Scratch::new();
    let service = service(dir.path());
    // A folder where the settings file belongs: every save fails, as on a full or read-only disk.
    let blocked = dir.path().join("blocked");
    std::fs::create_dir_all(blocked.join("x")).unwrap();
    service.store.borrow_mut().path = blocked;
    service.draft_dirty.set(true);
    service.save_draft();
    let warning = service.store.borrow().warning.clone().unwrap();
    assert!(warning.starts_with(DRAFT_WARNING), "{warning}");
    assert!(service.draft_dirty.get());
}

#[test]
fn a_panic_in_a_monitor_pass_pauses_audio_and_monitoring_goes_on() {
    let dir = Scratch::new();
    let service = service(dir.path());
    // With EQ on, the pass runs a tool, and the fake tool panics.
    service.data.borrow_mut()["enabled"] = json!(true);
    service.owed.set(true);
    block_on(async {
        let this = service.clone();
        let monitor = tokio::task::spawn_local(async move { this.watch().await });
        for _ in 0..100 {
            if service.error.borrow().is_some() {
                break;
            }
            sleep(0.1).await;
        }
        assert_eq!(*service.phase.borrow(), "error");
        assert!(service.error.borrow().is_some());
        assert!(!monitor.is_finished(), "the monitor goes on");
        service.closed.set(true);
        monitor.abort();
    });
}

/// Saves of `service` wait until the returned sender sends or is dropped; the receiver hears of each one's start.
fn slow_card(
    service: &Service,
) -> (
    std::sync::mpsc::Sender<()>,
    tokio::sync::mpsc::UnboundedReceiver<()>,
) {
    let (go, wait) = std::sync::mpsc::channel();
    let (started, starts) = tokio::sync::mpsc::unbounded_channel();
    let wait = std::sync::Mutex::new(wait);
    service.store.borrow_mut().slow = Some(std::sync::Arc::new(move || {
        let _ = started.send(());
        let _ = wait
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(20));
    }));
    (go, starts)
}

fn on_disk(dir: &std::path::Path) -> Value {
    Store::new(&dir.join("settings")).unwrap().load().unwrap()
}

#[test]
fn a_slow_card_holds_up_neither_the_panel_nor_the_monitor() {
    let dir = Scratch::new();
    let service = service(dir.path());
    let (go, mut starts) = slow_card(&service);
    block_on(async {
        let this = service.clone();
        let change = tokio::task::spawn_local(async move {
            this.action(&json!("save_as"), &json!({"name": "Warm"}), &json!(0))
                .await
                .unwrap()
        });
        starts.recv().await.unwrap();
        // The write is under way: the sound's lock is free for the monitor, which sees the new settings.
        drop(service.lock.try_lock().expect("free during the write"));
        assert_eq!(service.data()["presets"].as_array().unwrap().len(), 1);
        assert!(!change.is_finished());
        // Another change waits for its turn.
        assert!(service.changes.try_lock().is_err());
        go.send(()).unwrap();
        assert_eq!(change.await.unwrap()["ok"], json!(true));
    });
    assert!(!service.draft_dirty.get());
    service.store.borrow_mut().slow = None;
    assert_eq!(on_disk(dir.path()), service.data());
}

#[test]
fn a_change_that_cannot_be_saved_is_undone() {
    let dir = Scratch::new();
    let service = service(dir.path());
    let before = service.data();
    let blocked = dir.path().join("blocked");
    std::fs::create_dir_all(blocked.join("x")).unwrap();
    service.store.borrow_mut().path = blocked;
    let answer =
        block_on(service.action(&json!("save_as"), &json!({"name": "Warm"}), &json!(0))).unwrap();
    assert_eq!(
        answer["error"],
        json!("Settings could not be saved. Check free space.")
    );
    assert_eq!(service.data(), before);
    assert_eq!(service.revision.get(), 0);
    assert!(!service.draft_dirty.get());
}

#[test]
fn an_unload_during_a_slow_write_still_saves_the_change() {
    let dir = Scratch::new();
    let service = service(dir.path());
    let (go, mut starts) = slow_card(&service);
    block_on(async {
        let this = service.clone();
        let change = tokio::task::spawn_local(async move {
            this.action(&json!("save_as"), &json!({"name": "Warm"}), &json!(0))
                .await
        });
        starts.recv().await.unwrap();
        // The loader's stop does not wait for the thread that hangs on the first write.
        service.store.borrow_mut().slow = None;
        service.runtime.fake.borrow_mut().take();
        service.abandon().await;
        let saved = on_disk(dir.path());
        assert_eq!(saved["presets"][0]["name"], json!("Warm"));
        drop(go);
        let _ = change.await;
    });
}

#[test]
fn the_log_and_the_panel_never_get_a_bluetooth_address() {
    const ADDRESS: &str = "AA_BB_CC_DD_EE_FF";
    let dir = Scratch::new();
    let service = service(dir.path());
    {
        let mut data = service.data.borrow_mut();
        data["enabled"] = json!(true);
        data["target"] = json!(format!("bluez_output.{ADDRESS}.1"));
    }
    service.connecting(); // at boot, before the audio session lists its outputs
    assert_eq!(*service.phase.borrow(), "connecting");
    assert!(
        !service.message.borrow().contains(ADDRESS),
        "{}",
        service.message.borrow()
    );
}
