//! `submitCurrentMilestone`: the one place a sprint is handed to the task manager.

use sb_acceptance::campaign::acceptance_prompt::{acceptance_prompt_for, prompted_requirement_ids};
use sb_acceptance::campaign::gdd_scope::entry_screen_in_document;
use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus, PlaceholderArt};
use sb_contracts::tasks::types::{TaskCancelReason, TaskStatus};
use sb_js::number::number_to_string;
use sb_js::{JsString, date};
use sb_log::logger::get_logger_safe;
use sb_orchestrate::supervisor::required_evidence::REQUIRED_EVIDENCE_PREFIX;
use sb_providers::agents::providers::provider_outage::{
    all_providers_cooling_down_ms, describe_provider_outage,
};
use sb_rt::{date_now, detach};
use sb_tasks::tasks::pending_question::unattended_note;
use sb_tasks::tasks::task_manager::SubmitOptions;

use super::super::manager::{info, warn};
use super::super::transition::{current_index, joined, remember_owned_task};
use super::super::{CampaignCell, CampaignManager};
use super::common::{milestone_of, set};
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::{includes, js};

js_regex!(
    BUILD_HYGIENE_PARAGRAPH,
    r"\n\nBUILD HYGIENE\b[^\n]*(?:\n(?!\n)[^\n]*)*",
    "gi"
);
js_regex!(
    BUILD_HYGIENE_LINE,
    r"^[^\n]*\bBUILD HYGIENE\b[^\n]*\n?",
    "gim"
);

const BUILD_HYGIENE: &str = "\n\nBUILD HYGIENE (final sprint): when you are done, the FIRST enabled scene in Build Settings \
must be the entry scene a person opens to play the game, and every scene enabled after it must be \
one the game itself loads (menu, levels, results). Every verification or scaffolding scene \
(the test runner's InitTestScene*, and any scene named for a check, a probe or a sandbox rather \
than for the game) must be DISABLED in Build \
Settings. Do NOT delete scene files that existed before this sprint: \
the write-back carries only deletions of files the system itself wrote, so deleting a \
pre-existing scene costs a turn and changes nothing (measured 2026-09-08: every such delete was \
declined). Your report must name the entry scene and list every scene you disabled.";

/// The `PLAY-THROUGH (final sprint):` paragraph.
fn play_through(sessions: &str, entry_screen: &str) -> String {
    format!(
        "\n\nPLAY-THROUGH (final sprint): the game must register ONE Strada.Core.Play.IPlaythroughDriver \
in its service container — an adapter over its own flow, level and input services (Phase, \
IsSessionActive, Outcome, StartSession(index), Act()). Before you report, run unity_playthrough: \
it boots the entry scene, resolves that driver, starts a session, acts until the session ends, \
records checkpoint frames and judges them. Delivery requires its verdict to be ok — fix what it \
names (no driver registered, a session that never ends, a screen that never changes, a driver \
that refuses to start). Register a Strada.Core.Play.ISessionCatalog as well (SessionCount = how many \
levels/rounds StartSession accepts) and run unity_playthrough with sessions: \"{sessions}\" so every level is \
played to an outcome and the GDD's level count is measured against what is shipped. \
{entry_screen} Then run unity_build_player for the GDD's platform (or the project's \
active target): a delivery is a runnable artifact, and its measured path and size belong in your report. \
Then run unity_run_player on that artifact: it plays the game inside the built player and measures the \
real frame rate — the number the GDD's frame-rate target means.\
\n\n{REQUIRED_EVIDENCE_PREFIX} unity_playthrough sessions=\"{sessions}\"; unity_build_player; unity_run_player"
    )
}

fn entry_screen_sentence(named: Option<&str>) -> String {
    match named {
        Some(named) => format!(
            "It also reports whether the game starts play BY ITSELF after boot. \
This document opens on {named}, so play must NOT start by itself: what has to work is the ROUTE from \
{named} into a level through the same controls a person uses, and back out to the result screen. Wire that route and prove it."
        ),
        None => "It also reports whether the game starts play BY ITSELF after boot; if \
it does not, wire the GDD's entry flow so a person who opens the entry scene is playing, not \
staring at an idle screen."
            .to_owned(),
    }
}

