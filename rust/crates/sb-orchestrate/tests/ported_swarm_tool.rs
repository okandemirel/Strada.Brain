//! `agents/multi/delegation/swarm-tool.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationResult, DelegationResultMetadata, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerRunStatus};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value, parse};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, Delegator, is_root_delegation_parent_id, root_delegation_parent_id,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::{SwarmTool, create_swarm_tool};
use sb_rt::{AbortController, AbortReason, sleep};

type Answer = LocalFuture<'static, Result<DelegationResult, AppError>>;

/// A `delegate` mock: keeps every request and answers as the case says.
struct Mock {
    calls: RefCell<Vec<DelegationRequest>>,
    answer: Box<dyn Fn(DelegationRequest) -> Answer>,
}

impl Delegator for Mock {
    fn delegate(self: Rc<Self>, request: DelegationRequest) -> Answer {
        self.calls.borrow_mut().push(request.clone());
        (self.answer)(request)
    }
}

fn mock<F, Fut>(answer: F) -> Rc<Mock>
where
    F: Fn(DelegationRequest) -> Fut + 'static,
    Fut: Future<Output = Result<DelegationResult, AppError>> + 'static,
{
    Rc::new(Mock {
        calls: RefCell::default(),
        answer: Box::new(move |request| Box::pin(answer(request))),
    })
}

fn always_ok() -> Rc<Mock> {
    mock(|_| async { Ok(delegation_result("ok", WorkerRunStatus::Completed)) })
}

/// The shape `DelegationManager.delegate()` resolves with.
fn delegation_result(content: &str, status: WorkerRunStatus) -> DelegationResult {
    DelegationResult {
        content: content.into(),
        worker_result: Some(WorkerRunResult {
            status,
            final_summary: content.into(),
            visible_response: content.into(),
            provider: "mock-provider".to_owned(),
            model: None,
            catalog_version: "mock:mock".to_owned(),
            assignment_version: 0.0,
            workspace_id: None,
            touched_files: Vec::new(),
            tool_trace: Vec::new(),
            verification_results: Vec::new(),
            review_findings: Vec::new(),
            artifacts: Vec::new(),
            reason: None,
        }),
        metadata: DelegationResultMetadata {
            model: "mock".to_owned(),
            tier: ModelTier::Cheap,
            cost_usd: 0.0,
            duration_ms: 1.0,
            tools_used: Vec::new(),
            escalated: false,
            escalated_from: None,
            commit: None,
        },
    }
}

fn types() -> Vec<DelegationTypeConfig> {
    ["implement", "review"]
        .iter()
        .map(|name| DelegationTypeConfig {
            name: (*name).to_owned(),
            tier: ModelTier::Cheap,
            timeout_ms: 60_000.0,
            max_iterations: 10.0,
            system_prompt: None,
        })
        .collect()
}

fn agent(id: &str) -> DelegationParent {
    DelegationParent::Id(id.to_owned())
}

/// `new SwarmTool(TYPES, manager, "agent-1", 1, width)`; the original's default width is 3.
fn swarm(manager: &Rc<Mock>, width: f64) -> SwarmTool {
    SwarmTool::new(types(), manager.clone(), agent("agent-1"), 1.0, width)
}

fn input(json: &str) -> Object {
    parse(json).unwrap().as_object().unwrap().clone()
}

