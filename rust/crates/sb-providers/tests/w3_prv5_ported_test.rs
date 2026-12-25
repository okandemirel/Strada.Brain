//! The tests of the original for this unit's files, one for each `it` (the names are listed in
//! `rust/fixtures/sb-providers/W3-PRV5/ported-tests.txt`).
#![allow(clippy::unwrap_used, clippy::float_cmp, clippy::disallowed_methods)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use common::isolated;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, ExecutionTraceSource, PhaseOutcome, PhaseOutcomeStatus,
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::{ProviderCapabilities, ServedModel};
use sb_contracts::agents::providers::provider_source_registry::ProviderSignalKind;
use sb_contracts::agents::providers::provider_types::{RefreshResult, RefreshSource};
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::dynamic_behavioral_profiles::{
    DynamicBehavioralProfileStore, ProfileAccumulatorRow, ProfilePersist,
};
use sb_providers::agents::providers::dynamic_profile_persistence::SqliteDynamicProfilePersistence;
use sb_providers::agents::providers::model_intelligence::*;
use sb_providers::agents::providers::provider_behavioral_profiles::{
    BehavioralDimension, WorkloadType, get_baseline_profile, workload_dimension_weights,
};
use sb_providers::agents::providers::provider_knowledge::*;
use sb_providers::agents::providers::provider_model_catalog::*;
use sb_providers::agents::providers::provider_model_catalog_store::ProviderModelCatalogStore;
use sb_providers::agents::providers::provider_source_registry::*;
use sb_replay::TempDir;
use sb_rt::{Task, sleep, start, yield_now};

fn logger() {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
}

fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    start(async move { value })
}

// ── dynamic-profile-persistence.test.ts ────────────────────────────────────

fn open(path: &str) -> Rc<SqliteDynamicProfilePersistence> {
    Rc::new(SqliteDynamicProfilePersistence::new(sb_sqlite::Db::spawn().unwrap(), path).unwrap())
}

fn outcome(timestamp: f64) -> PhaseOutcome {
    PhaseOutcome {
        provider: "claude".to_owned(),
        model: Some("claude-opus-4-8".to_owned()),
        model_unconfirmed: None,
        role: ExecutionRole::Executor,
        phase: ExecutionPhase::Executing,
        source: ExecutionTraceSource::SupervisorStrategy,
        status: PhaseOutcomeStatus::Approved,
        reason: "ok".into(),
        task: TaskClassification {
            r#type: TaskType::CodeGeneration,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        },
        timestamp,
        identity_key: None,
        chat_id: None,
        task_run_id: None,
        awaits_owner: None,
        telemetry: None,
    }
}

fn row(key: &str, dimension: &str, ema: f64, samples: f64, at: f64) -> ProfileAccumulatorRow {
    ProfileAccumulatorRow {
        key: key.to_owned(),
        dimension: dimension.to_owned(),
        ema,
        samples,
        updated_at: at,
        observations: None,
    }
}

#[test]
fn persists_accumulators_across_store_instances_survives_restart() {
    isolated(|| async {
        logger();
        let dir = TempDir::new().unwrap();
        let path = dir.join("dynamic-profiles.db");
        let persist_a = open(&path);
        let store_a = DynamicBehavioralProfileStore::new(Some(persist_a.clone()));
        for i in 0..15 {
            store_a.ingest(&outcome(1000.0 + f64::from(i)));
        }
        store_a.flush().await;
        let blended_a = store_a
            .get_blended_profile("claude", Some("claude-opus-4-8"))
            .unwrap();
        persist_a.close();

        let persist_b = open(&path);
        let store_b = DynamicBehavioralProfileStore::new(Some(persist_b.clone()));
        store_b.initialize().await;
        let blended_b = store_b
            .get_blended_profile("claude", Some("claude-opus-4-8"))
            .unwrap();
        persist_b.close();

        let of = BehavioralDimension::ToolCallReliability;
        assert!((blended_b.score(of) - blended_a.score(of)).abs() < 5e-7);
    });
}

#[test]
fn a_full_state_save_replaces_prior_rows_no_stale_accumulation() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let persist = open(&dir.join("p.db"));
        persist
            .save(vec![
                row("claude", "toolCallReliability", 0.9, 5.0, 1.0),
                row("groq", "fastExecution", 0.8, 3.0, 1.0),
            ])
            .await
            .unwrap();
        persist
            .save(vec![row("claude", "toolCallReliability", 0.5, 9.0, 2.0)])
            .await
            .unwrap();
        let rows = persist.load().await.unwrap();
        persist.close();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, "claude");
        assert!((rows[0].ema - 0.5).abs() < 5e-7);
        assert_eq!(rows[0].samples, 9.0);
    });
}

#[test]
fn loads_empty_on_a_fresh_database() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let persist = open(&dir.join("p.db"));
        assert!(persist.load().await.unwrap().is_empty());
        persist.close();
    });
}

#[test]
fn carries_observation_count_across_a_restart_through_sqlite() {
    isolated(|| async {
        logger();
        let dir = TempDir::new().unwrap();
        let path = dir.join("p.db");
        let persist_a = open(&path);
        let store_a = DynamicBehavioralProfileStore::new(Some(persist_a.clone()));
        for i in 0..40 {
            store_a.ingest(&outcome(1000.0 + f64::from(i)));
        }
        store_a.flush().await;
        persist_a.close();

        let persist_b = open(&path);
        let store_b = DynamicBehavioralProfileStore::new(Some(persist_b.clone()));
        store_b.initialize().await;
        persist_b.close();
        let snapshot = store_b
            .get_snapshot("claude", Some("claude-opus-4-8"))
            .unwrap();
        assert_eq!(snapshot.observation_count, 40.0);
    });
}

#[test]
fn upgrades_a_database_created_before_the_observations_column_existed() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let path = dir.join("p.db");
        let legacy = sb_sqlite::Connection::open(&path).unwrap();
        sb_sqlite::exec(
            &legacy,
            "CREATE TABLE dynamic_behavioral_profiles (key TEXT NOT NULL, dimension TEXT NOT NULL, ema REAL NOT NULL, samples REAL NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY (key, dimension));
             INSERT INTO dynamic_behavioral_profiles VALUES ('claude', 'toolCallReliability', 0.9, 5, 1);",
        )
        .unwrap();
        drop(legacy);

        let persist = open(&path);
        let rows = persist.load().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].observations, Some(0.0));
        let mut seven = row("claude", "toolCallReliability", 0.9, 5.0, 1.0);
        seven.observations = Some(7.0);
        persist.save(vec![seven]).await.unwrap();
        assert_eq!(persist.load().await.unwrap()[0].observations, Some(7.0));
        persist.close();
    });
}

// ── provider-model-catalog-store.test.ts ───────────────────────────────────

async fn round_trip(path: &str, snapshot: &str) {
    let store = ProviderModelCatalogStore::new(path);
    let snapshot = json::parse(snapshot).unwrap();
    store.save(snapshot.clone()).await.unwrap();
    assert_eq!(store.load().await.unwrap(), Some(snapshot));
}

#[test]
fn round_trips_a_snapshot_via_save_then_load() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        round_trip(
            &dir.join("provider-model-catalog.json"),
            r#"{"providers":{"openai":{"models":[{"id":"gpt-4o"},{"id":"gpt-4o-mini"}],"fetchedAt":1700000000000},"claude":{"models":[{"id":"claude-sonnet"}],"fetchedAt":1700000001000}}}"#,
        )
        .await;
    });
}

#[test]
fn creates_the_parent_directory_when_saving_to_a_missing_dir() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        round_trip(
            &dir.join("a/b/c/provider-model-catalog.json"),
            r#"{"providers":{"gemini":{"models":[{"id":"gemini-pro"}],"fetchedAt":1}}}"#,
        )
        .await;
    });
}

#[test]
fn returns_null_when_the_file_is_missing_without_throwing() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let store = ProviderModelCatalogStore::new(&dir.join("does-not-exist.json"));
        assert_eq!(store.load().await.unwrap(), None);
    });
}

#[test]
fn returns_null_when_the_file_is_corrupt_unparseable_without_throwing() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let path = dir.join("provider-model-catalog.json");
        std::fs::write(&path, "{not json").unwrap();
        let store = ProviderModelCatalogStore::new(&path);
        assert_eq!(store.load().await.unwrap(), None);
    });
}

