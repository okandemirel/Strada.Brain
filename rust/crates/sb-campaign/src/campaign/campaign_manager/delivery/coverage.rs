//! `coverage`: the gap sprints, where they go in the ladder, and which coverage requirements
//! are still open.

use std::collections::HashSet;

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::{
    AttemptEvidence, Campaign, CampaignMilestone, GateBudgets, MilestoneSpec, MilestoneStatus,
};
use sb_acceptance::campaign::requirement_identity::{requirement_text, requirement_texts};
use sb_acceptance::campaign::scope_types::{
    AcceptanceCheckRef, RequirementLedger, RequirementStatus,
};
use sb_acceptance::campaign::scope_verdict::closes_by_ledger;
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_rt::{date_now, start};

use super::super::coverage::{
    coverage_gap_of, coverage_requirement_of, is_art_gap, unscheduled_gaps,
};
use super::super::gdd_repository::{quote_gdd_for, read_gdd_file};
use super::super::ledger_sync::{
    closing_ledger, closure_holds, open_ledger_rows, requirement_key, restore_legacy_wordings,
    rows_carried_by,
};
use super::super::manager::{info, warn};
use super::super::retry_policy::with_repair_budget;
use super::super::{CampaignCell, CampaignManager};
use super::{cat, join_with};
use crate::Error;
use crate::campaign::campaign_planner::{
    COVERAGE_ASK_WINDOW, CoverageIdentityOptions, CoverageMilestone, CoverageResolutionOptions,
    EvidenceBearingMilestone, GDD_AUDIT_FULL_CHARS,
};
use crate::re::{Rx, js_regex};
use crate::units::{js, sl, units};

js_regex!(SPACE_RUN, r"\s+", "g");
js_regex!(COVERAGE_ROUND, r"^mcov(\d+)", "");

/// How many coverage-remediation sprints may be appended before delivering as-is.
const MAX_COVERAGE_ROUNDS: usize = 2;
/// Gaps per remediation round.
const MAX_GAP_SPRINTS_PER_ROUND: usize = 4;
/// Resolver windows one closure pass may ask back to back.
const MAX_COVERAGE_WINDOWS_PER_PASS: usize = 5;

/// The keys a closure pass assigns, in the original's order.
const CLOSURE_ASSIGNS: [&str; 3] = [
    "coverageJudgedAtMs",
    "coverageClosed",
    "coverageClosedRevision",
];

/// The tree a closure may be bound to right now.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeForClosure {
    pub revision: String,
    pub dirty: bool,
    pub tracked: bool,
    pub unknown: bool,
    pub for_closure: String,
}

/// `{ open, auditFailed? }`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OpenRequirements {
    pub open: Vec<JsString>,
    pub audit_failed: Option<JsString>,
}

fn u(text: &str) -> Vec<u16> {
    units(text)
}

/// `text.slice(0, max)`.
fn head(text: &JsString, max: usize) -> &[u16] {
    sl(text.units(), 0, max)
}

/// The keys of a new sprint in the order the original's object literal writes them.
const SPRINT_KEYS: [&str; 8] = [
    "id",
    "title",
    "coverageGap",
    "requirementIds",
    "prompt",
    "status",
    "attempts",
    "fromAudit",
];

/// The keys a final proof takes up again with, assigned whether it had them or not.
const REPROVEN_KEYS: [&str; 3] = ["attempts", "taskId", "deliveryVerificationBounced"];

/// Keep the new sprints' stored keys in the order the original creates them.
fn store_as_written(campaign: &mut StoredCampaign, new_ids: &[String]) {
    campaign.freeze_milestone_order();
    let Some(Value::Array(ladder)) = &mut campaign.raw.milestones else {
        return;
    };
    for entry in ladder.iter_mut() {
        let Value::Object(object) = entry else {
            continue;
        };
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy);
        if !id.is_some_and(|id| new_ids.contains(&id)) {
            continue;
        }
        let mut ordered = json::Object::new();
        for key in SPRINT_KEYS {
            if let Some(value) = object.get(key) {
                ordered.insert(key, value.clone());
            }
        }
        for (key, value) in object.iter() {
            if !ordered.contains_key(key.clone()) {
                ordered.insert(key.clone(), value.clone());
            }
        }
        *object = ordered;
    }
}

/// The milestones as the planner reads them.
fn planner_ladder(campaign: &Campaign) -> Vec<CoverageMilestone> {
    campaign
        .milestones
        .iter()
        .map(|m| CoverageMilestone {
            title: m.spec.title.clone(),
            result_excerpt: m.evidence.result_excerpt.clone(),
            evidence: EvidenceBearingMilestone {
                status: Some(m.status.as_str().to_owned()),
                test_verdict: m.evidence.test_verdict.clone(),
                test_verdict_unfiltered: m.evidence.test_verdict_unfiltered,
                commit_note: m.evidence.commit_note.clone(),
                structure_findings: m.evidence.structure_findings.clone(),
                gdd_claims: m.evidence.gdd_claims.clone(),
            },
            coverage_gap: m.spec.coverage_gap.clone(),
            coverage_closed: m.evidence.coverage_closed,
            coverage_closed_revision: m.evidence.coverage_closed_revision.clone(),
        })
        .collect()
}

