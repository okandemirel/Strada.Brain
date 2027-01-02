//! `bootstrap-providers.test.ts`. Where the original mocks a module, the same collaborator is
//! passed in (preflight, embedding resolver) or the real one runs over a fake `fetch` that never
//! leaves the process. No program is started.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1_support;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_app::core::bootstrap_providers::{
    EmbeddingSource, EmbeddingSourceResult, ProviderBootDeps, apply_flat_fee_rates,
    describe_embedding_consumers, initialize_ai_provider,
    is_transient_embedding_verification_error, resolve_and_cache_embeddings,
};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{EmbeddingState, ProviderInitResult};
use sb_app::core::response_provider_preflight::{
    Preflight, ResponseProviderPreflightFailure, ResponseProviderPreflightResult,
};
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_config::config::model_selection_settings::{ModelPin, ModelSelectionMode};
use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::EmbeddingBatch;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Level;
use sb_log::logger::create_logger;
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_outage::{
    is_current_chain_member_name, set_live_chain_member_names,
};
use sb_providers::agents::providers::selection::model_pins::pin_for;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::TempDir;
use sb_rt::Task;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use w10_boot1_support::{Log, base_config, resolved, strings};

fn key(tail: &str) -> Option<String> {
    Some(["s", "k-", tail].concat())
}

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

/// Every provider call answers from here. Ollama is unreachable unless the case says otherwise.
#[derive(Default)]
struct Network {
    ollama_reachable: Cell<bool>,
    asked: RefCell<Vec<String>>,
}

impl Fetch for Network {
    fn fetch(&self, url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.asked.borrow_mut().push(url.to_owned());
        if url.contains("11434") && !self.ollama_reachable.get() {
            return settled(Err(Thrown::type_error("not reachable")));
        }
        let body = Once::of(r#"{"data":[],"has_more":false}"#);
        let mut headers = Headers::new();
        headers.push("content-type", "application/json");
        settled(Ok(Response::new(200.0, headers, Some(body))))
    }
}

struct Once(RefCell<Option<Vec<u8>>>);

impl Once {
    fn of(text: &str) -> Rc<Self> {
        Rc::new(Self(RefCell::new(Some(text.as_bytes().to_vec()))))
    }
}

impl sb_net::net::BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        settled(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.borrow_mut().take();
        settled(Ok(()))
    }
}

struct NoPrograms;

impl SpawnSync for NoPrograms {
    fn spawn_sync(
        &self,
        _command: &str,
        _args: &[&str],
        _options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        Ok(SyncResult {
            status: Some(1),
            ..SyncResult::default()
        })
    }
}

fn answer(passed: &[&str], failures: &[(&str, &str)]) -> ResponseProviderPreflightResult {
    ResponseProviderPreflightResult {
        passed_provider_ids: passed.iter().map(|p| (*p).to_owned()).collect(),
        failures: failures
            .iter()
            .map(|(id, detail)| ResponseProviderPreflightFailure {
                provider_id: (*id).to_owned(),
                provider_name: (*id).to_owned(),
                detail: (*detail).to_owned(),
            })
            .collect(),
    }
}

/// `makeConfig()` and the mocks of one case.
struct Suite {
    folder: TempDir,
    config: Config,
    log: Log,
    network: Rc<Network>,
    /// The preflight's answers in turn; the last one stays.
    answers: Rc<RefCell<VecDeque<ResponseProviderPreflightResult>>>,
    preflighted: Rc<RefCell<Vec<Vec<String>>>>,
}

impl Suite {
    fn new() -> Self {
        // The providers and the embedding cache ask for the process's logger.
        static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
        let logs = LOGS.get_or_init(|| TempDir::new().unwrap());
        create_logger("error", &format!("{}/log.txt", logs.path())).unwrap();
        let folder = TempDir::new().unwrap();
        let config = base_config(&resolved(&folder));
        Self {
            folder,
            config,
            log: Log::new(),
            network: Rc::default(),
            answers: Rc::new(RefCell::new(VecDeque::from([answer(&[], &[])]))),
            preflighted: Rc::default(),
        }
    }

    fn preflight_answers(&self, answers: Vec<ResponseProviderPreflightResult>) {
        *self.answers.borrow_mut() = answers.into();
    }

    fn preflight(&self) -> Preflight {
        let (answers, calls) = (self.answers.clone(), self.preflighted.clone());
        Rc::new(move |names, _credentials, _models, _base_urls| {
            calls.borrow_mut().push(names);
            let mut answers = answers.borrow_mut();
            let next = if answers.len() > 1 {
                answers.pop_front().unwrap()
            } else {
                answers[0].clone()
            };
            Box::pin(async move { Ok(next) })
        })
    }

