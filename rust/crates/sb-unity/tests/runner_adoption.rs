//! `local-model-runner.test.ts`: weights cached before the lock existed are pinned from disk,
//! offline (CMP-13 follow-up). The one case that reads the warnings is in
//! `runner_adoption_warn.rs`, which has the process's logger to itself.

#![allow(clippy::unwrap_used)]

mod local_common;

use local_common::*;
use sb_js::json::{self, Value};
use sb_unity::assets_local::local_model_runner::{
    AdoptionOutcome, ImageOptions, LocalModelRunner, adopt_downloaded_weights,
    model_weights_present,
};
use sb_unity::assets_local::model_catalog::LOCAL_MODEL_CATALOG;

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 40).collect()
}

/// One file in a model's HF cache.
fn cached(id: &str, rel: &str, body: &str) {
    weight_file(id, rel, body);
}

/// A complete snapshot at `sha`.
fn snapshot(id: &str, sha: &str) {
    for f in weight_files(&spec(id)) {
        cached(id, &format!("snapshots/{sha}/{f}"), "weight-bytes");
    }
}

/// The rest of an install made before the lock.
fn installed_before(world: &World, id: &str) {
    world.venv();
    put(&world.marker(id), b"2026-09-01\n");
    if spec(id).install_method.as_deref() == Some("repo") {
        world.repo_source(id);
    }
}

/// A field of one model's pin in `models.lock.json`.
fn pinned(world: &World, id: &str, name: &str) -> String {
    let file = json::parse(&text(&world.lock_path())).unwrap();
    assert!(matches!(file.get("version"), Some(Value::Number(n)) if *n == 1.0));
    let pin = file.get("models").and_then(|m| m.get(id)).unwrap();
    pin.get(name).unwrap().as_str().unwrap().to_string_lossy()
}

fn last(calls: &Calls, script: &str) -> Option<Call> {
    calls.borrow().iter().rfind(|c| c.runs(script)).cloned()
}

fn draw_options() -> ImageOptions {
    ImageOptions::default()
}

#[test]
fn an_install_from_before_the_lock_is_pinned_to_what_refs_main_names() {
    let world = World::new();
    installed_before(&world, "sd15");
    snapshot("sd15", &sha('a'));
    snapshot("sd15", &sha('b')); // an older complete download: refs/main decides
    cached("sd15", "refs/main", &format!("{}\r\n", sha('a')));
    let (spawn, calls) = spawn_ok();
    let runner = LocalModelRunner::new(spawn);
    assert!(runner.is_model_installed("sd15"));
    assert!(
        exists(&world.lock_path()),
        "nothing pinned the weights already on disk"
    );
    assert_eq!(
        pinned(&world, "sd15", "weightsRef"),
        spec("sd15").weights_ref
    );
    assert_eq!(pinned(&world, "sd15", "revision"), sha('a'));
    assert_eq!(pinned(&world, "sd15", "origin"), "disk");
    let flag = format!("--revision={}", sha('a'));
    let contours = world.path("contours.png");
    run(async move {
        runner
            .text_to_image(
                spec("sd15"),
                "a topographic contour map".into(),
                contours,
                draw_options(),
            )
            .await
            .unwrap();
        assert!(last(&calls, "txt2img.py").unwrap().has(&flag));
        // The next install asks the hub for that commit.
        runner.install(spec("sd15"), None).await;
        assert!(last(&calls, "fetch_weights.py").unwrap().has(&flag));
    });
    assert_eq!(pinned(&world, "sd15", "revision"), sha('a'));
}

#[test]
fn with_no_usable_refs_main_the_one_complete_snapshot_is_pinned() {
    let world = World::new();
    installed_before(&world, "triposr");
    snapshot("triposr", &sha('b'));
    cached(
        "triposr",
        &format!("snapshots/{}/config.yaml", sha('a')),
        "cfg",
    );
    cached("triposr", "refs/main", "not-a-commit");
    snapshot("sd15", &sha('a'));
    cached(
        "sd15",
        &format!("snapshots/{}/model_index.json", sha('b')),
        "{}",
    );
    assert!(ok_runner().is_model_installed("triposr"));
    for (id, revision) in [("triposr", sha('b')), ("sd15", sha('a'))] {
        assert_eq!(pinned(&world, id, "revision"), revision);
        assert_eq!(pinned(&world, id, "origin"), "disk");
    }
}

