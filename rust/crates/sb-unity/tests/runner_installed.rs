//! `local-model-runner.test.ts`, item 2.15: "installed" means the weights are on disk, and the
//! CMP-13 cases that sit with it.

#![allow(clippy::unwrap_used)]

mod local_common;

use std::cell::RefCell;
use std::rc::Rc;

use local_common::*;
use sb_unity::assets_local::local_model_runner::{
    FETCH_WEIGHTS_SCRIPT, ImageOptions, LocalModelRunner, TXT2IMG_SCRIPT, hf_weights_dir,
    model_weights_present,
};

const UNET: &str = "unet/diffusion_pytorch_model.safetensors";

fn installed(id: &str) -> bool {
    ok_runner().is_model_installed(id)
}

/// The venv and the marker, with no weights.
fn marked(world: &World, id: &str) {
    world.venv();
    put(&world.marker(id), b"2026-09-17\n");
}

#[test]
fn a_complete_install_is_installed() {
    let world = World::new();
    fully_install(&world, "sd15");
    assert!(installed("sd15"));
}

#[test]
fn a_marker_with_no_weights_is_not_an_installation() {
    let world = World::new();
    marked(&world, "sd15");
    assert!(!installed("sd15"));
}

#[test]
fn weights_of_zero_bytes_are_not_an_installation() {
    let world = World::new();
    marked(&world, "sd15");
    weight_file("sd15", &format!("snapshots/rev1/{UNET}"), "");
    assert!(!model_weights_present(&spec("sd15")));
    assert!(!installed("sd15"));
}

#[test]
fn an_interrupted_download_of_a_loaded_file_is_not_an_installation() {
    let world = World::new();
    fully_install(&world, "sdxl");
    let runner = ok_runner();
    weight_file("sdxl", "blobs/abc123.incomplete", "half a tensor");
    assert!(runner.is_model_installed("sdxl"));
    weight_file(
        "sdxl",
        &format!("snapshots/rev1/{UNET}.incomplete"),
        "half a tensor",
    );
    assert!(!runner.is_model_installed("sdxl"));
}

#[test]
fn a_metadata_only_cache_is_not_an_installation() {
    let world = World::new();
    marked(&world, "sd15");
    weight_file(
        "sd15",
        "snapshots/rev1/model_index.json",
        r#"{"_class_name":"StableDiffusionPipeline"}"#,
    );
    weight_file("sd15", "refs/main", "rev1");
    assert!(!installed("sd15"));
    weight_file("sd15", &format!("snapshots/rev1/{UNET}"), "weight-bytes");
    assert!(installed("sd15"));
}

#[test]
fn verifies_the_revision_refs_main_names() {
    let world = World::new();
    marked(&world, "triposr");
    world.repo_source("triposr");
    weight_file("triposr", "snapshots/revA/config.yaml", "cfg");
    weight_file("triposr", "snapshots/revB/model.ckpt", "ckpt");
    weight_file("triposr", "refs/main", "revA");
    assert!(!installed("triposr"));
    weight_file("triposr", "snapshots/revA/model.ckpt", "ckpt");
    assert!(installed("triposr"));
}

#[test]
fn will_not_guess_between_revisions_when_nothing_names_one() {
    let world = World::new();
    marked(&world, "sd15");
    weight_file("sd15", &format!("snapshots/revA/{UNET}"), "weight-bytes");
    weight_file("sd15", &format!("snapshots/revB/{UNET}"), "weight-bytes");
    assert!(!installed("sd15"));
    weight_file("sd15", "refs/main", "revB");
    assert!(installed("sd15"));
}

#[test]
fn deleting_the_weights_after_install_turns_installed_back_to_false() {
    let world = World::new();
    fully_install(&world, "sd15");
    let runner = ok_runner();
    assert!(runner.is_model_installed("sd15"));
    remove_all(&hf_weights_dir(&spec("sd15").weights_ref));
    assert!(!runner.is_model_installed("sd15"));
}

#[test]
fn a_repo_model_needs_the_weight_file_the_driver_loads_by_name() {
    let world = World::new();
    marked(&world, "triposr");
    world.repo_source("triposr");
    weight_file("triposr", "snapshots/rev1/config.yaml", "cfg");
    let runner = ok_runner();
    assert!(!runner.is_model_installed("triposr"));
    weight_file("triposr", "snapshots/rev1/model.ckpt", "ckpt-bytes");
    assert!(runner.is_model_installed("triposr"));
}

#[test]
fn a_repo_model_needs_its_cloned_source_too() {
    let world = World::new();
    fully_install(&world, "triposr");
    let runner = ok_runner();
    assert!(runner.is_model_installed("triposr"));
    remove_all(&world.path("src/triposr"));
    assert!(!runner.is_model_installed("triposr"));
}

