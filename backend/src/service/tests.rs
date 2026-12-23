// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_contract.py; tests/diff replays the actions against 1.2.0.
use super::*;
use crate::tests::{Scratch, bass, flat_eq, full};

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
        vec![
            Output {
                name: "alsa_output.speakers".into(),
                description: "Speakers".into(),
                port: "analog-output-speaker".into(),
                speaker: true,
            },
            Output {
                name: "bluez_output.headset".into(),
                description: "Bluetooth".into(),
                port: String::new(),
                speaker: false,
            },
        ],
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
        let s = &service;
        act(s, "edit", json!({"eq": eq})).await;
        act(s, "save_as", json!({"name": "Warm"})).await;
        act(s, "select", json!({"id": "flat"})).await;
        let game = s.set_game("1145360".into(), "Hades").await.unwrap();
        assert_eq!(game["ok"], json!(true), "{game}");
        let own = json!({"enabled": true, "appid": "1145360"});
        act(s, "own_sound", own).await;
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
fn stale_revisions_and_bad_requests_are_refused() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        let late = call(s, "reset", json!({}), 5).await.unwrap();
        assert_eq!(late["ok"], json!(false));
        assert_eq!(
            late["error"],
            json!("Settings changed meanwhile. Check them and try again.")
        );
        let builtin = "Built-in presets are read-only. Use Save as new… to keep your changes.";
        refused(s, "save", json!({}), builtin).await;
        // Never sent by the panel: a bug, not a refusal, and nothing changes.
        let before = s.data();
        for (action, payload) in [
            ("nope", json!({})),
            ("enable", json!({"enabled": 1})),
            ("rename", json!({})),
        ] {
            let e = call(s, action, payload, 0).await.unwrap_err();
            assert!(!e.is_refusal(), "{action}: {e}");
        }
        assert_eq!((s.data(), s.revision.get()), (before, 0));
        let game = s.set_game("12x".into(), "").await.unwrap();
        assert_eq!(game, json!({"ok": false, "error": "Invalid game."}));
        let unseen = "\u{200b}\u{200d}\u{2060}";
        let game = s.set_game("730".into(), unseen).await.unwrap();
        assert_eq!(game["state"]["game"]["name"], json!("App 730"));
        let none = play(s, "").await;
        assert_eq!(none["ok"], json!(true));
        assert_eq!(none["state"]["game"], Value::Null);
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
    // Renaming one must not silently change the panel's contract.
    for (name, payload) in [
        ("edit", json!({"eq": flat_eq(), "boost": 3})),
        ("enable", json!({"enabled": true})),
        ("output", json!({"target": "x", "speakers_only": true})),
        ("select", json!({"id": "flat"})),
        ("save_as", json!({"name": "Warm"})),
        ("save", json!({})),
        ("rename", json!({"id": "flat", "name": "Warm"})),
        ("delete", json!({"id": "flat"})),
        ("revert", json!({"id": "flat"})),
        ("reset", json!({})),
        ("import", json!({"path": "/x.json"})),
        ("own_sound", json!({"enabled": true, "appid": "730"})),
        ("forget_game", json!({"appid": "730"})),
        ("refresh", json!({})),
        ("export", json!({"all": true, "directory": "/x"})),
    ] {
        assert!(code.contains(&format!("\"{name}\"")), "{name}");
        let request = json!({"action": name, "payload": payload});
        assert!(Action::deserialize(request).is_ok(), "{name}");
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
    service.edited.set(true);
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
    service.data.borrow_mut().enabled = true;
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
        assert_eq!(service.phase.get(), Phase::Error);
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
    service.store.borrow_mut().card = Some(std::sync::Arc::new(move |written| {
        if written {
            return;
        }
        let _ = started.send(());
        let _ = wait
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(20));
    }));
    (go, starts)
}

fn on_disk(dir: &std::path::Path) -> Value {
    full(&Store::new(&dir.join("settings")).unwrap().load().unwrap())
}

