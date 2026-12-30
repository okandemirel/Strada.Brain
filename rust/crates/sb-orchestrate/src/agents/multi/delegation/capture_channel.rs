//! `agents/multi/delegation/capture-channel.ts`: a channel that keeps a sub-agent's output
//! instead of sending it anywhere.

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_js::JsString;

#[derive(Default)]
pub struct CaptureChannel {
    captured: RefCell<JsString>,
}

impl CaptureChannel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_last_response(&self) -> JsString {
        self.captured.borrow().clone()
    }

    fn capture(&self, text: &JsString) {
        let mut captured = self.captured.borrow_mut();
        let mut units = captured.units().to_vec();
        if !units.is_empty() {
            units.push(u16::from(b'\n'));
        }
        units.extend_from_slice(text.units());
        *captured = JsString::from_units(units);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for CaptureChannel {
    fn name(&self) -> String {
        "capture".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for CaptureChannel {
    fn on_message(&self, _handler: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for CaptureChannel {
    async fn send_text(&self, _chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.capture(text);
        Ok(())
    }

    async fn send_markdown(
        &self,
        _chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.capture(markdown);
        Ok(())
    }
}

impl Channel for CaptureChannel {}

impl IChannelAdapter for CaptureChannel {}
