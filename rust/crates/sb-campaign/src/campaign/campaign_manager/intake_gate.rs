//! The approval gate, a new campaign, the draft and the planning launch.

use sb_acceptance::campaign::model::{
    Campaign, CampaignMilestone, CampaignState, DeliveryState, MilestoneSpec, MilestoneStatus,
    PlanCoverage, StartedFrom,
};
use sb_acceptance::campaign::requirement_ledger::{reown_ledger, sync_requirement_ids};
use sb_acceptance::campaign::requirement_rows::OwnerCandidate;
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_acceptance::campaign::types::generate_campaign_id;
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::tasks::types::ACTIVE_STATUSES;
use sb_js::path::{dirname, join};
use sb_js::{JsError, JsString, js_join, trim_units};
use sb_providers::agents::providers::provider_outage::all_providers_cooling_down_ms;
use sb_rt::{Owned, Thrown, date_now, detach, set_timeout, start};
use sb_tasks::tasks::task_manager::SubmitOptions;
use sb_unity::agents::style::style_analysis::Source;
use sb_unity::agents::style::style_profile::save_style_profile;

use super::commands::{CONFIRM_GATE_REPLY, CampaignContext};
use super::coverage::{max2, min2};
use super::gdd_repository::{held_document_name, path_is_inside_project, read_gdd_file, sha256_of};
use super::manager::{info, warn};
use super::prompts::gdd_draft_prompt;
use super::report::capitalised;
use super::transition::joined;
use super::{CampaignCell, CampaignManager};
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::js;

/// setTimeout's own ceiling (~24.8 days): a longer delay fires at once.
pub const MAX_TIMER_DELAY_MS: f64 = 2_147_483_647.0;

js_regex!(CAPTURE, r"captur", "i");

/// What `newCampaign` is seeded with.
#[derive(Default)]
struct Seed {
    idea_text: Option<JsString>,
    gdd_text: Option<JsString>,
    gdd_path: Option<String>,
    gdd_to_confirm: Option<bool>,
    started_from: Option<StartedFrom>,
}

impl CampaignManager {
    /// A document a message pointed a whole-game build at in any form but the plain one, held
    /// at the approval gate the idea path stops at.
    pub fn hold_at_approval_gate(
        &self,
        ctx: &CampaignContext,
        request: &JsString,
        gdd_text: &JsString,
        gdd_path: Option<&str>,
    ) -> Result<CampaignCell, Error> {
        let kept = gdd_path.and_then(|path| self.keep_gdd_text(gdd_text, path));
        let seed = Seed {
            idea_text: Some(request.clone()),
            gdd_text: kept.is_none().then(|| gdd_text.clone()),
            gdd_path: kept,
            gdd_to_confirm: Some(true),
            started_from: Some(StartedFrom::ConfirmedDesign),
        };
        let campaign = self.new_campaign(ctx, seed)?;
        campaign.with(|c| c.state = CampaignState::AwaitingApproval);
        if self.persist(&campaign, false)? {
            self.arm_approval_expiry(&campaign.with(|c| c.id.clone()))?;
        }
        Ok(campaign)
    }

    /// Idea mode: draft the GDD first, then stop at the single approval gate.
    pub fn start_from_idea(
        &self,
        ctx: &CampaignContext,
        idea_text: &JsString,
    ) -> Result<CampaignCell, Error> {
        let seed = Seed {
            idea_text: Some(idea_text.clone()),
            started_from: Some(StartedFrom::Idea),
            ..Seed::default()
        };
        let campaign = self.new_campaign(ctx, seed)?;
        self.submit_draft(&campaign, None)?;
        Ok(campaign)
    }

    /// GDD mode: the design document already exists, so there is NO approval gate. Returns the
    /// campaign at once; the plan goes on by itself.
    pub fn start_from_gdd(
        &self,
        ctx: &CampaignContext,
        gdd_text: &JsString,
        gdd_path: Option<&str>,
    ) -> Result<CampaignCell, Error> {
        let seed = Seed {
            gdd_text: Some(gdd_text.clone()),
            gdd_path: gdd_path.and_then(|path| self.keep_gdd_text(gdd_text, path)),
            started_from: Some(StartedFrom::NamedDesign),
            ..Seed::default()
        };
        let campaign = self.new_campaign(ctx, seed)?;
        self.launch_detached(campaign.with(|c| c.id.clone()));
        Ok(campaign)
    }

