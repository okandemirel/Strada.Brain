//! `src/agents/autonomy/progress-assessment.test.ts`.

#![allow(clippy::unwrap_used)]

mod review_common;

use review_common::{agent_state, js, step};
use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_js::JsString;
use sb_verify::agents::autonomy::progress_assessment::*;

fn state(steps: Vec<StepResult>) -> AgentState {
    let mut state = agent_state("test task", steps);
    state.iteration = 1.0;
    state
}

fn at(tool: &str, timestamp: f64) -> StepResult {
    step(tool, true, "", timestamp)
}

struct Params {
    prompt: JsString,
    state: AgentState,
    touched: f64,
    gates: f64,
    started: f64,
    draft: JsString,
}

impl Params {
    fn new(prompt: &str, started: f64) -> Self {
        Self {
            prompt: js(prompt),
            state: state(Vec::new()),
            touched: 0.0,
            gates: 0.0,
            started,
            draft: js(""),
        }
    }

    fn build(&self) -> BehavioralSnapshot {
        build_behavioral_snapshot(&BuildBehavioralSnapshotParams {
            prompt: &self.prompt,
            state: &self.state,
            touched_file_count: self.touched,
            consecutive_text_only_gates: self.gates,
            task_started_at_ms: self.started,
            draft_excerpt: &self.draft,
        })
        .unwrap()
    }
}

fn snapshot() -> BehavioralSnapshot {
    BehavioralSnapshot {
        prompt: js("fix the bug"),
        prompt_targets: Vec::new(),
        current_phase: "executing".to_owned(),
        total_step_count: 5,
        mutation_step_count: 2,
        inspection_step_count: 2,
        verification_step_count: 1,
        consecutive_text_only_gates: 0.0,
        reflection_count: 0.0,
        failed_approach_count: 0,
        consecutive_errors: 0.0,
        touched_file_count: 3.0,
        has_active_plan: true,
        last_tool_name: Some("file_write".to_owned()),
        error_velocity: ErrorVelocity::Unknown,
        time_since_last_mutation_ms: 1000.0,
        draft_excerpt: js("some draft text"),
    }
}

fn parse(text: &str) -> Option<ProgressAssessment> {
    parse_progress_assessment(&js(text))
}

fn assessed(
    verdict: Verdict,
    confidence: Confidence,
    directive: Option<&str>,
) -> ProgressAssessment {
    ProgressAssessment {
        verdict,
        confidence,
        directive: directive.map(js),
    }
}

fn request(snapshot: &BehavioralSnapshot) -> String {
    build_progress_assessment_request(snapshot).to_string_lossy()
}

fn directive_gate(assessment: &ProgressAssessment) -> String {
    build_directive_gate(assessment).to_string_lossy()
}

fn checkpoint(prompt: &str, assessment: &ProgressAssessment, files: &[&str]) -> String {
    let files: Vec<JsString> = files.iter().map(|f| js(f)).collect();
    build_stuck_checkpoint_message(&js(prompt), assessment, &files)
        .unwrap()
        .to_string_lossy()
}

fn contains_all(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "{part}\n{text}");
    }
}

#[test]
fn classifies_steps_into_mutation_inspection_and_verification() {
    let now = sb_rt::date_now();
    let mut params = Params::new("create a new module", now - 10_000.0);
    params.state = state(vec![
        at("file_read", now - 5000.0),
        at("grep_search", now - 4000.0),
        at("file_write", now - 3000.0),
        at("file_edit", now - 2000.0),
        at("dotnet_build", now - 1000.0),
    ]);
    params.touched = 2.0;
    params.gates = 1.0;
    params.draft = js("editing files");

    let snap = params.build();
    assert_eq!(snap.total_step_count, 5);
    assert_eq!(snap.mutation_step_count, 2);
    assert_eq!(snap.inspection_step_count, 2);
    assert_eq!(snap.verification_step_count, 1);
    assert_eq!(snap.consecutive_text_only_gates, 1.0);
    assert_eq!(snap.touched_file_count, 2.0);
    assert_eq!(snap.last_tool_name.as_deref(), Some("dotnet_build"));
}

#[test]
fn handles_empty_step_results() {
    let mut params = Params::new("do something", sb_rt::date_now() - 5000.0);
    params.gates = 3.0;
    let snap = params.build();
    assert_eq!(snap.total_step_count, 0);
    assert_eq!(snap.mutation_step_count, 0);
    assert_eq!(snap.inspection_step_count, 0);
    assert_eq!(snap.verification_step_count, 0);
    assert_eq!(snap.last_tool_name, None);
    assert!(snap.time_since_last_mutation_ms >= 5000.0);
}

#[test]
fn extracts_project_relative_target_hints_from_the_prompt() {
    let mut params = Params::new(
        "Temp altında `strada_autonomy_smoke.txt` oluştur ve sonra sil",
        sb_rt::date_now() - 1000.0,
    );
    params.gates = 2.0;
    params.draft = js("still analyzing");
    let targets = params.build().prompt_targets;
    assert!(targets.contains(&js("Temp")), "{targets:?}");
    assert!(
        targets.contains(&js("strada_autonomy_smoke.txt")),
        "{targets:?}"
    );
}

