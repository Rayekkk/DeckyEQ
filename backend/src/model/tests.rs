// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_model_storage.py and tests/test_preset_v2.py; tests/diff compares the rest with 1.2.0.
use proptest::prelude::*;
use proptest::sample::Index;

use super::*;
use crate::tests::{any_json, cut, generated};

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
    let mut eq = flat_eq();
    eq["bands"][2]["command"] = json!("anything");
    assert_eq_error(validate_eq(Some(&eq), false), "Band 3 is invalid.");
}

#[test]
fn only_errors_written_for_users_count_as_the_plugins_own() {
    let named = |name: &'static str| Error::new(name, "x");
    for own in [
        eq_error("x"),
        tool_error("x"),
        node_gone("x"),
        output_gone("x"),
    ] {
        assert!(is_eq(&own) && is_value_error(&own), "{own}");
    }
    for damaged in ["ValueError", "JSONDecodeError", "UnicodeDecodeError"] {
        assert!(!is_eq(&named(damaged)) && is_value_error(&named(damaged)));
    }
    for other in ["RuntimeError", "PermissionError"] {
        assert!(!is_eq(&named(other)) && !is_value_error(&named(other)));
    }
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
    let mut newer = export_document(&initial_state(), false).unwrap();
    newer["version"] = json!(3);
    assert_eq_error(
        decode_import(&newer.to_string()),
        "Unsupported preset file version.",
    );
}

#[test]
fn a_preset_file_may_be_256_kib_and_no_larger() {
    let file = export_document(&initial_state(), false)
        .unwrap()
        .to_string();
    let full = format!("{file}{}", " ".repeat(256 * 1024 - file.len()));
    assert_eq!(decode_import(&full).unwrap().len(), 1);
    assert_eq_error(
        decode_import(&format!("{full} ")),
        "Preset files must be no larger than 256 KiB.",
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
    for unused in ["games", "scope", "outside"] {
        assert!(portable.get(unused).is_none(), "{unused}");
    }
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

#[test]
fn preset_ids_are_32_hex_digits() {
    for id in ["abc", &"g".repeat(32), &"A".repeat(32)] {
        let mut state = initial_state();
        state["presets"] = json!([{"id": id, "name": "X", "eq": flat_eq()}]);
        assert_eq_error(validate_state(&state), "Invalid preset identity.");
    }
}

#[test]
fn settings_hold_at_most_64_presets_and_200_games() {
    let filled = |presets: usize, games: usize| {
        let mut state = initial_state();
        state["presets"] = (0..presets)
            .map(|i| json!({"id": format!("{i:032x}"), "name": "X", "eq": flat_eq()}))
            .collect();
        state["games"] = (0..games)
            .map(|i| {
                let game = json!({"name": "X", "selected": "flat", "working": flat_eq()});
                (i.to_string(), game)
            })
            .collect::<Map<_, _>>()
            .into();
        validate_state(&state)
    };
    assert!(filled(64, 200).is_ok());
    assert_eq_error(filled(65, 0), "Invalid preset library.");
    assert_eq_error(filled(0, 201), "Invalid game sounds.");
}

#[test]
fn a_game_needs_an_app_id_and_falls_back_to_flat_without_its_preset() {
    let mut state = initial_state();
    state["games"] = json!({"730": {"name": "Game", "selected": "deleted", "working": flat_eq()}});
    let loaded = validate_state(&state).unwrap();
    assert_eq!(loaded["games"]["730"]["selected"], "flat");
    state["games"]["x"] = state["games"]["730"].clone();
    assert_eq_error(validate_state(&state), "Invalid game sound.");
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
    assert!(name(Some(&json!("a\nb")), true).is_err());
    // A game's title comes from Steam: cleaned, not refused.
    assert_eq!(
        game_name(Some(&json!("Ha\u{202e}des")), false).unwrap(),
        "Hades"
    );
}

#[test]
fn a_joiner_is_kept_only_between_two_drawn_characters() {
    let family = "👨\u{200d}👩\u{200d}👧";
    assert_eq!(name(Some(&json!(family)), false).unwrap(), family);
    for bad in ["a\u{200d}", "\u{200d}a", "a \u{200d}b", "a\u{200d} b"] {
        assert!(name(Some(&json!(bad)), false).is_err(), "{bad:?}");
    }
}

#[test]
fn a_game_title_has_at_most_128_characters_and_no_control_ones() {
    let longest = "ż".repeat(128);
    for stored in [false, true] {
        let title = |text: &str| game_name(Some(&json!(text)), stored);
        assert_eq!(title(&longest).unwrap(), longest);
        for bad in [&format!("{longest}ż"), "a\nb", "a\u{7f}b"] {
            assert_eq_error(title(bad), "Invalid game name.");
        }
    }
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

/// A number in the range, often one of its ends, written as a float or a whole number.
fn within(low: f64, high: f64) -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(json!(low)),
        Just(json!(high)),
        (low..=high).prop_map(|v| json!(v)),
        (low.ceil() as i64..=high as i64).prop_map(|v| json!(v)),
    ]
}

/// An EQ as a file of version 1 (`legacy`) or 2 holds it.
fn an_eq(legacy: bool) -> impl Strategy<Value = Value> {
    let hz = if legacy {
        within(20.0, 20_000.0)
    } else {
        within(0.0, 48_000.0)
    };
    let kind = prop::sample::select(FILTER_TYPES.to_vec());
    let band =
        (hz, within(-12.0, 12.0), within(0.2, 5.0), kind).prop_map(move |(hz, gain, q, kind)| {
            let mut band = json!({"frequency": hz, "gain": gain, "q": q});
            if !legacy {
                band["type"] = json!(kind);
            }
            band
        });
    (
        prop::collection::vec(band, 10),
        within(-9.0, 9.0),
        within(-9.0, 9.0),
        within(-36.0, if legacy { 0.0 } else { 12.0 }),
        any::<[bool; 2]>(),
        prop::option::of(within(0.0, 2.0)),
    )
        .prop_map(|(bands, bass, treble, preamp, [headroom, limiter], width)| {
            let mut eq = json!({"bands": bands, "bass": bass, "treble": treble, "preamp": preamp,
                                "auto_headroom": headroom});
            if let Some(width) = width {
                eq["width"] = width;
                eq["limiter"] = json!(limiter);
            }
            eq
        })
}

/// A name the panel accepts, in any script.
fn a_name() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-zA-Ząćęłńóśźż /.\"\\\\]{1,64}",
        "[ぁ-ん一-龠🎧🔊]{1,64}",
        "\\PC{1,64}"
    ]
    .prop_filter_map("a name that shows", |text| {
        name(Some(&json!(text)), false).ok()
    })
}

