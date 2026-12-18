// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// The whole service against a fake audio session: headphones, games, a crashing filter, and what 1.0 and 1.1 left behind.
use super::*;
use crate::graph::{
    Controls, LEGACY_SINK_NAME, LEVEL, MUTED, PLAYBACK_NAME, control_payload, controls, get,
    neutral, read_controls, same_controls,
};
use crate::py::Scratch;
use crate::runtime::UNITY_VOLUME;

const SPEAKER: &str = "alsa_output.speaker";
const HEADSET: &str = "bluez_output.headset";

/// What the fake tools read and change.
struct Audio {
    sinks: Vec<Value>,
    default: String,
    controls: Controls,
    /// Calls that change something, in order.
    writes: Vec<Vec<String>>,
    /// pactl fails to set a volume.
    silent: bool,
    /// pactl accepts a volume that the output does not take.
    stuck: bool,
    /// Our sink, listed while the filter runs.
    own: Value,
    /// No tool answers.
    dead: bool,
    /// PipeWire restarted: the filter's node is gone until the next start.
    gone: bool,
    /// WirePlumber never links the filter.
    unlinked: bool,
    refuses: Refuses,
    /// How often the outputs were listed.
    scans: usize,
}

/// What becomes of a written control.
#[derive(Clone, Copy, PartialEq)]
enum Refuses {
    Nothing,
    /// It stays as it was.
    Writes,
    /// It stays as it was, and the level is wrong from then on, so the old sound cannot be restored either.
    Everything,
}

impl Audio {
    fn sink(&mut self, name: &str) -> &mut Value {
        let sinks = self.sinks.iter_mut().chain([&mut self.own]);
        sinks.into_iter().find(|s| s["name"] == name).unwrap()
    }
}

struct Session {
    dir: Scratch,
    service: Rc<Service>,
    audio: Rc<RefCell<Audio>>,
}

fn sink(name: &str, index: u64, port: &str, volume: i64) -> Value {
    json!({"name": name, "index": index, "description": name, "active_port": port, "mute": false,
           "channel_map": ["front-left", "front-right"],
           "volume": {"front-left": {"value": volume}, "front-right": {"value": volume}}})
}

fn answer(
    audio: &mut Audio,
    runtime: &Runtime,
    tool: &str,
    args: &[String],
) -> Result<String, Error> {
    let live = runtime.has_process() && runtime.returncode().is_none();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let changes = tool == "pw-cli" || args.first().is_some_and(|a| a.starts_with("set-"));
    if changes {
        audio.writes.push(
            std::iter::once(tool)
                .chain(args.iter().copied())
                .map(str::to_owned)
                .collect(),
        );
    }
    if audio.dead {
        return Err(Error::new("ToolError", "no answer"));
    }
    if tool == "pw-dump" && args.is_empty() {
        audio.gone = false; // Only a start reads the whole graph.
    }
    Ok(match (tool, args.as_slice()) {
        ("pw-dump", _) if !live || audio.gone => if args.is_empty() { "[]" } else { "" }.to_owned(),
        ("pw-dump", _) => {
            if args.is_empty() {
                audio.controls = neutral(); // As the filter starts.
            }
            let params: Value = serde_json::from_str(&control_payload(&audio.controls)).unwrap();
            let mut objects = json!([
                {"id": 70, "type": "PipeWire:Interface:Node",
                 "info": {"state": "running", "params": {"Props": [params]},
                          "props": {"node.name": SINK_NAME, "deckyeq.owner": runtime.owner, "object.serial": 200}}},
                {"id": 71, "type": "PipeWire:Interface:Node",
                 "info": {"props": {"node.name": PLAYBACK_NAME, "deckyeq.owner": runtime.owner}}},
                {"id": 72, "type": "PipeWire:Interface:Node", "info": {"props": {"node.name": runtime.target()}}},
                {"id": 73, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 71, "input-node-id": 72}},
            ]);
            if audio.unlinked {
                objects.as_array_mut().unwrap().pop();
            }
            objects.to_string()
        }
        ("pw-cli", _) if audio.refuses == Refuses::Writes => String::new(),
        ("pw-cli", _) if audio.refuses == Refuses::Everything => {
            audio
                .controls
                .iter_mut()
                .find(|(k, _)| k == LEVEL)
                .unwrap()
                .1 = -1.5;
            String::new()
        }
        ("pw-cli", ["set-param", "70", "Props", payload]) => {
            for (key, value) in written(payload) {
                let control = audio.controls.iter_mut().find(|(k, _)| *k == key);
                control.expect("a known control").1 = value;
            }
            String::new()
        }
        ("pactl", ["--format=json", "list", "sinks"]) => {
            audio.scans += 1;
            let mut sinks = audio.sinks.clone();
            if live {
                let mut own = audio.own.clone();
                own["properties"] = json!({"deckyeq.owner": runtime.owner});
                sinks.push(own);
            }
            Value::Array(sinks).to_string()
        }
        ("pactl", ["get-default-sink"]) => format!("{}\n", audio.default),
        ("pactl", ["set-default-sink", name]) => {
            audio.default = (*name).to_owned();
            String::new()
        }
        ("pactl", ["set-sink-volume", ..]) if audio.silent => {
            return Err(Error::new("ToolError", "no answer"));
        }
        ("pactl", ["set-sink-volume", name, values @ ..]) => {
            if !audio.stuck {
                let sink = audio.sink(name);
                for (channel, value) in ["front-left", "front-right"].iter().zip(values) {
                    sink["volume"][channel]["value"] = json!(value.parse::<i64>().unwrap());
                }
            }
            String::new()
        }
        ("pactl", ["set-sink-mute", name, mute]) => {
            let sink = audio.sink(name);
            sink["mute"] = json!(*mute == "1");
            String::new()
        }
        other => panic!("unexpected call {other:?}"),
    })
}