#[test]
fn reflects_plan_presence() {
    let mut params = Params::new("task", sb_rt::date_now());
    params.state.plan = Some(js("step 1, step 2"));
    assert!(params.build().has_active_plan);
    params.state.plan = None;
    assert!(!params.build().has_active_plan);
}

#[test]
fn truncates_prompt_and_draftexcerpt_to_200_chars() {
    let long = "a".repeat(500);
    let mut params = Params::new(&long, sb_rt::date_now());
    params.draft = js(&long);
    let snap = params.build();
    assert_eq!(snap.prompt.len(), 200);
    assert_eq!(snap.draft_excerpt.len(), 200);
}

#[test]
fn computes_timesincelastmutationms_from_last_mutation_step() {
    let now = sb_rt::date_now();
    let mut params = Params::new("task", now - 10_000.0);
    params.state = state(vec![
        at("file_read", now - 5000.0),
        at("file_write", now - 2000.0),
        at("grep_search", now - 1000.0),
    ]);
    params.touched = 1.0;
    let since = params.build().time_since_last_mutation_ms;
    assert!((1900.0..3000.0).contains(&since), "{since}");
}

#[test]
fn includes_reflectioncount_and_failedapproachcount_from_state() {
    let mut params = Params::new("task", sb_rt::date_now());
    params.state.reflection_count = 3.0;
    params.state.failed_approaches = vec![js("approach1"), js("approach2")];
    params.state.consecutive_errors = 5.0;
    let snap = params.build();
    assert_eq!(snap.reflection_count, 3.0);
    assert_eq!(snap.failed_approach_count, 2);
    assert_eq!(snap.consecutive_errors, 5.0);
}