// ── provider-model-catalog.test.ts ─────────────────────────────────────────

fn loaded() -> LoadedProviders {
    let provider = |name: &str, label: &str, default: &str, models: [&str; 2]| LoadedProvider {
        name: name.to_owned(),
        models: models
            .iter()
            .map(|m| LoadedModel::Id((*m).to_owned()))
            .collect(),
        label: Some(label.to_owned()),
        default_model: Some(default.to_owned()),
    };
    vec![
        provider("openai", "OpenAI", "gpt-4o", ["gpt-4o", "gpt-4o-mini"]),
        provider(
            "claude",
            "Anthropic Claude",
            "claude-sonnet-4-6-20250514",
            ["claude-sonnet-4-6-20250514", "claude-opus-4-6"],
        ),
    ]
}

/// A loader that answers `answer` and counts its calls.
fn loader(answer: Result<LoadedProviders, String>) -> (Load, Rc<Cell<u32>>) {
    let calls = Rc::new(Cell::new(0));
    let counted = calls.clone();
    let load: Load = Rc::new(move |_| {
        counted.set(counted.get() + 1);
        ready(answer.clone().map_err(AppError::new))
    });
    (load, calls)
}

fn options(load: Load, now: Rc<dyn Fn() -> f64>) -> ProviderModelCatalogOptions {
    ProviderModelCatalogOptions {
        load,
        now,
        ttl_ms: 60_000.0,
        persist: None,
        set_interval: None,
    }
}

fn at(ms: f64) -> Rc<dyn Fn() -> f64> {
    Rc::new(move || ms)
}

fn ids(models: &[ServedModel]) -> Vec<&str> {
    models.iter().map(|m| m.id.as_str()).collect()
}

#[test]
fn reads_one_seats_list_again_when_asked_for_that_seat_however_fresh_it_is() {
    isolated(|| async {
        let due = Rc::new(RefCell::new(Vec::<Vec<&str>>::new()));
        let seen = due.clone();
        let load: Load = Rc::new(move |is_due: IsDue| {
            seen.borrow_mut().push(
                ["opencode", "deepseek"]
                    .into_iter()
                    .filter(|p| is_due(p))
                    .collect(),
            );
            ready(Ok(Vec::new()))
        });
        let mut options = options(load, at(0.0));
        options.ttl_ms = 1000.0;
        let catalog = ProviderModelCatalog::new(options);

        catalog
            .refresh(RefreshOptions {
                only_due: false,
                seat: Some("OpenCode"),
            })
            .await;

        assert_eq!(*due.borrow(), vec![vec!["opencode"]]);
    });
}

#[test]
fn refresh_populates_the_cache_and_get_provider_models_returns_loaded_models() {
    isolated(|| async {
        let (load, calls) = loader(Ok(loaded()));
        let catalog = ProviderModelCatalog::new(options(load, at(1000.0)));

        let result = catalog.clone().refresh(RefreshOptions::default()).await;

        assert_eq!(calls.get(), 1);
        assert_eq!(
            ids(&catalog.get_provider_models("openai")),
            ["gpt-4o", "gpt-4o-mini"]
        );
        assert_eq!(
            ids(&catalog.get_provider_models("claude")),
            ["claude-sonnet-4-6-20250514", "claude-opus-4-6"]
        );
        assert!(catalog.get_provider_models("nope").is_empty());
        assert_eq!(result.models_updated, 4.0);
        assert!(result.errors.is_empty());
    });
}

#[test]
fn is_stale_reflects_the_ttl_window_against_the_injected_clock() {
    isolated(|| async {
        let clock = Rc::new(Cell::new(1000.0));
        let read = clock.clone();
        let (load, _) = loader(Ok(loaded()));
        let catalog = ProviderModelCatalog::new(options(load, Rc::new(move || read.get())));

        assert!(catalog.is_stale("openai"));
        catalog.clone().refresh(RefreshOptions::default()).await;
        assert!(!catalog.is_stale("openai"));
        clock.set(61_000.0);
        assert!(!catalog.is_stale("openai"));
        clock.set(61_001.0);
        assert!(catalog.is_stale("openai"));
        assert!(catalog.is_stale("nope"));
    });
}

#[test]
fn refresh_captures_a_loader_rejection_in_errors_without_throwing() {
    isolated(|| async {
        let (load, _) = loader(Err("boom".to_owned()));
        let catalog = ProviderModelCatalog::new(options(load, at(1000.0)));

        let result = catalog.clone().refresh(RefreshOptions::default()).await;

        assert_eq!(result.models_updated, 0.0);
        assert_eq!(result.errors, ["boom"]);
        assert!(catalog.get_provider_models("openai").is_empty());
    });
}

#[derive(Default)]
struct Persist {
    seeded: Option<Value>,
    saved: RefCell<Vec<Value>>,
}

impl CatalogPersist for Persist {
    fn load(&self) -> Task<Result<Option<Value>, AppError>> {
        ready(Ok(self.seeded.clone()))
    }

    fn save(&self, snapshot: Value) -> Task<Result<(), AppError>> {
        self.saved.borrow_mut().push(snapshot);
        ready(Ok(()))
    }
}

#[test]
fn refresh_persists_the_current_snapshot_via_persist_save() {
    isolated(|| async {
        let (load, _) = loader(Ok(loaded()));
        let persist = Rc::new(Persist::default());
        let mut options = options(load, at(5000.0));
        options.persist = Some(persist.clone());
        let catalog = ProviderModelCatalog::new(options);

        catalog.refresh(RefreshOptions::default()).await;

        let saved = persist.saved.borrow();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            saved[0].get("providers").and_then(|p| p.get("openai")),
            Some(
                &json::parse(
                    r#"{"models":[{"id":"gpt-4o"},{"id":"gpt-4o-mini"}],"fetchedAt":5000}"#
                )
                .unwrap()
            )
        );
    });
}

#[test]
fn seeds_the_cache_from_persist_load_so_reads_are_warm_before_any_refresh() {
    isolated(|| async {
        let (load, calls) = loader(Ok(loaded()));
        let seeded = json::parse(
            r#"{"source":"served","providers":{"openai":{"models":[{"id":"gpt-seed"}],"fetchedAt":2000}}}"#,
        )
        .unwrap();
        let mut options = options(load, at(2500.0));
        options.persist = Some(Rc::new(Persist {
            seeded: Some(seeded),
            ..Persist::default()
        }));

        let catalog = ProviderModelCatalog::create(options).await.unwrap();

        assert_eq!(calls.get(), 0);
        assert_eq!(ids(&catalog.get_provider_models("openai")), ["gpt-seed"]);
        assert!(!catalog.is_stale("openai"));
    });
}

#[derive(Default)]
struct Timer {
    tick: RefCell<Option<Box<dyn FnMut()>>>,
    every: Cell<f64>,
    unrefs: Cell<u32>,
    clears: Cell<u32>,
}

struct Handle(Rc<Timer>);

impl IntervalHandle for Handle {
    fn unref(&self) {
        self.0.unrefs.set(self.0.unrefs.get() + 1);
    }

    fn clear(&self) {
        self.0.clears.set(self.0.clears.get() + 1);
    }
}

impl Timer {
    fn harness() -> (Rc<Timer>, SetInterval) {
        let timer = Rc::new(Timer::default());
        let kept = timer.clone();
        let set: SetInterval = Rc::new(move |tick, ms| {
            *kept.tick.borrow_mut() = Some(tick);
            kept.every.set(ms);
            Box::new(Handle(kept.clone()))
        });
        (timer, set)
    }

    /// One tick, and the turns a settled refresh takes.
    async fn fire(&self) {
        if let Some(tick) = self.tick.borrow_mut().as_mut() {
            tick();
        }
        for _ in 0..10 {
            yield_now().await;
        }
    }
}

