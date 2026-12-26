//! `campaign/build-status.ts`: the JSON the web portal reads. The delivery measurement walks
//! Assets/ and is only taken when asked; its absence is stated, never faked as zeros.

use std::rc::Rc;

use sb_contracts::daemon::real_tree_guardian::RealTreeGuardianSnapshot;
use sb_js::JsError;
use sb_js::json::{Object, Value};
use sb_rt::Task;
use sb_verify::agents::autonomy::built_as_specified::{
    ArtInventory, AssessOptions, BuiltAsSpecifiedReport, assess_built_as_specified_async,
};

use super::campaign_status::CampaignStatusSnapshot;
use super::delivery_package::DeliveryPackageView;
use super::scope::iso;

#[derive(Clone, Debug, PartialEq)]
pub struct UnboundCounts {
    pub prefabs: usize,
    pub models: usize,
    pub sprites: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildStatusMeasurement {
    pub measured_at: String,
    pub measured: bool,
    pub refusal: Option<String>,
    pub shipped_scenes: Vec<String>,
    pub shipped_renderers: usize,
    pub shipped_world_renderers: usize,
    pub shipped_sprite_renderers: usize,
    pub shipped_mesh_renderers: usize,
    pub art_inventory: ArtInventory,
    pub bound_placeholder_sprites: usize,
    pub unbound: UnboundCounts,
    pub primitive_call_sites: usize,
    pub incomplete: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildStatus {
    pub generated_at: String,
    pub project_root: Option<String>,
    pub campaign: Option<CampaignStatusSnapshot>,
    pub guardian: Option<RealTreeGuardianSnapshot>,
    /// Absent when not requested; `measured: false` when requested but unmeasurable.
    pub measurement: Option<BuildStatusMeasurement>,
    pub measurement_error: Option<String>,
    /// The stored delivery packages; absent when no campaign layer answered.
    pub delivery_packages: Option<DeliveryPackageView>,
}

/// The original's `measurer`: the outer error is a throw at the call, the task what `await`
/// is handed (settled already for a measurer that answers at once).
pub type Measurer =
    Rc<dyn Fn(&str) -> Result<Task<Result<BuiltAsSpecifiedReport, String>>, String>>;

#[derive(Default)]
pub struct BuildStatusInput {
    pub campaign: Option<CampaignStatusSnapshot>,
    pub guardian: Option<RealTreeGuardianSnapshot>,
    pub project_root: Option<String>,
    pub measure: bool,
    pub delivery_packages: Option<DeliveryPackageView>,
    /// Test seam; absent, the built-as-specified walk that does not block the loop.
    pub measurer: Option<Measurer>,
    pub now: Option<f64>,
}

pub fn summarize_measurement(
    report: &BuiltAsSpecifiedReport,
    now: Option<f64>,
) -> Result<BuildStatusMeasurement, JsError> {
    let now = now.unwrap_or_else(sb_rt::date_now);
    Ok(BuildStatusMeasurement {
        measured_at: iso(now)?,
        measured: report.measured,
        refusal: report.refusal.clone(),
        shipped_scenes: report
            .shipped_scenes
            .iter()
            .map(|s| s.scene.clone())
            .collect(),
        shipped_renderers: report.shipped_renderers,
        shipped_world_renderers: report.shipped_world_renderers,
        shipped_sprite_renderers: report.shipped_sprite_renderers,
        shipped_mesh_renderers: report.shipped_mesh_renderers,
        art_inventory: report.art_inventory.clone(),
        bound_placeholder_sprites: report.bound_placeholder_sprites,
        unbound: UnboundCounts {
            prefabs: report.unbound_prefabs.len(),
            models: report.unbound_models.len(),
            sprites: report.unbound_sprites.len(),
        },
        primitive_call_sites: report.primitive_call_sites,
        incomplete: report.incomplete.clone(),
    })
}

/// The default measurer, started as the call of an async function is.
fn measure_project(root: &str) -> Task<Result<BuiltAsSpecifiedReport, String>> {
    let walk = assess_built_as_specified_async(root.to_owned(), AssessOptions::default());
    sb_rt::start(async move { walk.await.map_err(|e| e.message) })
}

async fn measure(
    root: &str,
    measurer: Option<Measurer>,
    now: f64,
) -> Result<BuildStatusMeasurement, String> {
    let report = match measurer {
        Some(measurer) => measurer(root)?,
        None => {
            // `await import("../agents/autonomy/built-as-specified.js")`.
            sb_rt::yield_now().await;
            measure_project(root)
        }
    };
    let report = report.await?;
    summarize_measurement(&report, Some(now)).map_err(|e| e.message)
}

pub async fn build_build_status(input: BuildStatusInput) -> Result<BuildStatus, JsError> {
    let now = input.now.unwrap_or_else(sb_rt::date_now);
    let mut measurement = None;
    let mut measurement_error = None;
    if input.measure {
        match input.project_root.as_deref().filter(|r| !r.is_empty()) {
            None => {
                measurement_error =
                    Some("No project path is configured — nothing to measure.".to_owned());
            }
            Some(root) => match Box::pin(measure(root, input.measurer, now)).await {
                Ok(taken) => measurement = Some(taken),
                Err(message) => measurement_error = Some(message),
            },
        }
    }
    Ok(BuildStatus {
        generated_at: iso(now)?,
        project_root: input.project_root,
        campaign: input.campaign,
        guardian: input.guardian,
        measurement,
        delivery_packages: input.delivery_packages,
        measurement_error,
    })
}

fn object(properties: Vec<(&str, Value)>) -> Value {
    let mut object = Object::new();
    for (key, value) in properties {
        // An `undefined` property is one `JSON.stringify` leaves out.
        if !matches!(value, Value::Undefined) {
            object.insert(key, value);
        }
    }
    Value::Object(object)
}

fn count(n: usize) -> Value {
    #[allow(clippy::cast_precision_loss)] // counts of files
    Value::Number(n as f64)
}

fn texts(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| s.as_str().into()).collect())
}

