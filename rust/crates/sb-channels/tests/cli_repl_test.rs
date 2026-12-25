//! `channels/cli/repl.test.ts`. The terminal is `FakeTerminal`, whose calls land in the event
//! log; the log is the process's logger's, so the tests take turns.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::MutexGuard;

use common::*;
use sb_channels::channels::cli::repl::CliChannel;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::{
    ChannelType, IncomingMessage, MAX_INCOMING_TEXT_LENGTH,
};
use sb_js::JsString;
use sb_rt::{Task, start, yield_now};

fn take_turns() -> MutexGuard<'static, ()> {
    let turn = serial();
    reset_events();
    turn
}

fn channel() -> (CliChannel, Rc<FakeTerminal>) {
    let terminal = Rc::new(FakeTerminal::default());
    let process = Rc::new(FakeProcess { listener: false });
    (CliChannel::new(terminal.clone(), process), terminal)
}

/// Connects twice, as the original does to get hold of the line handler.
async fn connected(channel: &CliChannel) {
    channel.connect().await.unwrap();
    channel.disconnect().await.unwrap();
    channel.connect().await.unwrap();
}

/// `handler = vi.fn()`, whose first call waits when `hold_first`.
#[derive(Default)]
struct Handler {
    calls: RefCell<Vec<IncomingMessage>>,
    held: RefCell<Option<Task<()>>>,
}

impl Handler {
    fn count(&self) -> usize {
        self.calls.borrow().len()
    }

    fn text(&self, call: usize) -> String {
        self.calls.borrow()[call].text.to_string_lossy()
    }

    fn release(&self) {
        let held = self.held.borrow().clone();
        held.unwrap().settle(());
    }
}

fn handle(channel: &CliChannel, hold_first: bool) -> Rc<Handler> {
    let handler = Rc::new(Handler::default());
    let kept = handler.clone();
    channel.on_message(Rc::new(move |msg| {
        let wait = (hold_first && kept.count() == 0).then(Task::<()>::pending);
        if let Some(wait) = &wait {
            kept.held.replace(Some(wait.clone()));
        }
        kept.calls.borrow_mut().push(msg);
        Box::pin(async move {
            if let Some(wait) = wait {
                wait.await;
            }
            Ok(())
        })
    }));
    handler
}

fn kills() -> Vec<String> {
    events_starting("kill ")
}

fn printed(needle: &str) -> bool {
    events_starting("out ")
        .iter()
        .any(|line| line.contains(needle))
}

fn question(question: &str, options: &[&str]) -> ConfirmationRequest {
    ConfirmationRequest {
        chat_id: "cli".to_owned(),
        user_id: None,
        question: JsString::from(question),
        options: options.iter().map(|o| JsString::from(*o)).collect(),
        details: None,
    }
}

async fn answered(channel: &CliChannel, terminal: &FakeTerminal, line: &str) -> String {
    let asking = channel.clone();
    let result = start(async move {
        asking
            .request_confirmation(question("Confirm?", &["Yes", "No"]))
            .await
    });
    let at = sb_rt::date_now();
    terminal.line(line.to_owned());
    settled_since(at, result).await.unwrap().to_string_lossy()
}

#[test]
fn has_correct_name() {
    let _turn = take_turns();
    assert_eq!(channel().0.name(), "cli");
}

#[test]
fn is_not_healthy_before_connect() {
    let _turn = take_turns();
    assert!(!channel().0.is_healthy());
}

#[test]
fn becomes_healthy_after_connect() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, _) = channel();
        channel.connect().await.unwrap();
        assert!(channel.is_healthy());
    });
}

#[test]
fn becomes_unhealthy_after_disconnect() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, _) = channel();
        channel.connect().await.unwrap();
        channel.disconnect().await.unwrap();
        assert!(!channel.is_healthy());
    });
}

#[test]
fn stores_message_handler() {
    let _turn = take_turns();
    let (channel, _) = channel();
    handle(&channel, false);
}

#[test]
fn send_text_outputs_to_console() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, _) = channel();
        channel
            .send_text("cli", &JsString::from("Hello"))
            .await
            .unwrap();
        assert!(printed("Hello"));
    });
}

#[test]
fn send_markdown_outputs_to_console() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, _) = channel();
        channel
            .send_markdown("cli", &JsString::from("**bold**"), None)
            .await
            .unwrap();
        assert!(printed("**bold**"));
    });
}

#[test]
fn send_typing_indicator_is_no_op() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, _) = channel();
        channel.typing_indicator("cli").unwrap().await.unwrap();
        assert!(events().is_empty());
    });
}

#[test]
fn request_confirmation_returns_timeout_never_auto_approves_when_rl_is_null() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, _) = channel();
        let asked = channel.request_confirmation(question("Confirm?", &["Yes", "No"]));
        let result = settled_since(sb_rt::date_now(), asked).await.unwrap();
        assert_eq!(result.to_string_lossy(), "timeout");
    });
}

#[test]
fn request_confirmation_returns_selected_option() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        connected(&channel).await;
        assert_eq!(answered(&channel, &terminal, "2").await, "No");
    });
}

#[test]
fn request_confirmation_passes_free_form_text_through_verbatim() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        connected(&channel).await;
        let asking = channel.clone();
        let result = start(async move {
            asking
                .request_confirmation(question("Which database?", &["sqlite", "mysql"]))
                .await
        });
        terminal.line("use postgres".to_owned());
        assert_eq!(result.await.unwrap().to_string_lossy(), "use postgres");
    });
}

#[test]
fn request_confirmation_falls_back_to_timeout_for_empty_confirmation_input() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        connected(&channel).await;
        assert_eq!(answered(&channel, &terminal, "   ").await, "timeout");
    });
}

