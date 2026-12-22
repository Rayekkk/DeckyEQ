// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// The ordering that keeps the volume safe, and parsers of tool output; tests/diff replays whole sessions against 1.2.0
// with fake PipeWire tools.
use proptest::prelude::*;

use super::*;
use crate::tests::Scratch;
use crate::tests::{any_json, bass, generated, read_eq};

fn runtime(dir: &Path) -> Runtime {
    let mut runtime = Runtime::new(&dir.join("runtime"), dir).unwrap();
    runtime.supported = true;
    runtime
}

/// A fake filter node whose Props follow pw-cli set-param, and a log of every write.
fn fake_node(
    runtime: &Runtime,
    start: &Controls,
) -> (Rc<RefCell<Value>>, Rc<RefCell<Vec<Controls>>>) {
    let params: Vec<Value> = start
        .iter()
        .flat_map(|(k, v)| [json!(k), json!(v)])
        .collect();
    let node = json!({"id": 42, "type": "PipeWire:Interface:Node",
                      "info": {"state": "running", "props": {"node.name": SINK_NAME, "deckyeq.owner": runtime.owner,
                                                             "object.serial": 7},
                               "params": {"Props": [{"params": params}]}}});
    let node = Rc::new(RefCell::new(node));
    let writes = Rc::new(RefCell::new(vec![]));
    let (n, w) = (node.clone(), writes.clone());
    *runtime.fake.borrow_mut() = Some(Rc::new(move |tool: &str, args: &[String]| match tool {
        "pw-dump" => Ok(format!("[{}]", n.borrow())),
        "pw-cli" => {
            assert_eq!(
                (args[0].as_str(), args[1].as_str(), args[2].as_str()),
                ("set-param", "42", "Props")
            );
            let payload: Value = serde_json::from_str(&args[3]).unwrap();
            let pairs: Controls = payload["params"]
                .as_array()
                .unwrap()
                .chunks(2)
                .map(|p| (p[0].as_str().unwrap().to_owned(), p[1].as_f64().unwrap()))
                .collect();
            let mut current = read_controls(&n.borrow());
            for (k, v) in &pairs {
                current.iter_mut().find(|(c, _)| c == k).unwrap().1 = *v;
            }
            let params: Vec<Value> = current
                .iter()
                .flat_map(|(k, v)| [json!(k), json!(v)])
                .collect();
            n.borrow_mut()["info"]["params"]["Props"] = json!([{"params": params}]);
            w.borrow_mut().push(pairs);
            Ok(String::new())
        }
        other => panic!("unexpected tool {other}"),
    }));
    runtime.st.borrow_mut().node = Some(node.borrow().clone());
    (node, writes)
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn a_boost_lowers_the_level_before_the_filters_change() {
    let dir = Scratch::new();
    let runtime = runtime(dir.path());
    let (node, writes) = fake_node(&runtime, &neutral());
    let expected = controls(&read_eq(&bass(9.0)), 0.0);
    let level = graph::get(&expected, LEVEL).unwrap();
    assert!(level < 0.0);
    block_on(runtime.write(&expected, false)).unwrap();
    let writes = writes.borrow();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0], vec![(LEVEL.to_owned(), level)]); // never louder in between
    assert!(writes[1].iter().all(|(k, _)| k != LEVEL));
    assert!(same_controls(&read_controls(&node.borrow()), &expected));
    assert!(runtime.st.borrow().verified_at > 0.0);
}

#[test]
fn a_cut_raises_the_level_only_after_the_filters_are_confirmed() {
    let dir = Scratch::new();
    let runtime = runtime(dir.path());
    let eq = read_eq(&bass(9.0));
    let (_, writes) = fake_node(&runtime, &controls(&eq, 0.0));
    block_on(runtime.write(&neutral(), false)).unwrap();
    let writes = writes.borrow();
    assert_eq!(writes.len(), 2);
    assert!(writes[0].iter().all(|(k, _)| k != LEVEL));
    assert_eq!(writes[1], vec![(LEVEL.to_owned(), 0.0)]);
}

