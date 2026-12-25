//! `ChatCaller` and `ChatCommandGate` of `tasks/command-handler.ts`.

use super::types::TaskCommand;
use crate::{AppError, LocalFuture};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatCaller {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub channel_type: Option<String>,
}

pub type ChatCommandGate = std::rc::Rc<
    dyn Fn(ChatCaller, TaskCommand, Vec<String>) -> LocalFuture<'static, Result<bool, AppError>>,
>;
