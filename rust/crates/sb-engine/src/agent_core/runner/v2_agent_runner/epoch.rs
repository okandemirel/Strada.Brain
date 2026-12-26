//! What a budget stop and an epoch boundary write down, and the continuation of a cut turn.

use std::rc::Rc;

use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agents::agent_state::AgentState;
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_session::agents::message::Message;
use sb_turn::agents::orchestrator_loop_shared::{
    MAX_TOKENS_CONTINUATION_GATE, push_continuation_messages,
};

use crate::agent_core::runner::agent_runner::AgentRunRequest;
use crate::agent_core::runner::orchestrator_port::{
    BudgetCheckpointParams, EpochCheckpointParams, RunSetup,
};

/// What the run spent, the cap it was under and the files it had touched.
pub(super) fn budget_checkpoint(
    request: &AgentRunRequest,
    budget: &Rc<dyn Budget>,
    touched_files: &[String],
) -> BudgetCheckpointParams {
    BudgetCheckpointParams {
        task_id: task_id(request),
        chat_id: request.chat_id.clone(),
        user_id: truthy(&request.user_id),
        channel_type: Some(request.channel_type.clone()),
        conversation_id: truthy(&request.conversation_id),
        last_user_message: request.prompt.clone(),
        used: budget.spent_output_tokens(),
        budget: budget.output_token_cap(),
        touched_files: touched_files.iter().take(100).cloned().collect(),
    }
}

/// The rolling checkpoint of a continued epoch.
pub(super) fn rolling_checkpoint(
    request: &AgentRunRequest,
    state: &AgentState,
    epoch: f64,
) -> Result<EpochCheckpointParams, sb_js::JsError> {
    Ok(EpochCheckpointParams {
        task_id: task_id(request),
        chat_id: request.chat_id.clone(),
        user_id: truthy(&request.user_id),
        channel_type: Some(request.channel_type.clone()),
        conversation_id: truthy(&request.conversation_id),
        last_user_message: request.prompt.clone(),
        epoch,
        touched_files: mutated_files(state)?,
    })
}

fn task_id(request: &AgentRunRequest) -> String {
    request
        .task_run_id
        .clone()
        .unwrap_or_else(|| request.chat_id.clone())
}

fn truthy(value: &Option<String>) -> Option<String> {
    value.clone().filter(|v| !v.is_empty())
}

fn fixed(source: &str, flags: &str) -> Result<RegExp, sb_js::JsError> {
    RegExp::from_str(source, flags)
}

/// The paths named in the summaries of the epoch's successful mutation steps, the first
/// hundred, each once.
fn mutated_files(state: &AgentState) -> Result<Vec<JsString>, sb_js::JsError> {
    let mutation = fixed(
        "^(file_write|file_edit|file_create|file_delete|file_rename|unity_generate_|strada_create_)",
        "",
    )?;
    let path = fixed(r"[\w][\w./-]*\.[A-Za-z0-9]{1,10}", "g")?;
    let mut files: Vec<JsString> = Vec::new();
    for step in &state.step_results {
        let name: Vec<u16> = step.tool_name.encode_utf16().collect();
        if !step.success || !mutation.clone().try_test(&name)? {
            continue;
        }
        let units = step.summary.units();
        let mut path = path.clone();
        while let Some(found) = path.try_exec(units)? {
            let Some(file) = found.group(units, 0) else {
                break;
            };
            let file = JsString::from_units(file.to_vec());
            if !files.contains(&file) {
                files.push(file);
            }
        }
    }
    files.truncate(100);
    Ok(files)
}

/// Pushes the partial text and the continuation gate, so that the next turn resumes where the
/// model was cut off.
pub(super) fn push_continuation(setup: &RunSetup, response_text: &JsString) {
    let mut session = setup.session.borrow_mut();
    let messages: &mut Vec<Message> = &mut session.messages;
    push_continuation_messages(
        Some(response_text),
        messages,
        &JsString::from(MAX_TOKENS_CONTINUATION_GATE),
    );
}