#[test]
fn never_overwrites_an_existing_pin() {
    let world = World::new();
    // A pin for another repo (sdxl) is the next download's to replace, not adoption's.
    let original = format!(
        "{{\n  \"version\": 1,\n  \"models\": {{\n    \"sd15\": {{\n      \"weightsRef\": \
         \"{}\",\n      \"revision\": \"{}\",\n      \"recordedAt\": \"2026-09-26\"\n    }},\n    \
         \"sdxl\": {{\n      \"weightsRef\": \"someone/else\",\n      \"revision\": \"{}\",\n      \
         \"recordedAt\": \"2026-09-26\"\n    }}\n  }}\n}}\n",
        spec("sd15").weights_ref,
        sha('b'),
        sha('c'),
    );
    put(&world.lock_path(), original.as_bytes());
    for id in ["sd15", "sdxl"] {
        snapshot(id, &sha('a'));
        cached(id, "refs/main", &sha('a'));
    }
    let runner = ok_runner();
    for spec in LOCAL_MODEL_CATALOG.iter() {
        let _ = runner.is_model_installed(&spec.id);
    }
    assert_eq!(text(&world.lock_path()), original);
    let outcomes: Vec<AdoptionOutcome> = adopt_downloaded_weights(&LOCAL_MODEL_CATALOG)
        .into_iter()
        .filter(|a| a.model_id == "sd15" || a.model_id == "sdxl")
        .map(|a| a.outcome)
        .collect();
    assert_eq!(outcomes, [AdoptionOutcome::AlreadyPinned; 2]);
    assert_eq!(text(&world.lock_path()), original);
}

#[test]
fn makes_no_network_call_and_no_subprocess() {
    let world = World::new();
    installed_before(&world, "sd15");
    snapshot("sd15", &sha('a'));
    cached("sd15", "refs/main", &sha('a'));
    snapshot("triposr", &sha('b'));
    let (spawn, calls) = spawn_ok();
    let runner = LocalModelRunner::new(spawn);
    for spec in LOCAL_MODEL_CATALOG.iter() {
        let _ = runner.is_model_installed(&spec.id);
    }
    assert_eq!(pinned(&world, "sd15", "revision"), sha('a'));
    assert_eq!(pinned(&world, "triposr", "revision"), sha('b'));
    assert!(calls.borrow().is_empty());
}

#[test]
fn a_throwaway_root_used_first_does_not_use_up_adoption() {
    let world = World::new();
    {
        let throwaway = Dir::new("lmr-adopt-probe");
        environment(&throwaway.0, &world.home.0, &[]);
        assert!(!ok_runner().is_model_installed("sd15"));
        environment(world.root(), &world.home.0, &[]);
    }
    installed_before(&world, "sd15");
    snapshot("sd15", &sha('a'));
    cached("sd15", "refs/main", &sha('a'));
    assert!(ok_runner().is_model_installed("sd15"));
    assert_eq!(pinned(&world, "sd15", "revision"), sha('a'));
}

#[test]
fn an_unreadable_lock_stays_the_error_it_was_and_is_never_written() {
    let world = World::new();
    put(&world.lock_path(), b"{ not json");
    installed_before(&world, "sd15");
    snapshot("sd15", &sha('a'));
    cached("sd15", "refs/main", &sha('a'));
    let (spawn, calls) = spawn_ok();
    let runner = LocalModelRunner::new(spawn);
    assert!(!runner.is_model_installed("sd15"));
    let seen = calls.clone();
    let install = run(async move { runner.install(spec("sd15"), None).await });
    assert!(!install.ok);
    assert!(
        install
            .detail
            .to_string_lossy()
            .contains("models.lock.json")
    );
    assert!(last(&seen, "fetch_weights.py").is_none());
    assert!(
        adopt_downloaded_weights(&LOCAL_MODEL_CATALOG)
            .iter()
            .all(|a| a.outcome == AdoptionOutcome::LockUnreadable)
    );
    assert_eq!(text(&world.lock_path()), "{ not json");
    let locks: Vec<String> = names(world.root())
        .into_iter()
        .filter(|f| f.starts_with("models.lock.json"))
        .collect();
    assert_eq!(locks, ["models.lock.json"]);
}

#[test]
fn an_explicit_catalog_revision_wins_and_nothing_is_adopted_for_it() {
    let world = World::new();
    snapshot("sd15", &sha('a'));
    cached("sd15", "refs/main", &sha('a'));
    let mut catalog_pinned = spec("sd15");
    catalog_pinned.weights_revision = Some(sha('c'));
    let adopted = adopt_downloaded_weights(std::slice::from_ref(&catalog_pinned));
    assert_eq!(adopted.len(), 1);
    assert_eq!(adopted[0].model_id, "sd15");
    assert_eq!(adopted[0].outcome, AdoptionOutcome::CatalogRevision);
    assert_eq!((&adopted[0].revision, &adopted[0].detail), (&None, &None));
    assert!(!exists(&world.lock_path()));
    let (spawn, calls) = spawn_ok();
    let mut runner = LocalModelRunner::new(spawn);
    assert!(!model_weights_present(&catalog_pinned));
    runner.stand_in(true, false);
    let contours = world.path("contours.png");
    run(async move {
        runner
            .text_to_image(
                catalog_pinned,
                "a topographic contour map".into(),
                contours,
                draw_options(),
            )
            .await
    })
    .unwrap();
    let drawn = last(&calls, "txt2img.py").unwrap();
    assert!(drawn.has(&format!("--revision={}", sha('c'))));
    assert!(!drawn.has(&format!("--revision={}", sha('a'))));
}
