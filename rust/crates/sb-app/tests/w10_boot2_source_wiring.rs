//! The cases other units left because they read the source of `core/bootstrap.ts` (and of
//! `bootstrap-wiring.ts`, `bootstrap-spend-counters.ts`) as text. Here each reads the Rust that
//! ports the same lines. A case that asserts behaviour is not here: it drives it.

#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::collections::BTreeSet;

/// A source file under `rust/crates`, without its comment lines: a mention in a comment wires
/// nothing.
fn lines(path: &str) -> String {
    let path = format!("{}/../{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{path}: {error}"))
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The same with no white space, so a call is found however it is laid out.
fn packed(text: &str) -> String {
    text.split_whitespace().collect()
}

fn core(file: &str) -> String {
    packed(&lines(&format!("sb-app/src/core/{file}")))
}

/// What stands between `from` and the first `to` after it.
fn between<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let (_, after) = text
        .split_once(from)
        .unwrap_or_else(|| panic!("`{from}` moved; this measures nothing"));
    after
        .split_once(to)
        .unwrap_or_else(|| panic!("`{to}` moved; this measures nothing"))
        .0
}

fn has(text: &str, part: &str) {
    assert!(text.contains(part), "`{part}` is not in:\n{text}");
}

// ── sb-records/W4-REC1: project-history-producers.test.ts ───────────────────

#[test]
fn builds_one_recorder_over_the_shared_daemon_storage_keyed_by_the_project() {
    let tasks = core("bootstrap/compose/tasks.rs");
    has(
        &tasks,
        "create_project_history_recorder(daemon_storage.clone(),&project)",
    );
    let project = between(&tasks, "letproject=", "letproject_history=");
    has(project, "config.unity_project_path.clone()");
    has(project, "std::env::current_dir()");
    let daemon = core("bootstrap/compose/daemon.rs");
    let built = [tasks, daemon]
        .iter()
        .map(|source| source.matches("create_project_history_recorder(").count())
        .sum::<usize>();
    assert_eq!(built, 1);
}

#[test]
fn hands_that_recorder_to_both_producers() {
    has(
        &core("bootstrap/compose/tasks.rs"),
        "manager.set_project_history_recorder(project_history.clone())",
    );
    has(
        &core("bootstrap/compose/daemon.rs"),
        ".approval_queue.set_project_history_recorder(Some(tasks.project_history.clone()))",
    );
}

// ── sb-agent/W8-AGT4: orchestrator-recovery-learning-wiring.test.ts ─────────

#[test]
fn bootstrap_hands_the_orchestrator_the_pipeline_and_the_error_learning_hooks() {
    has(
        &core("bootstrap/compose/agents.rs"),
        "run.shared.apply(&mutoptions);",
    );
    let intelligence = core("bootstrap/compose/intelligence.rs");
    let shared = between(&intelligence, "=SharedOrchestratorDeps{", "};");
    has(shared, "learning_pipeline:learning.pipeline.clone(),");
    has(shared, "error_learning_hooks:learning.error_learning_hooks");
}

#[test]
fn the_learning_init_returns_the_hooks_it_built_instead_of_only_an_engine_nothing_runs() {
    has(
        &core("bootstrap/initializers.rs"),
        "error_learning_hooks:Some(Rc::new(hooks)),",
    );
}

// ── sb-daemon/W9-DMN3: agent-core-delivery.test.ts ──────────────────────────

#[test]
fn every_message_ingress_hands_the_heartbeat_the_chat_it_came_from() {
    // Both ingresses of the original are one handler here; the composition wires it.
    let handler = core("bootstrap_wiring/message_handler.rs");
    let calls: Vec<&str> = handler.split(".on_user_activity(").skip(1).collect();
    assert!(!calls.is_empty());
    for call in calls {
        assert!(call.starts_with("&msg.chat_id);"), "{}", &call[..40]);
    }
    let runtime = core("bootstrap/compose/runtime.rs");
    has(&runtime, "wire_message_handler(");
    assert!(!runtime.contains(".on_user_activity("));
}

// ── sb-learning/W5-LRN3 ─────────────────────────────────────────────────────

/// `learning-pipeline.test.ts`.
#[test]
fn is_what_bootstrap_actually_supplies_to_the_retrieval_matcher() {
    let initializers = core("bootstrap/initializers.rs");
    let call = between(&initializers, "PatternMatcher::new(", ");");
    has(call, "embedder:provider.map(embedder_from_provider),");
}