/// The milestone the closure pass holds, found again by its id.
fn milestone_mut<'a>(campaign: &'a mut Campaign, id: &str) -> Option<&'a mut CampaignMilestone> {
    campaign.milestones.iter_mut().find(|m| m.spec.id == id)
}

/// Keep the stored key order around the assignments of a closure pass.
fn assigning(campaign: &CampaignCell, id: &str, assign: impl FnOnce(&mut CampaignMilestone)) {
    campaign.with(|c| {
        let at = c.milestones.iter().position(|m| m.spec.id == id);
        c.freeze_milestone_order();
        if let Some(m) = milestone_mut(&mut c.campaign, id) {
            assign(m);
        }
        if let Some(at) = at {
            c.order_milestone_keys(at, &CLOSURE_ASSIGNS);
        }
    });
}

impl CampaignManager {
    /// One gap, one sprint.
    pub(crate) fn gap_sprint(
        &self,
        campaign: &Campaign,
        round: f64,
        index: usize,
        item: &JsString,
    ) -> Result<CampaignMilestone, Error> {
        // A GDD THAT IS NOT IN THE PROJECT IS QUOTED, never pointed at.
        let gdd_ref = campaign
            .gdd_path
            .clone()
            .unwrap_or_else(|| "the GDD quoted below".to_owned());
        // The id travels in the PERSISTED requirement, never in what a worker or a person
        // reads.
        let shown = requirement_text(item)?;
        let mut quoted: Vec<JsString> = Vec::new();
        if campaign.gdd_path.is_none() {
            quoted.push("".into());
            quoted.push("This campaign's GDD is not saved in the project, so no file holds it — do not look for one: a design document in the repo is another document. What it says:".into());
            quoted.push("<gdd>".into());
            quoted.push(match &campaign.gdd_text {
                Some(text) => quote_gdd_for(text, &shown, None)?,
                None => {
                    "(the campaign carries no GDD text — the item above is all there is)".into()
                }
            });
            quoted.push("</gdd>".into());
        }
        // A LEDGER ROW TRAVELS AS ITSELF: its id, check and last result.
        let rows = match &campaign.requirements {
            Some(ledger) if campaign.requirements_unreadable != Some(true) => {
                rows_carried_by(ledger, None, Some(item))?
            }
            _ => Vec::new(),
        };
        let mut row_lines: Vec<JsString> = Vec::new();
        for row in &rows {
            let label = match &row.label {
                Some(label) => label.clone(),
                None => row.rid.as_str().into(),
            };
            let place = match row.section_number.as_ref().filter(|n| !n.is_empty()) {
                Some(number) => cat(&[&u("§"), number.units()]),
                None => row.section.clone(),
            };
            let text = js(SPACE_RUN.sub(row.text.units(), " ")?);
            row_lines.push(cat(&[
                &u("GDD row "),
                label.units(),
                &u(" ("),
                place.units(),
                &u(&format!(
                    ", line {}), verbatim: \"",
                    sb_js::number::number_to_string(row.line)
                )),
                head(&text, 400),
                &u("\""),
            ]));
            let test = row.checks.iter().find_map(|check| match check {
                AcceptanceCheckRef::Test {
                    superseded_at_ms: None,
                    test_name,
                    ..
                } => Some(test_name),
                _ => None,
            });
            if let Some(name) = test {
                row_lines.push(format!("Its acceptance check: {name}").into());
            }
            if let Some(last) = &row.last {
                let at = sb_js::slice16(&last.revision, 0, Some(8));
                let at = if at.is_empty() {
                    "an unknown revision".into()
                } else {
                    at.into_owned()
                };
                let detail = js(SPACE_RUN.sub(last.detail.units(), " ")?);
                row_lines.push(cat(&[
                    &u(&format!(
                        "Last result on {at}: {} — ",
                        last.outcome.as_str()
                    )),
                    head(&detail, 200),
                ]));
            }
        }
        if !row_lines.is_empty() && closing_ledger(campaign, Some(self.scope_gate_mode)).is_some() {
            row_lines.push("The row closes only when its acceptance check passes on the committed tree; a summary saying it is done closes nothing.".into());
        }
        let round_text = sb_js::number::number_to_string(round);
        let mut prompt: Vec<JsString> = vec![
            format!("The build's milestone ladder finished, but auditing it against {gdd_ref} found this scheduled item undelivered:").into(),
            cat(&[&u("- "), shown.units()]),
        ];
        if !row_lines.is_empty() {
            prompt.push("".into());
            prompt.extend(row_lines);
        }
        prompt.extend([
            "".into(),
            format!("Implement it exactly as {gdd_ref} specifies it, following the project's existing module pattern. This sprint is this one item; the other gaps have their own sprints.").into(),
            "Verification bar: headless compile green, the relevant PlayMode tests green and unfiltered, and a captured frame proving the bound visual renders (the project's style.json holds the derived art direction — generators read it).".into(),
            "Commit per logical unit. End with a summary naming the item and the evidence it is done.".into(),
            "This is an autonomous campaign sprint — do not ask the user questions; make the strong choice and continue.".into(),
        ]);
        prompt.extend(quoted);
        let id = if index == 0 {
            format!("mcov{round_text}")
        } else {
            format!("mcov{round_text}-{}", index + 1)
        };
        let title = cat(&[
            &u(&format!(
                "Coverage completion {round_text}.{} — ",
                index + 1
            )),
            head(&shown, 60),
        ]);
        Ok(CampaignMilestone {
            spec: MilestoneSpec {
                id,
                title,
                // The requirement IN FULL, because the title is truncated.
                coverage_gap: Some(item.clone()),
                requirement_ids: (!rows.is_empty())
                    .then(|| rows.iter().map(|row| row.rid.clone()).collect()),
                prompt: join_with(&prompt, "\n"),
                ..MilestoneSpec::default()
            },
            status: MilestoneStatus::Pending,
            evidence: AttemptEvidence::default(),
            budgets: GateBudgets::default(),
        })
    }

