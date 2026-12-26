//! `unity_generate_sprite`: what it asks of its input, and which path draws.

use std::future::Future;
use std::pin::Pin;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{self, Object, Value};
use sb_js::{DepthGuard, JsString, template_string};
use sb_rt::start;

use super::draw_pipeline::{Request, existing_drawn_art, strip_trailing_slashes};
use super::provider::GeneratorOptions;
use super::target::{
    SameStemPlaceholder, find_same_stem_placeholder, split_sprite_target, starts_under_assets,
};
use crate::assets_local::model_catalog::LocalModelKind;

/// Sprites per batch call: bounded so one call cannot hold a sprint for hours.
pub const SPRITE_BATCH_MAX: usize = 12;

pub(super) const DEFAULT_DIR: &str = "Assets/Art/Generated";

const DESCRIPTION: &str = include_str!("description.txt");
const SCHEMA: &str = include_str!("schema.json");

pub(super) type Answer = Result<ToolExecutionResult, AppError>;

/// `{ content }`, with no `isError` at all.
pub(crate) fn said(content: impl Into<JsString>) -> ToolExecutionResult {
    ToolExecutionResult {
        content: content.into(),
        is_error: None,
        metadata: None,
    }
}

/// `{ content, isError: true }`.
pub(crate) fn failed(content: impl Into<JsString>) -> ToolExecutionResult {
    ToolExecutionResult {
        is_error: Some(true),
        ..said(content)
    }
}

/// The strings one after another.
pub(crate) fn joined(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

pub(crate) fn js(text: &str) -> JsString {
    JsString::from(text)
}

/// `String(value)`.
pub(crate) fn text_of(value: &Value) -> Result<JsString, AppError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        other => template_string(other, &mut DepthGuard::new(1000))
            .map(|s| js(&s))
            .map_err(|error| AppError {
                name: format!("{:?}", error.kind),
                ..AppError::new(error.message)
            }),
    }
}

/// `input[key]`, when it is not `undefined`.
pub(crate) fn given<'a>(input: &'a Object, key: &str) -> Option<&'a Value> {
    input.get(key).filter(|v| !matches!(v, Value::Undefined))
}

/// `input[key] !== undefined ? String(input[key]) : undefined`.
pub(super) fn given_text(input: &Object, key: &str) -> Result<Option<JsString>, AppError> {
    given(input, key).map(text_of).transpose()
}

/// `String(input[key] ?? fallback)`.
pub(crate) fn text_or(input: &Object, key: &str, fallback: &str) -> Result<JsString, AppError> {
    match given(input, key) {
        None | Some(Value::Null) => Ok(js(fallback)),
        Some(value) => text_of(value),
    }
}

pub(crate) fn is_true(input: &Object, key: &str) -> bool {
    matches!(input.get(key), Some(Value::Bool(true)))
}

/// `/^[A-Za-z][\w-]{0,40}$/`.
pub(crate) fn is_sprite_name(name: &JsString) -> bool {
    let units = name.units();
    let byte = |u: &u16| u8::try_from(*u).unwrap_or(0);
    (1..=41).contains(&units.len())
        && units.first().is_some_and(|u| byte(u).is_ascii_alphabetic())
        && units
            .iter()
            .all(|u| byte(u).is_ascii_alphanumeric() || matches!(byte(u), b'_' | b'-'))
}

/// Whether a folder, its backslashes read as slashes, is under `Assets`.
pub(crate) fn is_under_assets(dir: &JsString) -> bool {
    starts_under_assets(dir.units(), true)
}

#[derive(Clone)]
pub struct SpriteGenerateTool {
    pub(super) options: GeneratorOptions,
}

impl Default for SpriteGenerateTool {
    fn default() -> Self {
        SpriteGenerateTool::new(GeneratorOptions::default())
    }
}

impl SpriteGenerateTool {
    #[must_use]
    pub fn new(options: GeneratorOptions) -> SpriteGenerateTool {
        SpriteGenerateTool { options }
    }

    /// `execute`, as a future a batch can hold inside itself.
    pub(super) fn run(
        self,
        input: Object,
        context: ToolContext,
    ) -> Pin<Box<dyn Future<Output = Answer>>> {
        Box::pin(async move { self.answer(input, context).await })
    }

