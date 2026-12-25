//! The run: validate, write the script, `unity open`, wait for the frames, give each its
//! sprite `.meta`, and leave nothing of the run behind.

use std::cell::RefCell;
use std::rc::Rc;

use async_trait::async_trait;
use sb_codeintel::agents::tools::unity::meta_file_utils::{
    AssetImporter, ImageSize, ImporterMetaOptions, write_importer_meta,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{JsString, path};
use sb_proc::host::{ErrorCode, ExecFileOptions, SystemHost, exec_file};
use sb_rt::{date_now, sleep, yield_now};
use sb_security::security::path_guard::ValidatePathOptions;

use super::script::{StyleDefaults, StyleInput, build_render_script, resolve_prerender_style};
use crate::agents::style::style_profile::{family_defaults, load_style_profile};
use crate::agents::tools::unity::sprite_generate::sprite_meta;
use crate::agents::tools::unity::tool_input::{
    MISSING_PARENTS, failed, fs_thrown, js, number_of, said, text_or, thrown, validate,
};
use crate::agents::tools::unity::unity_cli_path::{resolve_unity_cli_path, unity_cli_missing_help};
use crate::agents::tools::unity::unity_link_runner::{ExecDone, SpawnImpl};
use crate::fsx;

/// `unity_prerender_frames`.
#[derive(Clone, Default)]
pub struct PrerenderFramesTool {
    /// Stands in for `execFile`.
    exec: Option<SpawnImpl>,
}

/// Width and height from a PNG's IHDR, or nothing when the file is no readable PNG.
fn png_dimensions(file: &str) -> Option<ImageSize> {
    let bytes = fsx::read(file).ok()?;
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    // `toString("ascii")` drops the high bit of each byte.
    let chunk: Vec<u8> = bytes.get(12..16)?.iter().map(|b| b & 0x7f).collect();
    if bytes.len() < 24 || word(0)? != 0x8950_4e47 || chunk != b"IHDR" {
        return None;
    }
    let (width, height) = (word(16)?, word(20)?);
    (width > 0 && height > 0).then(|| ImageSize {
        width: f64::from(width),
        height: f64::from(height),
    })
}

fn matches(source: &str, flags: &str, text: &str) -> Result<Option<Vec<String>>, AppError> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut re = RegExp::from_str(source, flags).map_err(thrown)?;
    Ok(re.try_exec(&units).map_err(thrown)?.map(|found| {
        (0..2)
            .map(|i| String::from_utf16_lossy(found.group(&units, i).unwrap_or_default()))
            .collect()
    }))
}

/// The frames of the output directory that are this run's.
fn fresh_frames(dir: &str, launched_at: f64) -> Result<Vec<String>, AppError> {
    if !fsx::exists(dir) {
        return Ok(Vec::new());
    }
    let entries = fsx::read_dir(dir).map_err(|error| {
        fs_thrown(sb_rt::common::rename::FsError::new(
            &error,
            &format!("scandir '{dir}'"),
        ))
    })?;
    let mut frames = Vec::new();
    for entry in entries {
        if matches(r"^frame_\d+\.png$", "", &entry.name)?.is_none() {
            continue;
        }
        let file = path::join(&[dir, &entry.name]);
        if std::fs::metadata(file).is_ok_and(|found| fsx::mtime_ms(&found) >= launched_at - 2_000.0)
        {
            frames.push(entry.name);
        }
    }
    Ok(frames)
}

/// The paths and texts of one run.
struct Run {
    project: String,
    prefab_rel: JsString,
    out_rel: JsString,
    out_dir: String,
    script_path: String,
    unity_cli: String,
}

impl PrerenderFramesTool {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// With something in the place of `execFile`.
    #[must_use]
    pub fn with_exec(exec: SpawnImpl) -> Self {
        Self { exec: Some(exec) }
    }

    fn exec_file(
        &self,
        file: &str,
        args: &[String],
        options: ExecFileOptions,
        done: ExecDone,
    ) -> Result<(), AppError> {
        let started = match &self.exec {
            Some(exec) => exec(file, args, options, done),
            None => exec_file(
                &SystemHost::default(),
                file,
                args,
                options,
                move |error, _, _| done(error),
            ),
        };
        started.map_err(|error| AppError::new(error.to_string()))
    }

