//! The local path: lift an image into 3D, drawing the image first when none is given.

use std::rc::Rc;

use sb_codeintel::agents::tools::unity::meta_file_utils::{
    AssetImporter, ImporterMetaOptions, write_importer_meta,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::Object;
use sb_js::{JsString, path};
use sb_rt::{start, yield_now};
use sb_security::security::path_guard::ValidatePathOptions;

use super::obj::model_meta;
use super::tool::MeshGenerateTool;
use crate::agents::style::style_profile::{describe_style_for_prompt, load_style_profile};
use crate::agents::tools::unity::generated_asset_guard::PreviousAsset;
use crate::agents::tools::unity::sprite_generate::{
    LocalRunnerLike, is_sprite_name, strip_trailing_slashes,
};
use crate::agents::tools::unity::tool_input::{
    failed, fs_thrown, given, is_under_assets, joined, js, path_refusal, said, target_path,
    text_of, text_or, validate,
};
use crate::assets_local::local_model_runner::{
    ImageOptions, LocalModelRunner, mesh_bytes_are_usable,
};
use crate::assets_local::machine;
use crate::assets_local::model_catalog::{
    LocalModelKind, LocalModelSpec, installed_model_for, probe_device, supported_models,
};
use crate::fsx;

pub(super) const DEFAULT_DIR: &str = "Assets/Art/Generated/Meshes";

/// `mkdtempSync(join(tmpdir(), "mesh-local-"))`.
fn scratch_dir() -> Result<String, AppError> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let prefix = path::join(&[&machine::tmpdir(), "mesh-local-"]);
    loop {
        let suffix: String = (0..6)
            .map(|_| {
                let at = (machine::math_random() * LETTERS.len() as f64) as usize;
                char::from(LETTERS.get(at).copied().unwrap_or(b'x'))
            })
            .collect();
        let dir = format!("{prefix}{suffix}");
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                let reason = sb_log::node_fs::reason(&e);
                return Err(AppError {
                    code: reason.split(':').next().map(str::to_owned),
                    ..AppError::new(format!("{reason}, mkdtemp '{prefix}XXXXXX'"))
                });
            }
        }
    }
}

