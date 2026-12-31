//! `src/supervisor/__tests__/supervisor-brain.test.ts`. `abort()` of the brain is not ported: a
//! cancel arrives through `context.signal`.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod sup1_support;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::TokenUsage;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{
    NodeResult, NodeStatus, SupervisorContext, SupervisorResult, VerificationReport,
};
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::supervisor::supervisor_types::{TaggedGoalNode, Verdict, VerificationVerdict};
use sb_js::JsString;
use sb_kernel::agent_core::control::create_budget;
use sb_kernel::agent_core::control::{
    ControlPlaneDeps, HealthCore, PolicySeed, RunMode, create_control_plane,
};
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{
    ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_orchestrate::supervisor::supervisor_brain::{
    ExecuteNodeFn, SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_orchestrate::supervisor::supervisor_verification::NodeVerifier;
use sb_rt::agent_core::control::clock::FakeClock;
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, sleep, start};
use sup1_support::verifier::{Manager, verifier};
use sup1_support::*;

type Planner = Box<dyn Fn(&DecomposeOptions) -> Result<GoalTree, AppError>>;

struct Decomposer {
    should: Box<dyn Fn(&str) -> bool>,
    plan: Planner,
    asked: RefCell<Vec<String>>,
    planned: RefCell<Vec<(String, String, Option<AbortSignal>)>>,
}

impl Decomposer {
    fn with(should: impl Fn(&str) -> bool + 'static, plan: Planner) -> Rc<Self> {
        Rc::new(Self {
            should: Box::new(should),
            plan,
            asked: RefCell::default(),
            planned: RefCell::default(),
        })
    }

    fn plans(tree: GoalTree) -> Rc<Self> {
        Self::with(|_| true, Box::new(move |_| Ok(tree.clone())))
    }

    /// `shouldDecompose` says no.
    fn declines() -> Rc<Self> {
        Self::with(|_| false, Box::new(|_| Err(AppError::new("not asked"))))
    }
}

impl SupervisorDecomposer for Decomposer {
    fn should_decompose(&self, prompt: &JsString) -> bool {
        let prompt = prompt.to_string_lossy();
        self.asked.borrow_mut().push(prompt.clone());
        (self.should)(&prompt)
    }

    fn decompose_proactive(
        self: Rc<Self>,
        session_id: String,
        task: JsString,
        options: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        self.planned.borrow_mut().push((
            session_id,
            task.to_string_lossy(),
            options.signal.clone(),
        ));
        let planned = (self.plan)(&options);
        start(async move { planned })
    }
}

fn config_of(mode: VerificationMode) -> SupervisorConfig {
    SupervisorConfig {
        enabled: true,
        complexity_threshold: ComplexityThreshold::Complex,
        max_parallel_nodes: 4.0,
        node_timeout_ms: 5000.0,
        verification_mode: mode,
        verification_budget_pct: 15.0,
        triage_provider: "groq".to_string(),
        max_failure_budget: 3.0,
        diversity_cap: 0.6,
    }
}

fn assigner() -> Rc<ProviderAssigner> {
    use sb_goals::supervisor::supervisor_types::CapabilityTag as Tag;
    Rc::new(ProviderAssigner::new(
        vec![ProviderDescriptor {
            name: "claude".to_string(),
            model: "model-a".to_string(),
            scores: vec![
                (Tag::Reasoning, 0.9),
                (Tag::Vision, 0.9),
                (Tag::CodeGen, 0.9),
                (Tag::ToolUse, 0.9),
                (Tag::LongContext, 0.9),
                (Tag::Speed, 0.5),
                (Tag::Cost, 0.4),
                (Tag::Quality, 0.9),
                (Tag::Creative, 0.8),
            ],
        }],
        registry_liveness(None),
        None,
    ))
}

#[derive(Default)]
struct Parts {
    mode: Option<VerificationMode>,
    events: Option<Rc<Events>>,
    verify: Option<NodeVerifier>,
    assigner: Option<Rc<ProviderAssigner>>,
}

fn brain(decomposer: &Rc<Decomposer>, parts: Parts) -> SupervisorBrain {
    SupervisorBrain::new(SupervisorBrainOptions {
        config: config_of(parts.mode.unwrap_or(VerificationMode::Disabled)),
        decomposer: decomposer.clone(),
        capability_matcher: Rc::new(CapabilityMatcher::new(None)),
        provider_assigner: parts.assigner.unwrap_or_else(assigner),
        event_emitter: parts.events.map(|e| e as _),
        verify_node: parts.verify,
        goal_storage: None,
    })
}

fn chat(id: &str) -> SupervisorContext {
    let mut context = SupervisorContext::default();
    context.envelope.chat_id = id.to_string();
    context
}

fn with_tree(tree: GoalTree) -> SupervisorContext {
    let mut context = chat("test");
    context.goal_tree = Some(tree);
    context
}

async fn execute(
    brain: &SupervisorBrain,
    task: &str,
    context: SupervisorContext,
) -> Option<SupervisorResult> {
    brain.execute(task.to_string(), context).await.unwrap()
}

type Calls = Rc<RefCell<Vec<TaggedGoalNode>>>;

/// Records the node and answers with what `answer` says.
fn node_runner(
    calls: &Calls,
    answer: impl Fn(&TaggedGoalNode) -> NodeResult + 'static,
) -> ExecuteNodeFn {
    let calls = calls.clone();
    Rc::new(move |node, _, _| {
        calls.borrow_mut().push(node.clone());
        let answer = answer(&node);
        start(async move { Ok(answer) })
    })
}

fn done_task(node: &TaggedGoalNode) -> NodeResult {
    result(
        &node.id,
        NodeStatus::Ok,
        &format!("Done: {}", node.task.to_string_lossy()),
    )
}

fn plain_done(node: &TaggedGoalNode) -> NodeResult {
    ok(&node.id)
}

fn executed(calls: &Calls) -> Vec<String> {
    calls.borrow().iter().map(|n| n.id.clone()).collect()
}

type Verified = Rc<RefCell<Vec<String>>>;

fn says(verified: &Verified, verdict: Verdict, issue: Option<&str>) -> NodeVerifier {
    let (verified, issue) = (verified.clone(), issue.map(js));
    Rc::new(move |node, _| {
        verified.borrow_mut().push(node.node_id.clone());
        let answer = VerificationVerdict {
            verdict,
            issues: issue.clone().map(|i| vec![i]),
            verifier_provider: "deepseek".to_string(),
            independent: None,
            unanswered: None,
        };
        start(async move { Ok(answer) })
    })
}

fn verify_done(events: &Events) -> Option<(String, Vec<String>)> {
    events.all().into_iter().find_map(|e| match e {
        WorkspaceEvent::SupervisorVerifyDone(done) => Some((
            done.verdict,
            done.issues
                .unwrap_or_default()
                .iter()
                .map(JsString::to_string_lossy)
                .collect(),
        )),
        _ => None,
    })
}

fn narratives(events: &Events) -> Vec<String> {
    events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            WorkspaceEvent::ProgressNarrative(n) => Some(n.narrative.to_string_lossy()),
            _ => None,
        })
        .collect()
}

