//! `goals/goal-decomposer.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StreamCallback, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_goals::goals::decompose::decomposer::{
    DecomposeError, DecomposeOptions, DecomposerSettings,
};
use sb_js::JsString;
use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
use sb_rt::{AbortController, AbortSignal};
use support::kit::{
    Mock, Reply, capabilities, fails, goal, goal_tree, health, planner, planner_backoff,
    planner_with, propose, replan, says, tasks_at,
};

use GoalStatus::{Executing, Failed};

/// A plan of `(id, task, dependsOn)`; a `*` before the id flags it for further decomposition.
fn plan(nodes: &[(&str, &str, &[&str])]) -> String {
    let nodes: Vec<String> = nodes
        .iter()
        .map(|(id, task, deps)| {
            let flag = if id.starts_with('*') {
                r#","needsFurtherDecomposition":true"#
            } else {
                ""
            };
            let deps: Vec<String> = deps.iter().map(|d| format!("\"{d}\"")).collect();
            format!(
                r#"{{"id":"{}","task":"{task}","dependsOn":[{}]{flag}}}"#,
                id.trim_start_matches('*'),
                deps.join(",")
            )
        })
        .collect();
    format!(r#"{{"nodes":[{}]}}"#, nodes.join(","))
}

fn mock(replies: &[String]) -> Rc<Mock> {
    Mock::chat_of(&replies.iter().map(String::as_str).collect::<Vec<_>>())
}

fn streaming(replies: Vec<Reply>) -> Rc<Mock> {
    Mock::new("mock-stream", true, replies)
}

fn decompose(provider: Rc<dyn IAIProvider>, depth: f64, task: &str) -> GoalTree {
    propose(
        &planner(provider, depth),
        "test-session",
        task,
        DecomposeOptions::default(),
    )
    .unwrap()
}

fn two_step() -> String {
    plan(&[("s1", "Step 1", &[]), ("s2", "Step 2", &["s1"])])
}

fn schema_and_middleware() -> String {
    plan(&[
        ("s1", "Setup database schema", &[]),
        ("s2", "Create auth middleware", &["s1"]),
    ])
}

const AUTH: &str = "Build auth with database schema and middleware";
const COMPLEX: &str = "Build something complex that needs decomposition";

#[test]
fn returns_false_for_short_prompts_60_chars() {
    let decomposer = planner_with(None, health(), DecomposerSettings::default());
    for prompt in [
        "fix the bug",
        "build it",
        "hello",
        "これは何？",
        "Create a module with tests and documentation",
        "Level generatorleri ve hatali levelleri analiz et",
    ] {
        assert!(!decomposer.should_decompose(&prompt.into()), "{prompt}");
    }
}

#[test]
fn returns_true_for_any_prompt_60_chars_regardless_of_language() {
    let decomposer = planner_with(None, health(), DecomposerSettings::default());
    for prompt in [
        "Create a comprehensive module with full tests and detailed documentation for the API",
        "Level generatorleri ve hatali levelleri analiz edip sorunlari coz ve raporla",
        "Erstelle ein neues Authentifizierungssystem mit JWT-Token und Benutzerverwaltung",
        "新しい認証システムを作成し、テストを更新し、ステージング環境にデプロイしてください。すべてのエンドポイントを検証してくだ",
        "创建一个新的用户认证服务，编写全面的单元测试，并更新项目文档和部署配置，同时确保所有接口的安全性和兼容性能通过自动化验证",
        "قم بإنشاء نظام مصادقة جديد مع اختبارات الوحدة وتحديث الوثائق والنشر في بيئة الإنتاج",
    ] {
        assert!(decomposer.should_decompose(&prompt.into()), "{prompt}");
    }
}

#[test]
fn produces_a_goal_tree_with_dag_structure_not_flat_list_for_complex_tasks() {
    let provider = mock(&[plan(&[
        ("s1", "Setup database schema", &[]),
        ("s2", "Create auth middleware", &["s1"]),
        ("s3", "Create login endpoint", &["s2"]),
        ("s4", "Add rate limiting", &["s2"]),
    ])]);
    let tree = decompose(provider, 3.0, "Build auth with login and rate limiting");
    assert!(tree.nodes.len() > 1);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.depth == 1.0 && !n.depends_on.is_empty())
    );
}

