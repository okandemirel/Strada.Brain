//! `getLogger()` in a process where no logger was created: it throws, and what logs through it
//! throws with it. A binary of its own, since the logger is one per process.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_turn::agents::orchestrator_loop_utils::process_reflection_preamble;
use sb_turn::agents::orchestrator_supervisor_fallback::{
    ReportUpdate, SupervisorFallbackTarget, announce_supervisor_fallback,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

const NO_LOGGER: &str = "Logger not initialized. Call createLogger() first.";

#[derive(Default)]
struct Chat {
    sent: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chat {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        self.sent.set(self.sent.get() + 1);
        Err(AppError::new("channel down"))
    }

    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

/// How the notice ended, and how often it was sent.
fn announced(report_update: Option<ReportUpdate>) -> (Result<(), String>, usize) {
    sb_rt::run(async {
        let chat = Rc::new(Chat::default());
        let target = SupervisorFallbackTarget {
            chat_id: "chat-1".to_owned(),
            prompt: JsString::from("Fix it"),
            signal: None,
            report_update,
        };
        let channel = Rc::clone(&chat) as Rc<dyn IChannelSender>;
        let done = announce_supervisor_fallback(channel, target, AppError::new("crashed")).await;
        (done.map_err(|e| e.to_string()), chat.sent.get())
    })
    .unwrap()
}

#[test]
fn a_note_that_was_not_recorded_rejects_before_the_notice_is_sent() {
    let report: ReportUpdate = Rc::new(|_| {
        Box::pin(async { Err(AppError::new("storage closed")) })
            as LocalFuture<'static, Result<(), AppError>>
    });
    assert_eq!(announced(Some(report)), (Err(NO_LOGGER.to_owned()), 0));
}

#[test]
fn a_notice_that_was_not_delivered_rejects() {
    assert_eq!(announced(None), (Err(NO_LOGGER.to_owned()), 1));
}

#[test]
fn an_overridden_reflection_rejects_and_a_kept_one_does_not() {
    let failed = StepResult {
        tool_name: "file_write".to_owned(),
        success: false,
        summary: JsString::from("permission denied"),
        timestamp: 1.0,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    };
    sb_rt::run(async move {
        let state = |step_results| AgentState {
            phase: AgentPhase::Reflecting,
            step_results,
            ..create_initial_state(JsString::from("task"))
        };
        let done = JsString::from("DONE");
        let mut journal = ExecutionJournal::new(&JsString::from("task"));
        let overridden =
            process_reflection_preamble(&state(vec![failed]), &mut journal, Some(&done), None)
                .await;
        assert_eq!(overridden.unwrap_err().to_string(), NO_LOGGER);
        let kept =
            process_reflection_preamble(&state(Vec::new()), &mut journal, Some(&done), None).await;
        assert!(!kept.unwrap().was_override);
    })
    .unwrap();
}
