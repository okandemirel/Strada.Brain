//! `agents/multi/delegation/delegation-learning-wiring.test.ts`: a delegated run feeds learning and
//! uses learned instincts, as a chat turn does. The real manager, orchestrator, runner, event bus,
//! learning store and pipeline; the model is scripted.
//!
//! The retriever is the real one over one seeded instinct, where the original stands in a
//! recording one. The four tripwire cases read `core/bootstrap.ts`, which is not ported.
#![allow(clippy::unwrap_used)]

mod delt1_runs;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use delt1_runs::learning::{seed, storage};
use delt1_runs::{
    Model, Rig, Say, Setup, Tool, answer, background_run, delegate, read_only, root_orchestrator,
    run,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::{LearningEvent, ToolResultEvent};
use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, InstinctType};
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, Delegator, create_delegation_tools,
};
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::{MetricsFilter, TaskType};
use sb_rt::{Bus, BusListener, Handled};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};

const INSTINCT_ID: &str = "inst-anemometer-calibration";
const INSIGHT: &str =
    "Calibrate an anemometer against the reference mast before trusting its reading.";
const OTHER_INSIGHT: &str = "Post every invoice adjustment before closing the quarter.";
const TASK: &str = "Check the north anemometer reading";
const PROJECT: &str = "weather-station";

/// The delegate reads the station once, then answers. A run offered a `delegate_` tool is the
/// parent: it plans first, delegates once and answers.
struct Case {
    rig: Rig,
    model: Rc<Model>,
    tool_ran: Rc<Cell<bool>>,
    parent_planned: Rc<Cell<bool>>,
    parent_delegated: Rc<Cell<bool>>,
    learning: LearningStorage,
    bus: Bus<LearningEvent>,
}

impl Case {
    fn new() -> Self {
        let rig = Rig::new(PROJECT);
        let tool_ran = Rc::new(Cell::new(false));
        let parent_planned = Rc::new(Cell::new(false));
        let parent_delegated = Rc::new(Cell::new(false));
        let (ran, planned, delegated) = (
            tool_ran.clone(),
            parent_planned.clone(),
            parent_delegated.clone(),
        );
        let model = Model::new(move |call, _| {
            if call.offers("delegate_code_review") {
                if call.planning() {
                    planned.set(true);
                    return Say::Text("1. Delegate the north anemometer check to a reviewer.");
                }
                if delegated.replace(true) {
                    return Say::Text("The reviewer read 12 knots.");
                }
                return Say::Tool(
                    "delegate_code_review",
                    r#"{"task":"Check the north anemometer reading"}"#.to_owned(),
                );
            }
            if ran.get() {
                Say::Text("The north anemometer reads 12 knots.")
            } else {
                Say::Tool("anemometer_read", r#"{"station":"north"}"#.to_owned())
            }
        });
        let learning = storage(&rig);
        seed(
            &learning,
            INSTINCT_ID,
            InstinctType::UserTeaching,
            TASK,
            INSIGHT,
            None,
        );
        Case {
            rig,
            model,
            tool_ran,
            parent_planned,
            parent_delegated,
            learning,
            bus: Bus::new(|_| {}, delt1_runs::now),
        }
    }

    /// Bootstrap's shared deps with the learning side real and every other hook off.
    fn shared(&self) -> SharedOrchestratorDeps {
        let mut shared = delt1_runs::hooks_off();
        shared.event_emitter = Some(Rc::new(self.bus.clone()));
        shared.instinct_retriever = Some(Rc::new(InstinctRetriever::new(
            PatternMatcher::new(self.learning.clone(), PatternMatcherOptions::default()),
            InstinctRetrieverOptions::default(),
        )));
        shared
    }

    /// A read-only tool the delegate is handed with the parent's tools.
    fn anemometer(&self) -> Rc<dyn ITool> {
        let ran = self.tool_ran.clone();
        Tool::new(
            "anemometer_read",
            "Read a weather station's anemometer.",
            r#"{"type":"object","properties":{"station":{"type":"string"}}}"#,
            move |_, _| {
                ran.set(true);
                answer("north: 12 knots".to_owned())
            },
        )
    }

    fn setup(&self, shared: SharedOrchestratorDeps) -> Setup {
        let mut setup = self.rig.setup(PROJECT, &self.model);
        setup.parent_tools = vec![self.anemometer()];
        setup.metadata = Rc::new(RefCell::new(read_only(&["anemometer_read"])));
        setup.shared = shared;
        setup
    }
}

#[test]
fn turns_a_delegated_tool_call_into_a_learning_observation_tagged_with_the_instinct_the_run_retrieved()
 {
    run(async || {
        let case = Case::new();
        // As bootstrap's learning init subscribes the pipeline (serially there, awaited here).
        let pipeline = LearningPipeline::new(
            case.learning.clone(),
            DEFAULT_LEARNING_CONFIG.clone(),
            None,
            None,
            None,
        )
        .unwrap();
        let results: Rc<RefCell<Vec<ToolResultEvent>>> = Rc::default();
        let handled = Rc::new(RefCell::new(Vec::new()));
        let listener: BusListener<LearningEvent> = {
            let (results, handled) = (results.clone(), handled.clone());
            Rc::new(move |event| {
                if let LearningEvent::ToolResult(event) = event {
                    results.borrow_mut().push(event.clone());
                    handled.borrow_mut().push(sb_rt::start({
                        let done = pipeline.handle_tool_result(event.clone());
                        async move { done.await.map_err(|e| e.to_string()) }
                    }));
                }
                Handled::Done(Ok(()))
            })
        };
        case.bus.on("tool:result", &listener);
        let manager = case.rig.manager(case.setup(case.shared()));

        delegate(&manager, TASK).await.unwrap();
        for task in handled.take() {
            task.await.unwrap();
        }

        assert!(case.tool_ran.get(), "the delegate never ran its tool");
        // The delegated tool call reached the bus, scoped to the delegate's run, carrying the
        // instinct its setup retrieved (what run credit is keyed on).
        let results = results.borrow();
        let delegated: Vec<&ToolResultEvent> = results
            .iter()
            .filter(|event| event.tool_name == "anemometer_read")
            .collect();
        assert_eq!(delegated.len(), 1);
        assert!(delegated[0].success);
        assert_eq!(
            delegated[0].applied_instinct_ids,
            Some(vec![INSTINCT_ID.to_owned()])
        );
        assert!(delegated[0].session_id.starts_with("delegation-"));
        // The real pipeline stored it as an observation.
        case.learning.flush().unwrap();
        let (db, handle) = case.learning.get_database().unwrap();
        let observations: Vec<(String, String, String)> = db
            .with(&handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT session_id, tool_name, type FROM observations",
                    &[],
                )
            })
            .unwrap()
            .into_iter()
            .map(|row| {
                let text = |key: &str| row.get(key).unwrap().as_str().unwrap().to_string_lossy();
                (text("session_id"), text("tool_name"), text("type"))
            })
            .collect();
        assert_eq!(
            observations,
            [(
                delegated[0].session_id.clone(),
                "anemometer_read".to_owned(),
                "success".to_owned()
            )]
        );
    });
}

