//! `agents/providers/selection/delegation-model-choice.test.ts`: a delegated sub-agent through
//! the real delegation manager, orchestrator, turn provider and chain, against an endpoint
//! answered in this process: what is asserted is the model each request names.
//!
//! The selector, benches and verdicts are per thread, so each test has its own.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_config::config::model_selection_settings::{ModelSelectionConfig, ModelSelectionMode};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::routing::routing_types::{RoutingDecision, RoutingPreset};
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationMode, DelegationRequest, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider as RoutedProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_kernel::agent_core::routing::routing_presets::routing_preset;
use sb_log::runtime_paths::Env;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, DelegationManagerOptions, orchestrator_factory,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_orchestrate::agents::providers::selection::delegation_model_choice::{
    DelegationChoiceRequest, RunModel, delegation_model_choice,
};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_registry::{ProbeProvider, ProviderCredential};
use sb_providers::agents::providers::selection::chain_model_failure::{
    install_model_benches, roster_benches,
};
use sb_providers::agents::providers::selection::model_chooser::{
    ChooserDeps, ModelPick, RosterChooser, SeatModel,
};
use sb_providers::agents::providers::selection::model_roster::{
    ModelRoster, ModelRosterStore, ProbeVerdict,
};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, ModelSelector, PickedProviders, install_model_selector,
};
use sb_providers::agents::providers::selection::model_verdicts::{
    ModelRecord, ModelVerdicts, install_model_verdicts, record_of,
};
use sb_providers::agents::providers::selection::owner_limits::{
    OwnerLimits, OwnerLimitsDeps, PriceOf,
};
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Emit, Task, date_now};
use sb_security::security::browser_security::FetchBody;
use sb_testkit::tests::helpers::usage_ledger_harness::scripted_provider;
use sb_values::common::cost_model::ModelRates;

const SEAT: &str = "opencode";
const TASK: &str = "Explain how the lantern counter keeps its total.";

fn own_spec() -> String {
    format!("{SEAT}:own-model")
}

fn tiers() -> Vec<(ModelTier, String)> {
    vec![
        (ModelTier::Local, "ollama:llama3.3".to_owned()),
        (ModelTier::Cheap, own_spec()),
        (ModelTier::Standard, own_spec()),
        (ModelTier::Premium, own_spec()),
    ]
}

fn types() -> Vec<DelegationTypeConfig> {
    [
        ("file_summary", ModelTier::Cheap),
        ("code_review", ModelTier::Cheap),
        ("module_outline", ModelTier::Standard),
    ]
    .map(|(name, tier)| DelegationTypeConfig {
        name: name.to_owned(),
        tier,
        timeout_ms: 60_000.0,
        max_iterations: 3.0,
        system_prompt: None,
    })
    .to_vec()
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn set(items: &[String]) -> HashSet<&str> {
    items.iter().map(String::as_str).collect()
}

// ─── the endpoint ───

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let chunk: Task<Result<Option<Vec<u8>>, Thrown>> = Task::pending();
        chunk.settle(Ok(self.0.borrow_mut().take()));
        chunk
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done: Task<Result<(), Thrown>> = Task::pending();
        done.settle(Ok(()));
        done
    }
}

struct Endpoint {
    sent: RefCell<Vec<String>>,
    refused: RefCell<HashSet<String>>,
    /// Models that answer with a server error.
    broken: RefCell<HashSet<String>>,
    /// Answers that ask for a tool before the sub-agent can finish.
    tool_turns: Cell<u32>,
    /// What a model that answers says.
    answer: RefCell<String>,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            sent: RefCell::default(),
            refused: RefCell::default(),
            broken: RefCell::default(),
            tool_turns: Cell::new(0),
            answer: RefCell::new("The summary is ready.".to_owned()),
        }
    }
}

fn respond(status: f64, headers: &[(&str, &str)], body: &str) -> Response {
    let headers: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Response::new(
        status,
        Headers::from_init(&headers).unwrap(),
        Some(Rc::new(Once(RefCell::new(Some(body.as_bytes().to_vec()))))),
    )
}

