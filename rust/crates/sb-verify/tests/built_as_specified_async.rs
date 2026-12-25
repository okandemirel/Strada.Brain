//! `agents/autonomy/built-as-specified-async.test.ts`: the async entry point gives exactly the
//! report the synchronous one gives.

#![allow(clippy::unwrap_used)]

mod built_common;

use std::cell::Cell;
use std::rc::Rc;

use built_common::*;
use sb_replay::TempDir;
use sb_verify::agents::autonomy::built_as_specified::*;

fn g(n: u32) -> String {
    format!("{n:032x}")
}

/// A project with a shipped scene, bound and unbound art, clips and scripts.
fn game_project() -> TempDir {
    let root = bare();
    write(
        &root,
        "ProjectSettings/EditorBuildSettings.asset",
        format!(
            "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Entry.unity\n    guid: {}\n",
            g(1)
        ),
    );
    put(
        &root,
        "Assets/Scenes/Entry.unity",
        format!(
            "{HEADER}--- !u!1 &1\nGameObject:\n  m_Name: Root\n\
--- !u!1001 &1001\nPrefabInstance:\n  m_SourcePrefab: {{fileID: 100100000, guid: {}, type: 3}}\n\
--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: 1\n",
            g(10)
        ),
        &g(2),
    );
    put(
        &root,
        "Assets/Prefabs/Signpost.prefab",
        format!(
            "{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Signpost\n\
--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Sprite: {{fileID: 21300000, guid: {}, type: 3}}\n",
            g(20)
        ),
        &g(10),
    );
    put(
        &root,
        "Assets/Prefabs/Unused.prefab",
        format!("{HEADER}--- !u!1 &7\nGameObject:\n  m_Name: Unused\n"),
        &g(11),
    );
    put(
        &root,
        "Assets/Art/Signpost.png",
        png(16, 16, "noise"),
        &g(20),
    );
    put(
        &root,
        "Assets/Art/Placeholder.png",
        png(32, 32, "flat"),
        &g(21),
    );
    put(&root, "Assets/Art/Broken.png", "not a png", &g(22));
    put(&root, "Assets/Audio/a.wav", wav(0.2, 1), &g(30));
    put(&root, "Assets/Audio/b.wav", wav(0.2, 1), &g(31));
    put(
        &root,
        "Assets/Scripts/Spawner.cs",
        "class S { void A() { GameObject.CreatePrimitive(PrimitiveType.Cube); } }",
        &g(40),
    );
    put(
        &root,
        "Assets/Tests/Probe.cs",
        "class T { void A() { GameObject.CreatePrimitive(PrimitiveType.Cube); } }",
        &g(41),
    );
    for d in 0..20 {
        for f in 0..15 {
            put(
                &root,
                &format!("Assets/Pack/D{d}/tex{f}.mat"),
                "Material: {}\n",
                &g(1000 + d * 100 + f),
            );
        }
    }
    root
}

fn assess_async(root: &TempDir, opts: AssessOptions) -> BuiltAsSpecifiedReport {
    let path = root.path();
    sb_rt::run(async move { assess_built_as_specified_async(path, opts).await.unwrap() }).unwrap()
}

#[test]
fn gives_the_report_the_synchronous_measurement_gives() {
    let root = game_project();
    let sync = assess(&root);
    assert!(sync.measured);
    assert_eq!(sync.art_inventory.audio, 2);
    assert_eq!(sync.art_inventory.duplicate_audio, 1);
    assert_eq!(sync.art_inventory.sprites, 3);
    assert_eq!(sync.art_inventory.placeholder_sprites, 1);
    assert_eq!(sync.primitive_scripts, ["Assets/Scripts/Spawner.cs"]);
    assert_eq!(sync.unbound_prefabs, ["Assets/Prefabs/Unused.prefab"]);
    assert_eq!(assess_async(&root, AssessOptions::default()), sync);
}

#[test]
fn gives_the_same_truncation_disclosures_under_a_small_walk_budget() {
    let root = game_project();
    let sync = assess_with(&root, &budget(25));
    assert!(
        sync.incomplete
            .iter()
            .any(|line| line.contains("maximum of 25 files"))
    );
    assert_eq!(assess_async(&root, budget(25)), sync);
}

#[test]
fn reports_a_missing_assets_folder_like_the_synchronous_call() {
    let root = bare();
    assert_eq!(assess_async(&root, AssessOptions::default()), assess(&root));
}

#[test]
fn serves_the_event_loop_while_it_walks_and_reads() {
    let root = game_project();
    let path = root.path();
    let ticks = sb_rt::run(async move {
        let ticks = Rc::new(Cell::new(0_u32));
        let running = Rc::new(Cell::new(true));
        let (counted, going) = (ticks.clone(), running.clone());
        let _beat = sb_rt::start(async move {
            loop {
                sb_rt::set_immediate().await;
                if !going.get() {
                    break;
                }
                counted.set(counted.get() + 1);
            }
        });
        assess_built_as_specified_async(path, AssessOptions::default())
            .await
            .unwrap();
        running.set(false);
        ticks.get()
    })
    .unwrap();
    assert!(ticks > 20, "{ticks} ticks");
}
