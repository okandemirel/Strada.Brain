//! `local-model-runner.test.ts`: what a mesh must be, prompts as one argument, and one
//! inference at a time.

#![allow(clippy::unwrap_used)]

mod local_common;

use std::cell::RefCell;
use std::rc::Rc;

use local_common::*;
use sb_rt::Task;
use sb_unity::assets_local::local_model_runner::{
    BatchJob, ImageOptions, LocalModelRunner, Outcome, SpawnImpl,
};
use sb_unity::assets_local::model_catalog::{LocalModelKind, LocalModelSpec};

const OBJ: &str = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

/// A hand-built spec: the models are stood in as installed, so the id need not be a catalog row.
fn hand_built(id: &str, kind: LocalModelKind) -> LocalModelSpec {
    LocalModelSpec {
        id: id.to_owned(),
        kind,
        label: id.to_owned(),
        weights_ref: "org/mesh-model".to_owned(),
        install_method: Some("hub".to_owned()),
        weight_files: None,
        ..spec("sd15")
    }
}

/// A runner whose inference writes `bytes` to the path it was given.
fn writing(bytes: Vec<u8>) -> LocalModelRunner {
    standing_in(answering(move |_, args, _| {
        put(after(args, "--out").unwrap(), &bytes);
        said(0, "", "")
    }))
}

fn mesh(runner: &LocalModelRunner, dir: &Dir, out: &str) -> Outcome {
    let runner = runner.clone();
    let spec = hand_built("mesh-model", LocalModelKind::ImageTo3d);
    let (image, out) = (dir.path("in.png"), out.to_owned());
    run(async move { runner.image_to_mesh(spec, image, out).await }).unwrap()
}

fn detail(outcome: &Outcome) -> String {
    outcome.detail.to_string_lossy()
}

#[test]
fn refuses_when_the_inference_wrote_nothing_whatever_was_there() {
    let world = World::new();
    let out = world.path("Hero.obj");
    put(&out, b"NOT AN OBJ AT ALL");
    let runner = standing_in(answering(|_, _, _| said(0, "done", "")));
    let result = mesh(&runner, &world.dir, &out);
    assert!(!result.ok);
    assert!(detail(&result).contains("inference failed"));
    assert_eq!(text(&out), "NOT AN OBJ AT ALL");
}

#[test]
fn refuses_bytes_that_are_not_geometry_and_keeps_the_target() {
    let world = World::new();
    let out = world.path("Hero.obj");
    put(&out, OBJ.as_bytes());
    let result = mesh(&writing(b"# an empty scene\n".to_vec()), &world.dir, &out);
    assert!(!result.ok);
    assert!(detail(&result).contains("no usable geometry"));
    assert_eq!(text(&out), OBJ);
    assert!(!exists(&world.path("Hero.staging.obj")));
}

#[test]
fn refuses_a_vertex_cloud_and_an_empty_file_and_knows_a_gltf_from_a_lie() {
    let world = World::new();
    let cases = [
        (
            "v 0 0 0\nv 1 0 0\nv 0 1 0\n",
            "vertices but no faces",
            "vertices but no faces",
        ),
        ("", "empty", "empty"),
        // `f rubbish` is not a face.
        (
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf rubbish\n",
            "vertices but no faces",
            "vertices but no faces",
        ),
    ];
    for (at, (bytes, why, expected)) in cases.into_iter().enumerate() {
        let out = world.path(&format!("Cloud-{at}.obj"));
        let result = mesh(&writing(bytes.as_bytes().to_vec()), &world.dir, &out);
        assert!(!result.ok, "{why}");
        assert!(detail(&result).contains(expected), "{why}");
        assert!(!exists(&out), "{why}");
    }
    // A .glb is judged by its own magic, not by OBJ rules.
    let mut glb = b"glTF".to_vec();
    glb.extend([1_u8; 64]);
    let out = world.path("Hero.glb");
    assert!(mesh(&writing(glb), &world.dir, &out).ok);
    let other = world.path("Other.glb");
    assert!(!mesh(&writing(vec![1_u8; 64]), &world.dir, &other).ok);
}

#[test]
fn accepts_an_obj_written_the_way_exporters_write_them() {
    let world = World::new();
    let out = world.path("Decimals.obj");
    let bytes = b"v .1 .2 .3\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nf 1/1/1 2/2/1 3/3/1\n";
    assert!(mesh(&writing(bytes.to_vec()), &world.dir, &out).ok);
}

#[test]
fn accepts_a_mesh_the_run_actually_produced() {
    let world = World::new();
    let out = world.path("Hero.obj");
    put(&out, b"NOT AN OBJ AT ALL");
    let target = out.clone();
    let runner = standing_in(answering(move |_, args, _| {
        // The path the subprocess was given: never the target, with the target's extension.
        let given = after(args, "--out").unwrap();
        assert_ne!(given, target);
        assert!(given.ends_with(".obj"));
        put(given, OBJ.as_bytes());
        said(0, "", "")
    }));
    let result = mesh(&runner, &world.dir, &out);
    assert!(result.ok);
    assert_eq!(text(&out), OBJ);
    assert!(!exists(&world.path("Hero.staging.obj")));
}

#[test]
fn a_prompt_that_begins_with_a_dash_is_one_argument() {
    let world = World::new();
    let (spawn, calls) = recording(|_, _| said(1, "", "stub"));
    let runner = standing_in(spawn);
    let mut spec = hand_built("sd15", LocalModelKind::TextToImage);
    spec.weights_ref = "w".to_owned();
    let out = world.path("grumpy.png");
    let options = ImageOptions {
        negative: Some("-blurry".into()),
        ..ImageOptions::default()
    };
    run(async move {
        runner
            .text_to_image(spec, "-grumpy".into(), out, options)
            .await
    })
    .unwrap();
    let calls = calls.borrow();
    let seen = calls.last().unwrap();
    assert!(seen.has("--prompt=-grumpy"));
    assert!(seen.has("--negative=-blurry"));
    assert!(!seen.has("-grumpy"));
}

