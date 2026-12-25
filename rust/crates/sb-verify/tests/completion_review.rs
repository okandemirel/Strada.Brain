//! `src/agents/autonomy/completion-review.test.ts`.

#![allow(clippy::unwrap_used)]

mod review_common;

use review_common::*;
use sb_contracts::agents::agent_state::StepResult;
use sb_js::json::Object;
use sb_verify::agents::autonomy::completion_review::*;
use sb_verify::agents::autonomy::self_verification::VerificationState;

/// 2026-03-18T10:00:00.000Z
const START: f64 = 1_773_828_000_000.0;

fn state_of(steps: Vec<StepResult>) -> sb_contracts::agents::agent_state::AgentState {
    let mut state = agent_state("Fix runtime issue", steps);
    state.iteration = 2.0;
    state
}

fn collect(
    steps: Vec<StepResult>,
    verification_state: &VerificationState,
    chat_id: &str,
    started: f64,
    log_entries: &[ReviewLogEntry],
) -> CompletionReviewEvidence {
    collect_completion_review_evidence(&CompletionEvidenceParams {
        state: &state_of(steps),
        verification_state,
        log_entries,
        chat_id,
        task_started_at_ms: started,
        project_path: None,
    })
    .unwrap()
}

/// Evidence of a run with these successful steps, nothing verified and no log.
fn after(steps: &[(&str, &str)], touched: &[&str]) -> CompletionReviewEvidence {
    let steps = steps
        .iter()
        .map(|(tool, summary)| step(tool, true, summary, START))
        .collect();
    collect(
        steps,
        &verification(touched, None, None),
        "chat",
        START - 1000.0,
        &[],
    )
}

fn line(at: &str, ms: Option<f64>, level: &str, message: &str, chat: &str) -> ReviewLogEntry {
    let mut meta = Object::new();
    meta.insert("chatId", chat);
    ReviewLogEntry {
        timestamp: at.to_owned(),
        timestamp_ms: ms,
        level: level.to_owned(),
        message: js(message),
        meta: Some(meta),
    }
}

fn messages(evidence: &CompletionReviewEvidence) -> Vec<String> {
    evidence
        .recent_log_issues
        .iter()
        .map(|entry| entry.message.to_string_lossy())
        .collect()
}

fn review(evidence: &CompletionReviewEvidence, draft: &str, prompt: &str) -> bool {
    should_run_completion_review(evidence, &js(draft), &js(prompt)).unwrap()
}

fn deflection(evidence: &CompletionReviewEvidence, draft: &str, prompt: &str) -> Option<String> {
    build_autonomy_deflection_gate(&js(draft), evidence, &js(prompt), None).unwrap()
}

const PLAN_DRAFT: &str = "Plan to fix the pooling compile errors

1. Run dotnet_build for the solution
2. Read the failing pooling files
3. Search the package for the missing types";

#[test]
fn keeps_only_chat_scoped_warn_error_logs_after_the_latest_clean_verification() {
    let at = |second: u32| format!("2026-03-18T10:00:{second:02}.000Z");
    let log = [
        line(&at(5), None, "error", "too early", "chat-123"),
        line(&at(12), None, "info", "not severe", "chat-123"),
        line(&at(13), None, "warn", "keep me", "chat-123"),
        line(&at(14), None, "error", "other chat", "chat-456"),
    ];
    let verified = verification(
        &["src/runtime/reviewer.ts"],
        Some(true),
        Some(START + 10_000.0),
    );
    let evidence = collect(Vec::new(), &verified, "chat-123", START, &log);

    assert_eq!(messages(&evidence), ["keep me"]);
    assert!(review(&evidence, "", ""));
}

#[test]
fn judges_a_log_line_against_the_cutoff_by_its_millisecond_stamp_never_by_its_floored_second() {
    let second = "2026-03-18 10:00:10";
    let cutoff = START + 10_500.0;
    let at = |message, ms| line(second, Some(ms), "warn", message, "chat-123");
    let log = [
        at("1 ms before the cutoff", cutoff - 1.0),
        at("1 ms after the cutoff", cutoff + 1.0),
    ];
    let verified = verification(&[], Some(true), Some(cutoff));
    let evidence = collect(Vec::new(), &verified, "chat-123", cutoff - 5_000.0, &log);

    assert_eq!(messages(&evidence), ["1 ms after the cutoff"]);
}

#[test]
fn drops_a_provider_failure_a_later_step_answered_and_keeps_one_nothing_succeeded_after() {
    let drop_at = START + 20_000.0;
    let dropped = |message| {
        let mut entry = line(
            "2026-03-18 10:00:20",
            Some(drop_at),
            "error",
            message,
            "chat-123",
        );
        if let Some(meta) = &mut entry.meta {
            meta.insert("error", "503 Service Unavailable");
        }
        entry
    };
    let log = [
        dropped("Silent stream error"),
        dropped("Silent stream fallback chat failed"),
        dropped("Tool handler crashed"),
    ];
    let collected = |step_at: f64, ok: bool| {
        let steps = vec![step("file_write", ok, "Wrote notes/b.txt", step_at)];
        let state = verification(&["notes/b.txt"], Some(true), None);
        messages(&collect(steps, &state, "chat-123", drop_at - 5_000.0, &log))
    };

    assert_eq!(collected(drop_at + 1.0, true), ["Tool handler crashed"]);
    let unanswered = [
        "Silent stream error",
        "Silent stream fallback chat failed",
        "Tool handler crashed",
    ];
    assert_eq!(collected(drop_at - 1.0, true), unanswered);
    assert_eq!(collected(drop_at + 1.0, false), unanswered);
}