fn auth_tree() -> GoalTree {
    flat_tree(&[
        ("root", "Build auth", &[]),
        ("s1", "Create DB schema", &[]),
        ("s2", "Implement endpoint", &["s1"]),
    ])
}

fn one_step() -> GoalTree {
    flat_tree(&[("root", "Build", &[]), ("s1", "Sub task", &[])])
}

#[test]
fn runs_full_pipeline_decompose_match_assign_dispatch_aggregate() {
    run(async {
        let decomposer = Decomposer::plans(auth_tree());
        let brain = brain(&decomposer, Parts::default());
        let calls = Calls::default();
        brain.set_execute_node(node_runner(&calls, done_task));
        let result = execute(&brain, "Build auth system", chat("test"))
            .await
            .unwrap();
        assert!(result.success);
        assert_eq!(result.succeeded, 2.0); // s1 + s2, the root excluded
        assert_eq!(decomposer.planned.borrow().len(), 1);
        assert_eq!(calls.borrow().len(), 2);
    });
}

#[test]
fn hands_decomposition_a_signal_that_the_runs_cancel_aborts() {
    run(async {
        let cancel = AbortController::new();
        let planning_signal: Rc<RefCell<Option<AbortSignal>>> = Rc::default();
        let (during, seen) = (cancel.clone(), planning_signal.clone());
        let decomposer = Decomposer::with(
            |_| true,
            Box::new(move |options| {
                *seen.borrow_mut() = options.signal.clone();
                during.abort(AbortReason::Aborted);
                Ok(flat_tree(&[
                    ("root", "Build auth", &[]),
                    ("s1", "Create DB schema", &[]),
                ]))
            }),
        );
        let brain = brain(&decomposer, Parts::default());
        let calls = Calls::default();
        brain.set_execute_node(node_runner(&calls, plain_done));
        let mut context = chat("test");
        context.signal = Some(cancel.signal().clone());
        execute(&brain, "Build auth system", context).await;
        assert!(planning_signal.borrow().as_ref().unwrap().aborted());
        assert!(calls.borrow().is_empty());
    });
}