impl BuildStatusMeasurement {
    pub fn to_value(&self) -> Value {
        object(vec![
            ("measuredAt", self.measured_at.as_str().into()),
            ("measured", self.measured.into()),
            (
                "refusal",
                self.refusal.as_deref().map_or(Value::Null, Into::into),
            ),
            ("shippedScenes", texts(&self.shipped_scenes)),
            ("shippedRenderers", count(self.shipped_renderers)),
            ("shippedWorldRenderers", count(self.shipped_world_renderers)),
            (
                "shippedSpriteRenderers",
                count(self.shipped_sprite_renderers),
            ),
            ("shippedMeshRenderers", count(self.shipped_mesh_renderers)),
            ("artInventory", self.art_inventory.to_json()),
            (
                "boundPlaceholderSprites",
                count(self.bound_placeholder_sprites),
            ),
            (
                "unbound",
                object(vec![
                    ("prefabs", count(self.unbound.prefabs)),
                    ("models", count(self.unbound.models)),
                    ("sprites", count(self.unbound.sprites)),
                ]),
            ),
            ("primitiveCallSites", count(self.primitive_call_sites)),
            ("incomplete", texts(&self.incomplete)),
        ])
    }
}

/// The guardian's snapshot, its keys in the order `RealTreeGuardian.snapshot()` writes them.
fn guardian_value(g: &RealTreeGuardianSnapshot) -> Value {
    let number = |v: Option<f64>| v.map_or(Value::Undefined, Value::Number);
    object(vec![
        ("lastPlayVerdict", g.last_play_verdict.as_str().into()),
        ("lastPlayDetail", g.last_play_detail.clone().into()),
        ("lastPlayedAt", g.last_played_at.into()),
        ("playFixAttempts", g.play_fix_attempts.into()),
        ("projectRoot", g.project_root.as_str().into()),
        ("lastVerdict", g.last_verdict.as_str().into()),
        ("lastCheckedAt", g.last_checked_at.into()),
        ("lastErrorCount", number(g.last_error_count)),
        ("lastDetail", g.last_detail.clone().into()),
        (
            "fixTaskId",
            g.fix_task_id
                .as_deref()
                .map_or(Value::Undefined, Into::into),
        ),
        ("fixTaskStartedAt", g.fix_task_started_at.into()),
        ("fixAttempts", g.fix_attempts.into()),
        ("maxFixAttempts", g.max_fix_attempts.into()),
        ("bestErrorCount", number(g.best_error_count)),
        (
            "attemptsWithoutProgress",
            g.attempts_without_progress.into(),
        ),
        ("escalated", g.escalated.into()),
        ("blindStreak", g.blind_streak.into()),
        ("nextVerifyAt", g.next_verify_at.into()),
    ])
}

impl BuildStatus {
    /// What `JSON.stringify` sends the portal.
    pub fn to_value(&self) -> Value {
        object(vec![
            ("generatedAt", self.generated_at.as_str().into()),
            (
                "projectRoot",
                self.project_root
                    .as_deref()
                    .map_or(Value::Undefined, Into::into),
            ),
            (
                "campaign",
                self.campaign
                    .as_ref()
                    .map_or(Value::Null, CampaignStatusSnapshot::to_value),
            ),
            (
                "guardian",
                self.guardian.as_ref().map_or(Value::Null, guardian_value),
            ),
            (
                "measurement",
                self.measurement
                    .as_ref()
                    .map_or(Value::Null, BuildStatusMeasurement::to_value),
            ),
            (
                "deliveryPackages",
                self.delivery_packages
                    .as_ref()
                    .map_or(Value::Null, DeliveryPackageView::to_value),
            ),
            (
                "measurementError",
                self.measurement_error
                    .as_deref()
                    .map_or(Value::Undefined, Into::into),
            ),
        ])
    }
}
