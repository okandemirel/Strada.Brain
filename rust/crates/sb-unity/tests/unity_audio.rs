//! `audio-generate.test.ts` and `delivery-measure.test.ts`.

#![allow(clippy::unwrap_used)]

mod sprite_common;
mod uni3_common;

use std::collections::HashSet;

use sb_unity::agents::tools::unity::audio_generate::{
    AudioGenerateTool, MusicSpec, SAMPLE_RATE, SFX_PRESETS, SfxPreset, encode_wav,
    synthesize_music, synthesize_sfx,
};
use sb_unity::agents::tools::unity::delivery_measure::UnityDeliveryMeasureTool;
use sb_verify::agents::autonomy::asset_provenance::measure_audio_clip;
use sha2::{Digest as _, Sha256};
use sprite_common::{Kind, Project, art, is_error, said};
use uni3_common::execute;

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()))
}

fn preset(name: &str) -> SfxPreset {
    SfxPreset::parse(name).unwrap()
}

fn audio(
    project: &Project,
    input: &str,
) -> sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult {
    execute(AudioGenerateTool, input, project.context())
}

const WHISTLE: &str = "Assets/Audio/Generated/Whistle01.wav.meta";

// it: every sfx preset renders a distinct, non-silent cue of its stated length
#[test]
fn every_sfx_preset_renders_a_distinct_cue() {
    let mut hashes = HashSet::new();
    for name in SFX_PRESETS {
        let cue = synthesize_sfx(preset(name), 1.0);
        assert_eq!(
            cue.samples.len() as f64,
            (cue.seconds * f64::from(SAMPLE_RATE)).round(),
            "{name}"
        );
        assert!(peak(&cue.samples) > 0.5, "{name}");
        hashes.insert(Sha256::digest(encode_wav(&cue.samples)).to_vec());
    }
    assert_eq!(hashes.len(), SFX_PRESETS.len());
}

// it: is deterministic per seed and differs across seeds
#[test]
fn a_cue_is_deterministic_per_seed() {
    let a = encode_wav(&synthesize_sfx(preset("chirp"), 7.0).samples);
    let b = encode_wav(&synthesize_sfx(preset("chirp"), 7.0).samples);
    let c = encode_wav(&synthesize_sfx(preset("noise-burst"), 8.0).samples);
    assert_eq!(a, b);
    assert_ne!(a, c);
}

// it: a music loop is whole bars long and not a blip
#[test]
fn a_music_loop_is_whole_bars_long() {
    let music = synthesize_music(&MusicSpec {
        bpm: 120.0,
        key: "A".into(),
        mode: "minor".into(),
        seconds: 10.0,
        seed: 3.0,
    });
    assert!((music.seconds - 10.0).abs() < 5e-6);
    assert_eq!(music.progression.len(), 4);
    assert!(peak(&music.samples) > 0.5);
}