#[test]
fn counts_the_delegated_tool_call_and_its_tokens_in_the_dashboard_counters_the_root_reports() {
    run(async || {
        let case = Case::new();
        let metrics = Rc::new(MetricsCollector::new());
        let mut shared = case.shared();
        shared.metrics = Some(metrics.clone());
        let manager = case.rig.manager(case.setup(shared));

        delegate(&manager, TASK).await.unwrap();

        assert!(case.tool_ran.get(), "the delegate never ran its tool");
        let snapshot = metrics.get_snapshot(None);
        assert_eq!(
            sb_js::json::stringify(&sb_js::json::Value::Object(snapshot.tool_call_counts)).unwrap(),
            r#"{"anemometer_read":1}"#
        );
        assert!(snapshot.total_tokens.input > 0.0);
    });
}

#[test]
fn spends_the_delegated_tokens_from_the_roots_daily_quota_the_delegate_finishes_the_users_next_message_is_refused()
 {
    run(async || {
        let case = Case::new();
        // RATE_LIMIT_TOKENS_PER_DAY=15: the scripted delegate reports 10 tokens a call over two.
        let limiter = Rc::new(
            RateLimiter::new(
                RateLimitOptions {
                    tokens_per_day: Some(15.0),
                    ..RateLimitOptions::default()
                },
                None,
            )
            .unwrap(),
        );
        let mut shared = case.shared();
        shared.rate_limiter = Some(limiter.clone());
        let manager = case.rig.manager(case.setup(shared));
        assert!(limiter.check_message_rate("owner").unwrap().allowed);

        delegate(&manager, TASK).await.unwrap();

        // The limiter gates messages, never a run in flight: the delegate still did its work.
        assert!(case.tool_ran.get(), "the delegate never ran its tool");
        assert_eq!(limiter.get_snapshot().tokens_today, 20.0);
        let next = limiter.check_message_rate("owner").unwrap();
        assert!(!next.allowed);
        assert!(next.reason.unwrap().contains("Daily token quota exceeded"));
    });
}