/// `lifecycle-settlement.test.ts`.
#[test]
fn the_production_wiring_marks_terminal_settlement_durable_and_forwards_the_queue_s_answer() {
    let initializers = core("bootstrap/initializers.rs");
    let barrier = between(
        &initializers,
        "barrier:SettlementBarrier=",
        "pipeline.set_settlement_barrier(barrier);",
    );
    has(barrier, "Ok(Some(queue.enqueue(");
    has(barrier, "durable:true,");
    has(barrier, "label:Some(options.label),");
    has(barrier, "on_abandoned:Some(options.on_abandoned),");
}

// ── sb-orchestrate/W8-DEL2 and W8-DELT1: the orchestrator construction sites ─

/// The options a construction site sets one by one: `<name>.<option> = ..`.
fn set_by(source: &str, name: &str) -> BTreeSet<String> {
    let prefix = format!("{name}.");
    source
        .lines()
        .filter_map(|line| {
            let (option, rest) = line.trim().strip_prefix(&prefix)?.split_once(' ')?;
            rest.starts_with('=').then(|| option.to_owned())
        })
        .collect()
}

fn root_options() -> BTreeSet<String> {
    let agents = lines("sb-app/src/core/bootstrap/compose/agents.rs");
    let keys = set_by(&agents, "options");
    assert!(keys.len() > 20, "{keys:?}");
    keys
}

fn per_agent_options() -> BTreeSet<String> {
    let source = lines("sb-orchestrate/src/agents/multi/agent_manager/factory.rs");
    let site = between(&source, "OrchestratorOptions::new(", "\n        o\n    }");
    set_by(site, "o")
}

fn delegated_options() -> BTreeSet<String> {
    let source =
        lines("sb-orchestrate/src/agents/multi/delegation/delegation_manager/delegation_run.rs");
    let site = between(&source, "OrchestratorOptions::new(", "Ok(o)");
    set_by(site, "o")
}

/// Root options the per-agent orchestrator does not take, and why.
const ROOT_ONLY: &[&str] = &[
    // The root memory's execution store; agent memories are isolated from it.
    "task_execution_store",
    // Summarizes into the root memory's execution store.
    "session_summarizer",
    // The root's session files.
    "memory_db_path",
    // Resumed once, on the root.
    "interrupted_goal_trees",
    // Reported once, by the root.
    "crash_recovery_context",
    // Not an option of the original: with none given, each orchestrator reaches the same
    // store of the thread (`chat_work_store`).
    "chat_work",
];

/// Root options a delegated orchestrator does not take; the original's reasons are in
/// `DELEGATE_EXEMPT` of `agent-manager-run-deps.test.ts`.
const DELEGATE_EXEMPT: &[&str] = &[
    "task_execution_store",
    "session_summarizer",
    "memory_db_path",
    "interrupted_goal_trees",
    "crash_recovery_context",
    "memory_manager",
    "embedding_provider",
    "re_retrieval_config",
    "goal_decomposer",
    "supervisor_brain",
    "dm_policy",
    "user_profile_store",
    "soul_loader",
    "get_identity_state",
    "chat_work",
];

fn lacking(site: &BTreeSet<String>, exempt: &[&str]) -> Vec<String> {
    root_options()
        .into_iter()
        .filter(|key| !site.contains(key) && !exempt.contains(&key.as_str()))
        .collect()
}

fn really(site: &BTreeSet<String>, exempt: &[&str]) {
    let root = root_options();
    for key in exempt {
        assert!(root.contains(*key), "{key} is a root option");
        assert!(!site.contains(*key), "{key} is not passed there");
    }
}

/// The root's half; the per-agent half is `ported_agent_manager_run_deps.rs`.
#[test]
fn spreads_the_one_shared_deps_object_at_both_sites() {
    has(
        &core("bootstrap/compose/agents.rs"),
        "run.shared.apply(&mutoptions);",
    );
}

#[test]
fn gives_the_per_agent_orchestrator_every_option_the_root_gets_or_names_why_not() {
    assert_eq!(
        lacking(&per_agent_options(), ROOT_ONLY),
        Vec::<String>::new()
    );
}

#[test]
fn lists_in_root_only_only_options_the_root_really_has_and_the_agent_really_lacks() {
    really(&per_agent_options(), ROOT_ONLY);
}

