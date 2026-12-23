// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Ported from DeckyEQ 1.x tests/test_model_storage.py and tests/test_preset_v2.py; tests/diff compares the rest with 1.2.0.
use proptest::prelude::*;
use proptest::sample::Index;

use super::*;
use crate::tests::{any_json, cut, flat_eq, full, generated, read_eq};

fn read(eq: &Value) -> Result<EqSettings, Error> {
    EqSettings::read(Some(eq), false)
}

/// The default settings, for a test to change.
fn initial_state() -> Value {
    full(&State::default())
}

fn refused<T: std::fmt::Debug>(result: Result<T, Error>, text: &str) {
    let e = result.expect_err("a refusal");
    assert!(e.is_refusal(), "{e}");
    assert_eq!(e.message(), text);
}

#[test]
fn the_default_is_identity_and_round_trips() {
    let eq = flat_eq();
    assert_eq!(read(&eq).unwrap(), EqSettings::flat());
    assert_eq!(
        dk::json::dumps(&eq["bands"][0], None),
        r#"{"type": "peaking", "frequency": 31.5, "gain": 0.0, "q": 1.4}"#
    );
}

#[test]
fn a_portable_document_round_trips_without_ids_or_outputs() {
    let mut state = State::default();
    let eq = &mut state.sound.working;
    eq.bands[3] = Band {
        kind: FilterKind::Highshelf,
        frequency: 374.5,
        gain: -3.5,
        q: 1.2,
    };
    (eq.bass, eq.preamp) = (4.0, -7.0);
    let eq = eq.clone();
    let id = state.create_preset("My sound 🎧", eq).unwrap();
    state.sound.selected = id.clone();
    let text = dk::json::dumps(&state.export(false).unwrap(), None);
    let decoded = decode_import(&text).unwrap();
    assert_eq!(
        decoded,
        [("My sound 🎧".to_owned(), state.sound.working.clone())]
    );
    assert!(!text.contains(&id) && !text.contains("target"));
}

#[test]
fn new_names_are_unique_without_overwriting() {
    let mut state = State::default();
    let first = state.create_preset("Flat", EqSettings::flat()).unwrap();
    let second = state.create_preset("flat", EqSettings::flat()).unwrap();
    let names: Vec<&str> = state.presets.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Flat (2)", "flat (3)"]);
    assert_ne!(first, second);
    assert!(is_preset_id(&first) && is_preset_id(&second));
}

#[test]
fn factory_presets_are_listed_in_order_and_are_what_a_file_of_them_reads_as() {
    let state = State::default();
    let listed: Vec<&Preset> = state.all_presets().collect();
    let ids: Vec<&str> = listed.iter().map(|p| p.id.as_str()).collect();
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
    for preset in &listed {
        assert_eq!(read(&json!(preset.eq)).unwrap(), preset.eq, "{}", preset.id);
    }
    for preset in &listed[..3] {
        let level = crate::graph::headroom(&preset.eq);
        assert_eq!((level.compensation, level.effective_preamp), (0.0, 0.0));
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
        assert!(read(&eq).is_err());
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
        assert!(read(&eq).is_err(), "{field}");
    }
    let mut eq = flat_eq();
    eq["bands"].as_array_mut().unwrap().pop();
    assert!(read(&eq).is_err());
    let mut eq = flat_eq();
    eq["command"] = json!("anything");
    assert!(read(&eq).is_err());
    let mut eq = flat_eq();
    eq["bands"][2]["command"] = json!("anything");
    refused(read(&eq), "Band 3 is invalid.");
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
        assert!(e.is_refusal(), "{e}");
    }
    refused(
        decode_import(r#"{"version":2,"format":"something-else"}"#),
        "This is not a DeckyEQ preset file.",
    );
    let mut newer = State::default().export(false).unwrap();
    newer["version"] = json!(3);
    refused(
        decode_import(&newer.to_string()),
        "Unsupported preset file version.",
    );
}

#[test]
fn a_preset_file_may_be_256_kib_and_no_larger() {
    let file = State::default().export(false).unwrap().to_string();
    let full = format!("{file}{}", " ".repeat(256 * 1024 - file.len()));
    assert_eq!(decode_import(&full).unwrap().len(), 1);
    refused(
        decode_import(&format!("{full} ")),
        "Preset files must be no larger than 256 KiB.",
    );
}

#[test]
fn a_file_nested_too_deeply_is_refused_in_plain_words() {
    let depth = dk::json::MAX_DEPTH;
    let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    refused(decode_import(&nested), "Unsupported preset file version.");
    for (levels, text) in [
        (depth + 1, "nested deeper than 64 levels"),
        (40_000, "recursion limit exceeded at line 1 column 128"),
    ] {
        let deep = format!("{}{}", "[".repeat(levels), "]".repeat(levels));
        refused(
            decode_import(&deep),
            &format!("Invalid preset JSON: {text}"),
        );
    }
}

#[test]
fn settings_refuse_an_unknown_selection_and_duplicate_ids() {
    let mut state = initial_state();
    state["selected"] = json!("missing");
    refused(State::read(&state), "The selected preset is missing.");
    let mut state = State::default();
    state.create_preset("A", EqSettings::flat()).unwrap();
    state.presets.push(state.presets[0].clone());
    refused(State::read(&full(&state)), "Duplicate preset identity.");
}

#[test]
fn the_library_holds_at_most_64_presets() {
    let mut state = State::default();
    for i in 0..64 {
        state
            .create_preset(&format!("P{i}"), EqSettings::flat())
            .unwrap();
    }
    refused(
        state.create_preset("Too many", EqSettings::flat()),
        "The preset library is full. Delete some presets first.",
    );
}

