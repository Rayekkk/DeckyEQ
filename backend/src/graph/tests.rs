// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_model_storage.py (GraphTests) and tests/test_parity.py.
use proptest::prelude::*;

use super::*;
use crate::tests::{any_json, bass, flat_eq, generated, read_eq};

#[test]
fn the_headroom_parity_vectors_match_bit_for_bit() {
    // The panel replays the same vectors (tests/parity.test.ts): this is the 1.x backend's exact output.
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/parity.json")).unwrap();
    let cases = fixture["headroom"].as_array().unwrap();
    assert!(cases.len() > 60);
    for case in cases {
        let mut eq = read_eq(&case["eq"]);
        for (band, given) in eq
            .bands
            .iter_mut()
            .zip(case["eq"]["bands"].as_array().unwrap())
        {
            band.q = given["q"].as_f64().unwrap(); // some are more than a shelf gets from a file
        }
        let got = headroom(&eq);
        let want = (
            case["expected"]["compensation"].as_f64().unwrap(),
            case["expected"]["effective_preamp"].as_f64().unwrap(),
        );
        assert_eq!(
            (got.compensation.to_bits(), got.effective_preamp.to_bits()),
            (want.0.to_bits(), want.1.to_bits()),
            "{}",
            case["eq"]
        );
    }
}

#[test]
fn the_graph_has_native_filters_and_the_stage_only() {
    let config = filter_config(
        "alsa_output.target\"quoted",
        "owner",
        "/p/bin/deckyeq_dsp.so",
    );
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
    let eq = EqSettings {
        bass: 5.0,
        treble: -3.0,
        ..EqSettings::flat()
    };
    let values = controls(&eq, 0.0);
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
    let expected = controls(&EqSettings::flat(), 0.0);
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
    assert_eq!(headroom(&read_eq(&bass(6.0))).compensation, 0.0);
    let eq = read_eq(&bass(9.0));
    let excess = peak_gain(&eq) - LIMITS.limiter_allowance;
    assert!((headroom(&eq).compensation + excess).abs() < 1e-4);
}

/// Flat, with the first bands set to (type, frequency, q, gain).
fn eq_with(bands: &[(&str, f64, f64, f64)]) -> EqSettings {
    let mut eq = flat_eq();
    for (i, (kind, frequency, q, gain)) in bands.iter().enumerate() {
        eq["bands"][i] = json!({"type": kind, "frequency": frequency, "q": q, "gain": gain});
    }
    read_eq(&eq)
}

#[test]
fn the_headroom_of_awkward_curves_is_the_one_of_1_2() {
    // Values from the 1.2.0 backend. Peaks below 10 Hz or just under Nyquist count as they did there.
    let (low, high, bell) = ("lowshelf", "highshelf", "peaking");
    for (what, bands, want) in [
        (
            "two bells between the octaves",
            &[(bell, 360.0, 5.0, 12.0), (bell, 600.0, 1.2, 12.0)][..],
            -10.7473,
        ),
        (
            "a band at 0 Hz does nothing, the peak is at 0 Hz",
            &[(bell, 0.0, 1.0, -4.0), (low, 20.0, 0.2, 12.0)],
            -6.0,
        ),
        (
            "a peak below 10 Hz",
            &[
                (low, 40.0, 0.2, 12.0),
                (high, 25.0, 1.0, -6.0),
                (high, 20.0, 0.2, 6.0),
            ],
            -6.0,
        ),
        (
            "a peak at 23 kHz, raised by a constant 12 dB",
            &[
                (low, 17000.0, 0.2, -12.0),
                (high, 16000.0, 0.2, 12.0),
                (low, 10000.0, 0.2, -12.0),
                (high, 20000.0, 0.2, -12.0),
                (low, 48000.0, 1.0, 12.0),
            ],
            -6.4783,
        ),
        (
            "a rise up to Nyquist",
            &[
                (bell, 20000.0, 0.2, 9.0),
                (low, 19000.0, 0.2, -12.0),
                (bell, 20000.0, 0.5, -9.0),
                (high, 19000.0, 0.2, 9.0),
                (bell, 17000.0, 0.2, -6.0),
            ],
            -3.0,
        ),
    ] {
        let want = Headroom {
            compensation: want,
            effective_preamp: want,
        };
        assert_eq!(headroom(&eq_with(bands)), want, "{what}");
    }
}