impl Fetch for Endpoint {
    fn fetch(&self, _: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let done: Task<Result<Response, Thrown>> = Task::pending();
        let body = match &init.body {
            Some(FetchBody::Text(body)) => parse(body).ok(),
            Some(FetchBody::Bytes(body)) => parse(&String::from_utf8_lossy(body)).ok(),
            None => None,
        };
        let Some(model) = body
            .as_ref()
            .and_then(|b| b.get("model"))
            .and_then(Value::as_str)
            .map(|m| m.to_string_lossy())
        else {
            done.settle(Err(Thrown::Undefined));
            return done;
        };
        self.sent.borrow_mut().push(model.clone());
        let response = if self.refused.borrow().contains(&model) {
            respond(
                403.0,
                &[],
                r#"{"error":{"message":"usage quota exceeded"}}"#,
            )
        } else if self.broken.borrow().contains(&model) {
            respond(
                500.0,
                &[("retry-after", "0")],
                r#"{"error":{"message":"upstream fell over"}}"#,
            )
        } else {
            let turns = self.tool_turns.get();
            let (message, finish) = if turns > 0 {
                self.tool_turns.set(turns - 1);
                (
                    format!(
                        r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"call-{turns}","type":"function","function":{{"name":"lantern_lookup","arguments":"{{}}"}}}}]}}"#
                    ),
                    "tool_calls",
                )
            } else {
                (
                    format!(
                        r#"{{"role":"assistant","content":"{}"}}"#,
                        self.answer.borrow()
                    ),
                    "stop",
                )
            };
            respond(
                200.0,
                &[("content-type", "application/json")],
                &format!(
                    r#"{{"choices":[{{"index":0,"message":{message},"finish_reason":"{finish}"}}],"usage":{{"prompt_tokens":10,"completion_tokens":10,"total_tokens":20}}}}"#
                ),
            )
        };
        done.settle(Ok(response));
        done
    }
}

// ─── the collaborators ───

struct Lookup;

#[async_trait::async_trait(?Send)]
impl IToolBase for Lookup {
    fn name(&self) -> String {
        "lantern_lookup".to_owned()
    }
    fn description(&self) -> String {
        "Read one lantern's stored total.".to_owned()
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", Value::from("object"));
        schema.insert("properties", Value::Object(Object::new()));
        schema
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult {
            content: "total: 4".into(),
            ..ToolExecutionResult::default()
        })
    }
}

impl ITool for Lookup {}

struct Silent;

impl Emit<LearningEvent> for Silent {
    fn emit(&self, _: &LearningEvent) {}
}

struct Seats;

impl ProbeSeats for Seats {
    fn list(&self) -> Vec<ConfiguredSeat> {
        vec![ConfiguredSeat {
            seat: SEAT.to_owned(),
            configured_model: "own-model".to_owned(),
        }]
    }
    fn sends_schema(&self, _: &str) -> bool {
        true
    }
    fn create(&self, _: &str, _: &str) -> Option<ProbeProvider> {
        None
    }
}

/// The router's provider manager: one seat.
struct SeatList;

impl ProviderManagerRef for SeatList {
    fn list_available(&self) -> Result<Vec<RoutedProvider>, AppError> {
        Ok(vec![RoutedProvider {
            name: SEAT.to_owned(),
            label: SEAT.to_owned(),
            default_model: "own-model".to_owned(),
            capabilities: None,
            catalog_updated_at: None,
            catalog_freshness_score: None,
            catalog_stale: None,
            official_alignment_score: None,
        }])
    }
    fn list_execution_candidates(
        &self,
        _: Option<&str>,
    ) -> Option<Result<Vec<RoutedProvider>, AppError>> {
        Some(self.list_available())
    }
}

fn provider_router() -> Rc<ProviderRouter> {
    Rc::new(ProviderRouter::new(
        Rc::new(SeatList),
        RoutingPreset::Balanced,
        ProviderRouterOptions::default(),
    ))
}

// ─── one test's world ───