    /// `void this.planAndLaunch(id)`.
    pub(crate) fn launch_detached(&self, campaign_id: String) {
        let this = self.rc();
        detach("planAndLaunch", async move {
            this.plan_and_launch(&campaign_id)
                .await
                .map_err(|e| Thrown(e.message()))
        });
    }

    /// The gate does not wait forever: armed whenever it opens, and again at boot.
    pub(crate) fn arm_approval_expiry(&self, campaign_id: &str) -> Result<(), Error> {
        let Some(fresh) = self.storage.get(campaign_id)? else {
            return Ok(());
        };
        if fresh.state != CampaignState::AwaitingApproval {
            return Ok(());
        }
        let wait = max2(
            Some(0.0),
            Some(fresh.updated_at + self.approval_timeout_ms - date_now()),
        );
        let due_in_ms = min2(Some(MAX_TIMER_DELAY_MS), wait).unwrap_or_default();
        let (this, id) = (self.rc(), campaign_id.to_owned());
        set_timeout(sb_js::timer_delay(due_in_ms), move || {
            let (manager, campaign) = (this.clone(), id.clone());
            this.call_enqueue_settle(
                &id,
                Box::new(move || {
                    Box::pin(async move {
                        let (this, campaign) = (manager.clone(), campaign.clone());
                        start(async move { this.expire_approval_gate(&campaign).await })
                            .await
                            .map_err(Error::into_app)
                    })
                }),
            );
        })
        .unref();
        Ok(())
    }

    async fn expire_approval_gate(&self, campaign_id: &str) -> Result<(), Error> {
        if !self.storage.is_open() {
            return Ok(());
        }
        // Answered, revised or cancelled meanwhile: the gate is not waiting.
        let Some(fresh) = self.storage.get(campaign_id)? else {
            return Ok(());
        };
        if fresh.state != CampaignState::AwaitingApproval || !self.is_ours(&fresh) {
            return Ok(());
        }
        // Written to since this timer was armed: the clock runs from that write.
        if date_now() < fresh.updated_at + self.approval_timeout_ms {
            return self.arm_approval_expiry(campaign_id);
        }
        let hours = max2(
            Some(1.0),
            Some(sb_js::number::round(self.approval_timeout_ms / 3_600_000.0)),
        )
        .unwrap_or_default();
        let hours_text = sb_js::number::number_to_string(hours);
        let fresh = Owned::new(fresh);
        fresh.with(|c| {
            c.state = CampaignState::Cancelled;
            c.last_error =
                Some(format!("the GDD approval gate expired — no answer in {hours_text} h").into());
        });
        if !self.persist(&fresh, false)? {
            return Ok(());
        }
        info(
            "Campaign GDD approval gate expired",
            [("id", campaign_id.into()), ("hours", hours.into())],
        );
        // The user's own document is no draft of ours.
        let (to_confirm, path) =
            fresh.with(|c| (c.gdd_to_confirm == Some(true), c.gdd_path.clone()));
        let waited = if to_confirm {
            joined(&[
                capitalised(&held_document_name(path.as_deref())),
                format!(
                    " waited {hours_text} h for you to confirm it as the design with no answer"
                )
                .into(),
            ])
        } else {
            let at = path
                .filter(|p| !p.is_empty())
                .map_or_else(String::new, |p| format!(" at `{p}`"));
            format!("The GDD draft{at} waited {hours_text} h for approval with no answer").into()
        };
        let reopen = if to_confirm { "it" } else { "the same draft" };
        let line = joined(&[
            waited,
            format!(
                ", so the campaign is parked and this chat and project are free again. Reply **kampanya devam** to reopen the gate on {reopen}."
            )
            .into(),
        ]);
        self.tell(&fresh, line).await;
        Ok(())
    }

    /// Idea mode whose GDD nobody has approved yet: the work to resume is the gate or the
    /// DRAFT, not planning. Approval, not file presence.
    pub(crate) fn is_idea_mode_before_approval(&self, campaign: &CampaignCell) -> bool {
        campaign.with(|c| idea_mode_before_approval(c))
    }

