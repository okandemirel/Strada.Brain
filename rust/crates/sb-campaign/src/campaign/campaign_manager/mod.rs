//! `campaign/campaign-manager.ts`: the state machine that drives a campaign.
//!
//! The campaign the original passes around as one mutable object is a [`CampaignCell`] here: a
//! shared handle, read and written inside `with`, never held across an await. A milestone is
//! named across calls by its id, because the ladder is reordered and rebuilt under a holder.

// Parts 3 to 5 call what this part declares for them; until then nothing here does.
#![allow(dead_code)]

mod assign;
pub mod commands;
pub mod coverage;
pub mod delivery;
mod evidence_gates;
mod fingerprint;
mod gdd_notes;
pub mod gdd_repository;
mod git_run;
pub mod intake_gate;
mod ledger_pass;
pub mod ledger_sync;
pub mod manager;
mod part3_calls;
mod parts;
pub mod planning;
mod player_runs;
pub mod player_verification;
pub mod project_repo;
pub mod prompts;
mod repo;
pub mod report;
pub mod retry_policy;
pub mod revive_scheduler;
mod scope_gate;
mod scope_measure;
pub mod scope_service;
pub mod settle;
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
mod tests_camt1_a;
#[cfg(test)]
mod tests_camt1_b;
#[cfg(test)]
mod tests_camt1_c;
#[cfg(test)]
mod tests_camt1_d;
#[cfg(test)]
mod tests_camt1_heldout;
#[cfg(test)]
mod tests_camt1_support;
#[cfg(test)]
mod tests_camt2;
#[cfg(test)]
mod tests_camt3_a;
#[cfg(test)]
mod tests_camt3_b;
#[cfg(test)]
mod tests_camt3_c;
#[cfg(test)]
mod tests_camt3_d;
#[cfg(test)]
mod tests_camt3_support;
#[cfg(test)]
mod tests_camt4;
#[cfg(test)]
mod tests_manager;
#[cfg(test)]
mod tests_modules;
#[cfg(test)]
mod tests_part3;
#[cfg(test)]
mod tests_support;
#[cfg(test)]
mod tests_w10_itg3;
#[cfg(test)]
mod tests_w12_outputs;
#[cfg(test)]
mod tests_w12_scope_settle;
#[cfg(test)]
mod tests_w12_twins;
