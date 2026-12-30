//! The scope gate's settle path: the rows a milestone is judged on, its system-written checks,
//! the measurement, the verdict and what is done with it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_acceptance::campaign::acceptance_author::acceptance_write_context;
use sb_acceptance::campaign::acceptance_checkout::AcceptanceFolderWrites;
use sb_acceptance::campaign::acceptance_files::{
    AcceptanceHarness, AcceptanceMaterializeMode, AcceptanceTestInput, acceptance_file_path,
    materialize, render_acceptance_file,
};
use sb_acceptance::campaign::acceptance_prompt::rows_judged_for;
use sb_acceptance::campaign::model::{CampaignMilestone, MilestoneStatus};
use sb_acceptance::campaign::scope_report::TEST_ROW_KINDS;
use sb_acceptance::campaign::scope_settle::{
    infrastructure_only, worker_integrity, writer_fault_class,
};
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::{legacy_run_integrity, row_decides};
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::AppError;
use sb_contracts::tasks::test_verdict::TaskRunIntegrity;
use sb_js::{JsString, js_join};
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{date_now, start, yield_now};
use sb_values::agents::autonomy::terminal_outcome::system_stamps_in;
use sb_workspace::agents::multi::lease_code_index::{
    ACCEPTANCE_CHECKS, INDEX_WAIT_MS, checkout_code_index, index_changed_files,
};

use super::git_run::{ErrorOutput, GitCall, clip, git_sync};
use super::ledger_sync::rows_carried_by;
use super::manager::warn;
use super::scope_service::{CompileVerdict, ScopeChecks, ScopeFault, current_test_ref};
use super::settle::classify::proofs_span_two_revisions;
use super::{CampaignCell, CampaignManager};
use crate::Error;

/// What `measureScope` is given.
#[derive(Clone)]
pub(crate) struct ScopeContext {
    pub gates: Gates,
    pub compile: CompileVerdict,
    pub tamper: Vec<String>,
    pub checks: Option<ScopeChecks>,
    pub output: JsString,
    pub repaired: bool,
}

/// What `splitTimeBox` did with the milestone's open rows.
pub(crate) struct TimeBoxParts {
    pub kept: Vec<RequirementRow>,
    pub moved: Vec<RequirementRow>,
    pub into: JsString,
    pub stayed: Vec<RequirementRow>,
}

/// What `reviewAsGate` answers.
pub(crate) struct ReviewAsGate {
    pub changed: f64,
    pub proof: Option<JsString>,
}

fn acceptance_folder_paths() -> [String; 2] {
    [ACCEPTANCE_DIR.to_owned(), format!("{ACCEPTANCE_DIR}.meta")]
}

/// `map.set(key, value)`: a key already held keeps its place.
fn set<K: PartialEq, V>(map: &mut Vec<(K, V)>, key: K, value: V) {
    match map.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => map.push((key, value)),
    }
}

fn get<'a, K: PartialEq, V>(map: &'a [(K, V)], key: &K) -> Option<&'a V> {
    map.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn text(parts: &[&str]) -> JsString {
    JsString::from(parts.concat().as_str())
}

fn fault(reason_class: ReasonClass, detail: JsString) -> ScopeFault {
    ScopeFault {
        reason_class,
        detail,
    }
}

/// `not stored` and the words the judge and the log share.
fn unreadable_checks(error: &str) -> JsString {
    text(&["the stored acceptance checks could not be read: ", error])
}

fn prefixed(prefix: &str, cut: &str, units: i64) -> JsString {
    let mut out = JsString::from(prefix);
    out.push(&clip(cut, units));
    out
}