#[test]
fn dispatches_only_leaves_and_rewires_a_decomposed_parents_edges_onto_its_leaves() {
    run(async {
        let mut nodes = vec![
            goal_node("root", None, "Build the game", &[]),
            goal_node("Q", Some("root"), "Set up the project", &[]),
            goal_node("P", Some("root"), "Build the rendering layer", &["Q"]),
            goal_node("C1", Some("P"), "Create the sprite atlas", &[]),
            goal_node("C2", Some("P"), "Create the camera controller", &[]),
            goal_node("S1", Some("root"), "Write the docs", &["P"]),
        ];
        for node in &mut nodes[3..5] {
            node.depth = 2.0;
        }
        let decomposer = Decomposer::plans(goal_tree("Build the game", nodes));
        let brain = brain(&decomposer, Parts::default());
        let timeline: Rc<RefCell<Vec<String>>> = Rc::default();
        let calls = Calls::default();
        let (log, seen) = (timeline.clone(), calls.clone());
        brain.set_execute_node(Rc::new(move |node, _, _| {
            seen.borrow_mut().push(node.clone());
            let log = log.clone();
            start(async move {
                log.borrow_mut().push(format!("start:{}", node.id));
                sleep(20.0).await;
                log.borrow_mut().push(format!("done:{}", node.id));
                Ok(done_task(&node))
            })
        }));

        let result = execute(&brain, "Build the game", chat("test"))
            .await
            .unwrap();

        let mut ran = executed(&calls);
        ran.sort();
        assert_eq!(ran, ["C1", "C2", "Q", "S1"]);
        assert!(!ran.contains(&"P".to_string()));
        assert_eq!(result.total_nodes, 4.0);
        assert!(result.success);

        let at = |entry: &str| timeline.borrow().iter().position(|e| e == entry).unwrap();
        // S1 depended on P; P's work is C1 + C2, so S1 may start only after both finish.
        assert!(at("start:S1") > at("done:C1"));
        assert!(at("start:S1") > at("done:C2"));
        // P depended on Q; the leaves that replace P inherit that wait.
        assert!(at("start:C1") > at("done:Q"));
        assert!(at("start:C2") > at("done:Q"));

        // The dispatched S1 names the leaves it waited for.
        let dispatched = calls.borrow();
        let s1 = dispatched.iter().find(|n| n.id == "S1").unwrap();
        let mut deps = s1.depends_on.clone();
        deps.sort();
        assert_eq!(deps, ["C1", "C2"]);
    });
}

#[test]
fn runs_supervisor_verification_and_feeds_the_outcome_back_into_provider_learning() {
    run(async {
        let decomposer = Decomposer::plans(flat_tree(&[
            ("root", "Build auth", &[]),
            ("s1", "Implement endpoint", &[]),
        ]));
        let assigner = assigner();
        let verified = Verified::default();
        let brain = brain(
            &decomposer,
            Parts {
                mode: Some(VerificationMode::Always),
                assigner: Some(assigner.clone()),
                verify: Some(says(
                    &verified,
                    Verdict::Reject,
                    Some("Missing test coverage"),
                )),
                ..Parts::default()
            },
        );
        let calls = Calls::default();
        brain.set_execute_node(node_runner(&calls, |node| {
            let mut out = result(
                &node.id,
                NodeStatus::Ok,
                "Endpoint implemented without tests",
            );
            out.artifacts = vec![change("src/api/auth.ts")];
            out
        }));
        // The original spies on `recordOutcome(claude, tags, false)`; here its effect is read:
        // the history score of those tags falls.
        let profile = CapabilityMatcher::new(None).match_heuristic(&goal_node(
            "s1",
            None,
            "Implement endpoint",
            &[],
        ));
        assert!(!profile.primary.is_empty());
        let history = || {
            let mut node = tagged("s1", "Implement endpoint", "claude", &[]);
            node.capability_profile = profile.clone();
            assigner.ranked_providers(&node)[0].breakdown.history_score
        };
        let before = history();

        let result = execute(&brain, "Build auth system", chat("test"))
            .await
            .unwrap();

        assert_eq!(verified.borrow().len(), 1);
        assert!(!result.success);
        assert!(!result.partial);
        let first = &result.node_results[0];
        assert_eq!(first.node_id, "s1");
        assert_eq!(first.status, NodeStatus::Failed);
        assert_eq!(out(first), "Verification rejected: Missing test coverage");
        assert!(history() < before);
    });
}