#[test]
fn a_slow_card_holds_up_neither_the_panel_nor_the_monitor() {
    let dir = Scratch::new();
    let service = service(dir.path());
    let (go, mut starts) = slow_card(&service);
    block_on(async {
        let this = service.clone();
        let change = tokio::task::spawn_local(async move {
            call(&this, "save_as", json!({"name": "Warm"}), 0)
                .await
                .unwrap()
        });
        starts.recv().await.unwrap();
        // The write is under way: the sound's lock is free for the monitor, which sees the new settings.
        drop(service.lock.try_lock().expect("free during the write"));
        assert_eq!(service.data().presets.len(), 1);
        assert!(!change.is_finished());
        // Another change waits for its turn.
        assert!(service.changes.try_lock().is_err());
        go.send(()).unwrap();
        assert_eq!(change.await.unwrap()["ok"], json!(true));
    });
    assert!(!service.draft_dirty.get());
    service.store.borrow_mut().card = None;
    assert_eq!(on_disk(dir.path()), data(&service));
}

#[test]
fn a_change_that_cannot_be_saved_is_undone() {
    let dir = Scratch::new();
    let service = service(dir.path());
    let before = service.data();
    let blocked = dir.path().join("blocked");
    std::fs::create_dir_all(blocked.join("x")).unwrap();
    service.store.borrow_mut().path = blocked;
    let answer = block_on(ask(&service, "save_as", json!({"name": "Warm"})));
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
            call(&this, "save_as", json!({"name": "Warm"}), 0).await
        });
        starts.recv().await.unwrap();
        // The loader's stop does not wait for the thread that hangs on the first write.
        service.store.borrow_mut().card = None;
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
        data.enabled = true;
        data.target = format!("bluez_output.{ADDRESS}.1");
    }
    service.connecting(); // at boot, before the audio session lists its outputs
    assert_eq!(service.phase.get(), Phase::Connecting);
    assert!(
        !service.message.borrow().contains(ADDRESS),
        "{}",
        service.message.borrow()
    );
    service.data.borrow_mut().target = "alsa_output.speakers".into();
    service.set_phase(Phase::Off, "");
    service.connecting();
    assert_eq!(*service.message.borrow(), "Connecting to Speakers…");
}

#[test]
fn an_unexpected_error_reaches_the_panel_without_its_text() {
    let dir = Scratch::new();
    let service = service(dir.path());
    *service.runtime.fake.borrow_mut() = Some(Rc::new(|_: &str, _: &[String]| {
        Err(Error::other("/home/deck/private"))
    }));
    block_on(async {
        refused(&service, "enable", json!({"enabled": true}), UNEXPECTED).await;
    });
}

/// As the panel calls it, with the revision it showed.
async fn call(
    service: &Rc<Service>,
    action: &str,
    payload: Value,
    revision: i64,
) -> Result<Value, Error> {
    let payload = serde_json::from_value(payload).unwrap();
    service.perform(action.into(), payload, revision).await
}

async fn play(service: &Rc<Service>, appid: &str) -> Value {
    service.set_game(appid.into(), "Game").await.unwrap()
}

fn data(service: &Service) -> Value {
    full(&service.data())
}