#[test]
fn hands_bootstrap_s_shared_deps_to_the_multi_agent_stage() {
    let daemon = core("bootstrap/compose/daemon.rs");
    let params = between(
        &daemon,
        "=MultiAgentDelegationParams{",
        "initialize_multi_agent_delegation_stage(params",
    );
    has(params, "shared_orchestrator_deps:run.shared.clone(),");
}

#[test]
fn gives_the_delegated_orchestrator_every_option_the_root_gets_or_names_why_not() {
    assert_eq!(
        lacking(&delegated_options(), DELEGATE_EXEMPT),
        Vec::<String>::new()
    );
}

#[test]
fn lists_in_delegate_exempt_only_options_the_root_really_has_and_the_delegate_really_lacks() {
    really(&delegated_options(), DELEGATE_EXEMPT);
}

fn shared_deps() -> String {
    between(
        &core("bootstrap/compose/intelligence.rs"),
        "=SharedOrchestratorDeps{",
        "};",
    )
    .to_owned()
}

#[test]
fn hands_every_orchestrator_the_learning_bus_and_the_instinct_retriever() {
    let shared = shared_deps();
    has(&shared, "event_emitter:learning.event_bus");
    has(
        &shared,
        "instinct_retriever:phase.runtime_state.instinct_retriever.clone(),",
    );
}

#[test]
fn hands_every_orchestrator_the_dashboard_counters_and_the_task_metric_recorder() {
    let shared = shared_deps();
    has(&shared, "metrics:Some(phase.metrics.clone()),");
    has(
        &shared,
        "metrics_recorder:phase.runtime_state.metrics_recorder.clone(),",
    );
}

#[test]
fn hands_every_orchestrator_the_rate_limiter() {
    has(&shared_deps(), "rate_limiter:phase.rate_limiter.clone(),");
}

#[test]
fn gives_the_root_no_second_copy_that_a_delegate_would_not_get() {
    has(
        &core("bootstrap/compose/agents.rs"),
        "run.shared.apply(&mutoptions);",
    );
    let root = root_options();
    for key in [
        "event_emitter",
        "instinct_retriever",
        "metrics",
        "rate_limiter",
        "metrics_recorder",
    ] {
        assert!(!root.contains(key), "{key}");
    }
}

/// `delegation-run-deps.test.ts`.
#[test]
fn bootstrap_hands_the_delegation_manager_the_unified_budget_manager() {
    has(
        &core("bootstrap/compose/daemon.rs"),
        "ifletSome(delegation)=&agents.delegation_manager{\
         delegation.set_unified_budget_manager(budget.clone());}",
    );
}

// ── sb-goals/W6-GOAL and sb-unity/W7-UNI3: decomposer-game-rules.test.ts ────

#[test]
fn is_what_bootstrap_actually_supplies() {
    let intelligence = core("bootstrap/compose/intelligence.rs");
    let call = between(
        &intelligence,
        "SupervisorStageParams{",
        "&Default::default()",
    );
    has(
        call,
        "get_framework_knowledge:Some(framework_knowledge(framework)),",
    );
    let section = between(&intelligence, "fnframework_knowledge(", "pubstruct");
    has(section, "build_framework_knowledge_section()");
}

// ── sb-retrieval/W4-RET4: framework-vault-targets.test.ts ───────────────────

#[test]
fn is_what_bootstrap_actually_registers() {
    let vaults = core("bootstrap/compose/vaults.rs");
    let block = between(&vaults, "framework_vault_targets(Some(", "build:");
    has(
        block,
        "init_framework_vaults_from_bootstrap(InitFrameworkVaultsInput{targets,",
    );
    has(
        block,
        "state_root:sb_rt::common::strada_home_entry::resolve_strada_home_entry(",
    );
    has(block, "target.name!=\"Strada.Brain\"");
}

#[test]
fn does_not_take_this_system_s_root_from_the_working_directory() {
    has(
        &core("bootstrap/compose/vaults.rs"),
        "framework_vault_targets(Some(&phase.strada_deps),Some(&host.deps_host.install_root))",
    );
}

// ── sb-budget: billed-call-tripwire.test.ts ─────────────────────────────────

#[test]
fn the_process_ledger_is_installed_at_boot_bootstrap_wires_the_spend_counters() {
    has(
        &core("bootstrap/compose/tasks.rs"),
        "wire_spend_counters(SpendCountersParams{",
    );
    has(
        &core("bootstrap_spend_counters.rs"),
        "install_provider_usage_ledger(Some(create_provider_usage_ledger(",
    );
}