#[test]
fn ticks_call_refresh_and_the_timer_is_unrefd_stop_clears_it() {
    isolated(|| async {
        let (load, calls) = loader(Ok(loaded()));
        let (timer, set) = Timer::harness();
        let mut options = options(load, at(1000.0));
        options.set_interval = Some(set);
        let catalog = ProviderModelCatalog::new(options);

        catalog.start_auto_refresh(30_000.0);
        assert_eq!(timer.every.get(), 30_000.0);
        assert_eq!(timer.unrefs.get(), 1);

        timer.fire().await;
        assert_eq!(calls.get(), 1);
        timer.fire().await;
        assert_eq!(calls.get(), 2);

        catalog.stop_auto_refresh();
        assert_eq!(timer.clears.get(), 1);
    });
}

type Pending = Task<Result<LoadedProviders, AppError>>;

#[test]
fn skips_a_tick_when_a_refresh_is_still_in_flight_no_overlap() {
    isolated(|| async {
        let calls = Rc::new(Cell::new(0));
        let pending: Rc<RefCell<Option<Pending>>> = Rc::default();
        let (counted, held) = (calls.clone(), pending.clone());
        let load: Load = Rc::new(move |_| {
            counted.set(counted.get() + 1);
            let task = Task::pending();
            *held.borrow_mut() = Some(task.clone());
            task
        });
        let (timer, set) = Timer::harness();
        let mut options = options(load, at(1000.0));
        options.set_interval = Some(set);
        let catalog = ProviderModelCatalog::new(options);

        catalog.start_auto_refresh(30_000.0);
        timer.fire().await;
        assert_eq!(calls.get(), 1);
        timer.fire().await;
        assert_eq!(calls.get(), 1);

        let first = pending.borrow_mut().take().unwrap();
        first.settle(Ok(loaded()));
        for _ in 0..10 {
            yield_now().await;
        }

        timer.fire().await;
        assert_eq!(calls.get(), 2);
    });
}

// ── provider-knowledge.test.ts ─────────────────────────────────────────────

struct Known;

impl ModelIntelligenceLookup for Known {
    fn get_model_info(&self, model_id: &str) -> Option<ModelCapabilitySnapshot> {
        let of = |context_window, input, output, vision| ModelCapabilitySnapshot {
            context_window,
            max_output_tokens: None,
            input_price_per_million: Some(input),
            output_price_per_million: Some(output),
            supports_vision: vision,
            supports_thinking: false,
            supports_tool_calling: true,
            supports_streaming: true,
        };
        match model_id {
            "gemini-3-flash-preview" => Some(of(1_000_000.0, 0.5, 3.0, true)),
            "local-mini" => Some(of(8000.0, 0.0, 0.0, false)),
            _ => None,
        }
    }
}

fn features(list: &[&str]) -> Option<Vec<String>> {
    Some(list.iter().map(|f| (*f).to_owned()).collect())
}

fn has(list: &[String], wanted: &str) -> bool {
    list.iter().any(|x| x == wanted)
}

#[test]
fn formats_token_counts_in_k_notation() {
    assert_eq!(format_context_window(1_000_000.0), "1000K");
    assert_eq!(format_context_window(128_000.0), "128K");
}

fn full(context_window: f64, vision: bool, thinking: bool, list: &[&str]) -> ProviderCapabilities {
    ProviderCapabilities {
        context_window: Some(context_window),
        vision,
        thinking_supported: Some(thinking),
        tool_calling: true,
        streaming: true,
        special_features: features(list),
        ..ProviderCapabilities::default()
    }
}

#[test]
fn derives_feature_tags_from_provider_capabilities_and_live_model_intelligence() {
    let caps = full(
        1_000_000.0,
        true,
        true,
        &["grounding", "thinking_level", "code_execution"],
    );
    let snapshot = get_provider_intelligence_snapshot(
        "gemini",
        Some("gemini-3-flash-preview"),
        Some(&Known),
        Some(CapabilityView::Full(&caps)),
        Some("Google Gemini"),
        None,
    );
    assert_eq!(snapshot.provider_label, "Google Gemini");
    for tag in [
        "grounding",
        "thinking-level",
        "code-execution",
        "multimodal",
        "tool-calling",
    ] {
        assert!(has(&snapshot.feature_tags, tag), "{tag}");
    }
    assert_eq!(snapshot.max_messages, 80.0);
}

#[test]
fn builds_generic_strengths_limitations_and_hints_without_provider_specific_tables() {
    let caps = full(8000.0, false, false, &["local_inference", "privacy"]);
    let snapshot = get_provider_intelligence_snapshot(
        "ollama",
        Some("local-mini"),
        Some(&Known),
        Some(CapabilityView::Full(&caps)),
        Some("Ollama"),
        None,
    );
    assert!(has(&snapshot.strengths, "Local/offline execution"));
    assert!(has(&snapshot.limitations, "Smaller context window"));
    assert!(has(
        &snapshot.behavioral_hints,
        "Prefer concise prompts to stay within local model budgets"
    ));
    assert_eq!(snapshot.max_messages, 20.0);
}

#[test]
fn derives_workload_scores_from_generic_capabilities() {
    let caps = ProviderCapabilities {
        context_window: Some(262_000.0),
        thinking_supported: Some(true),
        tool_calling: true,
        streaming: true,
        special_features: features(&["coding", "reasoning"]),
        ..ProviderCapabilities::default()
    };
    let snapshot = get_provider_intelligence_snapshot(
        "customprovider",
        Some("custom-for-coding"),
        None,
        Some(CapabilityView::Full(&caps)),
        Some("Custom Provider"),
        None,
    );
    assert!(
        snapshot.workload_score(ProviderWorkload::Implementation)
            > snapshot.workload_score(ProviderWorkload::Documentation)
    );
    assert!(snapshot.workload_score(ProviderWorkload::Debugging) > 0.7);
}

#[test]
fn renders_a_provider_intelligence_block_from_runtime_snapshots() {
    let caps = ProviderCapabilities {
        context_window: Some(1_000_000.0),
        vision: true,
        tool_calling: true,
        streaming: true,
        special_features: features(&["grounding"]),
        ..ProviderCapabilities::default()
    };
    let result = build_provider_intelligence(
        "gemini",
        Some("gemini-3-flash-preview"),
        Some(&Known),
        Some(CapabilityView::Full(&caps)),
        Some("Google Gemini"),
    );
    for part in [
        "## Current Provider Intelligence",
        "Provider: Google Gemini",
        "Model: gemini-3-flash-preview",
        "grounding",
    ] {
        assert!(result.contains(part), "{part}");
    }
}

/// The scores for one fixed snapshot, in the order of `PROVIDER_WORKLOADS`.
fn scores_for(provider: &str) -> [f64; 7] {
    let caps = ProviderCapabilitySnapshot {
        context_window: Some(200_000.0),
        supports_vision: Some(true),
        supports_thinking: Some(true),
        supports_tool_calling: Some(true),
        supports_streaming: Some(true),
        special_features: Some(Vec::new()),
    };
    get_provider_intelligence_snapshot(
        provider,
        None,
        None,
        Some(CapabilityView::Snapshot(&caps)),
        Some(provider),
        None,
    )
    .workload_scores
}

/// planning, implementation, review, analysis, debugging, documentation, coordination.
const KNOWN: [(&str, [f64; 7]); 12] = [
    (
        "claude",
        [0.9365, 0.8410, 0.9255, 0.8465, 0.8890, 0.7267, 0.7350],
    ),
    (
        "openai",
        [0.8400, 0.8890, 0.8635, 0.7975, 0.8775, 0.7267, 0.7925],
    ),
    (
        "kimi",
        [0.6825, 0.6100, 0.6650, 0.7600, 0.6300, 0.7267, 0.6675],
    ),
    (
        "gemini",
        [0.8725, 0.7920, 0.8775, 0.8200, 0.8455, 0.7267, 0.6845],
    ),
    (
        "deepseek",
        [0.7625, 0.5900, 0.7200, 0.7850, 0.6725, 0.7267, 0.5350],
    ),
    (
        "qwen",
        [0.7800, 0.7400, 0.7925, 0.8325, 0.7700, 0.7267, 0.7675],
    ),
    (
        "minimax",
        [0.7600, 0.7350, 0.7525, 0.7025, 0.7975, 0.7267, 0.7125],
    ),
    (
        "mistral",
        [0.7300, 0.7800, 0.7575, 0.7910, 0.7650, 0.7267, 0.7055],
    ),
    (
        "groq",
        [0.5825, 0.5525, 0.5675, 0.6175, 0.4900, 0.7267, 0.5650],
    ),
    (
        "together",
        [0.6225, 0.6775, 0.6325, 0.6975, 0.6525, 0.7267, 0.7075],
    ),
    (
        "fireworks",
        [0.5725, 0.7305, 0.5825, 0.6575, 0.6275, 0.7267, 0.7150],
    ),
    (
        "ollama",
        [0.4700, 0.5175, 0.4675, 0.5575, 0.4675, 0.7267, 0.5225],
    ),
];