/// `rawName.replace(/([A-Z])/g, " $1").toLowerCase().trim()` of a valid name.
fn subject_of(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_uppercase() {
            out.push(' ');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out.trim().to_owned()
}

/// The concept stage's prompt from the project's own direction, or from the name alone.
async fn concept_prompt(project: String, name: String) -> JsString {
    // `await import(...)` of the style profile.
    yield_now().await;
    let look = load_style_profile(&project)
        .map(|profile| describe_style_for_prompt(&profile))
        .unwrap_or_default();
    let mut parts = vec![js(&subject_of(&name))];
    parts.push(look);
    parts.push(js(
        "single object centered on plain background, whole object visible",
    ));
    let parts: Vec<&[u16]> = parts
        .iter()
        .filter(|part| !part.is_empty())
        .map(JsString::units)
        .collect();
    let separator: Vec<u16> = ", ".encode_utf16().collect();
    JsString::from_units(parts.join(&separator[..]))
}

impl MeshGenerateTool {
    pub(super) async fn execute_local(
        &self,
        input: &Object,
        context: &ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        // The four `await import(...)`s.
        yield_now().await;
        yield_now().await;
        yield_now().await;
        yield_now().await;
        let runner: Rc<dyn LocalRunnerLike> = match &self.options.runner {
            Some(runner) => Rc::clone(runner),
            None => Rc::new(LocalModelRunner::default()),
        };
        let device = || self.options.device.unwrap_or_else(probe_device);
        // Explicit ids go through the device-gated list.
        let gated = |id: &JsString, kind: LocalModelKind| -> Option<LocalModelSpec> {
            supported_models(device())
                .into_iter()
                .find(|m| m.id.encode_utf16().eq(id.units().iter().copied()) && m.kind == kind)
                .cloned()
        };
        // No id: the model that is installed, not the smallest the device could run.
        let installed = |kind: LocalModelKind| -> Option<LocalModelSpec> {
            match &self.options.spec_for {
                Some(spec_for) => spec_for(kind, None),
                None => {
                    installed_model_for(kind, |id| runner.is_model_installed(id), device()).cloned()
                }
            }
        };

        let Some(raw_name) = mesh_name(input)? else {
            return Ok(failed(
                "Error: name must start with a letter and contain only letters, digits, _ or -",
            ));
        };
        let dir_rel = text_or(input, "path", DEFAULT_DIR)?;
        if !is_under_assets(&dir_rel) {
            return Ok(failed("Error: path must be under Assets/"));
        }

        let model3d = match given(input, "model") {
            Some(id) => gated(&text_of(id)?, LocalModelKind::ImageTo3d),
            None => installed(LocalModelKind::ImageTo3d),
        };
        let Some(model3d) = model3d else {
            return Ok(failed(
                "Error: no local image-to-3D model for this device. Run `strada \
                 assets-local-setup` to see what your machine supports, or use provider \
                 'procedural'.",
            ));
        };
        if !runner.is_model_installed(&model3d.id) {
            return Ok(failed(
                format!(
                    "Error: {} is not installed. Run `strada assets-local-setup --model {}` first.",
                    model3d.label, model3d.id
                )
                .as_str(),
            ));
        }

        // Everything below can reject: the scratch folder goes either way.
        let scratch = scratch_dir()?;
        let lifted = self
            .lift(
                input, context, &runner, &model3d, &raw_name, &dir_rel, &scratch, &gated,
                &installed,
            )
            .await;
        // Scratch cleanup is best-effort.
        let _ = fsx::rm_recursive(&scratch);
        lifted.or_else(|error| {
            Ok(failed(
                format!(
                    "Error: local mesh generation failed: {}. Falls back available: provider \
                     'procedural' needs no local model.",
                    error.message
                )
                .as_str(),
            ))
        })
    }

    /// The original's `try` block.
    #[allow(clippy::too_many_arguments)]
    async fn lift(
        &self,
        input: &Object,
        context: &ToolContext,
        runner: &Rc<dyn LocalRunnerLike>,
        model3d: &LocalModelSpec,
        raw_name: &str,
        dir_rel: &JsString,
        scratch: &str,
        gated: &dyn Fn(&JsString, LocalModelKind) -> Option<LocalModelSpec>,
        installed: &dyn Fn(LocalModelKind) -> Option<LocalModelSpec>,
    ) -> Result<ToolExecutionResult, AppError> {
        let image_abs = if let Some(image) = given(input, "image") {
            let rel = text_of(image)?;
            let check = validate(context, &rel, ValidatePathOptions::default()).await?;
            if !check.valid {
                return Ok(path_refusal(&check, "image path invalid"));
            }
            check.full_path
        } else {
            let model2d = match given(input, "model2d") {
                Some(id) => gated(&text_of(id)?, LocalModelKind::TextToImage),
                None => installed(LocalModelKind::TextToImage),
            };
            let model2d = match model2d {
                Some(spec) if runner.is_model_installed(&spec.id) => spec,
                other => {
                    let id = other.map_or_else(|| "sd15".to_owned(), |spec| spec.id);
                    return Ok(failed(
                        format!(
                            "Error: no image given and no local 2D model installed for the \
                             concept stage. Pass an image, or run `strada assets-local-setup \
                             --model {id}`."
                        )
                        .as_str(),
                    ));
                }
            };
            let prompt = match given(input, "prompt") {
                Some(prompt) => text_of(prompt)?,
                None => {
                    let (project, name) = (context.project_path.clone(), raw_name.to_owned());
                    start(concept_prompt(project, name)).await
                }
            };
            let image_abs = path::join(&[scratch, &format!("{raw_name}-concept.png")]);
            let options = ImageOptions {
                negative: Some(js("blurry, watermark, text, multiple objects, cropped")),
                size: Some(512.0),
                ..ImageOptions::default()
            };
            let drawn = runner
                .text_to_image(model2d, prompt, image_abs.clone(), options)
                .await
                .map_err(|error| AppError::new(error.to_string()))?;
            if !drawn.ok {
                return Ok(failed(joined(&[
                    &js("Error: concept stage failed: "),
                    &drawn.detail,
                ])));
            }
            image_abs
        };

        let rel_file = joined(&[
            &strip_trailing_slashes(dir_rel),
            &js(&format!("/{raw_name}.obj")),
        ]);
        let full_path = match target_path(context, &rel_file, dir_rel).await? {
            Ok(full_path) => full_path,
            Err(refusal) => return Ok(refusal),
        };
        fsx::mkdirs(&path::dirname(&full_path)).map_err(fs_thrown)?;

        // The previous pair is kept until the lift is known good.
        let mut previous = PreviousAsset::new(&full_path).map_err(fs_thrown)?;
        // Meta before art: a torn pair must fail toward an orphan meta.
        write_importer_meta(
            &format!("{full_path}.meta"),
            AssetImporter::ModelImporter,
            &model_meta,
            ImporterMetaOptions::default(),
        )
        .map_err(|error| AppError::new(error.to_string()))?;
        let lifted = runner
            .image_to_mesh(model3d.clone(), image_abs, full_path)
            .await
            .map_err(|error| AppError::new(error.to_string()))?;
        if !lifted.ok {
            previous.restore().map_err(fs_thrown)?;
            return Ok(failed(joined(&[
                &js("Error: image-to-3D failed: "),
                &lifted.detail,
                &js(" The previous mesh and its .meta (if any) were kept."),
            ])));
        }
        previous.commit();
        Ok(said(joined(&[
            &js(&format!(
                "Mesh written by local image-to-3D ({}): ",
                model3d.label
            )),
            &rel_file,
            &js(
                " (+ .meta). Unity imports it as a model on next refresh. Place it on a child of \
                 the element's prefab — an unreferenced mesh draws nothing.",
            ),
        ])))
    }
}

/// The mesh this call would write, when one is already there and usable.
pub(super) fn existing_mesh_path(
    project_path: &str,
    input: &Object,
) -> Result<Option<JsString>, AppError> {
    let Some(raw_name) = mesh_name(input)? else {
        return Ok(None);
    };
    let dir_rel = strip_trailing_slashes(&text_or(input, "path", DEFAULT_DIR)?);
    let rel = joined(&[&dir_rel, &js(&format!("/{raw_name}.obj"))]);
    let full = path::join(&[project_path, &rel.to_string_lossy()]);
    // An absent file is the same answer: nothing to keep.
    let usable = fsx::read(&full).is_ok_and(|bytes| mesh_bytes_are_usable(&full, &bytes).is_ok());
    Ok(usable.then_some(rel))
}

/// The trimmed name, when `/^[A-Za-z][\w-]{0,40}$/` accepts it (the sprite tool's rule).
pub(super) fn mesh_name(input: &Object) -> Result<Option<String>, AppError> {
    let raw = text_or(input, "name", "")?;
    let name = JsString::from_units(sb_js::trim_units(raw.units()).to_vec());
    Ok(is_sprite_name(&name).then(|| name.to_string_lossy()))
}