#[test]
fn routes_user_input_to_handler() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let handler = handle(&channel, false);
        connected(&channel).await;
        terminal.line("hello world".to_owned());
        yield_now().await;
        assert_eq!(handler.count(), 1);
        let msg = handler.calls.borrow()[0].clone();
        assert_eq!(msg.channel_type, ChannelType::Cli);
        assert_eq!(msg.chat_id, "cli-local");
        assert_eq!(msg.user_id, "cli-user");
        assert_eq!(msg.text.to_string_lossy(), "hello world");
    });
}

#[test]
fn truncates_oversized_user_input_before_handing_it_to_the_agent() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let handler = handle(&channel, false);
        connected(&channel).await;
        terminal.line("a".repeat(MAX_INCOMING_TEXT_LENGTH + 50));
        yield_now().await;
        assert!(handler.calls.borrow()[0].text.len() <= MAX_INCOMING_TEXT_LENGTH);
        let text = handler.text(0);
        assert!(text.contains("[TRUNCATED: "));
        assert!(text.contains(&format!("{MAX_INCOMING_TEXT_LENGTH}-char inbound limit")));
    });
}

#[test]
fn handles_exit_command() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        connected(&channel).await;
        terminal.line("exit".to_owned());
        yield_now().await;
        assert!(!channel.is_healthy());
        assert_eq!(kills(), ["kill SIGINT"]);
    });
}

#[test]
fn skips_empty_input() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let handler = handle(&channel, false);
        connected(&channel).await;
        terminal.line(String::new());
        yield_now().await;
        assert_eq!(handler.count(), 0);
    });
}

#[test]
fn queues_consecutive_user_inputs_while_a_previous_message_is_still_processing() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let handler = handle(&channel, true);
        connected(&channel).await;
        terminal.line("first".to_owned());
        terminal.line("second".to_owned());
        assert_eq!(handler.count(), 1);
        handler.release();
        yield_now().await;
        yield_now().await;
        assert_eq!(handler.count(), 2);
        assert_eq!(handler.text(1), "second");
    });
}

#[test]
fn stdin_eof_with_nothing_in_flight_shuts_down_immediately() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        connected(&channel).await;
        terminal.closed();
        assert_eq!(kills(), ["kill SIGINT"]);
        assert!(!channel.is_healthy());
    });
}

#[test]
fn stdin_eof_defers_shutdown_until_the_in_flight_message_is_answered_audited_2026_09_02() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let handler = handle(&channel, true);
        connected(&channel).await;
        terminal.line("build it".to_owned());
        assert_eq!(handler.count(), 1);
        terminal.closed();
        assert!(kills().is_empty());
        handler.release();
        yield_now().await;
        yield_now().await;
        yield_now().await;
        assert_eq!(kills(), ["kill SIGINT"]);
        assert!(!channel.is_healthy());
    });
}

#[test]
fn stdin_eof_drains_every_queued_line_before_shutting_down_audited_2026_09_02() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let handler = handle(&channel, true);
        connected(&channel).await;
        terminal.line("add the inventory system".to_owned());
        terminal.line("add the crafting system".to_owned());
        terminal.closed();
        assert!(kills().is_empty());
        handler.release();
        for _ in 0..4 {
            yield_now().await;
        }
        assert_eq!(handler.count(), 2);
        assert_eq!(handler.text(1), "add the crafting system");
        assert_eq!(kills(), ["kill SIGINT"]);
    });
}

#[test]
fn does_not_route_queued_input_after_disconnect() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let handler = handle(&channel, true);
        connected(&channel).await;
        terminal.line("first".to_owned());
        terminal.line("second".to_owned());
        assert_eq!(handler.count(), 1);
        channel.disconnect().await.unwrap();
        handler.release();
        yield_now().await;
        yield_now().await;
        drain().await;
        assert_eq!(handler.count(), 1);
    });
}

#[test]
fn claims_only_the_local_cli_chat_id() {
    let _turn = take_turns();
    let (channel, _) = channel();
    assert_eq!(channel.claims_chat_id("cli-local"), Some(true));
    assert_eq!(channel.claims_chat_id("123"), Some(false));
}

#[test]
fn records_each_final_response_under_its_own_local_ref_and_plain_sends_not_at_all() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, _) = channel();
        let port = Rc::new(KeptFeedback::default());
        channel.set_feedback_handler(Some(port.clone()));
        let options = || SendMarkdownOptions {
            response_attribution: Some(attribution_of("run-1", "cli-user")),
        };
        for (text, options) in [
            ("first answer", Some(options())),
            ("a notice", None),
            ("second answer", Some(options())),
        ] {
            channel
                .send_markdown("cli-local", &JsString::from(text), options)
                .await
                .unwrap();
        }
        let recorded = port.recorded.borrow();
        assert_eq!(recorded.len(), 2);
        assert_ne!(recorded[0].1, recorded[1].1);
        assert_eq!(recorded[0].0, "cli-local");
    });
}

#[test]
fn reports_a_thumbs_line_against_the_chats_latest_response() {
    let _turn = take_turns();
    run_virtual(async {
        let (channel, terminal) = channel();
        let port = Rc::new(KeptFeedback::default());
        channel.set_feedback_handler(Some(port.clone()));
        channel.connect().await.unwrap();
        terminal.line("\u{1F44E}".to_owned());
        yield_now().await;
        assert_eq!(
            *port.reactions.borrow(),
            [(
                "thumbs_down",
                "cli-local".to_owned(),
                None,
                "cli-user".to_owned(),
                "reaction"
            )]
        );
    });
}
