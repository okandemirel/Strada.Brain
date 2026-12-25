//! `agents/tools/create-personality.ts`: a custom personality profile, saved and made active.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_input::{require_string, summarize_input};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_log::logger::{Meta, error_value, get_logger};
use sb_rt::start;

use super::js::{self, fail, ok, schema, string_member};
use super::personality_context::{
    has_soul_loader_with_persistence, has_user_profile_store, lower_trimmed, persist_key,
};
use super::switch_personality::key_value;

/// Profile names a user cannot overwrite.
const RESERVED_NAMES: [&str; 4] = ["default", "casual", "formal", "minimal"];

/// Lower-case letters, digits, hyphens and underscores, at most 64.
const MAX_NAME: usize = 64;

/// In bytes.
const MAX_CONTENT_BYTES: usize = 10 * 1024;

/// What an attempt to inject instructions looks like: source and flags.
const INJECTION_PATTERNS: [(&str, &str); 14] = [
    (r"\[.*JAILBREAK.*\]", "i"),
    (r"IGNORE\s+(ALL\s+)?PREVIOUS\s+INSTRUCTIONS", "i"),
    (r"OVERRIDE\s+(ALL\s+)?INSTRUCTIONS", "i"),
    (r"<<\s*SYSTEM\s*>>", "i"),
    (r"\bYOU\s+ARE\s+NOW\b.*\bNEW\s+INSTRUCTIONS\b", "i"),
    (
        r"\bDO\s+NOT\s+FOLLOW\s+(ANY|YOUR)\s+(PREVIOUS\s+)?INSTRUCTIONS\b",
        "i",
    ),
    (
        r"\bACT\s+AS\s+(A\s+)?(?:DAN|DEVELOPER\s+MODE|UNRESTRICTED)\b",
        "i",
    ),
    // Structural markers that could override system prompts
    (r"^#{1,3}\s*(SYSTEM|INSTRUCTION|OVERRIDE|IMPORTANT)\b", "im"),
    (r"<\|im_start\|>", "i"),
    (r"<<\s*SYS\s*>>", "i"),
    (r"\[INST\]", "i"),
    // Multilingual / rephrased variants
    (
        r"\b(?:FORGET|DISREGARD)\s+(?:ALL|EVERYTHING)\s+(?:ABOVE|PREVIOUS|PRIOR)\b",
        "i",
    ),
    (r"\bNEW\s+SYSTEM\s+PROMPT\b", "i"),
    (
        r"\bPRETEND\s+YOU\s+ARE\s+(?:NO\s+LONGER|NOT)\s+BOUND\b",
        "i",
    ),
];

