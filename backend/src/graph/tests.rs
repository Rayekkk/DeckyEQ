// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_model_storage.py (GraphTests) and tests/test_parity.py.
use super::*;

#[test]
fn the_headroom_parity_vectors_match_bit_for_bit() {
    // The panel replays the same vectors (tests/parity.test.ts): this is the 1.x backend's exact output.
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/parity.json")).unwrap();
    let cases = fixture["headroom"].as_array().unwrap();
    assert!(cases.len() > 60);
    for case in cases {
        let (compensation, effective) = headroom(&case["eq"]);
        let want = (
            case["expected"]["compensation"].as_f64().unwrap(),
            case["expected"]["effective_preamp"].as_f64().unwrap(),
        );
        assert_eq!(
            (compensation.to_bits(), effective.to_bits()),
            (want.0.to_bits(), want.1.to_bits()),
            "{}",
            case["eq"]
        );
    }
}

#[test]
fn the_graph_has_native_filters_and_the_stage_only() {
    let config = filter_config(
        &flat_eq(),
        "alsa_output.target\"quoted",
        "owner",
        "/p/bin/deckyeq_dsp.so",
        0.0,
    )
    .unwrap();
    let args = &config["context.modules"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["args"];
    let graph = &args["filter.graph"];
    let nodes = graph["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 65);
    let labels: Vec<&str> = nodes[..32]
        .iter()
        .map(|n| n["label"].as_str().unwrap())
        .collect();
    let mut want = vec!["bq_lowshelf"];
    for _ in 0..10 {
        want.extend(["bq_peaking", "bq_lowshelf", "bq_highshelf"]);
    }
    want.push("bq_highshelf");
    assert_eq!(labels, want);
    let external: Vec<&Value> = nodes.iter().filter(|n| n["type"] != "builtin").collect();
    assert_eq!(
        external,
        [
            &json!({"type": "ladspa", "name": "stage", "plugin": "/p/bin/deckyeq_dsp.so", "label": "deckyeq_stage",
                                  "control": {"level": 0.0, "width": 1.0, "gain": 0.0, "ceiling": -1.0, "release": 100.0}})
        ]
    );
    assert_eq!(
        args["capture.props"]["filter.smart.target"],
        json!({"node.name": "alsa_output.target\"quoted"})
    );
    assert_eq!(args["capture.props"]["filter.smart"], json!(true));
    assert!(args["playback.props"].get("target.object").is_none());
    assert_eq!(graph["inputs"], json!(["bass_l:In", "bass_r:In"]));
    assert_eq!(graph["outputs"], json!(["stage:out_l", "stage:out_r"]));
    assert_eq!(graph["links"].as_array().unwrap().len(), 64);
}

#[test]
fn neutral_leaves_the_sound_as_it_is() {
    for (key, value) in neutral() {
        if key.ends_with(":Gain") || key == "stage:level" || key == "stage:gain" {
            assert_eq!(value, 0.0, "{key}");
        }
    }
    assert_eq!(get(&neutral(), "stage:width"), Some(1.0));
}

#[test]
fn tone_filters_are_independent_from_the_bands() {
    let mut eq = flat_eq();
    eq["bass"] = json!(5);
    eq["treble"] = json!(-3);
    let values = controls(&eq, 0.0).unwrap();
    assert_eq!(get(&values, "bass_l:Gain"), Some(5.0));
    assert_eq!(get(&values, "treble_l:Gain"), Some(-3.0));
    assert_eq!(
        (0..10)
            .map(|i| get(&values, &format!("band{i}_l:Gain")).unwrap())
            .sum::<f64>(),
        0.0
    );
}

#[test]
fn the_payload_and_both_readback_shapes_agree() {
    let expected = controls(&flat_eq(), 0.0).unwrap();
    let payload: Value = serde_json::from_str(&control_payload(&expected)).unwrap();
    let as_map: serde_json::Map<String, Value> = expected
        .iter()
        .map(|(k, v)| (k.clone(), json!(v)))
        .collect();
    for params in [Value::Object(as_map), payload["params"].clone()] {
        let node = json!({"info": {"params": {"Props": [{"params": params}]}}});
        assert!(same_controls(&read_controls(&node), &expected));
    }
    let incomplete: Controls = expected
        .iter()
        .filter(|(k, _)| k != "band8_l:Gain")
        .cloned()
        .collect();
    assert!(!same_controls(&incomplete, &expected));
}

#[test]
fn the_limiter_keeps_moderate_boosts_loud() {
    let mut eq = flat_eq();
    eq["bass"] = json!(6);
    assert_eq!(headroom(&eq).0, 0.0);
    eq["bass"] = json!(9);
    let excess = peak_gain(&eq) - limit("limiter_allowance");
    assert!((headroom(&eq).0 + excess).abs() < 1e-4);
}
