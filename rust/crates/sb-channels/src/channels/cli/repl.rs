//! `channels/cli/repl.ts`: the terminal channel.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::channel_messages_interface::{
    ChannelType, IncomingMessage, limit_incoming_text,
};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseFeedbackPort,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::{Task, TimerHandle, date_now, set_timeout, start, yield_now};

use crate::channels::hub::hub_channel::{HubMember, Optional};

/// The answer every caller treats as "do not proceed".
const TIMEOUT: &str = "timeout";

/// A `readline.Interface` over the process's input and output.
pub trait Readline {
    fn close(&self);
    fn prompt(&self);
    fn set_prompt(&self, prompt: &str);
}

/// What an interface tells the channel.
pub struct ReadlineEvents {
    /// `'line'`.
    pub line: Box<dyn Fn(String)>,
    /// `'close'`.
    pub close: Box<dyn Fn()>,
}

/// The terminal: `console`, `process.stdout` and `readline.createInterface`.
pub trait Terminal {
    /// `console.log` of one string.
    fn log(&self, text: &str);
    /// `console.error` of one string.
    fn error(&self, text: &str);
    /// `process.stdout.write`.
    fn write(&self, text: &str);
    fn create_interface(&self, events: ReadlineEvents) -> Rc<dyn Readline>;
}

/// What the channel asks of the process to shut it down.
pub trait ProcessSignals {
    /// `process.listenerCount("SIGINT")`.
    fn sigint_listener_count(&self) -> usize;
    /// `process.emit("SIGINT", "SIGINT")`.
    fn emit_sigint(&self);
    /// `process.kill(process.pid, "SIGINT")`.
    fn kill_self_with_sigint(&self);
}

/// A question that is waiting for the next line.
struct Pending {
    options: Vec<JsString>,
    settled: Cell<bool>,
    timeout: RefCell<Option<TimerHandle>>,
    answer: Task<JsString>,
}

#[derive(Default)]
struct State {
    rl: Option<Rc<dyn Readline>>,
    handler: Option<MessageHandler>,
    healthy: bool,
    processing: bool,
    pending_inputs: VecDeque<String>,
    pending_confirmation: Option<Rc<Pending>>,
    /// Stdin ended while input was in flight: shut down once the queue drains.
    shutdown_after_drain: bool,
    feedback_port: Option<Rc<dyn ResponseFeedbackPort>>,
    response_seq: f64,
}

struct Inner {
    terminal: Rc<dyn Terminal>,
    process: Rc<dyn ProcessSignals>,
    state: RefCell<State>,
}

/// A handle: clones are the same channel.
#[derive(Clone)]
pub struct CliChannel(Rc<Inner>);

impl CliChannel {
    pub fn new(terminal: Rc<dyn Terminal>, process: Rc<dyn ProcessSignals>) -> Self {
        Self(Rc::new(Inner {
            terminal,
            process,
            state: RefCell::default(),
        }))
    }

    pub fn claims(&self, chat_id: &str) -> bool {
        chat_id == "cli-local"
    }

    fn rl(&self) -> Option<Rc<dyn Readline>> {
        self.0.state.borrow().rl.clone()
    }

    fn log(&self, text: &str) {
        self.0.terminal.log(text);
    }

    /// Asks the process to shut down through its SIGINT handler.
    fn request_process_shutdown(&self) {
        let process = &self.0.process;
        if process.sigint_listener_count() > 0 {
            process.emit_sigint();
            return;
        }
        process.kill_self_with_sigint();
    }

    fn open(&self) {
        // Weak: the interface holds these and the channel holds the interface.
        let (line, close) = (Rc::downgrade(&self.0), Rc::downgrade(&self.0));
        let rl = self.0.terminal.create_interface(ReadlineEvents {
            line: Box::new(move |input| {
                if let Some(inner) = line.upgrade() {
                    let _ = start(CliChannel(inner).handle_line(input));
                }
            }),
            close: Box::new(move || {
                if let Some(inner) = close.upgrade() {
                    CliChannel(inner).closed();
                }
            }),
        });
        {
            let mut state = self.0.state.borrow_mut();
            state.rl = Some(rl);
            state.healthy = true;
        }
        self.log("\n=== Strada Brain CLI ===");
        self.log("Type your messages below. Type 'exit' or 'quit' to stop.\n");
        self.show_user_prompt();
    }