#[test]
fn folds_a_bare_measurement_node_into_the_work_that_depends_on_it() {
    let provider = mock(&[plan(&[
        (
            "s1",
            "Call unity_delivery_measure once. Record the count and list the stale lightmap groups.",
            &[],
        ),
        (
            "s2",
            "Re-bake the first lightmap group in place, re-measure, verify and commit",
            &["s1"],
        ),
        (
            "s3",
            "Re-bake the next lightmap group in place, re-measure, verify and commit",
            &["s2"],
        ),
    ])]);
    let tree = decompose(
        provider,
        3.0,
        "Re-bake the lightmaps in groups until none is stale",
    );
    let children = tasks_at(&tree, 1.0);
    assert_eq!(children.len(), 2);
    assert!(children.iter().any(|t| t.starts_with(
        "Call unity_delivery_measure once. Record the count and list the stale lightmap groups. Then, in this same step: Re-bake the first lightmap group"
    )));
    assert!(children.iter().all(|t| {
        !t.starts_with("Call unity_delivery_measure once. Record")
            || t.contains("Then, in this same step")
    }));
}

#[test]
fn hands_the_reasoning_of_a_plan_less_reply_back_on_the_retry_so_the_model_only_has_to_write_the_json_archived_2026_09_09_21_07_reasoning_reasoning_nothing()
 {
    let reasoning = "<reasoning>Two batches: first the beacon glyphs, then the tide charts, verify and commit each.</reasoning>\n\n";
    let provider = mock(&[
        reasoning.to_owned(),
        plan(&[
            (
                "s1",
                "Regenerate the beacon glyphs in place, verify, commit",
                &[],
            ),
            (
                "s2",
                "Regenerate the tide charts in place, verify, commit",
                &["s1"],
            ),
        ]),
    ]);
    let tree = decompose(
        provider.clone(),
        3.0,
        "Re-encode the stale audio stems in batches until none is left",
    );
    assert_eq!(tasks_at(&tree, 1.0).len(), 2);
    let calls = provider.calls();
    assert_eq!(calls.len(), 2);
    let retry = format!("{} {}", calls[1].system, calls[1].user);
    assert!(retry.contains("your_previous_reasoning"));
    assert!(retry.contains("first the beacon glyphs"));
    assert!(retry.contains("Do not reason again"));
}

#[test]
fn with_simple_result_produces_linear_dag_sequential_deps() {
    let provider = mock(&[plan(&[
        ("s1", "Step 1", &[]),
        ("s2", "Step 2", &["s1"]),
        ("s3", "Step 3", &["s2"]),
    ])]);
    let tree = decompose(provider, 3.0, "Do steps in order");
    let children: Vec<_> = tree.nodes.iter().filter(|(_, n)| n.depth == 1.0).collect();
    assert_eq!(children.len(), 3);
    assert_eq!(
        children
            .iter()
            .filter(|(_, n)| !n.depends_on.is_empty())
            .count(),
        2
    );
}

#[test]
fn respects_max_depth_no_nodes_beyond_depth_limit() {
    let provider = mock(&[
        plan(&[("*s1", "Step 1", &[]), ("s2", "Step 2", &["s1"])]),
        plan(&[
            ("s1a", "Sub step 1a", &[]),
            ("s1b", "Sub step 1b", &["s1a"]),
        ]),
    ]);
    let tree = decompose(provider, 2.0, "Complex multi-step task with sub-goals");
    assert!(tree.nodes.iter().all(|(_, n)| n.depth <= 2.0));
}

#[test]
fn retries_once_on_invalid_llm_output_falls_back_to_a_single_executable_child_on_second_failure() {
    let provider = mock(&[
        "invalid json garbage".to_owned(),
        "still invalid {{{".to_owned(),
    ]);
    let tree = decompose(provider, 3.0, "Some complex task with multiple steps");
    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(tree.nodes.get(&tree.root_id).unwrap().depth, 0.0);
    assert_eq!(tasks_at(&tree, 1.0).len(), 1);
}

