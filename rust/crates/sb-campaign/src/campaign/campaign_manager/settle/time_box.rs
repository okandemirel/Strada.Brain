//! The time box of a sprint: what a sprint that runs far past its budget is made to do, and
//! the directives its prompt carries.

use sb_acceptance::campaign::model::CampaignState;
use sb_acceptance::campaign::scope_types::{
    GreenReason, GreenReasonCode, ReasonClass, RequirementRow, RowOutcome,
};
use sb_contracts::tasks::types::{ACTIVE_STATUSES, TaskCancelReason};
use sb_js::number::{number_to_string, round};
use sb_js::{JsError, JsString, trim_units};
use sb_rt::{Task, date_now, start};

use super::super::manager::{info, warn};
use super::super::transition::joined;
use super::super::{CampaignCell, CampaignManager};
use super::common::{head, milestone_of, set};
use crate::Error;
use crate::campaign::campaign_budget_wait::worked_ms;
use crate::re::{Rx, js_regex};
use crate::units::js;

js_regex!(
    NARROWING,
    r"\n\nTIME BOX \([^)]*\):[\s\S]*?beats another broad attempt\.",
    "g"
);
js_regex!(EXHAUSTED, r"\n\nTIME BOX EXHAUSTED \([^)]*\):[^\n]*", "g");

/// Remove every time-box directive from a prompt, so the one appended next is the only one the
/// sprint reads.
pub fn strip_time_box_directives(prompt: &JsString) -> Result<JsString, JsError> {
    let narrowed = NARROWING.sub(prompt.units(), "")?;
    Ok(js(EXHAUSTED.sub(&narrowed, "")?))
}

js_regex!(SPACES, r"\s+", "g");

/// The narrowest-scope paragraph of a time box whose rows are split.
const KEPT_ROWS: &str = "without landing green. NARROW THE SCOPE NOW: these GDD rows stay with this sprint — implement each end-to-end \
(code + bound visual + its acceptance check passing) and commit:\n";

fn row_name(row: &RequirementRow) -> JsString {
    row.label.clone().unwrap_or_else(|| row.rid.as_str().into())
}

