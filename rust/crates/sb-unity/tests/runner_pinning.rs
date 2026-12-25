//! `local-model-runner.test.ts`: weights are pinned to the commit the first download was served
//! (CMP-13, trust on first use).

#![allow(clippy::unwrap_used)]

mod local_common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use local_common::*;
use sb_js::json::{self, Value};
use sb_unity::assets_local::local_model_runner::{
    FETCH_WEIGHTS_SCRIPT, ImageOptions, LocalModelRunner, Progress, SpawnImpl, hf_weights_dir,
    model_weights_present, served_weights_revision,
};
use sb_unity::assets_local::model_catalog::LocalModelSpec;

const UNET: &str = "unet/diffusion_pytorch_model.safetensors";

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 40).collect()
}

/// A stand-in for python and the hub: `venv` creates the interpreter, and fetch_weights.py lays
/// the snapshot of the revision it was asked for (or of whatever "main" is) into the cache.
#[derive(Clone)]
struct Hub {
    spawn: SpawnImpl,
    calls: Calls,
    main: Rc<RefCell<String>>,
    honour_revision: Rc<Cell<bool>>,
}

impl Hub {
    fn new() -> Hub {
        let main = Rc::new(RefCell::new(sha('a')));
        let honour_revision = Rc::new(Cell::new(true));
        let (head, honour) = (main.clone(), honour_revision.clone());
        let (spawn, calls) = recording(move |_, args| {
            if args.iter().any(|a| a == "venv") {
                let venv = after(args, "venv").unwrap();
                put(&join(venv, "bin/python3"), b"#!/bin/sh\n");
            }
            if args.iter().any(|a| a.ends_with("fetch_weights.py")) {
                let repo = hf_weights_dir(after(args, "--model").unwrap());
                let asked = args.iter().find_map(|a| a.strip_prefix("--revision="));
                let served = match asked {
                    Some(asked) if honour.get() => asked.to_owned(),
                    _ => head.borrow().clone(),
                };
                let snapshot = format!("{repo}/snapshots/{served}");
                put(
                    &join(&snapshot, UNET),
                    format!("weights@{served}").as_bytes(),
                );
                if asked.is_none() {
                    put(&join(&repo, "refs/main"), served.as_bytes());
                }
                return said(0, &format!("FETCHED {snapshot}\nREVISION {served}\n"), "");
            }
            said(0, "ok", "")
        });
        Hub {
            spawn,
            calls,
            main,
            honour_revision,
        }
    }

    fn set_main(&self, to: &str) {
        to.clone_into(&mut self.main.borrow_mut());
    }

    fn runner(&self) -> LocalModelRunner {
        LocalModelRunner::new(self.spawn.clone())
    }

    fn last(&self, script: &str) -> Option<Call> {
        self.calls
            .borrow()
            .iter()
            .rfind(|c| c.runs(script))
            .cloned()
    }

    /// A draw's args (the stand-in draws nothing, so only the arguments matter).
    async fn draw_args(
        &self,
        world: &World,
        runner: &LocalModelRunner,
        spec: LocalModelSpec,
    ) -> Call {
        self.calls.borrow_mut().clear();
        runner
            .text_to_image(
                spec,
                "a topographic contour map".into(),
                world.path("contours.png"),
                ImageOptions::default(),
            )
            .await
            .unwrap();
        self.last("txt2img.py").unwrap()
    }
}

/// `models.lock.json`: the version and, for one model, its weights repo and revision.
fn lock(world: &World, id: &str) -> (f64, String, String) {
    let file = json::parse(&text(&world.lock_path())).unwrap();
    let Some(Value::Number(version)) = file.get("version") else {
        panic!("no version");
    };
    let pin = file.get("models").and_then(|m| m.get(id)).unwrap();
    let field = |name: &str| pin.get(name).unwrap().as_str().unwrap().to_string_lossy();
    (*version, field("weightsRef"), field("revision"))
}

fn revision_of(world: &World, id: &str) -> String {
    lock(world, id).2
}

fn listening() -> (Progress, Rc<RefCell<Vec<String>>>) {
    let lines: Rc<RefCell<Vec<String>>> = Rc::default();
    let heard = lines.clone();
    let progress: Progress = Some(Rc::new(move |line: &str| {
        heard.borrow_mut().push(line.to_owned());
    }));
    (progress, lines)
}

fn starting(lines: &Rc<RefCell<Vec<String>>>, with: &str) -> usize {
    lines
        .borrow()
        .iter()
        .filter(|l| l.starts_with(with))
        .count()
}