#[test]
fn an_empty_marker_file_is_not_an_installation() {
    let world = World::new();
    fully_install(&world, "sd15");
    put(&world.marker("sd15"), b"");
    assert!(!installed("sd15"));
}

#[test]
fn the_venv_is_still_required() {
    let world = World::new();
    fully_install(&world, "sd15");
    remove_all(&world.path("venv"));
    assert!(!installed("sd15"));
}

#[test]
fn install_fetches_the_weights() {
    let _world = World::new();
    let (spawn, calls) = spawn_ok();
    let runner = LocalModelRunner::new(spawn);
    assert!(run(async move { runner.install(spec("sd15"), None).await }).ok);
    let calls = calls.borrow();
    let fetch = calls.iter().find(|c| c.runs("fetch_weights.py"));
    assert!(
        fetch
            .expect("install never fetched the weights")
            .has(&spec("sd15").weights_ref)
    );
}

#[test]
fn a_pinned_weights_revision_is_fetched_drawn_with_and_verified() {
    let world = World::new();
    let rev = "0123456789abcdef0123456789abcdef01234567";
    let mut pinned = spec("sd15");
    pinned.weights_revision = Some(rev.to_owned());
    let flag = format!("--revision={rev}");
    let (spawn, calls) = spawn_ok();
    let mut runner = LocalModelRunner::new(spawn);
    let contours = world.path("contours.png");
    let (seen, expected, drawn) = (calls.clone(), flag.clone(), pinned.clone());
    run(async move {
        runner.install(drawn.clone(), None).await;
        let fetch = seen
            .borrow()
            .iter()
            .find(|c| c.runs("fetch_weights.py"))
            .cloned();
        assert!(fetch.unwrap().has(&expected));
        // Nothing is pinned for an entry that pins nothing.
        seen.borrow_mut().clear();
        runner.install(spec("sd15"), None).await;
        assert!(
            !seen
                .borrow()
                .iter()
                .flat_map(|c| &c.args)
                .any(|a| a.starts_with("--revision"))
        );
        // The draw asks the pipeline for the same revision.
        runner.stand_in(true, false);
        seen.borrow_mut().clear();
        runner
            .text_to_image(
                drawn,
                "a topographic contour map".into(),
                contours,
                ImageOptions::default(),
            )
            .await
            .unwrap();
        assert!(seen.borrow().last().unwrap().has(&expected));
    });
    // And the readiness check verifies that commit's snapshot, not "main"'s.
    marked(&world, "sd15");
    weight_file("sd15", &format!("snapshots/other/{UNET}"), "main-bytes");
    assert!(!model_weights_present(&pinned));
    weight_file("sd15", &format!("snapshots/{rev}/{UNET}"), "pinned-bytes");
    assert!(model_weights_present(&pinned));
}

#[test]
fn the_drivers_take_the_revision_they_are_given() {
    let argument = r#"p.add_argument("--revision", default="")"#;
    assert!(FETCH_WEIGHTS_SCRIPT.contains(argument));
    assert!(FETCH_WEIGHTS_SCRIPT.contains("revision=rev"));
    assert!(TXT2IMG_SCRIPT.contains(argument));
    assert_eq!(
        TXT2IMG_SCRIPT
            .matches("from_pretrained(a.model, revision=rev")
            .count(),
        3
    );
}

