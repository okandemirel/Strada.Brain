//! `agent-core/runner/v2-agent-runner.integration.test.ts`, LRN-20b and r12 #9: what a run's
//! prologue tells the learning pipeline. The real orchestrator, runner, retriever, learning
//! store and pipeline; the model is scripted.
#![allow(clippy::unwrap_used)]

mod delt1_runs;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use delt1_runs::learning::{seed, storage};
use delt1_runs::{Model, Rig, Say, Tool, answer, js, root_orchestrator, run};
use sb_agent::agents::orchestrator::{EngineShell, Orchestrator};
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::{LearningEvent, ToolResultEvent};
use sb_contracts::learning::types::{DEFAULT_LEARNING_CONFIG, InstinctType};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::storage::learning_storage::CreditFilter;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_rt::{AbortSignal, Bus, BusListener, Handled, date_now, sleep, start};

const INSTINCT_ID: &str = "instinct_prologue_shown";
const PROMPT: &str = "Check the north anemometer reading";
const PROJECT: &str = "weather-station";

struct Quiet {
    mode: RunnerMode,
    signal: AbortSignal,
}

impl IOStrategy for Quiet {
    fn mode(&self) -> RunnerMode {
        self.mode
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _: &sb_js::JsString, _: &AgentState) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.signal.clone()
    }
}

struct Case {
    rig: Rig,
    learning: LearningStorage,
    pipeline: Rc<LearningPipeline>,
    bus: Bus<LearningEvent>,
    events: Rc<RefCell<Vec<ToolResultEvent>>>,
    /// When the model was first asked: the prompt holds the guidance by then.
    asked_at: Rc<Cell<f64>>,
    model: Rc<Model>,
    _listener: BusListener<LearningEvent>,
}

