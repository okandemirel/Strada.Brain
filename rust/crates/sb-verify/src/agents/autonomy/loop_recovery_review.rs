//! `agents/autonomy/loop-recovery-review.ts`: the request to the loop recovery reviewer and the
//! reading of its reply.

use sb_js::JsString;
use sb_js::json::{Value, parse_js};
use sb_js::number::number_to_string;

use super::review_reply::{format_list, json_candidates};
use super::review_text::{join, js, trim};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopRecoveryDecisionKind {
    ContinueLocal,
    ReplanLocal,
    DelegateAnalysis,
    DelegateCodeReview,
    Blocked,
}

impl LoopRecoveryDecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ContinueLocal => "continue_local",
            Self::ReplanLocal => "replan_local",
            Self::DelegateAnalysis => "delegate_analysis",
            Self::DelegateCodeReview => "delegate_code_review",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoopRecoveryReviewDecision {
    /// Whatever the reply held; it is not checked against the kinds.
    pub decision: Option<Value>,
    pub reason: Option<JsString>,
    pub recommended_next_action: Option<JsString>,
    pub delegation_task: Option<JsString>,
    pub summary: Option<JsString>,
    /// The reviewer could not be reached: the decision is the fallback, not a judgement.
    pub review_unavailable: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoopRecoveryBrief {
    pub fingerprint: JsString,
    pub latest_reason: Option<JsString>,
    pub verifier_summary: Option<JsString>,
    pub required_actions: Vec<JsString>,
    pub recent_tool_summaries: Vec<JsString>,
    pub touched_files: Vec<JsString>,
    pub recent_user_facing_progress: Vec<JsString>,
    pub recovery_episode: f64,
    pub available_delegations: Vec<JsString>,
}

/// The `opts` of the request.
#[derive(Clone, Copy, Debug, Default)]
pub struct LoopRecoveryReviewOptions {
    pub daemon_mode: bool,
    pub max_recovery_episodes: Option<f64>,
}

pub const LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT: &str = r#"You are Strada Brain's loop recovery reviewer.
Your job is to detect repeated internal control loops and choose the safest recovery path.

Allowed decisions:
- "continue_local": only when you can point to one concrete next action that has not already been tried.
- "replan_local": the worker should create a meaningfully different plan now.
- "delegate_analysis": ask a helper agent for root-cause analysis.
- "delegate_code_review": ask a helper agent for code-level review of touched files.
- "blocked": stop with an honest checkpoint because recovery is truly exhausted.

Rules:
- Prefer replan_local over continue_local when the same verifier or clarification reason keeps repeating.
- Prefer delegation on later recovery episodes when delegation is available.
- Use blocked ONLY as absolute last resort when ALL of these are true:
  (a) recovery episode is at or beyond the configured maximum
  (b) no delegation options are available
  (c) replan has already been tried without progress
- In daemon or autonomous mode, strongly prefer replan_local or delegation over blocked.

Return JSON only:
{"decision":"continue_local"|"replan_local"|"delegate_analysis"|"delegate_code_review"|"blocked","reason":"short reason","recommendedNextAction":"concrete next action when relevant","delegationTask":"task text for the delegated worker when relevant","summary":"short checkpoint or diagnosis summary"}"#;

pub fn build_loop_recovery_review_request(
    brief: &LoopRecoveryBrief,
    opts: Option<&LoopRecoveryReviewOptions>,
) -> JsString {
    let none: JsString = "(none)".into();
    let section = |title: &str, items: &[JsString]| js!(title, ":\n", format_list(items, "(none)"));
    let max = opts.and_then(|o| o.max_recovery_episodes).unwrap_or(5.0);
    let daemon = if opts.is_some_and(|o| o.daemon_mode) {
        "YES — prefer replan over blocked"
    } else {
        "no"
    };
    let delegations = if brief.available_delegations.is_empty() {
        none.clone()
    } else {
        join(&brief.available_delegations, ", ")
    };
    let lines: Vec<JsString> = vec![
        "Evaluate the repeated control-loop evidence and choose the next recovery action.".into(),
        "".into(),
        js!("Loop fingerprint: ", brief.fingerprint),
        js!("Recovery episode: ", number_to_string(brief.recovery_episode)),
        js!("Max recovery episodes: ", number_to_string(max)),
        js!("Daemon/autonomous mode: ", daemon),
        js!(
            "Latest reason: ",
            brief.latest_reason.as_ref().unwrap_or(&none)
        ),
        js!(
            "Verifier memory: ",
            brief.verifier_summary.as_ref().unwrap_or(&none)
        ),
        "".into(),
        section("Required verifier actions", &brief.required_actions),
        "".into(),
        section("Recent tool evidence", &brief.recent_tool_summaries),
        "".into(),
        section("Touched files", &brief.touched_files),
        "".into(),
        section(
            "Recent user-facing progress summaries",
            &brief.recent_user_facing_progress,
        ),
        "".into(),
        js!("Available delegations: ", delegations),
        "".into(),
        "Choose continue_local only if there is a novel, concrete verification or evidence-gathering action.".into(),
        "Choose blocked only if recovery is exhausted and another internal pass would just repeat the loop.".into(),
    ];
    join(&lines, "\n")
}

/// The first candidate that is JSON, whatever it is. A reply of `null` reads as no decision.
pub fn parse_loop_recovery_review_decision(text: &JsString) -> Option<Value> {
    let parsed = json_candidates(&trim(text))
        .iter()
        .find_map(|candidate| parse_js(candidate).ok())?;
    (parsed != Value::Null).then_some(parsed)
}

pub fn sanitize_loop_recovery_review_decision(
    decision: Option<&Value>,
) -> Option<LoopRecoveryReviewDecision> {
    let decision = decision.filter(|d| match d {
        Value::Null | Value::Undefined => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    })?;
    let text = |name: &str, most: i64| {
        decision
            .get(name)
            .and_then(Value::as_str)
            .map(|s| trim(s).slice(0, Some(most)))
    };
    Some(LoopRecoveryReviewDecision {
        decision: decision.get("decision").cloned(),
        reason: text("reason", 220),
        recommended_next_action: text("recommendedNextAction", 220),
        delegation_task: text("delegationTask", 600),
        summary: text("summary", 220),
        review_unavailable: None,
    })
}