    fn boot_with(
        &self,
        preflight: Preflight,
        then: impl FnOnce(&ProviderInitResult) + 'static,
    ) -> Result<(), AppError> {
        let env = sb_log::runtime_paths::Env::from([("HOME".to_owned(), resolved(&self.folder))]);
        let deps = ProviderBootDeps {
            providers: ProviderDeps {
                http: self.network.clone(),
                env: env.clone().into(),
                spawn_sync: Rc::new(NoPrograms),
            },
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), env),
            db: sb_sqlite::Db::spawn().unwrap(),
            preflight,
        };
        let (config, logger) = (self.config.clone(), self.log.logger);
        sb_rt::run(async move {
            let result = initialize_ai_provider(&config, &deps, logger).await?;
            then(&result);
            if let Some(served) = &result.served {
                served.catalog.stop_auto_refresh();
            }
            Ok(())
        })
        .unwrap()
    }

    fn boot(&self, then: impl FnOnce(&ProviderInitResult) + 'static) -> Result<(), AppError> {
        self.boot_with(self.preflight(), then)
    }

    fn refusal(&self) -> AppError {
        let error = self
            .boot(|_| panic!("the boot must be refused"))
            .unwrap_err();
        assert_eq!(error.name, "AppError");
        error
    }
}

/// What the manager and the notices of a boot say.
#[derive(Clone, Default)]
struct Booted {
    notices: Rc<RefCell<Vec<String>>>,
    available: Rc<RefCell<Vec<String>>>,
    ollama: Rc<Cell<bool>>,
    health: Rc<Cell<Option<bool>>>,
}

impl Booted {
    fn of(suite: &Suite) -> Self {
        let booted = Self::default();
        let into = booted.clone();
        suite
            .boot(move |result| {
                into.notices.borrow_mut().clone_from(&result.notices);
                *into.available.borrow_mut() = result
                    .manager
                    .list_available()
                    .into_iter()
                    .map(|e| e.name)
                    .collect();
                into.ollama.set(result.manager.is_available("ollama"));
                into.health.set(result.health_check_passed);
            })
            .unwrap();
        booted
    }

    fn noticed(&self, parts: &[&str]) -> bool {
        self.notices
            .borrow()
            .iter()
            .any(|n| parts.iter().all(|part| n.contains(part)))
    }
}

// ─── initializeAIProvider — explicit chain ──────────────────────────────────

#[test]
fn bootstrap_providers_initialize_ai_provider_explicit_chain_holds_model_pins_before_it_builds_a_provider_with_model_selection_off()
 {
    let mut suite = Suite::new();
    suite.config.provider_chain = text("gemini");
    suite.config.gemini_api_key = text("gem-key");
    suite.config.model_selection.mode = ModelSelectionMode::Off;
    suite.config.model_selection.pins = vec![ModelPin {
        seat: "gemini".to_owned(),
        model: "pinned-model".to_owned(),
    }];
    // The preflight runs before the first provider is built.
    let pinned = Rc::new(RefCell::new(None));
    let slot = pinned.clone();
    let preflight: Preflight = Rc::new(move |_, _, _, _| {
        *slot.borrow_mut() = pin_for("gemini", Some("another-model"));
        Box::pin(async { Ok(answer(&["gemini"], &[])) })
    });
    suite.boot_with(preflight, |_| {}).unwrap();
    assert_eq!(pinned.borrow().as_deref(), Some("pinned-model"));
}

#[test]
fn bootstrap_providers_initialize_ai_provider_explicit_chain_builds_a_provider_chain_from_configured_provider_chain()
 {
    let mut suite = Suite::new();
    suite.config.provider_chain = text("gemini,deepseek");
    suite.config.gemini_api_key = text("gem-key");
    suite.config.deepseek_api_key = text("dk-key");
    suite.preflight_answers(vec![answer(&["gemini", "deepseek"], &[])]);

    let booted = Booted::of(&suite);

    assert_eq!(*suite.preflighted.borrow(), [["gemini", "deepseek"]]);
    let built = suite
        .log
        .lines(Level::Info, "AI provider chain initialized");
    assert_eq!(
        built[0].get("chain"),
        Some(&strings(&["gemini", "deepseek"]))
    );
    assert!(booted.available.borrow().iter().any(|n| n == "gemini"));
    assert!(booted.available.borrow().iter().any(|n| n == "deepseek"));
    assert!(booted.notices.borrow().is_empty());
}