#[test]
fn parses_valid_json_with_verdict_and_confidence() {
    assert_eq!(
        parse(r#"{"verdict":"progressing","confidence":"high"}"#),
        Some(assessed(Verdict::Progressing, Confidence::High, None))
    );
}

#[test]
fn parses_stuck_verdict_with_directive() {
    assert_eq!(
        parse(
            r#"{"verdict":"stuck","confidence":"medium","directive":"Use file_read to inspect the config"}"#
        ),
        Some(assessed(
            Verdict::Stuck,
            Confidence::Medium,
            Some("Use file_read to inspect the config")
        ))
    );
}

#[test]
fn parses_json_wrapped_in_markdown_code_block() {
    let result = parse(
        "```json\n{\"verdict\":\"stuck\",\"confidence\":\"low\",\"directive\":\"read the file\"}\n```",
    )
    .unwrap();
    assert_eq!(result.verdict, Verdict::Stuck);
    assert_eq!(result.confidence, Confidence::Low);
}

#[test]
fn extracts_json_embedded_in_surrounding_text() {
    let result = parse(
        r#"Here is my assessment: {"verdict":"progressing","confidence":"high"} as requested."#,
    )
    .unwrap();
    assert_eq!(result.verdict, Verdict::Progressing);
}

#[test]
fn returns_null_for_invalid_json() {
    assert_eq!(parse("not json at all"), None);
}

#[test]
fn returns_null_for_missing_verdict() {
    assert_eq!(parse(r#"{"confidence":"high"}"#), None);
}

#[test]
fn returns_null_for_invalid_verdict_value() {
    assert_eq!(parse(r#"{"verdict":"maybe","confidence":"high"}"#), None);
}

#[test]
fn returns_null_for_invalid_confidence_value() {
    assert_eq!(parse(r#"{"verdict":"stuck","confidence":"extreme"}"#), None);
}

#[test]
fn returns_null_for_empty_string() {
    assert_eq!(parse(""), None);
}

#[test]
fn formats_all_snapshot_fields_into_the_request() {
    contains_all(
        &request(&snapshot()),
        &[
            "User goal: fix the bug",
            "Prompt targets: none detected",
            "Phase: executing",
            "Steps: 5 total (2 mutations, 2 inspections, 1 verifications)",
            "Consecutive text-only gates: 0",
            "Reflections: 0, Failed approaches: 0",
            "Files touched: 3",
            "Has plan: true",
            "Last tool: file_write",
            "Time since last mutation: 1000ms",
            "Current draft excerpt: some draft text",
            "Is this agent making meaningful progress or stuck?",
        ],
    );
}

#[test]
fn shows_none_when_lasttoolname_is_null() {
    let mut snap = snapshot();
    snap.last_tool_name = None;
    contains_all(&request(&snap), &["Last tool: none"]);
}

#[test]
fn includes_prompt_target_hints_when_available() {
    let mut snap = snapshot();
    snap.prompt_targets = vec![js("Temp"), js("strada_autonomy_smoke.txt")];
    contains_all(
        &request(&snap),
        &["Prompt targets: Temp, strada_autonomy_smoke.txt"],
    );
}

#[test]
fn includes_directive_when_provided() {
    let gate = directive_gate(&assessed(
        Verdict::Stuck,
        Confidence::High,
        Some("Use file_read on src/config.ts"),
    ));
    contains_all(
        &gate,
        &[
            "[PROGRESS ASSESSMENT]",
            "STOP generating text-only responses.",
            "Required next action: Use file_read on src/config.ts",
            "Execute that required action before any broader repository audit",
            "act on that exact target first",
            "Do not produce another text-only analysis response.",
        ],
    );
}

#[test]
fn uses_fallback_message_when_no_directive() {
    let gate = directive_gate(&assessed(Verdict::Stuck, Confidence::Medium, None));
    contains_all(&gate, &["Use your available tools"]);
    assert!(!gate.contains("Required next action:"));
}

#[test]
fn trims_whitespace_only_directive_and_uses_fallback() {
    let gate = directive_gate(&assessed(Verdict::Stuck, Confidence::Low, Some("   ")));
    contains_all(&gate, &["Use your available tools"]);
}

#[test]
fn includes_touched_files_when_present() {
    let message = checkpoint(
        "fix bug in config",
        &assessed(
            Verdict::Stuck,
            Confidence::High,
            Some("inspect the config file"),
        ),
        &["src/config.ts", "src/index.ts"],
    );
    contains_all(
        &message,
        &[
            "Blocked checkpoint:",
            "Task: fix bug in config",
            "Assessment: stuck (high confidence)",
            "Suggested action: inspect the config file",
            "Files touched: src/config.ts, src/index.ts",
            "Reason:",
        ],
    );
}

#[test]
fn shows_none_when_no_files_touched() {
    let assessment = assessed(Verdict::Stuck, Confidence::Medium, None);
    contains_all(
        &checkpoint("some task", &assessment, &[]),
        &["Files touched: (none)"],
    );
}

#[test]
fn limits_files_to_first_5() {
    let assessment = assessed(Verdict::Stuck, Confidence::Low, None);
    let files = ["a.ts", "b.ts", "c.ts", "d.ts", "e.ts", "f.ts", "g.ts"];
    let message = checkpoint("task", &assessment, &files);
    contains_all(&message, &["a.ts, b.ts, c.ts, d.ts, e.ts"]);
    assert!(!message.contains("f.ts"));
}

#[test]
fn truncates_long_prompts_to_200_chars() {
    let assessment = assessed(Verdict::Stuck, Confidence::High, None);
    let message = checkpoint(&"x".repeat(500), &assessment, &[]);
    assert!(message.contains(&format!("Task: {}", "x".repeat(200))));
    assert!(!message.contains(&"x".repeat(201)));
}

#[test]
fn contains_key_terms_for_progress_assessment() {
    contains_all(
        PROGRESS_ASSESSMENT_SYSTEM_PROMPT,
        &[
            "progress assessor",
            "progressing",
            "stuck",
            "behavioral snapshot",
            "Return JSON only",
        ],
    );
}

#[test]
fn specifies_valid_verdict_and_confidence_values() {
    contains_all(
        PROGRESS_ASSESSMENT_SYSTEM_PROMPT,
        &[
            "\"progressing\"",
            "\"stuck\"",
            "\"high\"",
            "\"medium\"",
            "\"low\"",
        ],
    );
}

const SIX_READS: [(&str, bool); 6] = [("file_read", true); 6];

#[test]
fn names_a_successful_mutation_among_the_last_steps() {
    let steps = [
        ("file_read", true),
        ("file_edit", true),
        ("file_read", true),
    ];
    let why = stuck_verdict_contradicted_by(60.0 * 60_000.0, 1, &steps).unwrap();
    assert!(why.contains("file_edit"), "{why}");
}

#[test]
fn names_a_recent_mutation_even_when_the_last_steps_were_reads() {
    let why = stuck_verdict_contradicted_by(90_000.0, 1, &SIX_READS).unwrap();
    assert!(why.contains("90s ago"), "{why}");
}

#[test]
fn is_silent_for_a_genuine_read_only_loop() {
    assert_eq!(
        stuck_verdict_contradicted_by(20.0 * 60_000.0, 1, &SIX_READS),
        None
    );
}

#[test]
fn does_not_count_a_failed_edit_as_progress() {
    assert_eq!(
        stuck_verdict_contradicted_by(20.0 * 60_000.0, 0, &[("file_edit", false)]),
        None
    );
}

#[test]
fn a_young_task_that_never_edited_is_not_recently_edited() {
    assert_eq!(stuck_verdict_contradicted_by(5_000.0, 0, &[]), None);
}

#[test]
fn rounds_the_age_of_the_last_mutation_as_the_engine_does() {
    // Adding a half and taking the floor would say 1.
    assert_eq!(
        stuck_verdict_contradicted_by(499.999_999_999_999_94, 1, &SIX_READS).unwrap(),
        "last mutation 0s ago"
    );
    assert_eq!(
        stuck_verdict_contradicted_by(500.0, 1, &SIX_READS).unwrap(),
        "last mutation 1s ago"
    );
}