    /// Stdin ended (Ctrl+D, or the end of piped input).
    fn closed(&self) {
        if !self.0.state.borrow().healthy {
            return;
        }
        // A waiting question must not hang past the shutdown.
        let pending = self.0.state.borrow().pending_confirmation.clone();
        if let Some(pending) = pending {
            self.finalize(&pending, JsString::from(TIMEOUT));
        }
        let (processing, queued) = {
            let mut state = self.0.state.borrow_mut();
            state.rl = None;
            (state.processing, state.pending_inputs.len())
        };
        if processing || queued > 0 {
            self.0.state.borrow_mut().shutdown_after_drain = true;
            let what = if processing {
                "the in-flight message"
            } else {
                "queued input"
            };
            let more = if queued > 0 {
                format!(" and {queued} queued input(s)")
            } else {
                String::new()
            };
            self.log(&format!(
                "\nStdin closed (EOF). Finishing {what}{more} before shutting down..."
            ));
            return;
        }
        self.shutdown_now();
    }

    fn shutdown_now(&self) {
        self.log("\nStdin closed (EOF). Shutting down CLI...");
        {
            let mut state = self.0.state.borrow_mut();
            state.healthy = false;
            state.shutdown_after_drain = false;
        }
        self.request_process_shutdown();
    }

    fn close_channel(&self) {
        let queued = {
            let mut state = self.0.state.borrow_mut();
            state.healthy = false;
            state.shutdown_after_drain = false;
            state.pending_inputs.len()
        };
        if queued > 0 {
            self.log(&format!(
                "\nDiscarding {queued} queued input(s) not yet processed."
            ));
        }
        self.0.state.borrow_mut().pending_inputs.clear();
        let pending = self.0.state.borrow().pending_confirmation.clone();
        if let Some(pending) = pending {
            self.finalize(&pending, JsString::from(TIMEOUT));
        }
        if let Some(rl) = self.rl() {
            rl.close();
        }
        self.0.state.borrow_mut().rl = None;
        self.log("\nStrada Brain CLI disconnected.");
    }

    fn print_block(&self, text: &JsString) {
        self.log(&format!("\n{}\n", text.to_string_lossy()));
    }