#[test]
fn a_band_plays_only_through_the_filter_of_its_type() {
    let eq = eq_with(&[
        ("peaking", 63.0, 1.0, 3.0),
        ("lowshelf", 125.0, 1.0, 4.0),
        ("highshelf", 8000.0, 1.0, 5.0),
    ]);
    let values = controls(&eq, 0.0);
    for (band, want) in [[3.0, 0.0, 0.0], [0.0, 4.0, 0.0], [0.0, 0.0, 5.0]]
        .into_iter()
        .enumerate()
    {
        let gains = ["", "_low", "_high"]
            .map(|suffix| get(&values, &format!("band{band}{suffix}_r:Gain")).unwrap());
        assert_eq!(gains, want, "band {band}");
    }
}

#[test]
fn numbers_are_added_and_rounded_as_in_1_x() {
    // A plain sum of the first gives 0.0; f64::round goes away from zero on the second's decimal text.
    assert_eq!(sum([1.0, 1e100, 1.0, -1e100]), 2.0);
    assert_eq!(sum([]), 0.0);
    assert_eq!(sum([0.1; 10]), 1.0);
    for (x, want) in [
        (0.00005, 0.0001), // stored as a little more than the half
        (2.67495, 2.6749), // and this as a little less
        (0.03125, 0.0312), // exactly between two: the even one
        (-0.09375, -0.0938),
        (-0.00001, -0.0),
        (-10.74732, -10.7473),
    ] {
        assert_eq!(round4(x).to_bits(), f64::to_bits(want), "{x}");
    }
}

#[test]
fn frequencies_cut_to_the_graph_rate_still_match() {
    let expected = controls(&eq_with(&[("peaking", 48000.0, 1.0, 0.0)]), 0.0);
    let cut = |rate: f64| -> Controls {
        let cut = |(k, v): &(String, f64)| match k.ends_with(":Freq") {
            true => (k.clone(), v.min(rate)),
            false => (k.clone(), *v),
        };
        expected.iter().map(cut).collect()
    };
    assert!(same_controls(&cut(44100.0), &expected));
    assert!(!same_controls(&cut(30000.0), &expected)); // no graph runs at 30 kHz: an old value
}

#[test]
fn a_rounded_readback_is_the_same_control_and_a_changed_one_is_not() {
    let same = |actual: f64, expected: f64| {
        let one = |v| -> Controls { vec![("bass_l:Gain".into(), v)] };
        same_controls(&one(actual), &one(expected))
    };
    for (actual, expected) in [
        (0.123457, 0.1234567), // six decimal places
        (-0.123457, -0.1234567),
        (0.0, 0.0000004),
        (12345.677734, 12345.678), // a 32-bit float
    ] {
        assert!(same(actual, expected), "{actual} {expected}");
    }
    for (actual, expected) in [
        (0.000001, 0.0),
        (0.10001, 0.1),
        (-3.0, 3.0),
        (12346.0, 12345.678),
    ] {
        assert!(!same(actual, expected), "{actual} {expected}");
    }
}

fn finite() -> impl Strategy<Value = f64> {
    any::<f64>().prop_filter("finite", |f| f.is_finite())
}

fn node(props: Value) -> Value {
    json!({"info": {"params": {"Props": props}}})
}

proptest! {
    #![proptest_config(generated())]

    #[test]
    fn any_node_is_read_without_a_panic(junk in any_json(), more in any_json()) {
        for value in [
            junk.clone(),
            json!({"info": junk}),
            json!({"info": {"params": junk}}),
            node(junk.clone()),
            node(json!([junk, {"params": more}])),
        ] {
            prop_assert!(read_controls(&value).iter().all(|(_, v)| v.is_finite()));
        }
    }

    #[test]
    fn written_controls_read_back(values in prop::collection::btree_map(any::<String>(), finite(), 0..8)) {
        let values: Controls = values.into_iter().collect();
        let payload: Value = serde_json::from_str(&control_payload(&values)).unwrap();
        prop_assert_eq!(read_controls(&node(json!([payload]))), values);
    }

    #[test]
    fn a_bad_entry_does_not_hide_the_good_controls(
        levels in prop::collection::vec(finite(), 4),
        junk in any_json(),
        bad_key in any_json().prop_filter("not a name", |k| !k.is_string()),
        bad_value in any_json().prop_filter("not a number", |v| !v.is_number()),
    ) {
        let l = &levels;
        let props = json!([
            junk,
            {"params": ["a:Gain", l[0], bad_key, 1.0, "bad", bad_value, "b:Gain", l[1]]},
            {"params": ["odd"]},
            {"params": junk},
            {"params": {"c:Gain": l[2], "bad": bad_value, "d:Gain": l[3]}},
        ]);
        let read = read_controls(&node(props));
        let good = ["a:Gain", "b:Gain", "c:Gain", "d:Gain"].map(|k| get(&read, k));
        prop_assert_eq!(good.to_vec(), levels.iter().copied().map(Some).collect::<Vec<_>>());
        prop_assert_eq!(get(&read, "bad"), None);
    }
}