    /// Put new sprints into the ladder BEFORE the final proof sprint, and make that proof
    /// answer for the tree they will leave behind.
    pub(crate) fn schedule_before_final(
        &self,
        campaign: &mut StoredCampaign,
        sprints: Vec<CampaignMilestone>,
    ) {
        let Some(first_id) = sprints.first().map(|s| s.spec.id.clone()) else {
            return;
        };
        let new_ids: Vec<String> = sprints.iter().map(|s| s.spec.id.clone()).collect();
        let last_final = campaign
            .milestones
            .iter()
            .rposition(|m| m.spec.id.starts_with("mfinal"));
        match last_final {
            Some(at) => {
                campaign.freeze_milestone_order();
                campaign.milestones.splice(at..at, sprints);
                let mut reproven = Vec::new();
                for (at, m) in campaign.milestones.iter_mut().enumerate() {
                    if !m.spec.id.starts_with("mfinal") || m.status != MilestoneStatus::Green {
                        continue;
                    }
                    m.status = MilestoneStatus::Pending;
                    m.budgets.attempts = 0.0;
                    m.evidence.task_id = None;
                    m.budgets.delivery_verification_bounced = None;
                    reproven.push(at);
                }
                campaign.order_keys_at(&reproven, &REPROVEN_KEYS);
            }
            None => campaign.milestones.extend(sprints),
        }
        campaign.current_milestone = campaign
            .milestones
            .iter()
            .position(|m| m.spec.id == first_id)
            .map_or(-1.0, |at| at as f64);
        store_as_written(campaign, &new_ids);
    }

    /// The next milestone with work left: outstanding sprints first, then the last final
    /// proof sprint. `-1` when none.
    pub(crate) fn next_outstanding_milestone(
        &self,
        campaign: &mut StoredCampaign,
        exhausted_id: &str,
    ) -> f64 {
        let max = self.max_milestone_attempts;
        let outstanding = |m: &CampaignMilestone| {
            m.spec.id != exhausted_id
                && m.status != MilestoneStatus::Green
                && m.budgets.attempts < max
        };
        let is_final = |m: &CampaignMilestone| m.spec.id.starts_with("mfinal");
        if let Some(sprint) = campaign
            .milestones
            .iter()
            .position(|m| outstanding(m) && !is_final(m))
        {
            return sprint as f64;
        }
        if let Some(last) = campaign
            .milestones
            .iter()
            .rposition(|m| is_final(m) && outstanding(m))
        {
            return last as f64;
        }
        // A GREEN FINAL THAT RAN BEFORE THIS WORK measured a tree that no longer exists.
        let exhausted_at = campaign
            .milestones
            .iter()
            .position(|m| m.spec.id == exhausted_id);
        let stale = exhausted_at.and_then(|at| {
            campaign
                .milestones
                .iter()
                .take(at)
                .rposition(|m| is_final(m) && m.status == MilestoneStatus::Green)
        });
        match stale {
            Some(at) => {
                campaign.freeze_milestone_order();
                if let Some(proof) = campaign.milestones.get_mut(at) {
                    proof.budgets.attempts = 0.0;
                    proof.evidence.task_id = None;
                    proof.budgets.delivery_verification_bounced = None;
                }
                campaign.order_keys_at(&[at], &REPROVEN_KEYS);
                at as f64
            }
            None => -1.0,
        }
    }

