// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_contract.py; tests/diff replays the actions against 1.2.0.
use super::*;
use crate::tests::Scratch;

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
        for none in [json!(""), json!(0), Value::Null] {
            let answer = service.set_game(&none, &json!("")).await.unwrap();
            assert_eq!(answer["ok"], json!(true), "{none}");
            assert_eq!(answer["state"]["game"], Value::Null);
        }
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
    service.data.borrow_mut()["target"] = json!("alsa_output.speakers");
    service.set_phase("off", "");
    service.connecting();
    assert_eq!(*service.message.borrow(), "Connecting to Speakers…");
}

#[test]
fn an_unexpected_error_reaches_the_panel_without_its_text() {
    let dir = Scratch::new();
    let service = service(dir.path());
    *service.runtime.fake.borrow_mut() = Some(Rc::new(|_: &str, _: &[String]| {
        Err(Error::new("KeyError", "/home/deck/private"))
    }));
    block_on(async {
        let error = "Unexpected error (KeyError). Details are in the Decky log.";
        refused(&service, "enable", json!({"enabled": true}), error).await;
    });
}

async fn ask(service: &Rc<Service>, action: &str, payload: Value) -> Value {
    let revision = json!(service.revision.get());
    let action = json!(action);
    service.action(&action, &payload, &revision).await.unwrap()
}

async fn act(service: &Rc<Service>, action: &str, payload: Value) -> Value {
    let answer = ask(service, action, payload).await;
    assert_eq!(answer["ok"], json!(true), "{action}: {answer}");
    answer
}

async fn refused(service: &Rc<Service>, action: &str, payload: Value, text: &str) {
    let before = service.data();
    let answer = ask(service, action, payload).await;
    assert_eq!(
        (&answer["ok"], &answer["error"]),
        (&json!(false), &json!(text))
    );
    assert_eq!(service.data(), before, "{action}");
}

fn bass(gain: f64) -> Value {
    let mut eq = flat_eq();
    eq["bass"] = json!(gain);
    eq
}

#[test]
fn presets_are_saved_renamed_discarded_and_deleted() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        act(s, "edit", json!({"eq": bass(1.0)})).await;
        act(s, "reset", json!({})).await;
        assert_eq!(s.data()["working"], flat_eq());
        act(s, "edit", json!({"eq": bass(2.0)})).await;
        act(s, "save_as", json!({"name": "Warm"})).await;
        let id = s.data()["selected"].clone();
        act(s, "edit", json!({"eq": bass(3.0)})).await;
        act(s, "revert", json!({"id": id})).await;
        assert_eq!(s.data()["working"], bass(2.0));
        act(s, "edit", json!({"eq": bass(3.0)})).await;
        act(s, "save", json!({})).await;
        assert_eq!(s.data()["presets"][0]["eq"], bass(3.0));
        act(s, "rename", json!({"id": id, "name": " WARM "})).await; // its own name, in another case
        assert_eq!(s.data()["presets"][0]["name"], json!("WARM"));
        let taken = "A preset already uses that name.";
        refused(s, "rename", json!({"id": id, "name": "more BASS"}), taken).await;

        // A dialog that was open while another preset was chosen.
        let changed = "The selected preset changed. Check it and try again.";
        for action in ["rename", "delete", "revert"] {
            refused(s, action, json!({"id": "flat", "name": "X"}), changed).await;
        }

        // A game's sound that came from a deleted preset stays as it is.
        s.set_game(&json!("730"), &json!("Game")).await.unwrap();
        act(s, "own_sound", json!({"enabled": true, "appid": "730"})).await;
        s.set_game(&Value::Null, &json!("")).await.unwrap();
        act(s, "delete", json!({"id": id})).await;
        let data = s.data();
        assert_eq!(data["presets"], json!([]));
        assert_eq!(
            (&data["selected"], &data["working"]),
            (&json!("flat"), &flat_eq())
        );
        let game = &data["games"]["730"];
        assert_eq!(
            (&game["selected"], &game["working"]),
            (&json!("flat"), &bass(3.0))
        );
        assert_eq!(on_disk(dir.path()), data);

        for id in FACTORY_IDS {
            act(s, "select", json!({"id": id})).await;
            let renamed = "Built-in presets cannot be renamed.";
            refused(s, "rename", json!({"id": id, "name": "X"}), renamed).await;
            let deleted = "Built-in presets cannot be deleted.";
            refused(s, "delete", json!({"id": id}), deleted).await;
        }
    });
}

