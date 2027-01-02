//! The other tripwire of `agent-core/engine/accounting.run-budget.test.ts`: every call of the
//! usage funnels is pinned with the run `Budget` scope it runs in. A new caller fails until it
//! names the scope its call is debited in.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

const FUNNELS: [&str; 6] = [
    "record_provider_usage",
    "record_auxiliary_usage",
    "consensus_usage_sink",
    "decomposition_usage_sink",
    "billed_chat",
    "billed_stream_or_chat_text",
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The name of a function a line declares, with the line's indentation.
fn declared(line: &str) -> Option<(usize, &str)> {
    let indent = line.len() - line.trim_start().len();
    let mut rest = line.trim_start();
    for prefix in ["pub(crate) ", "pub(super) ", "pub ", "const ", "async "] {
        rest = rest.strip_prefix(prefix).unwrap_or(rest);
    }
    let name = rest.strip_prefix("fn ")?;
    let end = name.find(|c| !word(c))?;
    Some((indent, &name[..end]))
}

/// The funnel calls of one line: a funnel's name (or its alias here) followed by `(`.
fn calls<'a>(line: &'a str, names: &'a HashMap<String, &'static str>) -> Vec<&'static str> {
    let mut found = Vec::new();
    for (name, funnel) in names {
        for (at, _) in line.match_indices(name.as_str()) {
            let before = &line[..at];
            let after = &line[at + name.len()..];
            if before.chars().next_back().is_some_and(word) || !after.starts_with('(') {
                continue;
            }
            if before.ends_with("fn ") {
                continue;
            }
            found.push(*funnel);
        }
    }
    found
}

/// The text up to its unit test module, which stands at the end of its file. One that is a file of
/// its own (`mod tests;`) ends nothing: product code may follow the line.
fn product_of(text: &str) -> &str {
    let own_file = |rest: &str| rest.trim_start_matches(word).starts_with(';');
    text.match_indices("#[cfg(test)]\nmod ")
        .find(|(at, opening)| !own_file(&text[at + opening.len()..]))
        .map_or(text, |(at, _)| &text[..at])
}

/// Every call of a funnel in the product sources under `dir`, keyed `file › function → funnel`.
fn scan(dir: &Path, sites: &mut BTreeMap<String, usize>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(&path, sites);
            continue;
        }
        let file_name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !file_name.ends_with(".rs")
            || file_name.ends_with("_tests.rs")
            || file_name == "tests.rs"
            || file_name == "test_access.rs"
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let product = product_of(&text);
        // A funnel imported under another name is still that funnel.
        let mut names: HashMap<String, &'static str> =
            FUNNELS.iter().map(|f| ((*f).to_owned(), *f)).collect();
        for funnel in FUNNELS {
            for (at, _) in product.match_indices(&format!("{funnel} as ")) {
                let alias: String = product[at + funnel.len() + 4..]
                    .chars()
                    .take_while(|c| word(*c))
                    .collect();
                names.insert(alias, funnel);
            }
        }
        let relative = path.strip_prefix(crates()).unwrap();
        let relative = relative.to_string_lossy().replace('\\', "/");
        let mut enclosing: Vec<(usize, &str)> = Vec::new();
        for line in product.lines() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if let Some((indent, name)) = declared(line) {
                enclosing.retain(|(i, _)| *i < indent);
                enclosing.push((indent, name));
            }
            let indent = line.len() - line.trim_start().len();
            for funnel in calls(line, &names) {
                let function = enclosing
                    .iter()
                    .rev()
                    .find(|(i, _)| *i < indent)
                    .map_or("?", |(_, name)| name);
                *sites
                    .entry(format!("{relative} › {function} → {funnel}"))
                    .or_default() += 1;
            }
        }
    }
}

fn funnel_calls() -> BTreeMap<String, usize> {
    let mut sites = BTreeMap::new();
    for entry in std::fs::read_dir(crates()).unwrap() {
        let source = entry.unwrap().path().join("src");
        if source.is_dir() {
            scan(&source, &mut sites);
        }
    }
    sites
}