impl CampaignManager {
    /// The ledger the scope gate reads: the gate not off, and the ledger readable.
    pub(crate) fn scope_ledger<'a>(
        &self,
        campaign: &'a sb_acceptance::campaign::model::Campaign,
    ) -> Option<&'a RequirementLedger> {
        if self.scope_gate_mode == ScopeGateMode::Off
            || campaign.requirements_unreadable == Some(true)
        {
            return None;
        }
        campaign.requirements.as_ref()
    }

    /// Whether the verdict decides this campaign's greens.
    pub(crate) fn scope_decides(&self, campaign: &CampaignCell) -> bool {
        campaign
            .with(|c| self.scope_gate_mode == ScopeGateMode::On && self.scope_ledger(c).is_some())
    }

    /// The rows a milestone is judged on and its checks are written for.
    pub(crate) fn scope_rows_of(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<Vec<RequirementRow>, Error> {
        campaign.with(|c| {
            let Some(milestone) = c.milestones.iter().find(|m| m.spec.id == milestone_id) else {
                return Ok(Vec::new());
            };
            self.rows_of(&c.campaign, milestone)
        })
    }

    pub(crate) fn rows_of(
        &self,
        campaign: &sb_acceptance::campaign::model::Campaign,
        milestone: &CampaignMilestone,
    ) -> Result<Vec<RequirementRow>, Error> {
        let Some(ledger) = self.scope_ledger(campaign) else {
            return Ok(Vec::new());
        };
        let mut rows = rows_judged_for(ledger, milestone);
        if milestone.spec.id.starts_with("mcov") {
            rows.extend(
                rows_carried_by(
                    ledger,
                    milestone.spec.requirement_ids.as_deref(),
                    milestone.spec.coverage_gap.as_ref(),
                )?
                .into_iter()
                .cloned(),
            );
        }
        let mut seen = HashSet::new();
        rows.retain(|row| {
            !seen.contains(&row.rid)
                && row_decides(row)
                && TEST_ROW_KINDS.contains(&row.kind)
                && seen.insert(row.rid.clone())
        });
        Ok(rows)
    }

    /// Rows that passed before and must still pass.
    pub(crate) fn regression_rows_for(
        &self,
        campaign: &CampaignCell,
        own_ids: &HashSet<String>,
    ) -> Vec<RequirementRow> {
        campaign.with(|c| {
            let Some(ledger) = self.scope_ledger(c) else {
                return Vec::new();
            };
            let proven_green: HashSet<&str> = c
                .milestones
                .iter()
                .filter(|m| {
                    m.evidence.scope_verdict.as_ref().is_some_and(|v| v.green)
                        && m.status == MilestoneStatus::Green
                })
                .map(|m| m.spec.id.as_str())
                .collect();
            ledger
                .rows
                .iter()
                .filter(|row| {
                    let current = current_test_ref(row);
                    let Some(AcceptanceCheckRef::Test { body_sha, .. }) = current else {
                        return false;
                    };
                    if own_ids.contains(&row.rid)
                        || !row_decides(row)
                        || !TEST_ROW_KINDS.contains(&row.kind)
                    {
                        return false;
                    }
                    let regressed = row.status != RequirementStatus::CheckFault
                        && row
                            .last
                            .as_ref()
                            .and_then(|l| l.passed_with.as_ref())
                            .is_some_and(|p| p == body_sha);
                    row.status == RequirementStatus::Passing
                        || regressed
                        || row
                            .owner
                            .as_deref()
                            .is_some_and(|o| proven_green.contains(o))
                })
                .cloned()
                .collect()
        })
    }

    /// How the milestone's latest run ended: the key it carried, else the system's own stamps.
    pub(crate) fn tip_integrity(&self, milestone: &CampaignMilestone) -> Option<TaskRunIntegrity> {
        let task_id = milestone
            .evidence
            .task_id
            .as_deref()
            .filter(|t| !t.is_empty())?;
        let tip = self.task_manager.find_latest_lineage_task(task_id).ok()??;
        match tip.verification.and_then(|v| v.run_integrity) {
            None => Some(TaskRunIntegrity {
                run: legacy_run_integrity(tip.result.as_ref(), |t| system_stamps_in(Some(t))),
                infrastructure_errors: None,
            }),
            Some(carried) => {
                let said: Vec<JsString> = [tip.result, tip.error].into_iter().flatten().collect();
                worker_integrity(Some(carried), Some(&js_join(&said, "\n")))
            }
        }
    }

    /// The run ended on the machinery alone.
    pub(crate) fn ended_on_machinery(
        &self,
        milestone: &CampaignMilestone,
        output: &JsString,
    ) -> bool {
        let integrity = milestone
            .evidence
            .task_id
            .as_deref()
            .filter(|t| !t.is_empty())
            .and_then(|id| {
                self.task_manager
                    .find_latest_lineage_task(id)
                    .ok()
                    .flatten()
            })
            .and_then(|tip| tip.verification)
            .and_then(|v| v.run_integrity);
        infrastructure_only(integrity.as_ref(), Some(output))
    }

    /// Every model that worked on the milestone, across its lineages.
    pub(crate) fn milestone_worker_models(&self, milestone: &CampaignMilestone) -> Vec<String> {
        let mut roots: Vec<&String> = Vec::new();
        for root in milestone
            .evidence
            .task_ids
            .iter()
            .flatten()
            .chain(milestone.evidence.task_id.iter().filter(|t| !t.is_empty()))
        {
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        let mut models: Vec<String> = Vec::new();
        for root in roots {
            // An unreadable lineage names no model.
            let Ok(Some(tip)) = self.task_manager.find_latest_lineage_task(root) else {
                continue;
            };
            let Some(integrity) = tip.verification.and_then(|v| v.run_integrity) else {
                continue;
            };
            for model in integrity.run.worker_models {
                if !sb_js::trim(&model).is_empty() && !models.contains(&model) {
                    models.push(model);
                }
            }
        }
        models
    }

    /// The four completion gates as this attempt left them.
    pub(crate) fn completion_gate_outcomes(
        &self,
        milestone: &CampaignMilestone,
        commit_note: &JsString,
        art_gate: Option<&JsString>,
    ) -> Gates {
        use sb_acceptance::campaign::model::VisualEvidence;
        let visual_evidence = match milestone.evidence.visual_evidence {
            Some(VisualEvidence::Observed) => Some(GateOutcome::Pass),
            Some(VisualEvidence::NoneGateNotDemanded) => Some(GateOutcome::NotArmed),
            Some(VisualEvidence::NoneGateSpent) => Some(GateOutcome::Fail),
            None => None,
        };
        let passed = |ok| {
            Some(if ok {
                GateOutcome::Pass
            } else {
                GateOutcome::Fail
            })
        };
        let no_work = passed(!commit_note.is_empty() || self.repo_changed_since(milestone));
        let art = passed(art_gate.is_none());
        let pros_only = passed(!self.changed_only_prose(milestone));
        Gates {
            visual_evidence,
            no_work,
            art,
            pros_only,
        }
    }

    /// The stored test that is a row's current check, when its file holds it.
    pub(crate) fn stored_test_of<'a>(
        &self,
        row: &RequirementRow,
        sources: &'a [AcceptanceSource],
    ) -> Option<(&'a AcceptanceTestRef, &'a AcceptanceSource)> {
        let Some(AcceptanceCheckRef::Test {
            path, test_name, ..
        }) = current_test_ref(row)
        else {
            return None;
        };
        let file = sources.iter().find(|s| s.path == *path)?;
        let test = file
            .tests
            .iter()
            .find(|t| t.rid == row.rid && t.test_name == *test_name)?;
        Some((test, file))
    }

    /// The system's checks of a milestone's rows, written where a row has none.
    pub(crate) async fn ensure_acceptance(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<ScopeChecks, Error> {
        let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
        let checks = start(async move { this.write_missing_checks(&cell, &id).await }).await?;
        // ON, THE PROJECT HOLDS EXACTLY THE STORED CHECKS, COMMITTED.
        if self.scope_gate_mode == ScopeGateMode::On
            && !self.scope_rows_of(campaign, milestone_id)?.is_empty()
        {
            let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            start(async move { this.commit_acceptance(&cell, &id).await }).await?;
        }
        Ok(checks)
    }

    async fn write_missing_checks(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<ScopeChecks, Error> {
        let mut checks = ScopeChecks::default();
        let rows = self.scope_rows_of(campaign, milestone_id)?;
        if rows.is_empty() {
            return Ok(checks);
        }
        let campaign_id = campaign.with(|c| c.id.clone());
        let stored = self.acceptance_sources_of(&campaign_id);
        if let Some(error) = &stored.error {
            for row in &rows {
                checks.faults.insert(
                    row.rid.clone(),
                    fault(ReasonClass::Unmeasurable, unreadable_checks(error)),
                );
            }
            return Ok(checks);
        }
        let needing: Vec<RequirementRow> = rows
            .into_iter()
            .filter(|row| {
                self.stored_test_of(row, &stored.sources)
                    .is_none_or(|(test, _)| test.check.is_none())
            })
            .collect();
        if needing.is_empty() {
            return Ok(checks);
        }
        let Some(author) = self.acceptance_author.clone() else {
            for row in &needing {
                checks.faults.insert(
                    row.rid.clone(),
                    fault(
                        ReasonClass::Unmeasurable,
                        "no acceptance test writer is configured, so no system check could be written".into(),
                    ),
                );
            }
            return Ok(checks);
        };
        // A CHECK THE INDEPENDENT REVIEW CALLED WEAK is replaced by its writer, told why.
        let workers = campaign.with(|c| {
            c.milestones
                .iter()
                .find(|m| m.spec.id == milestone_id)
                .map(|m| self.milestone_worker_models(m))
                .unwrap_or_default()
        });
        let mut weak_why: HashMap<&str, JsString> = HashMap::new();
        for row in &needing {
            let newest = row
                .checks
                .iter()
                .rev()
                .find(|c| matches!(c, AcceptanceCheckRef::Test { .. }));
            if let Some(AcceptanceCheckRef::Test {
                superseded_at_ms: Some(_),
                weak: Some(weak),
                ..
            }) = newest
            {
                weak_why.insert(&row.rid, weak.clone());
            }
        }
        let fresh: Vec<RequirementRow> = needing
            .iter()
            .filter(|row| !weak_why.contains_key(row.rid.as_str()))
            .cloned()
            .collect();
        let mut asks: Vec<(Vec<RequirementRow>, Option<JsString>)> = Vec::new();
        if !fresh.is_empty() {
            asks.push((fresh, None));
        }
        for row in &needing {
            if let Some(why) = weak_why.get(row.rid.as_str()) {
                asks.push((vec![row.clone()], Some(why.clone())));
            }
        }
        for (rows, why) in asks {
            let call = {
                let (author, root) = (author.clone(), self.project_root.clone());
                let (rows, id, workers) = (rows.clone(), milestone_id.to_owned(), workers.clone());
                for_campaign(campaign_id.clone(), move || {
                    start(async move {
                        let ctx = acceptance_write_context(&root, &id, &rows, &workers)
                            .map_err(|e| AppError::new(e.to_string()))?;
                        match (why, rows.first()) {
                            (Some(why), Some(row)) => author.regenerate(row, &[why], &ctx).await,
                            _ => author.write(&rows, &ctx).await,
                        }
                    })
                })
            };
            let written = match call.await {
                Ok(written) => written,
                Err(err) => {
                    for row in &rows {
                        checks.faults.insert(
                            row.rid.clone(),
                            fault(
                                ReasonClass::Unmeasurable,
                                prefixed("the acceptance test writer failed: ", &err.message, 200),
                            ),
                        );
                    }
                    continue;
                }
            };
            for faulted in &written.faulted {
                let mut detail = JsString::from(
                    format!(
                        "its system check could not be written ({})",
                        faulted.cause.as_str()
                    )
                    .as_str(),
                );
                if !faulted.problems.is_empty() {
                    let some: Vec<JsString> = faulted.problems.iter().take(3).cloned().collect();
                    detail.push_str(": ");
                    detail.push(&js_join(&some, "; "));
                }
                checks.faults.insert(
                    faulted.rid.clone(),
                    fault(
                        writer_fault_class(faulted.cause),
                        detail.slice(0, Some(400)),
                    ),
                );
            }
            for item in &written.unbound {
                set(
                    &mut checks.unbound,
                    item.rid.clone(),
                    item.missing_observable.clone(),
                );
            }
            let answered: HashSet<String> = written
                .checks
                .iter()
                .map(|c| c.rid.clone())
                .chain(written.unbound.iter().map(|u| u.rid.clone()))
                .chain(checks.faults.keys().cloned())
                .collect();
            for row in &rows {
                if !answered.contains(&row.rid) {
                    checks.faults.insert(
                        row.rid.clone(),
                        fault(
                            ReasonClass::CheckFault,
                            "the test writer returned nothing for this row".into(),
                        ),
                    );
                }
            }
            let stored =
                self.store_checks(campaign, milestone_id, &rows, &written, &mut checks.faults);
            start(std::future::ready(stored)).await?;
            if let Some(disclosure) = written.disclosure.as_ref().filter(|d| !d.is_empty()) {
                warn(
                    "Acceptance checks written without an independent writer",
                    [
                        ("id", campaign_id.as_str().into()),
                        ("milestone", milestone_id.into()),
                        ("disclosure", disclosure.clone().into()),
                    ],
                );
            }
        }
        Ok(checks)
    }

    /// Render every file a write touched again, store it, point the rows at their new tests.
    /// Whether anything changed. Writes no `acceptanceFile` on the milestone: nothing reads it.
    pub(crate) fn store_checks(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        rows_by_id: &[RequirementRow],
        written: &AcceptanceWriteResult,
        faults: &mut HashMap<String, ScopeFault>,
    ) -> Result<bool, Error> {
        let (ledger, campaign_id) = campaign.with(|c| (c.requirements.clone(), c.id.clone()));
        let Some(ledger) = ledger.filter(|_| !written.checks.is_empty()) else {
            return Ok(false);
        };
        let stored: Vec<AcceptanceSource> = match self.storage.list_acceptance(&campaign_id, None) {
            Ok(stored) => stored.into_iter().map(|s| s.file).collect(),
            Err(err) => {
                let message = Error::from(err).message();
                for check in &written.checks {
                    faults.insert(
                        check.rid.clone(),
                        fault(ReasonClass::Unmeasurable, unreadable_checks(&message)),
                    );
                }
                return Ok(false);
            }
        };
        let row_of = |rid: &str| rows_by_id.iter().find(|r| r.rid == rid);
        let mut groups: Vec<(String, Vec<&AcceptanceCheckBody>)> = Vec::new();
        for check in &written.checks {
            let Some(row) = row_of(&check.rid) else {
                continue;
            };
            let owner = row.owner.clone().unwrap_or_else(|| milestone_id.to_owned());
            match groups.iter_mut().find(|(o, _)| *o == owner) {
                Some((_, checks)) => checks.push(check),
                None => groups.push((owner, vec![check])),
            }
        }
        let at_ms = date_now();
        let mut new_refs: HashMap<String, AcceptanceCheckRef> = HashMap::new();
        for (owner, checks) in &groups {
            let path = acceptance_file_path(owner);
            let existing = stored.iter().find(|s| s.path == path);
            let Some(file_writer) = existing
                .map(|e| e.writer.clone())
                .or_else(|| written.writer.clone())
            else {
                for check in checks {
                    faults.insert(
                        check.rid.clone(),
                        fault(
                            ReasonClass::CheckFault,
                            "the test writer's answer names no model, so its check cannot be recorded".into(),
                        ),
                    );
                }
                continue;
            };
            type Input<'a> = (
                &'a RequirementRow,
                &'a AcceptanceCheckBody,
                Option<&'a AcceptanceWriter>,
            );
            let mut inputs: Vec<(&str, Input<'_>)> = Vec::new();
            for test in existing.map(|e| e.tests.as_slice()).unwrap_or_default() {
                let row = ledger.rows.iter().find(|r| r.rid == test.rid);
                let (Some(row), Some(check)) = (row, test.check.as_ref()) else {
                    continue;
                };
                if !row_decides(row) {
                    continue;
                }
                // A TEST THE ROW RETIRED is not carried into the new bytes.
                let Some(AcceptanceCheckRef::Test {
                    test_name,
                    body_sha,
                    ..
                }) = current_test_ref(row)
                else {
                    continue;
                };
                if *test_name != test.test_name || *body_sha != test.body_sha {
                    continue;
                }
                set(
                    &mut inputs,
                    test.rid.as_str(),
                    (row, check, test.writer.as_ref()),
                );
            }
            for check in checks {
                if let Some(row) = row_of(&check.rid) {
                    set(
                        &mut inputs,
                        check.rid.as_str(),
                        (row, *check, written.writer.as_ref()),
                    );
                }
            }
            let order: Vec<AcceptanceTestInput<'_>> = inputs
                .iter()
                .map(|(_, (row, check, _))| AcceptanceTestInput { row, check })
                .collect();
            let rendered = match render_acceptance_file(owner, &order) {
                Ok(rendered) => rendered,
                Err(err) => {
                    for check in checks {
                        faults.insert(
                            check.rid.clone(),
                            fault(
                                ReasonClass::CheckFault,
                                prefixed(
                                    "its check could not be rendered: ",
                                    &err.to_string(),
                                    200,
                                ),
                            ),
                        );
                    }
                    continue;
                }
            };
            let same_writer = |a: Option<&AcceptanceWriter>| {
                a.is_none_or(|a| {
                    a.provider == file_writer.provider
                        && a.model == file_writer.model
                        && a.independence == file_writer.independence
                })
            };
            let tests: Vec<AcceptanceTestRef> = rendered
                .tests
                .iter()
                .map(|t| {
                    let input = inputs.iter().find(|(rid, _)| *rid == t.rid).map(|(_, i)| i);
                    let mut test = t.clone();
                    test.check = input.map(|(_, check, _)| (*check).clone());
                    let writer = input.and_then(|(_, _, writer)| *writer);
                    if !same_writer(writer) {
                        test.writer = writer.cloned();
                    }
                    test
                })
                .collect();
            let source = AcceptanceSource {
                milestone_id: owner.clone(),
                path: rendered.path.clone(),
                sha256: rendered.sha256,
                source: rendered.source,
                writer: file_writer.clone(),
                revisions: existing.map_or(0.0, |e| e.revisions) + 1.0,
                tests,
            };
            if let Err(err) = self.storage.put_acceptance(&campaign_id, &source, at_ms) {
                let message = Error::from(err).message();
                for check in checks {
                    faults.insert(
                        check.rid.clone(),
                        fault(
                            ReasonClass::CheckFault,
                            prefixed("its check could not be stored: ", &message, 200),
                        ),
                    );
                }
                continue;
            }
            for check in checks {
                if let Some(test) = source.tests.iter().find(|t| t.rid == check.rid) {
                    new_refs.insert(
                        check.rid.clone(),
                        AcceptanceCheckRef::Test {
                            test_name: test.test_name.clone(),
                            path: rendered.path.clone(),
                            body_sha: test.body_sha.clone(),
                            constructs: test.constructs.clone().filter(|c| !c.is_empty()),
                            superseded_at_ms: None,
                            weak: None,
                        },
                    );
                }
            }
        }
        if new_refs.is_empty() {
            return Ok(false);
        }
        let mut next = ledger;
        for row in &mut next.rows {
            let Some(reference) = new_refs.get(&row.rid) else {
                continue;
            };
            let AcceptanceCheckRef::Test {
                test_name,
                path,
                body_sha,
                ..
            } = reference
            else {
                continue;
            };
            let mut has = false;
            for check in &mut row.checks {
                if let AcceptanceCheckRef::Test {
                    test_name: name,
                    path: at,
                    body_sha: sha,
                    superseded_at_ms,
                    ..
                } = check
                    && superseded_at_ms.is_none()
                {
                    if name != test_name || at != path || sha != body_sha {
                        *superseded_at_ms = Some(at_ms);
                    }
                    if sha == body_sha && name == test_name && superseded_at_ms.is_none() {
                        has = true;
                    }
                }
            }
            if !has {
                row.checks.push(reference.clone());
            }
        }
        campaign.with(|c| c.requirements = Some(next));
        self.persist(campaign, false)?;
        Ok(true)
    }

    /// On: the folder holds exactly the stored checks and the harness, committed.
    pub(crate) async fn commit_acceptance(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<(), Error> {
        let git = |args: &[&str], timeout_ms: u64| {
            let mut all = vec!["-C", self.project_root.as_str()];
            all.extend_from_slice(args);
            git_sync(
                &all,
                &GitCall {
                    timeout_ms,
                    max_buffer: 16 * 1024 * 1024,
                    ..GitCall::default()
                },
            )
        };
        let id = campaign.with(|c| c.id.clone());
        let sources: Vec<AcceptanceSource> = match self.storage.list_acceptance(&id, None) {
            Ok(stored) => stored.into_iter().map(|s| s.file).collect(),
            Err(err) => {
                warn(
                    "Acceptance checks not committed — the stored checks could not be read",
                    [
                        ("id", id.as_str().into()),
                        ("error", Error::from(err).message().into()),
                    ],
                );
                return Ok(());
            }
        };
        // `await import("../common/project-write-lock.js")`.
        yield_now().await;
        let lock = self.write_lock().await;
        if !lock.acquired {
            warn(
                "Acceptance checks not committed — the project write lock could not be taken",
                [
                    ("id", id.as_str().into()),
                    ("milestone", milestone_id.into()),
                ],
            );
            return Ok(());
        }
        let mut writes = AcceptanceFolderWrites::new(self.project_root.as_str());
        let done = (|| -> Result<(), String> {
            writes
                .around(|| {
                    materialize(
                        &self.project_root,
                        &sources,
                        AcceptanceMaterializeMode::Committed,
                        &AcceptanceHarness::default(),
                    )
                })
                .map_err(|e| e.to_string())?;
            if git(&["rev-parse", "--is-inside-work-tree"], 10_000).is_err() {
                return Ok(());
            }
            let paths = acceptance_folder_paths();
            let with_paths = |head: &[&'static str]| {
                let mut args: Vec<&str> = head.to_vec();
                args.extend(paths.iter().map(String::as_str));
                args
            };
            git(&with_paths(&["add", "-A", "--"]), 120_000)?;
            let staged = git(
                &with_paths(&["diff", "--cached", "--name-only", "--"]),
                60_000,
            )?;
            if sb_js::trim(&staged).is_empty() {
                return Ok(());
            }
            let subject = format!("campaign: acceptance checks for {milestone_id} (system-owned)");
            let body = format!(
                "Campaign {id}. The system's own checks of the milestone's GDD rows, written from the approved GDD; restored from the stored bytes before every commit and measurement."
            );
            let mut commit = vec!["commit", "-m", &subject, "-m", &body, "--"];
            commit.extend(paths.iter().map(String::as_str));
            git(&commit, 120_000)?;
            Ok(())
        })();
        if let Err(message) = done {
            warn(
                "Acceptance checks could not be committed",
                [
                    ("id", id.as_str().into()),
                    ("milestone", milestone_id.into()),
                    ("error", message.into()),
                ],
            );
        }
        lock.release();
        let root = self.project_root.clone();
        start(index_changed_files(
            checkout_code_index(&root),
            root,
            writes.take(),
            ACCEPTANCE_CHECKS,
            INDEX_WAIT_MS,
        ))
        .await;
        Ok(())
    }

    async fn write_lock(&self) -> Rc<sb_rt::common::project_write_lock::ProjectWriteLockHandle> {
        let root = self.project_root.clone();
        let timeout_ms = Some(self.project_lock_timeout_ms);
        start(async move {
            Rc::new(
                acquire_project_write_lock(
                    &root,
                    LockOptions {
                        timeout_ms,
                        stale_ms: None,
                    },
                )
                .await,
            )
        })
        .await
    }

    /// The revision the delivery proofs are read against, past the scope gate's own commits.
    pub(crate) async fn past_acceptance_commits(&self, since: &str) -> String {
        let this = self.rc();
        let now = start(async move { this.project_revision_async().await }).await;
        if !proofs_span_two_revisions(since, &now) {
            return since.to_owned();
        }
        let git = |args: &[&str]| {
            let mut all = vec!["-C", self.project_root.as_str()];
            all.extend_from_slice(args);
            git_sync(
                &all,
                &GitCall {
                    timeout_ms: 20_000,
                    stderr: ErrorOutput::Ignored,
                    ..GitCall::default()
                },
            )
        };
        let only_checks = || -> Result<bool, String> {
            git(&["merge-base", "--is-ancestor", since, &now])?;
            // Paths come from the repository's top; the project may sit below it.
            let prefix = git(&["rev-parse", "--show-prefix"])?;
            let prefix = sb_js::trim(&prefix);
            let out = git(&["diff", "--no-renames", "--name-only", since, &now])?;
            let paths: Vec<&str> = out
                .split('\n')
                .map(sb_js::trim)
                .filter(|p| !p.is_empty())
                .collect();
            let folder = sb_js::to_lower_case(ACCEPTANCE_DIR);
            let in_folder = |p: &str| {
                let rel = sb_js::to_lower_case(p);
                rel == format!("{folder}.meta") || rel.starts_with(&format!("{folder}/"))
            };
            Ok(!paths.is_empty()
                && paths
                    .iter()
                    .all(|p| p.strip_prefix(prefix).is_some_and(in_folder)))
        };
        match only_checks() {
            Ok(true) => now,
            _ => since.to_owned(),
        }
    }
}