    /// Put an unapproved idea-mode campaign back where a person decides. `lead` opens the chat
    /// message; without it the move is silent.
    pub(crate) async fn reenter_approval_gate(
        &self,
        campaign: &CampaignCell,
        lead: Option<&str>,
    ) -> Result<(), Error> {
        let (to_confirm, path) =
            campaign.with(|c| (c.gdd_to_confirm == Some(true), c.gdd_path.clone()));
        if to_confirm {
            let (this, cell, lead) = (self.rc(), campaign.clone(), lead.map(str::to_owned));
            return start(async move { this.reenter_confirm_gate(&cell, lead.as_deref()).await })
                .await;
        }
        let draft = path
            .as_deref()
            .and_then(|path| read_gdd_file(&self.project_root, path));
        if draft.is_none() {
            self.persist(campaign, false)?;
            if let Some(lead) = lead {
                self.tell(
                    campaign,
                    format!("{lead} — rewriting the GDD from your idea.").into(),
                )
                .await;
            }
            self.submit_draft(campaign, None)?;
            return Ok(());
        }
        campaign.with(|c| c.state = CampaignState::AwaitingApproval);
        if !self.persist(campaign, false)? {
            return Ok(());
        }
        self.arm_approval_expiry(&campaign.with(|c| c.id.clone()))?;
        let Some(lead) = lead else {
            return Ok(());
        };
        let (path, attempts) = campaign.with(|c| (c.gdd_path.clone(), c.draft_attempts));
        let line = format!(
            "{lead} — the GDD draft at `{}` was never approved, so the build does not start from it. Review it — reply **evet/onay** to start the build, or **revise: <what to change>** (revision {} of max {}).",
            path.unwrap_or_default(),
            sb_js::number::number_to_string(attempts + 1.0),
            sb_js::number::number_to_string(self.max_draft_attempts),
        );
        self.tell(campaign, line.into()).await;
        Ok(())
    }

    /// Back at the gate on the document the user named, or parked when it can no longer be
    /// read, never a draft.
    async fn reenter_confirm_gate(
        &self,
        campaign: &CampaignCell,
        lead: Option<&str>,
    ) -> Result<(), Error> {
        let (path, text) = campaign.with(|c| (c.gdd_path.clone(), c.gdd_text.clone()));
        let held = match &path {
            Some(path) => read_gdd_file(&self.project_root, path),
            None => text,
        };
        let name = held_document_name(path.as_deref());
        if held.is_none() {
            let place = path.unwrap_or_else(|| "its text".to_owned());
            campaign.with(|c| {
                c.state = CampaignState::Cancelled;
                c.last_error = Some(
                    format!("the document held at the approval gate ({place}) could not be read")
                        .into(),
                );
            });
            if !self.persist(campaign, false)? {
                return Ok(());
            }
            let line = joined(&[
                lead.unwrap_or("The campaign is parked").into(),
                " — I could not read ".into(),
                name,
                " any more, and I write no design in its place. Send the build again, naming the design.".into(),
            ]);
            self.tell(campaign, line).await;
            return Ok(());
        }
        campaign.with(|c| c.state = CampaignState::AwaitingApproval);
        if !self.persist(campaign, false)? {
            return Ok(());
        }
        self.arm_approval_expiry(&campaign.with(|c| c.id.clone()))?;
        let Some(lead) = lead else {
            return Ok(());
        };
        let line = joined(&[
            lead.into(),
            " — ".into(),
            name,
            " was never confirmed as the design, so the build does not start from it. ".into(),
            CONFIRM_GATE_REPLY.into(),
        ]);
        self.tell(campaign, line).await;
        Ok(())
    }

    fn new_campaign(&self, ctx: &CampaignContext, seed: Seed) -> Result<CampaignCell, Error> {
        let now = date_now();
        let random = self.random.clone();
        let campaign = Campaign {
            id: generate_campaign_id(date_now(), move || random()),
            chat_id: ctx.chat_id.clone(),
            channel_type: ctx.channel_type.clone(),
            user_id: ctx.user_id.clone(),
            conversation_id: ctx.conversation_id.clone(),
            project_root: self.project_root.clone(),
            state: CampaignState::Planning,
            // THE APPROVED DOCUMENT HAS ONE VERSION: its hash is fixed at intake.
            gdd_sha256: seed.gdd_text.as_ref().map(sha256_of),
            idea_text: seed.idea_text,
            started_from: seed.started_from,
            gdd_path: seed.gdd_path,
            gdd_to_confirm: seed.gdd_to_confirm,
            plan_coverage: None,
            gdd_text: seed.gdd_text,
            gdd_revision: None,
            draft_task_id: None,
            draft_attempts: 0.0,
            draft_deferred_since: None,
            milestones: Vec::new(),
            current_milestone: 0.0,
            created_at: now,
            updated_at: now,
            last_error: None,
            auto_revive_at: None,
            stop_requested_at: None,
            stop_generation: None,
            requirements: None,
            requirements_unreadable: None,
            check_faults: None,
            scope_gate_since: None,
            delivery: DeliveryState::default(),
        };
        let cell = Owned::new(campaign.into());
        // Persist at birth: planAndLaunch re-reads from storage.
        self.persist(&cell, false)?;
        Ok(cell)
    }