    /// The tree a closure may be bound to right now, and the revision that binds it: empty
    /// when nothing does.
    pub(crate) async fn tree_for_closure(&self) -> Result<TreeForClosure, Error> {
        let revision = self.call_project_revision_async().await?;
        let repo_state = self.call_project_repo_state_async().await?;
        let tracked = repo_state != super::cam4::RepoState::None;
        let dirty = tracked && self.call_project_is_dirty_async().await?;
        // An UNKNOWN repository state closes nothing.
        let unknown = repo_state == super::cam4::RepoState::Unknown;
        let for_closure = if dirty || unknown {
            String::new()
        } else if tracked {
            revision.clone()
        } else {
            self.call_project_fingerprint()?
        };
        Ok(TreeForClosure {
            revision,
            dirty,
            tracked,
            unknown,
            for_closure,
        })
    }

    /// The requirements of coverage sprints that spent their attempts and that the ladder's
    /// evidence still cannot show delivered.
    pub(crate) async fn open_requirements(
        &self,
        campaign: &CampaignCell,
    ) -> Result<OpenRequirements, Error> {
        let repairs: Vec<CampaignMilestone> = campaign.with(|c| {
            c.milestones
                .iter()
                .filter(|m| m.spec.id.starts_with("mcov"))
                .cloned()
                .collect()
        });
        let ledger: Option<RequirementLedger> =
            campaign.with(|c| closing_ledger(c, Some(self.scope_gate_mode)).cloned());
        let repair_ids: Vec<String> = repairs.iter().map(|m| m.spec.id.clone()).collect();
        let Some(ledger) = ledger else {
            return start_resolver(self, campaign, repair_ids).await;
        };
        let tree = self.tree_for_closure().await?;
        let revision = tree.for_closure.clone();
        let open_rows: Vec<JsString> = open_ledger_rows(&ledger, &revision)
            .iter()
            .map(|row| row.encoded.clone())
            .collect();
        let mut unbound: Vec<String> = Vec::new();
        let mut restamped = false;
        for m in &repairs {
            let rows = rows_carried_by(
                &ledger,
                m.spec.requirement_ids.as_deref(),
                m.spec.coverage_gap.as_ref(),
            )?;
            if rows.is_empty() {
                unbound.push(m.spec.id.clone());
                continue;
            }
            // The sprint's closure is its rows', and a closure the word match stamped
            // earlier is withdrawn.
            let closed = !revision.is_empty()
                && rows.iter().all(|row| {
                    row.status != RequirementStatus::CheckFault && closes_by_ledger(row, &revision)
                });
            let evidence = &m.evidence;
            if closed
                && (evidence.coverage_closed != Some(true)
                    || evidence.coverage_closed_revision.as_deref() != Some(revision.as_str()))
            {
                assigning(campaign, &m.spec.id, |m| {
                    m.evidence.coverage_closed = Some(true);
                    m.evidence.coverage_closed_revision = Some(revision.clone());
                });
                restamped = true;
            } else if !closed
                && (evidence.coverage_closed.is_some()
                    || evidence.coverage_closed_revision.is_some())
            {
                assigning(campaign, &m.spec.id, |m| {
                    m.evidence.coverage_closed = None;
                    m.evidence.coverage_closed_revision = None;
                });
                restamped = true;
            }
        }
        if restamped {
            self.persist(campaign, false)?;
        }
        let unbound_sprints = unbound.len();
        let rest = if unbound_sprints > 0 {
            start_resolver(self, campaign, unbound).await?
        } else {
            OpenRequirements::default()
        };
        // A ROW IS NOT JUDGED ON A TREE NOBODY CAN NAME.
        let count = open_rows.len();
        let unjudged: Option<JsString> = if revision.is_empty() && count > 0 {
            if tree.unknown {
                Some(
                    format!(
                        "the project's revision could not be read (an unborn or unreadable repository), so no GDD row could be judged against one: {count} row(s) stay open"
                    )
                    .into(),
                )
            } else if tree.tracked && tree.dirty {
                Some(
                    format!(
                        "the project has uncommitted changes, so no GDD row could be judged against a revision of it: {count} row(s) stay open"
                    )
                    .into(),
                )
            } else {
                None
            }
        } else {
            None
        };
        let id = campaign.with(|c| c.id.clone());
        info(
            "Coverage requirements judged by the requirement ledger",
            [
                ("id", id.into()),
                (
                    "revision",
                    sb_js::slice16(&revision, 0, Some(12)).into_owned().into(),
                ),
                ("openRows", (count as f64).into()),
                ("rows", (ledger.rows.len() as f64).into()),
                ("unboundSprints", (unbound_sprints as f64).into()),
            ],
        );
        let failed: Vec<JsString> = unjudged.into_iter().chain(rest.audit_failed).collect();
        let audit_failed = join_with(&failed, "; ");
        let mut open = open_rows;
        open.extend(rest.open);
        Ok(OpenRequirements {
            open,
            audit_failed: (!audit_failed.is_empty()).then_some(audit_failed),
        })
    }