#[test]
fn a_readback_that_disagrees_fails_without_raising_the_level() {
    let dir = Scratch::new();
    let runtime = runtime(dir.path());
    let eq = read_eq(&bass(9.0));
    let (node, writes) = fake_node(&runtime, &controls(&eq, 0.0));
    let stuck = node.borrow().clone();
    let fake = runtime.fake.borrow().clone().unwrap();
    *runtime.fake.borrow_mut() = Some(Rc::new(move |tool: &str, args: &[String]| {
        let result = fake(tool, args);
        if tool == "pw-cli" {
            *node.borrow_mut() = stuck.clone(); // PipeWire kept the old filters
        }
        result
    }));
    let e = block_on(runtime.write(&neutral(), false)).unwrap_err();
    assert_eq!(
        e.message(),
        "PipeWire did not confirm the new EQ settings. The change was not saved."
    );
    assert_eq!(writes.borrow().len(), 1);
}

#[test]
fn a_readback_from_another_node_confirms_nothing() {
    let dir = Scratch::new();
    let runtime = runtime(dir.path());
    let (node, _) = fake_node(&runtime, &neutral());
    let fake = runtime.fake.borrow().clone().unwrap();
    *runtime.fake.borrow_mut() = Some(Rc::new(move |tool: &str, args: &[String]| {
        if tool == "pw-cli" {
            node.borrow_mut()["info"]["props"]["object.serial"] = json!(8); // The id was given out again.
        }
        fake(tool, args)
    }));
    let expected = controls(&read_eq(&bass(9.0)), 0.0);
    assert!(block_on(runtime.write(&expected, false)).is_err());
}

#[test]
fn only_our_filter_in_front_of_its_own_output_counts_as_linked() {
    let dir = Scratch::new();
    let runtime = runtime(dir.path());
    runtime.st.borrow_mut().target = Some("alsa_output.speakers".into());
    let linked = |from: &str, owner: &str, to: &str| {
        runtime.linked(&json!([
            {"id": 1, "type": "PipeWire:Interface:Node",
             "info": {"props": {"node.name": from, "deckyeq.owner": owner}}},
            {"id": 2, "type": "PipeWire:Interface:Node", "info": {"props": {"node.name": to}}},
            {"id": 3, "type": "PipeWire:Interface:Link", "info": {"output-node-id": 1, "input-node-id": 2}},
        ]))
    };
    let (us, speakers) = (runtime.owner.as_str(), "alsa_output.speakers");
    assert!(linked(PLAYBACK_NAME, us, speakers));
    assert!(!linked(PLAYBACK_NAME, us, "alsa_output.hdmi"));
    assert!(!linked(PLAYBACK_NAME, "another copy", speakers));
    assert!(!linked("a game", "", speakers));
}

#[test]
fn outputs_are_real_sinks_only() {
    let sinks = json!([
        {"name": "alsa_output.pci.analog-stereo", "description": "Speakers", "active_port": "analog-output-speaker"},
        {"name": "bluez_output.AA", "description": "", "active_port": {"name": "headset-output"}},
        {"name": "DeckyEQ"}, {"name": "deckyeq.sink"}, {"name": "easyeffects_sink"}, {"name": 5}, "junk",
    ]);
    let outputs = normalize_sinks(&sinks).unwrap();
    assert_eq!(
        dk::json::dumps(&json!(outputs), None),
        r#"[{"name": "alsa_output.pci.analog-stereo", "description": "Speakers", "port": "analog-output-speaker", "speaker": true}, {"name": "bluez_output.AA", "description": "bluez_output.AA", "port": "headset-output", "speaker": false}]"#
    );
    assert!(normalize_sinks(&json!({})).is_err());
}

#[test]
fn sink_levels_follow_the_channel_map() {
    let sink = json!({"mute": false, "channel_map": "front-left,front-right",
                      "volume": {"front-right": {"value": 30000}, "front-left": {"value": 65536}}});
    assert_eq!(
        sink_level(&sink).unwrap(),
        Level {
            values: vec![65536, 30000],
            mute: false
        }
    );
    for bad in [
        json!({"mute": 0, "volume": {}}),
        json!({"mute": true, "channel_map": "a,a", "volume": {"a": {"value": 1}}}),
        json!({"mute": true, "channel_map": "a,a", "volume": {"a": {"value": 1}, "b": {"value": 1}}}),
        json!({"mute": true, "channel_map": "a,b", "volume": {"a": {"value": 1}, "c": {"value": 1}}}),
        json!({"mute": true, "volume": {"a": {"value": 700000}}}),
        json!({"mute": true, "volume": {"a": {"value": 1.0}}}),
    ] {
        assert!(sink_level(&bad).is_err(), "{bad}");
    }
}

