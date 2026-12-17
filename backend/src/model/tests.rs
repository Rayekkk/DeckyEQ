// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_model_storage.py and tests/test_preset_v2.py; tests/diff compares the rest with 1.2.0.
use super::*;

fn assert_eq_error<T: std::fmt::Debug>(result: Result<T, Error>, text: &str) {
    let e = result.expect_err("an EQError");
    assert!(is_eq(&e), "{e}");
    assert_eq!(e.message(), text);
}

#[test]
fn the_default_is_identity_and_round_trips() {
    let eq = flat_eq();
    assert_eq!(validate_eq(Some(&eq), false).unwrap(), eq);
    assert_eq!(
        dk::json::dumps(&eq["bands"][0], None),
        r#"{"frequency": 31.5, "gain": 0.0, "q": 1.4, "type": "peaking"}"#
    );
}

#[test]
fn a_portable_document_round_trips_without_ids_or_outputs() {
    let mut state = initial_state();
    state["working"]["bands"][3] =
        json!({"frequency": 374.5, "gain": -3.5, "q": 1.2, "type": "highshelf"});
    state["working"]["bass"] = json!(4);
    state["working"]["preamp"] = json!(-7);
    let working = state["working"].clone();
    let preset = create_preset(&mut state, Some(&json!("My sound 🎧")), &working).unwrap();
    state["selected"] = preset["id"].clone();
    let text = dk::json::dumps(&export_document(&state, false).unwrap(), None);
    let decoded = decode_import(&text).unwrap();
    assert_eq!(decoded[0].0, "My sound 🎧");
    assert!(py::eq(
        &decoded[0].1,
        &validate_eq(Some(&state["working"]), false).unwrap()
    ));
    assert!(!text.contains(preset["id"].as_str().unwrap()) && !text.contains("target"));
}

#[test]
fn new_names_are_unique_without_overwriting() {
    let mut state = initial_state();
    let first = create_preset(&mut state, Some(&json!("Flat")), &flat_eq()).unwrap();
    let second = create_preset(&mut state, Some(&json!("flat")), &flat_eq()).unwrap();
    assert_eq!(
        (first["name"].as_str(), second["name"].as_str()),
        (Some("Flat (2)"), Some("flat (3)"))
    );
    assert_ne!(first["id"], second["id"]);
    assert_eq!(first["id"].as_str().unwrap().len(), 32);
}

#[test]
fn factory_presets_are_listed_in_order_and_flat_ones_need_no_headroom() {
    let listed = presets(&initial_state());
    let ids: Vec<&str> = listed.iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "flat",
            "clear-voices",
            "more-bass",
            "go-s-original",
            "legion-go-2"
        ]
    );
    for preset in &listed[1..3] {
        assert_eq!(
            validate_eq(Some(&preset["eq"]), false).unwrap(),
            preset["eq"]
        );
        assert_eq!(crate::graph::headroom(&preset["eq"]), (0.0, 0.0));
    }
}

#[test]
fn invalid_numbers_widths_frequencies_and_shapes_are_refused() {
    for value in [
        json!("3"),
        Value::Null,
        json!(true),
        json!(13),
        json!(-13),
        json!("\0nan"),
    ] {
        let mut eq = flat_eq();
        eq["bands"][0]["gain"] = value;
        assert!(validate_eq(Some(&eq), false).is_err());
    }
    for (field, value) in [
        ("q", json!(0)),
        ("q", json!(6)),
        ("frequency", json!(48001)),
        ("frequency", json!(-1)),
        ("type", json!("notch")),
    ] {
        let mut eq = flat_eq();
        eq["bands"][0][field] = value;
        assert!(validate_eq(Some(&eq), false).is_err(), "{field}");
    }
    let mut eq = flat_eq();
    eq["bands"].as_array_mut().unwrap().pop();
    assert!(validate_eq(Some(&eq), false).is_err());
    let mut eq = flat_eq();
    eq["command"] = json!("anything");
    assert!(validate_eq(Some(&eq), false).is_err());
}

