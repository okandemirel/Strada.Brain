//! `local-model-runner.test.ts`: background removal is installed, or repaired, or refused by
//! name (audit A3 / D55).

#![allow(clippy::unwrap_used)]

mod local_common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use local_common::*;
use sb_js::json;
use sb_rt::Task;
use sb_unity::assets_local::local_model_runner::{
    BatchJob, ImageOptions, LocalModelRunner, Outcome, RMBG_IMPORT_PROBE, RMBG_REPAIR_TIMEOUT_MS,
    SpawnImpl,
};
use sb_unity::assets_local::model_catalog::{LOCAL_MODEL_CATALOG, LocalModelKind};

/// An existing complete install, but no `.rmbg-ready`.
fn existing_install(world: &World) {
    fully_install(world, "sd15");
    put(&world.path("venv/bin/python3"), b"");
}

fn is_probe(args: &[String]) -> bool {
    args.len() > 1 && args[0] == "-c" && args[1] == RMBG_IMPORT_PROBE
}

fn is_pip(args: &[String]) -> bool {
    ["pip", "install", "rembg", "onnxruntime"]
        .iter()
        .all(|word| args.iter().any(|a| a == word))
}

fn is_inference(args: &[String]) -> bool {
    args.first().is_some_and(|a| a.ends_with("txt2img.py"))
}

/// What the stood-in driver draws: `--out`, and every job of `--jobs`.
fn draw_files(args: &[String]) {
    if let Some(out) = after(args, "--out") {
        put(out, b"png");
    }
    if let Some(manifest) = after(args, "--jobs") {
        for job in json::parse(&text(manifest)).unwrap().as_array().unwrap() {
            put(
                &job.get("out").unwrap().as_str().unwrap().to_string_lossy(),
                b"png",
            );
        }
    }
}

type Seq = Rc<RefCell<Vec<String>>>;

/// A venv where the import fails until pip "installs" it (or never, when not `repairable`).
fn scripted_venv(repairable: bool) -> (SpawnImpl, Seq) {
    let seq: Seq = Rc::default();
    let log = seq.clone();
    let installed = Cell::new(false);
    let spawn = answering(move |_, args, _| {
        if is_probe(args) {
            log.borrow_mut().push("probe".to_owned());
            return if installed.get() {
                said(0, "", "")
            } else {
                said(1, "", "ModuleNotFoundError: No module named 'rembg'")
            };
        }
        if is_pip(args) {
            log.borrow_mut().push("pip".to_owned());
            installed.set(repairable);
            return if repairable {
                said(0, "", "")
            } else {
                said(
                    1,
                    "",
                    "ERROR: No matching distribution found for onnxruntime",
                )
            };
        }
        if is_inference(args) {
            log.borrow_mut().push("infer".to_owned());
            draw_files(args);
            return said(0, "WROTE", "");
        }
        log.borrow_mut().push(format!("other:{}", args.join(" ")));
        said(0, "", "")
    });
    (spawn, seq)
}

fn options(remove: bool) -> ImageOptions {
    ImageOptions {
        remove_background: Some(remove),
        ..ImageOptions::default()
    }
}

/// `await runner.textToImage(spec, "a hero", hero.png, { removeBackground: true })`.
async fn hero(runner: LocalModelRunner, out: String) -> Outcome {
    runner
        .text_to_image(spec("sd15"), "a hero".into(), out, options(true))
        .await
        .unwrap()
}

async fn install(runner: LocalModelRunner) {
    runner.install(spec("sd15"), None).await;
}

/// A rebuilt venv: a different interpreter.
fn rebuild_venv(world: &World) {
    let python = world.path("venv/bin/python3");
    std::fs::remove_file(&python).unwrap();
    put(&python, b"rebuilt");
    touch(&python, later(5));
}

fn job(world: &World, name: &str) -> BatchJob {
    BatchJob {
        prompt: name.into(),
        out: world.path(&format!("{name}.png")),
        negative: None,
        seed: None,
    }
}

#[test]
fn every_text_to_image_install_carries_rembg_and_onnxruntime() {
    let _world = World::new();
    for spec in LOCAL_MODEL_CATALOG
        .iter()
        .filter(|m| m.kind == LocalModelKind::TextToImage)
    {
        for package in ["rembg", "onnxruntime"] {
            assert!(
                spec.pip_packages.iter().any(|p| p == package),
                "{}",
                spec.id
            );
        }
    }
    let (spawn, calls) = spawn_ok();
    run(install(LocalModelRunner::new(spawn)));
    let calls = calls.borrow();
    let pip = calls
        .iter()
        .find(|c| c.has("install") && c.has("torch"))
        .unwrap();
    assert!(pip.has("rembg"));
    assert!(pip.has("onnxruntime"));
}

