//! `agents/tools/switch-personality.ts`: the personality profile of one user, at run time.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::logger::{Meta, error_value, get_logger};

use super::js::{self, fail, ok, schema, string_member};
use super::personality_context::{
    has_soul_loader, has_user_profile_store, lower_trimmed, persist_key,
};

/// `persistKey` as the meta of a log call holds it.
pub(super) fn key_value(key: Option<&str>) -> Value {
    key.map_or(Value::Undefined, Value::from)
}

/// `before` + `name` + `after`.
fn around(before: &str, name: &JsString, after: &str) -> JsString {
    let mut out = JsString::from(before);
    out.push(name);
    out.push_str(after);
    out
}

pub struct SwitchPersonalityTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for SwitchPersonalityTool {
    fn name(&self) -> String {
        "switch_personality".to_owned()
    }

    fn description(&self) -> String {
        "Switch the agent's personality profile. Supports built-in profiles (casual, formal, minimal, default) and any custom profiles previously created via create_personality. Use when the user asks you to change your tone or communication style.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"profile":{"type":"string","description":"The personality profile name to switch to."}},"required":["profile"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let profile = lower_trimmed(&string_member(&input, "profile", "")?);

        if profile.is_empty() {
            return Ok(fail("Profile name is required."));
        }

        let Some(loader) = has_soul_loader(&context) else {
            return Ok(ok(around(
                "Personality switched to \"",
                &profile,
                "\" mode. (Note: hot-switch requires restart to take full effect.)",
            )));
        };

        // The profile has to exist, built-in or custom.
        let available = loader.get_profiles()?;
        let Some(known) = available.iter().find(|name| profile == name.as_str()) else {
            let mut content = around("Unknown profile \"", &profile, "\". Available: ");
            content.push_str(&available.join(", "));
            return Ok(fail(content));
        };

        // Per user, so that it survives a restart. The lasting user id goes before the chat.
        let key = persist_key(&context);
        if let Some(store) = has_user_profile_store(&context)
            && let Some(key) = key.filter(|key| !key.is_empty())
            && let Err(error) = store.set_active_persona(key, known)
        {
            let mut meta = Meta::new();
            meta.insert("persistKey", Value::from(key));
            meta.insert("profile", profile.clone());
            meta.insert(
                "err",
                error_value(
                    error.name.as_str(),
                    error.message.as_str(),
                    None,
                    None,
                    None,
                ),
            );
            logger
                .warn("Failed to persist persona switch", Some(meta))
                .map_err(js::js_error)?;
        }

        let mut meta = Meta::new();
        meta.insert("profile", profile.clone());
        meta.insert("persistKey", key_value(key));
        logger
            .info("Personality switched (per-user)", Some(meta))
            .map_err(js::js_error)?;
        Ok(ok(around(
            "Personality switched to \"",
            &profile,
            "\" mode. My responses will now reflect this style.",
        )))
    }
}

impl ITool for SwitchPersonalityTool {}