struct Harness {
    dir: tempfile::TempDir,
    db: sb_sqlite::Db,
    storage: Rc<DaemonStorage>,
    roster: Rc<ModelRosterStore>,
    records: Rc<RefCell<Vec<ModelRecord>>>,
    endpoint: Rc<Endpoint>,
    health: ProviderHealthRegistry,
    env: RefCell<Env>,
    cleanups: RefCell<Vec<Box<dyn Fn()>>>,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::TempDir::new().unwrap();
        sb_log::logger::create_logger("error", &dir.path().join("test.log").to_string_lossy())
            .unwrap();
        std::fs::create_dir_all(dir.path().join("project")).unwrap();
        let db = sb_sqlite::Db::spawn().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let storage = Rc::new(
            DaemonStorage::new(db.clone(), format!("{root}/daemon.db"))
                .with_strada_home(format!("{root}/home")),
        );
        storage.initialize().unwrap();
        storage.migrate_budget_source().unwrap();
        let roster = Rc::new(ModelRosterStore::new(db.clone(), ":memory:").unwrap());
        let benches = install_model_benches(roster_benches(
            roster.clone() as Rc<dyn ModelRoster>,
            Box::new(date_now),
            Box::new(|_| Ok(())),
        ));
        Harness {
            dir,
            db,
            storage,
            roster,
            records: Rc::default(),
            endpoint: Rc::default(),
            health: ProviderHealthRegistry::new(Default::default(), Env::default()),
            env: RefCell::new(Env::from(sb_replay::tool_failure_env())),
            cleanups: RefCell::new(vec![benches]),
        }
    }

    fn root(&self) -> String {
        self.dir.path().to_string_lossy().into_owned()
    }

    fn project(&self) -> String {
        format!("{}/project", self.root())
    }

    fn log(&self) -> Rc<DelegationLog> {
        DelegationLog::new(self.db.clone(), self.storage.get_database().unwrap()).unwrap()
    }

    /// One configured model and one newcomer that passed the probe, both on one seat.
    fn install_selection(&self) -> Rc<RefCell<Vec<RoutingDecision>>> {
        let listed = ["own-model", "new-model"].map(str::to_owned);
        self.roster.sync(SEAT, &listed, date_now()).unwrap();
        let passed = ProbeVerdict::Passed {
            response_format: None,
        };
        self.roster
            .record(SEAT, "new-model", &passed, date_now())
            .unwrap();
        let price: PriceOf = Rc::new(|_, _| {
            Some(ModelRates {
                input: 1.0,
                output: 1.0,
            })
        });
        let seats = Rc::new(Seats);
        let limits = OwnerLimits::new(OwnerLimitsDeps {
            settings: ModelSelectionConfig {
                mode: ModelSelectionMode::Auto,
                pins: Vec::new(),
                exclude: Vec::new(),
                price_ceiling: None,
                probes_per_day: 3.0,
            },
            seats: seats.clone(),
            configured_specs: Vec::new(),
            price: price.clone(),
        });
        let records = self.records.clone();
        let chooser = RosterChooser::new(ChooserDeps {
            limits: Rc::new(limits),
            seats,
            served: Box::new(move |_| {
                listed
                    .iter()
                    .map(|id| ServedModel {
                        id: id.clone(),
                        r#type: None,
                        created_at: None,
                        context_window: None,
                        max_output: None,
                        status: None,
                    })
                    .collect()
            }),
            roster: self.roster.clone(),
            records: Box::new(move || Ok(records.borrow().clone())),
            price,
            facts: Box::new(|_, _| None),
            available: Box::new(|_| true),
            weights: Box::new(|| routing_preset(RoutingPreset::Balanced)),
            now: Box::new(date_now),
        });
        let decisions: Rc<RefCell<Vec<RoutingDecision>>> = Rc::default();
        let kept = decisions.clone();
        let uninstall = install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(chooser),
            Box::new(move |decision| {
                kept.borrow_mut().push(decision);
                Ok(())
            }),
            Rc::new(date_now),
        )));
        self.cleanups.borrow_mut().push(uninstall);
        decisions
    }

    fn proven(&self, count: usize, kinds: [&str; 2]) {
        let verdicts = record_of(std::iter::repeat_n(true, count));
        *self.records.borrow_mut() = vec![ModelRecord {
            seat: SEAT.to_owned(),
            model: "new-model".to_owned(),
            kinds: kinds.map(|kind| (kind.to_owned(), verdicts)).to_vec(),
            pooled: verdicts,
        }];
    }

    fn proven_newcomer(&self) {
        self.proven(12, ["coordination", "analysis"]);
    }

    fn install_verdicts(&self) {
        let uninstall = install_model_verdicts(Rc::new(ModelVerdicts::new(
            self.roster.clone(),
            Box::new(|_| true),
            Rc::new(date_now),
        )));
        self.cleanups.borrow_mut().push(uninstall);
    }

    fn manager(&self) -> Rc<DelegationManager> {
        self.manager_with(&tiers(), None, None, Vec::new())
    }

    fn manager_with(
        &self,
        tier_map: &[(ModelTier, String)],
        override_type: Option<(&str, ModelTier)>,
        router: Option<Rc<ProviderRouter>>,
        parent_tools: Vec<Rc<dyn ITool>>,
    ) -> Rc<DelegationManager> {
        let tracker = Rc::new(AgentBudgetTracker::new(self.storage.clone()));
        tracker.initialize().unwrap();
        let tier_router = TierRouter::new(tier_map, None).unwrap();
        if let Some((kind, tier)) = override_type {
            tier_router.set_override(kind, tier).unwrap();
        }
        let env = self.env.borrow().clone();
        DelegationManager::new(DelegationManagerOptions {
            authorized_paths_store: None,
            framework_prompt_generator: None,
            config: DelegationConfig {
                enabled: true,
                max_depth: 2.0,
                max_concurrent_per_parent: 3.0,
                tiers: tiers(),
                types: types(),
                verbosity: DelegationVerbosity::Quiet,
            },
            tier_router: Rc::new(tier_router),
            delegation_log: self.log(),
            event_bus: Rc::new(Silent),
            budget_tracker: tracker,
            project_path: self.project(),
            read_only: false,
            default_language: None,
            stream_initial_timeout_ms: None,
            stream_stall_timeout_ms: None,
            streaming_enabled: Some(false),
            strada_deps: StradaDepsStatus::default(),
            strada_config: None,
            parent_tools,
            tool_metadata_by_name: Rc::default(),
            shared_orchestrator_deps: Default::default(),
            api_keys: HashMap::new(),
            provider_credentials: Some(vec![(
                SEAT.to_owned(),
                ProviderCredential {
                    api_key: Some(["sk-", "invented"].concat()),
                    ..ProviderCredential::default()
                },
            )]),
            provider_base_urls: Some(vec![(SEAT.to_owned(), "http://127.0.0.1:1/v1".to_owned())]),
            provider_models: Some(vec![(SEAT.to_owned(), "own-model".to_owned())]),
            provider_response_timeout_ms: None,
            preferences_db_path: Some(self.root()),
            verified_local_providers: Vec::new(),
            provider_chain: Vec::new(),
            chain_is_exhaustive: false,
            workspace_lease_manager: None,
            provider_router: router,
            vault_registry: None,
            vault_write_hook_budget_ms: None,
            rag_pipeline: None,
            model_intelligence: None,
            get_agent_budget_cap: None,
            env: env.clone(),
            provider_deps: ProviderDeps {
                http: self.endpoint.clone(),
                env,
                spawn_sync: ProviderDeps::default().spawn_sync,
            },
            provider_db: self.db.clone(),
            provider_health: self.health.clone(),
            create_orchestrator: orchestrator_factory(),
        })
    }

    fn request(&self, kind: &str) -> DelegationRequest {
        DelegationRequest {
            r#type: kind.to_owned(),
            task: JsString::from(TASK),
            context: None,
            parent_agent_id: "parent-1".to_owned(),
            depth: 0.0,
            mode: DelegationMode::Sync,
            tool_context: ToolContext {
                project_path: self.project(),
                working_directory: self.root(),
                ..ToolContext::default()
            },
            budget_slice: None,
        }
    }

    /// The models the requests of one delegation named.
    async fn delegate_as(&self, sub: &Rc<DelegationManager>, kind: &str) -> Vec<String> {
        let from = self.endpoint.sent.borrow().len();
        let result = sub.delegate(self.request(kind)).await.unwrap();
        let content = result.content.to_string_lossy();
        assert!(
            content.contains(self.endpoint.answer.borrow().as_str()),
            "{content}"
        );
        self.endpoint.sent.borrow().get(from..).unwrap().to_vec()
    }

    async fn delegate(&self, sub: &Rc<DelegationManager>) -> Vec<String> {
        self.delegate_as(sub, "file_summary").await
    }

    /// Five delegations, each as the distinct models it used.
    async fn five(&self, sub: &Rc<DelegationManager>, kind: &str) -> Vec<String> {
        let mut runs = Vec::new();
        for _ in 0..5 {
            let mut used: Vec<String> = Vec::new();
            for model in self.delegate_as(sub, kind).await {
                if !used.contains(&model) {
                    used.push(model);
                }
            }
            runs.push(used.join(","));
        }
        runs
    }

    fn filed(&self) -> Vec<String> {
        self.roster
            .verdicts(0.0, None)
            .unwrap()
            .iter()
            .map(|row| format!("{}:{}:{}:{}", row.seat, row.model, row.kind, row.success))
            .collect()
    }

    fn refuse(&self, model: &str) {
        self.endpoint.refused.borrow_mut().insert(model.to_owned());
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        for cleanup in self.cleanups.borrow_mut().drain(..) {
            cleanup();
        }
        self.roster.close();
    }
}