#[test]
fn the_first_install_records_the_commit_served_and_says_so_once() {
    let world = World::new();
    run(async move {
        let hub = Hub::new();
        let runner = hub.runner();
        let (progress, lines) = listening();
        let result = runner.install(spec("sd15"), progress).await;
        assert!(result.ok, "{}", result.detail.to_string_lossy());
        let fetch = hub.last("fetch_weights.py").unwrap();
        assert!(!fetch.args.iter().any(|a| a.starts_with("--revision")));
        assert_eq!(
            lock(&world, "sd15"),
            (1.0, spec("sd15").weights_ref, sha('a'))
        );
        assert_eq!(starting(&lines, "pinned sd15"), 1);
        assert!(runner.is_model_installed("sd15"));
    });
}

#[test]
fn a_second_install_fetches_the_pinned_commit_not_the_moved_main() {
    let world = World::new();
    run(async move {
        let hub = Hub::new();
        let runner = hub.runner();
        let (progress, lines) = listening();
        runner.install(spec("sd15"), progress.clone()).await;
        hub.set_main(&sha('b'));
        let again = runner.install(spec("sd15"), progress).await;
        assert!(again.ok, "{}", again.detail.to_string_lossy());
        let flag = format!("--revision={}", sha('a'));
        assert!(hub.last("fetch_weights.py").unwrap().has(&flag));
        assert_eq!(revision_of(&world, "sd15"), sha('a'));
        assert_eq!(starting(&lines, "pinned "), 1);
        assert!(
            hub.draw_args(&world, &runner, spec("sd15"))
                .await
                .has(&flag)
        );
    });
}

#[test]
fn a_pinned_snapshot_that_went_missing_is_fetched_again_at_the_pin() {
    let world = World::new();
    run(async move {
        let hub = Hub::new();
        let runner = hub.runner();
        runner.install(spec("sd15"), None).await;
        hub.set_main(&sha('b'));
        let cache = hf_weights_dir(&spec("sd15").weights_ref);
        put(
            &format!("{cache}/snapshots/{}/{UNET}", sha('b')),
            b"weights@main",
        );
        put(&format!("{cache}/refs/main"), sha('b').as_bytes());
        remove_all(&format!("{cache}/snapshots/{}", sha('a')));
        assert!(!runner.is_model_installed("sd15"));
        let repaired = runner.install(spec("sd15"), None).await;
        assert!(repaired.ok, "{}", repaired.detail.to_string_lossy());
        let flag = format!("--revision={}", sha('a'));
        assert!(hub.last("fetch_weights.py").unwrap().has(&flag));
        assert!(runner.is_model_installed("sd15"));
        assert_eq!(revision_of(&world, "sd15"), sha('a'));
    });
}

#[test]
fn a_catalog_revision_wins_over_the_recorded_pin_and_does_not_rewrite_it() {
    let world = World::new();
    run(async move {
        let hub = Hub::new();
        let mut runner = hub.runner();
        runner.install(spec("sd15"), None).await;
        let mut pinned = spec("sd15");
        pinned.weights_revision = Some(sha('c'));
        let result = runner.install(pinned.clone(), None).await;
        assert!(result.ok, "{}", result.detail.to_string_lossy());
        let fetch = hub.last("fetch_weights.py").unwrap();
        assert!(fetch.has(&format!("--revision={}", sha('c'))));
        assert!(!fetch.has(&format!("--revision={}", sha('a'))));
        assert_eq!(revision_of(&world, "sd15"), sha('a'));
        assert!(model_weights_present(&pinned));
        runner.stand_in(true, false);
        let drawn = hub.draw_args(&world, &runner, pinned).await;
        assert!(drawn.has(&format!("--revision={}", sha('c'))));
    });
}

#[test]
fn the_pin_survives_a_restart() {
    let world = World::new();
    let root = world.root().to_owned();
    run(async move { Hub::new().runner().install(spec("sd15"), None).await });
    // A new process: a new thread has none of what the runner keeps in memory.
    let restarted = std::thread::spawn(move || {
        environment(&root, &world.home.0, &[]);
        run(async move {
            let hub = Hub::new();
            hub.set_main(&sha('b'));
            let runner = hub.runner();
            assert!(runner.is_model_installed("sd15"));
            let flag = format!("--revision={}", sha('a'));
            let drawn = runner.text_to_image(
                spec("sd15"),
                "a topographic contour map".into(),
                world.path("contours.png"),
                ImageOptions::default(),
            );
            drawn.await.unwrap();
            assert!(hub.last("txt2img.py").unwrap().has(&flag));
            runner.install(spec("sd15"), None).await;
            assert!(hub.last("fetch_weights.py").unwrap().has(&flag));
            assert_eq!(revision_of(&world, "sd15"), sha('a'));
        });
    });
    restarted.join().unwrap();
}