#[test]
fn rejects_an_exploration_only_plan_and_tells_the_retry_why() {
    let provider = mock(&[
        plan(&[
            ("s1", "vault_search for existing almanac panels", &[]),
            ("s2", "Read the almanac chapter of the design", &["s1"]),
        ]),
        plan(&[
            (
                "s1",
                "Generate the almanac icon sprites with unity_generate_sprite",
                &[],
            ),
            (
                "s2",
                "Bind the generated sprites into the almanac panel prefabs",
                &["s1"],
            ),
        ]),
    ]);
    let tree = decompose(
        provider.clone(),
        3.0,
        "Deliver the almanac icons the GDD asks for",
    );
    assert_eq!(provider.chats(), 2);
    assert!(provider.calls()[1].user.contains("ONLY exploration"));
    let tasks: Vec<String> = tree
        .nodes
        .iter()
        .map(|(_, n)| n.task.to_string_lossy())
        .collect();
    assert!(
        tasks
            .iter()
            .any(|t| t.contains("Generate the almanac icon sprites"))
    );
    assert!(
        !tasks
            .iter()
            .any(|t| t.contains("vault_search for existing almanac panels"))
    );
}

#[test]
fn a_review_audit_request_keeps_its_exploration_plan_reading_is_the_work_review_2026_09_09() {
    let provider = mock(&[plan(&[
        (
            "s1",
            "Read every chime asset and list clips shorter than half a second",
            &[],
        ),
        (
            "s2",
            "Review duplicate clips by content hash and summarize findings",
            &["s1"],
        ),
    ])]);
    let tree = decompose(
        provider.clone(),
        3.0,
        "Review the audio module and report what is short or duplicated",
    );
    assert_eq!(provider.chats(), 1);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.task.to_string_lossy().contains("Read every chime asset"))
    );
}

#[test]
fn a_depth_2_expansion_is_not_judged_for_exploration_one_nodes_sub_plan_is_legitimately_narrow() {
    let provider = mock(&[
        plan(&[
            ("*s1", "Generate and bind the almanac icons", &[]),
            ("s2", "Verify the almanac panel shows them", &["s1"]),
        ]),
        plan(&[
            ("s1a", "Read the GDD's almanac section", &[]),
            (
                "s1b",
                "vault_search for the existing icon prefabs",
                &["s1a"],
            ),
        ]),
    ]);
    let tree = decompose(
        provider.clone(),
        3.0,
        "Deliver the almanac icons the GDD asks for",
    );
    assert_eq!(provider.chats(), 2);
    assert_eq!(tree.nodes.len(), 5);
}

#[test]
fn calls_llm_recursively_for_depth_2_nodes_flagged_with_needs_further_decomposition() {
    let provider = mock(&[
        plan(&[
            ("*s1", "Setup infrastructure", &[]),
            ("s2", "Write tests", &["s1"]),
        ]),
        plan(&[
            ("s1a", "Create database", &[]),
            ("s1b", "Configure connection pool", &["s1a"]),
        ]),
    ]);
    let tree = decompose(
        provider.clone(),
        3.0,
        "Complex task requiring infrastructure setup and tests",
    );
    assert_eq!(tree.nodes.len(), 5);
    assert_eq!(provider.chats(), 2);
    assert_eq!(tasks_at(&tree, 2.0).len(), 2);
}

#[test]
fn a_stream_the_endpoint_dropped_mid_way_is_retried_with_half_the_output_cap_measured_2026_09_08_09_every_16k_decomposition_died_terminated()
 {
    let mut provider = streaming(vec![fails("terminated"), says(schema_and_middleware())]);
    Rc::get_mut(&mut provider).unwrap().max_tokens = 16_000.0;
    let tree = propose(
        &planner_backoff(provider.clone(), 3.0, &[0.0; 4]),
        "s",
        AUTH,
        DecomposeOptions::default(),
    )
    .unwrap();

    assert_eq!(provider.streams(), 2);
    assert_eq!(provider.chats(), 0);
    let calls = provider.calls();
    assert!(calls[0].options.is_none());
    assert_eq!(
        calls[1].options.as_ref().and_then(|o| o.max_tokens),
        Some(8000.0)
    );
    assert_eq!(tree.nodes.len(), 3);
}

