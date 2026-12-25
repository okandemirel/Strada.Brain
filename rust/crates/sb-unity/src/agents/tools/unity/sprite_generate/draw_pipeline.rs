//! The three draws: one by the local model, a batch, and the procedural placeholder.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_codeintel::agents::tools::unity::meta_file_utils::{
    AssetImporter, ImageSize, ImporterMetaOptions, ImporterMetaResult, MetaError,
    write_importer_meta,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{Object, Value};
use sb_js::{JsString, path};
use sb_rt::common::rename::FsError;
use sb_rt::{start, yield_now};
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};
use sha2::{Digest, Sha256};

use super::meta::sprite_meta;
use super::png::encode_png;
use super::prompt::{default_negative, default_prompt};
use super::provider::LocalRunnerLike;
use super::raster::{
    FinishOptions, MESH_SHAPE_ALIASES, OBJECT_PROTOTYPE_KEYS, Rgb, SPRITE_SHAPES, color_from_name,
    finish_grid, grid_to_rgba, name_hash, parse_hex_color, render_shape, shape_from_name,
};
use super::target::{SameStemPlaceholder, find_same_stem_placeholder, split_sprite_target};
use super::tool::{
    Answer, DEFAULT_DIR, SPRITE_BATCH_MAX, SpriteGenerateTool, failed, given, given_text,
    is_sprite_name, is_true, is_under_assets, joined, js, said, text_of, text_or,
};
use crate::agents::style::style_profile::load_style_profile;
use crate::agents::tools::unity::generated_asset_guard::{
    PreviousAsset, outside_assets_error, unusable_sprite_reason,
};
use crate::agents::tools::unity::procedural_overwrite::{kept_art_refusal, stamp_procedural};
use crate::assets_local::local_model_runner::{BatchJob, ImageOptions, LocalModelRunner};
use crate::assets_local::machine::math_random;
use crate::assets_local::model_catalog::{
    LocalModelKind, LocalModelSpec, installed_model_for, probe_device, supported_models,
};
use crate::fsx;

/// One sprite asked for.
#[derive(Clone)]
pub(super) struct Request {
    pub input: Object,
    pub context: ToolContext,
    pub name: String,
    pub dir_rel: JsString,
}

impl Request {
    fn rel_file(&self) -> JsString {
        rel_file(&self.dir_rel, &self.name)
    }
}

/// `dir.replace(/[/\\]+$/, "")`.
pub(super) fn strip_trailing_slashes(dir: &JsString) -> JsString {
    let mut units = dir.units();
    while let [rest @ .., last] = units {
        if *last != u16::from(b'/') && *last != u16::from(b'\\') {
            break;
        }
        units = rest;
    }
    JsString::from_units(units.to_vec())
}

fn rel_file(dir: &JsString, name: &str) -> JsString {
    joined(&[&strip_trailing_slashes(dir), &js(&format!("/{name}.png"))])
}

struct Checked {
    valid: bool,
    full_path: String,
    error: Option<String>,
}

impl Checked {
    fn refusal(&self) -> &str {
        self.error.as_deref().unwrap_or("path validation failed")
    }
}

/// `await validatePath(projectPath, relFile, { allowMissingParents: true })`.
async fn check_path(context: &ToolContext, rel: &JsString) -> Result<Checked, AppError> {
    let (project, asked) = (context.project_path.clone(), rel.to_string_lossy());
    let found = start(async move {
        let options = ValidatePathOptions {
            allow_missing_parents: true,
            ..ValidatePathOptions::default()
        };
        validate_path(&project, &asked, options).await
    })
    .await
    .map_err(|error| AppError {
        name: format!("{:?}", error.kind),
        ..AppError::new(error.message)
    })?;
    Ok(Checked {
        valid: found.valid,
        full_path: found.full_path,
        error: found.error,
    })
}

fn is_placeholder_grade(full_path: &str) -> bool {
    sb_verify::agents::autonomy::built_as_specified::is_placeholder_grade_png(full_path)
}

/// Whether a drawn sprite is already where this one would go.
pub(super) async fn existing_drawn_art(request: &Request) -> Result<bool, AppError> {
    let existing = check_path(&request.context, &request.rel_file()).await?;
    Ok(existing.valid
        && fsx::exists(&existing.full_path)
        && !is_placeholder_grade(&existing.full_path))
}

fn io(error: FsError) -> AppError {
    AppError {
        code: Some(error.code.to_string()),
        ..AppError::new(error.message)
    }
}

/// `writeImporterMeta(`${fullPath}.meta`, "TextureImporter", spriteMeta, { image })`.
fn write_meta(full_path: &str, side: u32) -> Result<ImporterMetaResult, MetaError> {
    let side = f64::from(side);
    write_importer_meta(
        &format!("{full_path}.meta"),
        AssetImporter::TextureImporter,
        &sprite_meta,
        ImporterMetaOptions {
            image: Some(ImageSize {
                width: side,
                height: side,
            }),
        },
    )
}