/// The controls in a pw-cli payload.
fn written(payload: &str) -> Controls {
    let props: Value = serde_json::from_str(payload).unwrap();
    read_controls(&json!({"info": {"params": {"Props": [props]}}}))
}

/// Runs `test` with a speaker as the default output and a headset; `prepare` may leave files there first.
fn session<F: std::future::Future<Output = ()>>(
    prepare: impl FnOnce(&std::path::Path),
    test: impl FnOnce(Session) -> F,
) {
    let dir = Scratch::new();
    std::fs::create_dir_all(dir.path().join("settings")).unwrap();
    prepare(dir.path());
    let mut runtime = Runtime::new(&dir.path().join("runtime"), dir.path()).unwrap();
    runtime.supported = true;
    runtime.reason = None;
    runtime.stage_library = dir.path().join("stage.so");
    std::fs::write(&runtime.stage_library, "").unwrap(); // Never loaded.
    // Runs until the test asks for a crash.
    *runtime.fake_filter.borrow_mut() = Some(format!(
        "until [ -e '{}' ]; do sleep 0.05; done; echo \"cannot load $HOME/stage.so\" >&2; exit 3",
        dir.path().join("crash").display()
    ));
    let audio = Rc::new(RefCell::new(Audio {
        sinks: vec![
            sink(SPEAKER, 1, "analog-output-speaker", 45864),
            sink(HEADSET, 2, "headset", 45864),
        ],
        default: SPEAKER.into(),
        controls: neutral(),
        writes: vec![],
        silent: false,
        stuck: false,
        own: sink(SINK_NAME, 3, "", UNITY_VOLUME),
        dead: false,
        gone: false,
        unlinked: false,
        refuses: Refuses::Nothing,
        scans: 0,
    }));
    let runtime = Rc::new(runtime);
    let (weak, shared) = (Rc::downgrade(&runtime), audio.clone());
    *runtime.fake.borrow_mut() = Some(Rc::new(move |tool: &str, args: &[String]| {
        let runtime = weak.upgrade().expect("in use");
        answer(&mut shared.borrow_mut(), &runtime, tool, args)
    }));
    let service = Service::new(
        Store::new(&dir.path().join("settings")).unwrap(),
        runtime,
        PresetFiles::new(&dir.path().join("home")),
        "0.0.0".into(),
    )
    .unwrap();
    tokio::task::LocalSet::new().block_on(
        &tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap(),
        async {
            let runtime = service.runtime.clone();
            test(Session {
                dir,
                service,
                audio,
            })
            .await;
            runtime.stop(true).await.unwrap();
        },
    );
}

impl Session {
    async fn ask(&self, action: &str, payload: Value) -> Value {
        let revision = json!(self.service.revision.get());
        let action = json!(action);
        let answer = self.service.action(&action, &payload, &revision).await;
        answer.unwrap()
    }

    async fn act(&self, action: &str, payload: Value) -> Value {
        let answer = self.ask(action, payload).await;
        assert_eq!(answer["ok"], json!(true), "{action}: {answer}");
        answer
    }

    async fn refused(&self, action: &str, payload: Value) -> String {
        let answer = self.ask(action, payload).await;
        assert_eq!(answer["ok"], json!(false), "{action}: {answer}");
        answer["error"].as_str().unwrap().to_owned()
    }

    fn saved(&self) -> Value {
        let mut store = Store::new(&self.dir.path().join("settings")).unwrap();
        store.load().unwrap()
    }

