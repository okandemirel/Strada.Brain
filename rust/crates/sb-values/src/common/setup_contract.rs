//! `common/setup-contract.ts`. The guards take parsed JSON; the TypeScript stays for the portal.

use sb_js::json::Value;

pub const SETUP_QUERY_PARAM: &str = "strada-setup";

pub const SETUP_BOOTSTRAP_STATES: [&str; 5] = ["collecting", "saved", "booting", "ready", "failed"];

pub const POST_SETUP_BOOTSTRAP_LANGUAGES: [&str; 8] =
    ["en", "tr", "ja", "ko", "zh", "de", "es", "fr"];

#[derive(Clone, Debug, PartialEq)]
pub struct SetupProviderFailure {
    pub provider_id: String,
    pub provider_name: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PostSetupBootstrapAutonomy {
    /// Always true.
    pub enabled: bool,
    pub hours: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PostSetupBootstrap {
    pub language: String,
    pub autonomy: Option<PostSetupBootstrapAutonomy>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PostSetupBootstrapContext {
    pub chat_id: String,
    pub profile_id: String,
    pub profile_token: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetupStatusResponse {
    pub state: String,
    pub detail: Option<String>,
    pub ready_url: Option<String>,
    pub provider_failures: Option<Vec<SetupProviderFailure>>,
    pub provider_warnings: Option<Vec<SetupProviderFailure>>,
    pub post_setup_bootstrap: Option<PostSetupBootstrap>,
}

/// `typeof value === "object"` and not null. An array has none of the properties read here.
fn is_object(value: &Value) -> bool {
    matches!(value, Value::Object(_) | Value::Array(_))
}

/// A property; `None` where it is `undefined`.
fn property<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    let found = value.as_object()?.get(name)?;
    (!matches!(found, Value::Undefined)).then_some(found)
}

fn is_string(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::String(_)))
}

fn is_one_of(value: &Value, words: &[&str]) -> bool {
    value
        .as_str()
        .is_some_and(|text| words.iter().any(|word| *text == *word))
}

pub fn is_setup_bootstrap_state(value: &Value) -> bool {
    is_one_of(value, &SETUP_BOOTSTRAP_STATES)
}

pub fn is_setup_provider_failure(value: &Value) -> bool {
    is_object(value)
        && is_string(property(value, "providerId"))
        && is_string(property(value, "providerName"))
        && is_string(property(value, "detail"))
}

pub fn is_post_setup_bootstrap(value: &Value) -> bool {
    if !is_object(value)
        || !property(value, "language")
            .is_some_and(|l| is_one_of(l, &POST_SETUP_BOOTSTRAP_LANGUAGES))
    {
        return false;
    }
    let Some(autonomy) = property(value, "autonomy") else {
        return true;
    };
    if !is_object(autonomy) || property(autonomy, "enabled").and_then(Value::as_bool) != Some(true)
    {
        return false;
    }
    match property(autonomy, "hours") {
        None => true,
        Some(Value::Number(hours)) => (1.0..=168.0).contains(hours),
        Some(_) => false,
    }
}

pub fn is_setup_status_response(value: &Value) -> bool {
    if !is_object(value) || !property(value, "state").is_some_and(is_setup_bootstrap_state) {
        return false;
    }
    let text = |name| property(value, name).is_none_or(|v| is_string(Some(v)));
    let failures = |name| {
        property(value, name).is_none_or(|list| {
            list.as_array()
                .is_some_and(|items| items.iter().all(is_setup_provider_failure))
        })
    };
    text("detail")
        && text("readyUrl")
        && failures("providerFailures")
        && failures("providerWarnings")
        && property(value, "postSetupBootstrap").is_none_or(is_post_setup_bootstrap)
}