/// A preset file of either version, and the names in it.
fn a_file() -> impl Strategy<Value = (Value, Vec<String>)> {
    any::<bool>().prop_flat_map(|legacy| {
        let preset = (a_name(), an_eq(legacy));
        (prop::collection::vec(preset, 1..4), any::<bool>()).prop_map(move |(presets, bank)| {
            let version = if legacy { 1 } else { 2 };
            let names: Vec<String> = presets.iter().map(|(name, _)| name.clone()).collect();
            let presets: Vec<Value> = presets
                .iter()
                .map(|(name, eq)| json!({"name": name, "eq": eq}))
                .collect();
            match bank {
                true => (
                    json!({"format": "deckyeq-bank", "version": version, "presets": presets}),
                    names,
                ),
                false => (
                    json!({"format": "deckyeq-preset", "version": version, "preset": presets[0]}),
                    names[..1].to_vec(),
                ),
            }
        })
    })
}

/// Settings of version 1 or 2, sometimes with a game's sound active.
fn settings() -> impl Strategy<Value = Value> {
    any::<bool>().prop_flat_map(|legacy| {
        let presets = prop::collection::btree_map("[0-9a-f]{32}", (a_name(), an_eq(legacy)), 0..4);
        let games = prop::collection::btree_map("[0-9]{1,20}", (a_name(), an_eq(legacy)), 0..3);
        let rest = (any::<[bool; 2]>(), "\\PC{0,64}", within(0.0, 12.0));
        (an_eq(legacy), presets, games, rest, any::<Index>(), any::<bool>()).prop_map(
            move |(working, presets, games, ([enabled, speakers], target, boost), pick, in_game)| {
                let ids: Vec<&str> =
                    FACTORY_IDS.into_iter().chain(presets.keys().map(String::as_str)).collect();
                let selected = ids[pick.index(ids.len())];
                let saved: Vec<Value> = presets
                    .iter()
                    .map(|(id, (name, eq))| json!({"id": id, "name": name, "eq": eq}))
                    .collect();
                let sounds: Map<String, Value> = games
                    .iter()
                    .map(|(id, (name, eq))| {
                        (id.clone(), json!({"name": name, "selected": selected, "working": eq}))
                    })
                    .collect();
                let mut state = json!({"version": if legacy { 1 } else { 2 }, "enabled": enabled, "target": target,
                                       "speakers_only": speakers, "boost": boost, "selected": selected,
                                       "working": working, "presets": saved, "scope": "", "games": sounds,
                                       "outside": null});
                if let Some(game) = games.keys().next().filter(|_| in_game) {
                    switch_scope(&mut state, game);
                }
                state
            },
        )
    })
}

