//! `src/agents/autonomy/visibility-boundary.test.ts`.

#![allow(clippy::unwrap_used)]

mod review_common;

use review_common::*;
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_verify::agents::autonomy::completion_review::CompletionReviewEvidence;
use sb_verify::agents::autonomy::visibility_boundary::*;

fn base_evidence() -> CompletionReviewEvidence {
    CompletionReviewEvidence {
        touched_files: Vec::new(),
        recent_failures: Vec::new(),
        recent_failures_retried_ok: false,
        recent_failure_answers: None,
        recent_log_issues: Vec::new(),
        recent_steps: Vec::new(),
        total_step_count: 0,
        inspection_step_count: 0,
        verification_step_count: 0,
        mutation_step_count: 0,
        verification_state: verification(&[], None, None),
    }
}

struct Ask<'a> {
    prompt: &'a str,
    worker: &'a str,
    visible: &'a str,
    kind: &'a str,
    evidence: CompletionReviewEvidence,
    can_inspect: bool,
    failed: bool,
    tools: &'a [&'a str],
}

impl Default for Ask<'_> {
    fn default() -> Self {
        Self {
            prompt: "",
            worker: "",
            visible: "",
            kind: "code-generation",
            evidence: base_evidence(),
            can_inspect: true,
            failed: false,
            tools: &["file_read", "file_edit"],
        }
    }
}

fn decide(ask: &Ask<'_>) -> InteractionBoundaryDecision {
    let tools: Vec<String> = ask.tools.iter().map(|&t| t.to_owned()).collect();
    decide_interaction_boundary(&InteractionBoundaryInput {
        prompt: &js(ask.prompt),
        worker_draft: &js(ask.worker),
        visible_draft: &js(ask.visible),
        task: &review_task(ask.kind, TaskComplexity::Simple, TaskCriticality::Medium),
        evidence: &ask.evidence,
        can_inspect_locally: ask.can_inspect,
        terminal_failure_reported: ask.failed,
        available_tool_names: Some(&tools),
    })
    .unwrap()
}

fn kind(decision: &InteractionBoundaryDecision) -> &'static str {
    decision.kind.as_str()
}

fn gate(decision: &InteractionBoundaryDecision) -> &str {
    decision.gate.as_deref().unwrap()
}

