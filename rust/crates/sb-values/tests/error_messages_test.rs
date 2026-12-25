//! `src/utils/error-messages.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::Value;
use sb_values::utils::error_messages::{
    Thrown, classify_error_message, classify_task_error_message, describe_tool_error,
};

const NETWORK: &str = "Could not connect to the AI provider. Please check your network connection and whether the service is running.";
const AUTH: &str =
    "Authentication failed with the AI provider. Please check your API key configuration.";
const BUDGET: &str =
    "Request budget exceeded. Please try a shorter request or wait before trying again.";
const CONTEXT: &str = "The conversation is too long for the current model. Try starting a new conversation or use a model with a larger context window.";

fn classify(message: &str) -> String {
    let message = JsString::from(message);
    classify_error_message(Thrown::Error(&message))
        .unwrap()
        .to_string_lossy()
}

fn task(message: &str) -> String {
    classify_task_error_message(&JsString::from(message)).to_string_lossy()
}

fn tool(message: &str) -> String {
    let message = JsString::from(message);
    describe_tool_error(Thrown::Error(&message))
        .unwrap()
        .to_string_lossy()
}

#[test]
fn keeps_an_enoent_on_a_networking_path_as_the_real_error() {
    let out = classify(
        "ENOENT: no such file or directory, open 'Assets/Scripts/Networking/PlayerSync.cs'",
    );
    assert_ne!(out, NETWORK);
    assert!(out.contains("ENOENT"), "{out}");
}

#[test]
fn reads_a_context_overflow_whose_token_count_contains_401_as_a_context_overflow() {
    let out = classify(
        "This model's maximum context length is 128000 tokens. However, your messages resulted in 140123 tokens.",
    );
    assert_eq!(out, CONTEXT);
}

#[test]
fn keeps_a_compile_error_naming_authentication_manager_cs_as_the_real_error() {
    let out = classify(
        "Assets/Scripts/AuthenticationManager.cs(12,5): error CS0246: The type 'Token' could not be found",
    );
    assert_ne!(out, AUTH);
    assert!(out.contains("CS0246"), "{out}");
}

#[test]
fn keeps_a_type_error_reading_budget_as_the_real_error() {
    let out = classify("Cannot read properties of undefined (reading 'budget')");
    assert_ne!(out, BUDGET);
    assert!(out.contains("reading 'budget'"), "{out}");
}

#[test]
fn keeps_a_path_segment_named_authentication_or_network_as_the_real_error() {
    assert_ne!(
        classify("Missing script in Assets/Network/Lobby.prefab"),
        NETWORK
    );
    assert_ne!(
        classify("Missing script in Assets/Authentication/Login.prefab"),
        AUTH
    );
}

#[test]
fn still_names_the_provider_failures_it_is_for() {
    for message in [
        "fetch failed",
        "connect ECONNREFUSED 127.0.0.1:11434",
        "getaddrinfo ENOTFOUND api.openai.com",
        "Network error while contacting the provider",
    ] {
        assert_eq!(classify(message), NETWORK, "{message}");
    }
    for message in [
        r#"Claude API error 401: {"type":"authentication_error"}"#,
        "401 Incorrect API key provided",
        "Request failed: Unauthorized",
        "Invalid API key",
        "Authentication failed",
    ] {
        assert_eq!(classify(message), AUTH, "{message}");
    }
    assert_eq!(classify("Daily budget exceeded ($5.00/$5.00)"), BUDGET);
    assert_eq!(
        classify("Delegation x not started: the calling run's budget is exhausted"),
        BUDGET
    );
    assert!(classify("Rate limit reached for gpt-4o").contains("Rate limit reached"));
    assert_eq!(
        classify("This operation was aborted"),
        "The request was cancelled."
    );
    assert!(classify("All providers failed: claude: fetch failed").contains("All AI providers"));
}

#[test]
fn does_not_turn_a_compile_error_under_networking_into_the_ai_provider_is_unreachable() {
    let out = task(
        "Compilation failed: Assets/Scripts/Networking/PlayerSync.cs(14,9): error CS0103: The name 'peer' does not exist",
    );
    assert!(!out.contains("unreachable"), "{out}");
    assert!(out.contains("CS0103"), "{out}");
}

#[test]
fn does_not_turn_a_missing_network_manager_prefab_into_a_network_outage() {
    let out = task("the NetworkManager prefab is missing from the boot scene");
    assert!(!out.contains("unreachable"), "{out}");
    assert!(out.contains("NetworkManager"), "{out}");
}

#[test]
fn does_not_turn_a_storage_migration_error_mentioning_budget_into_a_budget_stop() {
    let out = task("Budget source migration not applied. Call migrateBudgetSource() first.");
    assert!(!out.contains("request budget was exceeded"), "{out}");
}

#[test]
fn returns_a_restart_interruption_verbatim() {
    let message = "Task interrupted by system restart. Resume is available after restart.";
    assert_eq!(task(message), message);
}

#[test]
fn gives_the_model_the_real_message_sanitized() {
    assert_eq!(tool("fetch failed"), "fetch failed");
    assert!(
        tool("ENOENT: no such file or directory, open 'Assets/Scripts/Networking/PlayerSync.cs'")
            .contains("Networking/PlayerSync.cs")
    );
    let key = ["sk-ant-", "abcdefghijklmnop"].concat();
    assert!(!tool(&format!("token is {key}")).contains(&key));
}

#[test]
fn says_something_when_the_thrown_value_carries_no_message() {
    let nothing = describe_tool_error(Thrown::Value(&Value::Undefined)).unwrap();
    assert!(!nothing.is_empty());
    assert!(!tool("").is_empty());
}
