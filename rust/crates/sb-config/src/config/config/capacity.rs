//! Capacity: usable provider accounts, from which the default wave width and sub-agent fan-out
//! are derived.

use sb_js::json::Value;
use sb_js::number::parse_int;

use super::assemble::Fields;

/// An explicit positive integer of the raw record, which tells an operator-set value apart from
/// the schema's default.
pub(super) fn explicit_int(raw: &Value, key: &str) -> Option<f64> {
    let value = raw.get(key)?.as_str()?.to_string_lossy();
    if sb_js::trim(&value).is_empty() {
        return None;
    }
    let parsed = parse_int(&value, 10);
    (parsed.is_finite() && parsed > 0.0).then_some(parsed)
}

/// Accounts with a key or a subscription.
pub(super) fn provider_account_count(f: &Fields) -> f64 {
    let filled = |key: &str| f.opt(key).is_some_and(|v| !v.is_empty());
    let anthropic = filled("anthropicApiKey")
        || (f.str("anthropicAuthMode") == "claude-subscription" && filled("anthropicAuthToken"));
    let openai = filled("openaiApiKey")
        || f.str("openaiAuthMode") == "chatgpt-subscription"
        || (filled("openaiSubscriptionAccessToken") && filled("openaiSubscriptionAccountId"))
        || filled("openaiChatgptAuthFile");
    let keys = [
        "deepseekApiKey",
        "qwenApiKey",
        "kimiApiKey",
        "minimaxApiKey",
        "groqApiKey",
        "mistralApiKey",
        "togetherApiKey",
        "fireworksApiKey",
        "geminiApiKey",
        "opencodeApiKey",
        "opencode2ApiKey",
        "opencode3ApiKey",
        "openrouterApiKey",
    ];
    let count = usize::from(anthropic)
        + usize::from(openai)
        + keys.into_iter().filter(|key| filled(key)).count();
    count as f64
}