impl CampaignManager {
    /// `await this.escalateIfPastTimeBox(…)`.
    pub(super) fn start_time_box(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Task<Result<bool, Error>> {
        let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
        start(async move { this.escalate_if_past_time_box(&cell, &id).await })
    }

    /// Returns true when it escalated. Usable from the outcome path and from the adoption and
    /// deferral path: a sprint that is always adopted never reaches an outcome.
    pub(crate) async fn escalate_if_past_time_box(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<bool, Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(false);
        };
        let elapsed_ms = worked_ms(&milestone, date_now());
        let escalations = milestone.budgets.time_box_escalations.unwrap_or(0.0);
        if elapsed_ms <= self.milestone_time_box_ms {
            return Ok(false);
        }
        let task_id = milestone.evidence.task_id.clone().filter(|t| !t.is_empty());
        // WAS ANYONE STILL WORKING when this began?
        let tip_was_live = task_id.as_deref().is_some_and(|t| {
            matches!(
                self.task_manager.find_latest_lineage_task(t),
                Ok(Some(before)) if ACTIVE_STATUSES.contains(&before.status)
            )
        });
        if escalations >= 2.0 {
            return self
                .time_box_exhausted(campaign, milestone_id, task_id, elapsed_ms)
                .await;
        }

        let escalation = number_to_string(escalations + 1.0);
        set(
            campaign,
            milestone_id,
            &["timeBoxEscalations", "startedAtMs"],
            |m| {
                m.budgets.time_box_escalations = Some(escalations + 1.0);
                m.evidence.started_at_ms = Some(date_now());
            },
        );
        // One directive, the current one.
        let stripped = strip_time_box_directives(&milestone.spec.prompt)?;
        set(campaign, milestone_id, &["prompt"], |m| {
            m.spec.prompt = stripped
        });
        // THE REMAINDER IS COMPUTED, NOT REPORTED.
        let split = if self.scope_decides(campaign) {
            self.split_time_box(campaign, milestone_id, escalations + 1.0)?
        } else {
            None
        };
        let hours = number_to_string(round(elapsed_ms / 3_600_000.0));
        let mut directive = JsString::from(
            format!(
                "\n\nTIME BOX ({hours}h elapsed, escalation {escalation}/2): this sprint has run far past its budget "
            )
            .as_str(),
        );
        match split {
            Some(split) => {
                directive.push(&KEPT_ROWS.into());
                for (at, row) in split.kept.iter().enumerate() {
                    if at > 0 {
                        directive.push(&"\n".into());
                    }
                    let spaced = SPACES.sub(row.text.units(), " ")?;
                    directive.push(&joined(&[
                        "- ".into(),
                        row_name(row),
                        ": \"".into(),
                        head(&js(trim_units(&spaced).to_vec()), 300),
                        "\"".into(),
                    ]));
                }
                if !split.moved.is_empty() {
                    directive.push(&joined(&[
                        format!("\nThe other {} open row(s) moved to **", split.moved.len()).into(),
                        split.into.clone(),
                        "**, which runs next; leave them.".into(),
                    ]));
                }
                if !split.stayed.is_empty() {
                    directive.push(
                        &format!(
                            "\nThe other {} open row(s) stay with this sprint — it is the last one, so no later sprint takes them — and come after these.",
                            split.stayed.len()
                        )
                        .into(),
                    );
                }
                directive.push(&"\nA smaller delivered increment beats another broad attempt.".into());
            }
            None => directive.push(
                &"without landing green. NARROW THE SCOPE NOW: pick the single highest-value unmet requirement, \
implement it end-to-end (code + bound visual + passing test), commit it, and report precisely what \
remains for a follow-up sprint. A smaller delivered increment beats another broad attempt."
                    .into(),
            ),
        }
        set(campaign, milestone_id, &["prompt"], |m| {
            m.spec.prompt.push(&directive);
        });
        self.persist(campaign, false)?;
        let id = campaign.with(|c| c.id.clone());
        warn(
            "Milestone time-box exceeded — forcing scope narrowing",
            [
                ("id", id.as_str().into()),
                ("milestone", milestone_id.into()),
                ("elapsedMs", elapsed_ms.into()),
                ("escalation", (escalations + 1.0).into()),
            ],
        );
        let line = joined(&[
            "⏱️ **".into(),
            milestone.spec.title.clone(),
            format!(
                "** has run {hours}h without landing green — narrowing scope (escalation {escalation}/2): the next attempt must deliver the smallest complete increment."
            )
            .into(),
        ]);
        self.tell(campaign, line).await;
        // WHO IS STILL RUNNING, read AFTER the warning was sent.
        let task_id = milestone_of(campaign, milestone_id)
            .and_then(|m| m.evidence.task_id)
            .filter(|t| !t.is_empty());
        let tip = match task_id.as_deref() {
            Some(task_id) => self.task_manager.find_latest_lineage_task(task_id)?,
            None => None,
        };
        if tip_was_live
            && let Some(tip) = tip.as_ref()
            && !ACTIVE_STATUSES.contains(&tip.status)
        {
            info(
                "Milestone time box: the attempt settled while the warning was sent — its own outcome stands",
                [
                    ("id", id.into()),
                    ("milestone", milestone_id.into()),
                    ("task", tip.id.as_str().into()),
                    ("status", tip.status.as_str().into()),
                ],
            );
            return Ok(true);
        }
        // Stop the runaway lineage before starting the narrowed one.
        if let Some(tip) = tip.filter(|t| !t.id.is_empty()) {
            // `catch { /* already settled */ }`
            let _ = self
                .task_manager
                .cancel(&tip.id, Some(TaskCancelReason::Superseded));
        }
        self.call_submit_current_milestone(campaign, Some(false))?;
        Ok(true)
    }