#[test]
fn bootstrap_providers_initialize_ai_provider_explicit_chain_throws_no_ai_provider_when_configured_providers_lack_credentials()
 {
    let mut suite = Suite::new();
    suite.config.provider_chain = text("gemini");

    let error = suite.refusal();

    assert_eq!(error.code.as_deref(), Some("NO_AI_PROVIDER"));
    assert_eq!(
        error.message,
        "Configured AI providers are missing usable credentials: gemini."
    );
}

#[test]
fn bootstrap_providers_initialize_ai_provider_explicit_chain_throws_no_healthy_ai_provider_when_preflight_fails_for_chain_providers()
 {
    let mut suite = Suite::new();
    suite.config.provider_chain = text("gemini");
    suite.config.gemini_api_key = text("gem-key");
    suite.preflight_answers(vec![answer(&[], &[("gemini", "timeout")])]);

    let error = suite.refusal();

    assert_eq!(error.code.as_deref(), Some("NO_HEALTHY_AI_PROVIDER"));
    assert_eq!(
        error.message,
        "Configured AI providers failed preflight. gemini: timeout"
    );
}

#[test]
fn bootstrap_providers_initialize_ai_provider_explicit_chain_boots_on_a_healthy_fallback_when_the_primary_provider_fails_preflight()
 {
    let mut suite = Suite::new();
    suite.config.provider_chain = text("openai,kimi");
    suite.config.openai_api_key = key("openai");
    suite.config.kimi_api_key = key("kimi");
    suite.preflight_answers(vec![answer(
        &["kimi"],
        &[("openai", "HTTP 429 usage limit reached")],
    )]);

    let booted = Booted::of(&suite);

    // Said loudly: the user is getting a different model than they configured.
    let warned = suite.log.lines(
        Level::Warn,
        "Primary AI provider failed preflight; falling back",
    );
    assert_eq!(
        warned[0].get("demotedPrimary"),
        Some(&Value::from("openai"))
    );
    assert_eq!(warned[0].get("healthy"), Some(&strings(&["kimi"])));
    assert!(booted.noticed(&["Primary AI provider \"openai\" failed"]));
    assert!(booted.noticed(&["running on \"kimi\""]));
}

#[test]
fn bootstrap_providers_initialize_ai_provider_explicit_chain_still_refuses_to_boot_when_nothing_in_the_chain_is_healthy()
 {
    let mut suite = Suite::new();
    suite.config.provider_chain = text("openai,kimi");
    suite.config.openai_api_key = key("openai");
    suite.config.kimi_api_key = key("kimi");
    suite.preflight_answers(vec![answer(
        &[],
        &[("openai", "HTTP 429"), ("kimi", "invalid key")],
    )]);

    assert_eq!(
        suite.refusal().code.as_deref(),
        Some("NO_HEALTHY_AI_PROVIDER")
    );
}

// ─── initializeAIProvider — Anthropic direct ────────────────────────────────

#[test]
fn bootstrap_providers_initialize_ai_provider_anthropic_direct_uses_claude_provider_when_anthropic_api_key_is_set_and_no_chain()
 {
    let mut suite = Suite::new();
    suite.config.anthropic_api_key = key("ant-123");

    Booted::of(&suite);

    let logged = suite.log.lines(Level::Info, "AI provider initialized");
    assert_eq!(logged[0].get("name"), Some(&Value::from("claude")));
    assert!(suite.preflighted.borrow().is_empty());
}

#[test]
fn bootstrap_providers_initialize_ai_provider_anthropic_direct_uses_claude_provider_subscription_mode_when_configured()
 {
    let mut suite = Suite::new();
    suite.config.anthropic_auth_mode = Some(AnthropicAuthMode::ClaudeSubscription);
    suite.config.anthropic_auth_token = text("auth-tok");

    Booted::of(&suite);

    let logged = suite.log.lines(Level::Info, "AI provider initialized");
    assert_eq!(logged[0].get("name"), Some(&Value::from("claude")));
}

// ─── initializeAIProvider — auto-detect ─────────────────────────────────────

#[test]
fn bootstrap_providers_initialize_ai_provider_auto_detect_auto_detects_providers_from_available_api_keys()
 {
    let mut suite = Suite::new();
    suite.config.gemini_api_key = text("gem-key");
    suite.preflight_answers(vec![answer(&["gemini"], &[])]);

    Booted::of(&suite);

    assert_eq!(
        suite
            .log
            .lines(Level::Info, "AI provider auto-detected from available keys")
            .len(),
        1
    );
}

