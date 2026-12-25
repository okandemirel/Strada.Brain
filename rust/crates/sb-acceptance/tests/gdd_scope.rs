//! `campaign/gdd-scope.test.ts`: the GDD's measured scope sizes the ladder and is the inventory a
//! plan is held against. Every document is invented.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::gdd_scope::*;
use sb_js::JsString;

const BIG: &str = "# Orchard Seasons
## Contents
## 1. Planning Phase
### 1.1 Pruning Orders
## 2. Sound
A wind-and-birdsong soundtrack plays under every season.
## 3. Varieties by Year
| Year | Variety | Note |
|---|---|---|
| Y1 | Russet Pear | hardy |
| Y2 | Quince | |
| Y3 | Medlar | late |
| Y4 | Damson | |
| Y5 | Greengage | |
| Y6 | Bramley | cooking |
| Y7 | Morello | shade |
## 4. Saving and Options
The journal is saved to the season slot after each harvest. An onboarding season walks the player through pruning. An options menu sets text size.
## 5. Load Times and Stores
The season map loads in under 4 seconds. Ships to Steam and the App Store.
## 6. Orchard Map
The orchard is a walled grid of plots.
## 7. Campaign
The campaign runs 53 levels, one per season.
## 8. Screens
An orchard map screen, an inventory screen, a leaderboard and a pause menu.
## Credits
## Appendix C
";

fn shown(items: &[JsString]) -> Vec<String> {
    items.iter().map(JsString::to_string_lossy).collect()
}
fn headings(text: &str) -> Vec<String> {
    shown(&extract_headings(text).unwrap())
}
fn lines(parts: &[&str]) -> Vec<String> {
    headings(&parts.join("\n"))
}
fn strings(items: &[&str]) -> Vec<JsString> {
    items.iter().map(|&s| s.into()).collect()
}
fn normal(heading: &str) -> String {
    normalize_heading(heading).unwrap()
}
fn claimed(heading: &str, claims: &[&str]) -> bool {
    heading_claimed_by(heading, &strings(claims)).unwrap()
}
fn uncovered(headings: &[&str], claims: &[&str]) -> Vec<String> {
    shown(&uncovered_sections(&strings(headings), &strings(claims)).unwrap())
}
fn trivial(heading: &str) -> bool {
    is_trivial_heading(&normal(heading)).unwrap()
}
fn entry(text: &str) -> Option<String> {
    entry_screen_in_document(Some(text)).unwrap()
}

#[test]
fn keeps_section_headings_in_order_and_drops_document_apparatus() {
    let h = headings(BIG);
    let has = |title: &str| h.iter().any(|x| x == title);
    assert!(!has("Orchard Seasons"));
    assert_eq!(h.first().map(String::as_str), Some("1. Planning Phase"));
    assert!(has("1. Planning Phase"));
    assert!(has("1.1 Pruning Orders"));
    assert!(has("5. Load Times and Stores"));
    assert!(!has("Contents"));
    assert!(!has("Credits"));
    assert!(!has("Appendix C"));
}

#[test]
fn reads_numbered_plain_text_section_lines_from_a_converted_document() {
    assert_eq!(
        headings(
            "3. Core Loop\nThe player merges.\n3.2 Scoring\nPoints per merge.\nnot a heading\n"
        ),
        ["Core Loop", "Scoring"]
    );
}

#[test]
fn counts_elements_levels_screens_and_asks_and_sizes_the_ladder_from_them() {
    let s = measure_gdd_scope(BIG).unwrap();
    assert_eq!(s.elements, 7);
    assert_eq!(s.levels, Some(53.0));
    assert!(s.screens >= 4);
    assert_eq!(
        s.asks,
        GddAsks {
            audio: true,
            save: true,
            onboarding: true,
            settings: true,
            performance: true,
            build: true,
            ui: true,
        }
    );
    assert_eq!([s.min_milestones, s.max_milestones], [9.0, 13.0]);
}