#[test]
fn events_and_registry_misses_are_recognised() {
    assert_eq!(
        audio_event(b"Event 'change' on sink #57\n"),
        Some(("change".into(), "sink".into(), 57))
    );
    assert_eq!(
        audio_event(b"Event 'new' on card #3"),
        Some(("new".into(), "card".into(), 3))
    );
    assert_eq!(audio_event(b"Event 'change' on source #2"), None);
    assert_eq!(audio_event(b" Event 'change' on sink #2"), None);
    assert!(registry_miss(
        "remote 0: error id:3 seq:12 res:-2 (No such file or directory): no global 61"
    ));
    assert!(registry_miss(
        "remote 0: error id:3 seq:12 res:-2 (No such file or directory): unknown resource 4 op:2"
    ));
    assert!(!registry_miss(
        "remote 0: error id:3 seq:12 res:-2 (No such file or directory): no global 61 x"
    ));
    assert!(!registry_miss(
        "remote 0: error id:3 seq:12 res:-2 (No such file or directory): no global "
    ));
    assert!(!registry_miss(
        "remote 0: error id:3 seq:12 res:-22 (Invalid argument): no global 61"
    ));
}

#[test]
fn only_the_audio_tools_are_required() {
    // python3 was 1.2.0's own interpreter; the native backend never runs it
    assert_eq!(TOOLS, ["pipewire", "pw-cli", "pw-dump", "pactl"]);
}

#[test]
fn broken_answers_from_the_audio_tools_are_named_as_such() {
    let dir = Scratch::new();
    let runtime = runtime(dir.path());
    let level = Level {
        values: vec![30000],
        mute: false,
    };
    let answer = Rc::new(RefCell::new(String::new()));
    let given = answer.clone();
    *runtime.fake.borrow_mut() = Some(Rc::new(move |_: &str, args: &[String]| {
        Ok(match args.contains(&"list".to_owned()) {
            true => given.borrow().clone(),
            false => String::new(),
        })
    }));
    let set = |text: &str| {
        *answer.borrow_mut() = text.to_owned();
        block_on(runtime.set_level("alsa_output.speakers", &level))
    };
    for broken in ["5", "null", "{\"name\": 1}", "\"text\"", "[1"] {
        let e = set(broken).unwrap_err();
        assert!(e.is_refusal() && !is(&e, NO_ANSWER), "{broken}: {e}");
        assert_eq!(e.message(), INVALID_DATA, "{broken}");
    }
    // An entry that is no sink is passed over, the sink after it is still found.
    set(
        r#"[7, null, {"name": "alsa_output.speakers", "mute": false, "channel_map": "mono",
              "volume": {"mono": {"value": 30000}}}]"#,
    )
    .unwrap();
    let e = set("[7]").unwrap_err();
    assert!(e.is_refusal() && !is(&e, NO_ANSWER), "{e}");
}

#[test]
fn an_answer_may_be_as_long_as_its_limit() {
    let read = |limit| block_on(bounded(&mut &b"abcd"[..], limit));
    assert_eq!(read(4).unwrap(), b"abcd");
    assert!(read(3).is_err());
}

/// With real processes: the tools are shell scripts.
#[cfg(unix)]
mod processes {
    use super::*;