#[test]
fn bootstrap_providers_initialize_ai_provider_auto_detect_throws_no_ai_provider_when_no_keys_are_available()
 {
    let error = Suite::new().refusal();
    assert_eq!(error.code.as_deref(), Some("NO_AI_PROVIDER"));
    assert_eq!(
        error.message,
        "No AI provider configured. Please set at least one provider API key."
    );
}

#[test]
fn bootstrap_providers_initialize_ai_provider_auto_detect_throws_no_healthy_ai_provider_when_all_auto_detected_providers_fail_preflight()
 {
    let mut suite = Suite::new();
    suite.config.deepseek_api_key = text("dk-key");
    suite.preflight_answers(vec![answer(&[], &[("deepseek", "unreachable")])]);

    let error = suite.refusal();

    assert_eq!(error.code.as_deref(), Some("NO_HEALTHY_AI_PROVIDER"));
    assert_eq!(
        error.message,
        "No AI provider passed preflight. deepseek: unreachable"
    );
}

// ─── initializeAIProvider — health check and Ollama ─────────────────────────

#[test]
fn bootstrap_providers_initialize_ai_provider_health_check_runs_health_check_and_logs_success() {
    let mut suite = Suite::new();
    suite.config.anthropic_api_key = key("ant-123");

    let booted = Booted::of(&suite);

    assert_eq!(booted.health.get(), Some(true));
    assert_eq!(
        suite
            .log
            .lines(Level::Info, "AI provider health check passed")
            .len(),
        1
    );
}

#[test]
fn bootstrap_providers_initialize_ai_provider_ollama_reachability_marks_ollama_verified_when_reachable()
 {
    let mut suite = Suite::new();
    suite.config.anthropic_api_key = key("ant-123");
    suite.network.ollama_reachable.set(true);

    assert!(Booted::of(&suite).ollama.get());
}

#[test]
fn bootstrap_providers_initialize_ai_provider_ollama_reachability_does_not_mark_ollama_verified_when_unreachable()
 {
    let mut suite = Suite::new();
    suite.config.anthropic_api_key = key("ant-123");

    assert!(!Booted::of(&suite).ollama.get());
    assert!(
        suite
            .network
            .asked
            .borrow()
            .iter()
            .any(|url| url == "http://localhost:11434/api/tags")
    );
}

// ─── the chain the outage measure walks ─────────────────────────────────────

/// Each case starts from the undeclared state.
fn undeclared() -> Suite {
    set_live_chain_member_names(&[]);
    Suite::new()
}

#[test]
fn bootstrap_providers_initialize_ai_provider_declares_the_chain_the_outage_measure_walks_provider_chain_strict_keeps_the_configured_chain_exhaustive_no_auto_appended_fallbacks_measured_2026_09_09_openai_appended_to_a_project_pinned_to_open_code()
 {
    let mut suite = undeclared();
    suite.config.provider_chain = text("openai");
    suite.config.provider_chain_strict = true;
    suite.config.openai_api_key = key("openai");
    suite.config.kimi_api_key = key("kimi");
    suite.preflight_answers(vec![answer(&["openai"], &[])]);

    let booted = Booted::of(&suite);

    assert!(!booted.noticed(&["Auto-appended fallback providers"]));
    assert!(booted.noticed(&["PROVIDER_CHAIN is strict: not appending kimi"]));
    assert!(is_current_chain_member_name("openai"));
    assert!(!is_current_chain_member_name("kimi"));
}

#[test]
fn bootstrap_providers_initialize_ai_provider_declares_the_chain_the_outage_measure_walks_declares_auto_appended_fallbacks_not_just_the_configured_chain_audited_2026_09_02()
 {
    let mut suite = undeclared();
    suite.config.provider_chain = text("openai");
    suite.config.openai_api_key = key("openai");
    suite.config.kimi_api_key = key("kimi");
    suite.preflight_answers(vec![answer(&["openai"], &[]), answer(&["kimi"], &[])]);

    let booted = Booted::of(&suite);

    assert!(booted.noticed(&["Auto-appended fallback providers: kimi"]));
    assert!(is_current_chain_member_name("openai"));
    assert!(is_current_chain_member_name("kimi"));
    // Still scoped: a de-configured provider's stale entry is not capacity.
    assert!(!is_current_chain_member_name("gemini"));
}

