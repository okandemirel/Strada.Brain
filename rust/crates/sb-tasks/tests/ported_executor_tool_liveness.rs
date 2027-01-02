//! `src/tasks/tool-liveness.test.ts`: running a tool re-arms the task's inactivity watchdog.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use executor_fakes::{NoOrchestrator, health, virtual_run, with, without_manager};
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolCall, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::{TaskProgressKind, TaskProgressUpdate};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_js::json::Object;
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_rt::AbortController;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

struct Providers;

impl PickedProviders for Providers {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("mock".to_owned()),
            model: Some("default".to_owned()),
            selection_mode: None,
        }))
    }
}

impl RoutingProviders for Providers {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(Rc::new(Silent))
    }
}

impl EngineProviderManager for Providers {}

/// A provider whose `chat` a single tool call never reaches.
struct Silent;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Silent {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: false,
            structured_streaming: false,
            tool_calling: true,
            vision: false,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("no chat"))
    }
}

struct Cli;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Cli {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Channel for Cli {}

struct Probe {
    ok: bool,
    ran: Rc<Cell<bool>>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Probe {
    fn name(&self) -> String {
        "probe_tool".to_owned()
    }
    fn description(&self) -> String {
        "test".to_owned()
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", "object");
        schema.insert("properties", Object::new());
        schema
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        self.ran.set(true);
        Ok(ToolExecutionResult {
            content: if self.ok { "done" } else { "Error: boom" }.into(),
            is_error: Some(!self.ok),
            metadata: None,
        })
    }
}

impl ITool for Probe {}

fn make_orchestrator(tools: Vec<Rc<dyn ITool>>) -> Rc<Orchestrator> {
    let channel = Rc::new(Cli);
    let mut options = OrchestratorOptions::new(
        Rc::new(Providers),
        tools,
        channel,
        "/tmp/test-project".to_owned(),
        health(),
    );
    options.read_only = false;
    options.require_confirmation = false;
    // The failing probe's record does not go into the home of whoever runs the test.
    options.env = Some(Rc::new(sb_log::runtime_paths::Env::from(
        sb_replay::tool_failure_env(),
    )));
    Orchestrator::new(options).unwrap()
}

/// Runs one tool through the orchestrator's real tool-execution path; the pings it gave.
async fn pings_of_one_tool(ok: bool) -> u32 {
    let ran = Rc::new(Cell::new(false));
    let orchestrator = make_orchestrator(vec![Rc::new(Probe {
        ok,
        ran: ran.clone(),
    })]);
    let pings = Rc::new(Cell::new(0));
    let counted = pings.clone();
    orchestrator.set_liveness_callback(Rc::new(move || counted.set(counted.get() + 1)));

    let call = ToolCall {
        id: "call-1".into(),
        name: "probe_tool".to_owned(),
        input: sb_js::json::Value::Object(Object::new()),
        provider_metadata: None,
    };
    orchestrator
        .execute_tool_calls_for_tests("test-chat", vec![call], ToolExecutionOptions::default())
        .await
        .unwrap();
    assert!(ran.get(), "the probe tool never ran");
    pings.get()
}

#[test]
fn exposes_a_liveness_setter_on_the_orchestrator_contract() {
    virtual_run(async {
        let orchestrator = make_orchestrator(Vec::new());
        // The method is there to be taken; a call stores the callback.
        let setter: fn(&Orchestrator, Rc<dyn Fn()>) = Orchestrator::set_liveness_callback;
        setter(&orchestrator, Rc::new(|| {}));
    });
}

#[test]
fn fires_the_callback_when_a_tool_actually_runs() {
    virtual_run(async {
        assert!(
            pings_of_one_tool(true).await > 0,
            "a tool ran and the watchdog was told nothing"
        );
    });
}

#[test]
fn fires_even_when_the_tool_fails() {
    virtual_run(async {
        assert!(pings_of_one_tool(false).await > 0);
    });
}

#[derive(Default)]
struct Registering(RefCell<Option<Rc<dyn Fn()>>>);

impl IOrchestrator for Registering {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Ok(Rc::new(()))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Ok(Rc::new(()))
    }
    fn set_liveness_callback(&self, callback: Rc<dyn Fn()>) {
        *self.0.borrow_mut() = Some(callback);
    }
}

#[test]
fn the_executor_registers_a_heartbeat_that_re_arms_the_window_without_reaching_the_user() {
    virtual_run(async {
        // With no task manager `executeTask` registers liveness and returns.
        let orchestrator = Rc::new(Registering::default());
        let executor = without_manager();
        let updates: Rc<RefCell<Vec<TaskProgressUpdate>>> = Rc::default();
        let heard = updates.clone();
        // The task carries the orchestrator, which `executeTask` takes before the executor's own.
        let task = with("t1", |t| {
            t.prompt = "build a thing".into();
            t.orchestrator = Some(orchestrator.clone());
        });
        executor
            .execute_task_for_tests(
                task,
                AbortController::new().signal().clone(),
                Rc::new(move |u| heard.borrow_mut().push(u)),
            )
            .await
            .unwrap();

        let registered = orchestrator.0.borrow().clone();
        assert!(
            registered.is_some(),
            "executeTask never registered a liveness callback"
        );
        registered.unwrap()();

        // The executor filters the heartbeat before the channel.
        let updates = updates.borrow();
        assert_eq!(updates.len(), 1);
        assert!(matches!(
            &updates[0],
            TaskProgressUpdate::Signal(s) if s.kind == TaskProgressKind::Heartbeat
        ));
    });
}

#[test]
fn tolerates_an_orchestrator_that_predates_the_hook() {
    virtual_run(async {
        // The contract's method has a body of its own: a host without it is fine.
        NoOrchestrator.set_liveness_callback(Rc::new(|| {}));
    });
}