    /// Waits until `done`, at most ten seconds.
    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            sleep(0.05).await;
        }
        panic!("{what}: never; phase {}", self.phase());
    }

    /// EQ on, on the speakers, with a bass boost.
    async fn enable(&self) {
        self.act("output", json!({"target": SPEAKER, "speakers_only": true}))
            .await;
        self.act("edit", json!({"eq": bass(4.0)})).await;
        self.act("enable", json!({"enabled": true})).await;
        assert_eq!(self.phase(), "active");
        assert!(self.plays(&bass(4.0)));
    }

    /// What the monitor does after an audio event.
    async fn event(&self) {
        let data = self.service.data();
        self.service.sync(&data, VERIFY_SECONDS).await.unwrap();
    }

    fn phase(&self) -> String {
        self.service.phase.borrow().clone()
    }

    fn port(&self, port: &str) {
        self.audio.borrow_mut().sinks[0]["active_port"] = json!(port);
    }

    fn plays(&self, eq: &Value) -> bool {
        let boost = self.service.data()["boost"].as_f64().unwrap();
        self.service.runtime.running()
            && same_controls(&self.audio.borrow().controls, &controls(eq, boost).unwrap())
    }

    fn level(&self, sink: usize) -> i64 {
        self.audio.borrow().sinks[sink]["volume"]["front-left"]["value"]
            .as_i64()
            .unwrap()
    }

    fn journal(&self) -> std::path::PathBuf {
        self.dir.path().join("runtime/routing.json")
    }

    fn owe(&self, journal: Value) {
        std::fs::write(self.journal(), journal.to_string()).unwrap();
    }
}

fn bass(gain: f64) -> Value {
    let mut eq = flat_eq();
    eq["bass"] = json!(gain);
    eq
}

/// A 1.0 journal that owes `target` its volume of 20000.
fn owed(target: &str, force: bool) -> Value {
    json!({"version": 3, "pending": [{"target": target, "port": "", "force": force,
                                      "level": {"values": [20000, 20000], "mute": false}}]})
}

#[test]
fn headphones_silence_the_speaker_sound_at_once_and_speakers_bring_it_back() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            s.audio.borrow_mut().writes.clear();
            s.port("analog-output-headphones");
            s.event().await;
            assert_eq!(s.phase(), "bypassed");
            assert!(!s.service.runtime.has_process());
            assert_eq!(s.service.data()["enabled"], json!(true));
            // One write, to silence; no ramp to neutral while the speaker sound plays on, no volume or output touched.
            let writes = std::mem::take(&mut s.audio.borrow_mut().writes);
            assert_eq!(writes.len(), 1, "{writes:?}");
            let muted = written(writes[0].last().unwrap());
            assert_eq!(get(&muted, LEVEL), Some(MUTED));
            assert_eq!(get(&muted, "stage:gain"), Some(0.0));

            // Edits meanwhile wait for the speakers.
            s.act("edit", json!({"eq": bass(2.0)})).await;
            assert!(!s.service.runtime.has_process());
            s.port("analog-output-speaker");
            s.event().await;
            assert_eq!(s.phase(), "active");
            assert!(s.plays(&bass(2.0)));
        },
    );
}

#[test]
fn headphones_plugged_in_while_the_filter_starts_never_get_the_speaker_sound() {
    session(
        |_| {},
        |s| async move {
            s.port("analog-output-headphones");
            let runtime = &s.service.runtime;
            let result = runtime.start(&bass(4.0), SPEAKER, 0.0, true).await;
            assert_eq!(result.unwrap_err().name(), "OutputGone");
            assert!(!runtime.has_process());
            assert!(same_controls(&s.audio.borrow().controls, &neutral()));
        },
    );
}

#[test]
fn turning_eq_off_hands_steam_back_to_the_output() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            s.audio.borrow_mut().default = SINK_NAME.into(); // DeckyEQ chosen in Steam.
            s.act("enable", json!({"enabled": false})).await;
            assert_eq!(s.audio.borrow().default, SPEAKER);
            assert!(!s.service.runtime.has_process());
            assert_eq!(s.phase(), "off");
        },
    );
}

#[test]
fn a_filter_that_crashes_is_paused_and_keeps_its_backoff() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            std::fs::write(s.dir.path().join("crash"), "").unwrap();
            for _ in 0..100 {
                if s.service.runtime.returncode().is_some()
                    && !s.service.runtime.log_text().is_empty()
                {
                    break;
                }
                sleep(0.05).await;
            }
            assert!(!s.service.runtime.running());
            s.event().await;
            assert_eq!(s.phase(), "error");
            // Why, without the home folder, which names the user.
            assert_eq!(
                s.service.error.borrow().as_deref(),
                Some("The equalizer stopped: cannot load ~/stage.so")
            );
            assert!(!s.service.runtime.has_process());
            let wait = |s: &Session| (s.service.retry_at.get() - now()).round();
            let mut waits = vec![wait(&s)];
            for _ in 0..4 {
                s.service.failed(&eq_error("no audio"));
                waits.push(wait(&s));
            }
            assert_eq!(waits, [8.0, 16.0, 32.0, 60.0, 60.0]);

            // Running again, but one that keeps dying must not start over at 8 seconds.
            std::fs::remove_file(s.dir.path().join("crash")).unwrap();
            s.event().await;
            assert_eq!(s.phase(), "active");
            assert_eq!(s.service.retry_at.get(), 0.0);
            assert_eq!(s.service.failures.get(), 5);
            s.service.failed_at.set(now() - STABLE_SECONDS - 1.0);
            s.event().await;
            assert_eq!(s.service.failures.get(), 0);
        },
    );
}