const UNKNOWN: [f64; 7] = [0.7209, 0.7767, 0.7767, 0.6767, 0.7267, 0.7267, 0.7925];

fn assert_close(scores: [f64; 7], expected: [f64; 7], who: &str) {
    for (i, (got, wanted)) in scores.iter().zip(expected).enumerate() {
        assert!((got - wanted).abs() < 5e-4, "{who}/{i}: {got} {wanted}");
    }
}

#[test]
fn pins_workload_scores_for_known_provider() {
    for (provider, expected) in KNOWN {
        assert_close(scores_for(provider), expected, provider);
    }
}

#[test]
fn pins_pure_feature_flag_scores_for_an_unknown_provider() {
    assert_close(scores_for("someprovider"), UNKNOWN, "someprovider");
}

#[test]
fn keeps_every_workload_score_within_0_1() {
    for provider in KNOWN.iter().map(|k| k.0).chain(["someprovider"]) {
        for score in scores_for(provider) {
            assert!((0.0..=1.0).contains(&score), "{provider}: {score}");
        }
    }
}

#[test]
fn uses_the_behavioral_composite_for_known_providers_on_mapped_workloads() {
    // `rankProvidersForWorkload` of the original is not ported (W3-PRV3 record): its composite
    // is computed here from the same weights and baseline.
    let claude = get_baseline_profile("claude").unwrap();
    let composite: f64 = workload_dimension_weights(WorkloadType::Planning)
        .iter()
        .map(|(dimension, weight)| claude.score(*dimension) * weight)
        .sum();
    let composite = sb_js::number::round(composite * 1000.0) / 1000.0;
    assert!((scores_for("claude")[0] - composite).abs() < 0.001);
}

#[test]
fn keeps_the_feature_flag_score_for_known_providers_on_unmapped_workloads() {
    let unknown = scores_for("someprovider")[5];
    for (provider, _) in KNOWN {
        assert!(
            (scores_for(provider)[5] - unknown).abs() < 5e-7,
            "{provider}"
        );
    }
}

#[test]
fn uses_pure_feature_flag_scores_for_unknown_providers() {
    assert_eq!(
        scores_for("someprovider"),
        scores_for("another-unknown-provider")
    );
}

#[test]
fn uses_live_context_windows_when_available() {
    for (provider, model, window, label, expected) in [
        (
            "gemini",
            "gemini-3-flash-preview",
            1_000_000.0,
            "Google Gemini",
            80.0,
        ),
        ("ollama", "local-mini", 8000.0, "Ollama", 20.0),
    ] {
        let caps = ProviderCapabilities {
            context_window: Some(window),
            tool_calling: true,
            streaming: true,
            ..ProviderCapabilities::default()
        };
        assert_eq!(
            get_recommended_max_messages(
                provider,
                Some(model),
                Some(&Known),
                Some(CapabilityView::Full(&caps)),
                Some(label),
            ),
            expected
        );
    }
}

#[test]
fn falls_back_to_balanced_defaults_without_external_metadata() {
    assert_eq!(
        get_recommended_max_messages("unknown-provider", None, None, None, None),
        40.0
    );
}

// ── provider-source-registry.test.ts ───────────────────────────────────────

fn registry(path: Option<&str>) -> ProviderSourceRegistry {
    logger();
    load_provider_source_registry(path).unwrap()
}

#[test]
fn ships_the_registry_file_beside_the_module() {
    // The port holds the file in the program.
    let shipped =
        json::parse(sb_providers::agents::providers::provider_sources::PROVIDER_SOURCES_JSON)
            .unwrap();
    assert!(shipped.get("providers").is_some());
}

#[test]
fn loads_the_registry_when_cwd_is_not_the_repo_root() {
    // The port reads no file for the shipped registry, wherever it runs.
    assert!(!registry(None).providers.is_empty());
}

#[test]
fn treats_the_legacy_repo_relative_default_as_use_the_shipped_file() {
    assert!(
        !registry(Some(DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH))
            .providers
            .is_empty()
    );
}

#[test]
fn still_honors_an_explicit_path_relative_to_cwd() {
    assert!(registry(Some("does/not/exist.json")).providers.is_empty());
}

#[test]
fn extracts_minimax_model_ids_and_feature_lines_from_official_source_text() {
    let source = ProviderOfficialSource {
        url: "https://platform.minimaxi.com/docs/api-reference/api-overview".into(),
        label: Some(Value::from("MiniMax API overview")),
        kind: Some("html".to_owned()),
    };
    let signals = extract_provider_official_signals(
        "minimax",
        &source,
        "
        <h1>MiniMax API</h1>
        <p>文本生成接口使用 MiniMax-M2.7，MiniMax-M2.7-highspeed。</p>
        <p>模型可以生成对话内容、工具调用，并支持流式输出。</p>
      ",
    )
    .unwrap();
    for id in ["MiniMax-M2.7", "MiniMax-M2.7-highspeed"] {
        assert!(
            signals
                .iter()
                .any(|s| s.kind == ProviderSignalKind::Model && s.value == id),
            "{id}"
        );
    }
    assert!(signals.iter().any(|s| {
        s.kind == ProviderSignalKind::Feature
            && has(&s.tags, "tool-calling")
            && has(&s.tags, "streaming")
    }));
}

// ── model-intelligence.test.ts ─────────────────────────────────────────────

#[test]
fn has_all_25_default_model_entries() {
    let models = hardcoded_models();
    assert_eq!(models.len(), 25);
    for id in [
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-opus-4-8",
        "claude-sonnet-4-6",
        "claude-opus-4-6",
        "claude-haiku-4-5",
        "gpt-5.4",
        "gpt-5.2",
        "gemini-3.1-pro-preview",
        "gemini-3-flash-preview",
        "deepseek-chat",
        "kimi-for-coding",
        "MiniMax-M2.7",
        "MiniMax-M2.7-highspeed",
        "MiniMax-M2.5",
        "MiniMax-M2.5-highspeed",
        "qwen3.5-plus",
        "mistral-large-3",
        "llama3.3",
        "qwen3.6-plus",
        "opencode/gpt-5.5",
        "opencode/claude-sonnet-4-6",
        "opencode/deepseek-v4-flash",
        "opencode/glm-5.1",
        "opencode/kimi-k2.6",
    ] {
        assert!(models.contains_key(id), "missing: {id}");
    }
}

#[test]
fn every_entry_has_valid_context_window_and_max_output_tokens() {
    for (id, info) in hardcoded_models().iter() {
        assert!(info.context_window > 0.0, "{id}");
        assert!(info.max_output_tokens > 0.0, "{id}");
    }
}

#[test]
fn each_entry_has_the_expected_provider_name() {
    let models = hardcoded_models();
    for (provider, ids) in [
        (
            "claude",
            &[
                "claude-opus-5",
                "claude-sonnet-5",
                "claude-opus-4-8",
                "claude-sonnet-4-6",
                "claude-opus-4-6",
                "claude-haiku-4-5",
            ][..],
        ),
        ("openai", &["gpt-5.4", "gpt-5.2"]),
        (
            "gemini",
            &["gemini-3.1-pro-preview", "gemini-3-flash-preview"],
        ),
        ("deepseek", &["deepseek-chat"]),
        ("kimi", &["kimi-for-coding"]),
        (
            "minimax",
            &[
                "MiniMax-M2.7",
                "MiniMax-M2.7-highspeed",
                "MiniMax-M2.5",
                "MiniMax-M2.5-highspeed",
            ],
        ),
        ("qwen", &["qwen3.5-plus"]),
        ("mistral", &["mistral-large-3"]),
        ("ollama", &["llama3.3"]),
        (
            "opencode",
            &[
                "qwen3.6-plus",
                "opencode/gpt-5.5",
                "opencode/claude-sonnet-4-6",
                "opencode/deepseek-v4-flash",
                "opencode/glm-5.1",
                "opencode/kimi-k2.6",
            ],
        ),
    ] {
        for id in ids {
            assert_eq!(
                models.get(*id).map(|m| m.provider.as_str()),
                Some(provider),
                "{id}"
            );
        }
    }
}