#[test]
fn a_one_mechanic_prototype_gets_a_small_ladder_never_the_same_range_as_an_epic() {
    let s = measure_gdd_scope(
        "# Tap\n## Core loop\nTap the square before it fades.\n## Win\nSurvive 30 seconds.\n",
    )
    .unwrap();
    assert_eq!(s.elements, 0);
    assert_eq!(s.levels, None);
    assert!(!s.asks.audio);
    assert_eq!([s.min_milestones, s.max_milestones], [3.0, 6.0]);
}

#[test]
fn a_claim_covers_a_heading_when_either_contains_the_other_normalized_short_claims_cover_nothing() {
    let headings = ["2. Core Loop", "2.1 Merging", "6. Audio", "8. Performance"];
    assert_eq!(
        uncovered(&headings, &["Core Loop — merging", "audio", "UI"]),
        ["8. Performance"]
    );
    assert_eq!(uncovered(&headings, &["2.", "x"]), headings);
    assert_eq!(normal("  3.2  Scoring & Combos! "), "scoring combos");
}

#[test]
fn leaves_the_introduction_the_summary_and_a_competitor_section_out_of_the_ladder() {
    assert_eq!(
        lines(&[
            "## Introduction",
            "## Pruning Orders",
            "## Summary",
            "## Harvest Weighing",
            "## Competitive Analysis",
        ]),
        ["Pruning Orders", "Harvest Weighing"]
    );
}

#[test]
fn keeps_a_section_whose_name_only_looks_like_apparatus_but_names_work() {
    let h = lines(&[
        "2. Scope of the Map Editor",
        "4. Reference Art Pipeline",
        "5. Introduction Cinematic",
    ]);
    assert_eq!(h.len(), 3);
}

#[test]
fn an_apparatus_name_over_a_section_that_asks_for_work_is_work() {
    assert_eq!(
        lines(&[
            "## Credits",
            "Build an interactive credits screen.",
            "## Introduction",
            "Play an opening cinematic.",
        ]),
        ["Credits", "Introduction"]
    );
    assert_eq!(
        lines(&[
            "## Introduction",
            "This document describes the design of the orchard.",
            "## Core Loop",
            "Prune the trees.",
        ]),
        ["Core Loop"]
    );
    assert_eq!(
        lines(&[
            "## Glossary",
            "Terms used in this document.",
            "## Orchard Map",
            "Build the grid."
        ]),
        ["Orchard Map"]
    );
    assert_eq!(
        lines(&[
            "## Scope",
            "The game must support 500 levels.",
            "## Core",
            "Rules."
        ]),
        ["Scope", "Core"]
    );
}

#[test]
fn the_numbering_is_stripped_as_a_token_not_as_characters() {
    assert_eq!(normal("1. INTRODUCTION"), "introduction");
    assert_eq!(normal("I. Introduction"), "introduction");
    assert_eq!(normal("Introduction"), "introduction");
    assert_eq!(normal("iOS Build"), "ios build");
    assert_eq!(normal("3.2 Scoring & Combos"), "scoring combos");
}

#[test]
fn claims_a_heading_when_either_side_contains_the_other_normalized_a_short_claim_claims_nothing() {
    assert!(claimed(
        "7. Grafting rules for walled plots",
        &["Grafting rules"]
    ));
    assert!(claimed("Core Loop", &["2. Core Loop — merging"]));
    assert!(!claimed("Performance", &["Audio", "UI"]));
    assert!(!claimed("UI", &["UI"]));
    let headings = ["2. Core Loop", "6. Audio", "8. Performance"];
    let claims = ["Core Loop — merging", "audio"];
    let negated: Vec<&str> = headings
        .into_iter()
        .filter(|h| !claimed(h, &claims))
        .collect();
    assert_eq!(uncovered(&headings, &claims), negated);
}

#[test]
fn exports_the_apparatus_and_work_demand_rules_the_row_extractor_shares() {
    assert!(trivial("9. Revision History"));
    assert!(!trivial("2.1 Season Phases"));
    assert!(trivial("Market Analysis"));
    assert!(demands_work("Build an interactive credits screen.").unwrap());
    assert!(!demands_work("This document describes the game.").unwrap());
}

