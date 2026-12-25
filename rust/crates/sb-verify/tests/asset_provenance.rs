//! `agents/autonomy/asset-provenance.test.ts`: a generator's stand-in is read back as one.
//! The two generators are another unit's; the files they write are built here: the OBJ under
//! its header with a `ModelImporter` sidecar, and the marked 44.1 kHz WAV.

#![allow(clippy::unwrap_used)]

mod built_common;

use built_common::*;
use sb_replay::TempDir;
use sb_verify::agents::autonomy::asset_provenance::{
    PROCEDURAL_MESH_HEADER, SynthesisKind, mark_synthesized_wav,
};
use sb_verify::agents::autonomy::built_as_specified::*;

fn scene_root() -> TempDir {
    let root = bare();
    write(
        &root,
        "ProjectSettings/EditorBuildSettings.asset",
        "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
    );
    write(
        &root,
        "Assets/Scenes/Main.unity",
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Kiln\n--- !u!23 &2\nMeshRenderer:\n  m_Materials:\n  - {fileID: 2100000, guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, type: 2}\n",
    );
    put(
        &root,
        "Assets/Art/Clay.mat",
        "Material:\n",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    );
    root
}

fn mesh_path(name: &str) -> String {
    format!("Assets/Art/Generated/Meshes/{name}.obj")
}

fn mesh_guid(index: usize) -> String {
    format!("{:e>32}", index + 1)
}

fn primitives(root: &TempDir, names: &[&str]) {
    for (i, name) in names.iter().enumerate() {
        write(
            root,
            &mesh_path(name),
            format!(
                "{PROCEDURAL_MESH_HEADER}\no {name}\nv 0.000000 0.500000 0.000000\nv 0.500000 0.000000 0.000000\nv 0.000000 0.000000 0.500000\nvn 0.0000 1.0000 0.0000\nvn 1.0000 0.0000 0.0000\nvn 0.0000 0.0000 1.0000\ns 1\nf 1//1 2//2 3//3\n"
            ),
        );
        write(
            root,
            &format!("{}.meta", mesh_path(name)),
            format!(
                "fileFormatVersion: 2\nguid: {}\nModelImporter:\n  serializedVersion: 22200\n",
                mesh_guid(i)
            ),
        );
    }
}

const THREE: [&str; 3] = ["Kiln", "Bellows", "Crucible"];

/// What an image-to-3D lift or a purchased package writes: geometry, no generator mark.
const REAL_OBJ: &str = "# exported\no Kiln\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

fn three_primitives() -> TempDir {
    let root = scene_root();
    primitives(&root, &THREE);
    root
}

fn assess_async(root: &TempDir) -> BuiltAsSpecifiedReport {
    let path = root.path();
    sb_rt::run(async move {
        assess_built_as_specified_async(path, AssessOptions::default())
            .await
            .unwrap()
    })
    .unwrap()
}

#[test]
fn refuses_a_project_whose_models_are_all_primitives_from_both_measurements() {
    let root = three_primitives();
    let report = assess(&root);
    assert_eq!(report.art_inventory.procedural_models, Some(3));
    let text = refusal(&report);
    assert!(
        text.contains("placeholder art: 3 of 3 models are analytic primitives"),
        "{text}"
    );
    assert!(text.contains("assets-local-setup"));
    assert!(text.contains("A primitive nothing uses: delete it with its .meta."));
    assert!(
        report
            .disclosures
            .join("\n")
            .contains("3 of the 3 models are PLACEHOLDER primitives")
    );
    assert_eq!(assess_async(&root).refusal, report.refusal);
}

#[test]
fn accepts_real_models_written_over_the_primitives() {
    let root = three_primitives();
    for name in THREE {
        write(&root, &mesh_path(name), REAL_OBJ);
    }
    let report = assess(&root);
    assert_eq!(report.art_inventory.procedural_models, None);
    assert_eq!(report.refusal, None);
}

#[test]
fn discloses_one_primitive_among_real_models_without_refusing() {
    let root = scene_root();
    primitives(&root, &["Marble"]);
    for name in ["Kiln", "Bellows", "Crucible", "Anvil"] {
        put(&root, &mesh_path(name), REAL_OBJ, &format!("{name:c<32}"));
    }
    let report = assess(&root);
    assert_eq!(report.refusal, None);
    assert!(
        report
            .disclosures
            .join("\n")
            .contains("1 of the 5 models are PLACEHOLDER primitives")
    );
}

#[test]
fn accepts_primitives_a_document_asked_for() {
    let root = three_primitives();
    let report = assess_with(
        &root,
        &directed("A minimalist geometric look: plain solids."),
    );
    assert_eq!(report.refusal, None);
}

#[test]
fn accepts_primitives_the_design_asked_for() {
    for art_direction in [
        "Low-poly 3D art built from simple primitive shapes.",
        "Every object is a simple primitive. The ball is a plain sphere, the walls are plain boxes.",
        "Low-poly 3D look built from basic cubes and spheres.",
        "Blocky voxel style: everything is made of cubes.",
        "Hyper-casual clean look, simple 3D shapes with flat colors.",
    ] {
        let root = three_primitives();
        assert_eq!(
            assess_with(&root, &directed(art_direction)).refusal,
            None,
            "{art_direction}"
        );
    }
}

