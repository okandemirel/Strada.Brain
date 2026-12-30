//! `tasks/command-handler.ts`: every `/` command, its access check, the replies, and checkpoint
//! resume from `/retry`, `/continue` and recovery phrases.

mod access;
mod budget_parse;
mod commands;
mod format;
mod ports;
mod recovery;

pub use access::{
    ChatChannelAccess, ChatInstanceAuthority, ChatInstanceStanding, ChatStandingSource,
    chat_channel_access_from_config, chat_instance_authority,
};
pub use commands::{CommandHandler, CommandHandlerDeps, CommandHandlerOptions};
pub use ports::{
    CampaignStatusSource, ChatChannel, CommandBudget, CommandPersonas, CommandProfiles,
    CommandProviders, CommandTasks, DeliveryMeasurer, GuardianStatusSource, ProviderRouterRef,
    RecentArtifacts, Resubmitted, ResumeOrchestrator, VaultLookup,
};
pub use sb_contracts::tasks::command_handler::{ChatCaller, ChatCommandGate};