#[test]
fn model_info_from_hardcoded_models_has_all_required_fields() {
    // The types of the fields are the struct's; what can be absent is the price.
    let models = hardcoded_models();
    let info = models.get("gpt-5.4").unwrap();
    assert!(info.input_price_per_million.is_some());
    assert!(info.output_price_per_million.is_some());
}

/// What `fetch` answers to a URL that contains the key: a status and a body.
type Answer = Rc<dyn Fn(&str) -> Option<(f64, String)>>;

/// `vi.fn()` standing for `fetch`: queued answers first, then the standing one.
#[derive(Default)]
struct Net {
    queued: RefCell<VecDeque<Option<(f64, String)>>>,
    standing: RefCell<Option<Answer>>,
}

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        ready(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        ready(Ok(()))
    }
}

struct Faked(Rc<Net>);

impl Fetch for Faked {
    fn fetch(&self, url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        let queued = self.0.queued.borrow_mut().pop_front();
        let answer = queued.unwrap_or_else(|| {
            let standing = self.0.standing.borrow().clone();
            standing.and_then(|answer| answer(url))
        });
        ready(match answer {
            Some((status, body)) => Ok(Response::new(
                status,
                Headers::new(),
                Some(Rc::new(Once(RefCell::new(Some(body.into_bytes())))) as Rc<dyn BodyStream>),
            )),
            None => Err(Thrown::named("Error", "offline")),
        })
    }
}

impl Net {
    fn http(self: &Rc<Self>) -> Rc<dyn Fetch> {
        Rc::new(Faked(self.clone()))
    }

    fn once(&self, status: f64, body: &str) {
        self.queued
            .borrow_mut()
            .push_back(Some((status, body.to_owned())));
    }

    fn once_offline(&self) {
        self.queued.borrow_mut().push_back(None);
    }

    fn answer(&self, answer: impl Fn(&str) -> Option<(f64, String)> + 'static) {
        *self.standing.borrow_mut() = Some(Rc::new(answer));
    }

    /// Answers the URL that contains `part` with `body`, and nothing else.
    fn only(&self, part: &'static str, body: &'static str) {
        self.answer(move |url| url.contains(part).then(|| (200.0, body.to_owned())));
    }

    fn offline(&self) {
        self.queued.borrow_mut().clear();
        *self.standing.borrow_mut() = None;
    }

    /// LiteLLM answers with `litellm`, models.dev with `models_dev` (or is offline).
    fn feeds(&self, litellm: &str, models_dev: Option<&str>) {
        let (lite, dev) = (litellm.to_owned(), models_dev.map(str::to_owned));
        self.answer(move |url| {
            if url.contains("litellm") {
                Some((200.0, lite.clone()))
            } else if url.contains("models.dev") {
                dev.clone().map(|body| (200.0, body))
            } else {
                None
            }
        });
    }
}

const NO_SOURCES: &str = "/tmp/strada-test-missing-provider-sources.json";

fn service_with(net: &Rc<Net>, sources: &str, hours: Option<f64>) -> Rc<ModelIntelligenceService> {
    logger();
    ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
        refresh_hours: hours,
        provider_sources_path: Some(sources.to_owned()),
        http: Some(net.http()),
        db: None,
    })
}

fn service(net: &Rc<Net>) -> Rc<ModelIntelligenceService> {
    service_with(net, NO_SOURCES, None)
}

async fn init(service: &Rc<ModelIntelligenceService>, path: &str) {
    service
        .clone()
        .initialize(
            path.to_owned(),
            InitializeModelIntelligenceOptions::default(),
        )
        .await
        .unwrap();
}

async fn refresh(service: &Rc<ModelIntelligenceService>) -> RefreshResult {
    service.clone().refresh().await.unwrap()
}

fn provider_ids(service: &ModelIntelligenceService, provider: &str) -> Vec<String> {
    service
        .get_provider_models(provider)
        .into_iter()
        .map(|m| m.id)
        .collect()
}

/// A registry file with one source for `provider`, in `dir`.
fn sources(dir: &TempDir, provider: &str, url: &str) -> String {
    let path = dir.join("provider-sources.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"version":1,"providers":{{"{provider}":[{{"url":"{url}","label":"docs","kind":"html"}}]}}}}"#
        ),
    )
    .unwrap();
    path
}

#[test]
fn refresh_result_has_expected_shape() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        let service = service(&net);
        let result = refresh(&service).await;
        assert!(result.models_updated >= 0.0);
        assert!(matches!(
            result.source,
            RefreshSource::Litellm
                | RefreshSource::ModelsDev
                | RefreshSource::Cache
                | RefreshSource::Hardcoded
        ));
        service.shutdown();
    });
}

#[test]
fn initialize_creates_db_tables_without_error() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        let service = service(&net);
        init(&service, ":memory:").await;
        service.shutdown();
    });
}

#[test]
fn get_model_info_returns_undefined_for_unknown_model() {
    isolated(|| async {
        let service = service(&Rc::default());
        assert_eq!(service.get_model_info("nonexistent-model-xyz"), None);
    });
}

#[test]
fn get_model_info_returns_hardcoded_fallback_for_known_models() {
    isolated(|| async {
        let service = service(&Rc::default());
        let info = service.get_model_info("claude-sonnet-5").unwrap();
        assert_eq!(info.id, "claude-sonnet-5");
        assert_eq!(info.provider, "claude");
        assert_eq!(info.context_window, 1_000_000.0);
    });
}

#[test]
fn get_model_info_resolves_slash_prefixed_preset_ids_via_prefix_stripped_catalog_key() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.once(
            200.0,
            r#"{"gpt-oss-120b":{"max_input_tokens":128000,"max_output_tokens":8192,"input_cost_per_token":0.00000015,"output_cost_per_token":0.0000006,"supports_function_calling":true}}"#,
        );
        net.once_offline();
        let service = service(&net);
        refresh(&service).await;

        assert!(service.get_model_info("gpt-oss-120b").is_some());
        let prefixed = service.get_model_info("openai/gpt-oss-120b").unwrap();
        assert_eq!(prefixed.id, "gpt-oss-120b");
        assert_eq!(prefixed.context_window, 128_000.0);
        service.shutdown();
    });
}

#[test]
fn get_model_info_resolves_multi_segment_slash_prefixed_ids_via_last_segment_key() {
    isolated(|| async {
        let service = service(&Rc::default());
        let bare = service.get_model_info("qwen3.6-plus").unwrap();
        assert_eq!(bare.id, "qwen3.6-plus");
        assert_eq!(bare.provider, "opencode");
        let slashed = service.get_model_info("opencode/qwen3.6-plus").unwrap();
        assert_eq!(slashed.id, "qwen3.6-plus");
        assert_eq!(
            service.get_model_info("accounts/fireworks/models/gpt-oss-120b"),
            None
        );
    });
}

#[test]
fn get_provider_models_returns_correct_models_for_claude_after_initialize() {
    isolated(|| async {
        let service = service(&Rc::default());
        init(&service, ":memory:").await;
        let models = service.get_provider_models("claude");
        assert!(models.len() >= 3);
        assert!(models.iter().all(|m| m.provider == "claude"));
        service.shutdown();
    });
}

#[test]
fn get_provider_models_returns_empty_array_for_unknown_provider() {
    isolated(|| async {
        let service = service(&Rc::default());
        init(&service, ":memory:").await;
        assert!(
            service
                .get_provider_models("nonexistent-provider")
                .is_empty()
        );
        service.shutdown();
    });
}

#[test]
fn is_stale_returns_true_before_any_refresh() {
    isolated(|| async {
        assert!(service(&Rc::default()).is_stale());
    });
}