fn case(body: impl FnOnce(Harness) -> LocalFuture<'static, ()> + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body(Harness::new()).await;
    })
    .unwrap();
}

// ─── the preferences database ───

thread_local! {
    /// Preference schemas prepared on a database's own thread: one for each store opened.
    static OPENED: Cell<usize> = const { Cell::new(0) };
}

fn count_opens(when: &str, sql: &str) {
    if when == "before" && sql.contains("CREATE TABLE IF NOT EXISTS provider_preferences") {
        OPENED.set(OPENED.get() + 1);
    }
}

#[test]
fn a_delegation_closes_the_preferences_database_it_opened_whether_its_run_succeeds_or_fails() {
    sb_sqlite::on_statement(count_opens);
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            let opened = || {
                h.db.call(|_| Ok::<_, sb_sqlite::DbError>(OPENED.get()))
                    .unwrap()
            };
            // SQLite keeps a WAL file beside a database for as long as a connection is open.
            let wal = h.dir.path().join("provider-preferences.db-wal");
            let held =
                sb_providers::agents::providers::provider_preferences::ProviderPreferenceStore::new(
                    h.db.clone(),
                    format!("{}/provider-preferences.db", h.root()),
                );
            held.initialize().unwrap();
            assert!(wal.exists(), "an open store must show");
            held.close();
            assert!(!wal.exists(), "a closed store must not");
            // The same for a database that is already there, as the delegations find it.
            held.initialize().unwrap();
            assert!(wal.exists());
            held.close();
            assert!(!wal.exists());
            let before = opened();

            h.delegate(&h.manager()).await;
            assert!(!wal.exists());
            let after_success = opened();
            assert!(after_success > before);

            h.endpoint
                .broken
                .borrow_mut()
                .extend(strings(&["own-model", "new-model"]));
            let failed = h.manager().delegate(h.request("file_summary")).await;
            // However it ends, as the original's `.catch(() => {})`: no model answered.
            if let Ok(result) = &failed {
                assert!(
                    !result
                        .content
                        .to_string_lossy()
                        .contains("The summary is ready.")
                );
            }
            assert!(opened() > after_success);
            assert!(!wal.exists());
        })
    });
}

