//! `campaign/campaign-manager.ts`: the state machine that drives a campaign.
//!
//! The campaign the original passes around as one mutable object is a [`CampaignCell`] here: a
//! shared handle, read and written inside `with`, never held across an await. A milestone is
//! named across calls by its id, because the ladder is reordered and rebuilt under a holder.

// Parts 3 to 5 call what this part declares for them; until then nothing here does.
#![allow(dead_code)]

pub mod commands;
pub mod coverage;
pub mod delivery;
pub mod gdd_repository;
pub mod intake_gate;
pub mod ledger_sync;
pub mod manager;
mod parts;
pub mod planning;
pub mod player_verification;
pub mod project_repo;
pub mod prompts;
pub mod report;
pub mod retry_policy;
pub mod revive_scheduler;
pub mod scope_service;
pub mod settle;
mod stubs_cam3;
mod stubs_cam4;
mod stubs_cam5;
pub mod tasks;
pub mod transition;

pub use manager::{CampaignManager, CampaignManagerOptions};
#[cfg(any(test, feature = "test-hooks"))]
pub use parts::{OtherParts, SettleWork};

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;

/// The channel-agnostic way back to the conversation (approval gate, reports).
pub type CampaignMessenger =
    std::rc::Rc<dyn Fn(String, JsString) -> LocalFuture<'static, Result<(), AppError>>>;

/// One campaign as its handlers share it.
pub type CampaignCell = sb_rt::Owned<StoredCampaign>;

/// A CLAUSE START: the beginning of a line, or just after a colon, dash or sentence end. Never
/// after a quote: that is prose ABOUT the message.
pub const CLAUSE_START: &str = "(?:^|(?<=[:.\\-\u{2014}]\\s))\\s*";

#[cfg(test)]
mod tests_manager;
#[cfg(test)]
mod tests_modules;