fn retemplated(written: &ImporterMetaResult) -> Option<&str> {
    written.reason.as_deref().filter(|r| !r.is_empty())
}

fn background_kept(detail: &JsString) -> bool {
    detail.to_string_lossy().contains("background kept")
}

/// The pixels of one draw, as `sha256` sees the file.
fn digest_of(file: &str) -> Option<[u8; 32]> {
    fsx::read(file)
        .ok()
        .map(|bytes| Sha256::digest(bytes).into())
}

/// The options every draw of a call shares.
fn image_options(input: &Object, negative: &JsString, seed: Option<f64>) -> ImageOptions {
    ImageOptions {
        negative: Some(negative.clone()),
        size: Some(512.0),
        // Sprites are game assets: cut the subject out instead of trusting the model to honour
        // "white background".
        remove_background: Some(!is_true(input, "keepBackground")),
        seed,
        ..ImageOptions::default()
    }
}

struct Job {
    name: String,
    rel_file: JsString,
    full_path: String,
    prompt: JsString,
}

impl Job {
    fn batch(&self, negative: &JsString, seed: Option<f64>) -> BatchJob {
        BatchJob {
            prompt: self.prompt.clone(),
            out: self.full_path.clone(),
            negative: Some(negative.clone()),
            seed,
        }
    }
}

struct Item {
    name: JsString,
    dir: JsString,
    prompt: Option<JsString>,
}

