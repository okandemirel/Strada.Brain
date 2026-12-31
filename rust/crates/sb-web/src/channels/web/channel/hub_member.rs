//! The optional methods the channel hub finds on the web channel.

use std::any::Any;
use std::rc::Rc;

use sb_channels::channels::hub::hub_channel::{HubMember, Optional};
use sb_contracts::channels::channel_core_interface::{IChannelRichMessaging, IChannelStreaming};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_js::JsString;
use sb_rt::start;

use super::{BuildStatusProvider, WebChannel};

impl HubMember for WebChannel {
    fn markdown_delivered<'a>(
        &'a self,
        chat_id: &'a str,
        markdown: &'a JsString,
    ) -> Optional<'a, bool> {
        Some(Box::pin(async move {
            Ok(self.send_markdown_delivered(chat_id, markdown).await)
        }))
    }
    fn typing_indicator<'a>(&'a self, chat_id: &'a str) -> Optional<'a> {
        Some(IChannelRichMessaging::send_typing_indicator(self, chat_id))
    }
    fn typing_stop(&self, chat_id: &str) {
        IChannelRichMessaging::send_typing_stop(self, chat_id);
    }
    fn attachment<'a>(&'a self, chat_id: &'a str, attachment: Attachment) -> Optional<'a> {
        Some(Box::pin(async move {
            IChannelRichMessaging::send_attachment(self, chat_id, attachment).await
        }))
    }
    fn stream_start<'a>(&'a self, chat_id: &'a str) -> Optional<'a, Option<String>> {
        Some(IChannelStreaming::start_streaming_message(self, chat_id))
    }
    fn stream_update<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        accumulated_text: &'a JsString,
    ) -> Optional<'a> {
        Some(IChannelStreaming::update_streaming_message(
            self,
            chat_id,
            stream_id,
            accumulated_text,
        ))
    }
    fn stream_finalize<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        final_text: &'a JsString,
    ) -> Optional<'a> {
        Some(IChannelStreaming::finalize_streaming_message(
            self, chat_id, stream_id, final_text,
        ))
    }
    fn broadcast_raw(&self, message: &JsString) {
        WebChannel::broadcast_raw(self, &message.to_string_lossy());
    }
    fn broadcast_build_status<'a>(&'a self) -> Optional<'a> {
        let channel = self.clone();
        Some(Box::pin(async move {
            start(WebChannel::broadcast_build_status(channel)).await;
            Ok(())
        }))
    }
    /// The provider travels as a `BuildStatusProvider`; anything else is none.
    fn set_build_status_provider(&self, provider: Rc<dyn Any>) {
        WebChannel::set_build_status_provider(
            self,
            provider.downcast_ref::<BuildStatusProvider>().cloned(),
        );
    }
}