    /// The closure resolver's answer for these coverage sprints.
    pub(crate) async fn open_requirements_by_resolver(
        &self,
        campaign: &CampaignCell,
        failed_repairs: &[String],
    ) -> Result<OpenRequirements, Error> {
        let tree_before = self.tree_for_closure().await?;
        let revision = tree_before.for_closure.clone();
        // EVERY COVERAGE SPRINT IS AN OBLIGATION, whatever created it and however it settled.
        let repairs: Vec<CampaignMilestone> = campaign.with(|c| {
            failed_repairs
                .iter()
                .filter_map(|id| c.milestones.iter().find(|m| m.spec.id == *id).cloned())
                .collect()
        });
        let unclosed: Vec<CampaignMilestone> = repairs
            .iter()
            .filter(|m| {
                !closure_holds(
                    m.evidence.coverage_closed,
                    m.evidence.coverage_closed_revision.as_deref(),
                    &revision,
                )
            })
            .cloned()
            .collect();
        if unclosed.is_empty() {
            return Ok(OpenRequirements::default());
        }
        let gdd = campaign.with(|c| {
            c.gdd_text.clone().or_else(|| {
                c.gdd_path
                    .as_deref()
                    .filter(|p| !p.is_empty())
                    .and_then(|p| read_gdd_file(&self.project_root, p))
            })
        });
        let judged = self
            .judge_repairs(campaign, &repairs, &unclosed, &tree_before, gdd)
            .await;
        match judged {
            Ok(answer) => Ok(answer),
            // An audit that COULD NOT RUN is not an audit that passed.
            Err(error) => {
                let open = unclosed
                    .iter()
                    .map(coverage_gap_of)
                    .collect::<Result<Vec<_>, _>>()?;
                let message = JsString::from(error.message());
                Ok(OpenRequirements {
                    open,
                    audit_failed: Some(cat(&[
                        &u(&format!(
                            "the GDD coverage audit did not run for {} unclosed requirement(s): ",
                            unclosed.len()
                        )),
                        head(&message, 200),
                    ])),
                })
            }
        }
    }