impl CampaignManager {
    /// `submitCurrentMilestone(campaign, { countAttempt })`.
    pub(crate) fn submit_current_milestone(
        &self,
        campaign: &CampaignCell,
        count_attempt: Option<bool>,
    ) -> Result<(), Error> {
        // A RECORDED STOP IS A TRANSITION GUARD, not a note.
        let id = campaign.with(|c| c.id.clone());
        let stored = self.storage.get(&id)?;
        if let Some(stopped) = stored.as_ref().and_then(|s| s.stop_requested_at) {
            info(
                "A stop is recorded for this campaign — not submitting more work",
                [
                    ("id", id.as_str().into()),
                    (
                        "stoppedAt",
                        date::to_iso_string(stopped).unwrap_or_default().into(),
                    ),
                ],
            );
            // …AND THE REFUSAL LANDS SOMEWHERE.
            let (this, cell) = (self.rc(), campaign.clone());
            detach("land a recorded stop", async move {
                this.land_recorded_stop(&cell)
                    .await
                    .map_err(|e| sb_rt::Thrown(e.message()))
            });
            return Ok(());
        }
        // AN OBSOLETE WRITER SUBMITS NOTHING.
        let writing = campaign.with(|c| c.stop_generation.unwrap_or(0.0));
        if let Some(stored) = stored.as_ref()
            && stored.stop_generation.unwrap_or(0.0) > writing
        {
            warn(
                "Refused to submit work from an earlier generation of this campaign",
                [
                    ("id", id.as_str().into()),
                    ("writing", writing.into()),
                    ("stored", stored.stop_generation.unwrap_or(0.0).into()),
                ],
            );
            return Ok(());
        }
        let current = campaign.with(|c| {
            current_index(c)
                .and_then(|at| c.milestones.get(at))
                .map(|m| m.spec.id.clone())
        });
        let Some(milestone_id) = current else {
            return self.halt_unusable_ladder(campaign);
        };
        let milestone = milestone_of(campaign, &milestone_id);
        let Some(milestone) = milestone else {
            return Ok(());
        };
        // THE PREVIOUS LINEAGE IS ABANDONED, SO STOP IT.
        if let Some(task_id) = milestone
            .evidence
            .task_id
            .as_deref()
            .filter(|t| !t.is_empty())
        {
            // `catch { /* already settled */ }`
            let _ = self.cancel_previous_tip(&id, &milestone_id, task_id);
        }
        // Record what the sprint starts from; first submission only.
        if milestone.evidence.placeholder_art_at_start.is_none()
            && let Some(art) = self.measure_placeholder_art(&id)
        {
            set(campaign, &milestone_id, &["placeholderArtAtStart"], |m| {
                m.evidence.placeholder_art_at_start = Some(PlaceholderArt {
                    sprites: art.sprites,
                    placeholders: art.placeholders,
                });
            });
        }
        // THE FINAL SPRINT OWNS BUILD HYGIENE.
        let is_final = campaign.with(|c| c.current_milestone == c.milestones.len() as f64 - 1.0);
        if is_final {
            self.append_final_sprint_directives(campaign, &milestone_id)?;
            self.attach_structure_measurement(campaign, &milestone_id)?;
        }
        // NO PROVIDER, NO TASK.
        let outage_wait_ms = all_providers_cooling_down_ms(&self.health);
        if outage_wait_ms > 0.0 {
            return self.park_before_start(campaign, &milestone_id, outage_wait_ms);
        }
        set(
            campaign,
            &milestone_id,
            &[
                "startedAtMs",
                "attemptStartedAtMs",
                "reconcileDeferredSince",
            ],
            |m| {
                m.status = MilestoneStatus::Running;
                m.evidence.started_at_ms.get_or_insert_with(date_now);
                // Every submit is a new attempt at proof, so the freshness clock moves.
                m.evidence.attempt_started_at_ms = Some(date_now());
                // A new attempt gets a new deferral clock.
                m.budgets.reconcile_deferred_since = None;
                if count_attempt != Some(false) {
                    m.budgets.attempts += 1.0;
                }
            },
        );
        campaign.with(|c| c.state = CampaignState::Executing);
        // Attempt N+1 must know what attempt N ACHIEVED, not only how it died.
        let Some(milestone) = milestone_of(campaign, &milestone_id) else {
            return Ok(());
        };
        let previous = milestone.evidence.task_id.clone();
        let previous = previous.as_deref().filter(|t| !t.is_empty());
        let prior_progress = match previous {
            Some(task_id) => self.task_manager.prior_progress_summary(task_id)?,
            None => JsString::new(),
        };
        // THE GDD ROWS THIS SPRINT IS JUDGED ON, rebuilt from the ledger on every submit.
        let (acceptance, prompted) = campaign.with(|c| {
            (
                acceptance_prompt_for(
                    c.requirements.as_ref(),
                    c.gdd_path.as_deref(),
                    &milestone,
                    self.scope_gate_mode,
                ),
                prompted_requirement_ids(c.requirements.as_ref(), &milestone, self.scope_gate_mode),
            )
        });
        set(campaign, &milestone_id, &["promptedRequirementIds"], |m| {
            m.evidence.prompted_requirement_ids = Some(prompted);
        });
        let (chat_id, channel_type, user_id, conversation_id) = campaign.with(|c| {
            (
                c.chat_id.clone(),
                c.channel_type.clone(),
                c.user_id.clone(),
                c.conversation_id.clone(),
            )
        });
        let tip = match previous {
            Some(task_id) => self.task_manager.find_latest_lineage_task(task_id)?,
            None => None,
        };
        let note = unattended_note(tip.as_ref().and_then(|t| t.result.as_ref()));
        let prompt = joined(&[
            milestone.spec.prompt.clone(),
            acceptance,
            prior_progress,
            note.into(),
        ]);
        // A NEW GENERATION after a deliberate stop starts its own lineage.
        let parent_id = previous
            .filter(|task_id| !self.lineage_was_cancelled_on_purpose(task_id))
            .map(str::to_owned);
        let options = SubmitOptions {
            user_id: Some(user_id),
            conversation_id,
            campaign_id: Some(id.clone()),
            parent_id,
            ..SubmitOptions::default()
        };
        let task = self
            .task_manager
            .submit(&chat_id, &channel_type, &prompt, options)?;
        // THE LINEAGE ROOT, not every retry's id.
        let root = self.lineage_root_of(&task.id);
        set(campaign, &milestone_id, &["taskId", "taskIds"], |m| {
            m.evidence.task_id = Some(task.id.clone());
            remember_owned_task(m, &root);
        });
        self.persist(campaign, false)?;
        let Some(milestone) = milestone_of(campaign, &milestone_id) else {
            return Ok(());
        };
        info(
            "Campaign milestone submitted",
            [
                ("id", id.into()),
                ("milestone", milestone_id.into()),
                ("title", milestone.spec.title.into()),
                ("attempt", milestone.budgets.attempts.into()),
            ],
        );
        Ok(())
    }

