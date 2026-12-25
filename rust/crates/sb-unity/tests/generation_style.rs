//! `generation-style-neutrality.test.ts`, case for case: a generator asks for what this project's
//! design document said, or for nothing.

#![allow(clippy::unwrap_used)]

mod sprite_common;

use sb_js::JsString;
use sb_unity::agents::style::style_profile::{
    Outline, Proportions, StyleProfile, describe_style_for_prompt, load_style_profile,
    save_style_profile,
};
use sb_unity::agents::tools::unity::sprite_generate::{
    FinishOptions, Grid, Rgb, default_negative, default_prompt, finish_grid, reads_as_report,
    style_notes_for_prompt,
};
use sprite_common::Project;

fn pixel() -> StyleProfile {
    StyleProfile {
        family: "pixel".to_owned(),
        pipeline: "sprite-native".to_owned(),
        proportions: Proportions {
            width_scale: 1.0,
            head_scale: 1.0,
        },
        palette: vec!["#101020".into()],
        outline: Outline {
            width: 0.0,
            color: "#2d3a4f".into(),
        },
        shading: "unlit".to_owned(),
        references: Vec::new(),
        notes: "monochrome, no outline, 1-bit look".into(),
    }
}

fn family(family: &str, notes: &str) -> StyleProfile {
    StyleProfile {
        family: family.to_owned(),
        notes: notes.into(),
        ..pixel()
    }
}

/// The original's "realistic" profile.
fn realistic() -> StyleProfile {
    StyleProfile {
        shading: "pbr-realistic".to_owned(),
        ..family("realistic", "overcast natural lighting, no studio light")
    }
}

fn project_with(profile: Option<&StyleProfile>) -> Project {
    let project = Project::new();
    if let Some(profile) = profile {
        save_style_profile(&project.root(), profile).unwrap();
    }
    project
}

/// The tool's default prompt for `name`.
fn prompt_for(project: &Project, name: &str) -> String {
    let (name, root) = (name.to_owned(), project.root());
    sb_rt::run(default_prompt(name, root))
        .unwrap()
        .to_string_lossy()
}

fn negative_for(project: &Project, keep_background: bool) -> String {
    sb_rt::run(default_negative(project.root(), keep_background)).unwrap()
}

fn matches(pattern: &str, text: &str) -> bool {
    sb_js::Regex::new(pattern, "i").unwrap().test(text).unwrap()
}

// ---- describeStyleForPrompt -------------------------------------------------------------------------
#[test]
fn says_what_the_profile_says_and_nothing_about_families_it_does_not_name() {
    // Exactly what the profile says, in order, and nothing else.
    assert_eq!(
        describe_style_for_prompt(&pixel()).to_string_lossy(),
        "pixel style, unlit flat colours, monochrome, no outline, 1-bit look"
    );
}

#[test]
fn says_nothing_at_all_for_an_unspecified_family_with_no_notes() {
    let bare = StyleProfile {
        shading: "flat".to_owned(),
        ..family("unspecified", "")
    };
    assert_eq!(
        describe_style_for_prompt(&bare).to_string_lossy(),
        "flat shading"
    );
}

// ---- the sprite generator's default prompt ----------------------------------------------------------
#[test]
fn asks_for_nothing_in_particular_when_the_project_has_no_style_profile() {
    assert_eq!(
        prompt_for(&project_with(None), "StoneBridge"),
        "game sprite of stone bridge, single subject centered, isolated on plain white background, studio quality"
    );
}

#[test]
fn honours_a_profiles_own_family_and_notes() {
    let project = project_with(Some(&pixel()));
    assert_eq!(
        load_style_profile(&project.root()).map(|p| p.family),
        Some("pixel".to_owned())
    );
    assert_eq!(
        prompt_for(&project, "StoneBridge"),
        "16-bit pixel-art game sprite of stone bridge, limited palette, crisp pixels, single subject centered, \
         plain background; monochrome, no outline, 1-bit look"
    );
}

// ---- the request must not contradict the project's own direction ------------------------------------
#[test]
fn keeps_the_profiles_own_notes_in_every_family_and_drops_unasked_lighting() {
    let prompt = prompt_for(&project_with(Some(&realistic())), "StoneBridge");
    assert!(
        prompt.contains("overcast natural lighting, no studio light"),
        "{prompt}"
    );
    assert!(!matches("studio lighting", &prompt), "{prompt}");
    // And the same for the other families that used to drop them.
    for name in ["pixel", "lowpoly", "painterly"] {
        let said = prompt_for(
            &project_with(Some(&family(name, "chalk on slate"))),
            "StoneBridge",
        );
        assert!(said.contains("chalk on slate"), "{name}: {said}");
    }
}