/// `(raw ?? {})` read as an item: the target under any of the names a model reaches for.
fn item_of(raw: &Value, batch_dir: &JsString) -> Item {
    let empty = Object::new();
    let item = match raw {
        Value::Object(item) => item,
        _ => &empty,
    };
    let target = ["name", "path", "file", "target", "sprite"]
        .iter()
        .find_map(|key| match item.get(*key) {
            Some(Value::String(s)) if !sb_js::trim_units(s.units()).is_empty() => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let (name, dir) = split_sprite_target(&target, batch_dir);
    let prompt = match item.get("prompt") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    Item { name, dir, prompt }
}

/// `names.map((m) => JSON.stringify(m.name)).join(", ")`.
fn quoted(items: &[Item]) -> JsString {
    let mut out = JsString::new();
    for (at, item) in items.iter().enumerate() {
        if at > 0 {
            out.push_str(", ");
        }
        let text = sb_js::json::stringify(&Value::String(item.name.clone())).unwrap_or_default();
        out.push_str(&text);
    }
    out
}

/// What a batch drew.
#[derive(Default)]
struct Drawn {
    written: HashSet<String>,
    kept_background: HashSet<String>,
    detail: JsString,
    run_ok: bool,
}

impl SpriteGenerateTool {
    fn runner(&self) -> Rc<dyn LocalRunnerLike> {
        self.options
            .runner
            .clone()
            .unwrap_or_else(|| Rc::new(LocalModelRunner::default()))
    }

    /// Explicit ids go through the device-gated list too; with no id, the model that is
    /// installed is used, not the smallest one the device could run.
    fn spec(
        &self,
        runner: &Rc<dyn LocalRunnerLike>,
        model_id: Option<&JsString>,
    ) -> Option<LocalModelSpec> {
        let kind = LocalModelKind::TextToImage;
        if let Some(spec_for) = &self.options.spec_for {
            let id = model_id.map(JsString::to_string_lossy);
            return spec_for(kind, id.as_deref());
        }
        let device = self.options.device.unwrap_or_else(probe_device);
        match model_id.filter(|id| !id.is_empty()) {
            Some(id) => supported_models(device)
                .into_iter()
                .find(|m| *id == js(&m.id) && m.kind == kind)
                .cloned(),
            None => installed_model_for(kind, |id| runner.is_model_installed(id), device).cloned(),
        }
    }

    /// The open-weights path: a local diffusion model draws the sprite.
    pub(super) async fn execute_local(&self, request: &Request) -> Answer {
        // `await import(...)` of the runner and of the catalog.
        yield_now().await;
        yield_now().await;
        let Request {
            input,
            context,
            name,
            dir_rel,
        } = request;

        let runner = self.runner();
        let model_id = given_text(input, "model")?;
        let Some(spec) = self.spec(&runner, model_id.as_ref()) else {
            return Ok(failed(
                "Error: no local text-to-image model available for this device. Run `strada \
                 assets-local-setup` to see what your machine supports, or use provider \
                 'procedural'.",
            ));
        };
        if !runner.is_model_installed(&spec.id) {
            return Ok(failed(
                format!(
                    "Error: {} is not installed. Run `strada assets-local-setup --model {}` first \
                     (or pick provider 'procedural').",
                    spec.label, spec.id
                )
                .as_str(),
            ));
        }

        let relative = request.rel_file();
        let checked = check_path(context, &relative).await?;
        if !checked.valid {
            return Ok(failed(format!("Error: {}", checked.refusal()).as_str()));
        }
        if let Some(outside) =
            outside_assets_error(&context.project_path, &checked.full_path, dir_rel)
        {
            return Ok(failed(outside));
        }

        let prompt = match given_text(input, "prompt")? {
            Some(prompt) => prompt,
            None => {
                let (name, project) = (name.clone(), context.project_path.clone());
                start(default_prompt(name, project)).await
            }
        };
        let negative = match given_text(input, "negative")? {
            Some(negative) => negative,
            None => {
                let project = context.project_path.clone();
                let keep = is_true(input, "keepBackground");
                js(&start(default_negative(project, keep)).await)
            }
        };

        // The previous pair (if any) is kept until the new draw is known good.
        let mut previous = PreviousAsset::new(&checked.full_path).map_err(io)?;
        let asked = LocalDraw {
            input,
            runner,
            spec,
            relative,
            full_path: checked.full_path,
            prompt,
            negative,
        };
        match asked.draw(&mut previous).await {
            Ok(answer) => Ok(answer),
            Err(message) => {
                previous.restore().map_err(io)?;
                Ok(failed(
                    format!("Error: local sprite generation failed: {message}").as_str(),
                ))
            }
        }
    }
}

struct LocalDraw<'a> {
    input: &'a Object,
    runner: Rc<dyn LocalRunnerLike>,
    spec: LocalModelSpec,
    relative: JsString,
    full_path: String,
    prompt: JsString,
    negative: JsString,
}

impl LocalDraw<'_> {
    /// The `try` block; `Err` is the message of what it threw.
    async fn draw(self, previous: &mut PreviousAsset) -> Result<ToolExecutionResult, String> {
        // Meta before art: art without meta gets a random guid and imports as a plain Texture.
        let written = write_meta(&self.full_path, 512).map_err(|e| e.to_string())?;
        let meta_note = retemplated(&written).map_or_else(String::new, |reason| {
            format!(" The existing .meta was re-templated (guid kept): {reason}.")
        });
        let seed = match self.input.get("seed") {
            Some(Value::Number(seed)) if seed.is_finite() => Some(seed.floor()),
            _ => None,
        };
        let draw = |seed| {
            self.runner.text_to_image(
                self.spec.clone(),
                self.prompt.clone(),
                self.full_path.clone(),
                image_options(self.input, &self.negative, seed),
            )
        };
        let real = |previous: &PreviousAsset, yes: &'static str, no: &'static str| {
            if previous.existing_is_real_art() {
                yes
            } else {
                no
            }
        };
        let mut result = draw(seed).await.map_err(|e| e.0)?;
        if !result.ok {
            previous.restore().map_err(|e| e.message)?;
            return Ok(failed(joined(&[
                &js("Error: local diffusion failed: "),
                &result.detail,
                &js(real(
                    previous,
                    " The previous drawn sprite and its .meta were kept.",
                    "",
                )),
            ])));
        }
        // A runner that exited 0 without writing leaves the previous image in place.
        if previous.unchanged_since_backup() {
            previous.restore().map_err(|e| e.message)?;
            return Ok(failed(joined(&[
                &js("Error: local diffusion reported success but "),
                &self.relative,
                &js(
                    " is byte-for-byte what was already there — nothing was drawn. Change the \
                     prompt and try again.",
                ),
            ])));
        }
        // The model can return a blank: measured, with one differently-seeded retry.
        let mut unusable = unusable_sprite_reason(&self.full_path).map(|why| js(&why));
        if unusable.is_some() {
            let again = draw(Some(seed.unwrap_or(0.0) + 1.0))
                .await
                .map_err(|e| e.0)?;
            unusable = if again.ok {
                result = again;
                unusable_sprite_reason(&self.full_path).map(|why| js(&why))
            } else {
                Some(joined(&[&js("the retry failed: "), &again.detail]))
            };
            if let Some(why) = &unusable {
                previous.restore().map_err(|e| e.message)?;
                return Ok(failed(joined(&[
                    &js("Error: local diffusion drew nothing usable for "),
                    &self.relative,
                    &js(" twice ("),
                    why,
                    &js("). "),
                    &js(real(
                        previous,
                        "The previous drawn sprite was kept. ",
                        "Nothing was kept. ",
                    )),
                    &js(
                        "Change the prompt (name the subject plainly, drop style words) and try \
                         again.",
                    ),
                ])));
            }
        }
        previous.commit();
        let kept = if background_kept(&result.detail) {
            "Background KEPT: the cut-out was empty, so this sprite carries the model's \
             background. "
        } else {
            ""
        };
        Ok(said(joined(&[
            &js(&format!(
                "Sprite written by local diffusion ({}): ",
                self.spec.label
            )),
            &self.relative,
            &js(" (+ .meta). "),
            &js(kept),
            &js(
                "Unity imports it as a Sprite on next refresh. Bind it to the element's prefab \
                 now — an unreferenced sprite draws nothing.",
            ),
            &js(&meta_note),
        ])))
    }
}

