//! `agents/providers/chatgpt-subscription-models.ts`: the models a ChatGPT/Codex subscription
//! offers, from the `models_cache.json` the Codex CLI writes next to its auth file.

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;

use crate::common::host_path;
use crate::common::openai_subscription_auth::{
    OPENAI_CHATGPT_AUTH_DEFAULT_FILE, expand_home_path, read_json,
};

fn type_error(message: &str) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

/// The `slug` values of the cache. A cache that is missing, unreadable or names no model is an
/// error, not an account with one model.
pub fn read_codex_cache_models(auth_file: Option<&str>) -> Result<Vec<JsString>, AppError> {
    let auth_file = expand_home_path(
        auth_file.unwrap_or(OPENAI_CHATGPT_AUTH_DEFAULT_FILE),
        None,
        None,
    );
    let cache_file = host_path::join(&[&host_path::dirname(&auth_file), "models_cache.json"]);
    let parsed = read_json(&cache_file)?;
    if matches!(parsed, Value::Null) {
        return Err(type_error(
            "Cannot read properties of null (reading 'models')",
        ));
    }
    let entries = match parsed.get("models") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(entries)) => entries,
        Some(_) => return Err(type_error("(parsed.models ?? []).map is not a function")),
    };
    let mut slugs: Vec<JsString> = Vec::new();
    for entry in entries {
        if let Some(slug) = entry.get("slug").and_then(Value::as_str)
            && !slug.is_empty()
            && !slugs.contains(slug)
        {
            slugs.push(slug.clone());
        }
    }
    if slugs.is_empty() {
        return Err(AppError::new("the Codex models cache names no model"));
    }
    Ok(slugs)
}