#[test]
fn bootstrap_providers_initialize_ai_provider_declares_the_chain_the_outage_measure_walks_declares_the_chain_on_the_auto_detect_boot_path_audited_2026_09_02()
 {
    let mut suite = undeclared();
    suite.config.gemini_api_key = text("gem-key");
    suite.preflight_answers(vec![answer(&["gemini"], &[])]);

    Booted::of(&suite);

    assert!(is_current_chain_member_name("gemini"));
    assert!(!is_current_chain_member_name("kimi"));
}

#[test]
fn bootstrap_providers_initialize_ai_provider_declares_the_chain_the_outage_measure_walks_declares_the_chain_on_the_anthropic_direct_boot_path_audited_2026_09_02()
 {
    let mut suite = undeclared();
    suite.config.anthropic_api_key = key("ant-123");

    Booted::of(&suite);

    assert!(is_current_chain_member_name("claude"));
    assert!(!is_current_chain_member_name("kimi"));
}

// ─── applyFlatFeeRates ──────────────────────────────────────────────────────
// The rate table is per thread, and each test has a thread of its own.

fn cost(input: f64, output: f64, provider: &str) -> f64 {
    estimate_cost_with_cache(
        &CacheableTokenUsage {
            input_tokens: input,
            output_tokens: output,
            ..CacheableTokenUsage::default()
        },
        provider,
    )
}

#[test]
fn bootstrap_providers_apply_flat_fee_rates_audited_2026_09_02_zeroes_the_claude_rate_for_a_claude_subscription_not_only_the_openai_one()
 {
    let mut suite = Suite::new();
    suite.config.anthropic_auth_mode = Some(AnthropicAuthMode::ClaudeSubscription);
    suite.config.anthropic_auth_token = text("tok");

    let marked = apply_flat_fee_rates(&suite.config, suite.log.logger);

    assert!(marked.iter().any(|m| m == "claude"));
    assert_eq!(cost(40_000.0, 2_000.0, "claude"), 0.0);
    // Not the metered provider: openai keeps its rate under API-key auth.
    assert!(cost(1_000.0, 0.0, "openai") > 0.0);
    assert_eq!(
        suite.log.messages(Level::Info),
        ["claude metered cost rate zeroed: subscription auth is flat-fee"]
    );
}

#[test]
fn bootstrap_providers_apply_flat_fee_rates_audited_2026_09_02_keeps_the_metered_claude_rate_under_api_key_auth()
 {
    let mut suite = Suite::new();
    suite.config.anthropic_api_key = key("ant");

    let marked = apply_flat_fee_rates(&suite.config, suite.log.logger);

    assert!(!marked.iter().any(|m| m == "claude"));
    assert_eq!(cost(1_000_000.0, 0.0, "claude"), 3.0);
}

#[test]
fn bootstrap_providers_apply_flat_fee_rates_audited_2026_09_02_still_zeroes_openai_for_a_chat_gpt_subscription()
 {
    let mut suite = Suite::new();
    suite.config.openai_auth_mode = OpenAiAuthMode::ChatgptSubscription;

    let marked = apply_flat_fee_rates(&suite.config, suite.log.logger);

    assert!(marked.iter().any(|m| m == "openai"));
    assert_eq!(cost(1_000_000.0, 0.0, "openai"), 0.0);
}

// ─── isTransientEmbeddingVerificationError ──────────────────────────────────
// The port takes the message: the error's, or the value as a string.

#[test]
fn bootstrap_providers_is_transient_embedding_verification_error_returns_true_for_transient_error_s()
 {
    for message in [
        "fetch failed",
        "network error",
        "request timed out",
        "timeout exceeded",
        "aborted",
        "ECONNRESET",
        "ECONNREFUSED",
        "ENOTFOUND",
        "EAI_AGAIN",
        "ETIMEDOUT",
        "API error 429",
        "API error 500",
        "API error 502",
        "API error 503",
        "API error 504",
    ] {
        assert!(
            is_transient_embedding_verification_error(message),
            "{message}"
        );
    }
}

#[test]
fn bootstrap_providers_is_transient_embedding_verification_error_returns_false_for_non_transient_errors()
 {
    for message in ["invalid_api_key", "API error 401", "permission denied"] {
        assert!(
            !is_transient_embedding_verification_error(message),
            "{message}"
        );
    }
}

#[test]
fn bootstrap_providers_is_transient_embedding_verification_error_handles_non_error_values() {
    assert!(is_transient_embedding_verification_error("fetch failed"));
    assert!(!is_transient_embedding_verification_error("unknown error"));
    assert!(!is_transient_embedding_verification_error(&42.to_string()));
}