fn review_tree(extra: bool) -> GoalTree {
    let mut rows: Vec<(&str, &str, &[&str])> = vec![
        ("root", "Review release", &[]),
        ("s1", "Critical security review", &[]),
        ("s2", "Quick lint", &[]),
    ];
    if extra {
        rows.push(("s3", "Rename a local variable", &[]));
    }
    flat_tree(&rows)
}

#[test]
fn limits_critical_only_verification_to_quality_sensitive_nodes() {
    run(async {
        let decomposer = Decomposer::declines();
        let verified = Verified::default();
        let brain = brain(
            &decomposer,
            Parts {
                mode: Some(VerificationMode::CriticalOnly),
                verify: Some(says(&verified, Verdict::Approve, None)),
                ..Parts::default()
            },
        );
        brain.set_execute_node(node_runner(&Calls::default(), plain_done));
        let result = execute(
            &brain,
            "Review release readiness",
            with_tree(review_tree(false)),
        )
        .await
        .unwrap();
        assert!(result.success);
        assert_eq!(*verified.borrow(), ["s1"]);
    });
}

#[test]
fn emits_no_verification_telemetry_and_claims_no_verified_result_when_verification_is_disabled() {
    run(async {
        let events: Rc<Events> = Rc::default();
        let decomposer = Decomposer::plans(flat_tree(&[
            ("root", "Build", &[]),
            ("s1", "Sub task", &[]),
            ("s2", "Other", &[]),
        ]));
        let brain = brain(
            &decomposer,
            Parts {
                events: Some(events.clone()),
                ..Parts::default()
            },
        );
        brain.set_execute_node(node_runner(&Calls::default(), plain_done));
        let result = execute(&brain, "Build something complex", chat("test"))
            .await
            .unwrap();
        assert!(result.success);
        assert!(!events.names().contains(&"supervisor:verify_start"));
        assert!(!events.names().contains(&"supervisor:verify_done"));
        let narratives = narratives(&events);
        assert!(!narratives.iter().any(|n| n.contains("cross-checking")));
        let closing = narratives
            .iter()
            .find(|n| n.starts_with("Stage: closure"))
            .unwrap();
        assert!(!closing.contains("verified result"));
        assert!(closing.contains("no node was independently verified"));
    });
}

/// A run of one step with verification always on.
async fn verified_step(verify: NodeVerifier) -> (Rc<Events>, SupervisorResult) {
    let events: Rc<Events> = Rc::default();
    let brain = brain(
        &Decomposer::plans(one_step()),
        Parts {
            mode: Some(VerificationMode::Always),
            events: Some(events.clone()),
            verify: Some(verify),
            ..Parts::default()
        },
    );
    brain.set_execute_node(node_runner(&Calls::default(), plain_done));
    let result = execute(&brain, "Build something complex", chat("test"))
        .await
        .unwrap();
    (events, result)
}

#[test]
fn reports_flag_issues_not_approve_when_every_verifier_verdict_was_a_flag() {
    run(async {
        let verified = Verified::default();
        let verify = says(
            &verified,
            Verdict::FlagIssues,
            Some("The new endpoint has no input validation."),
        );
        let (events, _) = verified_step(verify).await;
        assert_eq!(verified.borrow().len(), 1);
        assert_eq!(verify_done(&events).unwrap().0, "flag_issues");
    });
}

const NOBODY: VerificationReport = VerificationReport {
    candidates: 1.0,
    verified: 0.0,
    approved: 0.0,
    flagged: 0.0,
    rejected: 0.0,
    not_verified: 1.0,
    same_provider: None,
};

#[test]
fn reports_a_review_nobody_performed_as_not_verified_and_returns_the_report_with_the_result() {
    run(async {
        // The real verifier with no provider it can materialize.
        let (events, result) = verified_step(verifier(Manager::default(), None)).await;
        assert_eq!(result.verification, Some(NOBODY));
        let said = result.output.to_string_lossy();
        assert!(said.contains("[NOT VERIFIED"));
        assert!(!said.contains("VERIFIER FLAGS"));
        assert_eq!(verify_done(&events).unwrap().0, "not_verified");
    });
}