impl Case {
    fn new() -> Self {
        let rig = Rig::new(PROJECT);
        let learning = storage(&rig);
        seed(
            &learning,
            INSTINCT_ID,
            InstinctType::UserTeaching,
            PROMPT,
            "Calibrate against the reference mast first.",
            None,
        );
        let pipeline = Rc::new(
            LearningPipeline::new(
                learning.clone(),
                DEFAULT_LEARNING_CONFIG.clone(),
                None,
                None,
                None,
            )
            .unwrap(),
        );
        let bus: Bus<LearningEvent> = Bus::new(|_| {}, delt1_runs::now);
        let events: Rc<RefCell<Vec<ToolResultEvent>>> = Rc::default();
        let seen = events.clone();
        let listener: BusListener<LearningEvent> = Rc::new(move |event| {
            if let LearningEvent::ToolResult(event) = event {
                seen.borrow_mut().push(event.clone());
            }
            Handled::Done(Ok(()))
        });
        bus.on("tool:result", &listener);
        let asked_at = Rc::new(Cell::new(0.0));
        let first = asked_at.clone();
        let model = Model::new(move |call, made| {
            if made == 0 {
                first.set(date_now());
            }
            if call.called_a_tool() {
                Say::Text("The north anemometer reads 12 knots.")
            } else if call.planning() {
                Say::Text("1. Edit the station file.")
            } else {
                Say::Tool("edit_file", r#"{"path":"a.cs"}"#.to_owned())
            }
        });
        Case {
            rig,
            learning,
            pipeline,
            bus,
            events,
            asked_at,
            model,
            _listener: listener,
        }
    }

    fn orchestrator(&self) -> Rc<Orchestrator> {
        let mut shared: SharedOrchestratorDeps = delt1_runs::hooks_off();
        shared.event_emitter = Some(Rc::new(self.bus.clone()));
        shared.learning_pipeline = Some(self.pipeline.clone());
        shared.instinct_retriever = Some(Rc::new(InstinctRetriever::new(
            PatternMatcher::new(self.learning.clone(), PatternMatcherOptions::default()),
            InstinctRetrieverOptions::default(),
        )));
        let edit: Rc<dyn ITool> = Tool::new(
            "edit_file",
            "Edit a file.",
            r#"{"type":"object","properties":{"path":{"type":"string"}}}"#,
            |_, _| answer("edited".to_owned()),
        );
        root_orchestrator(
            &self.model,
            &self.rig.path(PROJECT),
            vec![edit],
            Default::default(),
            &shared,
        )
    }

    async fn run(&self, mode: RunnerMode, task_run_id: Option<&str>) {
        let orchestrator = self.orchestrator();
        let shell = EngineShell(orchestrator.clone());
        let runner =
            sb_engine::agent_core::runner::runner_factory::select_agent_runner(&shell, mode)
                .unwrap();
        let request = AgentRunRequest {
            prompt: js(PROMPT),
            chat_id: "chat-1".to_owned(),
            channel_type: "cli".to_owned(),
            conversation_id: None,
            user_id: Some("u-1".to_owned()),
            instinct_owner: None,
            task_run_id: task_run_id.map(str::to_owned),
            attachments: None,
            user_content: None,
            assigned_provider: None,
            assigned_model: None,
            parent_metric_id: None,
            workspace_lease: None,
            workspace_lease_retained: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_context: None,
            monitor_scope: None,
            worker_mode: None,
            on_usage: None,
            interactive_session: None,
            max_epochs: Some(1.0),
            parent_clock_view: None,
            child_budget: None,
        };
        let signal = sb_rt::AbortController::new().signal().clone();
        start(runner.run(request, Rc::new(Quiet { mode, signal })))
            .await
            .unwrap();
        orchestrator.dispose().await;
    }

    fn edits(&self) -> Vec<ToolResultEvent> {
        self.events
            .borrow()
            .iter()
            .filter(|e| e.tool_name == "edit_file")
            .cloned()
            .collect()
    }
}

#[test]
fn a_background_run_stages_its_final_response_with_the_runs_instincts_run_id_and_requester() {
    run(async || {
        let case = Case::new();

        case.run(RunnerMode::Background, Some("task-42")).await;

        assert!(!case.edits().is_empty(), "the run ran no tool");
        let staged = case
            .pipeline
            .get_response_attributions()
            .take_for_run("task-42")
            .expect("the background run staged no final response");
        assert_eq!(staged.attribution.instinct_ids, [INSTINCT_ID]);
        assert_eq!(staged.attribution.run_id.as_deref(), Some("task-42"));
        assert_eq!(staged.attribution.requester_user_id.as_deref(), Some("u-1"));
    });
}

#[test]
fn the_exposure_is_dated_from_the_prologues_prompt_not_from_the_tool_event_or_its_processing() {
    run(async || {
        let case = Case::new();
        // The run's terminal settlement rides behind the run's own tool events, so it is kept
        // here and run after them.
        let deferred = Rc::new(RefCell::new(Vec::new()));
        let kept = deferred.clone();
        case.pipeline
            .set_settlement_barrier(Rc::new(move |task, _| {
                kept.borrow_mut().push(task);
                Ok(Some(true))
            }));
        let began_at = date_now();

        case.run(RunnerMode::Worker, None).await;

        let mut edits = case.edits();
        assert!(!edits.is_empty(), "the run ran no tool");
        let shown_by = case.asked_at.get();
        assert!(shown_by >= began_at, "the model was never asked");
        // The queue hop, made visible.
        sleep(40.0).await;
        let processed_at = date_now();
        for event in &mut edits {
            event.timestamp = processed_at + 60_000.0;
            let handled = case.pipeline.handle_tool_result(event.clone());
            start(async move { handled.await.map_err(|e| e.to_string()) })
                .await
                .unwrap();
        }
        for settle in deferred.take() {
            settle().unwrap();
        }
        sleep(10.0).await;

        let rows = case
            .learning
            .get_instinct_credits(&CreditFilter {
                instinct_id: Some(INSTINCT_ID.to_owned()),
                ..CreditFilter::default()
            })
            .unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        let exposed_at = rows[0].exposed_at.expect("no exposure was recorded");
        assert!(exposed_at >= began_at, "{exposed_at} < {began_at}");
        assert!(
            exposed_at <= shown_by,
            "the exposure was dated after the prompt was sent: {exposed_at} > {shown_by}"
        );
        assert!(rows[0].timestamp >= processed_at);
    });
}