// ─── a delegated sub-agent's model ───

#[test]
fn is_the_tiers_while_nothing_is_measured_better() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            let models = h.delegate(&h.manager()).await;
            assert_eq!(set(&models), HashSet::from(["own-model"]));
        })
    });
}

#[test]
fn is_a_proven_newcomers_on_the_wire_of_the_sub_agents_own_turns() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            let models = h.delegate(&h.manager()).await;
            assert_eq!(set(&models), HashSet::from(["new-model"]));
        })
    });
}

#[test]
fn falls_back_to_the_tiers_model_in_the_same_call_when_the_pick_is_refused_the_seat_unharmed() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            h.refuse("new-model");

            let models = h.delegate(&h.manager()).await;

            assert_eq!(models.get(..2).unwrap(), ["new-model", "own-model"]);
            let benched = h.roster.benched_until(SEAT, "new-model", date_now());
            assert!(benched.unwrap().is_some());
            assert!(h.health.is_available(SEAT));
        })
    });
}

#[test]
fn does_not_go_back_to_a_model_that_just_failed_its_run() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            h.endpoint
                .broken
                .borrow_mut()
                .insert("new-model".to_owned());
            h.endpoint.tool_turns.set(1);

            let sub = h.manager_with(&tiers(), None, None, vec![Rc::new(Lookup)]);
            let models = h.delegate(&sub).await;

            let answered = models.iter().position(|m| m == "own-model").unwrap();
            assert!(answered > 0);
            let after = models.get(answered..).unwrap();
            assert_eq!(set(after), HashSet::from(["own-model"]));
            assert!(after.len() > 1);
        })
    });
}