#[test]
fn carries_the_re_verification_report_on_a_resumed_plan_and_counts_an_unreviewed_step_as_not_verified()
 {
    run(async {
        let mut tree = one_step();
        let mut step = tree.nodes.get("s1").unwrap().clone();
        step.status = GoalStatus::Completed;
        step.result = Some(js("built it"));
        tree.nodes.set("s1".to_string(), step);
        let brain = brain(
            &Decomposer::declines(),
            Parts {
                mode: Some(VerificationMode::Always),
                verify: Some(verifier(Manager::default(), None)),
                ..Parts::default()
            },
        );
        let calls = Calls::default();
        brain.set_execute_node(node_runner(&calls, plain_done));
        let result = execute(&brain, "Build something complex", with_tree(tree))
            .await
            .unwrap();
        assert!(calls.borrow().is_empty());
        assert!(!result.success);
        assert_eq!(result.verification, Some(NOBODY));
        let said = result.output.to_string_lossy();
        assert!(said.contains("0 approved, 0 flagged, 0 rejected, 1 not verified"));
    });
}

#[test]
fn counts_only_the_nodes_critical_only_mode_would_verify_as_verification_candidates() {
    run(async {
        let events: Rc<Events> = Rc::default();
        let verified = Verified::default();
        let brain = brain(
            &Decomposer::declines(),
            Parts {
                mode: Some(VerificationMode::CriticalOnly),
                events: Some(events.clone()),
                verify: Some(says(&verified, Verdict::Approve, None)),
                ..Parts::default()
            },
        );
        brain.set_execute_node(node_runner(&Calls::default(), done_task));
        let result = execute(
            &brain,
            "Review release readiness",
            with_tree(review_tree(true)),
        )
        .await
        .unwrap();
        assert_eq!(result.total_nodes, 3.0);
        assert_eq!(*verified.borrow(), ["s1"]);
        let (verdict, issues) = verify_done(&events).unwrap();
        assert!(issues[0].contains("1 of 1"));
        assert!(!issues[0].contains("of 3"));
        assert!(issues[0].contains("critical nodes"));
        assert_eq!(verdict, "approve");
    });
}

#[test]
fn returns_null_for_non_decomposable_tasks() {
    run(async {
        let decomposer = Decomposer::declines();
        let brain = brain(&decomposer, Parts::default());
        assert!(execute(&brain, "hi", chat("test")).await.is_none());
        assert!(decomposer.planned.borrow().is_empty());
    });
}

#[test]
fn uses_a_provided_goal_tree_even_when_prompt_decomposition_is_disabled() {
    run(async {
        let tree = flat_tree(&[
            ("root", "Inspect design", &[]),
            ("s1", "Compare layout", &[]),
        ]);
        let decomposer = Decomposer::declines();
        let brain = brain(&decomposer, Parts::default());
        let calls = Calls::default();
        brain.set_execute_node(node_runner(&calls, plain_done));
        let result = execute(&brain, "simple prompt", with_tree(tree))
            .await
            .unwrap();
        assert!(result.success);
        assert!(decomposer.planned.borrow().is_empty());
        assert_eq!(calls.borrow().len(), 1);
    });
}

#[test]
fn uses_planning_prompt_for_decomposition_while_keeping_the_visible_task_stable() {
    run(async {
        let planning = "Inspect this screenshot\n\nAvailable inputs:\n- Image attachment: layout.png (image/png)";
        let mut tree = goal_tree(
            planning,
            vec![
                goal_node("root", None, planning, &[]),
                goal_node("s1", Some("root"), planning, &[]),
            ],
        );
        tree.plan_summary = Some(js("Fallback single-step execution"));
        let decomposer = Decomposer::with(
            |prompt| prompt.contains("Image attachment"),
            Box::new(move |_| Ok(tree.clone())),
        );
        let brain = brain(&decomposer, Parts::default());
        let calls = Calls::default();
        brain.set_execute_node(node_runner(&calls, plain_done));
        let shown: Rc<RefCell<Vec<GoalTree>>> = Rc::default();
        let published = shown.clone();
        let cancel = AbortController::new();
        let mut context = chat("test");
        context.planning_prompt = Some(js(planning));
        context.on_goal_decomposed = Some(Rc::new(move |tree| {
            published.borrow_mut().push(tree);
            Ok(())
        }));
        // The port hands planning the run's own signal; the original's brain had one of its own.
        context.signal = Some(cancel.signal().clone());

        let result = execute(&brain, "Inspect this screenshot", context)
            .await
            .unwrap();

        assert!(result.success);
        assert_eq!(*decomposer.asked.borrow(), [planning]);
        {
            let planned = decomposer.planned.borrow();
            assert_eq!(planned.len(), 1);
            assert_eq!(planned[0].0, "test");
            assert_eq!(planned[0].1, planning);
            assert!(planned[0].2.is_some());
        }
        let visible = shown.borrow()[0].clone();
        assert_eq!(visible.task_description, js("Inspect this screenshot"));
        for id in ["root", "s1"] {
            assert_eq!(
                visible.nodes.get(id).unwrap().task,
                js("Inspect this screenshot")
            );
        }
        assert_eq!(executed(&calls), ["s1"]);
        assert_eq!(calls.borrow()[0].task, js(planning));
    });
}

struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease-1".into()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        "/invented/source".into()
    }
    fn lease_root(&self) -> String {
        "/invented".into()
    }
    fn path(&self) -> String {
        "/invented/workspace".into()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn serializes_supervisor_node_execution_when_a_shared_workspace_lease_is_present() {
    run(async {
        let decomposer = Decomposer::plans(flat_tree(&[
            ("root", "Build auth", &[]),
            ("s1", "Edit model", &[]),
            ("s2", "Edit controller", &[]),
        ]));
        let brain = Rc::new(brain(&decomposer, Parts::default()));
        let gate: Task<()> = Task::pending();
        let launched = Rc::new(Cell::new(0));
        let (held, count) = (gate.clone(), launched.clone());
        brain.set_execute_node(Rc::new(move |node, _, _| {
            count.set(count.get() + 1);
            let first = count.get() == 1;
            let held = held.clone();
            start(async move {
                if first {
                    held.await;
                }
                Ok(done_task(&node))
            })
        }));
        let mut context = chat("test");
        context.envelope.workspace_lease = Some(Rc::new(Lease));
        let running = brain.clone();
        let execution = start(async move { execute(&running, "Build auth system", context).await });

        // One worktree, one writer: nodes sharing a lease must not run at once.
        sleep(50.0).await;
        assert_eq!(launched.get(), 1);
        gate.settle(());

        assert!(execution.await.unwrap().success);
        assert_eq!(launched.get(), 2);
    });
}

#[test]
fn throws_if_execute_node_not_set() {
    run(async {
        let decomposer = Decomposer::plans(flat_tree(&[("root", "Task", &[]), ("s1", "Sub", &[])]));
        let brain = brain(&decomposer, Parts::default());
        let outcome = brain
            .execute("Do something".to_string(), chat("test"))
            .await;
        assert!(outcome.is_err());
    });
}

#[test]
fn handles_abort_signal_gracefully() {
    run(async {
        let controller = AbortController::new();
        let during = controller.clone();
        let decomposer = Decomposer::with(
            |_| true,
            Box::new(move |_| {
                during.abort(AbortReason::Aborted);
                Ok(flat_tree(&[("root", "Task", &[]), ("s1", "Sub", &[])]))
            }),
        );
        let brain = brain(&decomposer, Parts::default());
        brain.set_execute_node(node_runner(&Calls::default(), plain_done));
        let mut context = chat("test");
        context.signal = Some(controller.signal().clone());
        let result = execute(&brain, "Build", context).await;
        // Handled: a partial result, no error.
        assert!(result.is_some());
    });
}

/// The original calls `brain.abort()`; here the cancel is the caller's signal.
#[test]
fn propagates_brain_aborts_even_when_an_external_signal_is_present() {
    run(async {
        let decomposer = Decomposer::plans(flat_tree(&[("root", "Task", &[]), ("s1", "Sub", &[])]));
        let brain = Rc::new(brain(&decomposer, Parts::default()));
        let observed = Rc::new(Cell::new(false));
        let saw = observed.clone();
        brain.set_execute_node(Rc::new(move |_, context, _| {
            let saw = saw.clone();
            start(async move {
                let Some(signal) = context.signal else {
                    return Err(AppError::new("Missing signal"));
                };
                aborted(&signal).await;
                saw.set(true);
                Err(AppError::new("Aborted"))
            })
        }));
        let external = AbortController::new();
        let mut context = chat("test");
        context.signal = Some(external.signal().clone());
        let running = brain.clone();
        let execution = start(async move { execute(&running, "Build", context).await });
        sleep(50.0).await;
        assert_eq!(decomposer.planned.borrow().len(), 1);

        external.abort(AbortReason::Aborted);

        let timeout: Task<Option<SupervisorResult>> = Task::pending();
        let expire = timeout.clone();
        sb_rt::set_timeout(3000.0, move || expire.settle(None));
        let result = sb_rt::race(vec![execution, timeout]).await.value;
        assert!(result.is_some());
        assert!(observed.get());
    });
}

/// A run over `tree` with an emitter, every node ok.
async fn watched(tree: GoalTree, task: &str) -> Rc<Events> {
    let events: Rc<Events> = Rc::default();
    let brain = brain(
        &Decomposer::plans(tree),
        Parts {
            events: Some(events.clone()),
            ..Parts::default()
        },
    );
    brain.set_execute_node(node_runner(&Calls::default(), done_task));
    execute(&brain, task, chat("test")).await;
    events
}

#[test]
fn emits_telemetry_events() {
    run(async {
        let events = watched(one_step(), "Build something complex").await;
        let names = events.names();
        for name in [
            "supervisor:activated",
            "supervisor:plan_ready",
            "supervisor:complete",
        ] {
            assert!(names.contains(&name), "{name}");
        }
    });
}

#[test]
fn does_not_emit_monitor_clear_at_the_start_of_a_run_no_whole_board_wipe() {
    run(async {
        let names = watched(one_step(), "Build something complex").await.names();
        assert!(!names.contains(&"monitor:clear"));
        assert!(names.contains(&"monitor:dag_init"));
    });
}

#[test]
fn emits_dag_init_node_ids_that_match_the_per_node_task_update_stream_dag_id_alignment() {
    run(async {
        let events = watched(auth_tree(), "Build the authentication system").await;
        let all = events.all();
        let (root, dag): (String, HashSet<String>) = all
            .iter()
            .find_map(|e| match e {
                WorkspaceEvent::MonitorDagInit(dag) => Some((
                    dag.root_id.clone(),
                    dag.nodes.iter().map(|n| n.id.clone()).collect(),
                )),
                _ => None,
            })
            .unwrap();
        assert!(!dag.is_empty());
        let updates: Vec<(String, String)> = all
            .iter()
            .filter_map(|e| match e {
                WorkspaceEvent::MonitorTaskUpdate(u) => {
                    Some((u.node_id.clone(), u.root_id.clone()))
                }
                _ => None,
            })
            .collect();
        assert!(!updates.is_empty());
        assert!(updates.iter().all(|(node, _)| dag.contains(node)));
        let roots: HashSet<String> = updates.into_iter().map(|(_, root)| root).collect();
        assert_eq!(roots, HashSet::from([root]));
    });
}

/// `(event, action, conversation)` of every frame that narrates a run.
fn narrating(events: &Events) -> Vec<(&'static str, Option<String>, Option<String>)> {
    events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            WorkspaceEvent::MonitorAgentActivity(a) => {
                Some(("monitor:agent_activity", Some(a.action), a.conversation_id))
            }
            WorkspaceEvent::ProgressNarrative(n) => {
                Some(("progress:narrative", None, n.conversation_id))
            }
            WorkspaceEvent::CanvasAgentDraw(d) => {
                Some(("canvas:agent_draw", None, d.conversation_id))
            }
            WorkspaceEvent::WorkspaceModeSuggest(s) => {
                Some(("workspace:mode_suggest", None, s.conversation_id))
            }
            WorkspaceEvent::SupervisorNodeFailed(f) => {
                Some(("supervisor:node_failed", None, f.conversation_id))
            }
            WorkspaceEvent::SupervisorAborted(a) => {
                Some(("supervisor:aborted", None, a.conversation_id))
            }
            _ => None,
        })
        .collect()
}