    /// The part under `try`; the flag says that frames were rendered.
    async fn render(
        &self,
        run: &Run,
        script: Result<String, AppError>,
    ) -> Result<(ToolExecutionResult, bool), AppError> {
        let project = run.project.as_str();
        fsx::mkdirs(&path::join(&[project, "Assets", "Editor"])).map_err(fs_thrown)?;
        fsx::write(&run.script_path, script?.as_bytes()).map_err(fs_thrown)?;

        let log_path = path::join(&[project, "prerender.log"]);
        let unity_args = format!(
            "-batchmode -executeMethod StradaPrerenderRun.Run -prefab \"{}\" -outDir \"{}\" -logFile \"{log_path}\"",
            run.prefab_rel.to_string_lossy(),
            run.out_dir
        );
        if fsx::exists(&log_path) {
            fsx::rm_force(&log_path).map_err(fs_thrown)?;
        }
        let launch_error = Rc::new(RefCell::new(String::new()));
        let heard = Rc::clone(&launch_error);
        // `unity open` is fire-and-forget: only a binary that could not be spawned is a
        // launch failure.
        self.exec_file(
            &run.unity_cli,
            &[
                "open".to_owned(),
                project.to_owned(),
                "--args".to_owned(),
                unity_args,
            ],
            ExecFileOptions::default(),
            Box::new(move |error| {
                if let Some(error) = error
                    && matches!(&error.code, ErrorCode::Name(code) if code == "ENOENT" || code == "EACCES")
                {
                    *heard.borrow_mut() = error.message;
                }
            }),
        )?;

        // The artifact is the signal, not the process, and only a fresh one: frames of an
        // earlier run are not this run's.
        let launched_at = date_now();
        let list = || fresh_frames(&run.out_dir, launched_at);
        let deadline = date_now() + 30.0 * 60_000.0;
        let mut frames: Vec<String> = Vec::new();
        let mut fail_detail = JsString::new();
        let mut render_done = false;
        let mut stable_polls = 0;
        let mut last_count = None;
        while date_now() < deadline {
            frames = list()?;
            // The editor may still be writing the rest of the arc: go on only on the
            // script's OK marker, or when the count has held for two polls.
            if !frames.is_empty() {
                stable_polls = if last_count == Some(frames.len()) {
                    stable_polls + 1
                } else {
                    0
                };
                last_count = Some(frames.len());
                if render_done || stable_polls >= 2 {
                    break;
                }
            }
            let launched = launch_error.borrow().clone();
            if !launched.is_empty() {
                fail_detail = js("Unity CLI launch failed: ");
                let said = js(&launched);
                let cut = said.units().len().min(200);
                fail_detail = JsString::from_units(
                    [
                        fail_detail.units(),
                        said.units().get(..cut).unwrap_or_default(),
                    ]
                    .concat(),
                );
                break;
            }
            // The editor can rotate the log between the check and the read; a read that
            // fails is no render failure.
            if fsx::exists(&log_path)
                && let Ok(log) = fsx::read_text(&log_path)
            {
                if log.contains("STRADA-RENDER-FAIL") {
                    let found = matches(r"STRADA-RENDER-FAIL: ([^\n]+)", "", &log)?;
                    fail_detail = js(found
                        .as_ref()
                        .and_then(|f| f.get(1))
                        .map_or("render script failed", String::as_str));
                    break;
                }
                if log.contains("STRADA-RENDER-OK") {
                    render_done = true;
                    if !frames.is_empty() {
                        break;
                    }
                }
                if matches(r"error CS\d+", "", &log)?.is_some() {
                    let found = matches(r"(error CS\d+[^\n]*)", "", &log)?;
                    let line = found
                        .as_ref()
                        .and_then(|f| f.get(1))
                        .map_or("unknown", String::as_str);
                    fail_detail = js(&format!("script compile error: {line}"));
                    break;
                }
            }
            sleep(2000.0).await;
        }
        let spawn_failed = !launch_error.borrow().is_empty();
        if frames.is_empty() && fail_detail.units().is_empty() {
            // The OK marker can land a beat before the listing catches up.
            frames = list()?;
        }
        // After a spawn failure no editor ran, so a frame there is not this run's.
        if frames.is_empty() || spawn_failed {
            // No batchmode editor is left holding the project's Library lock. The method
            // name is this run's own, so no interactive editor matches.
            let _ = self.exec_file(
                "pkill",
                &["-f".to_owned(), "StradaPrerenderRun".to_owned()],
                ExecFileOptions {
                    timeout: 10_000.0,
                    ..ExecFileOptions::default()
                },
                Box::new(|_| {}),
            );
            let mut content = js("Error: render produced no frames").units().to_vec();
            if fail_detail.units().is_empty() {
                content.extend(js(" (timed out waiting — see prerender.log)").units());
            } else {
                content.extend(js(": ").units());
                content.extend_from_slice(fail_detail.units());
            }
            return Ok((failed(JsString::from_units(content)), false));
        }
        // A meta-less PNG is imported as a plain Texture, not a Sprite. Guids are kept
        // across regenerations so bindings never churn.
        let mut retemplated = Vec::new();
        for frame in &frames {
            let frame_path = path::join(&[&run.out_dir, frame]);
            // Meta emission is best effort per frame.
            let written = write_importer_meta(
                &format!("{frame_path}.meta"),
                AssetImporter::TextureImporter,
                &|guid| sprite_meta(guid),
                ImporterMetaOptions {
                    image: png_dimensions(&frame_path),
                },
            );
            if let Ok(written) = written
                && let Some(reason) = written.reason.filter(|r| !r.is_empty())
            {
                retemplated.push(format!("{frame}: {reason}"));
            }
        }
        let mut content = js(&format!("{} frames rendered to ", frames.len()))
            .units()
            .to_vec();
        content.extend_from_slice(run.out_rel.units());
        content.extend(
            js(&format!(
                " (+ sprite .meta each): {}. Bind them as the element's sprites, one per view angle.",
                frames.join(", ")
            ))
            .units(),
        );
        if !retemplated.is_empty() {
            content.extend(
                js(&format!(
                    " Existing frame .meta re-templated (guid kept) — {}.",
                    retemplated.join("; ")
                ))
                .units(),
            );
        }
        Ok((said(JsString::from_units(content)), true))
    }
}