    pub(crate) fn submit_draft(
        &self,
        campaign: &CampaignCell,
        revision_note: Option<&JsString>,
    ) -> Result<(), Error> {
        let (chat_id, channel_type, prompt, options) = campaign.with(|c| {
            c.state = CampaignState::DraftingGdd;
            // A new draft attempt gets a new deferral clock.
            c.draft_deferred_since = None;
            let idea = c.idea_text.clone().unwrap_or_default();
            (
                c.chat_id.clone(),
                c.channel_type.clone(),
                gdd_draft_prompt(&idea, revision_note, c.gdd_path.as_deref()),
                SubmitOptions {
                    user_id: Some(c.user_id.clone()),
                    conversation_id: c.conversation_id.clone(),
                    campaign_id: Some(c.id.clone()),
                    ..SubmitOptions::default()
                },
            )
        });
        let task = self
            .task_manager
            .submit(&chat_id, &channel_type, &prompt, options)?;
        campaign.with(|c| c.draft_task_id = Some(task.id));
        self.persist(campaign, false)?;
        Ok(())
    }

    pub(crate) async fn plan_and_launch(&self, campaign_id: &str) -> Result<(), Error> {
        let Some(campaign) = self.storage.get(campaign_id)? else {
            return Ok(());
        };
        let campaign = Owned::new(campaign);
        // THE GATE IS THE ONLY WAY IN for an idea-mode campaign.
        if self.is_idea_mode_before_approval(&campaign) {
            warn(
                "Refused to plan an idea-mode campaign whose GDD was never approved",
                [("id", campaign_id.into())],
            );
            let (this, cell) = (self.rc(), campaign.clone());
            return start(async move {
                this.reenter_approval_gate(&cell, Some("Not planning yet"))
                    .await
            })
            .await;
        }
        // DISCOVERY IS FOR A ROW THAT CARRIES NO DOCUMENT.
        let undocumented = campaign.with(|c| {
            c.state = CampaignState::Planning;
            c.gdd_path.as_deref().unwrap_or_default().is_empty() && c.gdd_text.is_none()
        });
        if undocumented {
            let newest = self.call_find_newest_gdd_path(None)?;
            campaign.with(|c| c.gdd_path = newest);
        }
        self.persist(&campaign, false)?;

        if let Err(error) = self.plan_ladder(&campaign).await {
            self.land_planning_failure(&campaign, &error).await?;
        }
        Ok(())
    }

