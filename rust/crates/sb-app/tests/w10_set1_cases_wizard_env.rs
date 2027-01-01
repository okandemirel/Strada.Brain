//! `setup-wizard.test.ts`, what needs no server: the lines of `.env`, the page and the addresses,
//! and which keys a save owns (round 9 #16).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_app::core::setup_wizard::{
    SETUP_DEFAULT_ENV_KEYS, SETUP_OWNED_ENV_KEYS, build_setup_access_url, build_setup_env_lines,
    build_setup_ready_url, has_configured_embedding_candidate, inject_setup_mode_marker,
    setup_owned_env_keys_for,
};
use sb_config::env_file::{PersistSetupOptions, describe_effective_budget, persist_setup};
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use w10_set1_world::{object, write};

const HOME: &str = "/home/someone";

/// Keys that look like a provider's only once they are put together.
const ANTHROPIC: &str = concat!("s", "k-ant");
const GEMINI: &str = concat!("s", "k-gem");
const OPENCODE: &str = concat!("s", "k-oc-test");

fn lines_for(answers: &[(&str, &str)]) -> Vec<String> {
    build_setup_env_lines(&object(answers), HOME, 3000.0).unwrap()
}

fn has(lines: &[String], line: &str) -> bool {
    lines.iter().any(|l| l == line)
}

fn starts(lines: &[String], prefix: &str) -> bool {
    lines.iter().any(|l| l.starts_with(prefix))
}

#[test]
fn detects_when_rag_lacks_an_embedding_capable_provider() {
    let candidate = |answers: &[(&str, &str)]| has_configured_embedding_candidate(&object(answers));
    assert!(!candidate(&[
        ("PROVIDER_CHAIN", "kimi"),
        ("KIMI_API_KEY", w10_set1_world::KIMI),
    ]));
    assert!(candidate(&[
        ("PROVIDER_CHAIN", "kimi,gemini"),
        ("KIMI_API_KEY", w10_set1_world::KIMI),
        ("GEMINI_API_KEY", "gem-key"),
    ]));
    assert!(!candidate(&[
        ("EMBEDDING_PROVIDER", "openai"),
        ("OPENAI_AUTH_MODE", "chatgpt-subscription"),
    ]));
    assert!(candidate(&[("EMBEDDING_PROVIDER", "ollama")]));
}

#[test]
fn injects_setup_mode_into_the_shared_portal_html() {
    let html = inject_setup_mode_marker("<html><head></head><body></body></html>");
    assert!(html.contains("meta name=\"strada-setup\""));
}

#[test]
fn prefers_a_dom_marker_on_the_root_element_when_one_exists() {
    let html =
        inject_setup_mode_marker("<html><head></head><body><div id=\"root\"></div></body></html>");
    assert!(html.contains("data-strada-setup=\"1\""));
}

#[test]
fn builds_a_cache_busted_setup_access_url_that_explicitly_enables_setup_mode() {
    assert_eq!(
        build_setup_access_url(3000, Some(12345.0)),
        "http://127.0.0.1:3000/?strada-setup=1&t=12345"
    );
}

#[test]
fn builds_a_canonical_ready_url_for_the_target_web_app() {
    assert_eq!(build_setup_ready_url(3000), "http://127.0.0.1:3000/");
}

#[test]
fn writes_embedding_model_when_provided_with_explicit_provider() {
    let lines = lines_for(&[
        ("PROVIDER_CHAIN", "ollama"),
        ("EMBEDDING_PROVIDER", "ollama"),
        ("EMBEDDING_MODEL", "bge-m3"),
    ]);
    assert!(has(&lines, "EMBEDDING_PROVIDER='ollama'"));
    assert!(has(&lines, "EMBEDDING_MODEL='bge-m3'"));
}

const KIMI_ONLY: [(&str, &str); 2] = [("PROVIDER_CHAIN", "kimi"), ("KIMI_API_KEY", "sk")];

fn kimi_with(key: &str, value: &str) -> Vec<String> {
    let mut answers = KIMI_ONLY.to_vec();
    answers.push((key, value));
    lines_for(&answers)
}

#[test]
fn writes_strada_daemon_enabled_true_explicitly_when_the_key_is_untouched_or_true_audit_10_1_10_6_d25()
 {
    let untouched = lines_for(&KIMI_ONLY);
    assert!(has(&untouched, "STRADA_DAEMON_ENABLED=true"));
    let explicit = kimi_with("STRADA_DAEMON_ENABLED", "true");
    assert!(has(&explicit, "STRADA_DAEMON_ENABLED=true"));
    let stated = explicit
        .iter()
        .filter(|l| l.starts_with("STRADA_DAEMON_ENABLED="));
    assert_eq!(stated.count(), 1);
}

