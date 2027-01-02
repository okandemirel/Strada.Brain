//! `executeToolCalls` with the capability registry, against the original
//! (`fixtures/sb-agent/W12-NULL1/capability.ts`).

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use ag2_turns_support::{Chan, Model, options, queued};
use sb_agent::agents::orchestrator::{Orchestrator, WorkerToolMetadata};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{SubstepStatus, WorkspaceEvent};
use sb_contracts::tasks::types::GoalContext;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::control::FakeClock;
use sb_kernel::agent_core::control::capability_bindings::{
    CapabilitySeedSignals, seed_capabilities,
};
use sb_kernel::agent_core::control::capability_guard::CapabilityAdapter;
use sb_kernel::agent_core::control::capability_registry::{
    CapabilityRegistry, DEFAULT_CAPABILITY_CONFIG,
};
use sb_replay::{Outcome, TempDir};
use sb_rt::{BusListener, Handled};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};

type Trace = Rc<RefCell<Vec<Value>>>;

fn step(trace: &Trace, parts: Vec<Value>) {
    trace.borrow_mut().push(Value::Array(parts));
}

struct Probe {
    trace: Trace,
    throws: Option<String>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Probe {
    fn name(&self) -> String {
        "unity_probe".to_owned()
    }
    fn description(&self) -> String {
        "probes".to_owned()
    }
    fn input_schema(&self) -> Object {
        let schema = sb_js::json::parse(r#"{"type":"object","properties":{}}"#).unwrap();
        schema.as_object().unwrap().clone()
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        step(&self.trace, vec!["ran".into()]);
        match &self.throws {
            Some(message) => Err(AppError::new(message.clone())),
            None => Ok(ToolExecutionResult {
                content: "probed".into(),
                ..ToolExecutionResult::default()
            }),
        }
    }
}

impl ITool for Probe {}

struct Revive {
    trace: Trace,
    answer: Value,
}

impl CapabilityAdapter for Revive {
    fn capability_id(&self) -> &str {
        "mcp:strada"
    }
    fn revive(&self) -> sb_rt::Task<Result<bool, AppError>> {
        step(&self.trace, vec!["revive".into()]);
        let answer = self.answer.as_bool();
        sb_rt::start(async move { answer.ok_or_else(|| AppError::new("no bridge")) })
    }
}

/// A result as `JSON.stringify` writes it, with the machine's folder and the kept file masked.
fn written(result: &ToolResult, project: &str) -> Value {
    let mut entries = vec![
        ("toolCallId", result.tool_call_id.clone()),
        ("content", Value::String(result.content.clone())),
    ];
    if let Some(is_error) = result.is_error {
        entries.push(("isError", Value::Bool(is_error)));
    }
    if let Some(metadata) = &result.metadata {
        let kept = metadata.get("archivedFailure").and_then(Value::as_str);
        let kept = kept.unwrap().to_string_lossy();
        assert!(kept.starts_with(&format!("{project}/failures/")), "{kept}");
        entries.push((
            "metadata",
            Value::Object(
                [("archivedFailure", Value::from("<project>/failures/<file>"))]
                    .into_iter()
                    .collect(),
            ),
        ));
    }
    Value::Object(entries.into_iter().collect())
}

async fn play(input: Value) -> Value {
    let trace: Trace = Trace::default();
    let project = TempDir::new().unwrap();
    let registry = Rc::new(CapabilityRegistry::new(
        Rc::new(FakeClock::new(1_800_000_000_000.0)),
        DEFAULT_CAPABILITY_CONFIG,
    ));
    let connected = input.get("connected").and_then(Value::as_bool);
    seed_capabilities(
        &registry,
        CapabilitySeedSignals {
            mcp_connected: connected,
        },
    );
    let failures = input.get("failures").and_then(Value::as_number);
    for _ in 0..failures.unwrap_or(0.0) as usize {
        registry.record_failure("mcp:strada", &JsString::from("gone"));
    }

    let model = Model::new(queued(Vec::new(), None));
    let channel: Rc<Chan> = Rc::default();
    let tool: Rc<dyn ITool> = Rc::new(Probe {
        trace: trace.clone(),
        throws: input
            .get("throws")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy),
    });
    let mut opts = options(&model, vec![tool], &channel, &project.path());
    let mut env = sb_log::runtime_paths::Env::new();
    env.insert(
        "STRADA_TOOL_FAILURE_DIR".to_owned(),
        format!("{}/failures", project.path()),
    );
    opts.env = Some(Rc::new(env));
    opts.tool_metadata_record = vec![(
        "unity_probe".to_owned(),
        WorkerToolMetadata {
            read_only: Some(false),
            requires_bridge: Some(true),
            ..WorkerToolMetadata::default()
        },
    )];
    opts.capability_registry = Some(registry.clone());
    opts.capability_adapters = input.get("revives").map(|answer| {
        let adapter: Rc<dyn CapabilityAdapter> = Rc::new(Revive {
            trace: trace.clone(),
            answer: answer.clone(),
        });
        [("mcp:strada".to_owned(), adapter)].into_iter().collect()
    });
    let orchestrator = Orchestrator::new(opts).unwrap();
    let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
    let seen = trace.clone();
    let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
        if let WorkspaceEvent::MonitorSubstep(event) = event {
            let status = match event.substep.status {
                SubstepStatus::Active => "active",
                SubstepStatus::Done => "done",
                SubstepStatus::Skipped => "skipped",
            };
            step(&seen, vec!["substep".into(), status.into()]);
        }
        Handled::Done(Ok(()))
    });
    bus.on("monitor:substep", &listener);
    orchestrator.set_workspace_bus(bus);

    let mut results = Vec::new();
    let rounds = input.get("rounds").and_then(Value::as_number).unwrap();
    for i in 0..rounds as usize {
        let call = ToolCall {
            id: format!("c{i}").into(),
            name: "unity_probe".into(),
            input: Value::Object(Object::new()),
            provider_metadata: None,
        };
        let options = ToolExecutionOptions {
            mode: Some(ToolExecutionMode::Background),
            task_prompt: Some("probe".into()),
            user_id: Some("user-1".to_owned()),
            goal_context: Some(GoalContext {
                root_id: "root".into(),
                node_id: "node".into(),
            }),
            ..ToolExecutionOptions::default()
        };
        let answered = orchestrator.execute_tool_calls_for_tests("chat-1", vec![call], options);
        for result in sb_rt::start(answered).await.unwrap() {
            results.push(written(&result, &project.path()));
        }
        let state = registry.get_state("mcp:strada").unwrap();
        step(
            &trace,
            vec![
                "state".into(),
                state.status.as_str().into(),
                state.consecutive_failures.into(),
            ],
        );
    }
    let trace = Value::Array(trace.borrow().clone());
    Value::Object(
        [("trace", trace), ("results", Value::Array(results))]
            .into_iter()
            .collect(),
    )
}

#[test]
fn the_capability_registry_is_consulted_as_in_the_original() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/capability.json");
    let cases = sb_replay::load(&fixture).unwrap();
    assert_eq!(cases.len(), 8);
    for case in &cases {
        let input = case.input.clone();
        let got = ag2_turns_support::run(play(input));
        let Outcome::Ok(wanted) = &case.expect else {
            panic!("{}: the original threw", case.name);
        };
        assert_eq!(&got, wanted, "{}", case.name);
    }
}
