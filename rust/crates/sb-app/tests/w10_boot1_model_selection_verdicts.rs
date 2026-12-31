//! `src/core/model-selection-verdicts.test.ts`: the verdict path as production builds it, the
//! roster from `start_model_selection`, the real router and the engine's `record_phase_outcome`.
//! The original boots one selection for the file; its hooks are per thread here, so every case
//! boots its own.

#![allow(clippy::unwrap_used)]

#[path = "w10_boot1b_support/engine.rs"]
mod engine;
mod w10_boot1b_support;

use std::cell::RefCell;
use std::rc::Rc;

use engine::{Deps, assignment, classification};
use sb_app::core::model_selection_boot::{
    ModelSelection, ModelSelectionParams, SelectionCatalog, SelectionServed, start_model_selection,
};
use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, PhaseOutcomeStatus, RoutingPreset, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ServedModel, StopReason,
    TokenUsage, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::supervisor::supervisor_types::WorkerExecutionEnvelope;
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_engine::agent_core::engine::accounting::{
    RecordExecutionTraceParams, RecordPhaseOutcomeParams, record_execution_trace,
    record_phase_outcome,
};
use sb_engine::agent_core::engine::engine_deps::ToolExecutionMode;
use sb_engine::agent_core::engine::review::{
    ReviewShellOptions, review_shell_command_with_provider,
};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_js::json::Object;
use sb_kernel::agent_core::routing::provider_router::ProviderManagerRef;
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ProviderRouterOptions};
use sb_orchestrate::supervisor::node_scope::supervisor_node_run_id;
use sb_orchestrate::supervisor::supervisor_verification::{
    VerifierProviders, create_supervisor_node_verifier,
};
use sb_providers::agents::providers::dynamic_behavioral_profiles::DynamicBehavioralProfileStore;
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_providers::agents::providers::selection::probe_scheduler::ServedCatalog;
use sb_providers::agents::providers::selection::probe_seats::{SeatManager, probe_seats};
use sb_providers::agents::providers::selection::roster_view::read_roster_view;
use sb_sqlite::Db;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;
use w10_boot1b_support::{TempDir, config, global_logger, provider_deps, run};

struct NoModels;

impl ServedCatalog for NoModels {
    fn get_provider_models(&self, _: &str) -> Vec<ServedModel> {
        Vec::new()
    }
    fn on_refresh(&self, _: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        Box::new(|| {})
    }
}

impl SelectionCatalog for NoModels {
    fn refresh_seat(self: Rc<Self>, _: String) {}
}

struct OneSeat;

impl SeatManager for OneSeat {
    fn available_seats(&self) -> Vec<(String, String)> {
        vec![("claude".to_owned(), "large-1".to_owned())]
    }
    fn allows_provider(&self, _: &str) -> bool {
        true
    }
}

struct World {
    selection: ModelSelection,
    dir: TempDir,
}

fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

fn boot() -> World {
    let dir = TempDir::new().unwrap();
    let mut c = config(&[]);
    c.model_selection.mode = ModelSelectionMode::Off;
    c.model_selection.pins.clear();
    c.model_selection.exclude.clear();
    c.model_selection.probes_per_day = 0.0;
    c.model_intelligence.db_path = dir.join("model-intelligence.db");
    let selection = start_model_selection(ModelSelectionParams {
        config: Rc::new(c),
        served: Some(SelectionServed {
            catalog: Rc::new(NoModels),
            seats: probe_seats(
                Rc::new(OneSeat),
                Vec::new(),
                Vec::new(),
                provider_deps(std::rc::Rc::new(sb_net::net::Client::global())),
            ),
        }),
        budget: None,
        price: None,
        logger: global_logger(),
        router: None,
        db: Db::spawn().unwrap(),
        health: health(),
    })
    .expect("wired");
    World { selection, dir }
}

struct NoSeats;

impl ProviderManagerRef for NoSeats {
    fn list_available(
        &self,
    ) -> Result<Vec<sb_kernel::agent_core::routing::provider_router::AvailableProvider>, AppError>
    {
        Ok(Vec::new())
    }
}

fn router() -> (Rc<ProviderRouter>, Rc<DynamicBehavioralProfileStore>) {
    let profiles = Rc::new(DynamicBehavioralProfileStore::new(None));
    let real = ProviderRouter::new(
        Rc::new(NoSeats),
        RoutingPreset::Balanced,
        ProviderRouterOptions {
            dynamic_profiles: Some(profiles.clone()),
            ..ProviderRouterOptions::default()
        },
    );
    (Rc::new(real), profiles)
}