#[test]
fn a_hub_that_serves_another_commit_than_the_pin_fails_the_install() {
    let world = World::new();
    run(async move {
        let hub = Hub::new();
        let runner = hub.runner();
        runner.install(spec("sd15"), None).await;
        std::fs::remove_file(world.marker("sd15")).unwrap();
        hub.set_main(&sha('b'));
        hub.honour_revision.set(false);
        let result = runner.install(spec("sd15"), None).await;
        assert!(!result.ok);
        assert!(result.detail.to_string_lossy().contains("not the pinned"));
        assert!(!exists(&world.marker("sd15")));
        assert_eq!(revision_of(&world, "sd15"), sha('a'));
    });
}

#[test]
fn an_unreadable_lock_stops_the_fetch_and_is_left_alone() {
    let world = World::new();
    run(async move {
        let hub = Hub::new();
        put(&world.lock_path(), b"{ not json");
        let result = hub.runner().install(spec("sd15"), None).await;
        assert!(!result.ok);
        assert!(result.detail.to_string_lossy().contains("models.lock.json"));
        assert!(hub.last("fetch_weights.py").is_none());
        assert_eq!(text(&world.lock_path()), "{ not json");
        assert!(!exists(&world.marker("sd15")));
    });
}

#[test]
fn a_pin_recorded_for_another_weights_repo_does_not_apply() {
    let world = World::new();
    run(async move {
        let hub = Hub::new();
        let other = format!(
            r#"{{"version":1,"models":{{"sd15":{{"weightsRef":"someone/else","revision":"{}","recordedAt":"x"}}}}}}"#,
            sha('c')
        );
        put(&world.lock_path(), other.as_bytes());
        let result = hub.runner().install(spec("sd15"), None).await;
        assert!(result.ok, "{}", result.detail.to_string_lossy());
        let fetch = hub.last("fetch_weights.py").unwrap();
        assert!(!fetch.args.iter().any(|a| a.starts_with("--revision")));
        let (_, weights_ref, revision) = lock(&world, "sd15");
        assert_eq!(
            (weights_ref, revision),
            (spec("sd15").weights_ref, sha('a'))
        );
    });
}

#[test]
fn a_mesh_lift_loads_the_pinned_snapshot_and_never_the_repo_id() {
    let world = World::new();
    let spec_ = spec("triposr");
    let pin = format!(
        r#"{{"version":1,"models":{{"triposr":{{"weightsRef":"{}","revision":"{}","recordedAt":"x"}}}}}}"#,
        spec_.weights_ref,
        sha('a')
    );
    put(&world.lock_path(), pin.as_bytes());
    let snapshot = format!(
        "{}/snapshots/{}",
        hf_weights_dir(&spec_.weights_ref),
        sha('a')
    );
    for name in weight_files(&spec_) {
        put(&join(&snapshot, &name), b"bytes");
    }
    let (spawn, calls) = recording(|_, args| {
        put(
            after(args, "--out").unwrap(),
            b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
        );
        said(0, "", "")
    });
    let mut runner = LocalModelRunner::new(spawn);
    runner.stand_in(true, false);
    run(async move {
        let lift =
            |out: &str| runner.image_to_mesh(spec_.clone(), world.path("in.png"), world.path(out));
        assert!(lift("Hero.obj").await.unwrap().ok);
        assert_eq!(
            after(&calls.borrow()[0].args, "--weights"),
            Some(snapshot.as_str())
        );
        remove_all(&snapshot);
        assert!(!lift("Hero2.obj").await.unwrap().ok);
        assert_eq!(calls.borrow().len(), 1);
    });
}

#[test]
fn the_driver_reports_the_served_commit_and_several_commits_are_refused() {
    assert!(FETCH_WEIGHTS_SCRIPT.contains(r#"print("REVISION", commit, flush=True)"#));
    let (a, b) = (sha('a'), sha('b'));
    assert_eq!(
        served_weights_revision(&format!("FETCHED /x\nREVISION {a}\nREVISION {a}\n")),
        Ok(Some(a.clone()))
    );
    assert_eq!(served_weights_revision("FETCHED /x\n"), Ok(None));
    assert!(served_weights_revision(&format!("REVISION {a}\nREVISION {b}\n")).is_err());
}