#[test]
fn routes_the_decomposition_call_through_chat_stream_not_blocking_chat() {
    let provider = streaming(vec![says(schema_and_middleware())]);
    let tree = decompose(provider.clone(), 3.0, AUTH);
    assert_eq!(provider.streams(), 1);
    assert_eq!(provider.chats(), 0);
    assert_eq!(tree.nodes.len(), 3);
    let mut tasks = tasks_at(&tree, 1.0);
    tasks.sort();
    assert_eq!(tasks, ["Create auth middleware", "Setup database schema"]);
}

#[test]
fn reconstructs_the_parsed_body_from_streamed_chunks_when_response_text_is_empty() {
    let provider = streaming(vec![Reply {
        text_only_in_chunks: true,
        ..says(two_step())
    }]);
    let tree = decompose(
        provider.clone(),
        3.0,
        "Build a multi-step pipeline with ordered stages",
    );
    assert_eq!(provider.streams(), 1);
    assert_eq!(provider.chats(), 0);
    assert_eq!(tree.nodes.len(), 3);
}

#[test]
fn with_streaming_enabled_false_decomposes_through_chat_never_chat_stream() {
    let provider = streaming(vec![says(schema_and_middleware())]);
    let decomposer = planner_with(
        Some(provider.clone()),
        health(),
        DecomposerSettings {
            max_depth: 3.0,
            outage_backoff_ms: vec![0.0],
            streaming_enabled: Some(false),
        },
    );
    let tree = propose(
        &decomposer,
        "test-session",
        AUTH,
        DecomposeOptions::default(),
    )
    .unwrap();
    assert_eq!(provider.chats(), 1);
    assert_eq!(provider.streams(), 0);
    assert_eq!(tree.nodes.len(), 3);
}

/// The streaming provider fails every call with `message`; the decomposer must say so.
fn outage(message: &str, backoff: Option<&[f64]>) -> usize {
    let provider = streaming(vec![fails(message)]);
    let decomposer = match backoff {
        Some(backoff) => planner_backoff(provider.clone(), 3.0, backoff),
        None => planner(provider.clone(), 3.0),
    };
    let error = propose(
        &decomposer,
        "test-session",
        COMPLEX,
        DecomposeOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(*error, DecomposeError::Provider(_)), "{error}");
    provider.streams()
}

#[test]
fn throws_goal_decomposition_provider_error_on_a_first_response_timeout_all_providers_failed() {
    let calls = outage(
        "Provider \"mock-timeout\" sent no response within 90000ms (unresponsive endpoint or model)",
        Some(&[0.0; 4]),
    );
    assert_eq!(calls, 4);
}

#[test]
fn throws_goal_decomposition_provider_error_when_all_providers_failed() {
    assert_eq!(outage("All providers failed", Some(&[0.0; 4])), 4);
}

#[test]
fn throws_goal_decomposition_provider_error_on_a_rate_limited_http_429_outage() {
    outage(
        "Provider \"mock-429\" rate-limited (HTTP 429) — retry backoff exceeded the 90000ms first-response budget",
        None,
    );
}

#[test]
fn does_not_throw_for_a_transient_parse_failure_falls_back_to_single_node_tree() {
    let provider = streaming(vec![
        says("not valid json at all"),
        says("still {{{ broken"),
    ]);
    let tree = decompose(provider, 3.0, COMPLEX);
    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(tasks_at(&tree, 1.0).len(), 1);
}