    /// Written by a child: a file this process has had open for writing may be busy when it is run.
    fn script(path: &Path, body: &str) {
        let status = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$0\" && chmod 700 \"$0\"",
            ])
            .arg(path)
            .arg(body)
            .status();
        assert!(status.unwrap().success());
    }

    fn with_tool(dir: &Path, name: &'static str, body: &str) -> Runtime {
        let mut runtime = runtime(dir);
        let path = dir.join(name);
        script(&path, body);
        runtime.tools = vec![(name, Some(path))];
        runtime
    }

    fn local<F: std::future::Future>(future: F) -> F::Output {
        tokio::task::LocalSet::new().block_on(
            &tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            future,
        )
    }

    /// A process in the filter's place.
    fn filter() -> Rc<Filter> {
        let child = Command::new("sleep")
            .arg("60")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        Rc::new(Filter {
            pid: child.id().unwrap() as i32,
            child: RefCell::new(child),
            reader: tokio::task::spawn_local(async {}),
        })
    }

    #[test]
    fn the_home_folder_is_hidden_whatever_the_environment_calls_home() {
        if std::env::var("HOME").as_deref() != Ok("/elsewhere") {
            let name = "runtime::tests::processes::the_home_folder_is_hidden_whatever_the_environment_calls_home";
            let again = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name])
                .env("HOME", "/elsewhere")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&again.stdout);
            assert!(text.contains("1 passed"), "{text}");
            return;
        }
        let env = dk::process::session_env(&[]);
        let home = env[std::ffi::OsStr::new("HOME")].to_string_lossy();
        assert_eq!(private(&format!("{home}/stage.so")), "~/stage.so");
    }

    #[test]
    fn a_session_that_comes_up_after_the_plugin_is_found() {
        let dir = Scratch::new();
        let runtime = with_tool(dir.path(), "pactl", "echo \"$SEEN\"");
        let run = |env: &[(&str, &str)]| {
            *runtime.env.borrow_mut() = env.iter().map(|(k, v)| (k.into(), v.into())).collect();
            block_on(runtime.run("pactl", &[])).unwrap()
        };
        assert_eq!(run(&[("SEEN", "before")]), "\n", "looked up again");
        let found = [("SEEN", "before"), ("XDG_RUNTIME_DIR", "/run/user/1")];
        assert_eq!(run(&found), "before\n", "kept");
    }

    /// A filter playing flat, just read back, and the tools called since.
    fn playing(dir: &Path) -> (Runtime, Rc<RefCell<Vec<String>>>) {
        let runtime = runtime(dir);
        fake_node(&runtime, &neutral());
        let fake = runtime.fake.borrow().clone().unwrap();
        let calls = Rc::new(RefCell::new(vec![]));
        let log = calls.clone();
        *runtime.fake.borrow_mut() = Some(Rc::new(move |tool: &str, args: &[String]| {
            log.borrow_mut().push(tool.to_owned());
            fake(tool, args)
        }));
        *runtime.process.borrow_mut() = Some(filter());
        {
            let mut st = runtime.st.borrow_mut();
            (st.last_controls, st.verified_at, st.sink_present) = (Some(neutral()), now(), true);
        }
        (runtime, calls)
    }

    #[test]
    fn an_edit_reads_the_filter_first_only_when_its_state_is_not_known() {
        let dir = Scratch::new();
        local(async {
            let (runtime, calls) = playing(dir.path());
            let first = async |gain: f64| {
                calls.borrow_mut().clear();
                runtime
                    .apply(&read_eq(&bass(gain)), 0.0, 0.0)
                    .await
                    .unwrap();
                assert_eq!(calls.borrow().last().unwrap(), "pw-dump", "read back");
                calls.borrow()[0].clone()
            };
            // A dragged slider: every step is written at once.
            assert_eq!(first(1.0).await, "pw-cli");
            assert_eq!(first(2.0).await, "pw-cli");
            let unknown: [fn(&mut State); 3] = [
                |st| st.verified_at = now() - BASELINE_SECONDS - 5.0,
                |st| st.sink_present = false,
                |st| st.last_controls = None, // after a failed write
            ];
            for (i, forget) in unknown.into_iter().enumerate() {
                forget(&mut runtime.st.borrow_mut());
                assert_eq!(first(3.0 + i as f64).await, "pw-dump", "{i}");
                runtime.st.borrow_mut().sink_present = true;
            }
        });
    }

    #[test]
    fn the_heartbeat_reads_back_only_an_old_setting_and_still_writes_a_new_one() {
        let dir = Scratch::new();
        local(async {
            let (runtime, calls) = playing(dir.path());
            let read = now() - 10.0;
            runtime.st.borrow_mut().verified_at = read;
            runtime.apply(&EqSettings::flat(), 15.0, 0.0).await.unwrap();
            assert!(calls.borrow().is_empty());
            // Not put off: it counts from the last real readback.
            assert_eq!(runtime.st.borrow().verified_at, read);
            runtime.st.borrow_mut().verified_at = now() - 20.0;
            runtime.apply(&EqSettings::flat(), 15.0, 0.0).await.unwrap();
            assert_eq!(*calls.borrow(), ["pw-dump"]);
            runtime
                .apply(&read_eq(&bass(4.0)), 15.0, 0.0)
                .await
                .unwrap();
            assert!(calls.borrow().contains(&"pw-cli".to_owned()));
        });
    }

    #[test]
    fn failures_of_the_tools_are_told_from_their_answers() {
        let dir = Scratch::new();
        // Says what its argument says: on stderr, with an exit code.
        let runtime = with_tool(
            dir.path(),
            "pw-cli",
            "echo out; echo \"$2\" >&2; exit \"$1\"",
        );
        let run =
            |code: &str, text: &str| block_on(runtime.run("pw-cli", &[code.into(), text.into()]));
        assert_eq!(run("0", "").unwrap(), "out\n");
        let e = run("1", "no such thing").unwrap_err();
        assert_eq!(
            (e.name(), e.message()),
            (NO_ANSWER, "pw-cli: no such thing")
        );
        assert_eq!(
            run("1", "").unwrap_err().message(),
            "pw-cli: audio command failed"
        );
        // pw-cli ends with 0 whatever happened.
        assert!(run("0", "Error: \"unknown global 70\"").is_err());
        // Another object went away meanwhile: not about our write.
        let miss = "remote 0: error id:0 seq:5 res:-2 (No such file or directory): no global 91";
        assert!(run("0", miss).is_ok());
    }

    #[test]
    fn a_tool_that_hangs_is_ended_and_one_that_floods_is_refused() {
        let dir = Scratch::new();
        let pid = dir.path().join("pid");
        let hang = format!("echo $$ > '{}'; exec sleep 60", pid.display());
        let runtime = with_tool(dir.path(), "pw-dump", &hang);
        block_on(async {
            let e = runtime.run("pw-dump", &[]).await.unwrap_err();
            assert_eq!((e.name(), e.message()), (NO_ANSWER, UNREACHABLE));
            let pid = std::fs::read_to_string(&pid).unwrap();
            let process = PathBuf::from(format!("/proc/{}", pid.trim()));
            for _ in 0..100 {
                // Gone, or a zombie until tokio reaps it.
                let stat = std::fs::read_to_string(process.join("stat"));
                if stat.map_or(true, |s| s.contains(") Z ")) {
                    return;
                }
                sleep(0.02).await;
            }
            panic!("the tool still runs");
        });
        let runtime = with_tool(dir.path(), "pw-dump", "head -c 9000000 /dev/zero");
        let e = block_on(runtime.run("pw-dump", &[])).unwrap_err();
        assert_eq!(
            e.message(),
            "Audio service response exceeded its size limit."
        );
    }

    /// `pactl subscribe` that prints what `say` gives it, and ends on "end".
    fn events(dir: &Path) -> (Runtime, impl Fn(&str) + use<>) {
        let next = dir.join("next");
        let body = format!(
            "while :; do mv '{0}' '{0}.read' 2>/dev/null && {{ grep -qx end '{0}.read' && exit; cat '{0}.read'; }}; sleep 0.01; done",
            next.display()
        );
        let runtime = with_tool(dir, "pactl", &body);
        {
            let mut st = runtime.st.borrow_mut();
            (st.target_index, st.sink_index) = (Some(1), Some(3));
        }
        let part = dir.join("part");
        let say = move |text: &str| {
            std::fs::write(&part, format!("{text}\n")).unwrap();
            std::fs::rename(&part, &next).unwrap();
        };
        (runtime, say)
    }

    #[test]
    fn the_monitor_wakes_for_outputs_only() {
        let dir = Scratch::new();
        let (runtime, say) = events(dir.path());
        local(async {
            // Streams, and our own sink, which changes with every edit.
            say(
                "Event 'change' on sink-input #5\nEvent 'new' on client #8\nEvent 'change' on sink #3",
            );
            assert!(!runtime.wait_for_change(0.5).await);
            for event in [
                "Event 'change' on sink #1",
                "Event 'remove' on sink #3",
                "Event 'new' on sink #7",
                "Event 'change' on server #0",
                "Event 'change' on card #2",
            ] {
                say(event);
                let started = now();
                assert!(runtime.wait_for_change(20.0).await, "{event}");
                assert!(now() - started < 10.0, "{event}");
            }
            assert!(
                !runtime.wait_for_change(0.3).await,
                "each event wakes it once"
            );
            let subscriber = runtime.subscriber.borrow().clone().unwrap();
            runtime.close_events().await;
            assert!(exited(&subscriber.child).is_some());
        });
    }

    impl Runtime {
        /// From here on, the only audio events are those the test sends.
        pub(crate) fn events_for_tests(&self) -> impl Fn(&str) + use<> {
            let (tx, rx) = mpsc::unbounded_channel();
            let child = Command::new("sleep").arg("60").kill_on_drop(true).spawn();
            *self.subscriber.borrow_mut() = Some(Rc::new(Subscriber {
                child: RefCell::new(child.unwrap()),
                lines: tokio::sync::Mutex::new(rx),
                reader: tokio::task::spawn_local(async {}),
            }));
            move |event: &str| tx.send(Line::Text(event.into())).unwrap_or_default()
        }

        /// As if the filter had started and was last read back `seconds` earlier.
        pub(crate) fn age_for_tests(&self, seconds: f64) {
            let mut st = self.st.borrow_mut();
            st.started_at -= seconds;
            st.verified_at -= seconds;
        }
    }

    /// A subscription that reports what the test sends.
    fn reports(dir: &Path) -> (Runtime, impl Fn(&str) + use<>) {
        let runtime = runtime(dir);
        let say = runtime.events_for_tests();
        runtime.st.borrow_mut().target_index = Some(1);
        (runtime, say)
    }

    /// `wait_for_change`, which must come back.
    async fn woken(runtime: &Runtime, timeout: f64) -> bool {
        let wait = runtime.wait_for_change(timeout);
        let limit = Duration::from_secs(20);
        tokio::time::timeout(limit, wait).await.expect("it returns")
    }

    #[test]
    fn a_burst_is_one_wake_but_a_card_or_the_target_is_answered_at_once() {
        let dir = Scratch::new();
        local(async {
            let (runtime, say) = reports(dir.path());
            for (events, left) in [
                (
                    [
                        "new' on sink #7",
                        "remove' on sink #8",
                        "change' on server #0",
                    ],
                    0,
                ),
                (
                    ["change' on sink #1", "new' on sink #7", "new' on sink #8"],
                    2,
                ),
                (
                    ["change' on card #2", "new' on sink #7", "new' on sink #8"],
                    2,
                ),
                (
                    ["new' on sink #7", "change' on card #2", "new' on sink #8"],
                    1,
                ),
            ] {
                events.iter().for_each(|e| say(&format!("Event '{e}")));
                assert!(woken(&runtime, 5.0).await, "{events:?}");
                let subscriber = runtime.subscriber.borrow().clone().unwrap();
                let mut lines = subscriber.lines.lock().await;
                assert_eq!(lines.len(), left, "{events:?}");
                while lines.try_recv().is_ok() {}
            }
        });
    }

    #[test]
    fn the_monitor_keeps_its_times() {
        let dir = Scratch::new();
        local(async {
            let (runtime, say) = reports(dir.path());
            // Nothing happens: the whole time, then the heartbeat.
            let started = now();
            assert!(!woken(&runtime, 1.5).await);
            assert!(now() - started >= 1.5);
            // One event: soon after it. Polled before the limit, so a slow machine does not fail it.
            say("Event 'new' on sink #7");
            tokio::select! {
                biased;
                _ = runtime.wait_for_change(5.0) => {}
                () = sleep(0.7) => panic!("an output change waits too long"),
            }
            // Events without a pause: until they settle, but not for ever.
            let flood = async {
                loop {
                    say("Event 'new' on sink #7");
                    tokio::task::yield_now().await;
                }
            };
            let started = now();
            tokio::select! {
                biased;
                () = flood => {}
                changed = woken(&runtime, 5.0) => assert!(changed),
            }
            assert!(now() - started >= EVENT_DRAIN_SECONDS);
        });
    }

    #[test]
    fn a_line_past_the_limit_starts_the_subscription_again() {
        let dir = Scratch::new();
        let body = "head -c 70000 /dev/zero | tr '\\0' x; exec sleep 60";
        let runtime = with_tool(dir.path(), "pactl", body);
        local(async {
            assert!(
                woken(&runtime, 10.0).await,
                "look again, an event may be lost"
            );
            assert!(runtime.subscriber.borrow().is_none());
        });
    }

    #[test]
    fn a_subscription_that_ends_is_polled_around_and_started_again() {
        let dir = Scratch::new();
        let (runtime, say) = events(dir.path());
        local(async {
            assert!(!runtime.wait_for_change(0.1).await);
            say("end");
            assert!(
                runtime.wait_for_change(20.0).await,
                "look again, an event may be lost"
            );
            assert!(!runtime.wait_for_change(0.3).await);
            assert!(runtime.subscriber.borrow().is_some());
            runtime.close_events().await;
        });
    }

    /// Long enough for the tools on a busy machine.
    const PATIENT: f64 = 2.0;

    /// Unloads twice while Steam plays to DeckyEQ at `own`; pactl runs `trouble` first. What it changed.
    async fn unloaded(dir: &Path, own: i64, trouble: &str, handoff: f64) -> String {
        let log = dir.join("log");
        let sink = |name: &str, volume: i64| json!({"name": name, "mute": false, "volume": {"mono": {"value": volume}}});
        let sinks = json!([sink("alsa_output.speakers", 45864), sink(SINK_NAME, own)]);
        std::fs::write(dir.join("sinks"), sinks.to_string()).unwrap();
        let body = format!(
            "{trouble}\ncase $1 in subscribe) exec sleep 60;; get-default-sink) echo DeckyEQ;; --format=json) cat '{}';; *) echo \"$SEEN $@\" >> '{}';; esac",
            dir.join("sinks").display(),
            log.display()
        );
        let mut runtime = with_tool(dir, "pactl", &body);
        runtime.handoff = Duration::from_secs_f64(handoff);
        assert!(!runtime.wait_for_change(0.1).await);
        let subscriber = runtime.subscriber.borrow().clone().unwrap();
        let filter = filter();
        *runtime.process.borrow_mut() = Some(filter.clone());
        runtime.st.borrow_mut().target = Some("alsa_output.speakers".into());
        for (key, value) in [("SEEN", "session"), ("XDG_RUNTIME_DIR", "/run/user/1")] {
            runtime.env.borrow_mut().insert(key.into(), value.into());
        }
        runtime.abandon().await;
        assert!(wait_exit(&filter.child, 5.0).await);
        assert_eq!(exited(&filter.child), Some(-15)); // SIGTERM, as the log says it
        assert!(wait_exit(&subscriber.child, 5.0).await);
        runtime.abandon().await; // Decky unloads again for an uninstall.
        std::fs::read_to_string(&log).unwrap_or_default()
    }

    #[test]
    fn an_unload_ends_the_filter_and_gives_steam_its_output_back() {
        let dir = Scratch::new();
        assert_eq!(
            local(unloaded(dir.path(), UNITY_VOLUME, "", PATIENT)),
            "session set-default-sink alsa_output.speakers\n"
        );
    }

    #[test]
    fn an_unload_gives_the_output_the_volume_heard_also_when_a_tool_hangs_once() {
        for trouble in [
            "",
            "[ $1 = get-default-sink ] && mkdir $0.hung && exec sleep 60",
            "[ $1 = --format=json ] && mkdir $0.hung && exec sleep 60",
            "[ $1 = set-sink-volume ] && mkdir $0.hung && exec sleep 60",
        ] {
            let dir = Scratch::new();
            assert_eq!(
                local(unloaded(dir.path(), UNITY_VOLUME / 2, trouble, PATIENT)),
                "session set-sink-volume alsa_output.speakers 22932\n\
             session set-sink-mute alsa_output.speakers 0\n\
             session set-default-sink alsa_output.speakers\n\
             session set-sink-volume DeckyEQ 65536\n\
             session set-sink-mute DeckyEQ 0\n",
                "{trouble}"
            );
        }
    }

    #[test]
    fn an_unload_ends_in_time_when_every_call_hangs() {
        let dir = Scratch::new();
        // The longest way: the first call hangs, the second one answers late, and then all of them hang.
        let trouble = "[ $1 = subscribe ] || { mkdir $0.first && exec sleep 60; mkdir $0.second && sleep 0.4 || exec sleep 60; }";
        let started = now();
        assert_eq!(
            local(unloaded(
                dir.path(),
                UNITY_VOLUME / 2,
                trouble,
                HANDOFF_SECONDS
            )),
            ""
        );
        assert!(dir.path().join("pactl.second").exists());
        // The service may have waited for a change in progress before.
        let took = HANDOFF_SECONDS + now() - started;
        assert!(took < 4.0, "main.py waits 4 s: {took}");
    }
}