struct Batch {
    input: Object,
    runner: Rc<dyn LocalRunnerLike>,
    spec: LocalModelSpec,
    negative: JsString,
    jobs: Vec<Job>,
    refused: Vec<JsString>,
    asked: usize,
    malformed_note: JsString,
}

impl SpriteGenerateTool {
    /// Many sprites, one model load.
    pub(super) async fn execute_batch(
        self,
        input: Object,
        context: ToolContext,
        local: bool,
    ) -> Answer {
        let batch_dir = text_or(&input, "path", DEFAULT_DIR)?;
        let raw: &[Value] = match input.get("batch") {
            Some(Value::Array(raw)) => raw,
            _ => &[],
        };
        let mut items: Vec<Item> = raw.iter().map(|raw| item_of(raw, &batch_dir)).collect();
        let same_stem = |item: &Item| {
            if is_sprite_name(&item.name) {
                find_same_stem_placeholder(
                    &context.project_path,
                    &item.name.to_string_lossy(),
                    &item.dir,
                )
            } else {
                SameStemPlaceholder::None
            }
        };
        for item in &mut items {
            if let SameStemPlaceholder::One { dir_rel, .. } = same_stem(item) {
                item.dir = js(&dir_rel);
            }
        }
        for item in &items {
            if let SameStemPlaceholder::Many { matches } = same_stem(item) {
                return Ok(failed(joined(&[
                    &js("Error: batch item \""),
                    &item.name,
                    &js(&format!(
                        "\" names {} existing placeholders — pass the full path of the one to \
                         replace: {}",
                        matches.len(),
                        matches.join(", ")
                    )),
                ])));
            }
        }
        if items.is_empty() {
            return Ok(failed("Error: batch is empty"));
        }
        if items.len() > SPRITE_BATCH_MAX {
            return Ok(failed(
                format!(
                    "Error: batch holds {} sprites; the limit is {SPRITE_BATCH_MAX} per call — \
                     split it.",
                    items.len()
                )
                .as_str(),
            ));
        }
        // One malformed item does not cost the others their turn.
        let (items, malformed): (Vec<Item>, Vec<Item>) =
            items.into_iter().partition(|i| is_sprite_name(&i.name));
        if items.is_empty() {
            return Ok(failed(joined(&[
                &js(
                    "Error: no usable batch item — every name must start with a letter and \
                     contain only letters, digits, _ or - (got: ",
                ),
                &quoted(&malformed),
                &js(")"),
            ])));
        }
        let malformed_note = if malformed.is_empty() {
            JsString::new()
        } else {
            joined(&[
                &js(&format!(
                    "\n{} item(s) skipped — name must start with a letter and contain only \
                     letters, digits, _ or -: ",
                    malformed.len()
                )),
                &quoted(&malformed),
            ])
        };
        // One file per name.
        let mut seen = HashSet::new();
        let mut duplicates: Vec<String> = Vec::new();
        for item in &items {
            let key = joined(&[&item.dir, &js("/"), &item.name]);
            if !seen.insert(key) {
                let name = item.name.to_string_lossy();
                if !duplicates.contains(&name) {
                    duplicates.push(name);
                }
            }
        }
        if !duplicates.is_empty() {
            return Ok(failed(
                format!(
                    "Error: batch names repeat ({}) — one sprite per name.",
                    duplicates.join(", ")
                )
                .as_str(),
            ));
        }
        if items.iter().any(|item| !is_under_assets(&item.dir)) {
            return Ok(failed("Error: path must be under Assets/"));
        }
        if !local {
            // Each one through the single path, so every refusal and note is the same.
            let mut lines: Vec<JsString> = Vec::new();
            for item in &items {
                let mut one = input.clone();
                one.insert("batch", Value::Undefined);
                one.insert("name", Value::String(item.name.clone()));
                one.insert("path", Value::String(item.dir.clone()));
                let result = start(self.clone().run(one, context.clone())).await?;
                let mark = if result.is_error == Some(true) {
                    "FAILED — "
                } else {
                    ""
                };
                lines.push(joined(&[
                    &item.name,
                    &js(": "),
                    &js(mark),
                    &result.content.slice(0, Some(400)),
                ]));
            }
            let every_failed = lines.iter().all(|l| l.to_string_lossy().contains("FAILED"));
            return Ok(ToolExecutionResult {
                is_error: Some(every_failed),
                ..said(joined(&[&join_lines(&lines), &malformed_note]))
            });
        }

        // `await import(...)` of the runner and of the catalog.
        yield_now().await;
        yield_now().await;
        let runner = self.runner();
        let model_id = given_text(&input, "model")?;
        let Some(spec) = self.spec(&runner, model_id.as_ref()) else {
            return Ok(failed(
                "Error: no local text-to-image model available for this device.",
            ));
        };
        if !runner.is_model_installed(&spec.id) {
            return Ok(failed(
                format!(
                    "Error: {} is not installed. Run `strada assets-local-setup --model {}` first.",
                    spec.label, spec.id
                )
                .as_str(),
            ));
        }
        let negative = match given_text(&input, "negative")? {
            Some(negative) => negative,
            None => {
                let project = context.project_path.clone();
                let keep = is_true(&input, "keepBackground");
                js(&start(default_negative(project, keep)).await)
            }
        };
        let mut jobs: Vec<Job> = Vec::new();
        let mut refused: Vec<JsString> = Vec::new();
        for item in &items {
            let name = item.name.to_string_lossy();
            let relative = rel_file(&item.dir, &name);
            let checked = check_path(&context, &relative).await?;
            if !checked.valid {
                refused.push(js(&format!("{name}: {}", checked.refusal())));
                continue;
            }
            if let Some(outside) =
                outside_assets_error(&context.project_path, &checked.full_path, &batch_dir)
            {
                refused.push(joined(&[&js(&format!("{name}: ")), &outside]));
                continue;
            }
            let prompt = match &item.prompt {
                Some(prompt) => prompt.clone(),
                None => {
                    let (name, project) = (name.clone(), context.project_path.clone());
                    start(default_prompt(name, project)).await
                }
            };
            jobs.push(Job {
                name,
                rel_file: relative,
                full_path: checked.full_path,
                prompt,
            });
        }
        if jobs.is_empty() {
            return Ok(failed(joined(&[
                &js("Error: nothing to draw —\n"),
                &join_lines(&refused),
            ])));
        }
        // Every job's previous pair is kept until its new draw is known good.
        let mut previous: Vec<(String, PreviousAsset)> = Vec::new();
        for job in &jobs {
            let kept = PreviousAsset::new(&job.full_path).map_err(io)?;
            match previous.iter_mut().find(|(own, _)| *own == job.full_path) {
                Some((_, slot)) => *slot = kept,
                None => previous.push((job.full_path.clone(), kept)),
            }
        }
        let batch = Batch {
            input,
            runner,
            spec,
            negative,
            jobs,
            refused,
            asked: items.len(),
            malformed_note,
        };
        match batch.draw(&mut previous).await {
            Ok(answer) => Ok(answer),
            Err(message) => {
                // Whatever this call cannot finish is put back, never left torn.
                for (_, kept) in &mut previous {
                    kept.restore().map_err(io)?;
                }
                Ok(failed(
                    format!(
                        "Error: local batch failed: {message}. Nothing from this call was kept; \
                         previous sprites are untouched."
                    )
                    .as_str(),
                ))
            }
        }
    }
}

