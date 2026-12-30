//! `tasks/auto-resume.ts`: what to do with a goal tree or a mission that stopped with work left.

use sb_js::JsString;
use sb_js::number::{js_max, js_min, number_to_string as num};
use sb_values::supervisor::supervisor_feedback::{
    SupervisorFeedbackLanguage, detect_supervisor_feedback_language,
};

use crate::js::{replace, trimmed};

/// How many times a blocked goal tree is replayed without a human.
pub const MAX_AUTO_RESUMES: f64 = 3.0;
/// How many times a stalled goal is planned again from scratch.
pub const MAX_AUTO_REPLANS: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoResumeState {
    /// Replays already spent on this goal root.
    pub attempts: f64,
    /// Fresh plans already produced for this goal root.
    pub replans: f64,
    /// Nodes completed as of the previous round, for detecting a stall.
    pub previous_succeeded: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoResumeAction {
    Resume,
    Replan,
    Stop,
}

impl AutoResumeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resume => "resume",
            Self::Replan => "replan",
            Self::Stop => "stop",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AutoResumeDecision {
    pub action: AutoResumeAction,
    /// Said out loud in the log, because a run that changes course has to say why.
    pub reason: String,
}

/// Replay while rounds still finish nodes, plan again once they do not, then stop.
pub fn decide_auto_resume(state: AutoResumeState, succeeded: f64) -> AutoResumeDecision {
    let decision = |action, reason| AutoResumeDecision { action, reason };
    if state.attempts >= MAX_AUTO_RESUMES {
        return decision(
            AutoResumeAction::Stop,
            format!(
                "already replayed {} times without finishing; stopping so a person can look",
                num(state.attempts)
            ),
        );
    }

    let first_block = state.attempts == 0.0;
    let made_progress = succeeded > state.previous_succeeded;
    if first_block || made_progress {
        return decision(
            AutoResumeAction::Resume,
            if first_block {
                "first block on this goal; the failed nodes are worth one retry".to_owned()
            } else {
                format!(
                    "progress since the last round ({} -> {} nodes complete)",
                    num(state.previous_succeeded),
                    num(succeeded)
                )
            },
        );
    }

    if state.replans < MAX_AUTO_REPLANS {
        return decision(
            AutoResumeAction::Replan,
            format!(
                "the last round completed no new nodes ({} of them, same as before), \
                 so the plan is what changes, not the number of attempts",
                num(succeeded)
            ),
        );
    }

    decision(
        AutoResumeAction::Stop,
        format!(
            "{} fresh plans produced nothing new either; the obstacle is not the plan, so a \
             person can look",
            num(state.replans)
        ),
    )
}

/// How the executor picks a blocked goal back up on its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GoalResumeNext {
    pub action: GoalResumeKind,
    /// Which replay, or which fresh plan, of this mission it is: 1 for the first.
    pub attempt: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalResumeKind {
    Resume,
    Replan,
}

fn goal_resume_sentence(next: GoalResumeNext, language: SupervisorFeedbackLanguage) -> String {
    let attempt = num(next.attempt);
    let replan = next.action == GoalResumeKind::Replan;
    match language {
        SupervisorFeedbackLanguage::Tr if replan => format!(
            "Son deneme yeni bir adım bitirmediği için kalan iş otomatik olarak yeniden \
             planlanıyor (yeni plan {attempt}); tamamlanan adımlar korunuyor."
        ),
        SupervisorFeedbackLanguage::Tr => format!(
            "İş otomatik olarak yeniden deneniyor (otomatik deneme {attempt}); tamamlanan \
             adımlar korunuyor."
        ),
        SupervisorFeedbackLanguage::En if replan => format!(
            "The last retry finished no new step, so the unfinished work is being planned again \
             automatically (new plan {attempt}); finished steps are kept."
        ),
        SupervisorFeedbackLanguage::En => format!(
            "Retrying automatically now (automatic retry {attempt}); finished steps are kept."
        ),
    }
}

/// Every sentence `goal_resume_sentence` writes, for `strip_retry_machinery`.
const GOAL_RESUME_SENTENCE_RE: &str = r"(?:Retrying automatically now|The last retry finished no new step|İş otomatik olarak yeniden deneniyor|Son deneme yeni bir adım bitirmediği için)[^\n]*";

/// A blocked goal's message, ending with what the executor does next when it picks the goal
/// back up itself.
pub fn with_goal_resume(
    message: &JsString,
    next: Option<GoalResumeNext>,
    request: &JsString,
) -> JsString {
    let Some(next) = next else {
        return message.clone();
    };
    let sentence = goal_resume_sentence(next, detect_supervisor_feedback_language(request));
    if trimmed(message).is_empty() {
        return sentence.as_str().into();
    }
    let mut out = message.clone();
    out.push_str("\n\n");
    out.push_str(&sentence);
    out
}

/// What the user reads when the retry the block message promised was not submitted.
pub const RESUME_NOT_STARTED_NOTICE: &str = "The automatic retry above could not be started, and this task is still blocked. \
     Nothing is running for it. Send instructions or retry it yourself.";

/// Submit the resume the block message promised, and say so when none started. Returns whether
/// something was submitted. `explain` and `report` are best-effort.
pub fn submit_promised_resume<T, E>(
    submit: impl FnOnce() -> Result<Option<T>, E>,
    explain: impl FnOnce(&str) -> Result<(), E>,
    report: impl FnOnce(E) -> Result<(), E>,
) -> bool {
    let submitted = match submit() {
        Ok(task) => task.is_some(),
        Err(error) => {
            // Logging is best-effort.
            let _ = report(error);
            false
        }
    };
    if !submitted {
        // Visibility is best-effort.
        let _ = explain(RESUME_NOT_STARTED_NOTICE);
    }
    submitted
}

/// How many mission-level retries may run before the failure is escalated to the person.
pub const MAX_MISSION_RETRIES: f64 = 10.0;

/// The keep-alive's OWN sentences, removed wherever a task's result is fed back to a model.
pub fn strip_retry_machinery(text: &JsString) -> JsString {
    let mut out = text.units().to_vec();
    for (source, flags) in [
        (r"Reaped:[^.]*\.", "g"),
        (r"Auto-retry \d+\/\d+ in ~\d+s\.?", "g"),
        (
            r"Restart re-arm — failure retries still at \d+\/\d+\.?",
            "g",
        ),
        // The re-arm's own reason, which is the scheduler describing itself.
        (
            r"(?:could not resubmit after backoff —\s*)?keep-alive re-armed after restart(?:\s*—[^.]*)?\.?",
            "gi",
        ),
        (r"Transient failure —\s*", "g"),
        (GOAL_RESUME_SENTENCE_RE, "g"),
        (r"^[\s.—-]+|[\s—-]+$", "g"),
    ] {
        out = replace(&out, source, flags, "");
    }
    trimmed(&JsString::from_units(out))
}

/// Backoff between mission retries: 30s doubling, capped at 10 minutes.
pub fn mission_retry_backoff_ms(attempt: f64) -> f64 {
    js_min(30_000.0 * 2_f64.powf(js_max(0.0, attempt)), 600_000.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissionAction {
    Retry,
    Report,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MissionKeepAliveDecision {
    pub action: MissionAction,
    pub attempt: f64,
    pub backoff_ms: f64,
    /// Why, when the action is `Report`: this text reaches the channel verbatim.
    pub report_reason: Option<String>,
}

/// Whether an exhausted-looking failure keeps going or escalates.
pub fn decide_mission_keep_alive(attempt: f64, budget_exceeded: bool) -> MissionKeepAliveDecision {
    let report = |reason| MissionKeepAliveDecision {
        action: MissionAction::Report,
        attempt,
        backoff_ms: 0.0,
        report_reason: Some(reason),
    };
    if budget_exceeded {
        return report(format!(
            "Budget limit reached after {} automatic retries — stopping is the contract, not a \
             crash.",
            num(attempt)
        ));
    }
    if attempt >= MAX_MISSION_RETRIES {
        return report(format!(
            "Persistently failing after {} automatic retries; this needs a human decision before \
             work can continue.",
            num(MAX_MISSION_RETRIES)
        ));
    }
    MissionKeepAliveDecision {
        action: MissionAction::Retry,
        attempt,
        backoff_ms: mission_retry_backoff_ms(attempt),
        report_reason: None,
    }
}