fn records_of(model: &str) -> f64 {
    let view = read_roster_view().unwrap().unwrap();
    view.records
        .unwrap()
        .iter()
        .find(|record| record.model == model)
        .map_or(0.0, |record| record.pooled.n)
}

struct Model {
    name: &'static str,
    answers: RefCell<Vec<&'static str>>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        self.name.to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let mut answers = self.answers.borrow_mut();
        let text = if answers.is_empty() {
            ""
        } else {
            answers.remove(0)
        };
        Ok(ProviderResponse {
            text: JsString::from(text),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 3.0,
                output_tokens: 2.0,
                total_tokens: 5.0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                cache_read_field: None,
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn outcome(
    model: &str,
    status: PhaseOutcomeStatus,
    awaits_owner: Option<bool>,
) -> RecordPhaseOutcomeParams {
    RecordPhaseOutcomeParams {
        chat_id: None,
        identity_key: "owner".to_owned(),
        assignment: assignment("claude", model),
        phase: ExecutionPhase::Executing,
        status,
        task: classification(TaskType::Debugging),
        source: None,
        reason: None,
        telemetry: None,
        task_run_id: None,
        awaits_owner,
    }
}

#[test]
fn verdicts_from_the_engine_to_the_roster_a_recorded_phase_outcome_shows_on_the_roster_view_under_its_exact_seat_and_model()
 {
    run(async {
        let world = boot();
        let deps = Deps::new(router().0, "run-1");
        record_phase_outcome(
            &deps,
            &outcome("large-1", PhaseOutcomeStatus::Approved, None),
        )
        .unwrap();

        let records = read_roster_view().unwrap().unwrap().records.unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].seat, "claude");
        assert_eq!(records[0].model, "large-1");
        assert_eq!(records[0].kinds.len(), 1);
        let (kind, record) = &records[0].kinds[0];
        assert_eq!(kind, "debugging");
        assert_eq!(record.n, 1.0);
        assert_eq!(record.label.as_str(), "unproven");
        world.selection.stop();
    });
}

#[test]
fn verdicts_from_the_engine_to_the_roster_a_stop_that_waits_for_the_owner_reaches_no_verdict_through_the_engine()
 {
    run(async {
        let world = boot();
        let real = router().0;
        let deps = Deps::new(real.clone(), "run-owner");
        record_phase_outcome(
            &deps,
            &outcome("asker-1", PhaseOutcomeStatus::Blocked, Some(true)),
        )
        .unwrap();

        let last = &real.get_recent_phase_outcomes(1.0, None)[0];
        assert_eq!(last.status, PhaseOutcomeStatus::Blocked);
        assert_eq!(last.awaits_owner, Some(true));
        assert_eq!(records_of("asker-1"), 0.0);
        world.selection.stop();
    });
}

struct Judge(Rc<Model>);

impl PickedProviders for Judge {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(vec![AvailableProvider {
            name: "openai".to_owned(),
            default_model: Some("judge-1".to_owned()),
        }])
    }
}

impl VerifierProviders for Judge {
    fn list_execution_candidates(
        &self,
        _: Option<&str>,
    ) -> Option<Result<Vec<(String, Option<String>)>, AppError>> {
        None
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.0.clone()))
    }
    fn get_primary_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>> {
        None
    }
    fn allows_provider(&self, _: &str) -> Option<bool> {
        None
    }
}

