//! `channels/channel.interface.ts`.

use std::rc::Rc;

use sb_js::json::Value;
use sb_values::common::setup_contract::PostSetupBootstrapContext;

use super::channel_core_interface::{
    IChannelCore, IChannelInteractive, IChannelReceiver, IChannelRichMessaging, IChannelSender,
    IChannelStreaming,
};
use super::web::instance_access::{InstanceFacts, InstanceRole};
use crate::learning::feedback::response_attribution::ResponseFeedbackPort;
use crate::tasks::command_handler::ChatCaller;
use crate::{AppError, LocalFuture};

/// What a value given as a channel can do beyond its core.
pub trait Channel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        None
    }
    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        None
    }
    /// `canRequestConfirmation?(chatId)`: `None` when the channel has no such method.
    fn can_request_confirmation(&self, _chat_id: &str) -> Option<bool> {
        None
    }

    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        None
    }
}

pub type PostSetupBootstrapHandler =
    Rc<dyn Fn(PostSetupBootstrapContext) -> LocalFuture<'static, Result<(), AppError>>>;

/// Resolves the chat that a background task belongs to.
pub type TaskOwnerResolver =
    Rc<dyn Fn(String) -> LocalFuture<'static, Result<Option<String>, AppError>>>;

/// Bridges workspace commands into the workspace bus: `Some(true)` when something received it.
pub type WorkspaceBusEmitter = Rc<dyn Fn(&str, Value) -> Option<bool>>;

#[derive(Clone, Debug, PartialEq)]
pub struct InstanceStanding {
    pub facts: InstanceFacts,
    pub role: InstanceRole,
}

/// The common interface of all messaging channel adapters. An optional member the source calls
/// with `?.` does nothing by default.
pub trait IChannelAdapter: IChannelCore + IChannelReceiver + IChannelSender + Channel {
    /// Whether a chat id has this channel's shape; `None` when the channel cannot say.
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        let _ = chat_id;
        None
    }

    /// `channel.clients?.size`, which the dashboard reports; `None` for a channel that keeps
    /// no `clients` map.
    fn client_count(&self) -> Option<usize> {
        None
    }

    fn set_post_setup_bootstrap_handler(&self, handler: Option<PostSetupBootstrapHandler>) {
        let _ = handler;
    }

    fn set_task_owner_resolver(&self, resolver: TaskOwnerResolver) {
        let _ = resolver;
    }

    fn set_workspace_bus_emitter(&self, emitter: Option<WorkspaceBusEmitter>) {
        let _ = emitter;
    }

    /// Receives the learning system's feedback port.
    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        let _ = port;
    }

    /// How a caller stands in the shared-instance model, for a channel that issues identities.
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<InstanceStanding> {
        let _ = caller;
        None
    }
}
