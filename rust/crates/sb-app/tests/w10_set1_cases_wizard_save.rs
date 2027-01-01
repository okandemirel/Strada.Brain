//! `setup-wizard.test.ts`, the saves. The original calls the save handler with the preflight
//! mocked; here the preflight is injected and the answers go over HTTP with the token.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::rc::Rc;
use std::time::Duration;

use sb_app::core::setup_wizard::SetupWizard;
use sb_config::core::setup_env_reload::{ReloadEnvOptions, reload_env_after_setup};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;
use w10_set1_world::{
    Browser, KIMI, Listing, Mock, Reply, World, assert_json, at, free_port, object, serve, write,
};

const OPENAI: &str = concat!("s", "k-openai");
const OPENCODE: &str = concat!("s", "k-opencode");
const DEEPSEEK: &str = concat!("s", "k-deepseek");

struct Suite {
    world: World,
    preflight: Mock,
}

impl Suite {
    fn new() -> Self {
        let world = World::new();
        world.configuration_folder();
        Self {
            world,
            preflight: Mock::default(),
        }
    }

    /// The `.env` as it stood before, which nothing has loaded into the environment.
    fn existing(&self, text: &str) {
        write(format!("{}/.strada/.env", self.world.home), text);
    }

    fn wizard_on(&self, port: u16) -> SetupWizard {
        let mut deps = self.world.deps();
        deps.preflight = self.preflight.preflight();
        self.world.wizard(deps, port)
    }

    /// The answers of `saveWizard` with no arguments.
    fn basic(&self) -> Vec<(&str, &str)> {
        vec![
            ("UNITY_PROJECT_PATH", &self.world.home),
            ("PROVIDER_CHAIN", "kimi"),
            ("KIMI_API_KEY", KIMI),
            ("RAG_ENABLED", "false"),
        ]
    }

    fn with<'a>(&'a self, more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut answers = self.basic();
        answers.retain(|(key, _)| !more.iter().any(|(k, _)| k == key));
        answers.extend_from_slice(more);
        answers
    }

    /// One wizard, one save.
    fn save(&self, answers: &[(&str, &str)]) -> Reply {
        let port = free_port();
        let body = body_of(answers);
        let out = serve(&self.wizard_on(port), port, move |browser| async move {
            Rc::new(browser.post("/api/setup", &body).await)
        });
        Rc::into_inner(out).unwrap()
    }
}

fn body_of(answers: &[(&str, &str)]) -> String {
    json::stringify(&Value::Object(object(answers))).unwrap()
}

fn text(value: &Value, path: &str) -> String {
    at(value, path)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no text at {path}"))
        .to_string_lossy()
}

#[test]
fn re_validates_the_project_path_during_save_using_the_resolved_home_directory_path() {
    let suite = Suite::new();
    let unresolved = format!("{}/./", suite.world.home);
    let reply = suite.save(&suite.with(&[("UNITY_PROJECT_PATH", &unresolved)]));
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        text(&reply.json(), "effectiveConfig.UNITY_PROJECT_PATH"),
        suite.world.home
    );
}

#[test]
fn accepts_project_paths_outside_the_home_directory_at_save_time() {
    let suite = Suite::new();
    // A temporary folder of its own, outside the home of the test.
    let outside = TempDir::new().unwrap();
    let outside = sb_log::node_fs::canonicalize(outside.path())
        .map(|p| (outside, p))
        .unwrap();
    let path = outside.1.to_str().unwrap();
    assert!(!path.starts_with(&format!(
        "{}{}",
        suite.world.home,
        std::path::MAIN_SEPARATOR
    )));
    let reply = suite.save(&suite.with(&[("UNITY_PROJECT_PATH", path)]));
    assert_eq!(reply.status, 200, "{}", reply.body);
}

#[test]
fn rejects_unsupported_curated_model_selections_during_setup_save() {
    let suite = Suite::new();
    let reply = suite.save(&suite.with(&[
        ("PROVIDER_CHAIN", "openai"),
        ("OPENAI_API_KEY", OPENAI),
        ("OPENAI_MODEL", "definitely-not-a-real-openai-model"),
    ]));
    assert_eq!(reply.status, 400);
    assert_json(
        &reply.json(),
        r#"{"success":false,"error":"Unsupported OPENAI_MODEL selection"}"#,
    );
}