#[test]
fn a_repo_model_is_installed_at_its_pinned_commit_and_elsewhere_refused() {
    let world = World::new();
    let spec_ = spec("triposr");
    let commit = spec_.repo_commit.clone().unwrap();
    assert_eq!(commit.chars().count(), 40);
    assert!(commit.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    let head = Rc::new(RefCell::new(commit.clone()));
    let at = head.clone();
    let (spawn, calls) = recording(move |cmd, args| {
        if cmd == "git" && args.iter().any(|a| a == "rev-parse") {
            return said(0, &format!("{}\n", at.borrow()), "");
        }
        if cmd == "git" && args[0] == "init" {
            std::fs::create_dir_all(&args[2]).unwrap();
        }
        said(0, "ok", "")
    });
    let runner = LocalModelRunner::new(spawn.clone());
    let first = spec_.clone();
    run(async move { runner.install(first, None).await });
    let url = spec_.repo_url.clone().unwrap();
    {
        let calls = calls.borrow();
        let git: Vec<&Call> = calls.iter().filter(|c| c.cmd == "git").collect();
        assert!(!git.iter().any(|c| c.has("clone")));
        let fetch = git.iter().find(|c| c.has("fetch")).unwrap();
        for arg in ["--depth", "1", url.as_str(), commit.as_str()] {
            assert!(fetch.has(arg), "{arg}");
        }
        let checkout = git.iter().find(|c| c.has("checkout")).unwrap();
        assert!(checkout.has("--detach") && checkout.has("FETCH_HEAD"));
    }
    // A fetch that landed anywhere else leaves no source tree to be taken as installed.
    remove_all(&world.path("src/triposr"));
    *head.borrow_mut() = "f".repeat(40);
    let runner = LocalModelRunner::new(spawn);
    let refused = run(async move { runner.install(spec_, None).await });
    assert!(!refused.ok);
    assert!(refused.detail.to_string_lossy().contains("not the pinned"));
    assert!(!exists(&world.path("src/triposr")));
}

#[test]
fn a_source_tree_that_is_not_a_finished_checkout_of_the_pin_is_fetched_again() {
    let world = World::new();
    let spec_ = spec("triposr");
    let commit = spec_.repo_commit.clone().unwrap();
    let repo = world.path("src/triposr");
    // What an interrupted pinned fetch leaves: `git init` ran and nothing was checked out.
    put(&format!("{repo}/.git/HEAD"), b"ref: refs/heads/master\n");
    let head: Rc<RefCell<Option<String>>> = Rc::default();
    let git: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
    let (at, log, tree, pin) = (head.clone(), git.clone(), repo.clone(), commit.clone());
    let spawn = answering(move |cmd, args, _| {
        if cmd != "git" {
            return said(0, "ok", "");
        }
        log.borrow_mut().push(args.to_vec());
        if args.iter().any(|a| a == "rev-parse") {
            return match at.borrow().as_ref() {
                None => said(
                    128,
                    "",
                    "fatal: ambiguous argument 'HEAD': unknown revision",
                ),
                Some(head) => said(0, &format!("{head}\n"), ""),
            };
        }
        if args[0] == "init" {
            std::fs::create_dir_all(&args[2]).unwrap();
            *at.borrow_mut() = None;
        }
        if args.iter().any(|a| a == "checkout") {
            std::fs::create_dir_all(join(&tree, "tsr")).unwrap();
            put(&join(&tree, "requirements.txt"), b"numpy\n");
            *at.borrow_mut() = Some(pin.clone());
        }
        said(0, "ok", "")
    });
    let requirements = join(&repo, "requirements.txt");
    run(async move {
        let runner = LocalModelRunner::new(spawn);
        let fetched = |log: &[Vec<String>]| log.iter().any(|a| a.iter().any(|x| x == "fetch"));

        let recovered = runner.install(spec_.clone(), None).await;
        assert!(recovered.ok, "{}", recovered.detail.to_string_lossy());
        assert!(fetched(&git.borrow()));

        // A tree at another commit is replaced too.
        git.borrow_mut().clear();
        *head.borrow_mut() = Some("f".repeat(40));
        let repinned = runner.install(spec_.clone(), None).await;
        assert!(repinned.ok, "{}", repinned.detail.to_string_lossy());
        assert!(fetched(&git.borrow()));
        assert_eq!(head.borrow().as_deref(), Some(commit.as_str()));

        // A finished checkout of the pin is reused as it is.
        git.borrow_mut().clear();
        let reused = runner.install(spec_.clone(), None).await;
        assert!(reused.ok, "{}", reused.detail.to_string_lossy());
        assert!(!fetched(&git.borrow()));
        assert!(!git.borrow().iter().any(|a| a[0] == "init"));

        // A git that never answered measured nothing, so it deletes nothing.
        let silent = LocalModelRunner::new(answering(|cmd, _, _| {
            if cmd == "git" {
                said(-1, "", "spawn git ENOENT")
            } else {
                said(0, "ok", "")
            }
        }));
        let silent = silent.install(spec_, None).await;
        assert!(!silent.ok);
        assert!(silent.detail.to_string_lossy().contains("spawn git ENOENT"));
        assert!(exists(&requirements));
    });
}

#[test]
fn a_failed_weights_download_is_a_failure_not_a_marker() {
    let world = World::new();
    let runner = LocalModelRunner::new(answering(|_, args, _| {
        if args.iter().any(|a| a.ends_with("fetch_weights.py")) {
            said(1, "", "OSError: connection reset")
        } else {
            said(0, "ok", "")
        }
    }));
    let result = run(async move { runner.install(spec("sd15"), None).await });
    assert!(!result.ok);
    assert!(
        result
            .detail
            .to_string_lossy()
            .to_lowercase()
            .contains("weights")
    );
    assert!(!exists(&world.marker("sd15")));
}