#[test]
fn verdicts_from_the_engine_to_the_roster_a_node_s_traced_worker_and_its_verification_reach_the_roster_together()
 {
    run(async {
        let world = boot();
        let run_id = supervisor_node_run_id(Some("task-1"), "chat-1", "node-1");
        let deps = Deps::new(router().0, "unused");
        record_execution_trace(
            &deps,
            &RecordExecutionTraceParams {
                chat_id: None,
                identity_key: "owner".to_owned(),
                assignment: assignment("claude", "worker-1"),
                phase: ExecutionPhase::Executing,
                source: None,
                task: classification(TaskType::Debugging),
                reason: None,
                task_run_id: Some(run_id),
            },
        )
        .unwrap();
        let reviewer = Rc::new(Model {
            name: "OpenAI",
            answers: RefCell::new(vec![r#"{"verdict":"approve"}"#]),
        });
        let verify =
            create_supervisor_node_verifier(Rc::new(Judge(reviewer)), health(), Some(false));
        let context = SupervisorContext {
            envelope: WorkerExecutionEnvelope {
                chat_id: "chat-1".to_owned(),
                channel_type: None,
                conversation_id: None,
                user_id: None,
                task_run_id: Some("task-1".to_owned()),
                assigned_provider: None,
                assigned_model: None,
                attachments: None,
                user_content: None,
                on_usage: None,
                workspace_lease: None,
                workspace_policy: None,
                node_workspaces: None,
                monitor_scope: None,
            },
            signal: None,
            planning_prompt: None,
            goal_tree: None,
            on_goal_decomposed: None,
            on_planning_usage: None,
            report_update: None,
            on_liveness: None,
            run_budget: None,
            node_budget: None,
        };
        let node = NodeResult {
            node_id: "node-1".to_owned(),
            status: NodeStatus::Ok,
            output: "done".into(),
            blocked_reason: None,
            artifacts: Vec::new(),
            tool_results: Vec::new(),
            provider: "claude".to_owned(),
            model: "worker-1".to_owned(),
            cost: 0.0,
            duration: 0.0,
            terminal_key: None,
            infrastructure_fault: None,
        };
        verify(node, context).await.unwrap();

        assert_eq!(records_of("worker-1"), 1.0);
        world.selection.stop();
    });
}

struct Chained(Rc<dyn IAIProvider>);

impl PickedProviders for Chained {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("claude".to_owned()),
            model: Some("reviewer-1".to_owned()),
            selection_mode: None,
        }))
    }
}

impl RoutingProviders for Chained {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
}

impl EngineProviderManager for Chained {}

#[test]
fn verdicts_from_the_engine_to_the_roster_a_shell_review_through_a_chain_leaves_no_chain_key_and_no_roster_verdict()
 {
    run(async {
        let world = boot();
        let (real, profiles) = router();
        let member: Rc<dyn IAIProvider> = Rc::new(Model {
            name: "Claude",
            answers: RefCell::new(vec![
                r#"{"decision":"approve"}"#,
                r#"{"decision":"reject"}"#,
            ]),
        });
        let chain = FallbackChainProvider::new(
            vec![member],
            FallbackChainOptions {
                attempt_meta: vec![ChainAttemptMeta {
                    provider: "claude".to_owned(),
                    model: "reviewer-1".to_owned(),
                    newcomer: None,
                }],
                ..FallbackChainOptions::default()
            },
            &health(),
        )
        .unwrap();
        let deps = Rc::new(
            Deps::new(real.clone(), "run-2")
                .providers(Rc::new(Chained(Rc::new(chain))))
                .classifying(TaskType::Analysis),
        );

        // Approved, then rejected and overridden by the allowlist.
        for command in ["ls", "dotnet test"] {
            let mut input = Object::new();
            input.insert("command", command);
            review_shell_command_with_provider(
                deps.clone(),
                "chat-1".to_owned(),
                command.to_owned(),
                ToolExecutionMode::Background,
                ReviewShellOptions {
                    project_path: Some(world.dir.path()),
                    ..ReviewShellOptions::default()
                },
                input,
            )
            .await
            .unwrap();
        }

        let outcomes: Vec<String> = real
            .get_recent_phase_outcomes(5.0, None)
            .iter()
            .map(|o| {
                format!(
                    "{}/{}/{}",
                    o.provider,
                    o.model.as_deref().unwrap_or_default(),
                    o.status.as_str()
                )
            })
            .collect();
        assert_eq!(
            outcomes,
            [
                "claude/reviewer-1/approved",
                "claude/reviewer-1/blocked",
                "claude/reviewer-1/approved",
            ]
        );
        let traces: Vec<String> = real
            .get_recent_execution_traces(5.0, None)
            .iter()
            .map(|t| format!("{}/{}", t.provider, t.model.as_deref().unwrap_or_default()))
            .collect();
        assert_eq!(traces, ["claude/reviewer-1", "claude/reviewer-1"]);
        assert!(profiles.to_rows().is_empty());
        assert_eq!(records_of("reviewer-1"), 0.0);
        world.selection.stop();
    });
}