#[test]
fn rejects_embedding_model_values_with_unsafe_characters_during_setup_save() {
    let suite = Suite::new();
    let reply = suite.save(&[
        ("UNITY_PROJECT_PATH", &suite.world.home),
        ("PROVIDER_CHAIN", "ollama"),
        ("EMBEDDING_PROVIDER", "ollama"),
        ("EMBEDDING_MODEL", "bad value; rm -rf /"),
    ]);
    assert_eq!(reply.status, 400);
    assert_json(
        &reply.json(),
        r#"{"success":false,"error":"Invalid EMBEDDING_MODEL value"}"#,
    );
}

const DEEPSEEK_FAILED: (&str, &str, &str) = (
    "deepseek",
    "DeepSeek",
    "DeepSeek health check failed. Verify the credential and network access.",
);
const DEEPSEEK_WARNING: &str = r#"{"providerId":"deepseek","providerName":"DeepSeek",
"detail":"DeepSeek health check failed. Verify the credential and network access."}"#;

#[test]
fn saves_configuration_with_provider_warnings_and_exposes_post_setup_bootstrap_data() {
    let suite = Suite::new();
    suite.preflight.answer(&["kimi"], &[DEEPSEEK_FAILED]);
    let port = free_port();
    let wizard = suite.wizard_on(port);
    let body = body_of(&suite.with(&[
        ("PROVIDER_CHAIN", "kimi,deepseek"),
        ("DEEPSEEK_API_KEY", DEEPSEEK),
        ("LANGUAGE_PREFERENCE", "tr"),
        ("AUTONOMOUS_DEFAULT_ENABLED", "true"),
        ("AUTONOMOUS_DEFAULT_HOURS", "48"),
    ]));
    let reply = serve(&wizard, port, move |browser| async move {
        Rc::new(browser.post("/api/setup", &body).await)
    });
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    assert_eq!(at(&body, "success"), Some(&Value::Bool(true)));
    assert_eq!(text(&body, "readyUrl"), format!("http://127.0.0.1:{port}/"));
    assert_json(
        at(&body, "providerWarnings").unwrap(),
        &format!("[{DEEPSEEK_WARNING}]"),
    );
    assert_json(
        at(&body, "postSetupBootstrap").unwrap(),
        r#"{"language":"tr","autonomy":{"enabled":true,"hours":48}}"#,
    );
    assert_eq!(text(&body, "readiness.state"), "degraded");
    assert_eq!(text(&body, "effectiveConfig.KIMI_API_KEY"), "<set>");
    assert_eq!(
        text(&body, "effectiveConfig.PROVIDER_CHAIN"),
        "kimi,deepseek"
    );

    let pending = wizard.get_pending_post_setup_bootstrap().unwrap();
    assert_eq!(pending.language, "tr");
    let autonomy = pending.autonomy.unwrap();
    assert!(autonomy.enabled);
    assert_eq!(autonomy.hours, Some(48.0));

    let env = suite.world.env_file();
    for line in [
        "PROVIDER_CHAIN='kimi,deepseek'".to_owned(),
        format!("KIMI_API_KEY='{KIMI}'"),
        format!("DEEPSEEK_API_KEY='{DEEPSEEK}'"),
        "AUTONOMOUS_DEFAULT_ENABLED=true".to_owned(),
        "AUTONOMOUS_DEFAULT_HOURS=48".to_owned(),
        "MULTI_AGENT_ENABLED=true".to_owned(),
        "TASK_DELEGATION_ENABLED=true".to_owned(),
    ] {
        assert!(env.contains(&line), "{line}: {env}");
    }
}

#[test]
fn preflights_opencode_with_the_saved_opencode_default_model_and_opencode_base_url_audit_10_4_d28()
{
    let suite = Suite::new();
    suite.preflight.answer(&["opencode"], &[]);
    let url = "https://opencode.example.test/v1";
    let reply = suite.save(&[
        ("UNITY_PROJECT_PATH", &suite.world.home),
        ("PROVIDER_CHAIN", "opencode"),
        ("OPENCODE_API_KEY", OPENCODE),
        ("OPENCODE_DEFAULT_MODEL", "vendor/chosen-model"),
        ("OPENCODE_BASE_URL", url),
        ("RAG_ENABLED", "false"),
    ]);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let calls = suite.preflight.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].names, ["opencode"]);
    let chosen = ("opencode".to_owned(), "vendor/chosen-model".to_owned());
    assert!(calls[0].models.contains(&chosen));
    assert_eq!(
        calls[0].base_urls,
        [("opencode".to_owned(), url.to_owned())]
    );
}

