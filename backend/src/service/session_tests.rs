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
    Ok(match (tool, args.as_slice()) {
        ("pw-dump", _) if !live => if args.is_empty() { "[]" } else { "" }.to_owned(),
        ("pw-dump", _) => {
            if args.is_empty() {
                audio.controls = neutral(); // Only a start reads the whole graph, and the filter starts neutral.
            }
            let params: Value = serde_json::from_str(&control_payload(&audio.controls)).unwrap();
            json!([
                {"id": 70, "type": "PipeWire:Interface:Node",
                 "info": {"state": "running", "params": {"Props": [params]},
                          "props": {"node.name": SINK_NAME, "deckyeq.owner": runtime.owner, "object.serial": 200}}},
                {"id": 71, "type": "PipeWire:Interface:Node",
                 "info": {"props": {"node.name": PLAYBACK_NAME, "deckyeq.owner": runtime.owner}}},
                {"id": 72, "type": "PipeWire:Interface:Node", "info": {"props": {"node.name": runtime.target()}}},
                {"id": 73, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 71, "input-node-id": 72}},
            ])
            .to_string()
        }
        ("pw-cli", ["set-param", "70", "Props", payload]) => {
            for (key, value) in written(payload) {
                let control = audio.controls.iter_mut().find(|(k, _)| *k == key);
                control.expect("a known control").1 = value;
            }
            String::new()
        }
        ("pactl", ["--format=json", "list", "sinks"]) => {
            let mut sinks = audio.sinks.clone();
            if live {
                let mut own = sink(SINK_NAME, 3, "", UNITY_VOLUME);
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
                let sink = audio.sinks.iter_mut().find(|s| s["name"] == *name).unwrap();
                for (channel, value) in ["front-left", "front-right"].iter().zip(values) {
                    sink["volume"][channel]["value"] = json!(value.parse::<i64>().unwrap());
                }
            }
            String::new()
        }
        ("pactl", ["set-sink-mute", name, mute]) => {
            let sink = audio.sinks.iter_mut().find(|s| s["name"] == *name).unwrap();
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
    async fn act(&self, action: &str, payload: Value) {
        let revision = json!(self.service.revision.get());
        let action = json!(action);
        let answer = self.service.action(&action, &payload, &revision).await;
        let answer = answer.unwrap();
        assert_eq!(answer["ok"], json!(true), "{action}: {answer}");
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
            let saved = Store::new(&s.dir.path().join("settings"))
                .unwrap()
                .load()
                .unwrap();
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
fn an_unreadable_1_0_journal_is_set_aside_and_does_not_block_eq() {
    session(
        |_| {},
        |s| async move {
            s.owe(json!({"version": 3, "previous": []}));
            assert!(s.service.runtime.recover().await.is_err());
            assert!(!s.journal().exists());
            assert!(s.journal().with_file_name("routing.invalid.json").exists());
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