    fn cancel_previous_tip(
        &self,
        id: &str,
        milestone_id: &str,
        task_id: &str,
    ) -> Result<(), sb_contracts::AppError> {
        let Some(tip) = self.task_manager.find_latest_lineage_task(task_id)? else {
            return Ok(());
        };
        if !tip.id.is_empty()
            && tip.status != TaskStatus::Completed
            && tip.status != TaskStatus::Cancelled
        {
            // "superseded": the next attempt is this task's child.
            self.task_manager
                .cancel(&tip.id, Some(TaskCancelReason::Superseded))?;
            info(
                "Cancelled the milestone's previous lineage before resubmitting",
                [
                    ("id", id.into()),
                    ("milestone", milestone_id.into()),
                    ("taskId", tip.id.as_str().into()),
                ],
            );
        }
        Ok(())
    }

    /// NEVER a silent delivery: a missing milestone means a corrupt or overrun ladder.
    fn halt_unusable_ladder(&self, campaign: &CampaignCell) -> Result<(), Error> {
        let (id, at, total) =
            campaign.with(|c| (c.id.clone(), c.current_milestone, c.milestones.len() as f64));
        let message = JsString::from(
            format!(
                "Ladder is unusable: milestone index {} of {}. The plan may have been lost or corrupted; reply **kampanya devam** to replan from the GDD.",
                number_to_string(at),
                number_to_string(total)
            )
            .as_str(),
        );
        campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.last_error = Some(message.clone());
        });
        self.persist(campaign, false)?;
        let mut meta = sb_log::logger::Meta::new();
        meta.insert("id", sb_log::logger::MetaValue::from(id));
        meta.insert("currentMilestone", sb_log::logger::MetaValue::from(at));
        meta.insert("milestones", sb_log::logger::MetaValue::from(total));
        let _ = get_logger_safe().error(
            "Campaign ladder unusable — refusing to declare delivery",
            Some(meta),
        );
        self.tell(campaign, joined(&["❌ Campaign halted: ".into(), message]));
        Ok(())
    }

    fn append_final_sprint_directives(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<(), Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let stripped = BUILD_HYGIENE_PARAGRAPH.sub(milestone.spec.prompt.units(), "")?;
        let mut prompt = BUILD_HYGIENE_LINE.sub(&stripped, "")?;
        if !includes(&prompt, "BUILD HYGIENE (final sprint):") {
            prompt.extend(BUILD_HYGIENE.encode_utf16());
        }
        let text = js(prompt.clone());
        set(campaign, milestone_id, &["prompt"], |m| {
            m.spec.prompt = text
        });
        // THE FINAL SPRINT PLAYS THE GAME.
        if !includes(&prompt, "PLAY-THROUGH (final sprint):") {
            // WHAT THIS COORDINATOR WILL ASK FOR ITSELF.
            let sessions = self
                .player_run_spec(Some(campaign), None)?
                .sessions
                .unwrap_or_else(|| "all".to_owned());
            // THE DOCUMENT'S OWN ENTRY FLOW, not one game's.
            let named = entry_screen_in_document(self.call_gdd_text_of(Some(campaign))?)?;
            let paragraph = play_through(&sessions, &entry_screen_sentence(named.as_deref()));
            prompt.extend(paragraph.encode_utf16());
            let text = js(prompt);
            set(campaign, milestone_id, &["prompt"], |m| {
                m.spec.prompt = text
            });
        }
        Ok(())
    }

    fn park_before_start(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        outage_wait_ms: f64,
    ) -> Result<(), Error> {
        let delay_ms = outage_wait_ms + 60_000.0;
        set(campaign, milestone_id, &["status"], |m| {
            m.status = MilestoneStatus::Pending;
        });
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let message = joined(&[
            milestone.spec.title.clone(),
            format!(
                " not started: every provider is in cooldown ({})",
                describe_provider_outage(&self.health, None)
            )
            .into(),
        ]);
        let due = date_now() + delay_ms;
        let id = campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.last_error = Some(message);
            c.auto_revive_at = Some(due);
            c.id.clone()
        });
        self.persist(campaign, false)?;
        let due = campaign.with(|c| c.auto_revive_at);
        self.schedule_auto_revive(&id, delay_ms, due);
        info(
            "Campaign milestone parked — every provider is cooling down, nothing submitted",
            [
                ("id", id.into()),
                ("milestone", milestone_id.into()),
                ("reviveInMs", delay_ms.into()),
            ],
        );
        let cause = self.outage_cause(&campaign.with(|c| c.last_error.clone()).unwrap_or_default());
        let line = joined(&[
            "⏸️ Campaign paused before starting **".into(),
            milestone.spec.title,
            "**: every provider is in cooldown.\nCause: ".into(),
            cause,
            format!(
                "\nSelf-revival armed for {}. Reply **kampanya devam** to try sooner.",
                self.locale_time(due.unwrap_or(f64::NAN))
            )
            .into(),
        ]);
        self.tell(campaign, line);
        Ok(())
    }
}