// ─── describeEmbeddingConsumers ─────────────────────────────────────────────

fn consumers(rag: bool, memory: bool) -> Vec<String> {
    let mut suite = Suite::new();
    suite.config.rag.enabled = rag;
    suite.config.memory.enabled = memory;
    describe_embedding_consumers(&suite.config)
}

#[test]
fn bootstrap_providers_describe_embedding_consumers_returns_rag_when_rag_is_enabled() {
    assert!(consumers(true, false).iter().any(|c| c == "RAG"));
}

#[test]
fn bootstrap_providers_describe_embedding_consumers_returns_memory_learning_when_memory_is_enabled()
{
    assert!(
        consumers(false, true)
            .iter()
            .any(|c| c == "memory/learning")
    );
}

#[test]
fn bootstrap_providers_describe_embedding_consumers_returns_both_when_both_are_enabled() {
    assert_eq!(consumers(true, true), ["RAG", "memory/learning"]);
}

#[test]
fn bootstrap_providers_describe_embedding_consumers_returns_empty_array_when_both_are_disabled() {
    assert!(consumers(false, false).is_empty());
}

// ─── resolveAndCacheEmbeddings ──────────────────────────────────────────────

struct Embedder;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "openai".to_owned()
    }

    fn dimensions(&self) -> f64 {
        1536.0
    }

    async fn embed(&self, _texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        panic!("resolution embeds nothing");
    }
}

#[derive(Clone)]
struct Resolved {
    state: EmbeddingState,
    using_hash_fallback: bool,
    cached: bool,
    notice: Option<String>,
}

fn resolve(suite: &Suite, source: EmbeddingSource) -> Resolved {
    let (config, logger) = (suite.config.clone(), suite.log.logger);
    let http: Rc<dyn Fetch> = suite.network.clone();
    sb_rt::run(async move {
        let result = resolve_and_cache_embeddings(&config, &source, &http, logger).await;
        Resolved {
            state: result.status.state,
            using_hash_fallback: result.status.using_hash_fallback,
            cached: result.cached_provider.is_some(),
            notice: result.notice,
        }
    })
    .unwrap()
}

#[test]
fn bootstrap_providers_resolve_and_cache_embeddings_returns_disabled_status_when_no_consumers_need_embeddings()
 {
    let suite = Suite::new();
    let result = resolve(&suite, Rc::new(|_| panic!("nothing is resolved")));
    assert_eq!(result.state, EmbeddingState::Disabled);
    assert!(result.using_hash_fallback);
    assert!(!result.cached);
}

#[test]
fn bootstrap_providers_resolve_and_cache_embeddings_returns_degraded_status_when_no_embedding_provider_is_resolved()
 {
    let mut suite = Suite::new();
    suite.config.rag.enabled = true;
    let result = resolve(&suite, Rc::new(|_| Ok(None)));
    assert_eq!(result.state, EmbeddingState::Degraded);
    let described =
        sb_retrieval::rag::embeddings::embedding_resolver::describe_embedding_resolution_failure(
            &suite.config,
            "RAG",
        );
    assert_eq!(result.notice, Some(described));
    assert!(!result.cached);
}

#[test]
fn bootstrap_providers_resolve_and_cache_embeddings_returns_active_status_with_cached_provider_on_success()
 {
    let mut suite = Suite::new();
    suite.config.rag.enabled = true;
    let result = resolve(
        &suite,
        Rc::new(|_| {
            Ok(Some(EmbeddingSourceResult {
                provider: Rc::new(Embedder),
                source: "config".to_owned(),
            }))
        }),
    );
    assert_eq!(result.state, EmbeddingState::Active);
    assert!(!result.using_hash_fallback);
    assert!(result.cached);
}

#[test]
fn bootstrap_providers_resolve_and_cache_embeddings_returns_degraded_status_when_resolution_throws()
{
    let mut suite = Suite::new();
    suite.config.memory.enabled = true;
    let result = resolve(&suite, Rc::new(|_| Err("init failed".to_owned())));
    assert_eq!(result.state, EmbeddingState::Degraded);
    assert_eq!(
        result.notice.as_deref(),
        Some("Embeddings unavailable: initialization failed for memory/learning.")
    );
    let warned = suite.log.lines(Level::Warn, "Embedding resolution failed");
    assert_eq!(warned[0].get("error"), Some(&Value::from("init failed")));
}