#[test]
fn a_game_gets_its_own_sound_and_gives_the_everyday_one_back() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            let hades = json!("1145360");
            let play = async |appid: Value| {
                let answer = s.service.set_game(&appid, &json!("Game")).await.unwrap();
                assert_eq!(answer["ok"], json!(true), "{answer}");
            };
            play(hades.clone()).await;
            s.act("own_sound", json!({"enabled": true, "appid": "1145360"}))
                .await;
            assert!(s.plays(&bass(4.0))); // It starts as what was playing.
            s.act("edit", json!({"eq": bass(-2.0)})).await;
            assert!(s.plays(&bass(-2.0)));
            play(Value::Null).await;
            assert!(s.plays(&bass(4.0)));
            play(json!("730")).await; // Without its own sound: nothing changes.
            assert!(s.plays(&bass(4.0)));
            play(hades).await;
            assert!(s.plays(&bass(-2.0)));
            // Both are on the disk, so a restart in the game loses neither.
            let saved = s.saved();
            assert_eq!(saved["scope"], json!("1145360"));
            assert_eq!(saved["working"], bass(-2.0));
            assert_eq!(saved["outside"]["working"], bass(4.0));
            s.act("own_sound", json!({"enabled": false, "appid": "1145360"}))
                .await;
            assert!(s.plays(&bass(4.0)));
        },
    );
}

#[test]
fn the_1_0_journal_gives_back_the_volume_and_the_output() {
    session(
        |_| {},
        |s| async move {
            s.audio.borrow_mut().sinks[0] = sink(SPEAKER, 1, "analog-output-speaker", UNITY_VOLUME);
            s.audio.borrow_mut().default = LEGACY_SINK_NAME.into();
            let level = json!({"values": [20000, 20000], "mute": false});
            s.owe(
                json!({"version": 2, "previous": SPEAKER, "volume_committed": true,
                       "volume": {"target": SPEAKER, "serial": "7", "original": level, "last": level}}),
            );
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(0), 20000);
            assert_eq!(s.audio.borrow().default, SPEAKER);
            assert!(!s.journal().exists());
        },
    );
}

#[test]
fn a_1_0_restore_waits_for_its_device_and_never_undoes_a_later_choice() {
    session(
        |_| {},
        |s| async move {
            let mut headset = s.audio.borrow_mut().sinks.pop().unwrap();
            s.owe(owed(HEADSET, false));
            s.enable().await; // Never blocked by what another device is owed.
            assert!(s.journal().exists());
            headset["volume"] = sink("", 0, "", UNITY_VOLUME)["volume"].clone();
            s.audio.borrow_mut().sinks.push(headset);
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(1), 20000);
            assert!(!s.journal().exists());

            // The speaker is no longer at 100%, where 1.0 held it: its volume was changed since.
            s.owe(owed(SPEAKER, false));
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(0), 45864);
            assert!(!s.journal().exists());
        },
    );
}

#[test]
fn a_1_0_restore_is_kept_after_a_hiccup_and_dropped_when_refused() {
    session(
        |_| {},
        |s| async move {
            s.owe(owed(SPEAKER, true));
            s.audio.borrow_mut().silent = true;
            s.service.runtime.recover().await.unwrap();
            assert!(s.journal().exists());
            s.audio.borrow_mut().silent = false;
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(0), 20000);
            assert!(!s.journal().exists());

            s.audio.borrow_mut().sinks[0] = sink(SPEAKER, 1, "analog-output-speaker", 45864);
            s.owe(owed(SPEAKER, true));
            s.audio.borrow_mut().stuck = true;
            s.service.runtime.recover().await.unwrap();
            assert!(!s.journal().exists());
        },
    );
}

#[test]
fn a_1_0_restore_waits_for_its_port() {
    session(
        |_| {},
        |s| async move {
            let mut journal = owed(SPEAKER, true);
            journal["pending"][0]["port"] = json!("analog-output-headphones");
            s.owe(journal);
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(0), 45864);
            s.port("analog-output-headphones");
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(0), 20000);
            assert!(!s.journal().exists());
        },
    );
}