fn tasks(entries: &[String]) -> Object {
    input(&format!(r#"{{"tasks":[{}]}}"#, entries.join(",")))
}

fn named(names: &[&str]) -> Object {
    let entries: Vec<String> = names
        .iter()
        .map(|n| format!(r#"{{"task":"{n}"}}"#))
        .collect();
    tasks(&entries)
}

fn run(tool: SwarmTool, input: Object, context: ToolContext) -> ToolExecutionResult {
    let out: Rc<RefCell<Option<ToolExecutionResult>>> = Rc::default();
    let kept = out.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let result = tool.execute(input, context).await.unwrap();
        *kept.borrow_mut() = Some(result);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

fn content(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

#[derive(Default)]
struct Gauge {
    in_flight: Cell<usize>,
    peak: Cell<usize>,
}

impl Gauge {
    fn enter(&self) {
        self.in_flight.set(self.in_flight.get() + 1);
        self.peak.set(self.peak.get().max(self.in_flight.get()));
    }

    fn leave(&self) {
        self.in_flight.set(self.in_flight.get() - 1);
    }
}

// describe: SwarmTool

#[test]
fn runs_independent_subtasks_concurrently_not_one_after_another() {
    let gauge: Rc<Gauge> = Rc::default();
    let seen = gauge.clone();
    let delegate = mock(move |_| {
        let gauge = seen.clone();
        async move {
            gauge.enter();
            sleep(20.0).await;
            gauge.leave();
            Ok(delegation_result("done", WorkerRunStatus::Completed))
        }
    });

    let result = run(
        swarm(&delegate, 3.0),
        named(&["A", "B", "C"]),
        ToolContext::default(),
    );

    assert_eq!(delegate.calls.borrow().len(), 3);
    assert!(gauge.peak.get() > 1);
    assert!(content(&result).contains("Swarm of 3 sub-agents"));
}

#[test]
fn renders_every_sub_agents_returned_content_the_real_delegation_result_shape() {
    let delegate = mock(|req| async move {
        let text = format!(
            "Audit of {}: 2 findings, both fixed.",
            req.task.to_string_lossy()
        );
        Ok(delegation_result(&text, WorkerRunStatus::Completed))
    });

    let result = run(
        swarm(&delegate, 3.0),
        named(&["module A", "module B"]),
        ToolContext::default(),
    );

    let text = content(&result);
    assert!(text.contains("Audit of module A: 2 findings, both fixed."));
    assert!(text.contains("Audit of module B: 2 findings, both fixed."));
    assert!(!text.contains("(no output)"));
    assert!(!result.is_error.unwrap_or(false));
}

#[test]
fn reports_per_task_failures_instead_of_losing_the_whole_batch() {
    let delegate = mock(|req| async move {
        if req.task.to_string_lossy().starts_with("bad") {
            return Err(AppError::new("compile error"));
        }
        Ok(delegation_result("ok", WorkerRunStatus::Completed))
    });

    let result = run(
        swarm(&delegate, 3.0),
        named(&["good one", "bad one"]),
        ToolContext::default(),
    );

    let text = content(&result);
    assert!(text.contains("FAILED: Error: compile error"));
    assert!(text.contains("1 of 2 subtasks failed"));
    assert!(!result.is_error.unwrap_or(false));
}

#[test]
fn does_not_read_a_blocked_worker_as_a_finished_subtask() {
    let delegate = mock(|req| async move {
        Ok(if req.task.to_string_lossy() == "stuck" {
            delegation_result("Need a different diagnosis path", WorkerRunStatus::Blocked)
        } else {
            delegation_result("ok", WorkerRunStatus::Completed)
        })
    });

    let result = run(
        swarm(&delegate, 3.0),
        named(&["fine", "stuck"]),
        ToolContext::default(),
    );

    let text = content(&result);
    assert!(text.contains("BLOCKED: Need a different diagnosis path"));
    assert!(text.contains("1 of 2 subtasks failed"));
}

#[test]
fn queues_past_the_concurrency_limit_instead_of_dropping_tasks_as_failures() {
    let gauge: Rc<Gauge> = Rc::default();
    let seen = gauge.clone();
    let delegate = mock(move |_| {
        let gauge = seen.clone();
        async move {
            gauge.enter();
            if gauge.in_flight.get() > 2 {
                return Err(AppError::new("Max concurrent delegations (2) exceeded"));
            }
            sleep(10.0).await;
            gauge.leave();
            Ok(delegation_result("ok", WorkerRunStatus::Completed))
        }
    });

    let result = run(
        swarm(&delegate, 2.0),
        named(&["A", "B", "C", "D", "E"]),
        ToolContext::default(),
    );

    assert_eq!(delegate.calls.borrow().len(), 5);
    assert!(gauge.peak.get() <= 2);
    assert!(!content(&result).contains("exceeded"));
}

#[test]
fn passes_the_callers_tool_context_so_sub_agents_inherit_authorized_paths() {
    let delegate = always_ok();
    let context = ToolContext {
        user_authorized_paths: Some(vec!["/tmp/allowed".to_owned()]),
        ..ToolContext::default()
    };

    run(swarm(&delegate, 4.0), named(&["A", "B"]), context.clone());

    assert!(
        delegate
            .calls
            .borrow()
            .iter()
            .any(|req| req.tool_context.user_authorized_paths == context.user_authorized_paths)
    );
}

fn numbered(count: usize) -> Vec<String> {
    (0..count)
        .map(|i| format!(r#"{{"task":"T{i}"}}"#))
        .collect()
}

#[test]
fn says_so_when_it_drops_tasks_beyond_the_limit() {
    let delegate = always_ok();

    let result = run(
        swarm(&delegate, 4.0),
        tasks(&numbered(15)),
        ToolContext::default(),
    );

    assert_eq!(delegate.calls.borrow().len(), 12);
    assert!(content(&result).contains("3 task(s) beyond the limit"));
}

#[test]
fn names_malformed_entries_it_did_not_run_instead_of_shrinking_the_swarm_silently() {
    let delegate = always_ok();

    let result = run(
        swarm(&delegate, 4.0),
        input(
            r#"{"tasks":[{"task":"A"},{"description":"audit the input module"},{"task":"   "},{"task":"B"},{"task":"C"}]}"#,
        ),
        ToolContext::default(),
    );

    assert_eq!(delegate.calls.borrow().len(), 3);
    let text = content(&result);
    assert!(text.contains("Swarm of 3 sub-agents"));
    assert!(text.contains("2 of 5 submitted entries were NOT run"));
    assert!(text.contains("no usable `task` string"));
}

#[test]
fn still_reports_the_over_limit_drop_when_malformed_entries_hide_it() {
    let delegate = always_ok();
    let mut many = numbered(12);
    many.extend([r#"{"task":""}"#, r#"{"nope":1}"#, r#"{"task":42}"#].map(str::to_owned));

    let result = run(swarm(&delegate, 4.0), tasks(&many), ToolContext::default());

    assert_eq!(delegate.calls.borrow().len(), 12);
    assert!(content(&result).contains("3 of 15 submitted entries were NOT run"));
}

#[test]
fn refuses_a_misspelled_type_for_that_member_instead_of_running_it_as_the_first_type() {
    let delegate = always_ok();

    let result = run(
        swarm(&delegate, 4.0),
        input(r#"{"tasks":[{"task":"A","type":"implementaton"},{"task":"B","type":"review"}]}"#),
        ToolContext::default(),
    );

    let ran: Vec<String> = delegate
        .calls
        .borrow()
        .iter()
        .map(|r| r.r#type.clone())
        .collect();
    assert_eq!(ran, ["review"]);
    let text = content(&result);
    assert!(text.contains(r#"unknown delegation type "implementaton""#));
    assert!(text.contains("implement, review"));
    assert!(text.contains("1 of 2 subtasks failed"));
}

#[test]
fn offers_the_configured_type_names_and_names_the_type_each_member_ran_as() {
    let delegate = always_ok();
    let tool = swarm(&delegate, 4.0);
    let schema = tool.input_schema();
    let offered = schema
        .get("properties")
        .and_then(|v| v.get("tasks"))
        .and_then(|v| v.get("items"))
        .and_then(|v| v.get("properties"))
        .and_then(|v| v.get("type"))
        .and_then(|v| v.get("enum"))
        .cloned()
        .unwrap();
    assert_eq!(
        offered,
        Value::Array(vec![Value::from("implement"), Value::from("review")])
    );

    let result = run(
        tool,
        input(r#"{"tasks":[{"task":"A"},{"task":"B","type":"review"}]}"#),
        ToolContext::default(),
    );

    let text = content(&result);
    assert!(text.contains("### 1. [implement] A"));
    assert!(text.contains("### 2. [review] B"));
}

#[test]
fn refuses_a_single_task_swarm_and_respects_the_depth_rule() {
    let tool = swarm(&always_ok(), 3.0);
    let single = run(tool, named(&["only"]), ToolContext::default());
    assert_eq!(single.is_error, Some(true));

    let manager: Rc<dyn Delegator> = always_ok();
    let offered =
        |depth| create_swarm_tool(&types(), &manager, &agent("a"), depth, 2.0, None).len();
    assert_eq!(offered(2.0), 0);
    assert_eq!(offered(0.0), 1);
}

// describe: SwarmTool inside a run

#[test]
fn launches_no_more_members_once_the_calling_run_is_cancelled() {
    let controller = AbortController::new();
    let cancel = controller.clone();
    let delegate = mock(move |_| {
        cancel.abort(AbortReason::Aborted);
        async { Ok(delegation_result("partial", WorkerRunStatus::Completed)) }
    });
    let context = ToolContext {
        signal: Some(controller.signal().clone()),
        ..ToolContext::default()
    };

    let result = run(swarm(&delegate, 1.0), named(&["A", "B", "C"]), context);

    assert_eq!(delegate.calls.borrow().len(), 1);
    let text = content(&result);
    assert!(text.contains("not started: the run was cancelled"));
    assert!(text.contains("2 of 3 subtasks failed"));
}

struct Clock;

impl RunClockView for Clock {
    fn now(&self) -> f64 {
        0.0
    }
    fn remaining_task_ms(&self) -> f64 {
        f64::INFINITY
    }
}

struct Caller(Rc<dyn Budget>);

impl ParentRun for Caller {
    fn signal(&self) -> sb_rt::AbortSignal {
        AbortController::new().signal().clone()
    }
    fn budget(&self) -> Rc<dyn Budget> {
        self.0.clone()
    }
    fn clock_view(&self) -> Rc<dyn RunClockView> {
        Rc::new(Clock)
    }
    fn metric_id(&self) -> Option<String> {
        None
    }
    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}

#[test]
fn splits_the_runs_remaining_budget_between_its_members_up_front() {
    let delegate = always_ok();
    let context = ToolContext {
        parent_run: Some(Rc::new(Caller(create_budget(f64::INFINITY, 1.0, None)))),
        ..ToolContext::default()
    };

    run(swarm(&delegate, 4.0), named(&["A", "B", "C", "D"]), context);

    let slices: Vec<Option<(f64, f64)>> = delegate
        .calls
        .borrow()
        .iter()
        .map(|r| r.budget_slice.map(|s| (s.output_tokens, s.cost_usd)))
        .collect();
    assert_eq!(slices, vec![Some((f64::INFINITY, 0.25)); 4]);
}

#[test]
fn the_root_orchestrators_swarm_is_booked_under_the_calling_chats_parent_id() {
    let delegate = always_ok();
    let tool = SwarmTool::new(
        types(),
        delegate.clone(),
        DelegationParent::PerCall(Rc::new(root_delegation_parent_id)),
        1.0,
        2.0,
    );
    let chat = || ToolContext {
        chat_id: Some("chat-A".to_owned()),
        ..ToolContext::default()
    };

    run(tool, named(&["A", "B"]), chat());

    let parents: Vec<String> = delegate
        .calls
        .borrow()
        .iter()
        .map(|r| r.parent_agent_id.clone())
        .collect();
    assert_eq!(
        parents,
        [
            root_delegation_parent_id(&chat()),
            root_delegation_parent_id(&chat())
        ]
    );
    assert!(is_root_delegation_parent_id(parents.first().unwrap()));
}