async fn ask(service: &Rc<Service>, action: &str, payload: Value) -> Value {
    let revision = service.revision.get();
    call(service, action, payload, revision).await.unwrap()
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

#[test]
fn presets_are_saved_renamed_discarded_and_deleted() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        act(s, "edit", json!({"eq": bass(1.0)})).await;
        act(s, "reset", json!({})).await;
        assert_eq!(data(s)["working"], flat_eq());
        act(s, "edit", json!({"eq": bass(2.0)})).await;
        act(s, "save_as", json!({"name": "Warm"})).await;
        let id = data(s)["selected"].clone();
        act(s, "edit", json!({"eq": bass(3.0)})).await;
        act(s, "revert", json!({"id": id})).await;
        assert_eq!(data(s)["working"], bass(2.0));
        act(s, "edit", json!({"eq": bass(3.0)})).await;
        act(s, "save", json!({})).await;
        assert_eq!(data(s)["presets"][0]["eq"], bass(3.0));
        act(s, "rename", json!({"id": id, "name": " WARM "})).await; // its own name, in another case
        assert_eq!(data(s)["presets"][0]["name"], json!("WARM"));
        let taken = "A preset already uses that name.";
        refused(s, "rename", json!({"id": id, "name": "more BASS"}), taken).await;

        // A dialog that was open while another preset was chosen.
        let changed = "The selected preset changed. Check it and try again.";
        for action in ["rename", "delete", "revert"] {
            refused(s, action, json!({"id": "flat", "name": "X"}), changed).await;
        }

        // A game's sound that came from a deleted preset stays as it is.
        play(s, "730").await;
        act(s, "own_sound", json!({"enabled": true, "appid": "730"})).await;
        play(s, "").await;
        act(s, "delete", json!({"id": id})).await;
        let data = data(s);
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

        for id in State::default().all_presets().map(|p| &p.id) {
            act(s, "select", json!({"id": id})).await;
            let renamed = "Built-in presets cannot be renamed.";
            refused(s, "rename", json!({"id": id, "name": "X"}), renamed).await;
            let deleted = "Built-in presets cannot be deleted.";
            refused(s, "delete", json!({"id": id}), deleted).await;
        }
    });
}

#[test]
fn a_saved_preset_reaches_the_other_sounds_that_play_it_unedited() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        act(s, "edit", json!({"eq": bass(1.0)})).await;
        act(s, "save_as", json!({"name": "Other"})).await; // The same sound under another name.
        let other = data(s)["selected"].clone();
        act(s, "save_as", json!({"name": "Mine"})).await;
        for appid in ["1", "2", "3"] {
            play(s, appid).await;
            act(s, "own_sound", json!({"enabled": true, "appid": appid})).await;
        }
        act(s, "select", json!({"id": other})).await;
        play(s, "2").await;
        act(s, "edit", json!({"eq": bass(7.0)})).await;
        let working = |appid: &str| data(s)["games"][appid]["working"].clone();

        // Saved for every day: in game 1 too, but neither over game 2's edit nor in game 3's other preset.
        play(s, "").await;
        act(s, "edit", json!({"eq": bass(2.0)})).await;
        act(s, "save", json!({})).await;
        assert_eq!(working("1"), bass(2.0));
        assert_eq!(working("2"), bass(7.0));
        assert_eq!(working("3"), bass(1.0));
        assert_eq!(play(s, "1").await["state"]["dirty"], json!(false));

        // Saved in the game: the everyday sound follows.
        act(s, "edit", json!({"eq": bass(3.0)})).await;
        act(s, "save", json!({})).await;
        assert_eq!(data(s)["outside"]["working"], bass(3.0));
        assert_eq!(play(s, "").await["state"]["dirty"], json!(false));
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
        let id = data(s)["selected"].clone();
        play(s, "730").await;
        act(s, "own_sound", json!({"enabled": true, "appid": "730"})).await;
        act(s, "select", other.clone()).await;
        play(s, "").await;
        act(s, "select", other).await;
        play(s, "440").await;
        act(s, "own_sound", json!({"enabled": true, "appid": "440"})).await;
        act(s, "select", json!({"id": id})).await;
        act(s, "delete", json!({"id": id})).await;
        let data = data(s);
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
    service.store.borrow_mut().card = Some(std::sync::Arc::new(move |written| {
        count.fetch_add(usize::from(written), Ordering::Relaxed);
    }));
    block_on(async {
        act(&service, "edit", json!({"eq": bass(2.0)})).await;
        act(&service, "save_as", json!({"name": "Warm"})).await;
        sleep(DRAFT_SAVE_SECONDS + 0.5).await;
    });
    assert_eq!(writes.load(Ordering::Relaxed), 1);
}