/// Replaces one value, as deep as `path` leads.
fn spoil(value: &mut Value, path: &[Index], junk: Value) {
    let Some((step, rest)) = path.split_first() else {
        *value = junk;
        return;
    };
    let child = match value {
        Value::Object(map) if !map.is_empty() => {
            let at = step.index(map.len());
            map.values_mut().nth(at)
        }
        Value::Array(list) if !list.is_empty() => Some(step.get_mut(list)),
        _ => None,
    };
    match child {
        Some(child) => spoil(child, rest, junk),
        None => *value = junk,
    }
}

/// Where and with what [`spoil`] damages a file.
fn damage() -> impl Strategy<Value = (Vec<Index>, Value)> {
    (prop::collection::vec(any::<Index>(), 1..6), any_json())
}

/// Presets or the plugin's own refusal; nothing out of range gets through.
fn read_or_refused(text: &str) {
    match decode_import(text) {
        Ok(presets) => {
            assert!((1..=MAX_PRESETS).contains(&presets.len()));
            for (title, eq) in presets {
                assert_eq!(name(Some(&json!(title)), false).unwrap(), title);
                assert_eq!(validate_eq(Some(&eq), false).unwrap(), eq);
            }
        }
        Err(e) => assert!(is_eq(&e), "{e}"),
    }
}

/// Settings in the current format or the plugin's own refusal.
fn valid_or_refused(value: &Value) {
    match validate_state(value) {
        Ok(state) => assert_eq!(validate_state(&state).unwrap(), state),
        Err(e) => assert!(is_eq(&e), "{e}"),
    }
}

proptest! {
    #![proptest_config(generated())]

    #[test]
    fn any_text_imports_or_is_refused(text in any::<String>(), junk in any_json()) {
        read_or_refused(&text);
        read_or_refused(&junk.to_string());
        for (format, key) in [("deckyeq-preset", "preset"), ("deckyeq-bank", "presets")] {
            read_or_refused(&json!({"format": format, "version": 2, key: junk}).to_string());
        }
    }

    #[test]
    fn a_damaged_preset_file_imports_or_is_refused(
        (mut file, _) in a_file(),
        (path, junk) in damage(),
        at in any::<Index>(),
    ) {
        let text = file.to_string();
        let e = decode_import(cut(&text, &at)).unwrap_err();
        prop_assert!(e.message().starts_with("Invalid preset JSON: "), "{}", e);
        spoil(&mut file, &path, junk);
        read_or_refused(&file.to_string());
    }

    #[test]
    fn imported_presets_export_and_import_the_same((file, names) in a_file()) {
        let presets = decode_import(&file.to_string()).unwrap();
        prop_assert_eq!(presets.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(), names);
        let mut state = initial_state();
        state["presets"] = presets.iter().map(|(name, eq)| json!({"name": name, "eq": eq})).collect();
        let text = dk::json::dumps(&export_document(&state, true).unwrap(), Some(2));
        prop_assert_eq!(decode_import(&format!("\u{feff}{text}")).unwrap(), presets);
    }

    #[test]
    fn a_bank_with_one_bad_preset_is_refused_whole(
        good in prop::collection::vec((a_name(), an_eq(false)), 1..4),
        junk in any_json(),
        at in any::<Index>(),
    ) {
        // as in 1.x: the user hears about the bad preset instead of missing it later
        let mut presets: Vec<Value> =
            good.iter().map(|(name, eq)| json!({"name": name, "eq": eq})).collect();
        presets.insert(at.index(presets.len() + 1), junk);
        let file = json!({"format": "deckyeq-bank", "version": 2, "presets": presets});
        prop_assert!(is_eq(&decode_import(&file.to_string()).unwrap_err()));
    }

    #[test]
    fn a_new_name_is_kept_or_refused(text in any::<String>()) {
        match name(Some(&json!(text)), false) {
            Ok(kept) => {
                prop_assert_eq!(&kept, py::strip(&text));
                prop_assert!((1..=name_length()).contains(&kept.chars().count()));
                prop_assert!(!kept.chars().any(char::is_control));
            }
            Err(e) => prop_assert!(is_eq(&e)),
        }
    }

    #[test]
    fn saved_settings_load_the_same(saved in settings()) {
        let state = validate_state(&saved).unwrap();
        for key in ["enabled", "speakers_only", "target", "selected", "scope"] {
            prop_assert_eq!(&state[key], &saved[key]);
        }
        let text = dk::json::dumps(&portable_state(&state), Some(2));
        // not dk::json::parse, which the store uses: it can read a 16-digit float one last bit off
        let loaded = pyjson::loads(&text).unwrap();
        prop_assert_eq!(validate_state(&loaded).unwrap(), state);
    }

    #[test]
    fn damaged_settings_load_or_are_refused(mut saved in settings(), (path, junk) in damage()) {
        valid_or_refused(&junk);
        spoil(&mut saved, &path, junk);
        valid_or_refused(&saved);
    }
}