const IN_RUN: &str = "inside a run's dispatch: the runner opens the run's Budget scope";
const IN_ADMISSION: &str = "inside the supervisor admission's Budget scope";
const PASS_THROUGH: &str =
    "a funnel's own wrapper: it runs in its caller's scope, and its callers are pinned here";
const DAEMON: &str = "no run pays (ownerless, \"daemon\"): booked to the cost ledger under it";
const CHAT: &str = "no run pays (ownerless, \"chat\"): booked to the cost ledger under it";

const SHARED: &str = "the shared recorder under both paths (the funnel and the direct-call ledger), \
                      after the debit";
const RUN_TRIAGE: &str = "run-billed capability triage, before the nodes are carved: inside the supervisor \
     admission's Budget scope";
const RUN_VERIFY: &str =
    "run-billed node verification: inside the supervisor admission's Budget scope";

/// Where each production call of a funnel runs: its key, how often, and the scope.
const FUNNEL_CALLERS: &[(&str, usize, &str)] = &[
    (
        "sb-acceptance/src/campaign/acceptance/author.rs › run → billed_stream_or_chat_text",
        1,
        CHAT,
    ),
    (
        "sb-acceptance/src/campaign/visual_conformance/judge.rs › judge_visual_conformance → billed_chat",
        1,
        CHAT,
    ),
    (
        "sb-agent/src/agents/orchestrator/dependency_setup.rs › record_auxiliary_usage → record_auxiliary_usage",
        1,
        PASS_THROUGH,
    ),
    (
        "sb-agent/src/agents/orchestrator/engine_bridge.rs › record_provider_usage → record_provider_usage",
        1,
        PASS_THROUGH,
    ),
    (
        "sb-agent/src/agents/orchestrator/shell_turn.rs › goal_decomposition_deps → record_provider_usage",
        1,
        PASS_THROUGH,
    ),
    (
        "sb-agent/src/agents/orchestrator/supervisor_admission.rs › resolve_grounded_planning_prompt → record_provider_usage",
        1,
        IN_ADMISSION,
    ),
    (
        "sb-agent/src/agents/orchestrator/supervisor_admission.rs › supervisor_context → decomposition_usage_sink",
        1,
        IN_ADMISSION,
    ),
    (
        "sb-agent/src/agents/orchestrator/supervisor_admission.rs › supervisor_context → record_provider_usage",
        1,
        IN_ADMISSION,
    ),
    (
        "sb-agent/src/agents/orchestrator/synthesis.rs › record_auxiliary_usage → record_auxiliary_usage",
        1,
        PASS_THROUGH,
    ),
    (
        "sb-agent/src/agents/orchestrator/synthesis.rs › synthesize_with_provider → record_provider_usage",
        1,
        IN_RUN,
    ),
    (
        "sb-agent/src/agents/orchestrator_goal_decomposition.rs › decomposition_usage_sink → record_provider_usage",
        1,
        PASS_THROUGH,
    ),
    (
        "sb-agent/src/agents/orchestrator_goal_decomposition.rs › proactive → decomposition_usage_sink",
        1,
        IN_RUN,
    ),
    (
        "sb-agent/src/agents/orchestrator_goal_decomposition.rs › reactive → decomposition_usage_sink",
        1,
        IN_RUN,
    ),
    (
        "sb-app/src/core/bootstrap_stages/stage_agents.rs › consolidation → billed_chat",
        1,
        DAEMON,
    ),
    (
        "sb-campaign/src/campaign/campaign_planner/ladder.rs › ask → billed_stream_or_chat_text",
        1,
        CHAT,
    ),
    (
        "sb-daemon/src/agent_core/agent_core.rs › run → billed_chat",
        1,
        DAEMON,
    ),
    (
        "sb-engine/src/agent_core/engine/accounting.rs › consensus_usage_sink → record_provider_usage",
        1,
        PASS_THROUGH,
    ),
    (
        "sb-engine/src/agent_core/engine/accounting.rs › record_served_call → record_provider_usage",
        1,
        SHARED,
    ),
    (
        "sb-engine/src/agent_core/engine/dispatch/context.rs › record_auxiliary_usage → record_auxiliary_usage",
        1,
        PASS_THROUGH,
    ),
    (
        "sb-engine/src/agent_core/engine/port.rs › record_provider_usage → record_provider_usage",
        1,
        IN_RUN,
    ),
    (
        "sb-engine/src/agent_core/engine/review.rs › review_shell_command_with_provider → record_auxiliary_usage",
        1,
        IN_RUN,
    ),
    (
        "sb-engine/src/agent_core/engine/review.rs › run_visibility_review → record_auxiliary_usage",
        1,
        IN_RUN,
    ),
    (
        "sb-engine/src/agent_core/engine/tool_turn/execute.rs › port_execute_tool_turn → consensus_usage_sink",
        1,
        IN_RUN,
    ),
    (
        "sb-engine/src/agent_core/runner/v2_agent_runner/step_loop.rs › record_failed_usage → record_provider_usage",
        1,
        IN_RUN,
    ),
    (
        "sb-engine/src/agent_core/runner/v2_agent_runner/step_loop.rs › record_served → record_provider_usage",
        2,
        IN_RUN,
    ),
    (
        "sb-learning/src/learning/chains/chain_synthesizer.rs › call_llm → billed_chat",
        1,
        DAEMON,
    ),
    (
        "sb-memory/src/memory/unified/session_summarizer.rs › asked → billed_chat",
        1,
        DAEMON,
    ),
    (
        "sb-orchestrate/src/supervisor/capability_matcher.rs › match_with_triage → billed_chat",
        1,
        RUN_TRIAGE,
    ),
    (
        "sb-orchestrate/src/supervisor/supervisor_verification.rs › verify → billed_stream_or_chat_text",
        1,
        RUN_VERIFY,
    ),
    (
        "sb-providers/src/agents/providers/fallback_chain/probe.rs › probe → billed_chat",
        1,
        DAEMON,
    ),
    (
        "sb-providers/src/agents/providers/selection/model_probe.rs › ask → billed_chat",
        1,
        DAEMON,
    ),
    (
        "sb-retrieval/src/vault/symbol_summarizer.rs › summarize_symbol → billed_chat",
        1,
        CHAT,
    ),
    (
        "sb-turn/src/agents/orchestrator_intervention_pipeline/loop_recovery/state_machine.rs › assess_progress → record_auxiliary_usage",
        1,
        IN_RUN,
    ),
    (
        "sb-turn/src/agents/orchestrator_intervention_pipeline/review/clarification.rs › record_usage → record_auxiliary_usage",
        1,
        IN_RUN,
    ),
    (
        "sb-unity/src/agents/style/style_analysis.rs › asked → billed_stream_or_chat_text",
        1,
        CHAT,
    ),
    (
        "sb-verify/src/agents/autonomy/progress_assessment.rs › run_progress_assessment → record_auxiliary_usage",
        1,
        IN_RUN,
    ),
];