/// A metrics store as bootstrap's knowledge stage opens one.
fn metrics_store(case: &Case) -> Rc<MetricsStorage> {
    let storage = Rc::new(MetricsStorage::new(
        case.rig.db.clone(),
        case.rig.path("metrics.db"),
    ));
    storage.initialize().unwrap();
    storage
}

fn all_rows(storage: &MetricsStorage) -> Vec<sb_records::metrics::metrics_types::TaskMetric> {
    storage.get_task_metrics(&MetricsFilter::default()).unwrap()
}

#[test]
fn records_the_delegated_runs_task_metric_as_a_subtask_of_the_run_that_delegated_it() {
    run(async || {
        let case = Case::new();
        let storage = metrics_store(&case);
        let mut shared = case.shared();
        shared.metrics_recorder = Some(Rc::new(MetricsRecorder::new(storage.clone())));
        let manager: Rc<dyn Delegator> = case.rig.manager(case.setup(shared.clone()));
        // A root-shaped orchestrator over the same shared deps, running one turn that delegates.
        let tools: Vec<Rc<dyn ITool>> = create_delegation_tools(
            &delt1_runs::types("code_review", 10.0),
            &manager,
            &DelegationParent::Id("parent-001".to_owned()),
            0.0,
            2.0,
        )
        .into_iter()
        .map(|tool| tool as Rc<dyn ITool>)
        .collect();
        let parent = root_orchestrator(
            &case.model,
            &case.rig.path(PROJECT),
            tools,
            Default::default(),
            &shared,
        );
        background_run(
            parent,
            "Have a reviewer check the north anemometer.",
            "parent-chat",
            "user-1",
        )
        .await;

        assert!(case.parent_planned.get(), "the parent run never planned");
        assert!(
            case.parent_delegated.get(),
            "the parent never called the delegate tool"
        );
        assert!(case.tool_ran.get(), "the delegate never ran its tool");
        let rows = all_rows(&storage);
        let parents: Vec<_> = rows
            .iter()
            .filter(|row| row.session_id == "parent-chat")
            .collect();
        assert_eq!(parents.len(), 1);
        assert_eq!(parents[0].task_type, TaskType::Background);
        assert_eq!(parents[0].parent_task_id, None);
        // The one delegation of the executing turn is the only sub-agent this run starts.
        let delegated: Vec<_> = rows
            .iter()
            .filter(|row| row.session_id.starts_with("delegation-"))
            .collect();
        assert_eq!(delegated.len(), 1);
        assert_eq!(delegated[0].task_type, TaskType::Subtask);
        assert_eq!(delegated[0].parent_task_id, Some(parents[0].id.clone()));
        assert_eq!(rows.len(), 2);
        // The parent task is counted once; its subtask is counted apart.
        let total = |task_type| {
            storage
                .get_aggregation(&MetricsFilter {
                    task_type,
                    ..MetricsFilter::default()
                })
                .unwrap()
                .total_tasks
        };
        assert_eq!(total(None), 1.0);
        assert_eq!(total(Some(TaskType::Subtask)), 1.0);
    });
}

#[test]
fn writes_no_task_metric_for_a_delegation_that_no_run_asked_for_rather_than_a_background_row() {
    run(async || {
        let case = Case::new();
        let storage = metrics_store(&case);
        let mut shared = case.shared();
        shared.metrics_recorder = Some(Rc::new(MetricsRecorder::new(storage.clone())));
        let manager = case.rig.manager(case.setup(shared));

        delegate(&manager, TASK).await.unwrap();

        assert!(case.tool_ran.get(), "the delegate never ran its tool");
        assert_eq!(all_rows(&storage), []);
    });
}

#[test]
fn asks_the_shared_instinct_retriever_for_the_delegated_task_and_puts_its_insight_in_the_delegates_prompt()
 {
    run(async || {
        let case = Case::new();
        // What another task asks for: a retrieval for the delegated one leaves it out.
        seed(
            &case.learning,
            "inst-invoice",
            InstinctType::UserTeaching,
            "Reconcile the quarterly invoice ledger",
            OTHER_INSIGHT,
            None,
        );
        let manager = case.rig.manager(case.setup(case.shared()));

        delegate(&manager, TASK).await.unwrap();

        let systems = case.model.systems();
        assert!(!systems.is_empty());
        assert!(
            systems.iter().all(|prompt| prompt.contains(INSIGHT)),
            "every delegate call carries the learned insight"
        );
        assert!(systems.iter().all(|prompt| !prompt.contains(OTHER_INSIGHT)));
    });
}