fn join_lines(lines: &[JsString]) -> JsString {
    let mut out = JsString::new();
    for (at, line) in lines.iter().enumerate() {
        if at > 0 {
            out.push_str("\n");
        }
        out.push(line);
    }
    out
}

impl Batch {
    /// Draws every job once, with the runner's batch or one by one.
    async fn first_draw(&self) -> Result<Drawn, String> {
        let options = image_options(&self.input, &self.negative, None);
        // Only files this call produced count: the file's mtime changed since it began.
        let before: HashMap<&str, f64> = self
            .jobs
            .iter()
            .filter_map(|j| Some((j.full_path.as_str(), fsx::modified(&j.full_path)?)))
            .collect();
        let produced = |full_path: &str| {
            fsx::modified(full_path)
                .is_some_and(|now| before.get(full_path).is_none_or(|prior| now != *prior))
        };
        let listed: Vec<BatchJob> = self
            .jobs
            .iter()
            .map(|j| j.batch(&self.negative, None))
            .collect();
        if let Some(run) = self
            .runner
            .text_to_image_batch(&self.spec, &listed, &options)
        {
            let run = run.await.map_err(|e| e.0)?;
            return Ok(Drawn {
                written: run.written.into_iter().filter(|w| produced(w)).collect(),
                kept_background: run.kept_background.into_iter().collect(),
                detail: run.detail,
                run_ok: run.ok,
            });
        }
        let mut drawn = Drawn::default();
        let mut notes: Vec<JsString> = Vec::new();
        for job in &self.jobs {
            let result = self
                .runner
                .text_to_image(
                    self.spec.clone(),
                    job.prompt.clone(),
                    job.full_path.clone(),
                    options.clone(),
                )
                .await
                .map_err(|e| e.0)?;
            if result.ok && produced(&job.full_path) {
                drawn.written.insert(job.full_path.clone());
            } else {
                notes.push(joined(&[
                    &js(&format!("{}: ", job.name)),
                    &result.detail.slice(0, Some(120)),
                ]));
            }
            if result.ok && background_kept(&result.detail) {
                drawn.kept_background.insert(job.full_path.clone());
            }
        }
        drawn.run_ok = notes.is_empty();
        for (at, note) in notes.iter().enumerate() {
            if at > 0 {
                drawn.detail.push_str("; ");
            }
            drawn.detail.push(note);
        }
        if drawn.detail.is_empty() {
            drawn.detail = js(&format!("{} written", drawn.written.len()));
        }
        Ok(drawn)
    }