    /// The part of the resolver pass whose failures are answered.
    async fn judge_repairs(
        &self,
        campaign: &CampaignCell,
        repairs: &[CampaignMilestone],
        unclosed: &[CampaignMilestone],
        tree_before: &TreeForClosure,
        gdd: Option<JsString>,
    ) -> Result<OpenRequirements, Error> {
        let revision = &tree_before.for_closure;
        let gdd = match gdd {
            Some(text) if !text.is_empty() => text,
            _ => {
                let path = campaign.with(|c| c.gdd_path.clone());
                return Err(Error::new(format!(
                    "the GDD text could not be read ({})",
                    path.as_deref().unwrap_or("no path")
                )));
            }
        };
        // ONE QUESTION PER REQUIREMENT, over every sibling row for it.
        let mut by_requirement: Vec<(JsString, Vec<&CampaignMilestone>)> = Vec::new();
        for m in repairs {
            let key = requirement_key(&coverage_gap_of(m)?)?;
            match by_requirement.iter_mut().find(|(k, _)| *k == key) {
                Some((_, ms)) => ms.push(m),
                None => by_requirement.push((key, vec![m])),
            }
        }
        let mut needs_judging: HashSet<JsString> = HashSet::new();
        for m in unclosed {
            needs_judging.insert(requirement_key(&coverage_gap_of(m)?)?);
        }
        // THE WORDING THE DOCUMENT ASKS FOR NOW: the newest row's.
        let current_gap = |ms: &[&CampaignMilestone]| match ms.last() {
            Some(m) => coverage_gap_of(m),
            None => Ok(JsString::new()),
        };
        // THE LEAST RECENTLY ASKED FIRST.
        let asked_at = |ms: &[&CampaignMilestone]| {
            ms.iter()
                .map(|m| m.evidence.coverage_judged_at_ms.unwrap_or(0.0))
                .fold(f64::INFINITY, |a, b| {
                    if a.is_nan() || b.is_nan() {
                        f64::NAN
                    } else {
                        a.min(b)
                    }
                })
        };
        let mut candidates: Vec<&(JsString, Vec<&CampaignMilestone>)> = by_requirement
            .iter()
            .filter(|(key, _)| needs_judging.contains(key))
            .collect();
        candidates.sort_by(|a, b| {
            (asked_at(&a.1) - asked_at(&b.1))
                .partial_cmp(&0.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // EVERY WINDOW IN ONE PASS, against one tree.
        let window = COVERAGE_ASK_WINDOW;
        let mut asked: Vec<JsString> = Vec::new();
        let mut closed_answers: Vec<JsString> = Vec::new();
        let mut open_answers: Vec<JsString> = Vec::new();
        let mut asked_keys: HashSet<JsString> = HashSet::new();
        let mut from = 0;
        while from < candidates.len() && from < window * MAX_COVERAGE_WINDOWS_PER_PASS {
            let slice = candidates
                .get(from..candidates.len().min(from + window))
                .unwrap_or_default();
            let names = slice
                .iter()
                .map(|(_, ms)| current_gap(ms))
                .collect::<Result<Vec<_>, _>>()?;
            // …AND THE TREE IT IS JUDGED ON.
            let (id, ladder) = campaign.with(|c| (c.id.clone(), planner_ladder(c)));
            let planner = self.planner.clone();
            let (text, wanted) = (gdd.clone(), names.clone());
            let options = CoverageResolutionOptions {
                revision: Some(revision.clone()),
            };
            let answer = for_campaign(id, move || {
                start(async move {
                    planner
                        .resolve_coverage_gaps(&text, &wanted, &ladder, Some(&options))
                        .await
                })
            })
            .await?;
            asked.extend(names);
            closed_answers.extend(answer.closed);
            open_answers.extend(answer.open);
            // Only what THIS window submitted, less whatever the resolver declined to ask.
            let unasked = answer
                .unasked
                .iter()
                .map(requirement_key)
                .collect::<Result<HashSet<_>, _>>()?;
            for (key, _) in slice {
                if !unasked.contains(key) {
                    asked_keys.insert(key.clone());
                }
            }
            from += window;
        }
        // WHAT NOBODY ASKED IS STILL OPEN.
        for (key, ms) in &candidates {
            if asked_keys.contains(key) {
                continue;
            }
            let name = current_gap(ms)?;
            if !asked.contains(&name) {
                asked.push(name.clone());
            }
            open_answers.push(name);
        }
        // Stamped whether or not the answer closed them: this pass ASKED.
        let asked_now = date_now();
        for (key, ms) in &candidates {
            if !asked_keys.contains(key) {
                continue;
            }
            for m in ms {
                assigning(campaign, &m.spec.id, |m| {
                    m.evidence.coverage_judged_at_ms = Some(asked_now);
                });
            }
        }
        let closed = closed_answers
            .iter()
            .map(requirement_key)
            .collect::<Result<HashSet<_>, _>>()?;
        let still_open = open_answers
            .iter()
            .map(requirement_key)
            .collect::<Result<HashSet<_>, _>>()?;
        // NOT ACROSS A CHANGE OF TREE, and a dirty audit closes nothing.
        let same_revision = if tree_before.unknown || revision.is_empty() {
            false
        } else if tree_before.tracked {
            self.call_project_revision_async().await? == *revision
                && !self.call_project_is_dirty_async().await?
        } else {
            self.call_project_repo_state_async().await? == super::cam4::RepoState::None
                && self.call_project_fingerprint()? == *revision
        };
        for (key, ms) in &by_requirement {
            if !needs_judging.contains(key) {
                continue;
            }
            // Never a key the answer names on both sides.
            let is_closed = same_revision && closed.contains(key) && !still_open.contains(key);
            for m in ms {
                // …and only where the requirement is an IDENTITY.
                if is_closed && coverage_requirement_of(m)?.identified {
                    assigning(campaign, &m.spec.id, |m| {
                        m.evidence.coverage_closed = Some(true);
                        m.evidence.coverage_closed_revision = Some(revision.clone());
                    });
                    continue;
                }
                // A CLOSURE THE AUDIT HAS JUST WITHDRAWN is not a closure.
                assigning(campaign, &m.spec.id, |m| {
                    if m.evidence.coverage_closed == Some(true) {
                        m.evidence.coverage_closed = None;
                        m.evidence.coverage_closed_revision = None;
                    }
                });
            }
        }
        self.persist(campaign, false)?;
        let id = campaign.with(|c| c.id.clone());
        info(
            "Unclosed coverage requirements re-judged against the ladder's evidence",
            [
                ("id", id.into()),
                ("closed", (closed_answers.len() as f64).into()),
                ("open", (open_answers.len() as f64).into()),
            ],
        );
        if !same_revision {
            let count = asked.len();
            let audit_failed = if tree_before.unknown {
                Some(format!(
                    "the project's revision could not be read (an unborn or unreadable repository), so nothing could be judged against one: {count} requirement(s) stay open"
                ))
            } else if tree_before.tracked
                && (tree_before.dirty || self.call_project_is_dirty_async().await?)
            {
                Some(format!(
                    "the project has uncommitted changes, so nothing could be judged against a revision of it: {count} requirement(s) stay open"
                ))
            } else {
                None
            };
            return Ok(OpenRequirements {
                open: asked,
                audit_failed: audit_failed.map(JsString::from),
            });
        }
        // A requirement whose identity is only a truncated title stays open however the
        // audit answered.
        let mut unidentified = Vec::new();
        for (key, ms) in &by_requirement {
            if !needs_judging.contains(key) {
                continue;
            }
            let mut identified = false;
            for m in ms {
                if coverage_requirement_of(m)?.identified {
                    identified = true;
                    break;
                }
            }
            if !identified {
                unidentified.push(current_gap(ms)?);
            }
        }
        let mut seen: HashSet<JsString> = HashSet::new();
        let open = open_answers
            .into_iter()
            .chain(unidentified)
            .filter(|item| seen.insert(item.clone()))
            .collect();
        Ok(OpenRequirements {
            open,
            audit_failed: None,
        })
    }

    /// The remediation sprints for the GDD items the finished ladder does not show, or
    /// nothing when coverage holds or the audit itself cannot run.
    pub(crate) async fn build_coverage_remediation(
        &self,
        campaign: &CampaignCell,
    ) -> Result<Option<Vec<CampaignMilestone>>, Error> {
        const AFTER_FINAL: &str = "coverage audit not repeated after the final proof sprint — the unclosed gaps are named in the report";
        let note = |campaign: &CampaignCell, text: JsString| -> Result<(), Error> {
            campaign.with(|c| c.campaign.delivery.coverage_audit_note = Some(text));
            self.persist(campaign, false)?;
            Ok(())
        };
        let (has_final, queued, milestones) = campaign.with(|c| {
            (
                c.milestones.iter().any(|m| m.spec.id.starts_with("mfinal")),
                c.delivery.pending_coverage_gaps.clone().unwrap_or_default(),
                c.milestones.clone(),
            )
        });
        // KNOWN GAPS OUTLIVE THE FINAL PROOF SPRINT: only a NEW audit is skipped here.
        if has_final && queued.is_empty() {
            note(campaign, AFTER_FINAL.into())?;
            return Ok(None);
        }
        // Rounds, not sprints.
        let mut prior_rounds = 0.0_f64;
        // ROUNDS THE AUDIT ACTUALLY RAN: sprints an audit created carry the mark.
        let mut audits_run: HashSet<Vec<u16>> = HashSet::new();
        for m in &milestones {
            let id = units(&m.spec.id);
            let Some(round) = COVERAGE_ROUND.exec(&id)? else {
                continue;
            };
            let digits = round.group(&id, 1).unwrap_or_default();
            prior_rounds =
                prior_rounds.max(sb_js::number::to_number(&String::from_utf16_lossy(digits)));
            if m.spec.from_audit == Some(true) {
                audits_run.insert(digits.to_vec());
            }
        }
        let round = prior_rounds + 1.0;
        // KNOWN GAPS FIRST, and the round budget does not apply to them.
        if !queued.is_empty() {
            let distinct = unscheduled_gaps(&queued, &milestones, false)?;
            let budget = with_repair_budget(&distinct, &milestones)?;
            let taken = budget.schedulable.len().min(MAX_GAP_SPRINTS_PER_ROUND);
            let mut rest = budget.schedulable;
            let take: Vec<JsString> = rest.drain(..taken).collect();
            rest.extend(budget.spent);
            let text = if rest.is_empty() {
                None
            } else {
                let named = join_with(&requirement_texts(&rest)?, "; ");
                Some(cat(&[
                    &u(&format!(
                        "{} gaps still known; round {} schedules {}, and {} stay queued: ",
                        distinct.len(),
                        sb_js::number::number_to_string(round),
                        take.len(),
                        rest.len()
                    )),
                    head(&named, 300),
                ]))
            };
            let still_queued = rest.len();
            // NOT PERSISTED HERE: the caller's single write does both.
            campaign.with(|c| {
                c.campaign.delivery.pending_coverage_gaps = (still_queued > 0).then_some(rest);
                c.campaign.delivery.coverage_audit_note = text;
            });
            let id = campaign.with(|c| c.id.clone());
            info(
                "Coverage remediation drains the known gap queue",
                [
                    ("id", id.into()),
                    ("round", round.into()),
                    ("scheduled", (take.len() as f64).into()),
                    ("stillQueued", (still_queued as f64).into()),
                ],
            );
            let snapshot = campaign.with(|c| c.campaign.clone());
            let sprints = take
                .iter()
                .enumerate()
                .map(|(i, item)| self.gap_sprint(&snapshot, round, i, item))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Some(sprints));
        }
        // Every non-clean outcome is RECORDED.
        if audits_run.len() >= MAX_COVERAGE_ROUNDS {
            note(
                campaign,
                format!(
                    "coverage audit stopped after {MAX_COVERAGE_ROUNDS} remediation rounds — \
                     the last rounds reported gaps that were not re-audited"
                )
                .into(),
            )?;
            return Ok(None);
        }
        if has_final {
            note(campaign, AFTER_FINAL.into())?;
            return Ok(None);
        }
        let (gdd, path) = campaign.with(|c| {
            let gdd = c.gdd_text.clone().or_else(|| {
                c.gdd_path
                    .as_deref()
                    .filter(|p| !p.is_empty())
                    .and_then(|p| read_gdd_file(&self.project_root, p))
            });
            (gdd, c.gdd_path.clone())
        });
        let Some(gdd) = gdd.filter(|t| !t.is_empty()) else {
            note(
                campaign,
                format!(
                    "coverage audit skipped — the GDD text could not be read ({})",
                    path.as_deref().unwrap_or("no path")
                )
                .into(),
            )?;
            return Ok(None);
        };
        match self.audit_remediation(campaign, &gdd, round).await {
            Ok(sprints) => Ok(sprints),
            Err(error) => {
                let id = campaign.with(|c| c.id.clone());
                let message = JsString::from(error.message());
                warn(
                    "Coverage audit failed — delivering without it",
                    [("id", id.into()), ("error", error.message().into())],
                );
                // The skip must reach the person, not only the log.
                note(
                    campaign,
                    cat(&[&u("coverage audit could not run: "), head(&message, 160)]),
                )?;
                Ok(None)
            }
        }
    }

    /// The part of the remediation whose failures are recorded as a skipped audit.
    async fn audit_remediation(
        &self,
        campaign: &CampaignCell,
        gdd: &JsString,
        round: f64,
    ) -> Result<Option<Vec<CampaignMilestone>>, Error> {
        // THE TREE THIS AUDIT IS READING: empty, nothing carries.
        let tree_revision = self.tree_for_closure().await?.for_closure;
        let (id, ladder, options) = campaign.with(|c| {
            (
                c.id.clone(),
                planner_ladder(c),
                CoverageIdentityOptions {
                    gdd_sha256: c.gdd_sha256.clone().filter(|h| !h.is_empty()),
                    gdd_revision: c.gdd_revision,
                    tree_revision: (!tree_revision.is_empty()).then(|| tree_revision.clone()),
                },
            )
        });
        let planner = self.planner.clone();
        let text = gdd.clone();
        let named = for_campaign(id, move || {
            start(async move { planner.audit_coverage(&text, &ladder, &options).await })
        })
        .await?;
        // …AND A REQUIREMENT ALREADY IN FLIGHT KEEPS THE IDENTITY IT HAS.
        let missing = campaign.with(|c| {
            restore_legacy_wordings(
                &c.milestones,
                c.delivery.pending_coverage_gaps.as_deref(),
                &named,
            )
        })?;
        // THE AUDIT RAN, so the requirements are established again.
        campaign.with(|c| c.campaign.delivery.coverage_queue_unreadable = None);
        if missing.is_empty() {
            // A clean verdict names its scope.
            let length = gdd.len();
            let text = (length as f64 > GDD_AUDIT_FULL_CHARS).then(|| {
                JsString::from(format!(
                    "coverage audit ran on a WINDOWED GDD ({length} chars; the middle was reduced to an outline) — \
                     its clean verdict covers only what the window contained"
                ))
            });
            campaign.with(|c| c.campaign.delivery.coverage_audit_note = text);
            self.persist(campaign, false)?;
            return Ok(None);
        }
        // ONE SPRINT PER GAP, ART FIRST; one per requirement.
        let milestones = campaign.with(|c| c.milestones.clone());
        let unique = unscheduled_gaps(&missing, &milestones, true)?;
        if unique.is_empty() {
            campaign.with(|c| {
                c.campaign.delivery.coverage_audit_note = Some(
                    format!(
                        "coverage audit repeated {} gap(s) that already have sprints",
                        missing.len()
                    )
                    .into(),
                );
            });
            self.persist(campaign, false)?;
            return Ok(None);
        }
        let mut ordered = Vec::with_capacity(unique.len());
        for item in unique {
            ordered.push((is_art_gap(&item)?, item));
        }
        ordered.sort_by_key(|(art, _)| !*art);
        let ordered: Vec<JsString> = ordered.into_iter().map(|(_, item)| item).collect();
        let shown = ordered.len().min(MAX_GAP_SPRINTS_PER_ROUND);
        let overflow: Vec<JsString> = ordered.iter().skip(shown).cloned().collect();
        if !overflow.is_empty() {
            // QUEUED in memory; the caller's write commits it with the sprints.
            let named = join_with(&requirement_texts(&overflow)?, "; ");
            let text = cat(&[
                &u(&format!(
                    "coverage audit found {} gaps; round {} schedules the first {shown} and {} are queued for the following round(s): ",
                    ordered.len(),
                    sb_js::number::number_to_string(round),
                    overflow.len()
                )),
                head(&named, 300),
            ]);
            campaign.with(|c| {
                c.campaign.delivery.pending_coverage_gaps = Some(overflow);
                c.campaign.delivery.coverage_audit_note = Some(text);
            });
        }
        let snapshot = campaign.with(|c| c.campaign.clone());
        let mut sprints = Vec::new();
        for (i, item) in ordered.iter().take(shown).enumerate() {
            let mut sprint = self.gap_sprint(&snapshot, round, i, item)?;
            sprint.spec.from_audit = Some(true);
            sprints.push(sprint);
        }
        Ok(Some(sprints))
    }
}

/// `await this.openRequirementsByResolver(campaign, repairs)`: the call is made at once.
async fn start_resolver(
    manager: &CampaignManager,
    campaign: &CampaignCell,
    repairs: Vec<String>,
) -> Result<OpenRequirements, Error> {
    let (this, campaign) = (manager.rc(), campaign.clone());
    start(async move {
        this.open_requirements_by_resolver(&campaign, &repairs)
            .await
    })
    .await
}