#[test]
fn reads_a_heading_joined_out_of_apparatus_terms_whichever_terms_a_document_joins() {
    for apparatus in [
        "Glossary & References",
        "Credits and Acknowledgements",
        "Competitive Analysis & Comparable Titles",
        "Purpose, Scope and Terminology",
        "Revision History & Approvals",
    ] {
        assert!(trivial(apparatus), "{apparatus}");
    }
    for work in [
        "Market Stall Haggling",
        "Scope of the Map Editor",
        "Glossary Terminal and Lore Codex",
        "Credits Cinematic & Dedication Wall",
        "Index Finger Gestures",
    ] {
        assert!(!trivial(work), "{work}");
    }
}

#[test]
fn reads_turkish_german_french_and_spanish_section_lines_from_a_converted_document() {
    assert_eq!(
        lines(&[
            "3.2 Çiçeklenme Takvimi",
            "Ağaçlar sırayla çiçek açar.",
            "4. Übersicht der Obstsorten",
            "Text.",
            "5. Écrans",
            "Texte.",
            "6. Ámbito del juego",
            "Texto.",
        ]),
        [
            "Çiçeklenme Takvimi",
            "Übersicht der Obstsorten",
            "Écrans",
            "Ámbito del juego"
        ]
    );
}

#[test]
fn names_the_screen_a_boot_sentence_routes_to_whatever_the_verb_and_preposition() {
    assert_eq!(
        entry("The app launches into the lobby.").as_deref(),
        Some("lobby")
    );
    assert_eq!(
        entry("Sousaphone Rally boots to the main menu, never straight into a parade.").as_deref(),
        Some("main menu")
    );
    assert_eq!(
        entry("After a crash the game resumes at the hub.").as_deref(),
        Some("hub")
    );
    assert_eq!(
        entry("A cold launch opens on the dashboard.").as_deref(),
        Some("dashboard")
    );
}

#[test]
fn falls_back_to_a_sentence_that_names_the_first_screen_without_a_boot_verb() {
    assert_eq!(
        entry("The title screen is the first screen a visitor sees.").as_deref(),
        Some("title screen")
    );
    assert_eq!(
        entry("The lobby is the landing view for every returning diver.").as_deref(),
        Some("lobby")
    );
}

#[test]
fn names_nothing_when_the_document_never_says_where_the_game_opens() {
    assert_eq!(entry("The crane starts at dawn on the pier."), None);
    assert_eq!(entry("A parade lap lasts four minutes."), None);
    assert_eq!(entry_screen_in_document(None::<&str>).unwrap(), None);
}

#[test]
fn is_dropped_when_sections_follow_it_deeper_and_the_sections_are_kept_whole() {
    assert_eq!(
        headings(
            "# Lantern Drift\n\nA quiet game.\n\n## §1 Rules\nA rule.\n\n## §2 Levels\nSix of them.\n"
        ),
        ["§1 Rules", "§2 Levels"]
    );
}

#[test]
fn is_kept_when_the_headings_are_all_one_level_because_then_none_of_them_is_a_title() {
    assert_eq!(
        headings("# Rules\nA rule.\n\n# Levels\nSix of them.\n"),
        ["Rules", "Levels"]
    );
}

#[test]
fn is_kept_when_it_carries_a_section_marker_of_its_own() {
    assert_eq!(
        headings("# 1. Overview\nWhat this is.\n\n## 1.1 Rules\nA rule.\n"),
        ["1. Overview", "1.1 Rules"]
    );
    assert_eq!(
        headings("# §0 Preface\nWhy.\n\n## §1 Rules\nA rule.\n"),
        ["§0 Preface", "§1 Rules"]
    );
}

#[test]
fn is_kept_when_its_own_body_asks_for_work() {
    assert_eq!(
        headings("# Lantern Drift\nBuild the game end to end.\n\n## §1 Rules\nA rule.\n"),
        ["Lantern Drift", "§1 Rules"]
    );
}

#[test]
fn is_kept_in_a_converted_document_whose_first_line_is_a_numbered_section() {
    assert_eq!(
        headings("1. Core Loop\nDrag to rotate.\n\n1.1 Scoring\nOne point per ship.\n"),
        ["Core Loop", "Scoring"]
    );
}
