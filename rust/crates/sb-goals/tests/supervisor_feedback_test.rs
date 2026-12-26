//! `supervisor/supervisor-feedback.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::goals::types::GoalStatus;
use sb_goals::supervisor::supervisor_feedback::*;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, SupervisorResult,
    TaggedGoalNode,
};
use sb_js::JsString;
use sb_js::json::Value;
use support::kit::goal;

use SupervisorFeedbackLanguage::{En, Tr};

fn js(text: &str) -> JsString {
    text.into()
}

fn lossy(text: &JsString) -> String {
    text.to_string_lossy()
}

fn node(id: &str, task: &str, provider: &str) -> TaggedGoalNode {
    TaggedGoalNode {
        node: goal(id, None, task, 0.0, GoalStatus::Pending),
        capability_profile: CapabilityProfile {
            primary: vec![CapabilityTag::CodeGen],
            preference: Preference::Quality,
            confidence: 0.8,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: Some(provider.to_owned()),
        assigned_model: None,
    }
}

fn a_node(task: &str) -> TaggedGoalNode {
    node("node-1", task, "alpha")
}

fn language(task: &str) -> SupervisorFeedbackLanguage {
    detect_supervisor_feedback_language(&js(task))
}

#[test]
fn returns_en_for_a_plain_english_task() {
    assert_eq!(language("Fix the login bug"), En);
}

#[test]
fn returns_tr_when_task_contains_turkish_letter_g_breve() {
    assert_eq!(language("değişkeni güncelle"), Tr);
}

#[test]
fn returns_tr_when_task_contains_turkish_trigger_word_hata() {
    assert_eq!(language("hata bul ve düzelt"), Tr);
}

#[test]
fn returns_en_for_empty_string() {
    assert_eq!(language(""), En);
}

fn normalized(markdown: &str) -> String {
    lossy(&normalize_supervisor_progress_markdown(&js(markdown)))
}

#[test]
fn strips_bold_markers() {
    assert_eq!(normalized("**Stage:** planning"), "Stage: planning");
}

#[test]
fn strips_leading_list_markers() {
    assert_eq!(
        normalized("- first item\n- second item"),
        "first item\nsecond item"
    );
}

#[test]
fn returns_trimmed_string() {
    assert_eq!(normalized("  **hello**  "), "hello");
}

#[test]
fn returns_a_deterministic_string_containing_the_root_id() {
    assert!(supervisor_summary_shape_id("root-abc").contains("root-abc"));
}

#[test]
fn returns_different_values_for_different_root_ids() {
    assert_ne!(
        supervisor_summary_shape_id("a"),
        supervisor_summary_shape_id("b")
    );
}

#[test]
fn returns_a_deterministic_string_containing_the_node_id() {
    assert!(supervisor_node_shape_id("node-42").contains("node-42"));
}

#[test]
fn returns_different_values_for_different_node_ids() {
    assert_ne!(supervisor_node_shape_id("x"), supervisor_node_shape_id("y"));
}

#[test]
fn english_task_language_en_non_empty_narrative_markdown_contains_stage() {
    let result = build_supervisor_activation_narrative(&js("Refactor the auth module"));
    assert_eq!(result.language, En);
    assert!(!result.narrative.is_empty());
    assert!(lossy(&result.markdown).contains("**Stage:**"));
}

#[test]
fn turkish_task_language_tr_markdown_contains_asama() {
    let result = build_supervisor_activation_narrative(&js("hata bul"));
    assert_eq!(result.language, Tr);
    assert!(lossy(&result.markdown).contains("**Aşama:**"));
}

fn notice(task: &str, message: &str) -> FallbackNotice {
    build_supervisor_fallback_notice(&js(task), &js(message)).unwrap()
}

#[test]
fn tells_the_user_in_one_sentence_and_the_record_names_the_error() {
    let result = notice("Refactor the auth module", "planner timed out");
    let sentence = lossy(&result.sentence);
    assert_eq!(result.language, En);
    assert_eq!(
        sentence,
        "Planning across several agents failed, so one agent is handling this request on its own."
    );
    assert_eq!(sentence.matches(['.', ';', '!', '?']).count(), 1);
    assert!(!sentence.contains("planner timed out"));
    assert_eq!(
        lossy(&result.note),
        "Supervisor failed; one agent takes the request over. Error: planner timed out"
    );
}

#[test]
fn answers_a_turkish_request_in_turkish() {
    let result = notice("hata bul ve düzelt", "zaman aşımı");
    assert_eq!(result.language, Tr);
    assert_eq!(
        lossy(&result.sentence),
        "Birden fazla ajanla planlama hata verdi; bu isteği tek bir ajan yürütüyor."
    );
    assert_eq!(
        lossy(&result.note),
        "Supervisor hata verdi; isteği tek bir ajan devralıyor. Hata: zaman aşımı"
    );
}

#[test]
fn keeps_the_errors_first_line_masks_a_secret_before_cutting_it_and_caps_its_length() {
    // Built from two pieces: no committed text is shaped like a key.
    let key = format!("sk-{}{}", "ant-api03-", "a".repeat(40));
    let result = notice(
        "Refactor the auth module",
        &format!("401: key {key} rejected\n    at stack frame"),
    );
    let note = lossy(&result.note);
    assert_eq!(
        note,
        "Supervisor failed; one agent takes the request over. Error: 401: key [REDACTED_OPENAI_KEY] rejected"
    );
    assert!(!note.contains(&key));

    let long = notice("Refactor the auth module", &"x".repeat(500));
    let note = lossy(&long.note);
    let (_, detail) = note.split_once("Error: ").unwrap();
    assert_eq!(detail.encode_utf16().count(), 200);
    assert!(detail.ends_with('…'));
}

#[test]
fn names_a_thrown_non_error_and_says_when_there_was_no_message() {
    assert_eq!(
        lossy(&notice("Refactor the auth module", "provider refused").note),
        "Supervisor failed; one agent takes the request over. Error: provider refused"
    );
    assert_eq!(
        lossy(&notice("Refactor the auth module", "").note),
        "Supervisor failed; one agent takes the request over. Error: (no message)"
    );
}

fn plan(task: &str, nodes: &[TaggedGoalNode], waves: f64, fallback: bool) -> CanvasNarrative {
    build_supervisor_plan_narrative(PlanParams {
        task: &js(task),
        node_count: nodes.len() as f64,
        nodes,
        total_waves: waves,
        fallback,
    })
}

#[test]
fn english_task_3_nodes_2_waves_en_narrative_mentions_3_tasks_markdown_has_stage_canvas_summary_non_empty()
 {
    let nodes = [
        node("n1", "task one", "alpha"),
        node("n2", "task two", "beta"),
        node("n3", "task three", "alpha"),
    ];
    let result = plan("Build the pipeline", &nodes, 2.0, false);
    assert_eq!(result.language, En);
    assert!(lossy(&result.narrative).contains("3 tasks"));
    assert!(lossy(&result.markdown).contains("**Stage:**"));
    assert!(!result.canvas_summary.is_empty());
}

#[test]
fn says_when_decomposition_fell_back_to_one_node_it_used_to_be_silent_2026_09_10() {
    let nodes = [node("n1", "the whole thing", "alpha")];
    let en = plan("Build the pipeline", &nodes, 1.0, true);
    assert!(
        lossy(&en.markdown)
            .contains("Decomposition failed on both attempts: the WHOLE task runs as one node")
    );
    let tr = plan("Boru hattını kur", &nodes, 1.0, true);
    assert!(lossy(&tr.markdown).contains("Ayrıştırma iki denemede de başarısız oldu"));
    let plain = plan("Build the pipeline", &nodes, 1.0, false);
    assert!(!lossy(&plain.markdown).contains("Decomposition failed"));
}

#[test]
fn turkish_task_language_tr_markdown_has_asama() {
    let result = plan("görevleri dağıt", &[a_node("görev bir")], 1.0, false);
    assert_eq!(result.language, Tr);
    assert!(lossy(&result.markdown).contains("**Aşama:**"));
}

#[test]
fn empty_nodes_array_does_not_throw_summarize_providers_returns_unassigned() {
    let result = plan("Run a pipeline", &[], 0.0, false);
    assert!(lossy(&result.narrative).contains("unassigned"));
}

fn wave(task: &str, total: f64, nodes: &[TaggedGoalNode]) -> CanvasNarrative {
    build_supervisor_wave_narrative(WaveParams {
        task: &js(task),
        wave_index: 0.0,
        total_waves: total,
        nodes,
    })
}

#[test]
fn english_wave_index_0_total_waves_3_2_nodes_narrative_mentions_wave_1_3_markdown_has_correct_wave_info()
 {
    let nodes = [node("n1", "alpha", "alpha"), node("n2", "beta", "alpha")];
    let result = wave("Execute the plan", 3.0, &nodes);
    assert_eq!(result.language, En);
    assert!(lossy(&result.narrative).contains("wave 1/3"));
    assert!(lossy(&result.markdown).contains("Wave 1/3"));
}

#[test]
fn total_waves_0_uses_math_max_0_1_1_does_not_divide_by_zero_returns_valid_strings() {
    let result = wave("Run something", 0.0, &[]);
    assert!(lossy(&result.narrative).contains("1/1"));
    assert!(!result.markdown.is_empty());
    assert!(!result.canvas_summary.is_empty());
}

#[test]
fn nodes_english_canvas_summary_contains_ready_tasks() {
    let result = wave("Run the pipeline", 2.0, &[]);
    assert!(lossy(&result.canvas_summary).contains("ready tasks"));
}

#[test]
fn english_language_en_all_three_fields_non_empty() {
    let result = build_supervisor_verification_narrative(&js("Verify the output"));
    assert_eq!(result.language, En);
    assert!(!result.narrative.is_empty());
    assert!(!result.markdown.is_empty());
    assert!(!result.canvas_summary.is_empty());
}

#[test]
fn turkish_language_tr() {
    let result = build_supervisor_verification_narrative(&js("çıktıyı doğrula"));
    assert_eq!(result.language, Tr);
}

fn completion(task: &str, verified: Option<(f64, f64)>) -> SummaryNarrative {
    let result = SupervisorResult {
        success: false,
        output: JsString::new(),
        total_nodes: 4.0,
        succeeded: 3.0,
        failed: 1.0,
        blocked: 0.0,
        skipped: 0.0,
        total_cost: 0.0,
        total_duration: 0.0,
        node_results: Vec::new(),
        partial: true,
        verification: None,
    };
    let verification = verified.map(|(verified, candidates)| Verification {
        verified,
        candidates,
        scope_label: None,
    });
    build_supervisor_completion_narrative(&js(task), &result, verification.as_ref())
}

#[test]
fn english_result_narrative_mentions_3_4_canvas_summary_mentions_succeeded_3_4() {
    let result = completion("Build everything", None);
    assert_eq!(result.language, En);
    assert!(lossy(&result.narrative).contains("3/4"));
    assert!(lossy(&result.canvas_summary).contains("Succeeded: 3/4"));
}

#[test]
fn turkish_canvas_summary_in_turkish_contains_basarili() {
    let result = completion("hata düzelt", None);
    assert_eq!(result.language, Tr);
    assert!(lossy(&result.canvas_summary).contains("Başarılı"));
}

#[test]
fn names_how_many_nodes_were_independently_verified_and_never_claims_a_verified_result_when_none_were()
 {
    let none = lossy(&completion("Build everything", None).narrative);
    assert!(!none.contains("verified result"));
    assert!(none.contains("no node was independently verified"));

    let zero = completion("Build everything", Some((0.0, 3.0)));
    assert!(lossy(&zero.narrative).contains("no node was independently verified"));

    let some = completion("Build everything", Some((2.0, 3.0)));
    assert!(lossy(&some.narrative).contains("2 of 3 nodes independently verified"));

    let tr = lossy(&completion("hata düzelt", Some((0.0, 3.0))).narrative);
    assert!(!tr.contains("doğrulanmış sonucu"));
    assert!(tr.contains("bağımsız doğrulanan düğüm yok"));
}

fn abort(task: &str, reason: &str) -> SummaryNarrative {
    build_supervisor_abort_narrative(&js(task), &js(reason))
}

#[test]
fn english_short_reason_narrative_contains_the_reason_canvas_summary_contains_supervisor_interrupted()
 {
    let result = abort("Run the pipeline", "budget exceeded");
    assert_eq!(result.language, En);
    assert!(lossy(&result.narrative).contains("budget exceeded"));
    assert!(lossy(&result.canvas_summary).contains("Supervisor interrupted"));
}

#[test]
fn reason_longer_than_140_chars_gets_truncated_no_throw_narrative_length_reasonable() {
    let long = "x".repeat(200);
    let result = abort("Do work", &long);
    assert!(result.narrative.len() < 500);
    assert!(!lossy(&result.narrative).contains(&long));
}

#[test]
fn turkish_task_language_tr() {
    assert_eq!(abort("için görevi durdur", "zaman aşımı").language, Tr);
}

fn told(
    task: &str,
    node: &TaggedGoalNode,
    status: CanvasTaskStatus,
    reason: Option<&str>,
) -> Narrative {
    build_supervisor_node_narrative(&js(task), node, status, reason.map(js).as_ref())
}

#[test]
fn status_running_english_narrative_contains_started_running() {
    let result = told(
        "Compile assets",
        &a_node("bundle files"),
        CanvasTaskStatus::Running,
        None,
    );
    assert_eq!(result.language, En);
    assert!(lossy(&result.narrative).contains("started running"));
}

#[test]
fn status_done_turkish_task_language_tr_narrative_in_turkish() {
    let result = told(
        "dosya düzelt",
        &node("node-1", "dosya güncelle", "beta"),
        CanvasTaskStatus::Done,
        None,
    );
    assert_eq!(result.language, Tr);
    let narrative = lossy(&result.narrative);
    assert!(narrative.contains("tamamlama") || narrative.contains("bitti"));
}

#[test]
fn status_failed_with_reason_narrative_contains_the_reason() {
    let result = told(
        "Run tests",
        &a_node("unit test"),
        CanvasTaskStatus::Failed,
        Some("timeout error"),
    );
    assert!(lossy(&result.narrative).contains("timeout error"));
}

#[test]
fn status_failed_with_no_reason_no_crash_narrative_does_not_contain_reason() {
    let result = told(
        "Run tests",
        &a_node("unit test"),
        CanvasTaskStatus::Failed,
        None,
    );
    assert!(!lossy(&result.narrative).contains("Reason:"));
}

#[test]
fn status_pending_default_returns_valid_narrative() {
    let result = told(
        "Lint code",
        &a_node("eslint check"),
        CanvasTaskStatus::Pending,
        None,
    );
    assert_eq!(result.language, En);
    assert!(!result.narrative.is_empty());
}

#[test]
fn status_skipped_narrative_mentions_skipped() {
    let result = told(
        "Deploy service",
        &a_node("smoke test"),
        CanvasTaskStatus::Skipped,
        None,
    );
    assert!(lossy(&result.narrative).contains("skipped"));
}

fn canvas_plan() -> sb_contracts::dashboard::workspace_events::CanvasAgentDraw {
    let nodes = [
        node("n1", "first task", "alpha"),
        node("n2", "second task", "alpha"),
    ];
    build_supervisor_canvas_plan("root-xyz", &nodes, &js("Plan summary"))
}

#[test]
fn returns_object_with_action_draw_shapes_array_including_summary_shape_and_one_shape_per_node() {
    let result = canvas_plan();
    assert_eq!(result.action.as_str(), "draw");
    assert_eq!(result.shapes.len(), 3);
}

#[test]
fn summary_shape_has_id_matching_supervisor_summary_shape_id_root_id() {
    assert_eq!(
        canvas_plan().shapes[0].id,
        supervisor_summary_shape_id("root-xyz")
    );
}

#[test]
fn node_shapes_have_ids_matching_supervisor_node_shape_id_node_id() {
    let result = canvas_plan();
    assert_eq!(result.shapes[1].id, supervisor_node_shape_id("n1"));
    assert_eq!(result.shapes[2].id, supervisor_node_shape_id("n2"));
}

fn color(tone: SummaryTone) -> Option<Value> {
    build_supervisor_canvas_summary_update("r1", &js("All done"), tone).shapes[0]
        .props
        .get("color")
        .cloned()
}

#[test]
fn tone_success_shape_props_color_is_a6e3a1() {
    assert_eq!(color(SummaryTone::Success), Some(Value::from("#a6e3a1")));
}

#[test]
fn tone_error_shape_props_color_is_f38ba8() {
    assert_eq!(color(SummaryTone::Error), Some(Value::from("#f38ba8")));
}

#[test]
fn no_tone_default_color_89b4fa() {
    assert_eq!(color(SummaryTone::default()), Some(Value::from("#89b4fa")));
}

#[test]
fn returns_update_action_with_a_task_card_shape_for_the_node() {
    let node = node("n99", "compile shaders", "gamma");
    let result = build_supervisor_canvas_node_update(&node, CanvasTaskStatus::Running);
    assert_eq!(result.action.as_str(), "update");
    assert_eq!(result.shapes.len(), 1);
    assert_eq!(result.shapes[0].id, supervisor_node_shape_id("n99"));
    assert_eq!(
        result.shapes[0].props.get("status"),
        Some(&Value::from("running"))
    );
}

#[test]
fn pending_status_includes_w_h_dimensions_in_shape_props() {
    let node = node("n10", "lint check", "alpha");
    let result = build_supervisor_canvas_node_update(&node, CanvasTaskStatus::Pending);
    assert!(result.shapes[0].props.get("w").is_some());
    assert!(result.shapes[0].props.get("h").is_some());
}

#[test]
fn non_pending_status_does_not_include_w_h_dimensions() {
    let node = node("n11", "deploy", "alpha");
    let result = build_supervisor_canvas_node_update(&node, CanvasTaskStatus::Done);
    assert!(result.shapes[0].props.get("w").is_none());
    assert!(result.shapes[0].props.get("h").is_none());
}