#[test]
fn refresh_handles_fetch_failure_gracefully() {
    isolated(|| async {
        let service = service(&Rc::default());
        let result = refresh(&service).await;
        assert_eq!(result.source, RefreshSource::Hardcoded);
        assert_eq!(result.models_updated, hardcoded_models().len() as f64);
        service.shutdown();
    });
}

#[test]
fn refresh_returns_hardcoded_fallback_when_all_fetches_fail() {
    isolated(|| async {
        let service = service(&Rc::default());
        let result = refresh(&service).await;
        assert_eq!(result.source, RefreshSource::Hardcoded);
        assert_eq!(result.models_updated, hardcoded_models().len() as f64);
        service.shutdown();
    });
}

#[test]
fn shutdown_can_be_called_multiple_times_safely() {
    isolated(|| async {
        let service = service(&Rc::default());
        init(&service, ":memory:").await;
        service.shutdown();
        service.shutdown();
        service.shutdown();
    });
}

#[test]
fn refresh_integrates_litellm_data_when_fetch_succeeds() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.once(
            200.0,
            r#"{"test-model-abc":{"max_tokens":4096,"max_input_tokens":32000,"max_output_tokens":4096,"input_cost_per_token":0.000001,"output_cost_per_token":0.000002,"supports_vision":true,"supports_function_calling":true}}"#,
        );
        net.once_offline();
        let service = service(&net);
        let result = refresh(&service).await;
        assert_eq!(result.source, RefreshSource::Litellm);
        assert!(result.models_updated > 0.0);
        let info = service.get_model_info("test-model-abc").unwrap();
        assert_eq!(info.context_window, 32_000.0);
        service.shutdown();
    });
}

#[test]
fn refresh_integrates_models_dev_data_when_litellm_fails() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.once(503.0, "");
        net.once(
            200.0,
            r#"{"testprovider":{"name":"Test Provider","models":{"exotic-model-xyz":{"id":"exotic-model-xyz","limit":{"context":16384,"output":4096},"modalities":{"input":["text","image"]}}}}}"#,
        );
        let service = service(&net);
        let result = refresh(&service).await;
        assert_eq!(result.source, RefreshSource::ModelsDev);
        assert!(result.models_updated > 0.0);
        let info = service.get_model_info("exotic-model-xyz").unwrap();
        assert_eq!(info.provider, "testprovider");
        assert_eq!(info.context_window, 16_384.0);
        assert!(info.supports_vision);
        service.shutdown();
    });
}

#[test]
fn litellm_data_fills_a_model_the_static_catalog_does_not_declare() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.once(
            200.0,
            r#"{"claude-sonnet-4-6-20250514":{"max_tokens":64000,"max_input_tokens":2000000,"max_output_tokens":64000,"input_cost_per_token":0.000004,"output_cost_per_token":0.00002,"supports_vision":true,"supports_function_calling":true}}"#,
        );
        net.once_offline();
        let service = service(&net);
        refresh(&service).await;
        let info = service
            .get_model_info("claude-sonnet-4-6-20250514")
            .unwrap();
        assert_eq!(info.context_window, 2_000_000.0);
        assert_eq!(info.input_price_per_million, Some(4.0));
        service.shutdown();
    });
}

#[test]
fn context_window_values_are_reasonable_for_all_known_models() {
    for (id, info) in hardcoded_models().iter() {
        assert!(
            (4000.0..=2_000_000.0).contains(&info.context_window),
            "{id}"
        );
    }
}

#[test]
fn provider_filtering_works_correctly_across_multiple_providers() {
    isolated(|| async {
        let service = service(&Rc::default());
        init(&service, ":memory:").await;
        let claude = service.get_provider_models("claude");
        assert_eq!(claude.len(), 6);
        assert_eq!(service.get_provider_models("openai").len(), 2);
        assert_eq!(service.get_provider_models("gemini").len(), 2);
        assert!(claude.iter().all(|m| m.provider == "claude"));
        service.shutdown();
    });
}

#[test]
fn handles_litellm_returning_non_object_json_gracefully() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.once(200.0, r#""not an object""#);
        net.once_offline();
        let service = service(&net);
        assert!(service.clone().refresh().await.is_ok());
        service.shutdown();
    });
}

#[test]
fn ignores_a_models_dev_feed_that_is_not_keyed_by_provider() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.once(500.0, "");
        net.once(
            200.0,
            r#"[{"name":"array-model-1","context_length":8192,"max_output":2048},{"name":"array-model-2","context_length":16384,"max_output":4096}]"#,
        );
        let service = service(&net);
        assert_eq!(refresh(&service).await.source, RefreshSource::Hardcoded);
        assert_eq!(service.get_model_info("array-model-1"), None);
        service.shutdown();
    });
}

#[test]
fn reports_http_errors_with_status_code() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.once(503.0, "");
        net.once(429.0, "");
        let service = service(&net);
        assert_eq!(refresh(&service).await.source, RefreshSource::Hardcoded);
        service.shutdown();
    });
}

#[test]
fn size_property_returns_model_count() {
    isolated(|| async {
        let service = service(&Rc::default());
        init(&service, ":memory:").await;
        assert!(service.size() >= 12);
        service.shutdown();
    });
}

#[test]
fn extracts_official_provider_signals_from_configured_official_sources() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let path = sources(&dir, "gemini", "https://official.example/gemini");
        let net = Rc::<Net>::default();
        net.answer(|url| {
            if url.contains("official.example/gemini") {
                Some((
                    200.0,
                    "<h1>/plan</h1><p>Grounding and tool calling support for coding workflows.</p><p>kimi-for-coding</p>"
                        .to_owned(),
                ))
            } else {
                Some((503.0, "{}".to_owned()))
            }
        });
        let service = service_with(&net, &path, None);
        refresh(&service).await;

        let snapshot = service.get_provider_official_snapshot("gemini").unwrap();
        assert_eq!(snapshot.source_urls, ["https://official.example/gemini"]);
        assert!(has(&snapshot.feature_tags, "tool-calling"));
        assert!(has(&snapshot.feature_tags, "search"));
        assert!(
            snapshot
                .signals
                .iter()
                .any(|s| s.kind == ProviderSignalKind::Command && s.value == "/plan")
        );
        assert!(
            !snapshot
                .signals
                .iter()
                .any(|s| s.value == "kimi-for-coding")
        );
        service.shutdown();
    });
}

#[test]
fn persists_official_provider_snapshots_across_initialize_calls() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let path = sources(&dir, "claude", "https://official.example/claude");
        let db = dir.join("models.db");
        let net = Rc::<Net>::default();
        net.only(
            "official.example/claude",
            "<p>/loop</p><p>Hooks and plan support.</p>",
        );
        let first = service_with(&net, &path, None);
        init(&first, &db).await;
        refresh(&first).await;
        first.shutdown();

        let reloaded = service_with(&net, &path, None);
        init(&reloaded, &db).await;
        let snapshot = reloaded.get_provider_official_snapshot("claude").unwrap();
        assert!(snapshot.signals.iter().any(|s| s.value == "/loop"));
        reloaded.shutdown();
    });
}

#[test]
fn deferred_initialize_refreshes_official_snapshots_even_when_model_cache_is_fresh() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let path = sources(&dir, "gemini", "https://official.example/gemini-deferred");
        let net = Rc::<Net>::default();
        net.only(
            "official.example/gemini-deferred",
            "<p>/loop</p><p>Agent, grounding, and tool calling updates.</p>",
        );
        let service = service_with(&net, &path, None);
        service
            .clone()
            .initialize(
                ":memory:".to_owned(),
                InitializeModelIntelligenceOptions {
                    refresh_on_initialize: Some(false),
                },
            )
            .await
            .unwrap();
        sleep(20.0).await;

        let snapshot = service.get_provider_official_snapshot("gemini").unwrap();
        assert!(snapshot.signals.iter().any(|s| s.value == "/loop"));
        service.shutdown();
    });
}

#[test]
fn reports_provider_catalog_health_with_snapshot_age_and_staleness() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let path = sources(&dir, "gemini", "https://official.example/gemini-health");
        let net = Rc::<Net>::default();
        net.only(
            "official.example/gemini-health",
            "<p>/plan</p><p>Grounding and tool calling support.</p>",
        );
        let service = service_with(&net, &path, Some(1.0));
        refresh(&service).await;

        let health = service.get_catalog_health(Some("gemini"));
        assert_eq!(health.refresh_interval_ms, 3_600_000.0);
        assert!(health.snapshot_age_ms.unwrap() >= 0.0);
        assert!(!health.stale);
        service.shutdown();
    });
}