#[test]
fn a_copy_of_the_longest_name_is_no_longer() {
    let mut state = State::default();
    for _ in 0..2 {
        state
            .create_preset(&"é".repeat(64), EqSettings::flat())
            .unwrap();
    }
    assert_eq!(state.presets[1].name, format!("{} (2)", "é".repeat(60)));
}

#[test]
fn a_file_of_version_1_has_no_preamp_above_0() {
    let mut file = State::default().export(false).unwrap();
    file["version"] = json!(1);
    let eq = &mut file["preset"]["eq"];
    for band in eq["bands"].as_array_mut().unwrap() {
        band.as_object_mut().unwrap().remove("type");
    }
    eq["preamp"] = json!(0);
    assert_eq!(decode_import(&file.to_string()).unwrap().len(), 1);
    file["preset"]["eq"]["preamp"] = json!(1);
    refused(
        decode_import(&file.to_string()),
        "Preamp must be a number between -36 and 0.",
    );
}

#[test]
fn the_state_round_trips_through_validation() {
    let state = State::default();
    let portable = state.portable();
    for unused in ["boost", "boost_before", "games", "scope", "outside"] {
        assert!(portable.get(unused).is_none(), "{unused}");
    }
    assert_eq!(State::read(&portable).unwrap(), state);
    assert_eq!(State::read(&full(&state)).unwrap(), state);
}

#[test]
fn the_frequency_parity_vectors_match() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/parity.json")).unwrap();
    for case in fixture["frequency"].as_array().unwrap() {
        assert_eq!(
            json!(frequency(case["hz"].as_f64(), false).unwrap()),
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
    good["games"] = json!({"730": {"name": "Game", "selected": "more-bass", "working": flat_eq()}});
    good["scope"] = json!("730");
    good["outside"] = json!({"selected": "flat", "working": flat_eq()});
    assert_eq!(full(&State::read(&good).unwrap()), good);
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
        let e = State::read(&state).expect_err(&format!("{pointer} {value}"));
        assert!(e.is_refusal(), "{pointer}: {e}");
    }
}

#[test]
fn preset_ids_are_32_hex_digits() {
    for id in ["abc", &"g".repeat(32), &"A".repeat(32)] {
        let mut state = initial_state();
        state["presets"] = json!([{"id": id, "name": "X", "eq": flat_eq()}]);
        refused(State::read(&state), "Invalid preset identity.");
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
        State::read(&state)
    };
    assert!(filled(64, 200).is_ok());
    refused(filled(65, 0), "Invalid preset library.");
    refused(filled(0, 201), "Invalid game sounds.");
}

#[test]
fn a_game_needs_an_app_id_and_falls_back_to_flat_without_its_preset() {
    let mut state = initial_state();
    state["games"] = json!({"730": {"name": "Game", "selected": "deleted", "working": flat_eq()}});
    let loaded = State::read(&state).unwrap();
    assert_eq!(loaded.games[0].sound.selected, "flat");
    state["games"]["x"] = state["games"]["730"].clone();
    refused(State::read(&state), "Invalid game sound.");
}

#[test]
fn a_shelf_q_is_capped_where_it_would_resonate() {
    let mut eq = flat_eq();
    for (band, kind) in [(0, "lowshelf"), (1, "peaking")] {
        eq["bands"][band]["type"] = json!(kind);
        eq["bands"][band]["q"] = json!(5.0);
    }
    let eq = read(&eq).unwrap();
    assert_eq!(eq.bands[0].q, LIMITS.shelf_q_max);
    assert_eq!(eq.bands[1].q, 5.0);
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
    let kind = prop::sample::select(vec!["peaking", "lowshelf", "highshelf"]);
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
    .prop_filter_map("a name that shows", |text| name(&text, false).ok())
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
                    BUILTINS.iter().map(|p| p.id.as_str()).chain(presets.keys().map(String::as_str)).collect();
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
                    // as switch_scope leaves it
                    let own = state["games"][game].clone();
                    state["outside"] = json!({"selected": state["selected"], "working": state["working"]});
                    state["scope"] = json!(game);
                    state["working"] = own["working"].clone();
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
                assert_eq!(name(&title, false).unwrap(), title);
                assert_eq!(read_eq(&json!(eq)), eq);
            }
        }
        Err(e) => assert!(e.is_refusal(), "{e}"),
    }
}

/// Settings in the current format or the plugin's own refusal.
fn valid_or_refused(value: &Value) {
    match State::read(value) {
        Ok(state) => assert_eq!(State::read(&full(&state)).unwrap(), state),
        Err(e) => assert!(e.is_refusal(), "{e}"),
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
        let mut state = State::default();
        for (name, eq) in &presets {
            state.presets.push(Preset::new(String::new(), name.clone(), eq.clone()));
        }
        let text = dk::json::dumps(&state.export(true).unwrap(), Some(2));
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
        prop_assert!(decode_import(&file.to_string()).unwrap_err().is_refusal());
    }

    #[test]
    fn saved_settings_load_the_same(saved in settings()) {
        let state = State::read(&saved).unwrap();
        for key in ["enabled", "speakers_only", "target", "selected", "scope"] {
            prop_assert_eq!(&full(&state)[key], &saved[key]);
        }
        let text = dk::json::dumps(&state.portable(), Some(2));
        let loaded = dk::json::parse(text.as_bytes(), None).unwrap();
        prop_assert_eq!(State::read(&loaded).unwrap(), state);
    }

    #[test]
    fn damaged_settings_load_or_are_refused(mut saved in settings(), (path, junk) in damage()) {
        valid_or_refused(&junk);
        spoil(&mut saved, &path, junk);
        valid_or_refused(&saved);
    }
}