    /// Redraws the unusable jobs with new seeds; returns those that kept their background.
    async fn redraw(
        &self,
        unusable: &HashMap<String, JsString>,
    ) -> Result<HashSet<String>, String> {
        let retry: Vec<(&Job, f64)> = self
            .jobs
            .iter()
            .filter(|j| unusable.contains_key(&j.full_path))
            .map(|j| (j, 1.0 + (math_random() * 1_000_000.0).floor()))
            .collect();
        let options = image_options(&self.input, &self.negative, None);
        let listed: Vec<BatchJob> = retry
            .iter()
            .map(|(j, seed)| j.batch(&self.negative, Some(*seed)))
            .collect();
        if let Some(run) = self
            .runner
            .text_to_image_batch(&self.spec, &listed, &options)
        {
            let run = run.await.map_err(|e| e.0)?;
            return Ok(run.kept_background.into_iter().collect());
        }
        let mut kept = HashSet::new();
        for (job, seed) in retry {
            let options = ImageOptions {
                seed: Some(seed),
                ..options.clone()
            };
            let result = self
                .runner
                .text_to_image(
                    self.spec.clone(),
                    job.prompt.clone(),
                    job.full_path.clone(),
                    options,
                )
                .await
                .map_err(|e| e.0)?;
            if result.ok && background_kept(&result.detail) {
                kept.insert(job.full_path.clone());
            }
        }
        Ok(kept)
    }

