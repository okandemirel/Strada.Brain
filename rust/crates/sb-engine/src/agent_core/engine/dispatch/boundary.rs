//! What reaches the chat or the transcript at a run's visible boundary.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_rt::start;
use sb_session::agents::message::{Message, content, member};
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::with_unverified_notice;

use crate::agent_core::engine::reflection::ReflectionDeps;
use crate::agent_core::engine::render::{emit_visible_boundary, sanitize_blocked_visible_text};

/// Only an interactive run speaks to the chat from inside the run; the others record the text,
/// once. `notice` is the verifier's "Not verified: …", read under the answer of every finished
/// run.
pub(super) async fn settle_visible_boundary(
    deps: Rc<dyn ReflectionDeps>,
    mode: RunnerMode,
    chat_id: String,
    session: SessionRef,
    visible_text: Option<JsString>,
    transcript_length_before: usize,
    notice: Option<JsString>,
) -> Result<(JsString, bool), AppError> {
    let text = with_unverified_notice(visible_text.as_ref(), notice.as_ref());
    if mode == RunnerMode::Interactive {
        // `return emitVisibleBoundary(..)`: two turns more than the value.
        let task = start(emit_visible_boundary(deps, chat_id, session, text));
        sb_rt::yield_now().await;
        return task.await;
    }
    let manager = deps.session_manager();
    let handler_appended =
        manager.get_visible_transcript(&session).len() != transcript_length_before;
    if let Some(notice) = notice.filter(|n| !n.is_empty())
        && handler_appended
    {
        append_notice_to_last_answer(&session, &notice)?;
    }
    let safe = sanitize_blocked_visible_text(deps.as_ref(), &text.unwrap_or_default())?;
    if !safe.0.is_empty() && !handler_appended {
        manager.append_visible_assistant_message(&session, &safe.0);
    }
    Ok(safe)
}

/// The notice goes into the handler's own message: the run's final text is read back from the
/// last visible assistant message.
fn append_notice_to_last_answer(session: &SessionRef, notice: &JsString) -> Result<(), AppError> {
    let session = &mut *session.borrow_mut();
    let Some(visible) = session.visible_messages.as_mut() else {
        return Ok(());
    };
    let is_assistant = |m: &Message| member(m, "role").as_str().is_some_and(|r| r == "assistant");
    let Some(at) = visible.iter().rposition(is_assistant) else {
        return Ok(());
    };
    let last = Rc::clone(&visible[at]);
    let noticed = match content(&last) {
        Value::String(text) => with_unverified_notice(Some(text), Some(notice)),
        Value::Null | Value::Undefined => with_unverified_notice(None, Some(notice)),
        _ => {
            return Err(crate::error::js_error(sb_js::JsError {
                kind: sb_js::ErrorKind::TypeError,
                message: "(text ?? \"\").trimEnd is not a function".to_owned(),
            }));
        }
    };
    let replaced: Message = Rc::new(sb_session::agents::message::spread(
        &last,
        "content",
        noticed.map_or_else(|| content(&last).clone(), Value::String),
    ));
    visible[at] = Rc::clone(&replaced);
    if let Some(in_history) = session.messages.iter().rposition(|m| Rc::ptr_eq(m, &last)) {
        session.messages[in_history] = replaced;
    }
    Ok(())
}