#[test]
fn the_legion_go_2_preset_sets_the_volume_boost_until_another_one_is_chosen() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        let select = async |id: &str, note: Option<&str>, boost: f64| {
            let answer = act(s, "select", json!({"id": id})).await;
            assert_eq!(answer["message"], json!(note), "{id}");
            assert_eq!(s.data().boost, boost, "{id}");
        };
        let boost = |boost: f64| act(s, "edit", json!({"eq": bass(1.0), "boost": boost}));
        let (set, back) = ("Volume boost set to 9 dB", "Volume boost back to 2.5 dB");
        select("more-bass", None, 0.0).await;
        boost(2.5).await;
        select("legion-go-2", Some(set), 9.0).await;
        // Kept over a restart, slider edits and a reset; chosen again it is still the user's.
        assert_eq!(on_disk(dir.path())["boost_before"], json!(2.5));
        assert_eq!(State::read(&on_disk(dir.path())).unwrap(), s.data());
        act(s, "edit", json!({"eq": bass(2.0)})).await;
        act(s, "reset", json!({})).await;
        select("legion-go-2", None, 9.0).await;
        select("flat", Some(back), 2.5).await;
        select("more-bass", None, 2.5).await;

        // Moved by the user, also back to the same value: theirs.
        select("legion-go-2", Some(set), 9.0).await;
        boost(9.0).await;
        select("flat", None, 9.0).await;
        // Theirs before: nothing to give back.
        select("legion-go-2", None, 9.0).await;
        select("flat", None, 9.0).await;

        // Saved as a preset of their own.
        boost(2.5).await;
        select("legion-go-2", Some(set), 9.0).await;
        act(s, "save_as", json!({"name": "Mine"})).await;
        select("flat", None, 9.0).await;
    });
}

#[test]
fn a_games_own_sound_never_moves_the_volume_boost() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        let own = json!({"enabled": true, "appid": "730"});
        play(s, "730").await;
        act(s, "own_sound", own.clone()).await;
        let answer = act(s, "select", json!({"id": "legion-go-2"})).await;
        assert_eq!(
            answer["message"],
            json!(
                "This preset is tuned for Volume boost 9 dB. Yours is shared by every game and stays at 0 dB."
            )
        );
        assert_eq!((s.data().boost, s.data().boost_before), (0.0, None));

        // The everyday sound brings the boost; what the game chooses or saves takes none of it back.
        play(s, "").await;
        act(s, "select", json!({"id": "legion-go-2"})).await;
        play(s, "730").await;
        act(s, "select", json!({"id": "flat"})).await;
        act(s, "save_as", json!({"name": "Game"})).await;
        assert_eq!((s.data().boost, s.data().boost_before), (9.0, Some(0.0)));
        play(s, "").await;
        act(s, "select", json!({"id": "flat"})).await;
        assert_eq!((s.data().boost, s.data().boost_before), (0.0, None));
    });
}

#[test]
fn a_game_sound_is_for_the_game_shown_and_can_be_forgotten_from_outside_it() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        let changed = "The running game changed. Check the sound and try again.";
        play(s, "730").await;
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
        play(s, "").await;
        let late = call(s, "reset", json!({}), everyday).await;
        assert_eq!(
            late.unwrap()["error"],
            json!("The game's sound was switched. Your change was not applied; try again.")
        );
        act(s, "forget_game", json!({"appid": "730"})).await;
        let none = "That game has no sound of its own.";
        refused(s, "forget_game", json!({"appid": "730"}), none).await;
        assert_eq!(data(s)["games"], json!({}));

        // Forgotten while it runs: back to the everyday sound.
        play(s, "730").await;
        act(s, "own_sound", json!({"enabled": true, "appid": "730"})).await;
        act(s, "edit", json!({"eq": bass(5.0)})).await;
        act(s, "forget_game", json!({"appid": "730"})).await;
        assert_eq!(
            (&data(s)["scope"], &data(s)["working"]),
            (&json!(""), &flat_eq())
        );
    });
}

