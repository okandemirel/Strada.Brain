//! `src/agents/autonomy/runtime-evidence.test.ts`

use std::fs;
use std::path::Path;

use sb_replay::TempDir;
use sb_verify::agents::autonomy::built_as_specified::{
    AssessOptions, BuiltAsSpecifiedIo, BuiltAsSpecifiedReport, DefaultBuiltAsSpecifiedIo, PngGrade,
    RuntimeSceneEvidence, assess_built_as_specified,
};
use sb_verify::unity::project_fs::{Matcher, SceneWiringIo};

fn put(root: &TempDir, rel: &str, body: &str, guid: Option<&str>) {
    let abs = root.join(rel);
    fs::create_dir_all(Path::new(&abs).parent().expect("parent")).expect("mkdir");
    fs::write(&abs, body).expect("write");
    if let Some(guid) = guid {
        fs::write(
            format!("{abs}.meta"),
            format!("fileFormatVersion: 2\nguid: {guid}\n"),
        )
        .expect("meta");
    }
}

/// An entry scene with a camera only, and one sprite asset nothing binds.
fn empty_scene_project() -> TempDir {
    let root = TempDir::new().expect("tmp");
    fs::create_dir_all(root.join("Assets")).expect("mkdir");
    put(
        &root,
        "ProjectSettings/EditorBuildSettings.asset",
        "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
        None,
    );
    put(
        &root,
        "Assets/Scenes/Main.unity",
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Main Camera\n--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: 1\n",
        Some("5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5"),
    );
    put(
        &root,
        "Assets/Art/barometer.png",
        "pixels",
        Some("22222222222222222222222222222222"),
    );
    root
}

fn assess(
    root: &TempDir,
    io: Option<&dyn BuiltAsSpecifiedIo>,
    runtime: Option<RuntimeSceneEvidence>,
    art_direction: Option<&str>,
) -> BuiltAsSpecifiedReport {
    let opts = AssessOptions {
        walk_budget: None,
        runtime,
        art_direction: art_direction.map(str::to_owned),
    };
    assess_built_as_specified(&root.path(), io, &opts).expect("assess")
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn refusal(r: &BuiltAsSpecifiedReport) -> &str {
    r.refusal.as_deref().expect("a refusal")
}

#[test]
fn a_play_through_that_saw_real_sprites_withdraws_the_refusal() {
    let root = empty_scene_project();
    let cold = assess(&root, None, None, None);
    assert!(refusal(&cold).contains("render NOTHING"));
    let warm = assess(
        &root,
        None,
        Some(RuntimeSceneEvidence {
            world_renderers: 7.0,
            sprite_renderers: 7.0,
            mesh_renderers: 0.0,
            sprites: names(&["barometer_needle", "chart_paper"]),
            meshes: Vec::new(),
            primitive_meshes: 0.0,
            audio_sources: 1.0,
            audio_playing: 1.0,
        }),
        None,
    );
    assert_eq!(warm.refusal, None);
    let text = warm.disclosures.join("\n");
    assert!(text.contains("At runtime (play-through of this sprint): 7 world renderer(s) — 7 sprite, 0 mesh; sprites bound: barometer_needle, chart_paper; 1 audio source(s), 1 playing."), "{text}");
    assert!(text.contains("the play-through saw 7 at runtime binding 2 real sprite/mesh name(s) — the world is instantiated by code. The static refusal is withdrawn"), "{text}");
}

#[test]
fn engine_primitives_at_runtime_do_not_withdraw_the_refusal() {
    let root = empty_scene_project();
    let r = assess(
        &root,
        None,
        Some(RuntimeSceneEvidence {
            world_renderers: 4.0,
            sprite_renderers: 0.0,
            mesh_renderers: 4.0,
            sprites: Vec::new(),
            meshes: names(&["Cube", "Sphere"]),
            primitive_meshes: 4.0,
            audio_sources: 0.0,
            audio_playing: 0.0,
        }),
        None,
    );
    assert!(refusal(&r).contains("render NOTHING"));
    let text = r.disclosures.join("\n");
    assert!(
        text.contains("4 world renderer(s) — 0 sprite, 4 mesh (4 engine primitives)"),
        "{text}"
    );
}

fn spawned_runtime() -> RuntimeSceneEvidence {
    RuntimeSceneEvidence {
        world_renderers: 7.0,
        sprite_renderers: 7.0,
        mesh_renderers: 0.0,
        sprites: names(&["tile_a", "tile_b"]),
        meshes: Vec::new(),
        primitive_meshes: 0.0,
        audio_sources: 0.0,
        audio_playing: 0.0,
    }
}

fn code_spawned_project() -> TempDir {
    let root = empty_scene_project();
    for i in 0..11 {
        put(
            &root,
            &format!("Assets/Art/tile_{i}.png"),
            "pixels",
            Some(&format!("{i:3>32}")),
        );
    }
    root
}

/// `{ ...defaultBuiltAsSpecifiedIo, classifyPng: () => as }`
struct Grade(PngGrade);

impl SceneWiringIo for Grade {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        DefaultBuiltAsSpecifiedIo.list_files(dir, matches)
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        DefaultBuiltAsSpecifiedIo.read_file(path)
    }

    fn exists(&self, path: &str) -> bool {
        DefaultBuiltAsSpecifiedIo.exists(path)
    }
}

impl BuiltAsSpecifiedIo for Grade {
    fn classify_png(&self, _abs_path: &str) -> PngGrade {
        self.0
    }
}

#[test]
fn refuses_placeholder_art_a_play_through_saw_at_runtime() {
    let r = assess(
        &code_spawned_project(),
        Some(&Grade(PngGrade::Placeholder)),
        Some(spawned_runtime()),
        None,
    );
    assert!(
        refusal(&r).contains("placeholder art: 12 of 12 sprite textures"),
        "{}",
        refusal(&r)
    );
    assert!(!refusal(&r).contains("render NOTHING"));
    assert!(
        r.disclosures
            .join("\n")
            .contains("The static refusal is withdrawn")
    );
}

#[test]
fn accepts_real_art_spawned_by_code() {
    let r = assess(
        &code_spawned_project(),
        Some(&Grade(PngGrade::Art)),
        Some(spawned_runtime()),
        None,
    );
    assert_eq!(r.refusal, None);
}

#[test]
fn accepts_flat_art_the_document_asked_for() {
    let r = assess(
        &code_spawned_project(),
        Some(&Grade(PngGrade::Placeholder)),
        Some(spawned_runtime()),
        Some(
            "A minimalist geometric look: solid colour shapes, no gradients, no texture detail anywhere.",
        ),
    );
    assert_eq!(r.refusal, None);
}