/// The defaults the project's own style profile gives.
fn profile_defaults(project: &str) -> StyleDefaults {
    let Some(profile) = load_style_profile(project) else {
        return StyleDefaults::default();
    };
    let family = family_defaults(&profile.family);
    let mut defaults = StyleDefaults {
        body_color: profile.palette.first().cloned(),
        outline_width: Some(profile.outline.width),
        outline_color: Some(profile.outline.color.clone()),
        width_scale: Some(profile.proportions.width_scale),
        head_scale: Some(profile.proportions.head_scale),
        shading: Some(js(&profile.shading)),
    };
    // Family defaults fill a gap of the profile, never an explicit zero.
    if !profile.outline.width.is_finite()
        && family.outline_width != 0.0
        && profile.family != "realistic"
    {
        defaults.outline_width = Some(family.outline_width);
    }
    defaults
}

/// Nothing of the one-shot run stays in the project; on success the log goes too.
fn clean_up(run: &Run, succeeded: bool) -> Result<(), sb_rt::common::rename::FsError> {
    let in_editor = |name: &str| path::join(&[&run.project, "Assets", "Editor", name]);
    fsx::rm_force(&run.script_path)?;
    fsx::rm_force(&format!("{}.meta", run.script_path))?;
    fsx::rm_force(&in_editor("StradaOutline.shader"))?;
    fsx::rm_force(&in_editor("StradaOutline.shader.meta"))?;
    if succeeded {
        fsx::rm_force(&path::join(&[&run.project, "prerender.log"]))?;
    }
    Ok(())
}

#[async_trait(?Send)]
impl IToolBase for PrerenderFramesTool {
    fn name(&self) -> String {
        "unity_prerender_frames".to_owned()
    }