#[test]
fn bad_import_documents_are_refused() {
    let deep = "[".repeat(2000);
    let large = "x".repeat(256 * 1024 + 1);
    for sample in [
        "{}",
        r#"{"version":true}"#,
        r#"{"version":1,"version":1}"#,
        "NaN",
        &deep,
        r#"{"version":2,"format":"deckyeq-bank","presets":[]}"#,
        &large,
    ] {
        let e = decode_import(sample).expect_err(&sample[..sample.len().min(40)]);
        assert!(is_eq(&e), "{e}");
    }
    assert_eq_error(
        decode_import(r#"{"version":2,"format":"something-else"}"#),
        "This is not a DeckyEQ preset file.",
    );
}

#[test]
fn a_file_nested_too_deeply_is_refused_in_plain_words() {
    let depth = pyjson::MAX_DEPTH;
    let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert_eq_error(decode_import(&nested), "Unsupported preset file version.");
    for deep in ["[".repeat(depth + 1), "{\"a\":".repeat(40_000)] {
        assert_eq_error(
            decode_import(&deep),
            "Invalid preset JSON: nested too deeply",
        );
    }
}

#[test]
fn settings_refuse_an_unknown_selection_and_duplicate_ids() {
    let mut state = initial_state();
    state["selected"] = json!("missing");
    assert!(validate_state(&state).is_err());
    let mut state = initial_state();
    let preset = create_preset(&mut state, Some(&json!("A")), &flat_eq()).unwrap();
    state["presets"].as_array_mut().unwrap().push(preset);
    assert!(validate_state(&state).is_err());
}

#[test]
fn the_library_holds_at_most_64_presets() {
    let mut state = initial_state();
    for i in 0..64 {
        create_preset(&mut state, Some(&json!(format!("P{i}"))), &flat_eq()).unwrap();
    }
    assert_eq_error(
        create_preset(&mut state, Some(&json!("Too many")), &flat_eq()),
        "The preset library is full. Delete some presets first.",
    );
}

#[test]
fn the_state_round_trips_through_validation() {
    let state = initial_state();
    assert_eq!(validate_state(&state).unwrap(), state);
    let portable = portable_state(&state);
    assert!(portable.get("games").is_none() && portable.get("scope").is_none());
}

#[test]
fn the_frequency_parity_vectors_match() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/parity.json")).unwrap();
    for case in fixture["frequency"].as_array().unwrap() {
        assert_eq!(
            json!(frequency(Some(&case["hz"]), false).unwrap()),
            case["expected"],
            "{}",
            case["hz"]
        );
    }
    assert_eq!(flat_eq(), fixture["flat"]);
}

#[test]
fn broken_settings_are_refused_whole() {
    let mut good = initial_state();
    switch_scope_to_a_game(&mut good);
    assert_eq!(validate_state(&good).unwrap(), good);
    for (pointer, value) in [
        ("/version", json!(99)),
        ("/version", json!(2.0)),
        ("/enabled", json!(1)),
        ("/speakers_only", Value::Null),
        ("/target", json!("a\nb")),
        ("/target", json!("x".repeat(513))),
        ("/boost", json!(99)),
        ("/working", json!({})),
        ("/presets", json!({})),
        (
            "/presets",
            json!([{"id": "flat", "name": "X", "eq": flat_eq()}]),
        ),
        ("/games", json!([])),
        ("/games", json!({"x": {"name": "X", "working": flat_eq()}})),
        ("/games/730/name", json!("")),
        ("/games/730/working/bass", json!("loud")),
        ("/scope", json!("440")),
        ("/scope", json!("")),
        ("/outside", Value::Null),
    ] {
        let mut state = good.clone();
        *state.pointer_mut(pointer).unwrap() = value.clone();
        let e = validate_state(&state).expect_err(&format!("{pointer} {value}"));
        assert!(is_eq(&e), "{pointer}: {e}");
    }
}

fn switch_scope_to_a_game(state: &mut Value) {
    state["games"] =
        json!({"730": {"name": "Game", "selected": "more-bass", "working": flat_eq()}});
    switch_scope(state, "730");
}

#[test]
fn names_that_disguise_or_hide_are_refused_when_new_and_kept_when_saved() {
    for bad in ["", "  ", "a\nb", "a\u{202e}b", "a\u{200b}b", "\u{3164}"] {
        assert!(name(Some(&json!(bad)), false).is_err(), "{bad:?}");
    }
    assert!(name(Some(&json!("x".repeat(name_length() + 1))), false).is_err());
    assert_eq!(
        name(Some(&json!(" Głośniki 🎧 ")), false).unwrap(),
        "Głośniki 🎧"
    );
    for saved in ["a\u{202e}b", "a\u{7f}b"] {
        assert_eq!(name(Some(&json!(saved)), true).unwrap(), saved);
    }
    // A game's title comes from Steam: cleaned, not refused.
    assert_eq!(
        game_name(Some(&json!("Ha\u{202e}des")), false).unwrap(),
        "Hades"
    );
}

#[test]
fn a_shelf_q_is_capped_where_it_would_resonate() {
    let mut eq = flat_eq();
    for (band, kind) in [(0, "lowshelf"), (1, "peaking")] {
        eq["bands"][band]["type"] = json!(kind);
        eq["bands"][band]["q"] = json!(5.0);
    }
    let eq = validate_eq(Some(&eq), false).unwrap();
    assert_eq!(eq["bands"][0]["q"], json!(limit("shelf_q_max")));
    assert_eq!(eq["bands"][1]["q"], json!(5.0));
}