    /// The `try` of `planAndLaunch`.
    async fn plan_ladder(&self, campaign: &CampaignCell) -> Result<(), Error> {
        let (id, gdd_text, gdd_path) =
            campaign.with(|c| (c.id.clone(), c.gdd_text.clone(), c.gdd_path.clone()));
        let text_for_planning = gdd_text.clone().or_else(|| {
            gdd_path
                .as_deref()
                .and_then(|path| read_gdd_file(&self.project_root, path))
        });
        let Some(text) = text_for_planning.filter(|t| !t.is_empty()) else {
            let place = gdd_path.unwrap_or_else(|| "docs/ (no GDD document found)".to_owned());
            return Err(Error::new(format!(
                "GDD not readable at {place} — cannot plan the ladder"
            )));
        };
        // Every sprint prompt references the GDD by this path. Materialize the text we
        // planned from, inside the project, and adopt a path only when its file holds it.
        if let Some(intake) = &gdd_text {
            let target = gdd_path.clone().unwrap_or_else(|| "docs/GDD.md".to_owned());
            self.materialize_gdd(&id, &target, intake);
            if gdd_path.is_none()
                && read_gdd_file(&self.project_root, &target).as_ref() == Some(intake)
            {
                campaign.with(|c| c.gdd_path = Some(target));
            }
        }

        let style_summary = self.analyze_style(&id, &text).await;

        let gdd_path = campaign.with(|c| c.gdd_path.clone().map(JsString::from));
        let note = js(trim_units(style_summary.units()).to_vec());
        let planner = self.planner.clone();
        let (planned_text, gate) = (text.clone(), self.scope_gate_mode);
        let ladder = for_campaign(id.clone(), move || {
            start(async move {
                planner
                    .plan_milestones(
                        &planned_text,
                        gdd_path.as_ref(),
                        Some(&note).filter(|n| !n.is_empty()),
                        // The gate's own mode, so the prompts it plans name only checks
                        // that exist.
                        Some(gate),
                    )
                    .await
            })
        })
        .await?;

        let mut milestones = Vec::new();
        for (i, m) in ladder.ladder.milestones.iter().enumerate() {
            milestones.push(CampaignMilestone {
                spec: MilestoneSpec {
                    id: format!("m{}", i + 1),
                    title: m.title.clone(),
                    prompt: m.prompt.clone(),
                    covered_sections: (!m.covered_sections.is_empty())
                        .then(|| m.covered_sections.clone()),
                    deliverables: (!m.deliverables.is_empty()).then(|| m.deliverables.clone()),
                    // Read the PLANNER's wording, once, before anything is appended.
                    visual_gate_armed: Some(CAPTURE.test(m.prompt.units())?),
                    ..MilestoneSpec::default()
                },
                status: MilestoneStatus::Pending,
                evidence: Default::default(),
                budgets: Default::default(),
            });
        }
        // The plan against the GDD's measured section inventory. Never silent.
        let uncovered = &ladder.uncovered_sections;
        let coverage = PlanCoverage {
            covered: ladder.total_sections - uncovered.len() as f64,
            total: ladder.total_sections,
            uncovered: uncovered.iter().take(40).cloned().collect(),
            excluded: ladder.ladder.excluded.iter().take(30).cloned().collect(),
            min_milestones: ladder.min_milestones,
            max_milestones: ladder.max_milestones,
        };
        campaign.with(|c| {
            c.milestones = milestones;
            c.plan_coverage = Some(coverage);
        });
        if !uncovered.is_empty() {
            warn(
                "Campaign plan leaves GDD sections unclaimed",
                [
                    ("id", id.as_str().into()),
                    ("uncovered", list_value(uncovered.iter().take(20))),
                    ("total", ladder.total_sections.into()),
                ],
            );
        }
        // Name the sprints where the captured frame was not demanded.
        let ungated: Vec<JsString> = campaign.with(|c| {
            c.milestones
                .iter()
                .filter(|m| m.spec.visual_gate_armed != Some(true))
                .map(|m| m.spec.id.as_str().into())
                .collect()
        });
        if !ungated.is_empty() {
            warn(
                "Planner omitted the captured-frame demand — visual gate will not run for these sprints",
                [
                    ("id", id.as_str().into()),
                    ("milestones", list_value(ungated.iter())),
                ],
            );
        }
        campaign.with(|c| c.current_milestone = 0.0);
        // A replanned ladder reuses m1…mN for different sprints: its rows are owned again.
        let reown = self.scope_gate_mode != ScopeGateMode::Off
            && campaign.with(|c| c.requirements.is_some());
        if reown {
            let options = self.call_ledger_options(campaign)?;
            campaign.with(|c| reown_rows(&mut c.campaign, &options))?;
        }
        self.persist(campaign, false)?;
        // THE GDD'S ROWS, owned by the ladder just planned.
        let ledger = self.call_ensure_ledger(campaign).await?;
        if ledger.changed {
            self.persist(campaign, false)?;
        }

        let message = campaign.with(|c| ladder_message(c, &style_summary, ledger.note.as_ref()));
        self.tell(campaign, message).await;
        self.call_submit_current_milestone(campaign, None)
    }

    /// Best effort: planning goes on with the text in memory.
    fn materialize_gdd(&self, id: &str, target: &str, text: &JsString) {
        let full = join(&[&self.project_root, target]);
        if std::path::Path::new(&full).exists()
            || !path_is_inside_project(&self.project_root, target)
        {
            return;
        }
        let written = sb_log::node_fs::make_dirs(std::path::Path::new(&dirname(&full)))
            .and_then(|()| std::fs::write(&full, text.to_string_lossy()));
        if written.is_ok() {
            warn(
                "GDD file was missing at its referenced path — materialized from campaign text",
                [("id", id.into()), ("gddPath", target.into())],
            );
        }
    }