#[test]
fn a_game_sound_switched_off_is_kept_until_it_is_switched_on_or_forgotten() {
    let dir = Scratch::new();
    let service = service(dir.path());
    block_on(async {
        let s = &service;
        let own = |enabled: bool| act(s, "own_sound", json!({"enabled": enabled, "appid": "730"}));
        let plays = |scope: &str, eq: Value| {
            assert_eq!(
                (&data(s)["scope"], &data(s)["working"]),
                (&json!(scope), &eq)
            );
        };
        play(s, "730").await;
        own(false).await; // Never on: nothing to keep.
        assert_eq!(data(s)["games"], json!({}));
        own(true).await;
        act(s, "edit", json!({"eq": bass(5.0)})).await;
        let answer = own(false).await;
        let shown = json!({"730": {"name": "Game", "off": true}});
        assert_eq!(answer["state"]["state"]["games"], shown);
        plays("", flat_eq());
        // Off for its next runs and over a restart too.
        play(s, "").await;
        play(s, "730").await;
        plays("", flat_eq());
        assert!(!s.draft_dirty.get()); // The switches changed nothing to save.
        assert_eq!(on_disk(dir.path())["games"]["730"]["off"], json!(true));
        assert_eq!(State::read(&on_disk(dir.path())).unwrap(), s.data());
        act(s, "edit", json!({"eq": bass(1.0)})).await; // The everyday sound.

        let answer = own(true).await;
        let shown = json!({"730": {"name": "Game"}});
        assert_eq!(answer["state"]["state"]["games"], shown);
        plays("730", bass(5.0));
        own(false).await;
        plays("", bass(1.0));
        act(s, "forget_game", json!({"appid": "730"})).await;
        plays("", bass(1.0));
        assert_eq!(data(s)["games"], json!({}));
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
        assert_eq!(data(s)["presets"][0]["eq"], flat_eq());
        s.data.borrow_mut().presets.clear();
        let none = "You have no saved presets yet. Save one first, or use Export this sound.";
        refused(s, "export", json!({"all": true}), none).await;

        act(s, "edit", json!({"eq": bass(2.0)})).await;
        act(s, "save_as", json!({"name": "Warm"})).await;
        act(s, "edit", json!({"eq": bass(3.0)})).await; // The sound as it is now, not as saved.
        let path = act(s, "export", json!({})).await["path"].clone();
        let bank = act(s, "export", json!({"all": true})).await["path"].clone();
        let working = data(s)["working"].clone();
        let answer = act(s, "import", json!({"path": path})).await;
        assert_eq!(
            answer["message"],
            json!("Imported 1 preset. Select one to hear it.")
        );
        let now = data(s);
        assert_eq!(now["presets"][1]["eq"], bass(3.0));
        assert_ne!(now["presets"][1]["name"], json!("Warm"));
        assert_eq!(now["working"], working);
        act(s, "import", json!({"path": bank})).await;
        assert_eq!(data(s)["presets"][2]["eq"], bass(2.0));

        let bad = home.join("bad.json");
        std::fs::write(&bad, "{").unwrap();
        let before = s.data();
        let answer = ask(s, "import", json!({"path": bad.to_str()})).await;
        assert_eq!(answer["ok"], json!(false));
        assert_eq!(s.data(), before);

        act(s, "save_as", json!({"name": "Two"})).await;
        let bank = act(s, "export", json!({"all": true})).await["path"].clone();
        while s.data().presets.len() < MAX_PRESETS - 1 {
            let mut data = s.data.borrow_mut();
            data.create_preset("More", EqSettings::flat()).unwrap();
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
        assert_eq!(service.phase.get(), Phase::Unavailable);
        service.owed.set(true); // A short wait.
        service.watch_once().await.unwrap();
        assert_eq!(service.phase.get(), Phase::Unavailable);
        act(&service, "edit", json!({"eq": bass(2.0)})).await;
        act(&service, "save_as", json!({"name": "Warm"})).await;
        let on = json!({"enabled": true});
        refused(&service, "enable", on, "No audio tools.").await;
        assert_eq!(on_disk(dir.path())["working"], bass(2.0));
        // EQ was left on while there still was audio.
        service.owed.set(false);
        service.data.borrow_mut().enabled = true;
        act(&service, "edit", json!({"eq": bass(3.0)})).await;
        assert_eq!(data(&service)["working"], bass(3.0));
        service.close().await;
    });
}