#[test]
fn no_deprecated_opencode_ids_remain_in_hardcoded_models_or_provider_model_options() {
    let bare = |id: &str| id.rsplit('/').next().unwrap_or(id).to_owned();
    let deprecated = |id: &str| ["qwen-3-coder-480b", "deepseek-v4-pro"].contains(&id);
    for (id, _) in hardcoded_models().iter() {
        assert!(!deprecated(&bare(id)), "{id}");
    }
    let options = sb_config::presets::PROVIDER_MODEL_OPTIONS
        .iter()
        .find(|(provider, _)| *provider == "opencode")
        .map_or(&[][..], |(_, options)| *options);
    for option in options {
        assert!(!deprecated(&bare(option.model)), "{}", option.model);
    }
}

#[test]
fn skips_an_unparseable_provider_snapshot_row_and_still_loads_the_rest() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let db = dir.join("models.db");
        let net = Rc::<Net>::default();
        let first = service(&net);
        init(&first, &db).await;
        first.shutdown();

        let seed = sb_sqlite::Connection::open(&db).unwrap();
        sb_sqlite::exec(
            &seed,
            "INSERT OR REPLACE INTO provider_official_snapshot (provider, last_updated, source_urls_json, signals_json, feature_tags_json) VALUES ('valid-provider', 1, '[\"https://example.com\"]', '[]', '[\"tool-calling\"]');
             INSERT OR REPLACE INTO provider_official_snapshot (provider, last_updated, source_urls_json, signals_json, feature_tags_json) VALUES ('corrupt-provider', 1, '[\"https://example.com\"]', '{not json', '[]');",
        )
        .unwrap();
        drop(seed);

        let reloaded = service(&net);
        init(&reloaded, &db).await;
        assert!(
            reloaded
                .get_provider_official_snapshot("valid-provider")
                .is_some()
        );
        assert!(
            reloaded
                .get_provider_official_snapshot("corrupt-provider")
                .is_none()
        );
        reloaded.shutdown();
    });
}

#[test]
fn clears_stale_official_snapshots_when_a_later_successful_refresh_yields_no_relevant_signals() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let path = sources(&dir, "gemini", "https://official.example/gemini-clear");
        let db = dir.join("models.db");
        let net = Rc::<Net>::default();
        net.only(
            "official.example/gemini-clear",
            "<p>/plan</p><p>Grounding and tool calling support.</p>",
        );
        let first = service_with(&net, &path, None);
        init(&first, &db).await;
        refresh(&first).await;
        assert!(first.get_provider_official_snapshot("gemini").is_some());

        net.only(
            "official.example/gemini-clear",
            r#"{"object":"list","data":[{"id":"kimi-for-coding"}]}"#,
        );
        refresh(&first).await;
        assert!(first.get_provider_official_snapshot("gemini").is_none());
        first.shutdown();

        let reloaded = service_with(&net, &path, None);
        init(&reloaded, &db).await;
        assert!(reloaded.get_provider_official_snapshot("gemini").is_none());
        reloaded.shutdown();
    });
}

#[test]
fn another_providers_row_never_changes_a_model_the_static_catalog_declares() {
    isolated(|| async {
        let declared = hardcoded_models().get("claude-sonnet-5").unwrap().clone();
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"claude-sonnet-5":{"max_input_tokens":2000000,"max_output_tokens":1,"input_cost_per_token":0.001,"litellm_provider":"openai","mode":"chat"}}"#,
            None,
        );
        let service = service(&net);
        refresh(&service).await;

        assert_eq!(
            service.get_model_info("claude-sonnet-5"),
            Some(declared.clone())
        );
        assert_eq!(
            service
                .get_all_models()
                .into_iter()
                .find(|m| m.id == "claude-sonnet-5"),
            Some(declared)
        );
        assert!(has(&provider_ids(&service, "claude"), "claude-sonnet-5"));
        assert!(!has(&provider_ids(&service, "openai"), "claude-sonnet-5"));
        service.shutdown();
    });
}

#[test]
fn the_declaring_providers_price_wins_over_the_hand_written_one_also_after_a_restart() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let db = dir.join("models.db");
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"claude-sonnet-5":{"max_input_tokens":1000000,"input_cost_per_token":0.000002,"output_cost_per_token":0.00001,"litellm_provider":"anthropic","mode":"chat"}}"#,
            None,
        );
        let check = |service: &ModelIntelligenceService| {
            let info = service.get_model_info("claude-sonnet-5").unwrap();
            assert_eq!(info.id, "claude-sonnet-5");
            assert_eq!(info.provider, "claude");
            assert_eq!(info.input_price_per_million, Some(2.0));
            assert_eq!(info.output_price_per_million, Some(10.0));
            assert_eq!(info.max_output_tokens, 128_000.0);
            assert!(info.supports_vision && info.supports_tool_calling);
        };
        let first = service(&net);
        init(&first, &db).await;
        check(&first);
        first.shutdown();

        net.offline();
        let reloaded = service(&net);
        init(&reloaded, &db).await;
        check(&reloaded);
        reloaded.shutdown();
    });
}

#[test]
fn models_dev_is_believed_before_litellm_and_a_listed_model_without_a_price_has_an_unknown_price() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"claude-sonnet-5":{"max_input_tokens":1000000,"input_cost_per_token":0.000003,"output_cost_per_token":0.000015,"litellm_provider":"anthropic","mode":"chat"},"claude-opus-5":{"max_input_tokens":1000000,"litellm_provider":"anthropic","mode":"chat"}}"#,
            Some(r#"{"anthropic":{"models":{"claude-sonnet-5":{"id":"claude-sonnet-5","cost":{"input":2,"output":10}}}}}"#),
        );
        let service = service(&net);
        refresh(&service).await;

        let sonnet = service.get_model_info("claude-sonnet-5").unwrap();
        assert_eq!(sonnet.input_price_per_million, Some(2.0));
        assert_eq!(sonnet.output_price_per_million, Some(10.0));
        let opus = service.get_model_info("claude-opus-5").unwrap();
        assert_eq!(opus.input_price_per_million, None);
        service.shutdown();
    });
}

#[test]
fn a_feed_that_is_down_keeps_the_facts_it_last_stated() {
    isolated(|| async {
        let lite =
            r#"{"seed-gap":{"max_input_tokens":32000,"litellm_provider":"openai","mode":"chat"}}"#;
        let zen = r#"{"opencode":{"models":{"qwen3.6-plus":{"id":"qwen3.6-plus","cost":{"input":0.4,"output":1.6}}}}}"#;
        let net = Rc::<Net>::default();
        net.feeds(lite, Some(zen));
        let service = service(&net);
        refresh(&service).await;
        net.feeds(lite, None);
        refresh(&service).await;

        let info = service.get_model_info("qwen3.6-plus").unwrap();
        assert_eq!(info.input_price_per_million, Some(0.4));
        assert_eq!(info.output_price_per_million, Some(1.6));
        service.shutdown();
    });
}

#[test]
fn a_cache_written_by_an_older_build_cannot_override_the_static_catalog_either() {
    isolated(|| async {
        let dir = TempDir::new().unwrap();
        let db = dir.join("models.db");
        let net = Rc::<Net>::default();
        let deferred = InitializeModelIntelligenceOptions {
            refresh_on_initialize: Some(false),
        };
        let first = service(&net);
        first
            .clone()
            .initialize(db.clone(), deferred)
            .await
            .unwrap();
        first.shutdown();

        let seed = sb_sqlite::Connection::open(&db).unwrap();
        sb_sqlite::exec(
            &seed,
            "INSERT OR REPLACE INTO model_info (id, provider, context_window, max_output_tokens, input_price_per_million, output_price_per_million, supports_vision, supports_thinking, supports_tool_calling, supports_streaming, last_updated) VALUES ('claude-sonnet-5', 'anthropic', 5, 5, 0, 0, 0, 0, 0, 1, 1);
             INSERT OR REPLACE INTO model_info (id, provider, context_window, max_output_tokens, input_price_per_million, output_price_per_million, supports_vision, supports_thinking, supports_tool_calling, supports_streaming, last_updated) VALUES ('claude-legacy-gap', 'anthropic', 100000, 4096, 1, 2, 0, 0, 0, 1, 1);",
        )
        .unwrap();
        drop(seed);

        let reloaded = service(&net);
        reloaded
            .clone()
            .initialize(
                db,
                InitializeModelIntelligenceOptions {
                    refresh_on_initialize: Some(false),
                },
            )
            .await
            .unwrap();
        let sonnet = reloaded.get_model_info("claude-sonnet-5").unwrap();
        assert_eq!(sonnet.context_window, 1_000_000.0);
        assert!(has(&provider_ids(&reloaded, "claude"), "claude-legacy-gap"));
        reloaded.shutdown();
    });
}