/// A spawn that logs when each inference starts and ends; the one whose `--out` is `held`
/// waits for the gate.
fn gated(held: String, gate: Task<()>) -> (SpawnImpl, Rc<RefCell<Vec<String>>>) {
    let order: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = order.clone();
    let spawn: SpawnImpl = Rc::new(move |_, args, _| {
        let out = after(&args, "--out").unwrap().to_owned();
        log.borrow_mut().push(format!("start {out}"));
        let (log, gate, wait) = (log.clone(), gate.clone(), out == held);
        sb_rt::start(async move {
            if wait {
                gate.await;
            }
            log.borrow_mut().push(format!("end {out}"));
            // Failure is fine: ordering is the point.
            Ok(said(1, "", "stub"))
        })
    });
    (spawn, order)
}

#[test]
fn queues_a_second_draw_until_the_first_spawn_resolves() {
    let world = World::new();
    let (a_png, b_png) = (world.path("a.png"), world.path("b.png"));
    run(async move {
        sb_rt::use_virtual_time();
        let gate: Task<()> = Task::pending();
        let (spawn, order) = gated(a_png.clone(), gate.clone());
        let runner = standing_in(spawn);
        let mut spec = hand_built("sd15", LocalModelKind::TextToImage);
        spec.weights_ref = "w".to_owned();
        let draw = |out: &str| {
            let options = ImageOptions::default();
            runner.text_to_image(spec.clone(), "p".into(), out.to_owned(), options)
        };
        let a = draw(&a_png);
        let b = draw(&b_png);
        sb_rt::sleep(20.0).await;
        assert_eq!(*order.borrow(), [format!("start {a_png}")]);
        gate.settle(());
        a.await.unwrap();
        b.await.unwrap();
        assert_eq!(
            *order.borrow(),
            [
                format!("start {a_png}"),
                format!("end {a_png}"),
                format!("start {b_png}"),
                format!("end {b_png}"),
            ]
        );
    });
}

/// The queue hears of a finished turn before its caller does, as the original's promises settle:
/// the first draw looks for its file only once the second has been started.
#[test]
fn the_next_inference_starts_before_the_caller_hears_of_the_last() {
    let world = World::new();
    let (a_png, b_png) = (world.path("a.png"), world.path("b.png"));
    let first = a_png.clone();
    let runner = standing_in(answering(move |_, args, _| {
        if after(args, "--out") != Some(first.as_str()) {
            put(&first, b"late");
        }
        said(0, "", "")
    }));
    let (a, b) = run(async move {
        let draw = |out: &str| {
            let spec = hand_built("sd15", LocalModelKind::TextToImage);
            let options = ImageOptions::default();
            runner.text_to_image(spec, "p".into(), out.to_owned(), options)
        };
        let (a, b) = (draw(&a_png), draw(&b_png));
        (a.await.unwrap(), b.await.unwrap())
    });
    assert!(a.ok, "{}", detail(&a));
    assert!(!b.ok, "{}", detail(&b));
}

#[test]
fn image_to_mesh_goes_through_the_same_inference_lock_as_the_draws() {
    let world = World::new();
    let dir = world.root().to_owned();
    run(async move {
        sb_rt::use_virtual_time();
        let gate: Task<()> = Task::pending();
        // The runner generates into a staging path beside the target.
        let (first, second) = (join(&dir, "a.staging.obj"), join(&dir, "b.staging.obj"));
        let (spawn, order) = gated(first.clone(), gate.clone());
        let runner = standing_in(spawn);
        let mut spec = hand_built("triposr", LocalModelKind::ImageTo3d);
        spec.weights_ref = "w".to_owned();
        let lift = |name: &str| {
            let image = join(&dir, &format!("{name}.png"));
            let out = join(&dir, &format!("{name}.obj"));
            runner.image_to_mesh(spec.clone(), image, out)
        };
        let a = lift("a");
        let b = lift("b");
        sb_rt::sleep(20.0).await;
        assert_eq!(*order.borrow(), [format!("start {first}")]);
        gate.settle(());
        a.await.unwrap();
        b.await.unwrap();
        assert_eq!(
            *order.borrow(),
            [
                format!("start {first}"),
                format!("end {first}"),
                format!("start {second}"),
                format!("end {second}"),
            ]
        );
    });
}

#[test]
fn a_batch_counts_only_files_the_run_produced() {
    let world = World::new();
    let out = world.path("old.png");
    put(&out, b"old bytes");
    let stale = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    touch(&out, stale);
    let runner = standing_in(spawn_fail(1, "python exited 1"));
    let jobs = vec![BatchJob {
        prompt: "p".into(),
        out: out.clone(),
        negative: None,
        seed: None,
    }];
    let result = run(async move {
        runner
            .text_to_image_batch(spec("sd15"), jobs, ImageOptions::default())
            .await
    })
    .unwrap();
    assert!(!result.ok);
    assert!(result.written.is_empty());
    assert_eq!(result.missing, [out]);
}

#[test]
fn write_scripts_creates_the_directory_it_writes_into() {
    let world = World::new();
    environment(&world.path("fresh-root"), &world.home.0, &[]);
    ok_runner().write_scripts_now().unwrap();
    assert!(exists(&world.path("fresh-root/scripts/txt2img.py")));
}