#[test]
fn writes_strada_mcp_allow_project_local_only_when_the_save_states_it_cor_12() {
    let key = "STRADA_MCP_ALLOW_PROJECT_LOCAL";
    assert!(!starts(&lines_for(&KIMI_ONLY), &format!("{key}=")));
    assert!(has(&kimi_with(key, "true"), &format!("{key}=true")));
    assert!(!starts(&kimi_with(key, "yes please"), &format!("{key}=")));
}

#[test]
fn writes_strada_daemon_enabled_false_for_an_explicit_opt_out_guard() {
    let lines = kimi_with("STRADA_DAEMON_ENABLED", "false");
    assert!(has(&lines, "STRADA_DAEMON_ENABLED=false"));
    assert!(!has(&lines, "STRADA_DAEMON_ENABLED=true"));
}

#[test]
fn omits_embedding_model_when_provider_is_auto() {
    let lines = lines_for(&[
        ("PROVIDER_CHAIN", "claude"),
        ("ANTHROPIC_API_KEY", ANTHROPIC),
        ("GEMINI_API_KEY", GEMINI),
        ("EMBEDDING_MODEL", "ignored-because-auto"),
    ]);
    assert!(!starts(&lines, "EMBEDDING_MODEL="));
}

#[test]
fn writes_values_dotenv_reads_back_unchanged_windows_paths_quotes_cor_1() {
    let anthropic = concat!("s", "k-ant-a\"b");
    let openai = concat!("s", "k-it's");
    let gemini = concat!("AI", "za#frag");
    let answers = object(&[
        ("PROVIDER_CHAIN", "claude,openai,gemini"),
        ("ANTHROPIC_API_KEY", anthropic),
        ("OPENAI_API_KEY", openai),
        ("GEMINI_API_KEY", gemini),
        ("OBSIDIAN_ENABLED", "true"),
        ("OBSIDIAN_VAULT_PATH", "C:\\Users\\rachel\\notes"),
    ]);
    let lines = build_setup_env_lines(&answers, "C:\\repos\\new\\x", 3000.0).unwrap();
    let parsed = sb_config::dotenv::parse(&lines.join("\n")).unwrap();
    let value = |key: &str| {
        parsed
            .get(key)
            .and_then(Value::as_str)
            .map(|v| v.to_string_lossy())
            .unwrap()
    };
    assert_eq!(value("UNITY_PROJECT_PATH"), "C:\\repos\\new\\x");
    assert_eq!(value("ANTHROPIC_API_KEY"), anthropic);
    assert_eq!(value("OPENAI_API_KEY"), openai);
    assert_eq!(value("GEMINI_API_KEY"), gemini);
    assert_eq!(value("OBSIDIAN_VAULT_PATH"), "C:\\Users\\rachel\\notes");
    assert_eq!(value("PROVIDER_CHAIN"), "claude,openai,gemini");
}

#[test]
fn persists_opencode_base_url_and_opencode_default_model_alongside_the_api_key() {
    let lines = lines_for(&[
        ("PROVIDER_CHAIN", "opencode"),
        ("OPENCODE_API_KEY", OPENCODE),
        ("OPENCODE_BASE_URL", "https://opencode.ai/zen/v1"),
        ("OPENCODE_DEFAULT_MODEL", "opencode-go-1"),
    ]);
    assert!(has(&lines, &format!("OPENCODE_API_KEY='{OPENCODE}'")));
    assert!(has(
        &lines,
        "OPENCODE_BASE_URL='https://opencode.ai/zen/v1'"
    ));
    assert!(has(&lines, "OPENCODE_DEFAULT_MODEL='opencode-go-1'"));
    assert!(!starts(&lines, "OPENCODE_MODEL="));
}

#[test]
fn omits_opencode_default_model_when_the_value_contains_unsafe_characters() {
    let lines = lines_for(&[
        ("PROVIDER_CHAIN", "opencode"),
        ("OPENCODE_API_KEY", OPENCODE),
        ("OPENCODE_DEFAULT_MODEL", "bad model; rm -rf /"),
    ]);
    assert!(!starts(&lines, "OPENCODE_DEFAULT_MODEL="));
}

const CLAUDE_ONLY: [(&str, &str); 2] = [
    ("PROVIDER_CHAIN", "claude"),
    ("ANTHROPIC_API_KEY", ANTHROPIC),
];

#[test]
fn enables_the_codebase_memory_vault_by_default_during_setup() {
    assert!(has(&lines_for(&CLAUDE_ONLY), "STRADA_VAULT_ENABLED=true"));
}

#[test]
fn writes_autonomy_defaults_only_when_setup_enabled_autonomy() {
    let mut answers = CLAUDE_ONLY.to_vec();
    answers.push(("AUTONOMOUS_DEFAULT_HOURS", "48"));
    let disabled = lines_for(&answers);
    answers.push(("AUTONOMOUS_DEFAULT_ENABLED", "true"));
    let enabled = lines_for(&answers);
    assert!(has(&enabled, "AUTONOMOUS_DEFAULT_ENABLED=true"));
    assert!(has(&enabled, "AUTONOMOUS_DEFAULT_HOURS=48"));
    assert!(has(&disabled, "AUTONOMOUS_DEFAULT_ENABLED=false"));
    assert!(
        !disabled
            .iter()
            .any(|l| l.contains("AUTONOMOUS_DEFAULT_HOURS"))
    );
}

