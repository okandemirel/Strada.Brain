//! `agents/orchestrator-supervisor-fallback.ts`: announces a supervisor that threw before the
//! orchestrator hands the request to one worker.

use std::rc::Rc;

use sb_contracts::channels::channel_core_interface::{IChannelSender, send_channel_notice};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::supervisor::supervisor_feedback::build_supervisor_fallback_notice;
use sb_js::{JsError, JsString};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{AbortSignal, start};

/// `reportUpdate`: the supervisor's report sink. It returns a ready value where the original's
/// returns nothing.
pub type ReportUpdate = Rc<dyn Fn(JsString) -> LocalFuture<'static, Result<(), AppError>>>;

pub struct SupervisorFallbackTarget {
    pub chat_id: String,
    pub prompt: JsString,
    pub signal: Option<AbortSignal>,
    pub report_update: Option<ReportUpdate>,
}

/// `String(error)`.
fn error_text(error: &AppError) -> String {
    format!("{}: {}", error.name, error.message)
}

/// Writes the failure into the task record and tells the user in one sentence that one agent
/// takes the request over. A cancelled run is told nothing. A failed write or send never stops
/// the worker that runs next.
pub async fn announce_supervisor_fallback(
    channel: Rc<dyn IChannelSender>,
    target: SupervisorFallbackTarget,
    error: AppError,
) -> Result<(), JsError> {
    if target.signal.as_ref().is_some_and(AbortSignal::aborted) {
        return Ok(());
    }
    let notice =
        build_supervisor_fallback_notice(&target.prompt, &JsString::from(error.message.as_str()))?;
    // `await target.reportUpdate?.(...)` yields once even with no sink.
    let recorded = match &target.report_update {
        Some(report) => start(report(notice.note)).await,
        None => {
            sb_rt::yield_now().await;
            Ok(())
        }
    };
    if let Err(err) = recorded {
        let mut meta = Meta::new();
        meta.insert("error", error_text(&err));
        let _ = get_logger_safe().debug("Supervisor fallback note was not recorded", Some(meta));
    }
    let chat_id = target.chat_id;
    let sentence = notice.sentence;
    let sent = {
        let chat = chat_id.clone();
        start(async move { send_channel_notice(channel.as_ref(), &chat, &sentence).await }).await
    };
    if let Err(err) = sent {
        let mut meta = Meta::new();
        meta.insert("chatId", chat_id.as_str());
        meta.insert("error", error_text(&err));
        let _ = get_logger_safe().warn("Supervisor fallback notice was not delivered", Some(meta));
    }
    Ok(())
}