#[test]
fn still_refuses_primitives_the_design_did_not_ask_for() {
    for art_direction in [
        "Hand-painted watercolour 2D art.",
        "Never use primitive shapes: every prop is a detailed sculpted model.",
        "Simple cubes are not acceptable as final art.",
        "Replace all basic shapes with detailed models before release.",
        "Primitive village huts, richly textured and hand sculpted.",
    ] {
        let root = three_primitives();
        let report = assess_with(&root, &directed(art_direction));
        assert!(
            refusal(&report).contains("placeholder art"),
            "{art_direction}"
        );
    }
}

#[test]
fn reads_the_plural_flat_colors_as_a_request_for_flat_art() {
    assert!(asks_for_flat_art("Clean look with flat colors.").unwrap());
    assert!(!asks_for_flat_art("No flat colors anywhere.").unwrap());
}

fn real_sprites(root: &TempDir, count: usize) {
    for i in 0..count {
        put(
            root,
            &format!("Assets/Art/Sprites/Tile{i}.jpg"),
            format!("painted {i}"),
            &format!("{i:d>32}"),
        );
    }
}

#[test]
fn leaves_unused_primitives_in_a_sprite_game_to_the_disclosures() {
    let root = three_primitives();
    real_sprites(&root, 8);
    let report = assess(&root);
    assert_eq!(report.refusal, None);
    assert!(
        report
            .disclosures
            .join("\n")
            .contains("3 of the 3 models are PLACEHOLDER primitives")
    );
    assert_eq!(assess_async(&root).refusal, None);
}

#[test]
fn refuses_primitives_a_shipped_scene_shows_however_many_sprites() {
    let root = three_primitives();
    real_sprites(&root, 8);
    let scene = root.join("Assets/Scenes/Main.unity");
    let text = std::fs::read_to_string(&scene).unwrap();
    std::fs::write(
        &scene,
        format!(
            "{text}--- !u!33 &3\nMeshFilter:\n  m_Mesh: {{fileID: 4300000, guid: {}, type: 3}}\n",
            mesh_guid(0)
        ),
    )
    .unwrap();
    assert!(refusal(&assess(&root)).contains("placeholder art"));
}

/// The WAV `unity_generate_audio` writes: 16-bit mono at 44.1 kHz, marked with its kind.
/// `tone` keeps two clips of one length apart.
fn synthesized(seconds: f64, tone: u8, kind: SynthesisKind) -> Vec<u8> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let samples = (seconds * 44_100.0).round() as usize;
    mark_synthesized_wav(&wav_of(44_100, &vec![tone; samples * 2]), kind)
}

fn generated(root: &TempDir, name: &str, seconds: f64, tone: u8, kind: SynthesisKind, guid: &str) {
    put(
        root,
        &format!("Assets/Audio/Generated/{name}.wav"),
        synthesized(seconds, tone, kind),
        guid,
    );
}

#[test]
fn synthesized_audio_is_counted_and_disclosed_and_refuses_nothing() {
    let root = scene_root();
    generated(
        &root,
        "KilnDoor",
        0.3,
        1,
        SynthesisKind::Sfx,
        &"1".repeat(32),
    );
    // Two bars at 110 bpm, what a 4 s music loop rounds to.
    generated(
        &root,
        "KilnTheme",
        8.0 * 60.0 / 110.0,
        2,
        SynthesisKind::Music,
        &"2".repeat(32),
    );
    write(&root, "Assets/Audio/Bell.ogg", "recorded");

    let report = assess(&root);

    assert_eq!(report.art_inventory.audio, 3);
    assert_eq!(report.art_inventory.synthesized_audio, Some(2));
    assert_eq!(report.art_inventory.synthesized_music, Some(1));
    assert!(report.disclosures.join("\n").contains(
        "2 of the 3 audio clips are PROCEDURAL synthesis by unity_generate_audio (1 music loop(s), 1 cue(s))"
    ));
    assert_eq!(report.refusal, None);
    assert_eq!(assess_async(&root).art_inventory, report.art_inventory);
}

#[test]
fn leaves_the_clip_a_valid_wav_whose_size_header_and_duration_agree() {
    let root = scene_root();
    generated(
        &root,
        "KilnDoor",
        0.12,
        3,
        SynthesisKind::Sfx,
        &"1".repeat(32),
    );
    let file = root.join("Assets/Audio/Generated/KilnDoor.wav");
    let bytes = std::fs::read(&file).unwrap();

    let declared = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    assert_eq!(usize::try_from(declared).unwrap(), bytes.len() - 8);
    let measure = measure_audio_clip(&file);
    assert_eq!(measure.synthesis, Some(SynthesisKind::Sfx));
    assert!((measure.seconds.unwrap() - 0.12).abs() < 0.005);
}