fn scoped_chat() -> SupervisorContext {
    let mut context = chat("chat-1");
    context.envelope.conversation_id = Some("conv-alice".to_string());
    context
}

fn assert_scoped(frames: &[(&'static str, Option<String>, Option<String>)], actions: &[&str]) {
    for action in actions {
        assert!(
            frames.iter().any(|(_, a, _)| a.as_deref() == Some(*action)),
            "no {action}"
        );
    }
    for (event, action, conversation) in frames {
        assert_eq!(
            conversation.as_deref(),
            Some("conv-alice"),
            "{event} {action:?}"
        );
    }
}

#[test]
fn names_the_runs_conversation_scope_on_every_frame_that_narrates_it() {
    run(async {
        let events: Rc<Events> = Rc::default();
        let brain = brain(
            &Decomposer::plans(flat_tree(&[
                ("root", "Build auth", &[]),
                ("s1", "Create DB schema", &[]),
                ("s2", "Implement endpoint", &["s1"]),
                ("s3", "Write docs", &["s2"]),
            ])),
            Parts {
                events: Some(events.clone()),
                ..Parts::default()
            },
        );
        // s2 fails, so s3 is skipped: the failed and skipped narration is covered too.
        brain.set_execute_node(node_runner(&Calls::default(), |node| {
            let status = if node.id == "s2" {
                NodeStatus::Failed
            } else {
                NodeStatus::Ok
            };
            result(
                &node.id,
                status,
                &format!("Out: {}", node.task.to_string_lossy()),
            )
        }));
        execute(&brain, "Build the authentication system", scoped_chat()).await;
        assert_scoped(
            &narrating(&events),
            &[
                "supervisor_activated",
                "supervisor_plan_ready",
                "supervisor_wave_start",
                "supervisor_node_failed",
                "supervisor_node_skipped",
                "supervisor_complete",
            ],
        );
    });
}

#[test]
fn names_the_runs_conversation_scope_on_the_abort_narration() {
    run(async {
        let events: Rc<Events> = Rc::default();
        let decomposer = Decomposer::with(
            |_| true,
            Box::new(|_| {
                Err(AppError::new(
                    "planner choked on: Build the authentication system",
                ))
            }),
        );
        let brain = brain(
            &decomposer,
            Parts {
                events: Some(events.clone()),
                ..Parts::default()
            },
        );
        brain.set_execute_node(node_runner(&Calls::default(), plain_done));
        execute(&brain, "Build the authentication system", scoped_chat()).await;
        assert_scoped(&narrating(&events), &["supervisor_aborted"]);
    });
}

// parallel nodes share the supervisor run's budget

struct Healthy;

impl HealthCore for Healthy {
    fn record_success(&self) {}
    fn record_failure(&self) {}
    fn should_abort(&self) -> bool {
        false
    }
    fn should_ask_user(&self) -> bool {
        false
    }
    fn backoff_ms(&self) -> f64 {
        1000.0
    }
    fn consecutive(&self) -> f64 {
        0.0
    }
}

#[test]
fn four_parallel_nodes_against_a_1_budget_spend_about_1_in_all_not_1_each() {
    run(async {
        const TURN_USD: f64 = 0.05;
        let decomposer = Decomposer::plans(flat_tree(&[
            ("root", "Build the game", &[]),
            ("a", "Build the board", &[]),
            ("b", "Build the pieces", &[]),
            ("c", "Build the menu", &[]),
            ("d", "Build the audio", &[]),
        ]));
        // Each node opens its run the way the runner does: through the control plane, with the
        // slice the brain handed it.
        let plane = create_control_plane(ControlPlaneDeps {
            clock: Rc::new(FakeClock::new(0.0)),
            seed: PolicySeed {
                stream_initial_timeout_ms: 600_000.0,
                stream_stall_timeout_ms: 300_000.0,
                provider_first_response_ms: 90_000.0,
                task_inactivity_ms: 600_000.0,
                min_inactivity_over_stream_ratio: 2.0,
                output_token_cap: 100_000.0,
                cost_cap_usd: 1.0,
                task_hard_ms: None,
            },
            create_health_core: Box::new(|| Rc::new(Healthy)),
            learning: None,
            ring_capacity: None,
        });
        let spent = Rc::new(Cell::new(0.0));
        let concurrent = Rc::new(Cell::new(0));
        let max_concurrent = Rc::new(Cell::new(0));
        let launched = Rc::new(Cell::new(0));
        let brain = brain(&decomposer, Parts::default());
        let (total, now, peak, count) = (
            spent.clone(),
            concurrent.clone(),
            max_concurrent.clone(),
            launched.clone(),
        );
        brain.set_execute_node(Rc::new(move |node, context, _| {
            count.set(count.get() + 1);
            let (plane, total, now, peak) =
                (plane.clone(), total.clone(), now.clone(), peak.clone());
            start(async move {
                now.set(now.get() + 1);
                peak.set(peak.get().max(now.get()));
                let budget = plane
                    .open_run(RunMode::SupervisorNode, None, context.node_budget)
                    .budget;
                while budget.remaining_cost_usd() > 0.0 {
                    sleep(1.0).await;
                    budget.debit(TokenUsage {
                        input_tokens: 0.0,
                        output_tokens: 10.0,
                        cost_usd: Some(TURN_USD),
                    });
                    total.set(total.get() + TURN_USD);
                }
                now.set(now.get() - 1);
                Ok(ok(&node.id))
            })
        }));

        let run_budget = create_budget(f64::INFINITY, 1.0, None);
        let mut context = chat("test");
        context.run_budget = Some(run_budget.clone());
        execute(&brain, "Build the game", context).await;

        assert_eq!(launched.get(), 4);
        assert_eq!(max_concurrent.get(), 4);
        // At most one overshooting turn per node.
        assert!(spent.get() <= 1.0 + 4.0 * TURN_USD + 1e-9);
        assert!((run_budget.remaining_cost_usd() - (1.0 - spent.get())).abs() < 0.005);
    });
}
