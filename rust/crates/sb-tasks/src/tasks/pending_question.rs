//! `tasks/pending-question.ts`: a run that stopped to ask something.

use sb_contracts::tasks::types::TaskId;
use sb_js::JsString;

use crate::Error;
use crate::js::includes;
use crate::tasks::task_manager::TaskManager;

/// Written under the question on the task row. It survives a restart.
pub const QUESTION_NOTICE: &str =
    "Paused on a question for you. Reply here with your answer and the work continues.";
/// The same, for a run that stopped after repeated failures.
pub const GATE_QUESTION_NOTICE: &str = "Paused after repeated failures. Reply with guidance (what to change or try) and the work continues.";

/// For a campaign sprint, which nobody answers.
pub const CAMPAIGN_QUESTION_NOTICE: &str = "Paused on a question. This campaign sprint does not wait for a reply; a retried attempt is told to decide for itself.";

/// The notice a stopped run gets; `gate` for one that stopped after repeated failures.
pub fn question_notice_for(campaign_id: Option<&str>, gate: bool) -> &'static str {
    if campaign_id.is_some_and(|id| !id.is_empty()) {
        return CAMPAIGN_QUESTION_NOTICE;
    }
    if gate {
        GATE_QUESTION_NOTICE
    } else {
        QUESTION_NOTICE
    }
}

/// True when the run's reason code says a person has to answer before it can go on.
pub fn awaits_answer(reason: Option<&str>) -> bool {
    matches!(reason, Some("blocked:question" | "blocked:ask_user"))
}

/// A question's reason code, inside a stopped plan step's outcome line. Flags `i`.
pub const QUESTION_CODE_RE: &str = "ask_user|blocked:question";

/// True when a blocked task's stored text says it stopped on a question.
pub fn stopped_on_question(result: Option<&JsString>) -> bool {
    [
        QUESTION_NOTICE,
        GATE_QUESTION_NOTICE,
        CAMPAIGN_QUESTION_NOTICE,
    ]
    .iter()
    .any(|notice| result.is_some_and(|result| includes(result, notice)))
}

/// For a resubmission nobody is watching: the previous attempt asked, and no reply is coming.
pub fn unattended_note(previous_result: Option<&JsString>) -> &'static str {
    if stopped_on_question(previous_result) {
        "\n\nUNATTENDED RUN: the previous attempt stopped to ask a question. Nobody will answer \
         during this build. Take the recommended option, or else the most reasonable one, say \
         which in your report, and carry on."
    } else {
        ""
    }
}

/// Who sent the reply.
#[derive(Clone, Copy, Debug)]
pub struct ReplyFrom<'a> {
    pub channel_type: &'a str,
    pub chat_id: &'a str,
    pub user_id: Option<&'a str>,
    pub conversation_id: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Continuation {
    pub prompt: JsString,
    pub parent_id: TaskId,
}

/// The task a message answers, and the prompt that carries the work on.
///
/// # Errors
///
/// What the lookup of the open question threw.
pub fn continuation_for(
    tasks: &TaskManager,
    from: ReplyFrom<'_>,
    reply: &JsString,
) -> Result<Option<Continuation>, Error> {
    let Some(user_id) = from.user_id.filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let conversation = from
        .conversation_id
        .map(sb_js::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(from.chat_id);
    let notices = [
        &JsString::from(QUESTION_NOTICE),
        &JsString::from(GATE_QUESTION_NOTICE),
    ];
    let Some(asked) = tasks.open_question(from.channel_type, user_id, conversation, notices)?
    else {
        return Ok(None);
    };
    let mut prompt = asked.prompt.clone();
    prompt.push_str(
        "\n\nEARLIER IN THIS CONVERSATION you stopped working on the request above and asked:\n",
    );
    match &asked.result {
        Some(result) => prompt.push(result),
        None => prompt.push_str("undefined"),
    }
    prompt.push_str("\n\nThe user now replies:\n");
    prompt.push(reply);
    prompt.push_str(
        "\n\nContinue that request with this answer; work already done stands. \
         If the reply is not an answer but a new request, do the new request instead.",
    );
    prompt.push(&tasks.prior_progress_summary(&asked.id));
    Ok(Some(Continuation {
        parent_id: asked.id,
        prompt,
    }))
}