#[test]
fn allows_conversational_short_replies_even_when_the_task_classifier_fell_back_to_code_generation()
{
    let decision = decide(&Ask {
        prompt: "Hi there",
        worker: "Hello!",
        visible: "Hello!",
        tools: &["file_read", "grep_search"],
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "final_answer");
    assert_eq!(decision.visible_text, Some(js("Hello!")));
}

#[test]
fn keeps_locally_inspectable_project_work_internal_when_no_tool_evidence_exists_yet() {
    let decision = decide(&Ask {
        prompt: "Fix the dashboard page crash in the web portal",
        worker: "I will fix it next.",
        visible: "I will fix it next.",
        tools: &["file_read", "grep_search", "file_edit"],
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "internal_continue");
    assert!(
        gate(&decision).contains("Executable work cannot finish from a plain-text draft alone.")
    );
}

#[test]
fn treats_dynamic_tool_checklists_as_internal_orchestration_artifacts() {
    let decision = decide(&Ask {
        prompt: "Do the work",
        worker: "Execution plan:\n1. Run unity_scene_info to inspect the scene.\n2. Run custom_probe to verify the runtime state.\n3. Report the result.",
        kind: "analysis",
        tools: &["unity_scene_info", "custom_probe"],
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "internal_continue");
    assert!(gate(&decision).contains("[AUTONOMY REQUIRED]"));
}

#[test]
fn keeps_short_pending_decision_blocker_memos_internal() {
    let decision = decide(&Ask {
        prompt: "Update the auth flow in this repo",
        worker: "Pending decision: keep OAuth or switch to PAT auth before implementation.",
        failed: true,
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "internal_continue");
}

#[test]
fn does_not_surface_broad_approval_blockers_that_are_still_internal_selection_memos() {
    let decision = decide(&Ask {
        prompt: "Refactor the provider routing layer",
        worker: "Approval blocker: choose between the fast path and the replay-aware path before implementation.",
        kind: "refactoring",
        failed: true,
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "internal_continue");
}

#[test]
fn keeps_internal_inspection_memos_internal_even_when_a_terminal_failure_was_reported() {
    let decision = decide(&Ask {
        prompt: "Fix the Unity editor freeze in this project",
        worker: "I need to inspect the relevant files and run the profiler first.",
        kind: "debugging",
        failed: true,
        tools: &["file_read", "grep_search", "shell_exec"],
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "internal_continue");
    assert!(gate(&decision).contains("internal progress memo"));
}

fn after_work(draft: &str) -> InteractionBoundaryDecision {
    let mut evidence = base_evidence();
    evidence.total_step_count = 4;
    evidence.mutation_step_count = 2;
    evidence.verification_step_count = 1;
    decide(&Ask {
        prompt: "Add the win condition to the board game system",
        worker: draft,
        visible: draft,
        evidence,
        tools: &["file_read", "file_edit", "dotnet_build"],
        ..Ask::default()
    })
}

#[test]
fn surfaces_a_completion_report_that_describes_runtime_behaviour() {
    for draft in [
        "Done. Implemented the win condition: GameSystem will now check the board after every move and fire LevelComplete. Compile is clean.",
        "Added the pause menu. To try it, you should open the Main scene and press Escape to test it.",
        "Wired the HUD system; the ScoreView will read the score from the service each frame.",
    ] {
        assert_eq!(kind(&after_work(draft)), "final_answer", "{draft}");
    }
}

#[test]
fn still_holds_the_agents_own_next_step_memo_internal() {
    for draft in [
        "Edited GameSystem.cs. I still need to run the build and check the errors.",
        "Need to verify the scene wiring in Main.unity before this is done.",
        "We'll rerun the tests for the board system next.",
    ] {
        assert_eq!(kind(&after_work(draft)), "internal_continue", "{draft}");
    }
}

#[test]
fn keeps_milestone_handoff_memos_internal_instead_of_surfacing_them_as_progress_narration() {
    let decision = decide(&Ask {
        prompt: "Analyze the project fully and implement the improvement plan",
        worker: "The MainCollection fix is complete and verified. Next steps available: start on the Level Selector implementation or the Asset Inventory integration.",
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "internal_continue");
    assert!(gate(&decision).contains("hands the next step back to the user"));
}

#[test]
fn surfaces_concise_user_actionable_terminal_blockers() {
    let decision = decide(&Ask {
        prompt: "Open the configured dashboard",
        worker: "OpenAI authentication token expired. Please sign in again to continue.",
        kind: "analysis",
        can_inspect: false,
        failed: true,
        tools: &[],
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "terminal_failure");
    assert!(has(&decision.visible_text.unwrap(), "Please sign in again"));
}

#[test]
fn keeps_internal_capability_memos_for_direct_temp_tasks_internal_and_strips_reasoning_blocks() {
    let mut evidence = base_evidence();
    evidence.total_step_count = 3;
    evidence.inspection_step_count = 1;
    let decision = decide(&Ask {
        prompt: "Temp altında `strada_autonomy_smoke.txt` oluştur ve sonra sil",
        worker: "<reasoning>\nI cannot finish this.\n</reasoning>\n\nMevcut araç setimde dizin oluşturma yeteneği olmadığı için Temp klasörünü oluşturup dosya yazamıyorum.",
        kind: "analysis",
        evidence,
        failed: true,
        tools: &["file_write", "shell_exec", "list_directory"],
        ..Ask::default()
    });
    assert_eq!(kind(&decision), "internal_continue");
    assert!(gate(&decision).contains("internal capability limitation"));
    assert!(!gate(&decision).contains("<reasoning>"));
}