// it: writes a WAV the delivery measurement reads back, with an AudioImporter meta
#[test]
fn writes_a_wav_the_delivery_measurement_reads_back() {
    let project = Project::new();
    let r = audio(&project, r#"{"name":"ReverserNotch","preset":"chirp"}"#);
    assert!(!is_error(&r));
    let file = "Assets/Audio/Generated/ReverserNotch.wav";
    assert!(project.exists(file));
    assert!(
        project
            .text(&format!("{file}.meta"))
            .contains("AudioImporter:")
    );
    let clip = measure_audio_clip(&project.path(file));
    assert!((clip.seconds.unwrap() - 0.12).abs() < 0.005);
    assert!(said(&r).contains("ReverserNotch.wav"));
    assert!(said(&r).contains("Bind it to an AudioSource"));
}

// it: writes a music loop and says it is procedural
#[test]
fn writes_a_music_loop_and_says_it_is_procedural() {
    let project = Project::new();
    let r = audio(
        &project,
        r#"{"name":"NightLineTheme","kind":"music","bpm":100,"key":"G","seconds":8}"#,
    );
    assert!(!is_error(&r));
    assert!(said(&r).contains("PROCEDURAL"));
    let clip = measure_audio_clip(&project.path("Assets/Audio/Generated/NightLineTheme.wav"));
    assert!((clip.seconds.unwrap() - 7.2).abs() < 0.05);
}

// it: keeps the guid on regeneration so bindings survive
#[test]
fn keeps_the_guid_on_regeneration() {
    let project = Project::new();
    audio(&project, r#"{"name":"Whistle01"}"#);
    let first = project.text(WHISTLE);
    audio(&project, r#"{"name":"Whistle01","seed":99}"#);
    assert_eq!(project.text(WHISTLE), first);
}

// it: refuses bad names, kinds, presets and paths outside Assets/
#[test]
fn refuses_bad_names_kinds_presets_and_outside_paths() {
    let project = Project::new();
    for input in [
        r#"{"name":"1bad"}"#,
        r#"{"name":"x","kind":"voice"}"#,
        r#"{"name":"x","preset":"laser"}"#,
        r#"{"name":"x","path":"Library/Audio"}"#,
    ] {
        assert!(is_error(&audio(&project, input)), "{input}");
    }
}

// it: loadType and forceToMono set in the Inspector survive a re-generation
#[test]
fn an_authored_audio_importer_survives_a_regeneration() {
    let project = Project::new();
    audio(&project, r#"{"name":"Whistle01"}"#);
    let first = project.text(WHISTLE);
    let authored = first.replacen("loadType: 0", "loadType: 1", 1).replacen(
        "forceToMono: 0",
        "forceToMono: 1",
        1,
    );
    assert_ne!(authored, first);
    project.put(WHISTLE, &authored);
    assert!(!is_error(&audio(
        &project,
        r#"{"name":"Whistle01","seed":99}"#
    )));
    assert_eq!(project.text(WHISTLE), authored);
}

// it: guard: a DefaultImporter meta on the clip path is replaced by the audio template, guid kept
#[test]
fn a_default_importer_meta_is_replaced_and_its_guid_kept() {
    let project = Project::new();
    project.mkdir("Assets/Audio/Generated");
    let guid = "11112222333344445555666677778888";
    project.put(
        WHISTLE,
        format!("fileFormatVersion: 2\nguid: {guid}\nDefaultImporter:\n  externalObjects: {{}}\n"),
    );
    audio(&project, r#"{"name":"Whistle01"}"#);
    let meta = project.text(WHISTLE);
    assert!(meta.contains(&format!("guid: {guid}")));
    assert!(meta.contains("AudioImporter:"));
    assert!(!meta.contains("DefaultImporter"));
}

// it: reports the delivery gate's own inventory: counts, refusal, and the placeholder paths
#[test]
fn reports_the_delivery_gates_own_inventory() {
    let project = Project::new();
    project.mkdir("Assets/Art/Generated");
    project.mkdir("ProjectSettings");
    project.put("Assets/Art/Generated/Slime.png", art(8, Kind::Flat));
    project.put(
        "Assets/Art/Generated/Slime.png.meta",
        format!("fileFormatVersion: 2\nguid: {}\n", "a".repeat(32)),
    );
    project.put(
        "ProjectSettings/EditorBuildSettings.asset",
        "EditorBuildSettings:\n  m_Scenes: []\n",
    );
    let r = execute(UnityDeliveryMeasureTool, "{}", project.context());
    assert!(!is_error(&r));
    let payload = sb_js::json::parse(&said(&r)).unwrap();
    let at = |path: &[&str]| {
        path.iter().fold(payload.clone(), |v, key| {
            v.as_object().unwrap().get(*key).unwrap().clone()
        })
    };
    let number = |path: &[&str]| match at(path) {
        sb_js::json::Value::Number(n) => n,
        other => panic!("{other:?}"),
    };
    assert_eq!(number(&["artInventory", "sprites"]), 1.0);
    assert_eq!(
        number(&["placeholderSprites", "count"]),
        number(&["artInventory", "placeholderSprites"])
    );
    let listed = sb_js::json::stringify(&at(&["placeholderSprites", "listed"])).unwrap();
    assert_eq!(
        listed.contains("Slime.png"),
        number(&["placeholderSprites", "count"]) > 0.0
    );
}

// it: refuses to hand back numbers for a directory it could not measure, and says why and where
#[test]
fn refuses_numbers_for_a_directory_it_could_not_measure() {
    let dir = sb_replay::TempDir::new().unwrap();
    let project = Project { dir };
    std::fs::remove_dir(project.path("Assets")).ok();
    let r = execute(UnityDeliveryMeasureTool, "{}", project.context());
    assert!(is_error(&r));
    let text = said(&r);
    assert!(text.contains("nothing here is a count"), "{text}");
    assert!(text.contains("no Assets/ directory"), "{text}");
    assert!(text.contains(&project.root()), "{text}");
    assert!(!text.contains("or the walk did not complete"), "{text}");
}