#[test]
fn a_1_0_restore_is_made_once_while_another_still_waits() {
    session(
        |_| {},
        |s| async move {
            let mut journal = owed(SPEAKER, true);
            let dock = owed("alsa_output.dock", true);
            let pending = journal["pending"].as_array_mut().unwrap();
            pending.push(dock["pending"][0].clone());
            s.owe(journal);
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(0), 20000);
            s.audio.borrow_mut().sinks[0] = sink(SPEAKER, 1, "analog-output-speaker", 30000);
            s.service.runtime.recover().await.unwrap();
            assert_eq!(s.level(0), 30000, "the user's volume since");
            // Nothing new: the file is not written again on every audio event.
            s.owe(dock.clone());
            s.service.runtime.recover().await.unwrap();
            let kept = std::fs::read_to_string(s.journal()).unwrap();
            assert_eq!(kept, dock.to_string());
        },
    );
}

#[test]
fn the_1_0_journal_changes_the_output_only_from_its_own_to_a_connected_one() {
    session(
        |_| {},
        |s| async move {
            for (default, previous) in [(HEADSET, SPEAKER), (LEGACY_SINK_NAME, "alsa_output.gone")]
            {
                s.audio.borrow_mut().default = default.into();
                s.owe(json!({"version": 3, "previous": previous}));
                s.service.runtime.recover().await.unwrap();
                assert_eq!(s.audio.borrow().default, default);
            }
        },
    );
}

#[test]
fn a_1_0_journal_that_cannot_be_saved_does_not_block_eq() {
    use dk::fs::fault;
    session(
        |_| {},
        |s| async move {
            s.owe(owed("alsa_output.dock", true));
            fault::fail_after_bytes(0, fault::ENOSPC);
            let started = s
                .service
                .runtime
                .start(&bass(4.0), SPEAKER, 0.0, true)
                .await;
            assert!(!fault::steps().is_empty(), "it was tried");
            fault::clear();
            started.unwrap();
            assert!(s.plays(&bass(4.0)));
        },
    );
}

#[test]
fn an_unreadable_1_0_journal_is_set_aside_and_does_not_block_eq() {
    session(
        |_| {},
        |s| async move {
            let entry = owed(HEADSET, false)["pending"][0].clone();
            for bad in [
                json!({"version": 3, "previous": []}),
                json!({"version": 4}),
                json!({"version": 3, "pending": vec![entry; 9]}),
            ] {
                s.owe(bad.clone());
                assert!(s.service.runtime.recover().await.is_err(), "{bad}");
                assert!(!s.journal().exists());
                assert!(s.journal().with_file_name("routing.invalid.json").exists());
            }
            s.owe(json!({"version": 4}));
            s.enable().await;
        },
    );
}

/// Written by DeckyEQ 1.0.0 itself.
const SETTINGS_1_0: &str = include_str!("../../../tests/fixtures/settings-1.0.json");

#[test]
fn settings_of_1_0_are_kept_by_the_update() {
    session(
        |dir| std::fs::write(dir.join("settings/settings.json"), SETTINGS_1_0).unwrap(),
        |s| async move {
            assert_eq!(s.service.store.borrow().warning, None);
            let data = s.service.data();
            let old: Value = serde_json::from_str(SETTINGS_1_0).unwrap();
            for key in ["enabled", "target", "speakers_only", "selected"] {
                assert_eq!(data[key], old[key], "{key}");
            }
            let kept = |new: &Value, old: &Value| {
                for (key, value) in old.as_object().unwrap() {
                    assert!(py::eq(&new[key], value), "{key}: {}", new[key]);
                }
                // Added in 1.1, at what 1.0 sounded like.
                assert_eq!(
                    (&new["width"], &new["limiter"]),
                    (&json!(1.0), &json!(true))
                );
            };
            kept(&data["working"], &old["working"]);
            assert_eq!(data["presets"].as_array().unwrap().len(), 1);
            assert_eq!(data["presets"][0]["name"], json!("Warm"));
            kept(&data["presets"][0]["eq"], &old["presets"][0]["eq"]);
            assert_eq!(data["boost"], json!(0.0));
        },
    );
}

#[test]
fn settings_in_the_version_1_format_get_bell_bands() {
    let mut old: Value = serde_json::from_str(SETTINGS_1_0).unwrap();
    old["version"] = json!(1);
    old["presets"] = json!([]);
    old["selected"] = json!("flat");
    for band in old["working"]["bands"].as_array_mut().unwrap() {
        band.as_object_mut().unwrap().remove("type");
    }
    let data = validate_state(&old).unwrap();
    assert_eq!(data["version"], model::initial_state()["version"]);
    let band = &data["working"]["bands"][2];
    assert_eq!(
        (&band["type"], &band["gain"]),
        (&json!("peaking"), &json!(-3.0))
    );
}

#[test]
fn the_backup_of_1_1_is_used_once_when_the_settings_are_broken() {
    session(
        |dir| {
            let settings = dir.join("settings");
            std::fs::write(settings.join("settings.json"), "{broken").unwrap();
            std::fs::write(settings.join("settings.last-good.json"), SETTINGS_1_0).unwrap();
        },
        |s| async move {
            assert_eq!(s.service.data()["presets"][0]["name"], json!("Warm"));
            let warning = s.service.store.borrow().warning.clone().unwrap();
            assert!(warning.contains("Recovered"), "{warning}");
            let old = s.dir.path().join("settings/settings.last-good.json");
            assert!(!old.exists());
        },
    );
}