#[test]
fn is_a_trial_newcomers_on_every_fifth_cheap_delegation() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            let sub = h.manager();
            let runs = h.five(&sub, "file_summary").await;
            assert_eq!(
                runs,
                [
                    "own-model",
                    "own-model",
                    "own-model",
                    "own-model",
                    "new-model"
                ]
            );
        })
    });
}

#[test]
fn is_never_a_trials_for_a_review() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            let sub = h.manager();
            let runs = h.five(&sub, "code_review").await;
            assert_eq!(set(&runs), HashSet::from(["own-model"]));
        })
    });
}

#[test]
fn stays_the_tiers_when_delegation_tier_cheap_sets_it() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            h.env
                .borrow_mut()
                .insert("DELEGATION_TIER_CHEAP".to_owned(), own_spec());
            let models = h.delegate(&h.manager()).await;
            assert_eq!(set(&models), HashSet::from(["own-model"]));
        })
    });
}

#[test]
fn stays_the_tiers_when_the_dashboard_overrides_the_types_tier() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            let over = Some(("file_summary", ModelTier::Standard));
            let sub = h.manager_with(&tiers(), over, None, Vec::new());
            let models = h.delegate(&sub).await;
            assert_eq!(set(&models), HashSet::from(["own-model"]));
        })
    });
}

#[test]
fn is_never_a_trials_above_the_cheap_tier() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            let sub = h.manager();
            let runs = h.five(&sub, "module_outline").await;
            assert_eq!(set(&runs), HashSet::from(["own-model"]));
        })
    });
}

#[test]
fn is_logged_and_fallen_back_to_as_what_it_runs_when_the_tier_spec_names_a_model_it_never_sends() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            h.refuse("new-model");
            let mut map = tiers();
            for (tier, spec) in &mut map {
                if *tier == ModelTier::Cheap {
                    *spec = format!("{SEAT}:retired-model");
                }
            }
            let log = h.log();
            let logged = || -> Vec<String> {
                let entries = log.get_history(None).unwrap();
                entries.into_iter().map(|e| e.model).collect()
            };

            let models = h
                .delegate(&h.manager_with(&map, None, None, Vec::new()))
                .await;

            assert_eq!(models.get(..2).unwrap(), ["new-model", "own-model"]);
            assert!(!models.contains(&"retired-model".to_owned()));
            assert_eq!(logged(), ["new-model"]);
            h.delegate(&h.manager_with(&map, None, None, Vec::new()))
                .await;
            assert!(logged().contains(&"own-model".to_owned()));
        })
    });
}