    /// Derive the game's style from its own GDD. A failed analysis degrades to tool defaults.
    async fn analyze_style(&self, id: &str, text: &JsString) -> JsString {
        let Some(analysis) = self.style_analysis.clone() else {
            return JsString::new();
        };
        // `await import("../agents/style/style-profile.js")`
        sb_rt::yield_now().await;
        let text = text.clone();
        let analyzed = for_campaign(id.to_owned(), move || {
            start(async move { analysis.analyze(&text).await.map_err(Error::from) })
        })
        .await;
        let summary = analyzed.and_then(|found| {
            save_style_profile(&self.project_root, &found.profile)
                .map_err(|e| Error::new(e.to_string()))?;
            Ok(style_line(&found.profile, found.source == Source::Llm))
        });
        summary.unwrap_or_else(|error| {
            warn(
                "Style analysis failed at plan time — tools will use stock defaults",
                [("error", error.message().into())],
            );
            JsString::new()
        })
    }

    /// The `catch` of `planAndLaunch`.
    async fn land_planning_failure(
        &self,
        campaign: &CampaignCell,
        error: &Error,
    ) -> Result<(), Error> {
        let message = JsString::from(error.message());
        campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.last_error = Some(message.clone());
        });
        // A planning failure caused by a full provider outage is a scheduled wait. Arm ONLY
        // on a measured outage: planning has no attempt budget.
        let outage_wait_ms = all_providers_cooling_down_ms(&self.health);
        if outage_wait_ms > 0.0 {
            let delay_ms = outage_wait_ms.max(60_000.0) + 60_000.0;
            let due = date_now() + delay_ms;
            let id = campaign.with(|c| {
                c.auto_revive_at = Some(due);
                c.id.clone()
            });
            self.persist(campaign, false)?;
            self.schedule_auto_revive(&id, delay_ms, Some(due));
            let due = campaign.with(|c| c.auto_revive_at).unwrap_or(due);
            let clock = sb_js::date::to_locale_time_string(due, sb_js::date::system_zone().1);
            let line = joined(&[
                "⏸️ Campaign paused by a provider outage before the milestone ladder could be planned.\nCause: ".into(),
                self.outage_cause(&message),
                format!(
                    "\nSelf-revival armed for {clock} (when the provider chain recovers). Reply **kampanya devam** to revive sooner."
                )
                .into(),
            ]);
            self.tell(campaign, line).await;
            return Ok(());
        }
        self.persist(campaign, false)?;
        let last = campaign.with(|c| c.last_error.clone().unwrap_or_default());
        let line = joined(&[
            "Campaign could not plan the milestone ladder: ".into(),
            last,
            "\nReply **kampanya devam** to replan from the GDD.".into(),
        ]);
        self.tell(campaign, line).await;
        Ok(())
    }

    /// A person's stop of the GDD draft, carried out: `failed` and revivable.
    pub(crate) async fn land_draft_stop(&self, campaign: &CampaignCell) -> Result<(), Error> {
        campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.auto_revive_at = None;
            c.last_error = Some("NOT DELIVERED — the GDD draft was cancelled".into());
            // a person's stop owes no delivery report (see landRecordedStop)
            c.delivery.delivery_reported = Some(true);
        });
        if !self.persist(campaign, false)? {
            return Ok(());
        }
        self.cancel_draft_task(campaign);
        let id = campaign.with(|c| c.id.clone());
        info(
            "Campaign stopped: its GDD draft was cancelled on purpose",
            [("id", id.into())],
        );
        self.tell(
            campaign,
            "🛑 The GDD draft was cancelled, so the campaign stops here. Reply **kampanya devam** to start it again.".into(),
        )
        .await;
        Ok(())
    }

    /// Cancel what still runs of the draft's lineage.
    pub(crate) fn cancel_draft_task(&self, campaign: &CampaignCell) {
        let Some(draft) = campaign
            .with(|c| c.draft_task_id.clone())
            .filter(|id| !id.is_empty())
        else {
            return;
        };
        // What throws here: already settled.
        let _ = self
            .task_manager
            .find_latest_lineage_task(&draft)
            .and_then(|tip| match tip {
                Some(tip) if ACTIVE_STATUSES.contains(&tip.status) => {
                    self.task_manager.cancel(&tip.id, None).map(drop)
                }
                _ => Ok(()),
            });
    }
}

