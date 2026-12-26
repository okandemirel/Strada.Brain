//! `delivery-measure.ts`: the delivery gate's assessment of a project, as a read-only tool.

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::date::to_iso_string;
use sb_js::json::{self, Object, Value};
use sb_rt::date_now;
use sb_verify::agents::autonomy::built_as_specified::{
    AssessOptions, BuiltAsSpecifiedReport, assess_built_as_specified,
};

use super::tool_input::{failed, said, thrown};

const MAX_LISTED_PATHS: usize = 60;

const DESCRIPTION: &str = include_str!("texts/delivery_measure.description.txt");
const SCHEMA: &str = include_str!("texts/delivery_measure.schema.json");

#[allow(clippy::cast_precision_loss)] // a count of files
fn count(n: usize) -> Value {
    Value::Number(n as f64)
}

fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.as_str())).collect())
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    let object: Object = entries.into_iter().collect();
    Value::Object(object)
}

fn inventory(report: &BuiltAsSpecifiedReport) -> Value {
    let art = &report.art_inventory;
    let mut out: Object = [
        ("prefabs", count(art.prefabs)),
        ("models", count(art.models)),
        ("sprites", count(art.sprites)),
        ("placeholderSprites", count(art.placeholder_sprites)),
        ("audio", count(art.audio)),
        ("duplicateAudio", count(art.duplicate_audio)),
        ("shortAudio", count(art.short_audio)),
    ]
    .into_iter()
    .collect();
    for (key, value) in [
        ("proceduralModels", art.procedural_models),
        ("synthesizedAudio", art.synthesized_audio),
        ("synthesizedMusic", art.synthesized_music),
    ] {
        if let Some(value) = value {
            out.insert(key, count(value));
        }
    }
    Value::Object(out)
}

/// `unity_delivery_measure`.
#[derive(Clone, Copy, Default)]
pub struct UnityDeliveryMeasureTool;

impl UnityDeliveryMeasureTool {
    fn answer(input: &Object, context: &ToolContext) -> Result<ToolExecutionResult, AppError> {
        let list = !matches!(input.get("listPlaceholders"), Some(Value::Bool(false)));
        let project = context.project_path.as_str();
        let report = match assess_built_as_specified(project, None, &AssessOptions::default()) {
            Ok(report) => report,
            Err(error) => {
                return Ok(failed(
                    format!("Error: delivery measurement failed: {}", error.message).as_str(),
                ));
            }
        };
        if !report.measured {
            let why = if report.incomplete.is_empty() {
                "the assessment gave no reason".to_owned()
            } else {
                report.incomplete.join("; ")
            };
            return Ok(failed(
                format!(
                    "Error: the project at {project} could not be measured: {why} — nothing here \
                     is a count."
                )
                .as_str(),
            ));
        }
        let placeholders = &report.placeholder_sprite_paths;
        let listed = if list {
            placeholders.get(..MAX_LISTED_PATHS).unwrap_or(placeholders)
        } else {
            &[]
        };
        let scenes: Vec<String> = report
            .shipped_scenes
            .iter()
            .map(|s| s.scene.clone())
            .collect();
        let payload = object([
            (
                "measuredAt",
                Value::from(to_iso_string(date_now()).unwrap_or_default().as_str()),
            ),
            ("projectPath", Value::from(project)),
            (
                "refusal",
                report.refusal.as_deref().map_or(Value::Null, Value::from),
            ),
            ("shippedScenes", strings(&scenes)),
            ("shippedRenderers", count(report.shipped_renderers)),
            (
                "shippedWorldRenderers",
                count(report.shipped_world_renderers),
            ),
            ("artInventory", inventory(&report)),
            (
                "unbound",
                object([
                    ("prefabs", count(report.unbound_prefabs.len())),
                    ("models", count(report.unbound_models.len())),
                    ("sprites", count(report.unbound_sprites.len())),
                ]),
            ),
            (
                "placeholderSprites",
                object([
                    ("count", count(report.art_inventory.placeholder_sprites)),
                    ("listed", strings(listed)),
                    (
                        "listedIsPartial",
                        Value::Bool(list && placeholders.len() > MAX_LISTED_PATHS),
                    ),
                ]),
            ),
        ]);
        Ok(said(
            json::stringify_pretty(&payload, "  ")
                .map_err(thrown)?
                .as_str(),
        ))
    }
}

#[async_trait(?Send)]
impl IToolBase for UnityDeliveryMeasureTool {
    fn name(&self) -> String {
        "unity_delivery_measure".to_owned()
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

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Self::answer(&input, &context)
    }
}

impl ITool for UnityDeliveryMeasureTool {}