#[test]
fn an_existing_install_without_rembg_is_repaired_before_the_first_draw() {
    let world = World::new();
    existing_install(&world);
    let (spawn, seq) = scripted_venv(true);
    let runner = LocalModelRunner::new(spawn);
    let out = world.path("hero.png");
    let ready = world.path(".rmbg-ready");
    let log = seq.clone();
    run(async move {
        assert!(hero(runner.clone(), out.clone()).await.ok);
        assert_eq!(*log.borrow(), ["probe", "pip", "probe", "infer"]);
        assert!(exists(&ready));
        // The measurement is cached: the next draw goes straight to inference.
        log.borrow_mut().clear();
        hero(runner, out).await;
        assert_eq!(*log.borrow(), ["infer"]);
    });
    assert!(names(&world.home.0).is_empty());
}

#[test]
fn when_the_repair_fails_the_answer_names_the_fix() {
    let world = World::new();
    existing_install(&world);
    let (spawn, seq) = scripted_venv(false);
    let result = run(hero(LocalModelRunner::new(spawn), world.path("hero.png")));
    assert!(!result.ok);
    let detail = result.detail.to_string_lossy();
    for words in [
        "background removal unavailable",
        "assets-local-setup",
        "keepBackground",
    ] {
        assert!(detail.contains(words), "{detail}");
    }
    assert_eq!(*seq.borrow(), ["probe", "pip"]);
    assert!(!exists(&world.path(".rmbg-ready")));
}

#[test]
fn a_failed_repair_is_remembered_per_venv_until_the_venv_changes() {
    let world = World::new();
    existing_install(&world);
    let (spawn, seq) = scripted_venv(false);
    let out = world.path("hero.png");
    run(async move {
        let new = || LocalModelRunner::new(spawn.clone());
        assert!(!hero(new(), out.clone()).await.ok);
        assert_eq!(*seq.borrow(), ["probe", "pip"]);
        let second = hero(new(), out.clone()).await;
        assert!(!second.ok);
        let detail = second.detail.to_string_lossy();
        assert!(
            detail.contains("background removal unavailable"),
            "{detail}"
        );
        assert!(detail.contains("already attempted"), "{detail}");
        assert_eq!(*seq.borrow(), ["probe", "pip"]);
        // A rebuilt venv is tried afresh.
        rebuild_venv(&world);
        assert!(!hero(new(), out.clone()).await.ok);
        assert_eq!(*seq.borrow(), ["probe", "pip", "probe", "pip"]);
    });
}

#[test]
fn the_ready_marker_is_bound_to_the_venv_and_install_clears_it() {
    let world = World::new();
    existing_install(&world);
    let (spawn, seq) = scripted_venv(true);
    let runner = LocalModelRunner::new(spawn);
    let out = world.path("hero.png");
    let ready = world.path(".rmbg-ready");
    run(async move {
        hero(runner.clone(), out.clone()).await;
        assert_eq!(*seq.borrow(), ["probe", "pip", "probe", "infer"]);
        seq.borrow_mut().clear();
        // Same venv: the measurement stands.
        hero(runner.clone(), out.clone()).await;
        assert_eq!(*seq.borrow(), ["infer"]);
        // The venv is rebuilt: the marker no longer applies.
        rebuild_venv(&world);
        seq.borrow_mut().clear();
        hero(runner.clone(), out.clone()).await;
        assert_eq!(seq.borrow().first().unwrap(), "probe");
        assert_eq!(seq.borrow().last().unwrap(), "infer");
        // install() changes the venv's packages: the marker is cleared before it starts.
        assert!(exists(&ready));
        let ok_spawn = spawn_ok().0;
        let ok = || LocalModelRunner::new(ok_spawn.clone());
        install(ok()).await;
        assert!(!exists(&ready));
        seq.borrow_mut().clear();
        hero(runner, out.clone()).await;
        assert_eq!(seq.borrow().first().unwrap(), "probe");
        // install() also forgets a remembered failure for this venv.
        install(ok()).await;
        let (failing, seen) = scripted_venv(false);
        assert!(
            !hero(LocalModelRunner::new(failing.clone()), out.clone())
                .await
                .ok
        );
        install(ok()).await;
        seen.borrow_mut().clear();
        hero(LocalModelRunner::new(failing), out).await;
        assert_eq!(*seen.borrow(), ["probe", "pip"]);
    });
}