    fn description(&self) -> String {
        include_str!("prerender.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        match json::parse(include_str!("prerender.schema.json")) {
            Ok(Value::Object(ref schema)) => schema.clone(),
            _ => Object::new(),
        }
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed("Error: prerendering is disabled in read-only mode"));
        }

        let prefab_rel = text_or(&input, "prefab", "")?;
        let prefab_rel = JsString::from_units(sb_js::trim_units(prefab_rel.units()).to_vec());
        if !sb_js::to_lower_case(&prefab_rel.to_string_lossy()).ends_with(".prefab") {
            return Ok(failed("Error: prefab must be a .prefab path"));
        }
        let check = validate(&context, &prefab_rel, ValidatePathOptions::default()).await?;
        if !check.valid {
            let error = check.error.as_deref().unwrap_or("prefab path invalid");
            return Ok(failed(format!("Error: {error}").as_str()));
        }
        if !fsx::exists(&check.full_path) {
            return Ok(failed(
                format!("Error: prefab not found: {}", prefab_rel.to_string_lossy()).as_str(),
            ));
        }

        // A directory per prefab, or a second one succeeds at once on the first one's frames.
        let prefab_path = prefab_rel.to_string_lossy();
        let base = path::basename(&prefab_path);
        // `replace(/\.prefab$/i, "")`: the seven units of the extension.
        let units: Vec<u16> = base.encode_utf16().collect();
        let base = if matches(r"\.prefab$", "i", base)?.is_some() {
            String::from_utf16_lossy(
                units
                    .get(..units.len().saturating_sub(7))
                    .unwrap_or_default(),
            )
        } else {
            base.to_owned()
        };
        let fallback = format!("Assets/Art/Prerendered/{base}");
        let out_rel = text_or(&input, "outDir", &fallback)?;
        let slashed = out_rel.to_string_lossy().replace('\\', "/");
        if matches(r"^Assets([/\\]|$)", "i", &slashed)?.is_none() && out_rel != js("Assets") {
            return Ok(failed("Error: outDir must be under Assets/"));
        }
        let out_check = validate(&context, &out_rel, MISSING_PARENTS).await?;
        if !out_check.valid {
            let error = out_check.error.as_deref().unwrap_or("outDir invalid");
            return Ok(failed(format!("Error: {error}").as_str()));
        }

        // After the input, so that a bad one gets its own answer on every machine.
        let unity_cli = resolve_unity_cli_path();
        if !fsx::exists(&unity_cli) {
            return Ok(failed(
                format!(
                    "Error: Unity CLI not found at {unity_cli} — the Hub-launched editor is required for rendering. {}",
                    unity_cli_missing_help()
                )
                .as_str(),
            ));
        }
        fsx::mkdirs(&out_check.full_path).map_err(fs_thrown)?;

        // An absent input stays `NaN`, so that the profile and then the default can answer.
        let number = |key: &str| number_of(input.get(key));
        let explicit = |key: &str| {
            input
                .get(key)
                .filter(|v| !matches!(v, Value::Undefined))
                .cloned()
        };
        let style_input = StyleInput {
            outline_width: number("outlineWidth")?,
            width_scale: number("widthScale")?,
            head_scale: number("headScale")?,
            body_color: explicit("bodyColor"),
            outline_color: explicit("outlineColor"),
        };
        // `await import("../../style/style-profile.js")`
        yield_now().await;
        let style =
            resolve_prerender_style(&style_input, &profile_defaults(&context.project_path))?;

        let script_check = validate(
            &context,
            &js("Assets/Editor/StradaPrerenderRun.cs"),
            MISSING_PARENTS,
        )
        .await?;
        if !script_check.valid {
            let error = script_check
                .error
                .as_deref()
                .unwrap_or("script path invalid");
            return Ok(failed(format!("Error: {error}").as_str()));
        }

        let run = Run {
            project: context.project_path.clone(),
            prefab_rel,
            out_rel,
            out_dir: out_check.full_path,
            script_path: script_check.full_path,
            unity_cli,
        };
        let outcome = self.render(&run, build_render_script(&style)).await;
        let (result, succeeded) = outcome.unwrap_or_else(|error| {
            (
                failed(format!("Error: prerender failed: {}", error.message).as_str()),
                false,
            )
        });
        // Cleanup is best effort.
        let _ = clean_up(&run, succeeded);
        Ok(result)
    }
}

impl ITool for PrerenderFramesTool {}