#[test]
fn a_change_the_audio_does_not_confirm_is_undone() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            let (before, revision) = (s.service.data(), s.service.revision.get());
            s.audio.borrow_mut().refuses = Refuses::Writes;
            let error = s.refused("edit", json!({"eq": bass(-2.0)})).await;
            assert!(error.contains("did not confirm"), "{error}");
            assert_eq!(
                (s.service.data(), s.service.revision.get()),
                (before, revision)
            );
            assert!(s.plays(&bass(4.0)));
            assert_eq!(s.phase(), "active");
        },
    );
}

#[test]
fn a_filter_whose_old_sound_cannot_be_restored_is_ended() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            s.audio.borrow_mut().refuses = Refuses::Everything;
            s.refused("edit", json!({"eq": bass(-2.0)})).await;
            // Playback goes on straight to the output, never through a filter in an unknown state.
            assert!(!s.service.runtime.has_process());
            assert_eq!(s.phase(), "error");
            let error = s.service.error.borrow().clone().unwrap();
            assert!(error.contains("Rollback:"), "{error}");
            assert_eq!(s.service.data()["working"], bass(4.0));
            s.audio.borrow_mut().refuses = Refuses::Nothing;
            s.act("refresh", json!({})).await; // Reconnect EQ
            assert!(s.plays(&bass(4.0)));
        },
    );
}

#[test]
fn a_silent_tool_costs_neither_the_sound_nor_the_monitor() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            s.audio.borrow_mut().dead = true;
            s.refused("edit", json!({"eq": bass(-2.0)})).await;
            assert!(s.service.owed.get(), "the monitor looks again");
            assert!(s.service.runtime.running());
            s.refused("refresh", json!({})).await;
            assert!(s.service.runtime.running());
            s.audio.borrow_mut().dead = false;
            s.event().await;
            assert!(s.plays(&bass(4.0)));

            // An outage that lasts pauses EQ, but only after the hiccups allowed.
            s.audio.borrow_mut().dead = true;
            s.service.tool_errors.set(TOOL_RETRIES - 1);
            let this = s.service.clone();
            let monitor = tokio::task::spawn_local(async move { this.watch().await });
            s.until("the last allowed hiccup", || {
                s.service.tool_errors.get() == TOOL_RETRIES
            })
            .await;
            assert!(s.service.runtime.running());
            s.until("paused", || s.phase() == "error").await;
            assert!(!s.service.runtime.has_process());
            monitor.abort();
            s.audio.borrow_mut().dead = false;
        },
    );
}

#[test]
fn audio_that_answers_late_at_boot_is_waited_for() {
    session(
        |dir| std::fs::write(dir.join("settings/settings.json"), SETTINGS_1_0).unwrap(),
        |s| async move {
            s.audio.borrow_mut().dead = true;
            s.service.start().await;
            assert_eq!(s.phase(), "connecting");
            assert_eq!(*s.service.error.borrow(), None);
            // However long it takes.
            s.service.tool_errors.set(TOOL_RETRIES);
            s.until("another try", || s.service.tool_errors.get() > TOOL_RETRIES)
                .await;
            assert_eq!(s.phase(), "connecting");
            s.audio.borrow_mut().dead = false;
            s.until("EQ on", || s.phase() == "active").await;
            let working = s.service.data()["working"].clone();
            assert!(s.plays(&working));
            s.service.close().await;
        },
    );
}

#[test]
fn a_pipewire_restart_rebuilds_the_filter_without_an_error() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            // While it restarts, no tool answers.
            s.audio.borrow_mut().dead = true;
            s.refused("edit", json!({"eq": bass(-2.0)})).await;
            s.audio.borrow_mut().dead = false;
            s.audio.borrow_mut().gone = true;
            s.event().await;
            assert!(!s.audio.borrow().gone, "started again");
            assert_eq!(s.phase(), "active");
            assert!(s.plays(&bass(4.0)));

            s.audio.borrow_mut().gone = true;
            s.act("edit", json!({"eq": bass(1.0)})).await;
            assert!(s.plays(&bass(1.0)));

            // Its output went with it: waited for, no error.
            s.audio.borrow_mut().gone = true;
            let speaker = s.audio.borrow_mut().sinks.remove(0);
            let data = s.service.data();
            s.service.rebuild(&data).await.unwrap();
            assert_eq!(s.phase(), "waiting");
            assert_eq!(*s.service.error.borrow(), None);
            s.audio.borrow_mut().sinks.insert(0, speaker);
            s.event().await;
            assert!(s.plays(&bass(1.0)));
        },
    );
}