#[test]
fn forces_review_when_the_draft_makes_a_broad_completion_claim_after_tool_activity() {
    let evidence = after(&[("list_directory", "Listed Assets/Resources/Levels")], &[]);
    assert!(review(
        &evidence,
        "All 100 levels analyzed successfully.",
        ""
    ));
}

#[test]
fn forces_review_when_a_read_only_investigation_draft_claims_success_but_leaves_open_runtime_hypotheses()
 {
    let steps = vec![
        step("file_read", true, "Read ArrowInputSystem.cs", START),
        step("file_read", true, "Read GameRenderer.cs", START),
    ];
    let verified = verification(&[], Some(true), Some(START + 100.0));
    let evidence = collect(
        steps,
        &verified,
        "chat-open-investigation",
        START - 1000.0,
        &[],
    );
    let draft = "Build successful. Strada.Core compatible fixes are complete.

Remaining potential issues:
- ArrowInputSystem may still scan every arrow on input.
- If the freeze continues, inspect Unity Profiler CPU Usage and Call Stack.
DONE";

    assert!(review(&evidence, draft, ""));
}

#[test]
fn builds_an_autonomy_gate_when_the_draft_throws_the_next_step_back_to_the_user() {
    let evidence = after(&[("list_directory", "Listed Assets/Resources/Levels")], &[]);
    let gate = deflection(
        &evidence,
        "I checked the directory. What should I do next?",
        "",
    )
    .unwrap();
    assert!(gate.contains("[AUTONOMY REQUIRED]"));
    assert!(gate.contains("Strada must continue autonomously here."));
}

const LEVEL_STEPS: &[(&str, &str)] = &[
    ("list_directory", "Listed Assets/Resources/Levels"),
    ("file_read", "Read Level_031.asset"),
];

#[test]
fn builds_an_autonomy_gate_when_the_draft_is_only_an_internal_execution_plan() {
    let gate = deflection(&after(LEVEL_STEPS, &[]), PLAN_DRAFT, "").unwrap();
    assert!(gate.contains("[AUTONOMY REQUIRED]"));
    assert!(gate.contains("internal execution plan, tool checklist, or intake checklist"));
}

#[test]
fn builds_an_autonomy_gate_for_internal_tool_directed_checklists_even_without_a_plan_heading() {
    let evidence = after(
        &[
            ("memory_search", "Searched prior conversation memory"),
            ("git_log", "Reviewed recent commits"),
        ],
        &[],
    );
    let draft = "PLAN
Bellek taramasi yap: memory_search ile son oturumu ara.
Proje durumunu dogrula: git_log ve git_status ile son degisikliklere bak.
Gerekirse grep_search ile ilgili modulu teyit et.
Belirsizlik varsa ask_user ile tek bir soru sor ve show_plan ile onaylat.";
    let gate = deflection(&evidence, draft, "").unwrap();

    assert!(gate.contains("[AUTONOMY REQUIRED]"));
    assert!(gate.contains("tool checklist"));
}

#[test]
fn allows_an_internal_plan_draft_when_the_user_explicitly_asked_for_a_plan() {
    let evidence = after(LEVEL_STEPS, &[]);
    let prompt = "Show me the plan before you touch the code.";

    assert_eq!(deflection(&evidence, PLAN_DRAFT, prompt), None);
    assert!(!review(&evidence, PLAN_DRAFT, prompt));
}

#[test]
fn skips_completion_review_for_low_risk_non_code_mutation_footprints() {
    let evidence = after(
        &[
            ("list_directory", "Listed Temp"),
            ("file_write", "Wrote Temp/strada_autonomy_smoke.txt"),
        ],
        &["Temp/strada_autonomy_smoke.txt"],
    );
    assert!(!review(&evidence, "tamam", ""));
}

#[test]
fn skips_completion_review_for_bounded_shell_based_temp_mutations() {
    let evidence = after(
        &[
            ("list_directory", "Listed Temp"),
            ("shell_exec", "Touched Temp workspace"),
            ("glob_search", "Matched strada_autonomy_smoke.txt"),
            ("file_write", "Wrote Temp/strada_autonomy_smoke.txt"),
            ("file_read", "Read Temp/strada_autonomy_smoke.txt"),
            ("file_delete", "Deleted Temp/strada_autonomy_smoke.txt"),
        ],
        &["Temp/strada_autonomy_smoke.txt"],
    );
    let prompt = "Temp altında `strada_autonomy_smoke.txt` oluştur, içine `autonomy ok` yaz, sonra dosyayı oku ve sil.";
    assert!(!review(&evidence, "Temp görevini tamamladım.", prompt));
}

#[test]
fn keeps_completion_review_when_the_user_explicitly_requires_final_review_before_finishing() {
    let evidence = after(
        &[
            ("list_directory", "Listed docs"),
            ("file_write", "Wrote docs/result.md"),
        ],
        &["docs/result.md"],
    );
    let prompt = "Produce the result artifact and finish only after full review";

    assert!(user_explicitly_asked_for_completion_review(&js(prompt)).unwrap());
    assert!(review(&evidence, "Result finalized.", prompt));
}

#[test]
fn does_not_treat_generic_execution_plan_discussion_as_an_explicit_plan_review_request() {
    for prompt in [
        "Why did this execution plan fail?",
        "Can you explain the execution plan you used yesterday?",
    ] {
        assert!(
            !user_explicitly_asked_for_plan(&js(prompt)).unwrap(),
            "{prompt}"
        );
    }
}