    fn print_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) {
        self.print_block(markdown);
        // A printed line has no id a reaction could name, so each final response gets one.
        let Some(attribution) = options.and_then(|o| o.response_attribution) else {
            return;
        };
        let (port, seq) = {
            let mut state = self.0.state.borrow_mut();
            state.response_seq += 1.0;
            (state.feedback_port.clone(), state.response_seq)
        };
        if let Some(port) = port {
            let message_ref = format!(
                "cli-{}-{}",
                sb_js::number::number_to_string(date_now()),
                sb_js::number::number_to_string(seq)
            );
            port.record_response(chat_id, &message_ref, attribution);
        }
    }

    fn ask(&self, req: ConfirmationRequest) -> Option<Task<JsString>> {
        self.rl()?;
        let option_line = {
            let mut line = JsString::new();
            for (i, option) in req.options.iter().enumerate() {
                if i > 0 {
                    line.push_str("  ");
                }
                line.push_str(&format!("{}) ", i + 1));
                line.push(option);
            }
            line
        };
        let pending = Rc::new(Pending {
            options: req.options,
            settled: Cell::new(false),
            timeout: RefCell::new(None),
            answer: Task::pending(),
        });
        self.0.state.borrow_mut().pending_confirmation = Some(pending.clone());

        self.log(&format!("\n{}", req.question.to_string_lossy()));
        match &req.details {
            Some(Value::String(details)) if !details.is_empty() => {
                self.log(&details.to_string_lossy());
            }
            // `console.log` of a list, which is truthy even when empty.
            Some(list @ Value::Array(_)) => self.log(&sb_js::inspect_value(list)),
            _ => {}
        }
        self.log(&option_line.to_string_lossy());

        let (this, timed) = (self.clone(), pending.clone());
        let timeout = set_timeout(60_000.0, move || {
            this.log("\nNo response received (timed out).");
            this.finalize(&timed, JsString::from(TIMEOUT));
        });
        pending.timeout.replace(Some(timeout));
        self.show_confirmation_prompt();
        Some(pending.answer.clone())
    }

    fn finalize(&self, pending: &Rc<Pending>, value: JsString) {
        if pending.settled.replace(true) {
            return;
        }
        if let Some(timeout) = pending.timeout.take() {
            timeout.clear();
        }
        {
            let mut state = self.0.state.borrow_mut();
            let own = state
                .pending_confirmation
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, pending));
            if own {
                state.pending_confirmation = None;
            }
        }
        pending.answer.settle(value);
        self.show_user_prompt();
        let _ = start(self.drain_input_queue());
    }

    fn show_user_prompt(&self) {
        self.show_prompt("you> ", false);
    }

    fn show_confirmation_prompt(&self) {
        self.show_prompt("Choice: ", true);
    }

    fn show_prompt(&self, prompt: &str, confirming: bool) {
        let rl = {
            let state = self.0.state.borrow();
            if !state.healthy || state.pending_confirmation.is_some() != confirming {
                return;
            }
            state.rl.clone()
        };
        if let Some(rl) = rl {
            rl.set_prompt(prompt);
            rl.prompt();
        }
    }

    fn handle_line(&self, input: String) -> impl Future<Output = ()> + use<> {
        let this = self.clone();
        async move {
            let trimmed = sb_js::trim(&input).to_owned();

            let pending = this.0.state.borrow().pending_confirmation.clone();
            if let Some(pending) = pending {
                // A number in range picks that option; other text is the answer itself.
                let number = !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit());
                let index = if number {
                    sb_js::number::parse_int(&trimmed, 10) - 1.0
                } else {
                    -1.0
                };
                let value = if index >= 0.0 && index < pending.options.len() as f64 {
                    pending.options[index as usize].clone()
                } else if !trimmed.is_empty() {
                    JsString::from(trimmed.as_str())
                } else {
                    JsString::from(TIMEOUT)
                };
                this.finalize(&pending, value);
                return;
            }

            if trimmed == "exit" || trimmed == "quit" {
                this.close_channel();
                yield_now().await;
                this.request_process_shutdown();
                return;
            }

            let feedback = match trimmed.as_str() {
                "\u{1F44D}" | "/feedback up" => Some(ReactionType::ThumbsUp),
                "\u{1F44E}" | "/feedback down" => Some(ReactionType::ThumbsDown),
                _ => None,
            };
            if let Some(feedback) = feedback {
                let port = this.0.state.borrow().feedback_port.clone();
                let thumbs_up = matches!(feedback, ReactionType::ThumbsUp);
                let target = ReactionTarget {
                    chat_id: "cli-local".to_owned(),
                    message_ref: None,
                };
                let sent = port.is_some_and(|port| {
                    port.react(feedback, target, Some("cli-user"), ReactionSource::Reaction)
                });
                this.log(match (sent, thumbs_up) {
                    (true, true) => "\nThanks for the positive feedback!\n",
                    (true, false) => "\nThanks for the feedback. I'll try to improve.\n",
                    (false, _) => "\nNo recent response to give feedback on.\n",
                });
                this.show_user_prompt();
                return;
            }

            if trimmed.is_empty() {
                this.show_user_prompt();
                return;
            }

            if this.0.state.borrow().handler.is_none() {
                this.log("Brain not ready yet.");
                this.show_user_prompt();
                return;
            }

            this.0.state.borrow_mut().pending_inputs.push_back(trimmed);
            this.show_user_prompt();
            let _ = start(this.drain_input_queue());
        }
    }

    fn drain_input_queue(&self) -> impl Future<Output = ()> + use<> {
        let this = self.clone();
        async move {
            {
                let mut state = this.0.state.borrow_mut();
                if !state.healthy
                    || state.processing
                    || state.pending_confirmation.is_some()
                    || state.handler.is_none()
                {
                    return;
                }
                state.processing = true;
            }
            loop {
                let next = {
                    let mut state = this.0.state.borrow_mut();
                    if state.pending_confirmation.is_some() {
                        break;
                    }
                    let Some(input) = state.pending_inputs.pop_front() else {
                        break;
                    };
                    state.handler.clone().map(|handler| (handler, input))
                };
                let Some((handler, input)) = next else { break };
                let message = IncomingMessage {
                    channel_type: ChannelType::Cli,
                    chat_id: "cli-local".to_owned(),
                    conversation_id: None,
                    monitor_scope: None,
                    user_id: "cli-user".to_owned(),
                    text: limit_incoming_text(&JsString::from(input.as_str())),
                    attachments: None,
                    reply_to: None,
                    reply_token: None,
                    timestamp: date_now(),
                };
                if let Err(error) = start(handler(message)).await {
                    this.0.terminal.error(&format!("Error: {}", error.message));
                }
            }
            let shut_down = {
                let mut state = this.0.state.borrow_mut();
                state.processing = false;
                state.shutdown_after_drain && state.pending_inputs.is_empty() && state.healthy
            };
            if shut_down {
                this.shutdown_now();
            } else {
                this.show_user_prompt();
            }
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for CliChannel {
    fn name(&self) -> String {
        "cli".to_owned()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.open();
        Ok(())
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.close_channel();
        Ok(())
    }

    fn is_healthy(&self) -> bool {
        self.0.state.borrow().healthy
    }
}

impl IChannelReceiver for CliChannel {
    fn on_message(&self, handler: MessageHandler) {
        self.0.state.borrow_mut().handler = Some(handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for CliChannel {
    async fn send_text(&self, _chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.print_block(text);
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.print_markdown(chat_id, markdown, options);
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for CliChannel {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        // Without an interface nobody can answer: never approve.
        match self.ask(req) {
            Some(answer) => {
                // The promise made here is the one the `async` function returns.
                Ok(answer.await)
            }
            None => Ok(JsString::from(TIMEOUT)),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for CliChannel {
    async fn start_streaming_message(&self, _chat_id: &str) -> Result<Option<String>, AppError> {
        self.0.terminal.write("\n");
        Ok(Some("cli-stream".to_owned()))
    }

    async fn update_streaming_message(
        &self,
        _chat_id: &str,
        _stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        // The whole text again, so that no earlier line is lost mid-stream.
        self.0
            .terminal
            .write(&format!("\r\x1b[K{}", accumulated_text.to_string_lossy()));
        Ok(())
    }

    async fn finalize_streaming_message(
        &self,
        _chat_id: &str,
        _stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        self.0.terminal.write("\r\x1b[K");
        self.log(&final_text.to_string_lossy());
        self.log("");
        Ok(())
    }
}

impl Channel for CliChannel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        Some(self)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

impl IChannelAdapter for CliChannel {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        Some(self.claims(chat_id))
    }

    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        self.0.state.borrow_mut().feedback_port = port;
    }
}

impl HubMember for CliChannel {
    fn typing_indicator<'a>(&'a self, _chat_id: &'a str) -> Optional<'a> {
        Some(Box::pin(async { Ok(()) }))
    }
    fn stream_start<'a>(&'a self, chat_id: &'a str) -> Optional<'a, Option<String>> {
        Some(self.start_streaming_message(chat_id))
    }
    fn stream_update<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        accumulated_text: &'a JsString,
    ) -> Optional<'a> {
        Some(self.update_streaming_message(chat_id, stream_id, accumulated_text))
    }
    fn stream_finalize<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        final_text: &'a JsString,
    ) -> Optional<'a> {
        Some(self.finalize_streaming_message(chat_id, stream_id, final_text))
    }
}