#[test]
fn passes_no_opencode_endpoint_to_preflight_when_opencode_is_not_configured_guard() {
    let suite = Suite::new();
    let reply = suite.save(&suite.basic());
    assert_eq!(reply.status, 200, "{}", reply.body);
    let calls = suite.preflight.calls.borrow();
    assert!(!calls[0].models.iter().any(|(p, _)| p == "opencode"));
    assert!(calls[0].base_urls.is_empty());
}

/// `GET /api/setup/existing`, then a save, of one wizard.
fn existing_then_save(suite: &Suite, answers: &[(&str, &str)]) -> (Value, Reply) {
    let port = free_port();
    let body = body_of(answers);
    let out = serve(&suite.wizard_on(port), port, move |browser| async move {
        let existing = browser.get("/api/setup/existing").await;
        let saved = browser.post("/api/setup", &body).await;
        Rc::new((existing, saved))
    });
    let (existing, saved) = Rc::into_inner(out).unwrap();
    (existing.json(), saved)
}

#[test]
fn carries_an_existing_strada_daemon_enabled_false_over_when_the_client_omits_the_key_and_reports_it_on_api_setup_existing_codex_review_of_0_a_25()
 {
    let suite = Suite::new();
    suite.existing("UNITY_PROJECT_PATH=/tmp/x\nSTRADA_DAEMON_ENABLED=false\n");
    let (existing, saved) = existing_then_save(&suite, &suite.basic());
    assert_json(
        &existing,
        r#"{"daemonEnabled":false,"globalDailyBudget":null}"#,
    );
    assert_eq!(saved.status, 200, "{}", saved.body);
    let env = suite.world.env_file();
    assert!(env.contains("STRADA_DAEMON_ENABLED=false"));
    assert!(!env.contains("STRADA_DAEMON_ENABLED=true"));
}

#[test]
fn reports_null_on_api_setup_existing_and_writes_the_default_on_when_nothing_set_the_key_guard() {
    let suite = Suite::new();
    let (existing, saved) = existing_then_save(&suite, &suite.basic());
    assert_json(
        &existing,
        r#"{"daemonEnabled":null,"globalDailyBudget":null}"#,
    );
    assert_eq!(saved.status, 200, "{}", saved.body);
    assert!(
        suite
            .world
            .env_file()
            .contains("STRADA_DAEMON_ENABLED=true")
    );
}

#[test]
fn reports_a_configured_zero_budget_on_api_setup_existing_and_keeps_it_across_a_save_codex_2026_09_17_round_8_12()
 {
    let suite = Suite::new();
    suite.existing("UNITY_PROJECT_PATH=/tmp/x\nSTRADA_BUDGET_DAILY_USD=0\n");
    let answers = suite.with(&[("STRADA_BUDGET_DAILY_USD", "0")]);
    let (existing, saved) = existing_then_save(&suite, &answers);
    assert_eq!(
        at(&existing, "globalDailyBudget"),
        Some(&Value::Number(0.0))
    );
    assert_eq!(saved.status, 200, "{}", saved.body);
    assert!(suite.world.env_file().contains("STRADA_BUDGET_DAILY_USD=0"));
}

#[test]
fn reports_an_unlimited_budget_as_null_whether_the_key_says_1_or_is_absent_guard() {
    let suite = Suite::new();
    suite.existing("UNITY_PROJECT_PATH=/tmp/x\nSTRADA_BUDGET_DAILY_USD=-1\n");
    let answers = suite.with(&[("_budgetUnlimited", "true")]);
    let (existing, saved) = existing_then_save(&suite, &answers);
    assert_eq!(at(&existing, "globalDailyBudget"), Some(&Value::Null));
    assert_eq!(saved.status, 200, "{}", saved.body);
    assert!(!suite.world.env_file().contains("STRADA_BUDGET_DAILY_USD"));
}

#[test]
fn blocks_saving_when_the_only_response_provider_fails_preflight_no_false_success() {
    let suite = Suite::new();
    suite.preflight.answer(
        &[],
        &[(
            "openai",
            "OpenAI",
            "The configured model \"gpt-4.1-mini\" is not accepted by the ChatGPT/Codex subscription endpoint (HTTP 400). Set the OpenAI model to a Codex-supported one (such as gpt-5.4) or switch OpenAI to API-key mode.",
        )],
    );
    let reply = suite.save(&[
        ("UNITY_PROJECT_PATH", &suite.world.home),
        ("PROVIDER_CHAIN", "openai"),
        ("OPENAI_AUTH_MODE", "chatgpt-subscription"),
        ("OPENAI_MODEL", "gpt-4.1-mini"),
        ("RAG_ENABLED", "false"),
    ]);
    assert_eq!(reply.status, 400, "{}", reply.body);
    let body = reply.json();
    assert_eq!(at(&body, "success"), Some(&Value::Bool(false)));
    let error = text(&body, "error");
    assert!(error.contains("gpt-4.1-mini"), "{error}");
    assert!(!error.to_lowercase().contains("sign in again"), "{error}");
}

