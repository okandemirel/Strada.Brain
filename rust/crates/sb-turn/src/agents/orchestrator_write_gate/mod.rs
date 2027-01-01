//! `orchestrator-write-gate.ts`: whose work a run is, the judge's ruling on each write of a chat
//! request, and the question put to its sender.

mod confirmation;
mod gate;
mod scope;

pub use confirmation::{
    CONFIRMATION_WAIT_LIMIT_MS, ConfirmationWait, WriteConfirmationOutcome,
    request_write_confirmation,
};
#[cfg(any(test, feature = "test-hooks"))]
pub use gate::forget_questions;
pub use gate::{AutonomyPolicy, ChatWriteCall, ChatWriteRuling, Ran, rule_on_chat_write};
pub use scope::{
    ChatWorkContext, WaitingPerson, in_chat_lineage, inherit_write_hold, note_waiting_person,
    waiting_person_of, with_chat_work,
};

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_interface::Channel;
use sb_memory::memory::unified::user_profile_store::{
    AutonomousDefaultOptions, AutonomousModeStore,
};
use sb_records::tasks::chat_work_store::ChatWorkStore;

/// `chatWorkStore()`: the composition root binds it to the database it opens.
pub type ChatWork = Rc<dyn Fn() -> Result<Rc<ChatWorkStore>, AppError>>;

/// `canRequestConfirmation(chatId)`.
pub type CanAskChat = Rc<dyn Fn(&str) -> bool>;
pub type RandomUuid = Rc<dyn Fn() -> String>;

/// What the orchestrator of a chat run lends the judge. A sub-agent's writes are asked over its
/// parent's.
#[derive(Clone)]
pub struct ChatWriteHost {
    pub channel: Rc<dyn Channel>,
    /// `channel.canRequestConfirmation?`: a hub answers per chat, its members differ.
    pub can_request_confirmation: Option<CanAskChat>,
    pub dm_policy: Rc<dyn AutonomyPolicy>,
    pub profiles: Option<Rc<dyn AutonomousModeStore>>,
    pub autonomous_default: AutonomousDefaultOptions,
    pub require_confirmation: bool,
    pub source_project_path: String,
    pub chat_work: ChatWork,
    /// `randomUUID()`.
    pub random_uuid: RandomUuid,
}
