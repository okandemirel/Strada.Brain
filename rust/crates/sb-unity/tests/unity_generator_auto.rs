//! `generator-auto-provider.test.ts`.

#![allow(clippy::unwrap_used)]

#[path = "uni3_common/refusing.rs"]
mod refusing;
mod sprite_common;
mod uni3_common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use refusing::{Refusing, options};
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::JsString;
use sb_replay::TempDir;
use sb_rt::Task;
use sb_unity::agents::tools::unity::audio_generate::AudioGenerateTool;
use sb_unity::agents::tools::unity::mesh_generate::MeshGenerateTool;
use sb_unity::agents::tools::unity::sprite_generate::{
    LocalRunnerLike, SpriteGenerateTool, encode_png, real_local_availability,
    style_notes_for_prompt,
};
use sb_unity::assets_local::local_model_runner::{
    BatchJob, BatchOutcome, ImageOptions, Outcome, RunnerError, hf_weights_dir,
};
use sb_unity::assets_local::model_catalog::{
    DeviceCapability, LocalModelKind, LocalModelSpec, get_model_spec,
};
use sb_unity::assets_local::test_hooks::set_env;
use sprite_common::{Project, is_error, said};
use uni3_common::{execute, ready};

const GENERATED: &str = "Assets/Art/Generated";
const SPICE: &str = "Assets/Art/Generated/SpiceJar.png";
const SPICE_META: &str = "Assets/Art/Generated/SpiceJar.png.meta";

// ---- art -------------------------------------------------------------------------------------------
#[derive(Clone, Copy)]
enum Art {
    /// Drawn art.
    Noise,
    /// A placeholder square.
    Flat,
    /// A cut-out that removed the subject.
    Specks,
}

/// The test file's `pngFixture(kind, size)`.
fn png(kind: Art, size: u32) -> Vec<u8> {
    let mut seed: u32 = 7;
    let mut rgba = Vec::new();
    for _ in 0..size * size {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        let noise = [seed as u8, (seed >> 8) as u8, (seed >> 16) as u8];
        rgba.extend(match kind {
            Art::Noise => [noise[0], noise[1], noise[2], 255],
            Art::Flat => [200, 40, 40, 255],
            Art::Specks => {
                let on = (seed >> 9).is_multiple_of(100);
                [noise[0], noise[1], noise[2], if on { 255 } else { 0 }]
            }
        });
    }
    encode_png(size, size, &rgba).unwrap()
}

fn put_png(path: &str, kind: Art, size: u32) {
    std::fs::write(path, png(kind, size)).unwrap();
}

// ---- runners ---------------------------------------------------------------------------------------
type Draw = Box<dyn Fn(&JsString, &str) -> Result<(), &'static str>>;
type Batch = Box<dyn Fn(usize, &[BatchJob]) -> Result<BatchOutcome, &'static str>>;

struct Runner {
    installed: fn(&str) -> bool,
    draw: Draw,
    batch: Option<Batch>,
    /// The model each call was asked for, and how many calls of each kind.
    drawn: RefCell<Vec<String>>,
    batched: RefCell<Vec<String>>,
    lifted: RefCell<Vec<String>>,
    batches: Cell<usize>,
}

impl Runner {
    fn new(draw: impl Fn(&JsString, &str) -> Result<(), &'static str> + 'static) -> Self {
        Runner {
            installed: |_| true,
            draw: Box::new(draw),
            batch: None,
            drawn: RefCell::default(),
            batched: RefCell::default(),
            lifted: RefCell::default(),
            batches: Cell::new(0),
        }
    }

    fn batch(
        batch: impl Fn(usize, &[BatchJob]) -> Result<BatchOutcome, &'static str> + 'static,
    ) -> Self {
        let mut runner = Runner::new(|_, _| Err("should not be used when batch exists"));
        runner.batch = Some(Box::new(batch));
        runner
    }
}

fn outcome(ok: bool, detail: &str) -> Task<Result<Outcome, RunnerError>> {
    ready(Ok(Outcome {
        ok,
        detail: detail.into(),
    }))
}

impl LocalRunnerLike for Runner {
    fn is_model_installed(&self, id: &str) -> bool {
        (self.installed)(id)
    }