#[test]
fn a_filter_that_does_not_start_leaves_eq_off_and_says_why() {
    session(
        |dir| std::fs::write(dir.join("crash"), "").unwrap(),
        |s| async move {
            s.audio.borrow_mut().unlinked = true; // It ends before it plays.
            let error = s.refused("enable", json!({"enabled": true})).await;
            assert_eq!(
                error,
                "PipeWire could not start the equalizer: cannot load ~/stage.so\n"
            );
            assert_eq!(s.service.data()["enabled"], json!(false));
            assert!(!s.service.runtime.has_process());
            assert_eq!(s.phase(), "off");
        },
    );
}

#[test]
fn a_filter_wireplumber_never_links_is_ended() {
    session(
        |_| {},
        |s| async move {
            s.audio.borrow_mut().sinks.pop(); // The speaker is the only output.
            s.audio.borrow_mut().unlinked = true;
            let error = s.refused("enable", json!({"enabled": true})).await;
            assert!(error.contains("needs WirePlumber 0.5"), "{error}");
            assert!(!s.service.runtime.has_process());
        },
    );
}

#[test]
fn another_deckyeq_filter_is_left_alone() {
    session(
        |_| {},
        |s| async move {
            let mut other = sink(SINK_NAME, 9, "", UNITY_VOLUME);
            other["properties"] = json!({"deckyeq.owner": "someone else"});
            s.audio.borrow_mut().sinks.push(other);
            let error = s.refused("enable", json!({"enabled": true})).await;
            assert!(error.starts_with("Another DeckyEQ"), "{error}");
            assert!(!s.service.runtime.has_process());
            assert_eq!(s.audio.borrow().writes, Vec::<Vec<String>>::new());
        },
    );
}

#[test]
fn a_filter_still_unloading_is_waited_for() {
    session(
        |_| {},
        |s| async move {
            let mut old = sink(SINK_NAME, 9, "", UNITY_VOLUME);
            old["properties"] = json!({"deckyeq.owner": "the last copy"});
            s.audio.borrow_mut().sinks.push(old);
            let eq = bass(4.0);
            let (started, ()) =
                tokio::join!(s.service.runtime.start(&eq, SPEAKER, 0.0, true), async {
                    s.until("seen", || s.audio.borrow().scans > 0).await;
                    s.audio.borrow_mut().sinks.pop();
                });
            started.unwrap();
            assert!(s.plays(&eq));
        },
    );
}

#[test]
fn a_filter_that_ignores_the_stop_is_killed() {
    session(
        |_| {},
        |s| async move {
            let pid = s.dir.path().join("pid");
            *s.service.runtime.fake_filter.borrow_mut() = Some(format!(
                "trap '' TERM; echo $$ > '{}'; while :; do sleep 0.05; done",
                pid.display()
            ));
            s.enable().await;
            let pid = std::fs::read_to_string(pid).unwrap();
            let process = std::path::PathBuf::from(format!("/proc/{}", pid.trim()));
            assert!(process.exists());
            s.act("enable", json!({"enabled": false})).await;
            assert!(!process.exists());
        },
    );
}

#[test]
fn choosing_deckyeq_in_steam_keeps_the_volume_heard() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            let choose = |own: i64, muted: bool| {
                let mut audio = s.audio.borrow_mut();
                audio.default = SINK_NAME.into();
                audio.own = sink(SINK_NAME, 3, "", own);
                audio.own["mute"] = json!(muted);
                audio.writes.clear();
            };
            let set = || -> Vec<String> {
                let audio = s.audio.borrow();
                let volumes = audio.writes.iter().filter(|w| w[1] == "set-sink-volume");
                volumes.map(|w| w[2].clone()).collect()
            };
            choose(UNITY_VOLUME / 2, false);
            s.event().await;
            assert_eq!(s.level(0), 45864 / 2);
            assert_eq!(
                s.audio.borrow().own["volume"]["front-left"]["value"],
                json!(UNITY_VOLUME)
            );
            assert_eq!(s.audio.borrow().default, SPEAKER);
            assert_eq!(set(), [SPEAKER, SINK_NAME]); // Never louder in between.

            choose(UNITY_VOLUME * 2, false);
            s.event().await;
            assert_eq!(s.level(0), 45864);
            assert_eq!(set(), [SINK_NAME, SPEAKER]);

            choose(UNITY_VOLUME, true);
            s.event().await;
            assert_eq!(s.audio.borrow().sinks[0]["mute"], json!(true));
            assert_eq!(s.audio.borrow().own["mute"], json!(false));
            assert_eq!(set(), [SPEAKER, SINK_NAME]); // Never heard in between.

            // Settled: nothing is written again.
            s.audio.borrow_mut().writes.clear();
            s.event().await;
            assert_eq!(s.audio.borrow().writes, Vec::<Vec<String>>::new());
        },
    );
}