#[test]
fn a_call_after_a_test_module_kept_in_its_own_file_is_still_seen() {
    let source = "#[cfg(test)]\nmod tests;\nfn late() {\n    billed_chat();\n}\n";
    assert_eq!(product_of(source), source);
    let inline = "fn early() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
    assert_eq!(product_of(inline), "fn early() {}\n");
}

#[test]
fn a_new_caller_fails_until_it_names_the_scope_its_call_is_debited_in() {
    let pinned: BTreeMap<String, usize> = FUNNEL_CALLERS
        .iter()
        .map(|(key, count, _)| ((*key).to_owned(), *count))
        .collect();
    assert_eq!(
        funnel_calls(),
        pinned,
        "a new call of a usage funnel: run it where a run's Budget is in scope \
         (with_run_budget) and pin it in FUNNEL_CALLERS with that scope"
    );
    // A scope that names who pays is what the call itself says.
    for (key, _, scope) in FUNNEL_CALLERS {
        let billing = match *scope {
            DAEMON | CHAT => "Billing::Ownerless",
            RUN_TRIAGE | RUN_VERIFY => "Billing::Run",
            _ => continue,
        };
        let file = key.split(" › ").next().unwrap();
        let source = std::fs::read_to_string(crates().join(file)).unwrap();
        assert!(source.contains(billing), "{key}: no longer {billing}");
    }
}
