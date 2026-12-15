// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// The ordering that keeps the volume safe, and parsers of tool output; tests/diff replays whole sessions against 1.2.0
// with fake PipeWire tools.
use super::*;
use crate::py::Scratch;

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
    let dir = py::Scratch::new();
    let runtime = runtime(dir.path());
    let (node, writes) = fake_node(&runtime, &neutral());
    let mut eq = flat_eq();
    eq["bass"] = json!(9);
    let expected = controls(&eq, 0.0).unwrap();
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
    let dir = py::Scratch::new();
    let runtime = runtime(dir.path());
    let mut eq = flat_eq();
    eq["bass"] = json!(9);
    let (_, writes) = fake_node(&runtime, &controls(&eq, 0.0).unwrap());
    block_on(runtime.write(&neutral(), false)).unwrap();
    let writes = writes.borrow();
    assert_eq!(writes.len(), 2);
    assert!(writes[0].iter().all(|(k, _)| k != LEVEL));
    assert_eq!(writes[1], vec![(LEVEL.to_owned(), 0.0)]);
}

#[test]
fn a_readback_that_disagrees_fails_without_raising_the_level() {
    let dir = py::Scratch::new();
    let runtime = runtime(dir.path());
    let mut eq = flat_eq();
    eq["bass"] = json!(9);
    let (node, writes) = fake_node(&runtime, &controls(&eq, 0.0).unwrap());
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
fn outputs_are_real_sinks_only() {
    let sinks = json!([
        {"name": "alsa_output.pci.analog-stereo", "description": "Speakers", "active_port": "analog-output-speaker"},
        {"name": "bluez_output.AA", "description": "", "active_port": {"name": "headset-output"}},
        {"name": "DeckyEQ"}, {"name": "deckyeq.sink"}, {"name": "easyeffects_sink"}, {"name": 5}, "junk",
    ]);
    let outputs = normalize_sinks(&sinks).unwrap();
    assert_eq!(
        dk::json::dumps(&Value::Array(outputs), None),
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
        assert_eq!(
            (e.name(), e.message()),
            ("EQError", INVALID_DATA),
            "{broken}"
        );
    }
    // An entry that is no sink is passed over, the sink after it is still found.
    set(
        r#"[7, null, {"name": "alsa_output.speakers", "mute": false, "channel_map": "mono",
              "volume": {"mono": {"value": 30000}}}]"#,
    )
    .unwrap();
    let e = set("[7]").unwrap_err();
    assert_eq!(e.name(), "EQError", "{e}");
}
