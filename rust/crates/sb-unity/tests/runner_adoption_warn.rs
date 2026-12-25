//! `local-model-runner.test.ts`: the adoption warnings. Alone in its binary: the logger and its
//! ring buffer are the process's.

#![allow(clippy::unwrap_used)]

mod local_common;

use local_common::*;
use sb_unity::assets_local::local_model_runner::{adopt_downloaded_weights, hf_weights_dir};
use sb_unity::assets_local::model_catalog::LOCAL_MODEL_CATALOG;

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 40).collect()
}

#[test]
fn leaves_ambiguous_and_incomplete_caches_unpinned_and_says_so_once_per_model() {
    let world = World::new();
    let logs = Dir::new("lmr-logs");
    sb_log::create_logger("warn", &logs.path("log.txt")).unwrap();
    let unet = "unet/diffusion_pytorch_model.safetensors";
    let file = |id: &str, rel: String, body: &str| weight_file(id, &rel, body);
    // Two complete, nothing names one.
    file(
        "sd15",
        format!("snapshots/{}/{unet}", sha('a')),
        "weight-bytes",
    );
    file(
        "sd15",
        format!("snapshots/{}/{unet}", sha('b')),
        "weight-bytes",
    );
    // Died before the weights.
    file(
        "sdxl",
        format!("snapshots/{}/model_index.json", sha('a')),
        "{}",
    );
    file("sdxl", "refs/main".to_owned(), &sha('a'));
    // Complete, but not named by a commit.
    file(
        "flux-schnell",
        format!("snapshots/rev1/{unet}"),
        "weight-bytes",
    );
    // An empty checkpoint.
    file(
        "triposr",
        format!("snapshots/{}/config.yaml", sha('a')),
        "cfg",
    );
    file("triposr", format!("snapshots/{}/model.ckpt", sha('a')), "");
    file("triposr", "refs/main".to_owned(), &sha('a'));
    assert!(exists(&hf_weights_dir(&spec("sd15").weights_ref)));
    world.venv();
    for spec in LOCAL_MODEL_CATALOG.iter() {
        put(&world.marker(&spec.id), b"2026-09-01\n");
        if spec.install_method.as_deref() == Some("repo") {
            world.repo_source(&spec.id);
        }
    }
    let runner = ok_runner();
    for _ in 0..3 {
        for spec in LOCAL_MODEL_CATALOG.iter() {
            let _ = runner.is_model_installed(&spec.id);
        }
    }
    assert!(!exists(&world.lock_path()));
    let warned: Vec<String> = sb_log::get_log_ring_buffer()
        .iter()
        .filter(|e| e.level.name() == "warn")
        .map(|e| e.message.to_string_lossy())
        .collect();
    for id in ["sd15", "sdxl", "flux-schnell", "triposr"] {
        let about = format!(" {id} weights stay unpinned");
        assert_eq!(
            warned.iter().filter(|m| m.contains(&about)).count(),
            1,
            "{id}: {warned:?}"
        );
    }
    let outcomes: Vec<(String, &str)> = adopt_downloaded_weights(&LOCAL_MODEL_CATALOG)
        .into_iter()
        .map(|a| (a.model_id, a.outcome.as_str()))
        .collect();
    let expected = [
        ("triposr", "incomplete"),
        ("sd15", "ambiguous"),
        ("sdxl", "incomplete"),
        ("flux-schnell", "ambiguous"),
    ];
    assert_eq!(outcomes, expected.map(|(id, o)| (id.to_owned(), o)));
    assert!(!exists(&world.lock_path()));
}
