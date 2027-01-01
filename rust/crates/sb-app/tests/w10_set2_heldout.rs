//! W10-SET2: the checker's odd inputs for the exported functions, against what the original
//! returned (`heldout-pure.ts`).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_app::core::terminal_wizard::{
    ProviderAuthMode, RagInput, TERMINAL_WIZARD_DEFAULT_ENV_KEYS, WizardAnswers,
    find_available_setup_wizard_port, generate_env_content, get_browser_command,
    get_channel_credential_fields, get_opencode_base_url, get_remaining_response_provider_choices,
    resolve_rag_setup, sanitize_env_value, terminal_wizard_owned_env_keys_for,
    validate_channel_credentials, validate_unity_path,
};
use sb_js::json::{self, Value};
use sb_js::number::{number_to_string, to_number};
use sb_rt::Task;

fn recorded() -> &'static str {
    sb_replay::fixture_str!("sb-app/W10-SET2/pure/heldout.json")
}

fn cases(key: &str) -> Vec<Value> {
    list(&json::parse(recorded()).unwrap(), key)
}

fn list(of: &Value, key: &str) -> Vec<Value> {
    of.get(key).and_then(Value::as_array).unwrap().to_vec()
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.to_string_lossy())
}

/// The text under `key`; none for `null` and for what is not there.
fn text(of: &Value, key: &str) -> Option<String> {
    of.get(key).and_then(string)
}

fn number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        _ => panic!("no number"),
    }
}

fn texts(of: &Value, key: &str) -> Vec<String> {
    list(of, key).iter().map(|v| string(v).unwrap()).collect()
}

fn map(of: &Value, key: &str) -> HashMap<String, String> {
    of.get(key)
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|o| o.iter())
        .map(|(k, v)| (k.to_string_lossy(), string(v).unwrap()))
        .collect()
}

fn mode(name: &str) -> ProviderAuthMode {
    [
        ProviderAuthMode::ApiKey,
        ProviderAuthMode::ChatgptSubscription,
        ProviderAuthMode::ClaudeSubscription,
    ]
    .into_iter()
    .find(|mode| mode.as_str() == name)
    .unwrap()
}

fn answers(of: &Value) -> WizardAnswers {
    WizardAnswers {
        unity_project_path: text(of, "unityProjectPath").unwrap(),
        provider_chain: of.get("providerChain").map(|_| texts(of, "providerChain")),
        provider_credentials: map(of, "providerCredentials"),
        provider_auth_modes: map(of, "providerAuthModes")
            .into_iter()
            .map(|(name, value)| (name, mode(&value)))
            .collect(),
        api_key: text(of, "apiKey"),
        provider: text(of, "provider").unwrap(),
        openai_auth_mode: text(of, "openaiAuthMode").map(|m| mode(&m)),
        embedding_provider: text(of, "embeddingProvider"),
        embedding_api_key: text(of, "embeddingApiKey"),
        channel: text(of, "channel").unwrap(),
        channel_credentials: map(of, "channelCredentials"),
        opencode_platform: text(of, "opencodePlatform"),
        opencode_default_model: text(of, "opencodeDefaultModel"),
        language: text(of, "language").unwrap(),
        strada_mcp_allow_project_local: of
            .get("stradaMcpAllowProjectLocal")
            .and_then(Value::as_bool),
    }
}

#[test]
fn the_env_text_of_odd_answers() {
    for case in cases("env") {
        let ours = match generate_env_content(&answers(case.get("answers").unwrap())) {
            Ok(text) => {
                let (before, after) = text.split_once("setup on ").unwrap();
                let (_, after) = after.split_once('\n').unwrap();
                format!("{before}setup on <TS>\n{after}")
            }
            Err(error) => format!("<threw> {error}"),
        };
        assert_eq!(ours, text(&case, "text").unwrap());
    }
}

#[test]
fn channels_and_what_they_miss() {
    for case in cases("credentials") {
        let channel = text(&case, "channel").unwrap();
        let fields: Vec<&str> = get_channel_credential_fields(&channel)
            .iter()
            .map(|field| field.env_key)
            .collect();
        assert_eq!(fields, texts(&case, "fields"));
        let result = validate_channel_credentials(&channel, &map(&case, "values"));
        assert_eq!(result.error, text(&case, "error"));
        assert_eq!(result.valid, result.error.is_none());
    }
}