#[test]
fn a_suspended_filter_takes_the_settings_and_is_checked_once_audio_flows() {
    let dir = Scratch::new();
    let runtime = runtime(dir.path());
    let start = neutral();
    let (node, writes) = fake_node(&runtime, &start);
    let expected = controls(&read_eq(&bass(4.0)), 0.0);
    node.borrow_mut()["info"]["state"] = json!("suspended");
    block_on(runtime.write(&expected, false)).unwrap();
    assert_eq!(writes.borrow().len(), 1); // Silent, so no steps.
    assert_eq!(runtime.st.borrow().verified_at, f64::NEG_INFINITY);
    node.borrow_mut()["info"]["state"] = json!("running");
    block_on(runtime.write(&expected, false)).unwrap();
    assert_eq!(writes.borrow().len(), 1);
    assert!(runtime.st.borrow().verified_at.is_finite());
}

/// A sink as pactl lists it, and what the panel gets.
fn sink() -> impl Strategy<Value = (Value, Value)> {
    let name = ("(alsa_output|bluez_output|bluez_sink)", any::<String>());
    let port = prop_oneof![Just("analog-output-speaker".to_owned()), "\\PC{0,12}"];
    (name, any::<String>(), port, any::<bool>()).prop_map(|((kind, rest), text, port, nested)| {
        let name = format!("{kind}.{rest}");
        let active = if nested {
            json!({"name": port})
        } else {
            json!(port)
        };
        let shown = if text.is_empty() { &name } else { &text };
        let speaker = kind == "alsa_output" && port.to_lowercase().contains("speaker");
        (
            json!({"index": 1, "name": name, "description": text, "active_port": active}),
            json!({"name": name, "description": shown, "port": port, "speaker": speaker}),
        )
    })
}

