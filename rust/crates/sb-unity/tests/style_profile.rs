//! `agents/style/style-profile.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json;
use sb_replay::TempDir;
use sb_unity::agents::style::style_analysis::{Analysis, Source, StyleAnalysis};
use sb_unity::agents::style::style_profile::{
    STYLE_FAMILIES, StyleProfile, family_defaults, load_style_profile, save_style_profile,
};

fn parse(text: &str) -> Option<StyleProfile> {
    StyleProfile::parse(json::parse(text).unwrap())
}

fn analyze(text: &str) -> Analysis {
    let analysis = StyleAnalysis::new(None, None);
    let text = JsString::from(text);
    sb_rt::run(async move { analysis.analyze(&text).await })
        .unwrap()
        .unwrap()
}

fn strings(items: &[JsString]) -> Vec<String> {
    items.iter().map(JsString::to_string_lossy).collect()
}

#[test]
fn accepts_a_full_toon_casual_profile_and_fills_defaults() {
    let parsed = parse(
        r##"{"family":"toon-casual","pipeline":"sprite-native","proportions":{"widthScale":1.35,"headScale":1.4},"palette":["#6a8caf"],"outline":{"width":2.5,"color":"#20262e"},"shading":"flat"}"##,
    )
    .unwrap();
    assert!(parsed.references.is_empty());
    assert_eq!(parsed.notes.to_string_lossy(), "");
}

#[test]
fn rejects_bad_palettes_and_unknown_families() {
    assert_eq!(
        parse(r#"{"family":"toon-casual","pipeline":"prerendered-frames","palette":["teal"]}"#),
        None
    );
    assert_eq!(
        parse(r##"{"family":"gritty-90s","pipeline":"realtime-3d","palette":["#112233"]}"##),
        None
    );
}

#[test]
fn round_trips_a_profile_through_the_project_file() {
    let dir = TempDir::new().unwrap();
    let profile = parse(
        r##"{"family":"realistic","pipeline":"realtime-3d","palette":["#3a3f44","#6b7280","#9ca3af"],"shading":"pbr-realistic"}"##,
    )
    .unwrap();
    save_style_profile(&dir.path(), &profile).unwrap();
    let loaded = load_style_profile(&dir.path()).unwrap();
    assert_eq!(loaded.family, "realistic");
    assert_eq!(loaded.outline.width, 0.0);
    assert_eq!(loaded.proportions.width_scale, 1.0);
}

#[test]
fn returns_nothing_for_a_missing_or_corrupt_file() {
    let dir = TempDir::new().unwrap();
    assert_eq!(load_style_profile(&dir.path()), None);
}

#[test]
fn gives_every_family_a_coherent_distinct_default() {
    assert!(family_defaults("toon-casual").outline_width > 0.0);
    assert_eq!(family_defaults("realistic").outline_width, 0.0);
    assert_eq!(family_defaults("realistic").shading, "pbr-realistic");
    assert_eq!(family_defaults("pixel").shading, "unlit");
    for family in STYLE_FAMILIES {
        assert!(family_defaults(family).width_scale > 0.0);
    }
}

#[test]
fn keyword_fallback_reads_pixel_toon_and_realistic_documents() {
    for (text, family) in [
        (
            "An 8-bit pixel-art dungeon crawler, sprites everywhere.",
            "pixel",
        ),
        (
            "Chibi knights duel on paper castles in a cartoon world.",
            "toon-casual",
        ),
        (
            "A realistic military shooter with PBR materials.",
            "realistic",
        ),
    ] {
        assert_eq!(analyze(text).profile.family, family);
    }
}

#[test]
fn an_unrecognized_document_gets_no_invented_style() {
    let profile =
        analyze("A turn-based game about caravan routes between desert way-stations.").profile;
    assert_eq!(profile.family, "unspecified");
    assert_eq!(profile.proportions.width_scale, 1.0);
    assert_eq!(profile.proportions.head_scale, 1.0);
    assert_eq!(profile.outline.width, 0.0);
    assert_eq!(strings(&profile.palette), ["#9aa0a6"]);
    assert!(profile.notes.to_string_lossy().contains("names no colours"));

    // The document's own colours are used when it names any.
    let named = analyze("Harbour towns rendered in #1b3a5c and #e8c37a, nothing else.");
    assert_eq!(strings(&named.profile.palette), ["#1b3a5c", "#e8c37a"]);

    // Shorthand hex is a colour too, and is stored as six digits.
    let shorthand = analyze("Palette: #fff and #000, nothing else.");
    assert_eq!(strings(&shorthand.profile.palette), ["#ffffff", "#000000"]);

    // A realistic document is rendered in real time, not to sprite sheets.
    let realistic = analyze("A realistic military shooter with PBR materials.");
    assert_eq!(realistic.profile.pipeline, "realtime-3d");
    let pixel = analyze("An 8-bit pixel-art dungeon crawler, sprites everywhere.");
    assert_eq!(pixel.profile.pipeline, "sprite-native");
}

#[test]
fn never_crashes_on_an_empty_document() {
    let analysis = analyze("");
    assert_eq!(analysis.source, Source::KeywordFallback);
    assert!(
        analysis
            .profile
            .notes
            .to_string_lossy()
            .contains("keyword fallback")
    );
    assert!(STYLE_FAMILIES.contains(&analysis.profile.family.as_str()));
}