#[test]
fn skips_llm_decomposition_and_returns_single_node_tree_when_provider_is_in_cooldown() {
    let provider = mock(&[two_step()]);
    let registry = health();
    registry.record_overloaded("gd-cooling", "quota wall");
    set_live_chain_member_names(&["gd-cooling".to_owned()]);
    let decomposer = planner_with(
        Some(provider.clone()),
        registry,
        DecomposerSettings::default(),
    );
    let task = "Build a complex auth system with multiple steps";
    let tree = propose(
        &decomposer,
        "test-session",
        task,
        DecomposeOptions::default(),
    )
    .unwrap();
    set_live_chain_member_names(&[]);

    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(tasks_at(&tree, 1.0), [task]);
    assert_eq!(provider.chats(), 0);
}

#[test]
fn proceeds_with_llm_decomposition_when_provider_is_healthy() {
    let provider = mock(&[two_step()]);
    let tree = decompose(provider.clone(), 3.0, "Build a complex system with tests");
    assert_eq!(tree.nodes.len(), 3);
    assert!(provider.chats() > 0);
}

fn failing_tree(id: &str, task: &str, depth: f64) -> GoalTree {
    goal_tree(
        "goal_root",
        "Build a complete auth system",
        vec![
            goal("goal_root", None, "Build auth", 0.0, Executing),
            goal(id, Some("goal_root"), task, depth, Failed),
        ],
    )
}

#[test]
fn returns_updated_tree_with_sub_goals_for_failing_node() {
    let provider = mock(&[plan(&[
        ("fix1", "Fix auth token generation", &[]),
        ("fix2", "Retry with new token format", &["fix1"]),
    ])]);
    let tree = failing_tree("goal_failing", "Implement token auth", 1.0);
    let before = tree.nodes.len();
    let updated = replan(
        &planner(provider, 3.0),
        tree,
        "goal_failing",
        "Token generation failed due to invalid secret",
        None,
    )
    .unwrap();
    assert!(updated.nodes.len() > before);
    assert_eq!(tasks_at(&updated, 2.0).len(), 2);
}

#[test]
fn returns_null_when_failing_node_is_at_max_depth_cannot_decompose_further() {
    let provider = mock(&[String::new()]);
    let result = replan(
        &planner(provider.clone(), 3.0),
        failing_tree("goal_deep", "Deep task", 3.0),
        "goal_deep",
        "Failed at max depth",
        None,
    );
    assert!(result.is_none());
    assert_eq!(provider.chats(), 0);
}

#[test]
fn passes_failure_context_to_llm_prompt() {
    let provider = mock(&[plan(&[("r1", "Retry step", &[])])]);
    replan(
        &planner(provider.clone(), 3.0),
        failing_tree("goal_fail", "Failing step", 1.0),
        "goal_fail",
        "Database connection timeout",
        None,
    );
    let call = provider.calls()[0].clone();
    let combined = format!("{} {}", call.system, call.user);
    assert!(combined.contains("Database connection timeout"));
}

#[test]
fn with_no_provider_falls_back_to_a_single_executable_child_node() {
    let decomposer = planner_with(None, health(), DecomposerSettings::default());
    let task = "Build a complex system";
    let tree = propose(
        &decomposer,
        "test-session",
        task,
        DecomposeOptions::default(),
    )
    .unwrap();
    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(
        tree.nodes.get(&tree.root_id).unwrap().task,
        JsString::from(task)
    );
    assert_eq!(tasks_at(&tree, 1.0), [task]);
}

#[test]
fn cycle_in_llm_output_is_detected_and_falls_back_to_flat_sequential_list() {
    let provider = mock(&[
        plan(&[("a", "Step A", &["b"]), ("b", "Step B", &["a"])]),
        plan(&[("x", "Step X", &["y"]), ("y", "Step Y", &["x"])]),
    ]);
    let tree = decompose(provider, 3.0, "Complex task needing steps and validation");
    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(tasks_at(&tree, 1.0).len(), 1);
}

/// Every system prompt and message of a run over one unreadable-as-a-plan reply, lower-cased.
fn prompt_sent_to_model() -> String {
    let provider = mock(&[
        r#"{"needsDecomposition":false,"subGoals":[{"id":"s1","task":"everything","dependsOn":[]}]}"#
            .to_owned(),
    ]);
    decompose(
        provider.clone(),
        3.0,
        "Deliver a scene I can press play on and verify it",
    );
    provider
        .calls()
        .iter()
        .map(|c| format!("{} {}", c.system, c.user))
        .collect::<String>()
        .to_lowercase()
}

