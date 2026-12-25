//! `sprite-generate.test.ts`, "regeneration keeps an authored sprite .meta (audit A5 / D56)".

#![allow(clippy::unwrap_used)]

mod sprite_common;

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::{Task, start};
use sb_unity::agents::tools::unity::sprite_generate::{
    GeneratorOptions, LocalRunnerLike, SpriteGenerateTool, encode_png, sprite_meta,
};
use sb_unity::assets_local::local_model_runner::{ImageOptions, Outcome, RunnerError};
use sb_unity::assets_local::model_catalog::{LOCAL_MODEL_CATALOG, LocalModelKind, LocalModelSpec};
use sprite_common::{Project, execute, is_error, procedural_tool, said};

const GUID: &str = "abcdefabcdefabcdefabcdefabcdef12";
const META: &str = "Assets/Art/Generated/Hero.png.meta";

/// The tool's own template with PPU 16, a bottom-left-ish pivot and two slices authored into it.
fn authored() -> String {
    let meta = sprite_meta(GUID);
    let mut out = meta.clone();
    for (from, to) in [
        ("spritePixelsToUnits: 100", "spritePixelsToUnits: 16"),
        (
            "spritePivot: {x: 0.5, y: 0.5}",
            "spritePivot: {x: 0.25, y: 0}",
        ),
        (
            "    sprites: []",
            "    sprites:\n    - name: Hero_0\n      rect: {x: 0, y: 0, width: 32, height: 32}\n    - name: Hero_1\n      rect: {x: 32, y: 0, width: 32, height: 32}",
        ),
    ] {
        assert!(out.contains(from), "the template has no {from:?}");
        out = out.replacen(from, to, 1);
    }
    out
}

fn project_with(meta: &str) -> Project {
    let project = Project::new();
    project.mkdir("Assets/Art/Generated");
    project.put(META, meta);
    project
}

fn regenerate(project: &Project, input: &str) -> String {
    let result = execute(&procedural_tool(), input, project.context());
    assert!(!is_error(&result), "{}", said(&result));
    said(&result)
}

fn expect_authored_kept(project: &Project) {
    let meta = project.text(META);
    assert_eq!(meta, authored());
    assert!(meta.contains("spritePixelsToUnits: 16"));
    assert!(meta.contains("spritePivot: {x: 0.25, y: 0}"));
    assert!(meta.contains("name: Hero_1"));
    assert!(meta.contains(&format!("guid: {GUID}")));
}

#[test]
fn procedural_regeneration_keeps_ppu_pivot_and_both_slices() {
    let project = project_with(&authored());
    regenerate(&project, r#"{"name":"Hero"}"#);
    expect_authored_kept(&project);
}

/// A local model that notes the meta it finds, then writes a 64² noise PNG.
struct Painter {
    meta_at_draw_time: Rc<RefCell<String>>,
}

impl LocalRunnerLike for Painter {
    fn is_model_installed(&self, _model_id: &str) -> bool {
        true
    }

    fn text_to_image(
        &self,
        _spec: LocalModelSpec,
        _prompt: JsString,
        out_path: String,
        _options: ImageOptions,
    ) -> Task<Result<Outcome, RunnerError>> {
        let seen = self.meta_at_draw_time.clone();
        start(async move {
            *seen.borrow_mut() = std::fs::read_to_string(format!("{out_path}.meta")).unwrap();
            // Noise, so the draw is not judged blank.
            let mut seed: u32 = 3;
            let rgba: Vec<u8> = (0..64 * 64 * 4)
                .map(|i| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
                    if i % 4 == 3 { 255 } else { (seed & 0xff) as u8 }
                })
                .collect();
            std::fs::write(&out_path, encode_png(64, 64, &rgba).unwrap()).unwrap();
            Ok(Outcome {
                ok: true,
                detail: out_path.as_str().into(),
            })
        })
    }

    fn image_to_mesh(
        &self,
        _spec: LocalModelSpec,
        _image_path: String,
        _out_path: String,
    ) -> Task<Result<Outcome, RunnerError>> {
        start(async {
            Ok(Outcome {
                ok: false,
                detail: "unused".into(),
            })
        })
    }
}

fn stub_spec() -> LocalModelSpec {
    let mut spec = LOCAL_MODEL_CATALOG
        .iter()
        .find(|m| m.kind == LocalModelKind::TextToImage)
        .unwrap()
        .clone();
    spec.id = "sd15".to_owned();
    spec.label = "stub".to_owned();
    spec.weights_ref = "stub".to_owned();
    spec
}

#[test]
fn local_regeneration_writes_the_authored_meta_before_the_draw() {
    let project = project_with(&authored());
    let meta_at_draw_time = Rc::new(RefCell::new(String::new()));
    let tool = SpriteGenerateTool::new(GeneratorOptions {
        local_available: Rc::new(|_| true),
        runner: Some(Rc::new(Painter {
            meta_at_draw_time: meta_at_draw_time.clone(),
        })),
        spec_for: Some(Rc::new(|_, _| Some(stub_spec()))),
        device: None,
    });
    let result = execute(
        &tool,
        r#"{"name":"Hero","provider":"local"}"#,
        project.context(),
    );
    let content = said(&result);
    assert!(
        content.contains("Sprite written by local diffusion"),
        "{content}"
    );
    assert_eq!(*meta_at_draw_time.borrow(), authored());
    expect_authored_kept(&project);
}

#[test]
fn a_sprite_mode_0_meta_is_regenerated_as_a_single_sprite_the_rest_kept() {
    let template = sprite_meta(GUID);
    let no_sprite = template
        .replacen("spriteMode: 1", "spriteMode: 0", 1)
        .replacen("spritePixelsToUnits: 100", "spritePixelsToUnits: 16", 1);
    assert!(no_sprite.contains("spriteMode: 0") && no_sprite.contains("spritePixelsToUnits: 16"));
    let project = project_with(&no_sprite);
    let content = regenerate(&project, r#"{"name":"Hero"}"#);
    let meta = project.text(META);
    assert!(meta.contains("spriteMode: 1"), "{meta}");
    assert!(meta.contains("spritePixelsToUnits: 16"), "{meta}");
    assert!(meta.contains(&format!("guid: {GUID}")), "{meta}");
    assert!(!content.contains("re-templated"), "{content}");
}

#[test]
fn a_sheet_whose_slices_no_longer_fit_gets_the_template_guid_kept_and_says_so() {
    let from = "rect: {x: 32, y: 0, width: 32, height: 32}";
    let authored = authored();
    assert!(authored.contains(from));
    let wide = authored.replacen(from, "rect: {x: 512, y: 0, width: 512, height: 512}", 1);
    let project = project_with(&wide);
    let content = regenerate(&project, r#"{"name":"Hero","size":64}"#);
    assert_eq!(project.text(META), sprite_meta(GUID));
    assert!(content.contains("re-templated (guid kept)"), "{content}");
    assert!(
        content.contains("no longer fit the regenerated 64×64 image"),
        "{content}"
    );
}

#[test]
fn a_meta_of_the_wrong_importer_type_is_replaced_by_the_sprite_template_guid_kept() {
    let project = project_with(&format!(
        "fileFormatVersion: 2\nguid: {GUID}\nDefaultImporter:\n  externalObjects: {{}}\n"
    ));
    regenerate(&project, r#"{"name":"Hero"}"#);
    assert_eq!(project.text(META), sprite_meta(GUID));
}