/// `{ buildPickedProvider: () => ({}), getActiveInfo: () => .. }`.
struct Picked;

impl PickedProviders for Picked {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some(SEAT.to_owned()),
            model: Some("own-model".to_owned()),
            selection_mode: None,
        }))
    }
    fn can_build_picked(&self) -> bool {
        true
    }
    fn build_picked_provider(
        &self,
        _: &ModelPick,
        _: &SeatModel,
        _: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(Rc::new(scripted_provider(
            "picked",
            Vec::new(),
            false,
        ))))
    }
}

#[test]
fn is_never_a_trials_on_a_retry_at_a_higher_tier() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            let task = JsString::from(TASK);
            let picks = |escalated_from: Option<ModelTier>| -> Vec<String> {
                (0..5)
                    .filter_map(|i| {
                        let first = escalated_from.map_or("first", ModelTier::as_str);
                        let choice = delegation_model_choice(
                            &Picked,
                            None,
                            &DelegationChoiceRequest {
                                run: &format!("run-{first}-{i}"),
                                tier: ModelTier::Cheap,
                                r#type: "file_summary",
                                task: Ok(&task),
                                escalated_from,
                                chat_id: "chat",
                                spec: RunModel {
                                    name: SEAT.to_owned(),
                                    model: "own-model".to_owned(),
                                },
                            },
                            &Env::default(),
                        )
                        .unwrap();
                        choice.chosen.map(|c| c.model)
                    })
                    .collect()
            };

            assert!(picks(Some(ModelTier::Local)).is_empty());
            assert_eq!(picks(None), ["new-model"]);
        })
    });
}

#[test]
fn shows_its_substitution_in_every_chats_routing_view() {
    case(|h| {
        Box::pin(async move {
            let decisions = h.install_selection();
            h.proven_newcomer();
            h.delegate(&h.manager()).await;
            let shown: Vec<(Option<String>, Option<bool>)> = decisions
                .borrow()
                .iter()
                .map(|d| (d.model.clone(), d.shared))
                .collect();
            assert_eq!(shown, [(Some("new-model".to_owned()), Some(true))]);
        })
    });
}

#[test]
fn files_its_verdict_under_the_model_that_did_the_work() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            h.install_verdicts();
            // Production hands every sub-agent the router, which is what records outcomes.
            let sub = h.manager_with(&tiers(), None, Some(provider_router()), Vec::new());

            h.delegate(&sub).await;
            assert_eq!(h.filed(), [format!("{SEAT}:new-model:analysis:true")]);

            h.refuse("new-model");
            h.delegate(&sub).await;
            assert_eq!(
                h.filed(),
                [
                    format!("{SEAT}:own-model:analysis:true"),
                    format!("{SEAT}:new-model:analysis:true")
                ]
            );
        })
    });
}

#[test]
fn files_a_failure_when_the_sub_agents_own_answer_says_the_work_was_not_done() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven_newcomer();
            *h.endpoint.answer.borrow_mut() =
                "I was unable to complete the task. No files were created.".to_owned();
            h.install_verdicts();

            let sub = h.manager_with(&tiers(), None, Some(provider_router()), Vec::new());
            h.delegate(&sub).await;

            let filed: Vec<String> = h
                .roster
                .verdicts(0.0, None)
                .unwrap()
                .iter()
                .map(|row| format!("{}:{}", row.model, row.success))
                .collect();
            assert_eq!(filed, ["new-model:false"]);
        })
    });
}

#[test]
fn gives_a_review_the_reviewing_rules_a_short_strong_record_takes_other_work_and_no_review() {
    case(|h| {
        Box::pin(async move {
            h.install_selection();
            h.proven(6, ["analysis", "review"]);
            let sub = h.manager();

            let summary = h.delegate_as(&sub, "file_summary").await;
            assert_eq!(set(&summary), HashSet::from(["new-model"]));
            let review = h.delegate_as(&sub, "code_review").await;
            assert_eq!(set(&review), HashSet::from(["own-model"]));
        })
    });
}
