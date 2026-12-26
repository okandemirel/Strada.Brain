//! `src/agents/orchestrator-supervisor-fallback.test.ts`.

#![allow(clippy::unwrap_used)]

mod a_common;

use std::rc::Rc;

use a_common::*;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{AbortController, AbortReason};
use sb_turn::agents::orchestrator_supervisor_fallback::*;

const PROMPT: &str = "Draft the quarterly bakery inventory report and the supplier summary";
const SENTENCE: &str =
    "Planning across several agents failed, so one agent is handling this request on its own.";
const NOTE: &str = "Supervisor failed; one agent takes the request over. Error: planner crashed";

#[derive(Default)]
struct Chat {
    sent: Calls<(String, JsString)>,
    system: Calls<(String, JsString)>,
    has_system_notice: bool,
    down: bool,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chat {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        if self.down {
            return Err(AppError::new("channel down"));
        }
        self.sent
            .borrow_mut()
            .push((chat_id.to_owned(), text.clone()));
        Ok(())
    }

    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        self.has_system_notice.then(|| {
            self.system
                .borrow_mut()
                .push((chat_id.to_owned(), text.clone()));
            Box::pin(async { Ok(()) }) as LocalFuture<'a, Result<(), AppError>>
        })
    }
}

fn reporting(throws: bool) -> (Calls<JsString>, ReportUpdate) {
    let calls: Calls<JsString> = Calls::default();
    let seen = Rc::clone(&calls);
    let report: ReportUpdate = Rc::new(move |note| {
        seen.borrow_mut().push(note);
        Box::pin(async move {
            if throws {
                Err(AppError::new("storage closed"))
            } else {
                Ok(())
            }
        })
    });
    (calls, report)
}

fn target(report_update: Option<ReportUpdate>) -> SupervisorFallbackTarget {
    SupervisorFallbackTarget {
        chat_id: "chat-1".to_owned(),
        prompt: js(PROMPT),
        signal: None,
        report_update,
    }
}

async fn announce(channel: &Rc<Chat>, target: SupervisorFallbackTarget, error: &str) {
    announce_supervisor_fallback(
        Rc::clone(channel) as Rc<dyn IChannelSender>,
        target,
        AppError::new(error),
    )
    .await
    .unwrap();
}

fn said() -> Vec<(String, JsString)> {
    vec![("chat-1".to_owned(), js(SENTENCE))]
}

#[test]
fn records_the_error_in_the_tasks_progress_and_tells_the_chat_in_one_sentence() {
    run(async {
        let channel = Rc::new(Chat::default());
        let (notes, report) = reporting(false);
        announce(&channel, target(Some(report)), "planner crashed").await;
        assert_eq!(*notes.borrow(), [js(NOTE)]);
        assert_eq!(*channel.sent.borrow(), said());
    });
}

#[test]
fn uses_the_channels_system_notice_when_it_has_one() {
    run(async {
        let channel = Rc::new(Chat {
            has_system_notice: true,
            ..Chat::default()
        });
        announce(&channel, target(None), "planner crashed").await;
        assert_eq!(*channel.system.borrow(), said());
        assert!(channel.sent.borrow().is_empty());
    });
}

#[test]
fn says_nothing_and_records_nothing_when_the_run_was_cancelled() {
    run(async {
        let channel = Rc::new(Chat::default());
        let (notes, report) = reporting(false);
        let cancelled = AbortController::new();
        cancelled.abort(AbortReason::Other("user cancelled".into()));
        let mut aimed = target(Some(report));
        aimed.signal = Some(cancelled.signal().clone());
        announce(&channel, aimed, "aborted").await;
        assert!(notes.borrow().is_empty());
        assert!(channel.sent.borrow().is_empty());
    });
}

#[test]
fn still_tells_the_user_when_the_record_write_throws_and_never_rejects_when_the_send_fails() {
    // The original stands a logger in: the two failures are logged.
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("error", &logs.join("fallback.log")).unwrap();
    run(async {
        let channel = Rc::new(Chat::default());
        let (_, report) = reporting(true);
        announce(&channel, target(Some(report)), "planner crashed").await;
        assert_eq!(*channel.sent.borrow(), said());

        let broken = Rc::new(Chat {
            down: true,
            ..Chat::default()
        });
        // `announce` unwraps: the send's failure does not come out.
        announce(&broken, target(None), "planner crashed").await;
    });
}