    fn text_to_image(
        &self,
        spec: LocalModelSpec,
        prompt: JsString,
        out: String,
        _options: ImageOptions,
    ) -> Task<Result<Outcome, RunnerError>> {
        self.drawn.borrow_mut().push(spec.id);
        match (self.draw)(&prompt, &out) {
            Ok(()) => outcome(true, "drawn"),
            Err(detail) => outcome(false, detail),
        }
    }

    fn image_to_mesh(
        &self,
        spec: LocalModelSpec,
        _image: String,
        out: String,
    ) -> Task<Result<Outcome, RunnerError>> {
        self.lifted.borrow_mut().push(spec.id);
        std::fs::write(out, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        outcome(true, "lifted")
    }

    fn text_to_image_batch(
        &self,
        spec: &LocalModelSpec,
        jobs: &[BatchJob],
        _options: &ImageOptions,
    ) -> Option<Task<Result<BatchOutcome, RunnerError>>> {
        let batch = self.batch.as_ref()?;
        self.batched.borrow_mut().push(spec.id.clone());
        self.batches.set(self.batches.get() + 1);
        Some(ready(
            batch(self.batches.get(), jobs).map_err(|e| RunnerError(e.to_owned())),
        ))
    }
}

fn outs(jobs: &[BatchJob]) -> Vec<String> {
    jobs.iter().map(|j| j.out.clone()).collect()
}

fn all_written(jobs: &[BatchJob], detail: &str) -> BatchOutcome {
    BatchOutcome {
        ok: true,
        detail: detail.into(),
        written: outs(jobs),
        ..BatchOutcome::default()
    }
}

// ---- tools -----------------------------------------------------------------------------------------
/// `new SpriteGenerateTool({ localAvailable: () => available, runner, specFor })`.
fn sprite_with(available: bool, runner: Option<Rc<dyn LocalRunnerLike>>) -> SpriteGenerateTool {
    let mut options = options(available, runner);
    options.spec_for = Some(Rc::new(|_, _| get_model_spec("sd15").cloned()));
    SpriteGenerateTool::new(options)
}

fn sprite(project: &Project, runner: &Rc<Runner>, input: &str) -> ToolExecutionResult {
    let tool = sprite_with(true, Some(Rc::clone(runner) as _));
    execute(tool, input, project.context())
}

fn refusing_sprite(project: &Project, input: &str) -> ToolExecutionResult {
    let tool = SpriteGenerateTool::new(options(true, Some(Rc::new(Refusing))));
    execute(tool, input, project.context())
}

fn plain_sprite(project: &Project, input: &str) -> ToolExecutionResult {
    let tool = SpriteGenerateTool::new(options(false, None));
    execute(tool, input, project.context())
}

fn mesh(project: &Project, available: bool, input: &str) -> ToolExecutionResult {
    let runner: Option<Rc<dyn LocalRunnerLike>> = available.then(|| Rc::new(Refusing) as _);
    let mut options = options(available, runner);
    options.spec_for = Some(Rc::new(|_, _| get_model_spec("triposr").cloned()));
    execute(MeshGenerateTool::new(options), input, project.context())
}

const NAMED: &str = r#"{"name":"SpiceJar"}"#;
const LOCAL: &str = r#"{"name":"SpiceJar","provider":"local"}"#;

fn has(result: &ToolExecutionResult, part: &str) {
    assert!(
        said(result).contains(part),
        "no {part:?} in {}",
        said(result)
    );
}

fn lacks(result: &ToolExecutionResult, part: &str) {
    assert!(!said(result).contains(part), "{part:?} in {}", said(result));
}

// it: sprite: with a local model available, AUTO goes local — and falls back WITH a note when that fails
#[test]
fn auto_goes_local_and_falls_back_with_a_note() {
    let p = Project::new();
    let r = refusing_sprite(&p, NAMED);
    assert!(!is_error(&r));
    assert!(p.exists(SPICE));
    has(&r, "PLACEHOLDER");
    has(&r, "local model failed");
}

// it: sprite: with nothing installed, AUTO is procedural and SAYS it is a placeholder
#[test]
fn auto_with_nothing_installed_says_placeholder() {
    let r = plain_sprite(&Project::new(), NAMED);
    assert!(!is_error(&r));
    has(&r, "PLACEHOLDER: no local text-to-image model is installed");
}

// it: sprite: a knowing 'procedural' is refused while a local model is installed — unless accepted
#[test]
fn a_knowing_procedural_sprite_is_refused_unless_accepted() {
    let p = Project::new();
    let refused = refusing_sprite(&p, r#"{"name":"SpiceJar","provider":"procedural"}"#);
    assert!(is_error(&refused));
    has(&refused, "placeholder-grade");
    has(&refused, "acceptPlaceholder");
    let accepted = refusing_sprite(
        &p,
        r#"{"name":"SpiceJar","provider":"procedural","acceptPlaceholder":true}"#,
    );
    assert!(!is_error(&accepted));
}

// it: mesh: a knowing 'procedural' is refused while a local model is installed
#[test]
fn a_knowing_procedural_mesh_is_refused() {
    let r = mesh(
        &Project::new(),
        true,
        r#"{"name":"SpiceJar","shape":"sphere","provider":"procedural"}"#,
    );
    assert!(is_error(&r));
    has(&r, "acceptPlaceholder");
}

// it: sprite: a batch draws every name through one runner call and reports each file
#[test]
fn a_batch_is_one_runner_call() {
    let sizes = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&sizes);
    let runner = Rc::new(Runner::batch(move |_, jobs| {
        seen.borrow_mut().push(jobs.len());
        let written: Vec<String> = jobs
            .iter()
            .take(2)
            .zip(64..)
            .map(|(j, size)| {
                put_png(&j.out, Art::Noise, size);
                j.out.clone()
            })
            .collect();
        Ok(BatchOutcome {
            ok: false,
            detail: "1 of 3 failed: cuda".into(),
            written,
            missing: outs(&jobs[2..]),
            ..BatchOutcome::default()
        })
    }));
    let p = Project::new();
    let r = sprite(
        &p,
        &runner,
        r#"{"batch":[{"name":"SpiceJar"},{"name":"SilkBolt","prompt":"a bolt of indigo silk"},{"name":"SaltBlock"}]}"#,
    );
    assert_eq!(*sizes.borrow(), [3]);
    assert!(runner.drawn.borrow().is_empty());
    assert!(!is_error(&r));
    has(&r, "2 of 3 sprites written");
    has(&r, "✓ Assets/Art/Generated/SpiceJar.png");
    has(&r, "✗ Assets/Art/Generated/SaltBlock.png");
    assert!(p.exists("Assets/Art/Generated/SilkBolt.png.meta"));
    assert!(!p.exists("Assets/Art/Generated/SaltBlock.png.meta"));
}

// it: sprite: a blank draw is retried once with another seed, and reported ✗ when still blank
#[test]
fn a_blank_draw_is_retried_once() {
    let runner = Rc::new(Runner::batch(|_, jobs| {
        for j in jobs {
            let real = j.seed.is_some() && j.out.ends_with("DateBasket.png");
            put_png(&j.out, if real { Art::Noise } else { Art::Flat }, 64);
        }
        Ok(all_written(jobs, &format!("{} written", jobs.len())))
    }));
    let p = Project::new();
    let r = sprite(
        &p,
        &runner,
        r#"{"batch":[{"name":"DateBasket"},{"name":"Saddlebag"}]}"#,
    );
    assert_eq!(runner.batches.get(), 2);
    has(&r, "✓ Assets/Art/Generated/DateBasket.png");
    has(
        &r,
        "✗ Assets/Art/Generated/Saddlebag.png — drew nothing usable twice",
    );
    assert!(!p.exists("Assets/Art/Generated/Saddlebag.png"));
    assert!(!p.exists("Assets/Art/Generated/Saddlebag.png.meta"));
}

// it: sprite: a kept background is said, not hidden
#[test]
fn a_kept_background_is_said() {
    let runner = Rc::new(Runner::batch(|_, jobs| {
        for j in jobs {
            put_png(&j.out, Art::Noise, 64);
        }
        let mut done = all_written(jobs, "1 written");
        done.kept_background = vec![jobs[0].out.clone()];
        Ok(done)
    }));
    let r = sprite(
        &Project::new(),
        &runner,
        r#"{"batch":[{"name":"SpiceJar"}]}"#,
    );
    has(&r, "background KEPT");
}

// it: sprite: a batch over the limit is refused with the limit named
#[test]
fn a_batch_over_the_limit_is_refused() {
    let names: Vec<String> = (0..13).map(|i| format!(r#"{{"name":"S{i}"}}"#)).collect();
    let r = refusing_sprite(
        &Project::new(),
        &format!(r#"{{"batch":[{}]}}"#, names.join(",")),
    );
    assert!(is_error(&r));
    has(&r, "limit is 12");
}

// it: sprite: an accepted explicit placeholder is honoured and carries no placeholder note
#[test]
fn an_accepted_placeholder_carries_no_note() {
    let r = refusing_sprite(
        &Project::new(),
        r#"{"name":"SpiceJar","provider":"procedural","acceptPlaceholder":true}"#,
    );
    assert!(!is_error(&r));
    lacks(&r, "PLACEHOLDER");
}

// it: sprite: explicit local does NOT silently fall back
#[test]
fn explicit_local_does_not_fall_back() {
    let p = Project::new();
    let r = refusing_sprite(&p, LOCAL);
    assert!(is_error(&r));
    assert!(!p.exists(SPICE));
}

// it: mesh: AUTO with a local model falls back WITH a note when it fails
#[test]
fn mesh_auto_falls_back_with_a_note() {
    let p = Project::new();
    let r = mesh(&p, true, r#"{"name":"SpiceJar","shape":"sphere"}"#);
    assert!(!is_error(&r));
    assert!(p.exists("Assets/Art/Generated/Meshes/SpiceJar.obj"));
    has(&r, "PLACEHOLDER");
}

// it: mesh: AUTO with nothing installed says it is a placeholder
#[test]
fn mesh_auto_with_nothing_installed_says_placeholder() {
    let r = mesh(
        &Project::new(),
        false,
        r#"{"name":"SpiceJar","shape":"sphere"}"#,
    );
    has(&r, "PLACEHOLDER: no local image-to-3D model is installed");
}

// ---- availability ----------------------------------------------------------------------------------
/// An assets-local root of the test's own, with no other variable of the machine's.
fn assets_root() -> TempDir {
    let dir = TempDir::new().unwrap();
    set_env(Some(vec![
        ("HOME".to_owned(), dir.join("home")),
        ("STRADA_ASSETS_LOCAL_ROOT".to_owned(), dir.path()),
    ]));
    dir
}

fn put(path: &str, text: &str) {
    std::fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A complete local install: the marker, a repo model's clone and the cached weights.
fn install_model(root: &TempDir, id: &str) {
    let spec = get_model_spec(id).unwrap();
    put(&root.join(&format!(".installed-{id}")), "now\n");
    if spec.install_method.as_deref() == Some("repo") {
        put(&root.join(&format!("src/{id}/tsr/system.py")), "# TSR\n");
    }
    let files = spec
        .weight_files
        .clone()
        .unwrap_or_else(|| vec!["unet/diffusion_pytorch_model.safetensors".to_owned()]);
    for file in files {
        put(
            &format!(
                "{}/snapshots/rev1/{file}",
                hf_weights_dir(&spec.weights_ref)
            ),
            "weight-bytes",
        );
    }
}

const MAC: DeviceCapability = DeviceCapability {
    total_ram_gb: 32.0,
    apple_silicon: true,
};

fn available(device: DeviceCapability, kind: LocalModelKind) -> bool {
    real_local_availability(Some(device))(kind)
}

// it: answers from the markers on disk, gated by the device — not from a restatement of the selection (Codex 2026-09-17)
#[test]
fn availability_is_read_from_the_markers_and_the_device() {
    let root = assets_root();
    let lifts = || available(MAC, LocalModelKind::ImageTo3d);
    install_model(&root, "triposr");
    assert!(!lifts());
    put(&root.join("venv/bin/python3"), "");
    assert!(lifts());
    std::fs::remove_file(root.join(".installed-triposr")).unwrap();
    assert!(!lifts());
    put(&root.join(".installed-trellis"), "now\n");
    assert!(!lifts());
    install_model(&root, "sd15");
    let elsewhere = DeviceCapability {
        total_ram_gb: 64.0,
        apple_silicon: false,
    };
    assert!(!available(elsewhere, LocalModelKind::TextToImage));
    assert!(available(MAC, LocalModelKind::TextToImage));
}

// it: the module holds no require() call
#[test]
fn the_availability_module_holds_no_require_call() {
    // The Rust counterpart of the source-text check: availability is measured in this file.
    let source = include_str!("../src/agents/tools/unity/sprite_generate/provider.rs");
    assert!(!source.contains("require("));
}

// it: sprite: a procedural batch keeps every PLACEHOLDER note whole
#[test]
fn a_procedural_batch_keeps_every_note() {
    let r = plain_sprite(&Project::new(), r#"{"batch":[{"name":"A"},{"name":"B"}]}"#);
    assert!(!is_error(&r));
    assert_eq!(said(&r).matches("PLACEHOLDER").count(), 2);
}

// ---- style notes -----------------------------------------------------------------------------------
// it: cuts at the first | and drops verification/config sentences
#[test]
fn style_notes_keep_the_look_and_drop_the_report() {
    let notes = "Sun-bleached sandstone under indigo ink linework. Palette matched to the import config on run 418. Hand-painted goods on every shelf. | run 418 log: 47 prefabs re-pointed, all checks green.";
    let out = style_notes_for_prompt(&notes.into()).to_string_lossy();
    assert!(out.contains("indigo ink linework"));
    assert!(out.contains("Hand-painted goods on every shelf"));
    let lower = out.to_ascii_lowercase();
    for word in ["verif", "config", "prefab", "run 418"] {
        assert!(!lower.contains(word), "{out}");
    }
}

// it: the default prompt handed to the runner carries no verification note
#[test]
fn the_default_prompt_carries_no_verification_note() {
    let p = Project::new();
    p.put(
        "style.json",
        r##"{"family":"painterly","pipeline":"sprite-native","palette":["#c9a46a","#2e3a6b"],"outline":{"width":1,"color":"#2e3a6b"},"shading":"flat","references":[],"notes":"sun-bleached sandstone and indigo ink. | run 418 log: prefab bindings rechecked."}"##,
    );
    let prompts = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&prompts);
    let runner = Rc::new(Runner::new(move |prompt, out| {
        seen.borrow_mut().push(prompt.to_string_lossy());
        let mut bytes = vec![7_u8; 9000];
        bytes[..8].copy_from_slice(&sprite_common::PNG_SIGNATURE);
        bytes[16..20].copy_from_slice(&64_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&64_u32.to_be_bytes());
        std::fs::write(out, bytes).unwrap();
        Ok(())
    }));
    sprite(&p, &runner, NAMED);
    let prompt = prompts.borrow()[0].clone();
    assert!(
        prompt.contains("sun-bleached sandstone and indigo ink"),
        "{prompt}"
    );
    let first = prompt.to_ascii_lowercase();
    assert!(
        !first.contains("verif") && !first.contains("prefab"),
        "{first}"
    );
}

// ---- generator review ------------------------------------------------------------------------------
fn with_art(rel: &str, size: u32) -> Project {
    let p = Project::new();
    p.mkdir(GENERATED);
    p.put(rel, png(Art::Noise, size));
    p
}

fn with_spice(guid: char) -> Project {
    let p = with_art(SPICE, 64);
    p.put(
        SPICE_META,
        format!(
            "fileFormatVersion: 2\nguid: {}\n",
            guid.to_string().repeat(32)
        ),
    );
    p
}

fn out_of_memory() -> Rc<Runner> {
    Rc::new(Runner::new(|_, _| Err("OOM")))
}

fn draws(kind: Art, size: u32) -> Rc<Runner> {
    Rc::new(Runner::new(move |_, out| {
        put_png(out, kind, size);
        Ok(())
    }))
}

// it: a failed regeneration keeps the previous sprite AND its .meta (the guid every prefab references)
#[test]
fn a_failed_regeneration_keeps_the_sprite_and_meta() {
    let p = with_spice('a');
    let r = sprite(&p, &out_of_memory(), LOCAL);
    assert!(is_error(&r));
    has(&r, "previous drawn sprite and its .meta were kept");
    assert!(
        p.text(SPICE_META)
            .contains(&format!("guid: {}", "a".repeat(32)))
    );
    assert_eq!(p.bytes(SPICE), png(Art::Noise, 64));
    let kept: Vec<String> = std::fs::read_dir(p.path(GENERATED))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".strada-prev"))
        .collect();
    assert!(kept.is_empty(), "{kept:?}");
}

// it: AUTO does not overwrite drawn art with a placeholder when the model fails
#[test]
fn auto_does_not_overwrite_drawn_art() {
    let p = with_spice('a');
    let r = sprite(&p, &out_of_memory(), NAMED);
    assert!(is_error(&r));
    has(&r, "was KEPT");
    assert_eq!(p.bytes(SPICE), png(Art::Noise, 64));
    assert!(p.text(SPICE_META).contains(&"a".repeat(32)));
}

// it: a blank-twice regeneration restores the previous good sprite instead of deleting it
#[test]
fn a_blank_twice_regeneration_restores_the_sprite() {
    let p = with_spice('b');
    let r = sprite(&p, &draws(Art::Flat, 64), LOCAL);
    assert!(is_error(&r));
    has(&r, "previous drawn sprite was kept");
    assert_eq!(p.bytes(SPICE), png(Art::Noise, 64));
}

// it: a cut-out that removed the subject (alpha specks) is not a usable sprite
#[test]
fn alpha_specks_are_not_a_sprite() {
    let p = Project::new();
    let r = sprite(
        &p,
        &draws(Art::Specks, 128),
        r#"{"name":"IndigoRug","provider":"local"}"#,
    );
    assert!(is_error(&r));
    has(&r, "opaque");
    assert!(!p.exists("Assets/Art/Generated/IndigoRug.png"));
    assert!(!p.exists("Assets/Art/Generated/IndigoRug.png.meta"));
}

const ABC: &str = r#"{"batch":[{"name":"A"},{"name":"B"},{"name":"C"}]}"#;

// it: a batch that drew nothing over earlier files reports 0 written, not 3
#[test]
fn a_batch_that_drew_nothing_reports_none() {
    let p = Project::new();
    p.mkdir(GENERATED);
    for name in ["A", "B", "C"] {
        p.put(&format!("{GENERATED}/{name}.png"), png(Art::Noise, 64));
    }
    let runner = Rc::new(Runner::batch(|_, jobs| {
        let mut done = all_written(jobs, "python exited 1");
        done.ok = false;
        Ok(done)
    }));
    let r = sprite(&p, &runner, ABC);
    assert!(is_error(&r));
    has(&r, "0 of 3 sprites written");
    has(&r, "python exited 1");
    assert_eq!(p.bytes(&format!("{GENERATED}/A.png")), png(Art::Noise, 64));
}

// it: a runner that throws mid-batch does not escape the tool or leave orphan metas
#[test]
fn a_batch_that_throws_leaves_no_orphan_meta() {
    let runner = Rc::new(Runner::batch(|_, _| Err("killed by SIGTERM")));
    let p = Project::new();
    let r = sprite(&p, &runner, r#"{"batch":[{"name":"A"},{"name":"B"}]}"#);
    assert!(is_error(&r));
    has(&r, "killed by SIGTERM");
    assert!(!p.exists("Assets/Art/Generated/A.png.meta"));
    assert!(!p.exists("Assets/Art/Generated/B.png.meta"));
}

// it: a path that resolves outside Assets/ is refused by every generator
#[test]
fn every_generator_refuses_a_path_outside_assets() {
    let p = Project::new();
    let sprite = plain_sprite(
        &p,
        r#"{"name":"Signpost","path":"Assets/../ProjectSettings"}"#,
    );
    assert!(is_error(&sprite));
    has(&sprite, "outside Assets/");
    assert!(!p.exists("ProjectSettings/Signpost.png"));
    let solid = mesh(
        &p,
        false,
        r#"{"name":"Signpost","shape":"cube","path":"Assets/.."}"#,
    );
    assert!(is_error(&solid));
    assert!(!p.exists("Signpost.obj"));
    let audio = execute(
        AudioGenerateTool,
        r#"{"name":"Doorbell","path":"Assets/../Library"}"#,
        p.context(),
    );
    assert!(is_error(&audio));
    assert!(!p.exists("Library/Doorbell.wav"));
}

// it: repeated names in a batch are refused up front
#[test]
fn repeated_batch_names_are_refused() {
    let runner: Rc<dyn LocalRunnerLike> = Rc::new(Refusing);
    let r = execute(
        sprite_with(true, Some(runner)),
        r#"{"batch":[{"name":"SpiceJar"},{"name":"SpiceJar"}]}"#,
        Project::new().context(),
    );
    assert!(is_error(&r));
    has(&r, "repeat");
}

// ---- a batch item's bare name meets the existing placeholder ---------------------------------------
const THREE: &str = r#"{"batch":[{"name":"SpiceJar"},{"name":"Signpost"},{"name":"Tree"}]}"#;

// it: two subjects may not share ONE image, and a runner that wrote nothing did not draw (Codex 2026-09-11 N#10, N#11)
#[test]
fn one_image_is_not_two_sprites_and_nothing_written_is_not_drawn() {
    let p = Project::new();
    p.mkdir(GENERATED);
    let runner = Rc::new(Runner::batch(|round, jobs| {
        for (i, j) in (0..).zip(jobs) {
            let size = if round == 1 {
                64
            } else {
                64 + i + round as u32
            };
            put_png(&j.out, Art::Noise, size);
        }
        Ok(all_written(jobs, "ok"))
    }));
    let r = sprite(&p, &runner, THREE);
    assert_eq!(runner.batches.get(), 2);
    has(&r, "3 of 3 sprites written");

    let hero = "Assets/Art/Generated/Hero.png";
    p.put(hero, png(Art::Noise, 96));
    let lazy = Rc::new(Runner::new(|_, _| Ok(())));
    let stale = sprite(&p, &lazy, r#"{"name":"Hero","provider":"local"}"#);
    assert!(is_error(&stale));
    has(&stale, "byte-for-byte what was already there");
    assert_eq!(p.bytes(hero), png(Art::Noise, 96));
}

// it: a redraw that changed nothing is not three sprites (Codex 2026-09-11 O#18)
#[test]
fn a_redraw_that_changed_nothing_is_not_three_sprites() {
    let runner = Rc::new(Runner::batch(|round, jobs| {
        if round == 1 {
            for j in jobs {
                put_png(&j.out, Art::Noise, 64);
            }
            return Ok(all_written(jobs, "ok"));
        }
        Ok(BatchOutcome {
            detail: "cuda error".into(),
            missing: outs(jobs),
            ..BatchOutcome::default()
        })
    }));
    let p = Project::new();
    p.mkdir(GENERATED);
    let r = sprite(&p, &runner, THREE);
    lacks(&r, "3 of 3 sprites written");
    has(&r, "the same image as");
}

// it: the local batch job is aimed at the placeholder's real path, not the default directory
#[test]
fn a_batch_job_is_aimed_at_the_placeholders_path() {
    let p = Project::new();
    p.mkdir("Assets/Art/Props");
    p.put("Assets/Art/Props/Waystone.png", png(Art::Flat, 64));
    let aimed = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&aimed);
    let runner = Rc::new(Runner::batch(move |_, jobs| {
        for (size, j) in (64..).zip(jobs) {
            seen.borrow_mut().push(j.out.clone());
            put_png(&j.out, Art::Noise, size);
        }
        Ok(all_written(jobs, "ok"))
    }));
    let r = sprite(
        &p,
        &runner,
        r#"{"batch":[{"name":"Waystone"},{"name":"Waterskin"}]}"#,
    );
    assert!(!is_error(&r), "{}", said(&r));
    // Written with the system's separator.
    let aimed: Vec<String> = aimed
        .borrow()
        .iter()
        .map(|p| p.replace('\\', "/"))
        .collect();
    assert_eq!(aimed.len(), 2);
    assert!(aimed[0].ends_with("/Assets/Art/Props/Waystone.png"));
    assert!(aimed[1].ends_with("/Assets/Art/Generated/Waterskin.png"));
    assert!(!p.exists("Assets/Art/Generated/Waystone.png"));
}

// ---- AUTO runs the installed model -----------------------------------------------------------------
const BIG_MAC: DeviceCapability = DeviceCapability {
    total_ram_gb: 64.0,
    apple_silicon: true,
};

/// Records which model each inference was asked for.
fn recorder(installed: fn(&str) -> bool) -> Rc<Runner> {
    let mut runner = Runner::new(|_, out| {
        std::fs::create_dir_all(std::path::Path::new(out).parent().unwrap()).unwrap();
        put_png(out, Art::Noise, 64);
        Ok(())
    });
    runner.installed = installed;
    runner.batch = Some(Box::new(|_, jobs| {
        for j in jobs {
            std::fs::create_dir_all(std::path::Path::new(&j.out).parent().unwrap()).unwrap();
            put_png(&j.out, Art::Noise, 64);
        }
        Ok(all_written(jobs, &format!("{} written", jobs.len())))
    }));
    Rc::new(runner)
}

fn only_sdxl(id: &str) -> bool {
    id == "sdxl"
}

fn on_big_mac(
    runner: &Rc<Runner>,
) -> sb_unity::agents::tools::unity::sprite_generate::GeneratorOptions {
    let mut options = options(true, Some(Rc::clone(runner) as _));
    options.device = Some(BIG_MAC);
    options
}

fn hero(project: &Project, runner: &Rc<Runner>, input: &str) -> ToolExecutionResult {
    let tool = SpriteGenerateTool::new(on_big_mac(runner));
    execute(tool, input, project.context())
}

const HERO: &str = r#"{"name":"Hero"}"#;

// it: realLocalAvailability: only sdxl installed is 'available' (root isolated from ~/.strada)
#[test]
fn only_sdxl_installed_is_available() {
    let root = assets_root();
    put(&root.join("venv/bin/python3"), "");
    assert!(!available(BIG_MAC, LocalModelKind::TextToImage));
    install_model(&root, "sdxl");
    assert!(available(BIG_MAC, LocalModelKind::TextToImage));
    assert!(!available(BIG_MAC, LocalModelKind::ImageTo3d));
}

// it: single sprite: the spec handed to the runner is sdxl when only sdxl is installed
#[test]
fn a_single_sprite_asks_for_the_installed_model() {
    let p = Project::new();
    let runner = recorder(only_sdxl);
    let r = hero(&p, &runner, HERO);
    has(&r, "Sprite written by local diffusion");
    lacks(&r, "PLACEHOLDER");
    assert_eq!(*runner.drawn.borrow(), ["sdxl"]);
    assert!(p.exists("Assets/Art/Generated/Hero.png"));
}

// it: batch: every batch call to the runner asks for sdxl
#[test]
fn every_batch_call_asks_for_the_installed_model() {
    let runner = recorder(only_sdxl);
    let r = hero(
        &Project::new(),
        &runner,
        r#"{"batch":[{"name":"A"},{"name":"B"}]}"#,
    );
    assert!(!is_error(&r), "{}", said(&r));
    let batched = runner.batched.borrow();
    assert!(!batched.is_empty());
    assert!(batched.iter().all(|id| id == "sdxl"));
    assert!(runner.drawn.borrow().is_empty());
}

// it: mesh concept stage: the 2D model drawn with is sdxl, the lift uses the installed 3D model
#[test]
fn the_mesh_concept_stage_uses_the_installed_models() {
    let runner = recorder(|id| id == "sdxl" || id == "triposr");
    let r = execute(
        MeshGenerateTool::new(on_big_mac(&runner)),
        r#"{"name":"SaltBlock"}"#,
        Project::new().context(),
    );
    has(&r, "Mesh written by local image-to-3D");
    assert_eq!(*runner.drawn.borrow(), ["sdxl"]);
    assert_eq!(*runner.lifted.borrow(), ["triposr"]);
}

// it: guard: with sd15 AND sdxl installed the smallest installed (sd15) is used
#[test]
fn the_smallest_installed_model_wins() {
    let runner = recorder(|id| id == "sd15" || id == "sdxl");
    hero(&Project::new(), &runner, HERO);
    assert_eq!(*runner.drawn.borrow(), ["sd15"]);
}

// it: guard: only sd15 installed keeps drawing with sd15
#[test]
fn only_sd15_keeps_drawing_with_sd15() {
    let runner = recorder(|id| id == "sd15");
    hero(&Project::new(), &runner, HERO);
    assert_eq!(*runner.drawn.borrow(), ["sd15"]);
}

// it: guard: an explicit model id is not swapped for the installed one
#[test]
fn an_explicit_model_is_not_swapped() {
    let runner = recorder(only_sdxl);
    let r = hero(
        &Project::new(),
        &runner,
        r#"{"name":"Hero","provider":"local","model":"sd15"}"#,
    );
    assert!(is_error(&r));
    has(&r, "is not installed");
    has(&r, "--model sd15");
    assert!(runner.drawn.borrow().is_empty());
}

// it: guard: nothing installed names the smallest supported model in the setup hint
#[test]
fn nothing_installed_names_the_smallest_model() {
    let runner = recorder(|_| false);
    let r = hero(
        &Project::new(),
        &runner,
        r#"{"name":"Hero","provider":"local"}"#,
    );
    assert!(is_error(&r));
    has(&r, "--model sd15");
}
