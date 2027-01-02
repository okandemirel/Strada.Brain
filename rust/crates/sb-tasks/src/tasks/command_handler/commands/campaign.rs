//! `/campaign`, `/measure` and `/guardian`.

use std::rc::Rc;

use sb_acceptance::campaign::campaign_status::{
    CampaignStatusSnapshot, format_campaign_status, format_guardian_status, format_measurement,
};
use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_contracts::AppError;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::TaskCommand;
use sb_js::number::number_to_string;
use sb_js::{JsString, trim_units};
use sb_security::channels::web::instance_access::{CommandAuthorization, command_privilege};
use sb_verify::agents::autonomy::built_as_specified::{AssessOptions, assess_built_as_specified};

use super::super::format::join;
use super::super::ports::DeliveryMeasurer;
use super::dispatch::{CommandHandler, joined, lossy, lower};
use crate::js::{awaited, loaded_import};

/// `/campaign` subcommands, English and Turkish. A waiver is an instance power in the privilege
/// table too.
const CAMPAIGN_ROWS_SUBS: [&str; 3] = ["rows", "satirlar", "satırlar"];
const CAMPAIGN_WAIVE_SUBS: [&str; 3] = ["waive", "muaf", "feragat"];
const CAMPAIGN_REJUDGE_SUBS: [&str; 3] = ["rejudge", "yargila", "yargıla"];

fn one_liner(snapshot: &CampaignStatusSnapshot) -> String {
    let milestones = &snapshot.milestones;
    let green = milestones
        .iter()
        .filter(|m| m.status == MilestoneStatus::Green)
        .count();
    let at = snapshot.current_milestone;
    let current = (at >= 0.0 && at.fract() == 0.0)
        .then(|| milestones.get(at as usize))
        .flatten();
    let place = match current {
        Some(m) if snapshot.state == CampaignState::Executing => format!(
            " · on {} (attempt {}/{})",
            m.id,
            number_to_string(m.attempts),
            number_to_string(m.max_attempts)
        ),
        _ => String::new(),
    };
    format!(
        "Campaign `{}`: {}, {green}/{} milestones green{place} — `/campaign` for details.",
        snapshot.id,
        snapshot.state.as_str(),
        milestones.len()
    )
}

fn default_measurer() -> DeliveryMeasurer {
    Rc::new(|root| {
        assess_built_as_specified(root, None, &AssessOptions::default())
            .map_err(|error| AppError::new(error.message))
    })
}

impl CommandHandler {
    pub(super) fn campaign_one_liner(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        let Some(source) = self.wired(|w| w.campaign.clone()) else {
            return Ok(None);
        };
        Ok(source.describe_status(chat_id)?.as_ref().map(one_liner))
    }

    pub(super) async fn handle_campaign(
        &self,
        caller: &ChatCaller,
        words: &[JsString],
    ) -> Result<(), AppError> {
        let args = &lossy(words);
        let chat_id = caller.chat_id.as_str();
        let user = caller.user_id.clone().unwrap_or_default();
        let sub = lower(args, 0).unwrap_or_default();
        if matches!(sub.as_str(), "measure" | "olc" | "ölç") {
            return awaited(self.handle_measure(chat_id)).await;
        }
        let Some(source) = self.wired(|w| w.campaign.clone()) else {
            return self
                .say(chat_id, "The campaign layer is not running in this daemon.")
                .await;
        };
        // The way out of a campaign that will not move; the campaign layer answers in the chat
        // and checks the owner.
        if matches!(sub.as_str(), "cancel" | "stop" | "iptal" | "durdur")
            && let Some(cancel) = source.cancel_by_command(chat_id, &user)
        {
            awaited(cancel).await?;
            return Ok(());
        }
        if matches!(sub.as_str(), "revive" | "resume" | "devam" | "continue") {
            let revived = awaited(source.revive_by_command(chat_id.to_owned(), user)).await?;
            if !revived {
                self.say(
                    chat_id,
                    "Nothing to revive on this chat — only a failed, cancelled, or structurally refused campaign can be continued.",
                )
                .await?;
            }
            return Ok(());
        }
        if CAMPAIGN_WAIVE_SUBS.contains(&sub.as_str()) && source.can_waive() {
            // Taking a GDD row out of judgement is a person's decision.
            if let CommandAuthorization::OwnerOnly { surface } =
                command_privilege(TaskCommand::Campaign, args)
            {
                let what = format!("/campaign {sub}");
                let decision =
                    self.decide_for_caller(caller, surface, &what.into(), None, false)?;
                if !decision.allowed {
                    return self
                        .say_about(chat_id, "Refused: ", &decision.reason, ".")
                        .await;
                }
            }
            let target = words.get(1).cloned().unwrap_or_default();
            let rest = joined(words, 2);
            let reason = JsString::from_units(trim_units(rest.units()).to_vec());
            if target.is_empty() || reason.is_empty() {
                return self
                    .say(
                        chat_id,
                        "Usage: `/campaign waive <row id, label or §section> <reason>` — e.g. `/campaign waive §23.4 parked until the beta`.",
                    )
                    .await;
            }
            awaited(source.waive_by_command(chat_id.to_owned(), user, target, reason)).await?;
            return Ok(());
        }
        let argument = words.get(1);
        let read = if CAMPAIGN_ROWS_SUBS.contains(&sub.as_str()) {
            source.describe_rows(chat_id, argument)
        } else if CAMPAIGN_REJUDGE_SUBS.contains(&sub.as_str()) {
            source.rejudge_by_command(chat_id, argument)
        } else {
            None
        };
        if let Some(read) = read {
            return match read? {
                None => {
                    self.say(
                        chat_id,
                        "No campaign for this project yet — nothing to show.",
                    )
                    .await
                }
                Some(text) => self.markdown_js(chat_id, &text).await,
            };
        }
        let Some(snapshot) = source.describe_status(chat_id)? else {
            return self
                .say(
                    chat_id,
                    "No campaign for this project yet. Share a GDD (or describe the game idea) and the build starts on its own.",
                )
                .await;
        };
        let mut sections = vec![format_campaign_status(&snapshot, None)];
        if let Some(guardian) = self.wired(|w| w.guardian.clone()) {
            sections.push("".into());
            sections.push(format_guardian_status(&guardian.snapshot()?, None));
        }
        self.markdown_js(chat_id, &join(&sections, "\n")).await
    }

    pub(super) async fn handle_measure(&self, chat_id: &str) -> Result<(), AppError> {
        let project = self.wired(|w| w.project_path.clone());
        let Some(project) = project.filter(|p| !p.is_empty()) else {
            return self
                .say(
                    chat_id,
                    "No project path is configured — nothing to measure.",
                )
                .await;
        };
        let measure = match self.wired(|w| w.measurer.clone()) {
            Some(measure) => measure,
            None => {
                loaded_import().await;
                default_measurer()
            }
        };
        let report = match measure(&project) {
            Ok(report) => report,
            Err(error) => {
                let text = format!("Measurement failed: {}", error.message);
                return self.say(chat_id, &text).await;
            }
        };
        let text = format_measurement(&report, &project, None)
            .map_err(|error| AppError::new(error.message))?;
        self.markdown_js(chat_id, &text).await
    }

    pub(super) async fn handle_guardian(&self, chat_id: &str) -> Result<(), AppError> {
        let Some(guardian) = self.wired(|w| w.guardian.clone()) else {
            return self
                .say(
                    chat_id,
                    "The real-tree guardian is not running in this daemon.",
                )
                .await;
        };
        let text = format_guardian_status(&guardian.snapshot()?, None);
        self.markdown_js(chat_id, &text).await
    }
}