#[test]
fn deleting_a_preset_leaves_the_sounds_of_others_alone() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        let other = json!({"id": "more-bass"});
        act(s, "save_as", json!({"name": "Warm"})).await;
        let id = s.data()["selected"].clone();
        s.set_game(&json!("730"), &json!("Game")).await.unwrap();
        act(s, "own_sound", json!({"enabled": true, "appid": "730"})).await;
        act(s, "select", other.clone()).await;
        s.set_game(&Value::Null, &json!("")).await.unwrap();
        act(s, "select", other).await;
        s.set_game(&json!("440"), &json!("Game")).await.unwrap();
        act(s, "own_sound", json!({"enabled": true, "appid": "440"})).await;
        act(s, "select", json!({"id": id})).await;
        act(s, "delete", json!({"id": id})).await;
        let data = s.data();
        assert_eq!(data["selected"], json!("flat"));
        assert_eq!(data["outside"]["selected"], json!("more-bass"));
        assert_eq!(data["games"]["730"]["selected"], json!("more-bass"));
    });
}

#[test]
fn a_saved_change_takes_the_slider_edits_before_it_along_in_one_write() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = Scratch::new();
    let service = service(dir.path());
    let writes = std::sync::Arc::new(AtomicUsize::new(0));
    let count = writes.clone();
    service.store.borrow_mut().slow = Some(std::sync::Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    }));
    block_on(async {
        act(&service, "edit", json!({"eq": bass(2.0)})).await;
        act(&service, "save_as", json!({"name": "Warm"})).await;
        sleep(DRAFT_SAVE_SECONDS + 0.5).await;
    });
    assert_eq!(writes.load(Ordering::Relaxed), 1);
}

#[test]
fn only_the_legion_go_2_preset_sets_the_volume_boost() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        act(&service, "select", json!({"id": "more-bass"})).await;
        assert_eq!(service.data()["boost"], json!(0.0));
        act(&service, "select", json!({"id": "legion-go-2"})).await;
        assert_eq!(service.data()["boost"], json!(9.0));
        act(&service, "select", json!({"id": "flat"})).await;
        assert_eq!(service.data()["boost"], json!(9.0));
    });
}

#[test]
fn a_game_sound_is_for_the_game_shown_and_can_be_forgotten_from_outside_it() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        let changed = "The running game changed. Check the sound and try again.";
        s.set_game(&json!("730"), &json!("Game")).await.unwrap();
        refused(
            s,
            "own_sound",
            json!({"enabled": true, "appid": "440"}),
            changed,
        )
        .await;
        let everyday = s.revision.get();
        act(s, "own_sound", json!({"enabled": true, "appid": "730"})).await;
        // Sent for the everyday sound, as the panel showed it.
        refused(s, "reset", json!({"scope": ""}), changed).await;
        act(s, "edit", json!({"eq": bass(5.0), "scope": "730"})).await;
        s.set_game(&Value::Null, &json!("")).await.unwrap();
        let late = s
            .action(&json!("reset"), &json!({}), &json!(everyday))
            .await;
        assert_eq!(
            late.unwrap()["error"],
            json!("The game's sound was switched. Your change was not applied; try again.")
        );
        act(s, "forget_game", json!({"appid": "730"})).await;
        let none = "That game has no sound of its own.";
        refused(s, "forget_game", json!({"appid": "730"}), none).await;
        assert_eq!(s.data()["games"], json!({}));

        // Forgotten while it runs: back to the everyday sound.
        s.set_game(&json!("730"), &json!("Game")).await.unwrap();
        act(s, "own_sound", json!({"enabled": true, "appid": "730"})).await;
        act(s, "edit", json!({"eq": bass(5.0)})).await;
        act(s, "forget_game", json!({"appid": "730"})).await;
        assert_eq!(
            (&s.data()["scope"], &s.data()["working"]),
            (&json!(""), &flat_eq())
        );
    });
}