#[test]
fn the_batch_path_refuses_the_same_way_with_every_job_missing() {
    let world = World::new();
    existing_install(&world);
    let (spawn, seq) = scripted_venv(false);
    let jobs = vec![job(&world, "a"), job(&world, "b")];
    let outs: Vec<String> = jobs.iter().map(|j| j.out.clone()).collect();
    let runner = LocalModelRunner::new(spawn);
    let result = run(async move {
        runner
            .text_to_image_batch(spec("sd15"), jobs, options(true))
            .await
    })
    .unwrap();
    assert!(!result.ok);
    assert!(
        result
            .detail
            .to_string_lossy()
            .contains("background removal unavailable")
    );
    assert_eq!(result.missing, outs);
    assert!(!seq.borrow().iter().any(|s| s == "infer"));
}

#[test]
fn a_hung_pip_repair_does_not_hold_the_inference_lock() {
    let world = World::new();
    existing_install(&world);
    let seq: Seq = Rc::default();
    let pip_timeout = Rc::new(Cell::new(-1.0));
    let (log, bound) = (seq.clone(), pip_timeout.clone());
    let spawn: SpawnImpl = Rc::new(move |_, args, opts| {
        if is_probe(&args) {
            log.borrow_mut().push("probe".to_owned());
            return settled(said(1, "", "No module named 'rembg'"));
        }
        if is_pip(&args) {
            // pip never returns on its own: only the spawn's own timeout ends it.
            log.borrow_mut().push("pip".to_owned());
            let timeout = opts.timeout_ms;
            bound.set(timeout);
            let task = Task::pending();
            let ends = task.clone();
            sb_rt::set_timeout(timeout, move || {
                let why = format!("killed by timeout after {timeout} ms");
                ends.settle(Ok(said(-1, "", &why)));
            });
            return task;
        }
        if is_inference(&args) {
            log.borrow_mut().push("infer".to_owned());
            draw_files(&args);
            return settled(said(0, "WROTE", ""));
        }
        settled(said(0, "", ""))
    });
    let runner = LocalModelRunner::new(spawn);
    let out = world.path("hero.png");
    let jobs = vec![job(&world, "a")];
    run(async move {
        sb_rt::use_virtual_time();
        let started = sb_rt::date_now();
        let progress: Rc<RefCell<Vec<String>>> = Rc::default();
        let heard = progress.clone();
        let mut draw = options(true);
        draw.on_progress = Some(Rc::new(move |line: &str| {
            heard.borrow_mut().push(line.to_owned());
        }));
        let rmbg = runner.text_to_image(spec("sd15"), "a hero".into(), out, draw);
        let batch = runner.text_to_image_batch(spec("sd15"), jobs, options(false));
        let batch = batch.await.unwrap();
        // No time has passed: the pip is still hanging, and the batch is done.
        assert_eq!(sb_rt::date_now(), started);
        assert!(!rmbg.is_settled());
        let mut sorted = seq.borrow().clone();
        sorted.sort();
        assert_eq!(sorted, ["infer", "pip", "probe"]);
        assert!(batch.ok);
        assert!(
            progress
                .borrow()
                .iter()
                .any(|l| l.contains("installing rembg onnxruntime"))
        );
        // The repair is bounded: at the bound it gives up with the named fix.
        assert_eq!(pip_timeout.get(), RMBG_REPAIR_TIMEOUT_MS);
        assert!(pip_timeout.get() <= 600_000.0);
        let result = rmbg.await.unwrap();
        assert!(!result.ok);
        let detail = result.detail.to_string_lossy();
        assert!(
            detail.contains("background removal unavailable"),
            "{detail}"
        );
        assert!(detail.contains("killed by timeout"), "{detail}");
    });
}

#[test]
fn keep_background_never_probes_or_installs_and_runs_with_rmbg_0() {
    let world = World::new();
    existing_install(&world);
    let (spawn, seq) = scripted_venv(false);
    let calls: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
    let seen = calls.clone();
    let recording: SpawnImpl = Rc::new(move |cmd, args, opts| {
        seen.borrow_mut().push(args.clone());
        spawn(cmd, args, opts)
    });
    let runner = LocalModelRunner::new(recording);
    let out = world.path("hero.png");
    let jobs = vec![job(&world, "a")];
    run(async move {
        let one = runner
            .text_to_image(spec("sd15"), "a hero".into(), out, options(false))
            .await
            .unwrap();
        assert!(one.ok);
        let batch = runner
            .text_to_image_batch(spec("sd15"), jobs, options(false))
            .await
            .unwrap();
        assert!(batch.ok);
    });
    assert_eq!(*seq.borrow(), ["infer", "infer"]);
    for args in calls.borrow().iter() {
        assert_eq!(after(args, "--rmbg"), Some("0"));
    }
}