    /// The `try` block; `Err` is the message of what it threw.
    async fn draw(
        &self,
        previous: &mut [(String, PreviousAsset)],
    ) -> Result<ToolExecutionResult, String> {
        let mut reasons: Vec<JsString> = Vec::new();
        for job in &self.jobs {
            let written = write_meta(&job.full_path, 512).map_err(|e| e.to_string())?;
            if let Some(reason) = retemplated(&written) {
                reasons.push(joined(&[&job.rel_file, &js(&format!(": {reason}"))]));
            }
        }
        let mut meta_note = JsString::new();
        if !reasons.is_empty() {
            meta_note.push_str("\nExisting .meta re-templated (guid kept) — ");
            for (at, reason) in reasons.iter().enumerate() {
                if at > 0 {
                    meta_note.push_str("; ");
                }
                meta_note.push(reason);
            }
            meta_note.push_str(".");
        }

        let Drawn {
            mut written,
            mut kept_background,
            detail,
            run_ok,
        } = self.first_draw().await?;

        // A written file is not a drawn sprite until measured, and two subjects cannot share
        // one image.
        let mut unusable: HashMap<String, JsString> = HashMap::new();
        for job in &self.jobs {
            if !written.contains(&job.full_path) {
                continue;
            }
            if let Some(why) = unusable_sprite_reason(&job.full_path) {
                unusable.insert(job.full_path.clone(), js(&why));
            }
        }
        let mut by_content: HashMap<[u8; 32], JsString> = HashMap::new();
        for job in &self.jobs {
            if !written.contains(&job.full_path) || unusable.contains_key(&job.full_path) {
                continue;
            }
            let Some(digest) = digest_of(&job.full_path) else {
                continue;
            };
            match by_content.get(&digest) {
                Some(twin) => {
                    let why = joined(&[&js("the same image as "), twin]);
                    unusable.insert(job.full_path.clone(), why);
                }
                None => {
                    by_content.insert(digest, job.rel_file.clone());
                }
            }
        }
        if !unusable.is_empty() {
            let retried: Vec<&Job> = self
                .jobs
                .iter()
                .filter(|j| unusable.contains_key(&j.full_path))
                .collect();
            let retry_kept = self.redraw(&unusable).await?;
            // The retry has to have produced something, and something distinct.
            let mut seen: HashMap<[u8; 32], JsString> = HashMap::new();
            for job in &self.jobs {
                if !written.contains(&job.full_path) || unusable.contains_key(&job.full_path) {
                    continue;
                }
                if let Some(digest) = digest_of(&job.full_path) {
                    seen.insert(digest, job.rel_file.clone());
                }
            }
            for job in retried {
                let out = &job.full_path;
                let why = unusable_sprite_reason(out);
                let digest = digest_of(out);
                let twin = digest.and_then(|d| seen.get(&d));
                if let (None, Some(twin)) = (&why, twin) {
                    let why = joined(&[&js("the same image as "), twin]);
                    unusable.insert(out.clone(), why);
                    written.remove(out);
                    continue;
                }
                match why {
                    None => {
                        if let Some(digest) = digest {
                            seen.insert(digest, js(out));
                        }
                        unusable.remove(out);
                        if retry_kept.contains(out) {
                            kept_background.insert(out.clone());
                        } else {
                            kept_background.remove(out);
                        }
                    }
                    Some(why) => {
                        unusable.insert(out.clone(), js(&why));
                        written.remove(out);
                    }
                }
            }
        }

        let mut lines: Vec<JsString> = Vec::new();
        for job in &self.jobs {
            let Some((_, kept)) = previous.iter_mut().find(|(own, _)| *own == job.full_path) else {
                continue;
            };
            if written.contains(&job.full_path) {
                kept.commit();
                let note = if kept_background.contains(&job.full_path) {
                    " — background KEPT: the cut-out was empty, so this sprite carries the \
                     model's background; re-prompt with a contrasting background if it must be a \
                     cut-out"
                } else {
                    ""
                };
                lines.push(joined(&[
                    &js("✓ "),
                    &job.rel_file,
                    &js(" (+ .meta)"),
                    &js(note),
                ]));
            } else {
                kept.restore().map_err(|e| e.message)?;
                let real = if kept.existing_is_real_art() {
                    "; the previous drawn sprite was kept"
                } else {
                    ""
                };
                let why = match unusable.get(&job.full_path) {
                    Some(why) => joined(&[&js(" — drew nothing usable twice ("), why, &js(")")]),
                    None => js(" — not written"),
                };
                lines.push(joined(&[&js("✗ "), &job.rel_file, &why, &js(real)]));
            }
        }
        lines.extend(self.refused.iter().map(|r| joined(&[&js("✗ "), r])));

        let failures = self.jobs.len() as i64 - written.len() as i64 + self.refused.len() as i64;
        let mut content = js(&format!(
            "Batch by local diffusion ({}): {} of {} sprites written",
            self.spec.label,
            written.len(),
            self.asked
        ));
        if failures > 0 || !run_ok {
            content.push_str(&format!(", {failures} failed ("));
            content.push(&detail.slice(0, Some(200)));
            content.push_str(")");
        }
        content.push_str(".\n");
        content.push(&join_lines(&lines));
        content.push_str(
            "\nUnity imports them as Sprites on next refresh. Bind each to its element — an \
             unreferenced sprite draws nothing.",
        );
        content.push(&self.malformed_note);
        content.push(&meta_note);
        Ok(ToolExecutionResult {
            is_error: Some(written.is_empty()),
            ..said(content)
        })
    }
}

