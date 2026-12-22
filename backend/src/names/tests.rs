// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
use proptest::prelude::*;

use super::*;
use crate::model::is_eq;
use crate::tests::generated;

fn assert_eq_error<T: std::fmt::Debug>(result: Result<T, Error>, text: &str) {
    let e = result.expect_err("an EQError");
    assert!(is_eq(&e), "{e}");
    assert_eq!(e.message(), text);
}

#[test]
fn names_that_disguise_or_hide_are_refused_when_new_and_kept_when_saved() {
    for bad in ["", "  ", "a\nb", "a\u{202e}b", "a\u{200b}b", "\u{3164}"] {
        assert!(name(bad, false).is_err(), "{bad:?}");
    }
    assert!(name(&"x".repeat(name_length() + 1), false).is_err());
    assert_eq!(name(" Głośniki 🎧 ", false).unwrap(), "Głośniki 🎧");
    for saved in ["a\u{202e}b", "a\u{7f}b"] {
        assert_eq!(name(saved, true).unwrap(), saved);
    }
    assert!(name("a\nb", true).is_err());
    // A game's title comes from Steam: cleaned, not refused.
    assert_eq!(game_name("Ha\u{202e}des", false).unwrap(), "Hades");
}

#[test]
fn a_joiner_is_kept_only_between_two_drawn_characters() {
    let family = "👨\u{200d}👩\u{200d}👧";
    assert_eq!(name(family, false).unwrap(), family);
    for bad in ["a\u{200d}", "\u{200d}a", "a \u{200d}b", "a\u{200d} b"] {
        assert!(name(bad, false).is_err(), "{bad:?}");
    }
}

#[test]
fn a_game_title_has_at_most_128_characters_and_no_control_ones() {
    let longest = "ż".repeat(128);
    for stored in [false, true] {
        let title = |text: &str| game_name(text, stored);
        assert_eq!(title(&longest).unwrap(), longest);
        for bad in [&format!("{longest}ż"), "a\nb", "a\u{7f}b"] {
            assert_eq_error(title(bad), "Invalid game name.");
        }
    }
}

#[test]
fn names_that_differ_only_in_case_are_the_same_name() {
    for (one, other) in [
        ("Głośniki", "GŁOŚNIKI"),
        ("Ζεστός", "ΖΕΣΤΌΣ"),
        ("Бас", "БАС"),
    ] {
        assert_eq!(folded(one), folded(other));
    }
}

#[test]
fn slugs_keep_unicode() {
    let cases = [
        ("Głośniki", "Głośniki"),
        ("Bässe & Höhen", "Bässe-&-Höhen"),
        ("ヘッドホン 低音", "ヘッドホン-低音"),
        ("Наушники", "Наушники"),
        ("Warm 🎧", "Warm-🎧"),
        ("👨\u{200d}👩\u{200d}👧", "👨\u{200d}👩\u{200d}👧"),
        ("Mix v1.2 (ÉQ) – 日本", "Mix-v1.2-(ÉQ)-–-日本"),
        ("My  preset: Ünïcode!", "My-preset-Ünïcode!"),
        ("a/b\\c:d*e?f\"g<h>i|j", "a-b-c-d-e-f-g-h-i-j"),
        (
            "tab\tnew\nline\0nul\u{7f}\u{202e}rtl",
            "tab-new-line-nul-rtl",
        ),
        ("a - b", "a---b"),
        ("snake_case-x", "snake_case-x"),
        ("..hidden", "hidden"),
        (" .-. x", "x"),
        ("***", "preset"),
        ("..", "preset"),
        ("\u{3000}", "preset"),
        ("", "preset"),
    ];
    for (title, expected) in cases {
        assert_eq!(slug(title), expected, "{title:?}");
    }
    // Cut by characters, never inside one, and without a trailing `-`.
    assert_eq!(slug(&"ł".repeat(70)), "ł".repeat(60));
    assert_eq!(slug(&format!("{} b", "a".repeat(59))), "a".repeat(59));
    for long in [
        "😀".repeat(80),
        "日本".repeat(50),
        format!("x{}", "🏳\u{fe0f}\u{200d}🌈".repeat(30)),
    ] {
        let name = format!("{}-1000.json", slug(&long));
        assert!(slug(&long).chars().count() <= 60);
        assert!(name.len() <= 255, "{} bytes", name.len());
    }
}

#[test]
fn slugs_are_cut_between_characters_as_drawn() {
    let rainbow = "🏳\u{fe0f}\u{200d}🌈";
    let poland = "🇵🇱";
    let cases = [
        // ZWJ sequences: 1 + 15 * 4 = 61 characters, cut after the 14th flag, not before its ZWJ or selector
        (
            format!("x{}", rainbow.repeat(15)),
            format!("x{}", rainbow.repeat(14)),
        ),
        (
            format!("xy{}", rainbow.repeat(15)),
            format!("xy{}", rainbow.repeat(14)),
        ),
        // regional indicator pairs: never half a flag
        (poland.repeat(31), poland.repeat(30)),
        (
            format!("x{}", poland.repeat(30)),
            format!("x{}", poland.repeat(29)),
        ),
        // a single indicator in the title is a character like any other
        (
            format!("{}🇵xy", "a".repeat(59)),
            format!("{}🇵", "a".repeat(59)),
        ),
        // a letter with its combining mark, an emoji with its skin tone
        ("e\u{301}".repeat(31), "e\u{301}".repeat(30)),
        (
            format!("x{}", "e\u{301}".repeat(30)),
            format!("x{}", "e\u{301}".repeat(29)),
        ),
        (
            format!("x{}", "👍🏽".repeat(30)),
            format!("x{}", "👍🏽".repeat(29)),
        ),
        // a spacing mark (Devanagari) stays with its letter
        (
            format!("x{}", "का".repeat(30)),
            format!("x{}", "का".repeat(29)),
        ),
    ];
    for (title, expected) in cases {
        assert_eq!(slug(&title), expected, "{title:?}");
    }
}

#[test]
fn slugs_never_start_or_end_with_an_invisible_character() {
    let cases = [
        ("/\u{200d}/", "preset"),
        (".\u{200d}.x", "x"),
        ("-\u{200d}-.\u{301}x", "x"),
        ("a\u{200d}", "a"),
        ("\u{200d}a", "a"),
        ("a\u{200d} b", "a-b"),
        ("a\u{200d}\u{200d}b", "a\u{200d}b"),
        ("/\u{fe0f}x", "x"),
        ("\u{fe0f}\u{34f}", "preset"),
        ("❤\u{fe0f}", "❤\u{fe0f}"),
        ("👨\u{200d}👩\u{200d}👧", "👨\u{200d}👩\u{200d}👧"),
        // private-use and unassigned code points go
        ("a\u{e000}b\u{378}c", "abc"),
        ("\u{f0000}", "preset"),
        ("a\u{e000} b", "a-b"),
    ];
    for (title, expected) in cases {
        assert_eq!(slug(title), expected, "{title:?}");
    }
}

proptest! {
    #![proptest_config(generated())]

    #[test]
    fn a_new_name_is_kept_or_refused(text in any::<String>()) {
        match name(&text, false) {
            Ok(kept) => {
                prop_assert_eq!(&kept, text.trim());
                prop_assert!((1..=name_length()).contains(&kept.chars().count()));
                prop_assert!(!kept.chars().any(char::is_control));
            }
            Err(e) => prop_assert!(is_eq(&e)),
        }
    }
}
