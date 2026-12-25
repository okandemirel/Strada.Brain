//! `config/campaign-settings.ts`: the campaign's own settings, their schema, their environment
//! names and the section of the config they build.

use std::sync::{LazyLock, Mutex, PoisonError};

use sb_js::json::{Object, Value};
use sb_js::zod::{self, Schema};
use sb_js::{JsString, Regex, to_lower_case, trim_units};
use sb_log::runtime_paths::Env;

use super::config_schema::parse::{int_in, quoted_head, text, trimmed, units};
use super::scope_gate_mode::ScopeGateMode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptanceWriter {
    pub provider: String,
    pub model: Option<String>,
}

/// The campaign scope gate.
#[derive(Clone, Debug, PartialEq)]
pub struct CampaignConfig {
    /// `CAMPAIGN_SCOPE_GATE`: off (default), shadow (recorded only) or on.
    pub scope_gate: ScopeGateMode,
    /// `CAMPAIGN_ACCEPTANCE_WRITER`: who writes the acceptance checks; absent = auto.
    pub acceptance_writer: Option<AcceptanceWriter>,
    /// `CAMPAIGN_MAX_REQUIREMENT_ROWS`: rows a ledger holds.
    pub max_requirement_rows: f64,
    /// `CAMPAIGN_DEVICE_ID`: the physical device named for installs.
    pub device_id: Option<String>,
    /// `CAMPAIGN_ALLOW_PROVISIONING_UPDATES`: off by default.
    pub allow_provisioning_updates: Option<bool>,
}

/// The raw strings, as the environment holds them: the schema's field and the variable.
pub const CAMPAIGN_ENV_VARS: [(&str, &str); 5] = [
    ("campaignScopeGate", "CAMPAIGN_SCOPE_GATE"),
    ("campaignAcceptanceWriter", "CAMPAIGN_ACCEPTANCE_WRITER"),
    (
        "campaignMaxRequirementRows",
        "CAMPAIGN_MAX_REQUIREMENT_ROWS",
    ),
    ("campaignDeviceId", "CAMPAIGN_DEVICE_ID"),
    (
        "campaignAllowProvisioningUpdates",
        "CAMPAIGN_ALLOW_PROVISIONING_UPDATES",
    ),
];

/// `campaignEnvVars(env)`.
pub fn campaign_env_vars(env: &Env) -> Object {
    let mut out = Object::new();
    for (field, name) in CAMPAIGN_ENV_VARS {
        out.insert(
            field,
            env.get(name)
                .map_or(Value::Undefined, |v| Value::from(v.as_str())),
        );
    }
    out
}

fn writer_matches(value: &str) -> Option<(String, Option<String>)> {
    static PATTERN: LazyLock<Option<Mutex<Regex>>> = LazyLock::new(|| {
        Regex::new(r"^([A-Za-z0-9][A-Za-z0-9_-]*)(?::(\S.*))?$", "")
            .ok()
            .map(Mutex::new)
    });
    let mut pattern = PATTERN
        .as_ref()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let found = pattern.exec(value).ok().flatten()?;
    let mut groups = found.groups.into_iter().skip(1);
    Some((groups.next().flatten()?, groups.next().flatten()))
}

pub(crate) fn schema_fields() -> Vec<(&'static str, Schema)> {
    vec![
        // The mode is read leniently in `validate_config`.
        ("campaignScopeGate", zod::string().optional()),
        // provider[:model]; unset, empty or "auto" picks one at run time.
        (
            "campaignAcceptanceWriter",
            zod::string().optional().transform(|v, ctx| {
                let value = trimmed(&v);
                if value.is_empty() || to_lower_case(&value) == "auto" {
                    return Value::Undefined;
                }
                let Some((provider, model)) = writer_matches(&value) else {
                    ctx.add(format!(
                        "expected provider[:model] or auto, got {}",
                        quoted_head(&JsString::from(value.as_str()), 40)
                    ));
                    return Value::Undefined;
                };
                let mut out = Object::new();
                out.insert("provider", to_lower_case(&provider).as_str());
                let model = model.as_deref().map(sb_js::trim).unwrap_or_default();
                if !model.is_empty() {
                    out.insert("model", model);
                }
                Value::Object(out)
            }),
        ),
        (
            "campaignMaxRequirementRows",
            int_in(50.0, 2000.0).prefault("400"),
        ),
        (
            "campaignDeviceId",
            zod::string().optional().transform(|v, _| {
                let value = trim_units(units(&v).units()).to_vec();
                if value.is_empty() {
                    Value::Undefined
                } else {
                    Value::String(JsString::from_units(value))
                }
            }),
        ),
        // Only a plain yes turns it on: it changes an Apple developer account.
        (
            "campaignAllowProvisioningUpdates",
            zod::string().optional().transform(|v, _| {
                let value = match &v {
                    Value::String(_) => to_lower_case(sb_js::trim(&text(&v))),
                    _ => String::new(),
                };
                Value::Bool(["true", "1", "yes", "on"].contains(&value.as_str()))
            }),
        ),
    ]
}

/// The `campaign` section, from the parsed fields and the leniently read gate mode.
pub fn campaign_config_from(raw: &Object, scope_gate: ScopeGateMode) -> CampaignConfig {
    let string = |v: Option<&Value>| v.and_then(Value::as_str).map(JsString::to_string_lossy);
    CampaignConfig {
        scope_gate,
        acceptance_writer: raw
            .get("campaignAcceptanceWriter")
            .and_then(Value::as_object)
            .map(|writer| AcceptanceWriter {
                provider: string(writer.get("provider")).unwrap_or_default(),
                model: string(writer.get("model")),
            }),
        max_requirement_rows: raw
            .get("campaignMaxRequirementRows")
            .and_then(Value::as_number)
            .unwrap_or_default(),
        device_id: string(raw.get("campaignDeviceId")).filter(|d| !d.is_empty()),
        allow_provisioning_updates: raw
            .get("campaignAllowProvisioningUpdates")
            .and_then(Value::as_bool),
    }
}