#[test]
fn requires_every_named_outcome_to_be_produced_by_some_sub_goal() {
    assert!(prompt_sent_to_model().contains("cover every outcome the task names"));
}

#[test]
fn refuses_a_document_about_the_deliverable_as_a_substitute_for_it() {
    assert!(prompt_sent_to_model().contains("never substitute a document about a deliverable"));
}

#[test]
fn allows_a_deliverable_to_be_scheduled_late_but_not_dropped() {
    assert!(prompt_sent_to_model().contains("may not be dropped"));
}

type Behaviour = Box<dyn Fn(Option<AbortSignal>) -> sb_rt::Task<Result<(), AppError>>>;

/// A streaming provider whose call never answers: it only fails, when `behaviour` says.
struct Cancelling {
    behaviour: Behaviour,
    streams: Cell<usize>,
    seen: RefCell<Vec<Option<AbortSignal>>>,
}

fn cancelling(behaviour: Behaviour) -> Rc<Cancelling> {
    Rc::new(Cancelling {
        behaviour,
        streams: Cell::new(0),
        seen: RefCell::default(),
    })
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Cancelling {
    fn name(&self) -> String {
        "mock-cancel".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(true, 8192.0)
    }

    async fn chat(
        &self,
        _system: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        panic!("chat() must not be called")
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Cancelling {
    async fn chat_stream(
        &self,
        _system: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.streams.set(self.streams.get() + 1);
        let signal = options.and_then(|o| o.signal);
        self.seen.borrow_mut().push(signal.clone());
        match (self.behaviour)(signal).await {
            Err(error) => Err(error),
            Ok(()) => panic!("the call only ever fails"),
        }
    }
}

fn abort_soon(controller: &AbortController) {
    let controller = controller.clone();
    let _ = sb_rt::set_timeout(20.0, move || {
        controller.abort(sb_rt::AbortReason::Aborted);
    });
}

fn cancelled_run(
    provider: Rc<Cancelling>,
    controller: &AbortController,
    backoff: &[f64],
) -> GoalTree {
    let options = DecomposeOptions {
        signal: Some(controller.signal().clone()),
        on_usage: None,
    };
    let started = std::time::Instant::now();
    let tree = propose(&planner_backoff(provider, 3.0, backoff), "s", AUTH, options).unwrap();
    assert!(started.elapsed().as_secs() < 3);
    tree
}

#[test]
fn makes_no_further_provider_call_once_cancelled_during_the_outage_backoff() {
    let controller = AbortController::new();
    let at_call = controller.clone();
    let provider = cancelling(Box::new(move |_| {
        abort_soon(&at_call);
        let failed = sb_rt::Task::pending();
        failed.settle(Err(AppError::new("503 Service Unavailable")));
        failed
    }));
    let tree = cancelled_run(
        provider.clone(),
        &controller,
        &[0.0, 60_000.0, 60_000.0, 60_000.0],
    );
    assert_eq!(provider.streams.get(), 1);
    assert_eq!(tree.nodes.len(), 2);
}

#[test]
fn aborts_the_call_in_flight_and_neither_retries_nor_throws() {
    let controller = AbortController::new();
    let at_call = controller.clone();
    let provider = cancelling(Box::new(move |signal| {
        abort_soon(&at_call);
        assert!(!signal.as_ref().unwrap().aborted());
        let call = sb_rt::Task::pending();
        let failed = call.clone();
        signal.unwrap().add_listener(move |_| {
            failed.settle(Err(AppError::new("This operation was aborted")));
            Ok(())
        });
        call
    }));
    let tree = cancelled_run(provider.clone(), &controller, &[0.0; 4]);

    // The call was given the run's own signal: it is the one the controller aborted.
    let seen = provider.seen.borrow()[0].clone().unwrap();
    assert!(seen.aborted());
    assert_eq!(provider.streams.get(), 1);
    assert_eq!(tree.nodes.len(), 2);
}