#[test]
fn does_not_call_an_arbitrary_subject_a_character() {
    for name in ["pixel", "painterly", "realistic"] {
        let said = prompt_for(&project_with(Some(&family(name, ""))), "StoneBridge");
        assert!(said.contains("stone bridge"), "{name}: {said}");
        assert!(
            !matches("single (?:character|full-body)", &said),
            "{name}: {said}"
        );
    }
}

#[test]
fn does_not_forbid_what_the_project_asked_for() {
    let negative = negative_for(&project_with(Some(&realistic())), false);
    assert!(
        !sb_js::Regex::new(r"\bphoto\b|\brealistic\b", "")
            .unwrap()
            .test(&negative)
            .unwrap(),
        "{negative}"
    );
    assert!(negative.contains("watermark"), "{negative}");
    // A project that did not ask for realism still keeps the old guard.
    let other = negative_for(&project_with(Some(&pixel())), false);
    assert!(other.contains("photo, realistic"), "{other}");
    // A caller that keeps the background is not told to avoid one.
    let kept = negative_for(&project_with(Some(&pixel())), true);
    assert!(
        !kept.contains("dark background") && !kept.contains("scenery"),
        "{kept}"
    );
    assert!(other.contains("dark background"), "{other}");
}

// ---- the placeholder sprite's gloss band ------------------------------------------------------------
const BASE: Rgb = Rgb {
    r: 100,
    g: 100,
    b: 100,
};

fn grid() -> Grid {
    vec![vec![Some(BASE); 20]; 20]
}

fn top_band_is_lit(grid: &Grid) -> bool {
    grid[..5]
        .iter()
        .any(|row| row.iter().any(|px| px.is_some_and(|px| px.r > BASE.r)))
}

#[test]
fn the_gloss_band_is_drawn_for_a_profile_that_asks_for_gloss_and_for_nobody_else() {
    let plain = FinishOptions {
        outline_width: Some(0.0),
        outline_color: None,
        gloss: None,
    };
    let mut glossy = grid();
    finish_grid(
        &mut glossy,
        BASE,
        Some(FinishOptions {
            gloss: Some(true),
            ..plain
        }),
    );
    assert!(top_band_is_lit(&glossy));

    let others = [
        None,
        Some(plain),
        Some(FinishOptions {
            gloss: Some(false),
            ..plain
        }),
    ];
    for options in others {
        let mut g = grid();
        finish_grid(&mut g, BASE, options);
        assert!(!top_band_is_lit(&g), "{options:?}");
    }
}

// ---- readsAsReport ----------------------------------------------------------------------------------
#[test]
fn reads_as_a_report() {
    for sentence in [
        "Repainted the atlas at Assets/Art/tiles.png.",
        "paletteIndex now matches the importer.",
        "tile_width was raised everywhere.",
        "Covered 93% of the shelves.",
        "Re-pointed 12 of 30 bindings.",
        "Finished on run 418.",
        "See https://example.invalid/brief for the rest.",
        "Atlas re-cut \u{2713}",
        "TODO: pick the dusk palette.",
    ] {
        assert!(reads_as_report(sentence), "{sentence}");
    }
}

#[test]
fn reads_as_a_look() {
    for sentence in [
        "Sun-bleached sandstone under indigo ink linework.",
        "Hand-painted goods on every shelf.",
        "A 1-bit look, 8 colours at most.",
        "Overcast natural lighting, no studio light.",
        "Thick 2 pixel outlines, dusk palette.",
    ] {
        assert!(!reads_as_report(sentence), "{sentence}");
    }
}

#[test]
fn keeps_the_look_sentences_of_a_note_and_drops_the_reporting_ones() {
    let notes = JsString::from(
        "Chalk on slate, all edges soft. Redrew 14 of them. Dusk palette only. | tiles.png re-cut, all checks green.",
    );
    assert_eq!(
        style_notes_for_prompt(&notes).to_string_lossy(),
        "Chalk on slate, all edges soft. Dusk palette only."
    );
}