#[test]
fn another_output_is_neither_taken_over_nor_changed() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            s.audio.borrow_mut().writes.clear();
            s.audio.borrow_mut().default = HEADSET.into();
            s.event().await;
            assert_eq!(s.phase(), "standby");
            let speaker = s.audio.borrow_mut().sinks.remove(0);
            s.event().await;
            assert_eq!(s.phase(), "waiting");
            assert!(!s.service.runtime.has_process());
            s.audio.borrow_mut().sinks.insert(0, speaker);
            s.event().await;
            assert_eq!(s.phase(), "standby");
            assert!(s.plays(&bass(4.0)));
            assert_eq!(s.audio.borrow().default, HEADSET);
            assert!(s.audio.borrow().writes.iter().all(|w| w[0] == "pw-cli"));
        },
    );
}

#[test]
fn turning_eq_on_picks_the_speakers_not_the_headset_playing_now() {
    session(
        |_| {},
        |s| async move {
            s.audio.borrow_mut().default = HEADSET.into();
            s.act("enable", json!({"enabled": true})).await;
            assert_eq!(s.service.data()["target"], json!(SPEAKER));
            s.act("enable", json!({"enabled": false})).await;
            // Any output allowed: the one in use.
            s.act("output", json!({"target": "", "speakers_only": false}))
                .await;
            s.act("enable", json!({"enabled": true})).await;
            assert_eq!(s.service.data()["target"], json!(HEADSET));
            s.act("enable", json!({"enabled": false})).await;
            s.act("output", json!({"target": "", "speakers_only": true}))
                .await;
            s.audio.borrow_mut().sinks.remove(0);
            assert_eq!(
                s.refused("enable", json!({"enabled": true})).await,
                "Choose a connected audio output in Output first."
            );
            assert_eq!(s.service.data()["enabled"], json!(false));
        },
    );
}

#[test]
fn a_restart_in_a_game_starts_with_the_everyday_sound() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            s.service
                .set_game(&json!("730"), &json!("Game"))
                .await
                .unwrap();
            s.act("own_sound", json!({"enabled": true, "appid": "730"}))
                .await;
            s.act("edit", json!({"eq": bass(-2.0)})).await;
            s.service.start().await;
            assert!(s.plays(&bass(4.0)));
            let saved = s.saved();
            assert_eq!(
                (&saved["scope"], &saved["working"]),
                (&json!(""), &bass(4.0))
            );
            assert_eq!(saved["games"]["730"]["working"], bass(-2.0));
            s.service.close().await;
        },
    );
}

#[test]
fn a_game_switch_the_audio_refuses_loses_neither_sound() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            let game = json!("730");
            s.service.set_game(&game, &json!("Game")).await.unwrap();
            s.act("own_sound", json!({"enabled": true, "appid": "730"}))
                .await;
            s.act("edit", json!({"eq": bass(-2.0)})).await;
            s.audio.borrow_mut().refuses = Refuses::Writes;
            let answer = s.service.set_game(&Value::Null, &json!("")).await.unwrap();
            assert_eq!(answer["ok"], json!(false));
            // Its sound still plays, so the panel still shows the game, and why.
            let state = s.service.snapshot();
            assert_eq!(state["game"]["appid"], game);
            assert_eq!(state["state"]["scope"], game);
            assert_eq!(state["audio"]["game_error"], answer["error"]);
            assert!(s.plays(&bass(-2.0)));
            s.audio.borrow_mut().refuses = Refuses::Nothing;
            let answer = s.service.set_game(&Value::Null, &json!("")).await.unwrap();
            assert_eq!(answer["ok"], json!(true));
            assert!(s.plays(&bass(4.0)));
            assert_eq!(s.service.data()["games"]["730"]["working"], bass(-2.0));
            assert_eq!(s.service.snapshot()["audio"]["game_error"], Value::Null);
        },
    );
}

#[test]
fn slider_edits_need_no_rescan_and_reach_the_disk_soon_after_or_at_the_unload() {
    session(
        |_| {},
        |s| async move {
            s.enable().await;
            let scans = s.audio.borrow().scans;
            s.act("edit", json!({"eq": bass(1.0), "boost": 6})).await;
            assert_eq!(s.audio.borrow().scans, scans);
            assert!(s.plays(&bass(1.0))); // with the boost
            assert_eq!(s.service.data()["boost"], json!(6.0));
            assert_eq!(s.saved()["working"], bass(4.0));
            s.until("saved", || !s.service.draft_dirty.get()).await;
            assert_eq!(s.saved()["working"], bass(1.0));
            assert_eq!(s.saved()["boost"], json!(6.0));

            s.act("edit", json!({"eq": bass(2.0)})).await;
            s.service.close().await;
            assert_eq!(s.saved()["working"], bass(2.0));
            assert!(!s.service.runtime.has_process());
            assert_eq!(s.refused("reset", json!({})).await, "DeckyEQ is unloading.");
        },
    );
}
