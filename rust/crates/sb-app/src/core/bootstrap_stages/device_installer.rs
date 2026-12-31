//! `core/bootstrap-stages/device-installer.ts`: `unity_install_player` as the campaign's
//! device installer, and the owner's limits on every call of it.

use std::rc::Rc;

use sb_acceptance::campaign::device_run::{
    DeviceInstaller, InstallAnswer, MobilePlatform, SimulatorExport,
};
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::JsString;
use sb_js::Regex;
use sb_js::json::{Object, Value, parse_js};
use sb_rt::{Task, start};

use super::producer_receipt_text::extract_receipt;
use super::stage_runtime::tools::{StageTools, project_context};

mod owner_limits;
pub use owner_limits::{HoldTarget, RegisteredTools, hold_to_owner_limits};

const INSTALL_TOOL: &str = "unity_install_player";
const LIST_TOOL: &str = "unity_list_install_targets";
const BUILD_TOOL: &str = "unity_build_player";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceSettings {
    pub device_id: Option<String>,
    pub allow_provisioning_updates: Option<bool>,
}

/// How `unity_build_player`'s answer is read.
pub type ReadBuild = Rc<dyn Fn(&ToolExecutionResult) -> Result<PlayerBuildEvidence, AppError>>;

struct Installer {
    registry: Rc<dyn StageTools>,
    settings: DeviceSettings,
    read_build: Option<ReadBuild>,
}

/// The owner's limits are the caller's to put on the registry ([`hold_to_owner_limits`]), as
/// `makeDeviceInstaller` does first. Without `read_build` no simulator export is made.
pub fn make_device_installer(
    registry: Rc<dyn StageTools>,
    hold: &dyn HoldTarget,
    settings: DeviceSettings,
    read_build: Option<ReadBuild>,
) -> Rc<dyn DeviceInstaller> {
    hold_to_owner_limits(hold, &settings);
    Rc::new(Installer {
        registry,
        settings,
        read_build,
    })
}

impl DeviceInstaller for Installer {
    fn names_a_device(&self) -> bool {
        self.settings.device_id.is_some()
    }

    fn install(
        &self,
        project_root: &str,
        artifact_path: &JsString,
        platform: MobilePlatform,
        evidence_run_id: &str,
    ) -> Task<Result<InstallAnswer, AppError>> {
        let registry = self.registry.clone();
        let settings = self.settings.clone();
        let project_root = project_root.to_owned();
        let artifact_path = artifact_path.clone();
        let evidence_run_id = evidence_run_id.to_owned();
        start(async move {
            if !registry.offers(INSTALL_TOOL) {
                return Ok(InstallAnswer {
                    content: format!(
                        "{INSTALL_TOOL} is not offered by this Strada.MCP server (update \
                         Strada.MCP, then deliver again)."
                    )
                    .as_str()
                    .into(),
                    unavailable: Some(true),
                    ..InstallAnswer::default()
                });
            }
            let context = project_context(&project_root, false);
            // The owner names ONE device: it goes to the platform the listing places it
            // on, and to neither when the listing does not place it.
            let named = settings.device_id.as_deref();
            let placed = match named {
                None => None,
                Some(named) => platform_of_device(&*registry, named, context.clone()).await,
            };
            let device_id = named.filter(|_| {
                matches!(&placed, Some(Value::String(p)) if p.to_string_lossy() == platform.as_str())
            });
            let note = named.filter(|_| placed.is_none()).map(|named| {
                JsString::from(
                    format!(
                        "the device named in CAMPAIGN_DEVICE_ID {named} was not among the \
                         targets unity_list_install_targets listed, so it was not used"
                    )
                    .as_str(),
                )
            });
            let mut input = Object::new();
            input.insert("artifactPath", artifact_path);
            input.insert("evidenceRunId", evidence_run_id.as_str());
            if let Some(device_id) = device_id {
                input.insert("deviceId", device_id);
            }
            if settings.allow_provisioning_updates == Some(true) {
                input.insert("allowProvisioningUpdates", true);
            }
            let result = registry.run(INSTALL_TOOL, input, context).await?;
            // A failed install is an answer too: its verdict is in the content.
            let receipt = extract_receipt(&result.content);
            Ok(InstallAnswer {
                content: result.content,
                receipt,
                unavailable: None,
                note,
            })
        })
    }

    fn simulator_export(&self, project_root: &str) -> Option<SimulatorExport> {
        let read_build = self.read_build.clone()?;
        Some(simulator_export(
            self.registry.clone(),
            read_build,
            project_root.to_owned(),
        ))
    }
}

/// Asked only of a builder that offers the option: one that does not would rebuild over the
/// delivered export.
fn simulator_export(
    registry: Rc<dyn StageTools>,
    read_build: ReadBuild,
    project_root: String,
) -> SimulatorExport {
    let schema = registry.input_schema_of(BUILD_TOOL);
    let has_option = schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        .is_some_and(|p| p.contains_key("iosSdk"));
    if !registry.offers(BUILD_TOOL) || !has_option {
        return SimulatorExport::Unavailable(
            "no simulator export could be asked for: the unity_build_player offered here has \
             no iosSdk option (update Strada.MCP, and Strada.Core in the project, which takes \
             it as -stradaIosSdk)"
                .into(),
        );
    }
    SimulatorExport::Build(Rc::new(move |evidence_run_id| {
        let registry = registry.clone();
        let read_build = read_build.clone();
        let context = project_context(&project_root, false);
        start(async move {
            let mut input = Object::new();
            input.insert("target", "ios");
            input.insert("iosSdk", "simulator");
            input.insert("evidenceRunId", evidence_run_id.as_str());
            let result = registry.run(BUILD_TOOL, input, context).await?;
            read_build(&result)
        })
    }))
}

/// Which platform the listing places this id on; `None` when it does not, or cannot be read.
async fn platform_of_device(
    registry: &dyn StageTools,
    device_id: &str,
    context: ToolContext,
) -> Option<Value> {
    if !registry.offers(LIST_TOOL) {
        return None;
    }
    let listed = registry
        .run(LIST_TOOL, Object::new(), context)
        .await
        .ok()?
        .content;
    let units = listed.units();
    let mut fence = Regex::new(r"```json\s*\n([\s\S]*?)\n```", "").ok()?;
    let body = fence.engine().try_exec(units).ok().flatten()?;
    let body = JsString::from_units(body.group(units, 1)?.to_vec());
    let parsed = parse_js(&body).ok()?;
    let targets = parsed.as_object()?.get("targets")?.as_array()?;
    let is_id = |value: Option<&Value>| matches!(value, Some(Value::String(s)) if s.units().iter().copied().eq(device_id.encode_utf16()));
    for target in targets {
        // `t.id` of a `null` entry is a TypeError, which the `catch` answers.
        if matches!(target, Value::Null) {
            return None;
        }
        let Some(target) = target.as_object() else {
            continue;
        };
        if is_id(target.get("id")) || is_id(target.get("udid")) {
            return target.get("platform").cloned();
        }
    }
    None
}