    async fn answer(self, input: Object, context: ToolContext) -> Answer {
        if context.read_only {
            return Ok(failed(
                "Error: sprite generation is disabled in read-only mode",
            ));
        }

        // The installed real-art model is the default, the placeholder is the fallback.
        let explicit = given_text(&input, "provider")?;
        let auto = explicit.is_none();
        let provider = explicit.clone().unwrap_or_else(|| {
            js(
                if (self.options.local_available)(LocalModelKind::TextToImage) {
                    "local"
                } else {
                    "procedural"
                },
            )
        });
        let local = provider == js("local");
        if provider != js("procedural") && !local {
            return Ok(failed(
                "Error: provider must be 'procedural' (built-in shapes) or 'local' \
                 (open-weights diffusion on this machine)",
            ));
        }
        // A knowing placeholder while real art is one flag away is refused before drawing.
        if explicit == Some(js("procedural"))
            && !is_true(&input, "acceptPlaceholder")
            && (self.options.local_available)(LocalModelKind::TextToImage)
        {
            return Ok(failed(
                "Refused: a local text-to-image model is installed, and a procedural shape is \
                 placeholder-grade — the delivery gate measures it as placeholder art, so it cannot \
                 close an art gap. Omit `provider` (local is the default; ~45-60 s per sprite) or, \
                 for a deliberate marker/debug shape, pass acceptPlaceholder: true.",
            ));
        }

        if matches!(input.get("batch"), Some(Value::Array(_))) {
            return start(self.execute_batch(input, context, local)).await;
        }

        let raw_name = text_or(&input, "name", "")?;
        let raw_dir = text_or(&input, "path", DEFAULT_DIR)?;
        let (name, mut dir_rel) = split_sprite_target(&raw_name, &raw_dir);
        if !is_sprite_name(&name) {
            return Ok(failed(
                "Error: name must start with a letter and contain only letters, digits, _ or - \
                 (e.g. 'Signpost')",
            ));
        }
        let name = name.to_string_lossy();

        let mut redirect_note = JsString::new();
        match find_same_stem_placeholder(&context.project_path, &name, &dir_rel) {
            SameStemPlaceholder::Many { matches } => {
                return Ok(failed(
                    format!(
                        "Error: \"{name}\" names {} existing placeholders — pass the full path of \
                         the one to replace: {}",
                        matches.len(),
                        matches.join(", ")
                    )
                    .as_str(),
                ));
            }
            SameStemPlaceholder::One {
                dir_rel: found,
                rel_file,
            } => {
                dir_rel = js(&found);
                redirect_note = js(&format!(
                    "Redirected to {rel_file} — the existing placeholder with this name — instead \
                     of writing a new file beside it. "
                ));
            }
            SameStemPlaceholder::None => {}
        }
        if !is_under_assets(&dir_rel) {
            return Ok(failed("Error: path must be under Assets/"));
        }

        let request = Request {
            input,
            context,
            name,
            dir_rel,
        };
        let tool = self.clone();
        let mut outcome = start(async move { tool.draw_one(request, local, auto).await }).await?;
        if !redirect_note.is_empty() && outcome.is_error != Some(true) {
            outcome.content = joined(&[&redirect_note, &outcome.content]);
        }
        Ok(outcome)
    }

    /// One sprite by the chosen provider, with the placeholder as the automatic choice's
    /// fallback.
    async fn draw_one(self, request: Request, local: bool, auto: bool) -> Answer {
        if !local {
            let tool = self.clone();
            let mut procedural =
                start(async move { tool.execute_procedural(&request).await }).await?;
            if auto && procedural.is_error != Some(true) {
                procedural.content.push_str(
                    " PLACEHOLDER: no local text-to-image model is installed (run `strada \
                     assets-local-setup`), so this is a procedural shape, not art.",
                );
            }
            return Ok(procedural);
        }
        let (tool, asked) = (self.clone(), request.clone());
        let drawn = start(async move { tool.execute_local(&asked).await }).await?;
        if drawn.is_error != Some(true) || !auto {
            return Ok(drawn);
        }
        // Auto-chosen local failed: the element still gets a file, and the result says which
        // kind and why. Unless real art is already there.
        if existing_drawn_art(&request).await? {
            let kept = format!(
                "/{}.png was KEPT — no placeholder was written over it.",
                request.name
            );
            return Ok(failed(joined(&[
                &drawn.content,
                &js(" The existing drawn sprite at "),
                &strip_trailing_slashes(&request.dir_rel),
                &js(&kept),
            ])));
        }
        let tool = self.clone();
        let mut fallback = start(async move { tool.execute_procedural(&request).await }).await?;
        if fallback.is_error != Some(true) {
            fallback.content = joined(&[
                &fallback.content,
                &js(" PLACEHOLDER: the local model failed ("),
                &drawn.content.slice(0, Some(160)),
                &js("), so this is a procedural shape."),
            ]);
        }
        Ok(fallback)
    }
}

#[async_trait(?Send)]
impl IToolBase for SpriteGenerateTool {
    fn name(&self) -> String {
        "unity_generate_sprite".to_owned()
    }

    fn description(&self) -> String {
        DESCRIPTION.to_owned()
    }

    fn input_schema(&self) -> Object {
        match json::parse(SCHEMA) {
            Ok(Value::Object(ref schema)) => schema.clone(),
            _ => Object::new(),
        }
    }

    async fn execute(&self, input: Object, context: ToolContext) -> Answer {
        self.clone().run(input, context).await
    }
}

impl ITool for SpriteGenerateTool {}