#[test]
fn an_exported_preset_comes_back_and_a_bad_file_changes_nothing() {
    let dir = Scratch::new();
    let home = dk::fs::realpath(dir.path()).join("home");
    std::fs::create_dir_all(&home).unwrap();
    let service = service(dir.path());
    if cfg!(windows) {
        return; // Paths from the panel start with /.
    }
    block_on(async {
        let s = &service;
        let path = act(s, "export", json!({})).await["path"].clone();
        act(s, "import", json!({"path": path})).await; // Into an empty library.
        assert_eq!(s.data()["presets"][0]["eq"], flat_eq());
        s.data.borrow_mut()["presets"] = json!([]);

        act(s, "edit", json!({"eq": bass(2.0)})).await;
        act(s, "save_as", json!({"name": "Warm"})).await;
        act(s, "edit", json!({"eq": bass(3.0)})).await; // The sound as it is now, not as saved.
        let path = act(s, "export", json!({})).await["path"].clone();
        let bank = act(s, "export", json!({"all": true})).await["path"].clone();
        let working = s.data()["working"].clone();
        let answer = act(s, "import", json!({"path": path})).await;
        assert_eq!(
            answer["message"],
            json!("Imported 1 preset. Select one to hear it.")
        );
        let data = s.data();
        assert_eq!(data["presets"][1]["eq"], bass(3.0));
        assert_ne!(data["presets"][1]["name"], json!("Warm"));
        assert_eq!(data["working"], working);
        act(s, "import", json!({"path": bank})).await;
        assert_eq!(s.data()["presets"][2]["eq"], bass(2.0));

        let bad = home.join("bad.json");
        std::fs::write(&bad, "{").unwrap();
        let before = s.data();
        let answer = ask(s, "import", json!({"path": bad.to_str()})).await;
        assert_eq!(answer["ok"], json!(false));
        assert_eq!(s.data(), before);

        act(s, "save_as", json!({"name": "Two"})).await;
        let bank = act(s, "export", json!({"all": true})).await["path"].clone();
        let more =
            || create_preset(&mut s.data.borrow_mut(), Some(&json!("More")), &flat_eq()).unwrap();
        while s.data()["presets"].as_array().unwrap().len() < MAX_PRESETS - 1 {
            more();
        }
        let room = "This file has 4 presets; there is room for 1.";
        refused(s, "import", json!({"path": bank}), room).await;
        act(s, "import", json!({"path": path})).await; // Just fits.
        let full = "The preset library is full. Delete some presets first.";
        refused(s, "import", json!({"path": path}), full).await;
    });
}

#[test]
fn without_audio_the_presets_still_work_and_eq_says_why_it_cannot() {
    let dir = Scratch::new();
    let mut runtime = Runtime::new(&dir.path().join("runtime"), dir.path()).unwrap();
    runtime.supported = false;
    runtime.reason = Some("No audio tools.".into());
    *runtime.fake.borrow_mut() = Some(Rc::new(|tool: &str, _: &[String]| {
        panic!("{tool} must not run")
    }));
    let service = Service::new(
        Store::new(&dir.path().join("settings")).unwrap(),
        Rc::new(runtime),
        PresetFiles::new(dir.path()),
        "0.0.0".into(),
    )
    .unwrap();
    block_on(async {
        service.start().await;
        assert_eq!(*service.phase.borrow(), "unavailable");
        service.owed.set(true); // A short wait.
        service.watch_once().await.unwrap();
        assert_eq!(*service.phase.borrow(), "unavailable");
        act(&service, "edit", json!({"eq": bass(2.0)})).await;
        act(&service, "save_as", json!({"name": "Warm"})).await;
        let on = json!({"enabled": true});
        refused(&service, "enable", on, "No audio tools.").await;
        assert_eq!(on_disk(dir.path())["working"], bass(2.0));
        service.close().await;
    });
}