/// An entry pactl should never print: any value, or a real output's name with fields of any type.
fn odd_sink() -> impl Strategy<Value = Value> {
    let fields = || (any_json(), any_json(), any_json());
    prop_oneof![
        any_json(),
        fields().prop_map(
            |(name, text, port)| json!({"name": name, "description": text, "active_port": port})
        ),
        fields().prop_map(
            |(name, text, port)| json!({"name": "alsa_output.odd", "description": text,
                                                    "active_port": {"name": port, "x": name}})
        ),
    ]
}

proptest! {
    #![proptest_config(generated())]

    #[test]
    fn any_output_list_is_read_or_refused(list in any_json()) {
        match normalize_sinks(&list) {
            Ok(_) => prop_assert!(list.is_array()),
            Err(e) => prop_assert_eq!(e.message(), "Invalid audio output list."),
        }
    }

    #[test]
    fn an_odd_output_does_not_hide_the_good_ones(
        before in prop::collection::vec(sink(), 0..4),
        odd in odd_sink(),
        after in prop::collection::vec(sink(), 0..4),
    ) {
        let (before, shown_before): (Vec<_>, Vec<_>) = before.into_iter().unzip();
        let (after, shown_after): (Vec<_>, Vec<_>) = after.into_iter().unzip();
        let shown_odd = normalize_sinks(&json!([odd])).unwrap();
        let shown_odd: Vec<Value> = shown_odd.iter().map(|o| json!(o)).collect();
        let text = dk::json::dumps(&Value::Array([before, vec![odd], after].concat()), None);
        let read = normalize_sinks(&serde_json::from_str(&text).unwrap()).unwrap();
        let read: Vec<Value> = read.iter().map(|o| json!(o)).collect();
        prop_assert_eq!(read, [shown_before, shown_odd, shown_after].concat());
    }
}

#[test]
fn an_output_list_past_the_limit_is_refused() {
    let list = |n: usize| Value::Array(vec![json!({"name": "alsa_output.a"}); n]);
    assert_eq!(normalize_sinks(&list(512)).unwrap().len(), 512);
    assert!(normalize_sinks(&list(513)).is_err());
}