pub(crate) fn idea_mode_before_approval(c: &Campaign) -> bool {
    c.idea_text.as_ref().is_some_and(|t| !t.is_empty())
        && (c.gdd_sha256.is_none() || c.gdd_revision.is_none())
}

fn reown_rows(
    campaign: &mut Campaign,
    options: &sb_acceptance::campaign::requirement_ledger::LedgerReadOptions,
) -> Result<(), JsError> {
    let Some(ledger) = &campaign.requirements else {
        return Ok(());
    };
    let owners: Vec<OwnerCandidate> = campaign
        .milestones
        .iter()
        .map(|m| OwnerCandidate {
            id: m.spec.id.clone(),
            covered_sections: m.spec.covered_sections.clone(),
            prompt: Some(m.spec.prompt.clone()),
        })
        .collect();
    let owned = reown_ledger(ledger, &owners, options)?;
    sync_requirement_ids(&mut campaign.milestones, &owned.rows);
    campaign.requirements = Some(owned);
    Ok(())
}

fn list_value<'a>(items: impl Iterator<Item = &'a JsString>) -> sb_js::json::Value {
    sb_js::json::Value::Array(items.map(|s| s.clone().into()).collect())
}

fn style_line(
    profile: &sb_unity::agents::style::style_profile::StyleProfile,
    from_llm: bool,
) -> JsString {
    let source = if from_llm {
        "GDD-derived"
    } else {
        "keyword-derived, review it"
    };
    let palette: Vec<JsString> = profile.palette.iter().take(4).cloned().collect();
    let outline = if profile.outline.width > 0.0 {
        format!(
            ", outline ×{}",
            sb_js::number::number_to_string(profile.outline.width)
        )
    } else {
        ", no outline".to_owned()
    };
    joined(&[
        format!(
            "\nStyle ({source}): {} / {}, palette ",
            profile.family, profile.pipeline
        )
        .into(),
        js_join(&palette, " "),
        format!("{outline} — stored at style.json.").into(),
    ])
}

/// The message that announces a planned ladder.
fn ladder_message(c: &Campaign, style_summary: &JsString, note: Option<&JsString>) -> JsString {
    let number = sb_js::number::number_to_string;
    let coverage_line = c.plan_coverage.as_ref().map_or_else(JsString::new, |p| {
        let mut line = JsString::from(format!(
            "\nPlan covers {}/{} GDD sections (ladder sized {}–{} from the measured scope)",
            number(p.covered),
            number(p.total),
            number(p.min_milestones),
            number(p.max_milestones),
        ));
        if !p.uncovered.is_empty() {
            line.push_str("; UNPLANNED: ");
            let head: Vec<JsString> = p.uncovered.iter().take(8).cloned().collect();
            line.push(&js_join(&head, ", "));
            if p.uncovered.len() > 8 {
                line.push_str(", …");
            }
        }
        if !p.excluded.is_empty() {
            line.push_str("; excluded by the GDD: ");
            let head: Vec<JsString> = p.excluded.iter().take(4).cloned().collect();
            line.push(&js_join(&head, "; "));
        }
        line.push_str(".");
        line
    });
    let sprints: Vec<JsString> = c
        .milestones
        .iter()
        .map(|m| {
            let mut line = joined(&["• ".into(), m.spec.title.clone()]);
            if let Some(sections) = m.spec.covered_sections.as_ref().filter(|s| !s.is_empty()) {
                line.push_str(" — ");
                let head: Vec<JsString> = sections.iter().take(4).cloned().collect();
                line.push(&js_join(&head, ", "));
                if sections.len() > 4 {
                    line.push_str(", …");
                }
            }
            line
        })
        .collect();
    let mut out = JsString::from(format!(
        "Milestone ladder ready ({} sprints):\n",
        c.milestones.len()
    ));
    out.push(&js_join(&sprints, "\n"));
    out.push(style_summary);
    out.push(&coverage_line);
    if let Some(note) = note.filter(|n| !n.is_empty()) {
        out.push_str("\n\n");
        out.push(note);
    }
    out.push_str("\n\nSprint 1 starts now.");
    out
}