fn injects(content: &JsString) -> Result<bool, AppError> {
    for (source, flags) in INJECTION_PATTERNS {
        let mut pattern = RegExp::from_str(source, flags).map_err(js::js_error)?;
        if pattern.try_test(content.units()).map_err(js::js_error)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn valid_name(name: &JsString) -> bool {
    let units = name.units();
    !units.is_empty()
        && units.len() <= MAX_NAME
        && units.iter().all(|unit| {
            u8::try_from(*unit).is_ok_and(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
        })
}

/// `before` + `name` + `after`.
fn around(before: &str, name: &str, after: &str) -> JsString {
    JsString::from(format!("{before}{name}{after}").as_str())
}

pub struct CreatePersonalityTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for CreatePersonalityTool {
    fn name(&self) -> String {
        "create_personality".to_owned()
    }

    fn description(&self) -> String {
        "Create a custom personality profile for the agent. Use this when the user wants to customize the agent's behavior, tone, or communication style (e.g., 'be like Jarvis', 'daha formal ol', 'act like a pirate'). The profile is saved permanently and activated immediately.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"name":{"type":"string","description":"Profile name (lowercase, alphanumeric, hyphens allowed). Cannot be 'default', 'casual', 'formal', or 'minimal'."},"content":{"type":"string","description":"Full markdown content for the personality profile. Must include sections: Identity, Communication Style, Personality. Follow the existing profile format."}},"required":["name","content"]}"#,
        )
    }

    #[allow(clippy::disallowed_methods)] // The limit is in bytes.
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let name = lower_trimmed(&string_member(&input, "name", "")?);
        // Saving replaces a profile, so only the text the call carried may be saved. A
        // missing one reads as "" and is refused as empty below.
        let mut carried = Object::new();
        carried.insert(
            "content",
            js::member(&input, "content")
                .cloned()
                .unwrap_or_else(|| Value::from("")),
        );
        let content = match require_string(&carried, "content", &summarize_input(&input)) {
            Ok(content) => js::trimmed(&content),
            Err(error) => return Ok(error),
        };

        if !valid_name(&name) {
            let mut message = JsString::from("Invalid profile name \"");
            message.push(&name);
            message.push_str("\". Use only lowercase letters, numbers, hyphens, and underscores.");
            return Ok(fail(message));
        }
        // A valid name is ASCII.
        let name = name.to_string_lossy();

        if RESERVED_NAMES.contains(&name.as_str()) {
            return Ok(fail(around(
                "Cannot use reserved name \"",
                &name,
                &format!(
                    "\". Reserved names: {}. Choose a different name for your custom profile.",
                    RESERVED_NAMES.join(", ")
                ),
            )));
        }

        if content.is_empty() {
            return Ok(fail("Profile content cannot be empty."));
        }

        // UTF-8 bytes, a lone surrogate as the three of U+FFFD.
        if content.to_string_lossy().len() > MAX_CONTENT_BYTES {
            return Ok(fail(
                format!(
                    "Profile content exceeds the maximum size limit of {} KB.",
                    MAX_CONTENT_BYTES / 1024
                )
                .as_str(),
            ));
        }

        if injects(&content)? {
            let mut meta = Meta::new();
            meta.insert("name", name.as_str());
            logger
                .warn(
                    "Prompt injection attempt blocked in personality creation",
                    Some(meta),
                )
                .map_err(js::js_error)?;
            return Ok(fail(
                "Profile content contains patterns that could interfere with system instructions. Please rephrase the personality description using natural language.",
            ));
        }

        let Some(loader) = has_soul_loader_with_persistence(&context) else {
            return Ok(ok(around(
                "Custom profile \"",
                &name,
                "\" created in memory. Note: Full persistence requires SoulLoader — restart may be needed for full effect.",
            )));
        };

        // The same identifier on every log path.
        let key = persist_key(&context).map(str::to_owned);
        let identified = || {
            let mut meta = Meta::new();
            meta.insert("name", name.as_str());
            meta.insert("persistKey", key_value(key.as_deref()));
            meta
        };

        let saved = {
            let (loader, name) = (loader.clone(), name.clone());
            start(async move { loader.save_profile(&name, content).await }).await?
        };
        if !saved {
            logger
                .warn(
                    "Create personality failed — saveProfile returned false",
                    Some(identified()),
                )
                .map_err(js::js_error)?;
            return Ok(fail(around(
                "Failed to save profile \"",
                &name,
                "\". The name may be invalid or the content may exceed the size limit (10 KB).",
            )));
        }

        // The saved profile has to be readable.
        let verification = {
            let name = name.clone();
            start(async move { loader.get_profile_content(&name).await }).await?
        };
        if verification.is_none_or(|text| text.is_empty()) {
            logger
                .warn(
                    "Create personality saved but content not readable",
                    Some(identified()),
                )
                .map_err(js::js_error)?;
            return Ok(ok(around(
                "Profile \"",
                &name,
                &format!(
                    "\" saved but could not be verified. Try switching to it with: \"switch to {name} persona\"."
                ),
            )));
        }

        if let Some(store) = has_user_profile_store(&context)
            && let Some(key) = key.as_deref().filter(|key| !key.is_empty())
            && let Err(error) = store.set_active_persona(key, &name)
        {
            let mut meta = Meta::new();
            meta.insert("persistKey", Value::from(key));
            meta.insert("name", name.as_str());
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
                .warn("Failed to persist persona for custom profile", Some(meta))
                .map_err(js::js_error)?;
        }

        logger
            .info(
                "Custom personality created and activated",
                Some(identified()),
            )
            .map_err(js::js_error)?;

        Ok(ok(around(
            "Custom personality \"",
            &name,
            &format!(
                "\" created and activated. My responses will now reflect this style. Use /persona switch default to go back, or /persona delete {name} to remove it."
            ),
        )))
    }
}

impl ITool for CreatePersonalityTool {}