impl SpriteGenerateTool {
    pub(super) async fn execute_procedural(&self, request: &Request) -> Answer {
        let Request {
            input,
            context,
            name,
            dir_rel,
        } = request;

        let size_raw = match given(input, "size") {
            None | Some(Value::Null) => 64.0,
            Some(Value::Bool(b)) => f64::from(u8::from(*b)),
            Some(Value::Number(n)) => *n,
            Some(Value::Object(o)) if !o.contains_key("toString") => f64::NAN,
            Some(other) => sb_js::number::to_number(&text_of(other)?.to_string_lossy()),
        };
        let size = if size_raw.is_finite() {
            sb_js::number::round(size_raw).clamp(16.0, 256.0) as u32
        } else {
            64
        };

        // The game's own style profile supplies the palette and outline; explicit inputs win.
        // `await import(...)` of the style profile.
        yield_now().await;
        let profile = load_style_profile(&context.project_path);
        let palette = profile
            .as_ref()
            .filter(|p| !p.palette.is_empty())
            .and_then(|p| {
                let at = name_hash(name, 31) as usize % p.palette.len();
                parse_hex_color(p.palette.get(at)?.units())
            });

        let color_input = given_text(input, "color")?;
        let base = match color_input.as_ref().filter(|c| !c.is_empty()) {
            Some(color) => parse_hex_color(color.units()),
            None => Some(palette.unwrap_or_else(|| color_from_name(name))),
        };
        let Some(base) = base else {
            return Ok(failed(joined(&[
                &js("Error: color must be #rrggbb, got \""),
                &color_input.unwrap_or_default(),
                &js("\""),
            ])));
        };
        let accent_input = given_text(input, "accent")?.filter(|a| !a.is_empty());
        let accent = match &accent_input {
            None => Rgb {
                r: 245,
                g: 245,
                b: 245,
            },
            Some(asked) => match parse_hex_color(asked.units()) {
                Some(accent) => accent,
                None => {
                    return Ok(failed(joined(&[
                        &js("Error: accent must be #rrggbb, got \""),
                        asked,
                        &js("\""),
                    ])));
                }
            },
        };

        let shape_input = given_text(input, "shape")?;
        let asked_shape = shape_input.as_ref().filter(|s| !s.is_empty());
        let aliased = asked_shape.and_then(|asked| alias_of(&asked.to_string_lossy()));
        let shape = match asked_shape {
            Some(asked) => SPRITE_SHAPES
                .iter()
                .find(|s| *asked == js(s))
                .map(|s| (*s).to_owned())
                .or_else(|| aliased.clone()),
            None => Some(shape_from_name(name).to_owned()),
        };
        let Some(shape) = shape else {
            return Ok(failed(joined(&[
                &js("Error: unknown shape \""),
                &shape_input.unwrap_or_default(),
                &js(&format!(
                    "\" — sprite shapes are {}; for a dimensional object use unity_generate_mesh \
                     instead.",
                    SPRITE_SHAPES.join(", ")
                )),
            ])));
        };
        let alias_note = match &shape_input {
            Some(asked) if aliased.is_some() && *asked != js(&shape) => joined(&[
                &js(" Note: \""),
                asked,
                &js(&format!(
                    "\" is a mesh shape; drawn as sprite shape \"{shape}\" — use \
                     unity_generate_mesh for a 3D one."
                )),
            ]),
            _ => JsString::new(),
        };

        let relative = rel_file(dir_rel, name);
        let checked = check_path(context, &relative).await?;
        if !checked.valid {
            return Ok(failed(format!("Error: {}", checked.refusal()).as_str()));
        }
        if let Some(outside) =
            outside_assets_error(&context.project_path, &checked.full_path, dir_rel)
        {
            return Ok(failed(outside));
        }
        if let Some(kept) = kept_art_refusal(&checked.full_path, &relative) {
            return Ok(failed(kept));
        }

        let style = profile.as_ref().map(|p| FinishOptions {
            outline_width: Some(p.outline.width),
            outline_color: parse_hex_color(p.outline.color.units()),
            gloss: Some(p.shading == "glossy"),
        });
        let written = (|| -> Result<ImporterMetaResult, String> {
            let mut grid = render_shape(&shape, size as usize, base, accent);
            finish_grid(&mut grid, base, style);
            let png = encode_png(size, size, &grid_to_rgba(&grid)).map_err(|e| e.to_string())?;
            fsx::mkdirs(&path::dirname(&checked.full_path)).map_err(|e| e.message)?;
            // The existing guid is reused on regeneration, and an authored sprite meta kept.
            let meta = write_meta(&checked.full_path, size).map_err(|e| e.to_string())?;
            fsx::write(&checked.full_path, &stamp_procedural(&png)).map_err(|e| e.message)?;
            Ok(meta)
        })();
        Ok(match written {
            Ok(meta) => {
                let guid: String = meta.guid.chars().take(8).collect();
                let meta_note = retemplated(&meta).map_or_else(String::new, |reason| {
                    format!(" The existing .meta was re-templated (guid kept): {reason}.")
                });
                said(joined(&[
                    &js("Sprite written: "),
                    &relative,
                    &js(&format!(
                        " (+ .meta, guid {guid}…, shape {shape}, {size}px). Unity imports it as a \
                         Sprite on next refresh. Bind it to the element's prefab now — an \
                         unreferenced sprite draws nothing."
                    )),
                    &alias_note,
                    &js(&meta_note),
                ]))
            }
            Err(message) => failed(format!("Error: sprite write failed: {message}").as_str()),
        })
    }
}

/// `MESH_SHAPE_ALIASES[shape]`, what a plain object inherits included, as `${}` shows it.
fn alias_of(shape: &str) -> Option<String> {
    if let Some((_, sprite)) = MESH_SHAPE_ALIASES.iter().find(|(mesh, _)| *mesh == shape) {
        return Some((*sprite).to_owned());
    }
    OBJECT_PROTOTYPE_KEYS.contains(&shape).then(|| match shape {
        "__proto__" => "[object Object]".to_owned(),
        "constructor" => "function Object() { [native code] }".to_owned(),
        name => format!("function {name}() {{ [native code] }}"),
    })
}