#[test]
fn files_litellm_rows_under_stradas_provider_names() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"claude-gap-1":{"max_input_tokens":200000,"litellm_provider":"anthropic","mode":"chat"},"together_ai/meta-llama/Llama-gap":{"max_input_tokens":128000,"litellm_provider":"together_ai","mode":"chat"},"fireworks_ai/accounts/fireworks/models/gap":{"max_input_tokens":128000,"litellm_provider":"fireworks_ai","mode":"chat"},"moonshot/kimi-gap":{"max_input_tokens":128000,"litellm_provider":"moonshot","mode":"chat"},"dashscope/qwen-gap":{"max_input_tokens":128000,"litellm_provider":"dashscope","mode":"chat"}}"#,
            None,
        );
        let service = service(&net);
        refresh(&service).await;

        assert!(has(&provider_ids(&service, "claude"), "claude-gap-1"));
        assert!(has(&provider_ids(&service, "anthropic"), "claude-gap-1"));
        assert_eq!(provider_ids(&service, "together"), ["meta-llama/Llama-gap"]);
        assert_eq!(
            provider_ids(&service, "fireworks"),
            ["accounts/fireworks/models/gap"]
        );
        assert!(has(&provider_ids(&service, "kimi"), "kimi-gap"));
        assert!(has(&provider_ids(&service, "qwen"), "qwen-gap"));
        service.shutdown();
    });
}

#[test]
fn keeps_litellms_non_chat_models_out_of_a_providers_list() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"gpt-gap-chat":{"max_input_tokens":128000,"litellm_provider":"openai","mode":"chat"},"text-embedding-gap":{"max_input_tokens":8191,"litellm_provider":"openai","mode":"embedding"},"tts-gap":{"max_input_tokens":4096,"litellm_provider":"openai","mode":"audio_speech"}}"#,
            None,
        );
        let service = service(&net);
        refresh(&service).await;

        let ids = provider_ids(&service, "openai");
        assert!(has(&ids, "gpt-gap-chat"));
        assert!(!has(&ids, "text-embedding-gap"));
        assert!(!has(&ids, "tts-gap"));
        service.shutdown();
    });
}

#[test]
fn gives_a_shared_model_id_to_its_makers_row_whichever_the_feed_lists_first() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"gemini-gap-pro":{"max_input_tokens":1000000,"litellm_provider":"vertex_ai-language-models","mode":"chat"},"gemini/gemini-gap-pro":{"max_input_tokens":1048576,"litellm_provider":"gemini","mode":"chat"}}"#,
            None,
        );
        let service = service(&net);
        refresh(&service).await;

        let info = service.get_model_info("gemini-gap-pro").unwrap();
        assert_eq!(info.provider, "gemini");
        assert_eq!(info.context_window, 1_048_576.0);
        assert!(has(&provider_ids(&service, "gemini"), "gemini-gap-pro"));
        service.shutdown();
    });
}

#[test]
fn skips_malformed_litellm_rows_instead_of_casting_them_in() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"sample_spec":{"max_tokens":"LEGACY parameter","litellm_provider":"one of https://docs.litellm.ai/docs/providers"},"negative-gap":{"max_input_tokens":-5,"litellm_provider":"openai","mode":"chat"},"good-gap":{"max_input_tokens":32000,"litellm_provider":"openai","mode":"chat"}}"#,
            None,
        );
        let service = service(&net);
        refresh(&service).await;

        assert_eq!(service.get_model_info("sample_spec"), None);
        assert_eq!(service.get_model_info("negative-gap"), None);
        assert_eq!(
            service.get_model_info("good-gap").map(|m| m.context_window),
            Some(32_000.0)
        );
        service.shutdown();
    });
}

#[test]
fn parses_models_dev_as_provider_models_never_as_provider_named_models() {
    isolated(|| async {
        let net = Rc::<Net>::default();
        net.feeds(
            r#"{"seed-gap":{"max_input_tokens":32000,"litellm_provider":"openai","mode":"chat"}}"#,
            Some(r#"{"anthropic":{"id":"anthropic","name":"Anthropic","models":{"claude-devgap-1":{"id":"claude-devgap-1","reasoning":true,"tool_call":true,"modalities":{"input":["text","image"],"output":["text"]},"cost":{"input":3,"output":15},"limit":{"context":200000,"output":64000}}}},"moonshotai":{"name":"Moonshot AI","models":{"kimi-devgap":{"id":"kimi-devgap","tool_call":true,"limit":{"context":262144,"output":16384}}}}}"#),
        );
        let service = service(&net);
        refresh(&service).await;

        assert_eq!(service.get_model_info("anthropic"), None);
        assert_eq!(service.get_model_info("moonshotai"), None);
        let info = service.get_model_info("claude-devgap-1").unwrap();
        assert_eq!(info.provider, "claude");
        assert_eq!(info.context_window, 200_000.0);
        assert_eq!(info.max_output_tokens, 64_000.0);
        assert_eq!(info.input_price_per_million, Some(3.0));
        assert_eq!(info.output_price_per_million, Some(15.0));
        assert!(info.supports_vision);
        assert!(info.supports_thinking);
        assert!(info.supports_tool_calling);
        assert!(has(&provider_ids(&service, "kimi"), "kimi-devgap"));
        service.shutdown();
    });
}

#[test]
fn reads_no_price_or_0_for_a_model_that_is_not_free_by_rule_as_unknown_also_after_a_restart() {
    isolated(|| async {
        let row = |more: &str| {
            format!(
                r#"{{"max_input_tokens":32000,"mode":"chat","litellm_provider":"openai"{more}}}"#
            )
        };
        let litellm = format!(
            r#"{{"seed-priceless":{},"seed-zero":{},"seed-tiny":{},"seed-thing-free":{},"ollama/seed-local":{{"max_input_tokens":8000,"mode":"chat","litellm_provider":"ollama"}}}}"#,
            row(""),
            row(r#","input_cost_per_token":0,"output_cost_per_token":0"#),
            row(r#","input_cost_per_token":0.000000004,"output_cost_per_token":0.000000004"#),
            row(r#","input_cost_per_token":0.000001,"output_cost_per_token":0.000002"#),
        );
        let models_dev = r#"{"openai":{"models":{"dev-zero":{"id":"dev-zero","limit":{"context":8000},"cost":{"input":0,"output":0}}}}}"#;
        let dir = TempDir::new().unwrap();
        let none = dir.join("no-sources.json");
        let db = dir.join("models.db");
        let net = Rc::<Net>::default();
        net.feeds(&litellm, Some(models_dev));
        let prices = |from: &ModelIntelligenceService| {
            for (id, expected) in [
                ("seed-priceless", None),
                ("seed-zero", None),
                ("dev-zero", None),
                ("seed-tiny", Some(0.004)),
                ("seed-thing-free", Some(0.0)),
                ("seed-local", Some(0.0)),
            ] {
                let info = from.get_model_info(id).unwrap();
                assert_eq!(info.input_price_per_million, expected, "{id}");
                assert_eq!(info.output_price_per_million, expected, "{id}");
            }
        };
        let first = service_with(&net, &none, None);
        init(&first, &db).await;
        prices(&first);
        first.shutdown();

        net.offline();
        let reloaded = service_with(&net, &none, None);
        init(&reloaded, &db).await;
        prices(&reloaded);
        reloaded.shutdown();
    });
}