#[test]
fn writes_provider_model_defaults_from_presets_and_explicit_overrides() {
    let lines = lines_for(&[
        ("PROVIDER_CHAIN", "claude,gemini"),
        ("SYSTEM_PRESET", "balanced"),
        ("ANTHROPIC_API_KEY", ANTHROPIC),
        ("GEMINI_API_KEY", GEMINI),
        ("OPENAI_MODEL", "gpt-5.4"),
    ]);
    for line in [
        "CLAUDE_MODEL='claude-sonnet-5'",
        "DEEPSEEK_MODEL='deepseek-chat'",
        "GEMINI_MODEL='gemini-3-flash-preview'",
        "OPENAI_MODEL='gpt-5.4'",
    ] {
        assert!(has(&lines, line), "{line}: {lines:?}");
    }
}

#[test]
fn writes_claude_subscription_env_lines_when_setup_selects_bearer_auth() {
    let lines = lines_for(&[
        ("PROVIDER_CHAIN", "claude"),
        ("ANTHROPIC_AUTH_MODE", "claude-subscription"),
        ("ANTHROPIC_AUTH_TOKEN", "claude-subscription-token-123456"),
    ]);
    assert!(has(&lines, "ANTHROPIC_AUTH_MODE='claude-subscription'"));
    assert!(has(
        &lines,
        "ANTHROPIC_AUTH_TOKEN='claude-subscription-token-123456'"
    ));
    assert!(!has(&lines, "ANTHROPIC_API_KEY"));
}

fn owned(answers: &[(&str, &str)]) -> Vec<&'static str> {
    setup_owned_env_keys_for(&object(answers)).unwrap()
}

const BUDGET: &str = "STRADA_BUDGET_DAILY_USD";

#[test]
fn drops_the_budget_key_from_the_owned_set_when_the_request_states_no_budget() {
    assert!(!owned(&[]).contains(&BUDGET));
    assert!(owned(&[]).contains(&"RAG_ENABLED"));
    assert_eq!(owned(&[]).len(), SETUP_OWNED_ENV_KEYS.len() - 1);
}

#[test]
fn keeps_owning_the_budget_key_when_the_request_states_one_guard() {
    assert!(owned(&[(BUDGET, "0")]).contains(&BUDGET));
    assert!(owned(&[("_budgetUnlimited", "true")]).contains(&BUDGET));
    assert!(owned(&[(BUDGET, "unlimited")]).contains(&BUDGET));
    assert_eq!(
        owned(&[("_budgetUnlimited", "true")]).len(),
        SETUP_OWNED_ENV_KEYS.len()
    );
    assert!(!SETUP_DEFAULT_ENV_KEYS.contains(&BUDGET));
}

/// Saves these answers over a `.env` with a zero budget: what the file says afterwards.
fn persisted(answers: &[(&str, &str)]) -> Object {
    let config = object(answers);
    let temp = TempDir::new().unwrap();
    let dir = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let env_path = format!("{}/.env", dir.to_str().unwrap());
    write(&env_path, "STRADA_BUDGET_DAILY_USD=0\nHAND_ADDED=yes\n");
    let lines = build_setup_env_lines(&config, HOME, 3000.0).unwrap();
    let owned = setup_owned_env_keys_for(&config).unwrap();
    let options = PersistSetupOptions {
        owned_keys: owned.iter().map(|k| (*k).to_owned()).collect(),
        ..PersistSetupOptions::default()
    };
    let out = Rc::new(RefCell::new(None));
    let slot = out.clone();
    sb_rt::run(async move {
        let result = persist_setup(&env_path, &lines, &options).await.unwrap();
        *slot.borrow_mut() = Some(result.effective);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

const SILENT_ON_BUDGET: [(&str, &str); 3] = [
    ("PROVIDER_CHAIN", "kimi"),
    ("KIMI_API_KEY", "sk"),
    ("RAG_ENABLED", "false"),
];

#[test]
fn keeps_an_existing_zero_budget_through_a_save_that_never_mentions_it() {
    let effective = persisted(&SILENT_ON_BUDGET);
    assert_eq!(effective.get(BUDGET), Some(&Value::from("0")));
    let budget = describe_effective_budget(&effective).unwrap();
    assert_eq!((budget.daily_usd, budget.unlimited), (Some(0.0), false));
}

#[test]
fn still_removes_the_budget_key_when_the_person_chose_unlimited_guard() {
    let mut answers = SILENT_ON_BUDGET.to_vec();
    answers.push(("_budgetUnlimited", "true"));
    let effective = persisted(&answers);
    assert_eq!(effective.get(BUDGET), None);
    assert_eq!(effective.get("HAND_ADDED"), Some(&Value::from("yes")));
}