#[test]
fn a_credential_the_save_removed_is_gone_from_the_handed_off_runtime_s_env_too_cor_14() {
    let suite = Suite::new();
    let removed = concat!("s", "k-removed");
    suite.existing(&format!(
        "UNITY_PROJECT_PATH=/tmp/old\nOPENAI_API_KEY={removed}\nTELEGRAM_BOT_TOKEN=1:old\n"
    ));
    // What the process loaded at startup, before setup ran.
    let mut env: Env = [
        ("OPENAI_API_KEY", removed),
        ("TELEGRAM_BOT_TOKEN", "1:old"),
        ("SHELL_ONLY", "kept"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();

    let port = free_port();
    let wizard = suite.wizard_on(port);
    let body = body_of(&suite.basic());
    let status = serve(&wizard, port, move |browser| async move {
        browser.post("/api/setup", &body).await.status
    });
    assert_eq!(status, 200);
    let path = format!("{}/.strada/.env", suite.world.home);
    reload_env_after_setup(ReloadEnvOptions {
        path: &path,
        env: &mut env,
        process_env: Some(&suite.world.env),
        removed_keys: &wizard.get_removed_env_keys(),
        home_dir: &suite.world.home,
    })
    .unwrap();

    assert_eq!(env.get("OPENAI_API_KEY"), None);
    assert_eq!(env.get("TELEGRAM_BOT_TOKEN"), None);
    assert_eq!(env.get("KIMI_API_KEY").map(String::as_str), Some(KIMI));
    assert_eq!(env.get("SHELL_ONLY").map(String::as_str), Some("kept"));
}

#[test]
fn keeps_a_key_a_person_added_by_hand_when_save_merges_into_the_existing_env_2_1_d29() {
    let suite = Suite::new();
    let stale = concat!("s", "k-stale");
    suite.existing(
        &[
            "# my notes",
            "UNITY_PROJECT_PATH=/tmp/old",
            "MY_CUSTOM_WEBHOOK_URL=https://hooks.example/abc",
            "LOG_LEVEL=debug",
            &format!("DEEPSEEK_API_KEY={stale}"),
            "",
        ]
        .join("\n"),
    );
    let reply = suite.save(&suite.basic());
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    let env = suite.world.env_file();
    let home = &suite.world.home;
    assert!(env.contains("MY_CUSTOM_WEBHOOK_URL=https://hooks.example/abc"));
    assert!(env.contains("# my notes"));
    assert!(env.contains("LOG_LEVEL=debug"));
    assert!(!env.contains("LOG_LEVEL=info"));
    assert!(env.contains(&format!("UNITY_PROJECT_PATH='{home}'")));
    assert!(!env.contains("UNITY_PROJECT_PATH=/tmp/old"));
    assert!(!env.contains("DEEPSEEK_API_KEY"));
    assert_eq!(
        text(&body, "effectiveConfig.MY_CUSTOM_WEBHOOK_URL"),
        "<set>"
    );
    assert_eq!(text(&body, "effectiveConfig.LOG_LEVEL"), "debug");
    assert!(!reply.body.contains("hooks.example"));
    let preserved = at(&body, "preservedKeys")
        .and_then(Value::as_array)
        .unwrap();
    for key in ["MY_CUSTOM_WEBHOOK_URL", "LOG_LEVEL"] {
        assert!(preserved.contains(&Value::from(key)), "{key}");
    }
    assert_eq!(&text(&body, "effectiveConfig.UNITY_PROJECT_PATH"), home);
}

#[test]
fn keeps_configured_web_and_dashboard_ports_when_save_re_runs_on_another_port_cor_2_web_path() {
    let suite = Suite::new();
    suite.existing("UNITY_PROJECT_PATH=/tmp/old\nWEB_CHANNEL_PORT=4000\nDASHBOARD_PORT=4100\n");
    let port = free_port();
    let body = body_of(&suite.basic());
    let status = serve(&suite.wizard_on(port), port, move |browser| async move {
        browser.post("/api/setup", &body).await.status
    });
    assert_eq!(status, 200);
    let env = suite.world.env_file();
    assert!(env.contains("WEB_CHANNEL_PORT=4000"));
    assert!(env.contains("DASHBOARD_PORT=4100"));
    assert!(!env.contains(&format!("WEB_CHANNEL_PORT={port}")));
    assert!(!env.contains("DASHBOARD_PORT=3100"));
}

#[test]
fn writes_the_wizard_s_port_and_the_default_dashboard_port_on_a_first_save() {
    let suite = Suite::new();
    let port = free_port();
    let body = body_of(&suite.basic());
    let status = serve(&suite.wizard_on(port), port, move |browser| async move {
        browser.post("/api/setup", &body).await.status
    });
    assert_eq!(status, 200);
    let env = suite.world.env_file();
    assert!(env.contains(&format!("WEB_CHANNEL_PORT={port}")));
    assert!(env.contains("DASHBOARD_PORT=3100"));
}

#[test]
fn writes_a_submitted_daemon_budget_and_obsidian_fields_and_reads_them_back_2_1_d24() {
    let suite = Suite::new();
    let reply = suite.save(&suite.with(&[
        ("STRADA_DAEMON_ENABLED", "true"),
        ("STRADA_DAEMON_DAILY_BUDGET", "2.5"),
        ("OBSIDIAN_ENABLED", "true"),
        ("OBSIDIAN_VAULT_PATH", "/Users/me/Vault"),
        ("OBSIDIAN_API_KEY", "obs-key"),
    ]));
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    let env = suite.world.env_file();
    for line in [
        "STRADA_DAEMON_DAILY_BUDGET=2.5",
        "OBSIDIAN_ENABLED=true",
        "OBSIDIAN_VAULT_PATH='/Users/me/Vault'",
        "OBSIDIAN_API_KEY='obs-key'",
    ] {
        assert!(env.contains(line), "{line}: {env}");
    }
    assert_eq!(
        text(&body, "effectiveConfig.STRADA_DAEMON_DAILY_BUDGET"),
        "2.5"
    );
    assert_eq!(
        text(&body, "effectiveConfig.OBSIDIAN_VAULT_PATH"),
        "/Users/me/Vault"
    );
    assert_eq!(text(&body, "effectiveConfig.OBSIDIAN_API_KEY"), "<set>");
}

#[test]
fn writes_a_global_budget_of_0_as_zero_and_shows_it_as_zero_unless_unlimited_was_chosen_2_1_d30() {
    let suite = Suite::new();
    let zero = suite.save(&suite.with(&[("STRADA_BUDGET_DAILY_USD", "0")]));
    assert_eq!(zero.status, 200, "{}", zero.body);
    assert!(suite.world.env_file().contains("STRADA_BUDGET_DAILY_USD=0"));
    assert_json(
        at(&zero.json(), "effectiveBudget").unwrap(),
        r#"{"dailyUsd":0,"unlimited":false,"display":"$0.00"}"#,
    );

    let unlimited = suite.save(&suite.with(&[
        ("STRADA_BUDGET_DAILY_USD", "0"),
        ("_budgetUnlimited", "true"),
    ]));
    assert_eq!(unlimited.status, 200, "{}", unlimited.body);
    assert!(!suite.world.env_file().contains("STRADA_BUDGET_DAILY_USD"));
    assert_json(
        at(&unlimited.json(), "effectiveBudget").unwrap(),
        r#"{"dailyUsd":null,"unlimited":true,"display":"unlimited"}"#,
    );
}

#[test]
fn refuses_an_unusable_budget_instead_of_silently_dropping_it_2_1_guard() {
    let suite = Suite::new();
    let reply = suite.save(&suite.with(&[("STRADA_BUDGET_DAILY_USD", "lots")]));
    assert_eq!(reply.status, 400);
    assert!(text(&reply.json(), "error").contains("STRADA_BUDGET_DAILY_USD"));
}

#[test]
fn accepts_a_model_id_that_came_from_the_same_live_listing_the_wizard_offered_2_3() {
    let suite = Suite::new();
    let live = "gpt-99-live-preview";
    let port = free_port();
    let mut deps = suite.world.deps();
    deps.preflight = suite.preflight.preflight();
    deps.probe_factory = Rc::new(move |_| {
        let listing: Rc<dyn IAIProvider> = Rc::new(Listing(vec![live.to_owned()]));
        Ok(listing)
    });
    let wizard = suite.world.wizard(deps, port);
    let answers = suite.with(&[
        ("PROVIDER_CHAIN", "openai"),
        ("OPENAI_API_KEY", OPENAI),
        ("OPENAI_MODEL", live),
    ]);
    let body = body_of(&answers);
    let probe = body_of(&[("provider", "openai"), ("key", concat!("s", "k-x"))]);
    let out = serve(&wizard, port, move |browser| async move {
        let offered = browser
            .post_without_token("/api/providers/models", &probe)
            .await;
        Rc::new((offered, browser.post("/api/setup", &body).await))
    });
    let (offered, saved) = &*out;
    assert_json(
        &offered.json(),
        r#"{"providers":[{"name":"openai","models":["gpt-99-live-preview"]}]}"#,
    );
    assert_eq!(saved.status, 200, "{}", saved.body);
    assert_eq!(text(&saved.json(), "effectiveConfig.OPENAI_MODEL"), live);

    // A fresh wizard that never served the id still refuses it.
    let stranger = suite.save(&answers);
    assert_eq!(stranger.status, 400, "{}", stranger.body);
}

/// Waits for the completion on a task of its own, as a promise that is not yet awaited.
fn waiting(wizard: &SetupWizard) -> sb_rt::Task<()> {
    let wizard = wizard.clone();
    sb_rt::start(async move { wizard.wait_for_completion().await })
}

async fn saved(browser: Browser, body: &str) {
    let reply = browser.post("/api/setup", body).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
}

#[test]
fn resolves_setup_completion_even_when_waiting_starts_after_save() {
    let suite = Suite::new();
    let port = free_port();
    let wizard = suite.wizard_on(port);
    let body = body_of(&suite.basic());
    let waited = wizard.clone();
    serve(&wizard, port, move |browser| async move {
        saved(browser, &body).await;
        tokio::time::timeout(Duration::from_secs(5), waited.wait_for_completion())
            .await
            .unwrap();
    });
}

#[test]
fn resolves_all_setup_waiters_before_and_after_save() {
    let suite = Suite::new();
    let port = free_port();
    let wizard = suite.wizard_on(port);
    let body = body_of(&suite.basic());
    let waited = wizard.clone();
    serve(&wizard, port, move |browser| async move {
        let early = waiting(&waited);
        saved(browser, &body).await;
        for waiter in [early, waiting(&waited), waiting(&waited)] {
            tokio::time::timeout(Duration::from_secs(5), waiter)
                .await
                .unwrap();
        }
    });
}

#[test]
fn after_a_failed_start_completion_waits_for_the_next_save_cor_7() {
    let suite = Suite::new();
    let port = free_port();
    let wizard = suite.wizard_on(port);
    let body = body_of(&suite.basic());
    let failing = wizard.clone();
    serve(&wizard, port, move |browser| async move {
        saved(browser, &body).await;
        failing.wait_for_completion().await;
        failing.mark_bootstrap_failed("Provider preflight failed.");

        let next = waiting(&failing);
        tokio::time::sleep(Duration::from_millis(20)).await;
        // The failed save is not a new one: the app must not be started again yet.
        assert!(!next.is_settled());

        browser.get_without_token("/?strada-setup=1&retry=1").await;
        saved(browser, &body).await;
        tokio::time::timeout(Duration::from_secs(5), next)
            .await
            .unwrap();
    });
}

#[test]
fn preserves_provider_warnings_across_setup_bootstrap_status_transitions() {
    let suite = Suite::new();
    suite.preflight.answer(&["kimi"], &[DEEPSEEK_FAILED]);
    let port = free_port();
    let wizard = suite.wizard_on(port);
    let body = body_of(&suite.with(&[
        ("PROVIDER_CHAIN", "kimi,deepseek"),
        ("DEEPSEEK_API_KEY", DEEPSEEK),
    ]));
    let marked = wizard.clone();
    let status = serve(&wizard, port, move |browser| async move {
        let completion = waiting(&marked);
        saved(browser, &body).await;
        completion.await;
        marked.mark_bootstrap_starting(Some("Strada is starting the main web app."));
        Rc::new(browser.get_without_token("/api/setup/status").await)
    });
    assert_json(
        &status.json(),
        &format!(
            r#"{{"state":"booting","detail":"Strada is starting the main web app.",
"readyUrl":"http://127.0.0.1:{port}/","providerWarnings":[{DEEPSEEK_WARNING}],
"postSetupBootstrap":{{"language":"en"}}}}"#
        ),
    );
}
