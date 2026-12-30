//! `supervisor/stopped-plan-summary.test.ts`.

use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_orchestrate::supervisor::stopped_plan_summary::{StoppedPlan, describe_stopped_plan};
use sb_values::agents::autonomy::terminal_key::TerminalKey;

use NodeStatus::{Cancelled, Failed, Ok as Done, Skipped};

// Invented plan: a bakery's weekly order sheet.
const REQUEST: &str = "Prepare the weekly flour order and the supplier invoice summary.";
const COUNT: &str = "goal_1700000000000_aaaa1111";
const ORDER: &str = "goal_1700000000000_bbbb2222";
const INVOICES: &str = "goal_1700000000000_cccc3333";

fn plan(request: &str) -> StoppedPlan {
    StoppedPlan {
        request: request.into(),
        nodes: [
            (COUNT, "Count the flour sacks left in the storeroom"),
            (ORDER, "Write the flour order for the mill"),
            (INVOICES, "Summarise this week's supplier invoices"),
        ]
        .map(|(id, task)| (id.to_owned(), task.into()))
        .to_vec(),
    }
}

fn node(id: &str, status: NodeStatus, output: &str) -> NodeResult {
    NodeResult {
        node_id: id.to_owned(),
        status,
        output: output.into(),
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: "deepseek".to_owned(),
        model: "worker".to_owned(),
        cost: 0.0,
        duration: 0.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

fn said_blocked(id: &str, reason: &str, key: Option<TerminalKey>) -> NodeResult {
    NodeResult {
        blocked_reason: Some(reason.into()),
        terminal_key: key,
        ..node(id, Failed, reason)
    }
}

fn describe(results: &[NodeResult], plan: &StoppedPlan) -> String {
    describe_stopped_plan(results, Some(plan)).to_string_lossy()
}

#[test]
fn names_every_step_by_its_task_and_never_prints_a_goal_id() {
    let text = describe(
        &[
            said_blocked(COUNT, "blocked", Some(TerminalKey::TaskStuck)),
            node(ORDER, Skipped, "Skipped: dependency failed"),
            node(INVOICES, Skipped, "Skipped: budget exhausted"),
        ],
        &plan(REQUEST),
    );
    assert_eq!(
        text,
        "Steps finished: 0 of 3.\n\n\
         Could not finish \"Count the flour sacks left in the storeroom\" (it kept trying without making progress)\n\
         Did not start \"Write the flour order for the mill\" (a step it depends on did not finish)\n\
         Did not start \"Summarise this week's supplier invoices\" (too many steps had failed, so no new step was started)"
    );
    assert!(!text.contains("goal_"));
}

#[test]
fn keeps_what_a_finished_step_reported_under_its_name() {
    let text = describe(
        &[
            node(COUNT, Done, "42 sacks left."),
            node(
                ORDER,
                Failed,
                "The mill's order form rejected the quantity field.",
            ),
            node(INVOICES, Cancelled, ""),
        ],
        &plan(REQUEST),
    );
    assert_eq!(
        text,
        "Steps finished: 1 of 3.\n\n\
         Finished \"Count the flour sacks left in the storeroom\":\n42 sacks left.\n\n\
         Could not finish \"Write the flour order for the mill\" (The mill's order form rejected the quantity field.)\n\
         Stopped \"Summarise this week's supplier invoices\" before it finished"
    );
}

#[test]
fn writes_turkish_for_a_turkish_request() {
    let text = describe(
        &[
            said_blocked(COUNT, "blocked", Some(TerminalKey::TaskStuck)),
            node(ORDER, Skipped, "Skipped: dependency failed"),
        ],
        &plan("Haftalık un siparişini ve tedarikçi fatura özetini hazırla."),
    );
    assert_eq!(
        text,
        "Tamamlanan adımlar: 0/2.\n\n\
         \"Count the flour sacks left in the storeroom\" adımı tamamlanamadı (ilerleme kaydetmeden denemeyi sürdürdü)\n\
         \"Write the flour order for the mill\" adımı başlamadı (bağlı olduğu bir adım tamamlanmadı)"
    );
}

#[test]
fn keeps_a_reason_with_content_word_for_word_machine_markers_included() {
    let text = describe(
        &[
            said_blocked(COUNT, "blocked:provider_unavailable", None),
            said_blocked(ORDER, "blocked:ask_user", None),
            node(
                INVOICES,
                Failed,
                "Required tool evidence missing: unity_playthrough\n\nWorker report: wrote two files",
            ),
        ],
        &plan(REQUEST),
    );
    assert!(text.contains(
        "Could not finish \"Count the flour sacks left in the storeroom\" (blocked:provider_unavailable)"
    ));
    assert!(
        text.contains("Could not finish \"Write the flour order for the mill\" (blocked:ask_user)")
    );
    assert!(text.contains(
        "Could not finish \"Summarise this week's supplier invoices\" \
         (Required tool evidence missing: unity_playthrough\n\nWorker report: wrote two files)"
    ));
}

#[test]
fn replaces_only_a_bare_status_word_by_the_steps_terminal_key_or_by_saying_it_gave_none() {
    let text = describe(
        &[
            NodeResult {
                terminal_key: Some(TerminalKey::MaxStepsReached),
                ..node(COUNT, Failed, "Worker failed")
            },
            node(ORDER, Failed, ""),
            node(INVOICES, Failed, "failed: the oven log was unreadable"),
        ],
        &plan(REQUEST),
    );
    assert!(text.contains("(it used every step it was allowed)"));
    assert!(text.contains("\"Write the flour order for the mill\" (it gave no reason)"));
    assert!(text.contains("(failed: the oven log was unreadable)"));
}

#[test]
fn names_a_step_the_plan_does_not_know_by_its_position_and_cuts_a_long_task() {
    let long = format!(
        "Reconcile {}against the ledger",
        "every delivery note ".repeat(12)
    );
    let text = describe(
        &[
            node("goal_1700000000000_dddd4444", Failed, "boom"),
            node(COUNT, Failed, "boom"),
        ],
        &StoppedPlan {
            request: REQUEST.into(),
            nodes: vec![(COUNT.to_owned(), long.as_str().into())],
        },
    );
    assert!(text.contains("Could not finish step 1 (boom)"));
    let named = text
        .split_once("Could not finish \"")
        .and_then(|(_, rest)| rest.split_once("\" (boom)"))
        .map(|(name, _)| name)
        .unwrap_or_default();
    assert_eq!(named.encode_utf16().count(), 120);
    assert!(named.ends_with('…'));
    assert!(!text.contains("goal_"));
}