    /// Past the second narrowing a further overrun is a failed attempt.
    async fn time_box_exhausted(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        task_id: Option<String>,
        elapsed_ms: f64,
    ) -> Result<bool, Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(false);
        };
        let tip = match task_id.as_deref() {
            Some(task_id) => self.task_manager.find_latest_lineage_task(task_id)?,
            None => None,
        };
        if let Some(tip) = tip.filter(|t| !t.id.is_empty()) {
            // `catch { /* already settled */ }`
            let _ = self
                .task_manager
                .cancel(&tip.id, Some(TaskCancelReason::Superseded));
        }
        let hours = number_to_string(round(elapsed_ms / 3_600_000.0));
        let title = milestone.spec.title.clone();
        let attempts = milestone.budgets.attempts;
        if attempts < self.max_milestone_attempts {
            let mut prompt = strip_time_box_directives(&milestone.spec.prompt)?;
            set(campaign, milestone_id, &["startedAtMs"], |m| {
                m.evidence.started_at_ms = Some(date_now());
            });
            prompt.push(
                &format!(
                    "\n\nTIME BOX EXHAUSTED ({hours}h after two scope narrowings): this attempt is charged. Deliver ONLY the single smallest verifiable increment and stop."
                )
                .into(),
            );
            set(campaign, milestone_id, &["prompt"], |m| {
                m.spec.prompt = prompt
            });
            self.persist(campaign, false)?;
            let line = joined(&[
                "⏱️ **".into(),
                title,
                format!(
                    "** overran its time box a third time ({hours}h) — attempt charged, retrying with the narrowest scope ({}/{}).",
                    number_to_string(attempts + 1.0),
                    number_to_string(self.max_milestone_attempts)
                )
                .into(),
            ]);
            self.tell(campaign, line).await;
            self.call_submit_current_milestone(campaign, None)?;
            return Ok(true);
        }
        // A MILESTONE THAT OWNS GDD ROWS PARKS; the last one has no ladder to move on to.
        let last_rung = campaign.with(|c| c.current_milestone >= c.milestones.len() as f64 - 1.0);
        let rows = if self.scope_decides(campaign) && !last_rung {
            self.scope_rows_of(campaign, milestone_id)?
        } else {
            Vec::new()
        };
        let reset = |m: &mut sb_acceptance::campaign::model::CampaignMilestone| {
            m.budgets.time_box_escalations = Some(0.0);
            m.evidence.started_at_ms = None;
        };
        if !rows.is_empty() {
            set(
                campaign,
                milestone_id,
                &["timeBoxEscalations", "startedAtMs"],
                reset,
            );
            let recorded = milestone_of(campaign, milestone_id)
                .and_then(|m| m.evidence.scope_verdict)
                .filter(|v| !v.green)
                .map(|v| v.reasons)
                .unwrap_or_default();
            let reasons = if recorded.is_empty() {
                still_open(&rows, &hours, attempts)
            } else {
                recorded
            };
            let why = format!("it overran its time box {hours}h after two narrowings");
            let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            start(async move { this.park_milestone(&cell, &id, &reasons, &why, false).await })
                .await?;
            return Ok(true);
        }
        let error = joined(&[
            title.clone(),
            format!(
                " overran its time box after two narrowings and {} attempts",
                number_to_string(attempts)
            )
            .into(),
        ]);
        campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.last_error = Some(error.clone());
        });
        // The fields are reset BEFORE the revival arms its timer.
        set(
            campaign,
            milestone_id,
            &["timeBoxEscalations", "startedAtMs"],
            reset,
        );
        let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
        let revived = start(async move {
            this.self_revive_implementation(&cell, &id, "over its time box", &error)
                .await
        })
        .await?;
        if revived {
            return Ok(true);
        }
        campaign.with(|c| c.auto_revive_at = None);
        self.persist(campaign, false)?;
        let line = joined(&[
            "❌ Campaign stopped: **".into(),
            title,
            format!(
                "** ran {hours}h past two scope narrowings and {} attempts without landing green. Reply **kampanya devam** to retry, or narrow the GDD.",
                number_to_string(attempts)
            )
            .into(),
        ]);
        self.tell(campaign, line).await;
        Ok(true)
    }
}

/// The reasons a parked milestone records when no scope verdict was red.
fn still_open(rows: &[RequirementRow], hours: &str, attempts: f64) -> Vec<GreenReason> {
    rows.iter()
        .filter(|r| {
            r.last
                .as_ref()
                .is_none_or(|l| l.outcome != RowOutcome::Pass)
        })
        .map(|row| GreenReason {
            reason_class: ReasonClass::Red,
            code: GreenReasonCode::RowFailing,
            detail: joined(&[
                row_name(row),
                format!(
                    " is still open after {hours}h past two time-box narrowings and {} attempts",
                    number_to_string(attempts)
                )
                .into(),
            ]),
            rid: Some(row.rid.clone()),
            test_name: None,
            terminal: None,
        })
        .collect()
}