#[test]
fn rag_decisions() {
    for case in cases("rag") {
        let input = case.get("input").unwrap();
        let decision = resolve_rag_setup(&RagInput {
            provider_chain: texts(input, "providerChain"),
            provider_credentials: map(input, "providerCredentials"),
            embedding_provider: text(input, "embeddingProvider"),
            embedding_api_key: text(input, "embeddingApiKey"),
        });
        let enabled = case.get("ragEnabled").and_then(Value::as_bool);
        assert_eq!(Some(decision.rag_enabled), enabled);
        assert_eq!(
            Some(decision.embedding_provider),
            text(&case, "embeddingProvider")
        );
        assert_eq!(decision.reason, text(&case, "reason"));
    }
}

#[test]
fn owned_and_default_keys() {
    for case in cases("owned") {
        let (existing, generated) = (map(&case, "existing"), map(&case, "generated"));
        assert_eq!(
            terminal_wizard_owned_env_keys_for(&existing, &generated),
            texts(&case, "keys")
        );
    }
    let recorded = json::parse(recorded()).unwrap();
    assert_eq!(
        *TERMINAL_WIZARD_DEFAULT_ENV_KEYS,
        texts(&recorded, "defaults")
    );
}

#[test]
fn choices_left_addresses_and_cleaned_answers() {
    for case in cases("remaining") {
        assert_eq!(
            get_remaining_response_provider_choices(&texts(&case, "chain")),
            texts(&case, "left")
        );
    }
    for case in cases("opencode") {
        let platform = text(&case, "platform");
        assert_eq!(
            Some(get_opencode_base_url(platform.as_deref())),
            text(&case, "url").as_deref()
        );
    }
    for case in cases("sanitized") {
        assert_eq!(
            Some(sanitize_env_value(&text(&case, "text").unwrap())),
            text(&case, "clean")
        );
    }
}

#[cfg(unix)]
#[test]
fn paths_through_links() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let temp = sb_replay::TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    for folder in ["real/inner", "real/beside", "next"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    fs::write(root.join("file"), "").unwrap();
    symlink("real/inner", root.join("link")).unwrap();
    symlink("loop", root.join("loop")).unwrap();
    symlink("gone", root.join("dangling")).unwrap();
    let root = root.to_str().unwrap();
    for case in cases("paths") {
        let path = text(&case, "path").unwrap();
        let result = validate_unity_path(&format!("{root}{path}"));
        let error = result.error.map(|e| e.replace(root, "<ROOT>"));
        assert_eq!(error, text(&case, "error"), "{path:?}");
    }
}

#[test]
fn the_order_ports_are_asked_in() {
    for case in cases("ports") {
        let search = list(&case, "search");
        let ports =
            |of: &Value| -> Option<Vec<f64>> { Some(of.as_array()?.iter().map(number).collect()) };
        let preferred = to_number(&string(&search[0]).unwrap());
        let attempts = number_to_string(number(&search[1])).parse().unwrap();
        let free = ports(&search[2]).unwrap();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let asking = asked.clone();
        let answer = sb_rt::run(async move {
            let can_use = |port: f64| {
                asking.borrow_mut().push(number_to_string(port));
                let answer = Task::pending();
                answer.settle(Ok(free.contains(&port)));
                answer
            };
            let others = ports(&search[3]);
            find_available_setup_wizard_port(preferred, attempts, Some(&can_use), others.as_deref())
                .await
                .map_or_else(|error| error.to_string(), number_to_string)
        })
        .unwrap();
        assert_eq!(Some(asked.borrow().join(" ")), text(&case, "asked"));
        assert_eq!(Some(answer), text(&case, "answer"));
    }
}

#[test]
fn the_browser_of_each_platform() {
    for case in cases("browsers") {
        let (url, platform) = (
            text(&case, "url").unwrap(),
            text(&case, "platform").unwrap(),
        );
        let (program, args) = get_browser_command(&url, &platform);
        assert_eq!(Some(program), text(&case, "program").as_deref());
        assert_eq!(args, texts(&case, "args"));
    }
}
