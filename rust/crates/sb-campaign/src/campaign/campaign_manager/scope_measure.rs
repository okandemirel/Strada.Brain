//! The scope gate's verdict: the measurement, the checks repaired, what is done with a verdict,
//! the parked and split milestones, and the review as a gate.

use crate::campaign::campaign_manager::transition::held;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use sb_acceptance::campaign::acceptance_author::acceptance_write_context;
use sb_acceptance::campaign::acceptance_checkout::AcceptanceFolderWrites;
use sb_acceptance::campaign::acceptance_files::{
    AcceptanceHarness, AcceptanceMaterializeMode, HarnessFaultCode, harness_fault_of,
    plan_acceptance_assembly, remove_ephemeral, restore_acceptance,
};
use sb_acceptance::campaign::acceptance_gate::{
    AcceptanceBatch, AcceptanceGateDeps, AcceptanceLock, AcceptanceMeasureRequest,
    AcceptanceMeasurement, RunBatch, acceptance_disagrees_with_receipt, measure_acceptance,
};
use sb_acceptance::campaign::campaign_storage::codec::write_milestone;
use sb_acceptance::campaign::campaign_storage::{InputExtras, JudgementEntry};
use sb_acceptance::campaign::model::{CampaignMilestone, MilestoneStatus, StoredEntry};
use sb_acceptance::campaign::playmode_run::read_playmode_run;
use sb_acceptance::campaign::producer_evidence::{EvidenceDecision, EvidenceKind, EvidenceMedium};
use sb_acceptance::campaign::scope_report::row_ref;
use sb_acceptance::campaign::scope_settle::{
    ResubmitWhy, ScopeAction, ScopeBudgets, ScopeDeliveryInput, ScopeDeliveryProofs,
    next_scope_action, parse_worker_lines, scope_bounce_text, scope_delivery_proofs,
    time_box_split, without_scope_block,
};
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::{
    ExpectedAcceptanceTest, judge_milestone, row_decides, same_path,
};
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::AppError;
use sb_contracts::tasks::types::TaskStatus;
use sb_js::json::{self, Value};
use sb_js::number::number_to_string;
use sb_js::{JsString, js_join};
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{date_now, start, yield_now};
use sb_verify::agents::autonomy::verifier_pipeline::is_terminal_failure_report;
use sb_workspace::agents::multi::lease_code_index::{
    ACCEPTANCE_CHECKS, INDEX_WAIT_MS, checkout_code_index, index_changed_files,
};

use super::assign::{assign_at, assign_milestone};
use super::coverage::unscheduled_gaps;
use super::ledger_pass::{collapsed, index_of, strings};
use super::ledger_sync::{gap_key, restore_legacy_wordings};
use super::manager::{info, warn};
use super::part3_calls::TicketBinding;
use super::project_repo::attempt_run_id;
use super::repo::math_max;
use super::scope_gate::{ReviewAsGate, ScopeContext, TimeBoxParts};
use super::scope_service::{
    MAX_CHECK_REPAIRS_PER_MILESTONE, MAX_DISPUTES_PER_MILESTONE, ScopeFault, check_bytes_sha,
    current_test_ref,
};
use super::settle::classify::ScopeMeasurement;
use super::settle::time_box::strip_time_box_directives;
use super::{CampaignCell, CampaignManager};
use crate::Error;

/// Whether the settle goes on after the verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    Settled,
    Continue,
}

/// `map.set(key, value)`: a key already held keeps its place.
fn set<V>(map: &mut Vec<(String, V)>, key: &str, value: V) {
    match map.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = value,
        None => map.push((key.to_owned(), value)),
    }
}

fn joined(head: &str, tail: &JsString) -> JsString {
    let mut out = JsString::from(head);
    out.push(tail);
    out
}

pub(super) fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

/// `action.kind`.
fn kind_of(action: ScopeAction) -> &'static str {
    match action {
        ScopeAction::Advance => "advance",
        ScopeAction::Bounce { .. } => "bounce",
        ScopeAction::Outage => "outage",
        ScopeAction::ResubmitUncharged { .. } => "resubmit-uncharged",
        ScopeAction::Park => "park",
    }
}

/// One call of the check writer during a repair.
enum Repair {
    Compile(
        AcceptanceSource,
        Vec<AcceptanceCompileError>,
        Vec<RequirementRow>,
    ),
    Rebind(RequirementRow, JsString, AcceptanceWriteContext),
    Regenerate(RequirementRow, JsString),
    Revise(RequirementRow, JsString, JsString, JsString),
}

impl CampaignManager {
    /// Run the acceptance batch for one filter and read back what it recorded.
    async fn acceptance_batch(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        test_filter: JsString,
    ) -> Result<AcceptanceBatch, AppError> {
        let Some(runner) = self.run_acceptance_suite.clone() else {
            return Err(AppError::new("no acceptance runner is configured"));
        };
        let since = date_now();
        let decision: Rc<RefCell<Option<EvidenceDecision>>> = Rc::default();
        let ticket_run_id: Rc<RefCell<Option<String>>> = Rc::default();
        let content: Rc<RefCell<Option<JsString>>> = Rc::default();
        {
            let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            let (root, filter) = (self.project_root.clone(), test_filter.to_string_lossy());
            let (run_id_out, content_out) = (ticket_run_id.clone(), content.clone());
            let decided = decision.clone();
            start(async move {
                this.call_under_ticket(
                    Some(&cell),
                    Some(&id),
                    TicketBinding {
                        kind: EvidenceKind::PlaymodeSuite,
                        medium: EvidenceMedium::Editor,
                        target: None,
                        artifact_path: None,
                        requested_sessions: None,
                    },
                    Box::new(move |run_id: String| {
                        Box::pin(async move {
                            *run_id_out.borrow_mut() = Some(run_id.clone());
                            let out = runner(
                                root,
                                run_id,
                                SuiteFilter {
                                    test_filter: Some(filter),
                                    categories: None,
                                },
                            )
                            .await?;
                            *content_out.borrow_mut() = out.content.or(out.detail);
                            Ok(((), out.receipt))
                        })
                    }),
                    Box::new(move |d| *decided.borrow_mut() = Some(d)),
                )
                .await
                .map_err(Error::into_app)
            })
            .await?;
        }
        let ticket_run_id = ticket_run_id.borrow().clone();
        let record = read_playmode_run(
            &self.project_root,
            since - 1000.0,
            ticket_run_id.as_deref(),
            date_now(),
        );
        let decision = decision.borrow().clone();
        let bound: Option<JsString> = match self.refused_proof(decision.as_ref(), "acceptance run") {
            Some(refused) => Some(refused),
            None => match &decision {
                Some(EvidenceDecision::Admitted { record: produced, .. }) => {
                    acceptance_disagrees_with_receipt(
                        produced.payload.as_ref(),
                        &record,
                        &test_filter,
                    )
                    .map(|why| why.as_str().into())
                }
                _ => (record.found
                    && record.run_id != ticket_run_id.as_deref().map(JsString::from))
                .then(|| "the acceptance record does not carry the run id the campaign issued for this run".into()),
            },
        };
        let content = content.borrow().clone();
        Ok(AcceptanceBatch {
            run_id: ticket_run_id,
            record,
            content,
            refused: bound.map(|detail| AcceptanceRefusal {
                kind: AcceptanceRefusalKind::ForeignRecord,
                detail,
            }),
        })
    }

    /// The acceptance run's collaborators, bound to this project and this campaign's tickets.
    pub(crate) fn acceptance_gate_deps(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> AcceptanceGateDeps {
        let writes = Rc::new(RefCell::new(AcceptanceFolderWrites::new(
            self.project_root.as_str(),
        )));
        let root = self.project_root.clone();
        let run_batch = self.run_acceptance_suite.as_ref().map(|_| {
            let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            let run: RunBatch = Rc::new(move |filter: JsString| {
                let (this, cell, id) = (this.clone(), cell.clone(), id.clone());
                Box::pin(async move { this.acceptance_batch(&cell, &id, filter).await })
            });
            run
        });
        let this = self.rc();
        let restore_writes = writes.clone();
        let restore_root = root.clone();
        let remove_writes = writes.clone();
        let remove_root = root.clone();
        let assembly_root = root.clone();
        let lock_this = self.rc();
        let index_root = root.clone();
        AcceptanceGateDeps {
            project_root: root,
            run_batch,
            revision: Rc::new(move || {
                let this = this.clone();
                Box::pin(async move {
                    let tree = this.call_tree_for_closure().await;
                    Ok(tree.map_err(Error::into_app)?.for_closure)
                })
            }),
            restore: Rc::new(move |sources, mode| {
                restore_writes
                    .borrow_mut()
                    .around(|| {
                        restore_acceptance(
                            &restore_root,
                            sources,
                            mode,
                            &AcceptanceHarness::default(),
                        )
                    })
                    .map_err(|e| AppError::new(e.to_string()))
            }),
            remove_ephemeral: Rc::new(move || {
                remove_writes
                    .borrow_mut()
                    .around(|| remove_ephemeral(&remove_root))
                    .map(drop)
                    .map_err(|e| AppError::new(e.to_string()))
            }),
            assembly_refusal: Some(Rc::new(move || {
                plan_acceptance_assembly(&assembly_root)
                    .map(|plan| plan.refusal)
                    .map_err(|e| AppError::new(e.to_string()))
            })),
            lock: Some(Rc::new(move || {
                let this = lock_this.clone();
                Box::pin(async move {
                    // `await import("../common/project-write-lock.js")`.
                    yield_now().await;
                    let root = this.project_root.clone();
                    let timeout_ms = Some(this.project_lock_timeout_ms);
                    let lock = start(async move {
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
                    .await;
                    Ok(AcceptanceLock {
                        acquired: lock.acquired,
                        release: Rc::new(move || {
                            lock.release();
                            Ok(())
                        }),
                    })
                })
            })),
            after_release: Some(Rc::new(move || {
                let root = index_root.clone();
                let changed = writes.borrow_mut().take();
                Box::pin(async move {
                    start(index_changed_files(
                        checkout_code_index(&root),
                        root,
                        changed,
                        ACCEPTANCE_CHECKS,
                        INDEX_WAIT_MS,
                    ))
                    .await;
                    Ok(())
                })
            })),
        }
    }

    /// Measure the milestone's rows and the rows that passed before on the committed revision,
    /// and judge. A check the system got wrong is repaired once and measured again.
    pub(crate) fn measure_scope<'a>(
        &'a self,
        campaign: &'a CampaignCell,
        milestone_id: &'a str,
        ctx: ScopeContext,
    ) -> Pin<Box<dyn Future<Output = Result<ScopeMeasurement, Error>> + 'a>> {
        Box::pin(self.measure_scope_once(campaign, milestone_id, ctx))
    }

    async fn measure_scope_once(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        ctx: ScopeContext,
    ) -> Result<ScopeMeasurement, Error> {
        let own = self.scope_rows_of(campaign, milestone_id)?;
        let own_ids: HashSet<String> = own.iter().map(|r| r.rid.clone()).collect();
        let regression = self.regression_rows_for(campaign, &own_ids);
        let campaign_id = campaign.with(|c| c.id.clone());
        let stored = self.acceptance_sources_of(&campaign_id);
        // `writtenAtMs` of the sources read above, which the stored input carries.
        let written_at: HashMap<String, f64> = self
            .storage
            .list_acceptance(&campaign_id, None)
            .map(|all| {
                all.into_iter()
                    .map(|s| (s.file.path, s.written_at_ms))
                    .collect()
            })
            .unwrap_or_default();
        let faults = ctx
            .checks
            .as_ref()
            .map(|c| c.faults.clone())
            .unwrap_or_default();
        let mut expected: Vec<ExpectedAcceptanceTest> = Vec::new();
        let mut test_of: HashMap<String, String> = HashMap::new();
        let mut bytes_of: HashMap<String, String> = HashMap::new();
        let mut compiled_before: HashSet<JsString> = HashSet::new();
        for row in own.iter().chain(&regression) {
            if faults.contains_key(&row.rid) {
                continue;
            }
            let Some((test, file)) = self.stored_test_of(row, &stored.sources) else {
                continue;
            };
            expected.push(ExpectedAcceptanceTest {
                test_name: test.test_name.as_str().into(),
                path: file.path.as_str().into(),
            });
            test_of.insert(row.rid.clone(), test.test_name.clone());
            // THE BYTES, NOT THE NAME.
            let bytes = check_bytes_sha(file);
            if row.last.as_ref().and_then(|l| l.check_sha.as_ref()) == Some(&bytes) {
                compiled_before.insert(test.test_name.as_str().into());
            }
            bytes_of.insert(test.test_name.clone(), bytes);
        }
        let mut measured: Option<AcceptanceMeasurement> = None;
        if !expected.is_empty() && stored.error.is_none() {
            let deps = self.acceptance_gate_deps(campaign, milestone_id);
            let sources = stored.sources.clone();
            let mode = if self.scope_gate_mode == ScopeGateMode::On {
                AcceptanceMaterializeMode::Committed
            } else {
                AcceptanceMaterializeMode::Ephemeral
            };
            let (asked, before) = (expected.clone(), compiled_before.clone());
            let run = start(async move {
                measure_acceptance(
                    deps,
                    &AcceptanceMeasureRequest {
                        sources: &sources,
                        expected: &asked,
                        mode,
                        compiled_before: &before,
                    },
                )
                .await
            });
            measured = Some(run.await?);
        }
        let mut revision = measured
            .as_ref()
            .map(|m| m.run.revision.clone())
            .unwrap_or_default();
        if revision.is_empty() {
            revision = self.call_tree_for_closure().await?.for_closure;
        }
        let at_ms = date_now();
        let mut failures: HashMap<String, JsString> = HashMap::new();
        for failure in measured.iter().flat_map(|m| &m.run.failures) {
            failures.insert(
                trimmed(&failure.name).to_string_lossy(),
                failure.message.clone(),
            );
        }
        let mut results: Vec<(String, RowResult)> = Vec::new();
        for row in own.iter().chain(&regression) {
            let plain = |outcome, detail| RowResult {
                revision: revision.clone(),
                run_id: None,
                at_ms,
                outcome,
                detail,
                compiled_before: None,
                check_sha: None,
                passed_with: None,
            };
            if let Some(fault) = faults.get(&row.rid) {
                let outcome = if fault.reason_class == ReasonClass::CheckFault {
                    RowOutcome::CheckFault
                } else {
                    RowOutcome::Unmeasured
                };
                set(&mut results, &row.rid, plain(outcome, fault.detail.clone()));
                continue;
            }
            let Some(test_name) = test_of.get(&row.rid) else {
                continue;
            };
            if let Some(error) = &stored.error {
                let detail = joined(
                    "the stored acceptance checks could not be read: ",
                    &error.as_str().into(),
                );
                set(
                    &mut results,
                    &row.rid,
                    plain(RowOutcome::Unmeasured, detail),
                );
                continue;
            }
            let wanted = JsString::from(test_name.as_str());
            let Some(attributed) = measured
                .as_ref()
                .and_then(|m| m.tests.iter().find(|(name, _)| *name == wanted))
                .map(|(_, a)| a)
            else {
                continue;
            };
            // A check that ran compiled from these bytes; one that compiled before from them
            // keeps that. A run that never reached it says nothing.
            let ran = attributed.compiled_before.is_none()
                && matches!(
                    attributed.outcome,
                    RowOutcome::Pass | RowOutcome::Fail | RowOutcome::Flaky
                );
            let check_sha = (ran || compiled_before.contains(&wanted))
                .then(|| bytes_of.get(test_name).cloned())
                .flatten();
            let mut outcome = attributed.outcome;
            let mut detail = attributed.detail.clone();
            // THE HARNESS SAYS WHOSE FAULT IT IS.
            if outcome == RowOutcome::Fail {
                match harness_fault_of(failures.get(test_name).unwrap_or(&detail)) {
                    Some(HarnessFaultCode::NoService) => {
                        outcome = RowOutcome::CheckFault;
                        detail = joined(
                            "its check bound to something the game does not register: ",
                            &detail,
                        );
                    }
                    Some(HarnessFaultCode::NoInputRoute) => {
                        outcome = RowOutcome::Unmeasured;
                        detail = joined(
                            "input cannot be injected into this project, so the check could not act: ",
                            &detail,
                        );
                    }
                    _ => {}
                }
            }
            // What it passed with, until its check is replaced: the regression set reads it.
            let body = match current_test_ref(row) {
                Some(AcceptanceCheckRef::Test { body_sha, .. }) => Some(body_sha.clone()),
                _ => None,
            };
            let last_passed = row.last.as_ref().and_then(|l| l.passed_with.clone());
            let passed_with = (outcome == RowOutcome::Pass
                || (last_passed.is_some() && last_passed == body))
                .then_some(body)
                .flatten();
            set(
                &mut results,
                &row.rid,
                RowResult {
                    revision: revision.clone(),
                    run_id: measured.as_ref().and_then(|m| m.run.run_id.clone()),
                    at_ms,
                    outcome,
                    detail,
                    compiled_before: attributed.compiled_before,
                    check_sha,
                    passed_with,
                },
            );
        }
        // Asked once: a row the previous verdict already named as unobservable is the game's now.
        let (asked, task_output_milestone) = campaign.with(|c| {
            let milestone = held(c, milestone_id);
            let asked: HashSet<String> = milestone
                .and_then(|m| m.evidence.scope_verdict.as_ref())
                .map(|v| {
                    v.reasons
                        .iter()
                        .filter(|r| r.code == GreenReasonCode::RowUnbound)
                        .filter_map(|r| r.rid.clone())
                        .collect()
                })
                .unwrap_or_default();
            (asked, milestone.cloned())
        });
        let mut unbound: Vec<(String, Unbound)> = Vec::new();
        for (rid, missing) in ctx.checks.iter().flat_map(|c| &c.unbound) {
            if own_ids.contains(rid) {
                set(
                    &mut unbound,
                    rid,
                    Unbound {
                        missing_observable: missing.clone(),
                        told: asked.contains(rid),
                    },
                );
            }
        }
        let relevant: HashSet<&str> = own
            .iter()
            .chain(&regression)
            .map(|r| r.rid.as_str())
            .collect();
        let integrity = task_output_milestone
            .as_ref()
            .and_then(|m| self.tip_integrity(m));
        // Who wrote each check, not its bytes.
        let sources: Vec<AcceptanceSource> = stored
            .sources
            .iter()
            .filter(|s| s.tests.iter().any(|t| relevant.contains(t.rid.as_str())))
            .map(|s| AcceptanceSource {
                source: Default::default(),
                ..s.clone()
            })
            .collect();
        let input = GreenInput {
            milestone_id: milestone_id.to_owned(),
            mode: self.scope_gate_mode,
            revision: revision.clone(),
            compile: CompileMeasure {
                ran: ctx.compile.ran,
                ok: ctx.compile.ran && ctx.compile.ok && ctx.compile.refused.is_none(),
                detail: ctx
                    .compile
                    .refused
                    .clone()
                    .or_else(|| ctx.compile.detail.clone())
                    .filter(|d| !d.is_empty()),
            },
            tamper: ctx.tamper.clone(),
            own: own.clone(),
            regression: regression.clone(),
            results,
            run: measured.as_ref().map(|m| m.run.clone()),
            sources,
            integrity: integrity.as_ref().map(|i| GreenIntegrity {
                infrastructure_errors: i.infrastructure_errors,
                ..GreenIntegrity::from(i.run.clone())
            }),
            gates: ctx.gates,
            prose_failure: is_terminal_failure_report(Some(&ctx.output), true)?,
            unbound: (!unbound.is_empty()).then_some(unbound),
        };
        let judgement = judge_milestone(&input);
        if let Judgement::NotGreen { reasons, .. } = &judgement
            && !ctx.repaired
        {
            let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            let (reasons, judged, ran) = (reasons.clone(), input.clone(), measured.clone());
            let (failed, output) = (failures.clone(), ctx.output.clone());
            let rewrote = start(async move {
                this.repair_checks(
                    &cell,
                    &id,
                    &reasons,
                    &judged,
                    ran.as_ref(),
                    &failed,
                    &output,
                )
                .await
            })
            .await?;
            if rewrote {
                let again = ScopeContext {
                    repaired: true,
                    ..ctx
                };
                return self.measure_scope(campaign, milestone_id, again).await;
            }
        }
        let run_id = measured.as_ref().and_then(|m| m.run.run_id.clone());
        let extras = InputExtras {
            source_written_at_ms: input
                .sources
                .iter()
                .map(|s| written_at.get(&s.path).copied().unwrap_or_default())
                .collect(),
            nodes: integrity.as_ref().and_then(|i| i.run.nodes),
            unverified_nodes: integrity.as_ref().and_then(|i| i.run.unverified_nodes),
        };
        self.record_scope_verdict(campaign, milestone_id, &input, &judgement, run_id, extras)?;
        Ok(ScopeMeasurement {
            judgement,
            revision,
            failures,
        })
    }

    /// The verdict, kept: each measured row's last result, the milestone's record, and the
    /// judge's whole input.
    fn record_scope_verdict(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        input: &GreenInput,
        judgement: &Judgement,
        run_id: Option<String>,
        extras: InputExtras,
    ) -> Result<(), Error> {
        let at_ms = date_now();
        let (green, basis, caveats, state, reasons) = match judgement {
            Judgement::Green { basis, caveats } => {
                (true, Some(*basis), Some(caveats.clone()), None, Vec::new())
            }
            Judgement::NotGreen { state, reasons } => {
                (false, None, None, Some(*state), reasons.clone())
            }
        };
        let reason_count = reasons.len();
        let campaign_id = campaign.with(|c| {
            if let Some(ledger) = c.requirements.as_mut() {
                for row in &mut ledger.rows {
                    let Some((_, result)) = input.results.iter().find(|(rid, _)| *rid == row.rid)
                    else {
                        continue;
                    };
                    if !row_decides(row) {
                        continue;
                    }
                    row.status = match result.outcome {
                        RowOutcome::Pass => RequirementStatus::Passing,
                        RowOutcome::Fail => RequirementStatus::Failing,
                        RowOutcome::Flaky | RowOutcome::CheckFault => RequirementStatus::CheckFault,
                        _ => RequirementStatus::Unmeasured,
                    };
                    row.last = Some(result.clone());
                }
            }
            c.id.clone()
        });
        let mode = self.scope_gate_mode;
        let revision = input.revision.clone();
        let mut attempt_key = String::new();
        campaign.with(|c| {
            assign_milestone(c, milestone_id, &["scopeVerdict"], |m| {
                m.evidence.scope_verdict = Some(ScopeVerdictRecord {
                    green,
                    state,
                    basis,
                    revision: revision.clone(),
                    run_id,
                    reasons,
                    caveats,
                    at_ms,
                    mode,
                });
                attempt_key = attempt_run_id(m);
            });
        });
        let entry = JudgementEntry {
            campaign_id: campaign_id.clone(),
            attempt_key,
            at_ms,
            input: input.clone(),
            judgement: judgement.clone(),
            unjudged: extras,
        };
        if let Err(err) = self.storage.append_judgement(&entry) {
            warn(
                "The scope verdict could not be appended to the judgement log",
                [
                    ("id", campaign_id.as_str().into()),
                    ("milestone", milestone_id.into()),
                    ("error", Error::from(err).message().into()),
                ],
            );
        }
        self.persist(campaign, false)?;
        let first: String = input.revision.chars().take(12).collect();
        info(
            "Scope gate verdict",
            [
                ("id", campaign_id.as_str().into()),
                ("milestone", milestone_id.into()),
                ("mode", mode.as_str().into()),
                ("green", green.into()),
                (
                    "state",
                    state.map_or(Value::Undefined, |s| s.as_str().into()),
                ),
                ("revision", first.into()),
                ("reasons", (reason_count as f64).into()),
            ],
        );
        Ok(())
    }

    /// The system's checks repaired by their writer, never charged to the worker. Returns
    /// whether any check was rewritten, so the caller measures again.
    #[allow(clippy::too_many_arguments)]
    async fn repair_checks(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        reasons: &[GreenReason],
        input: &GreenInput,
        measured: Option<&AcceptanceMeasurement>,
        failures: &HashMap<String, JsString>,
        output: &JsString,
    ) -> Result<bool, Error> {
        let Some(author) = self.acceptance_author.clone() else {
            return Ok(false);
        };
        let Some(ledger) = campaign.with(|c| self.scope_ledger(c).cloned()) else {
            return Ok(false);
        };
        let campaign_id = campaign.with(|c| c.id.clone());
        let stored = self.acceptance_sources_of(&campaign_id);
        if stored.error.is_some() {
            return Ok(false);
        }
        let Some(milestone) = campaign.with(|c| held(c, milestone_id).cloned()) else {
            return Ok(false);
        };
        let mut repairs = milestone.budgets.writer_repairs.unwrap_or_default();
        let mut rows: Vec<(String, RequirementRow)> = Vec::new();
        for row in input.own.iter().chain(&input.regression) {
            set(&mut rows, &row.rid, row.clone());
        }
        let workers = self.milestone_worker_models(&milestone);
        let root = self.project_root.clone();
        let context = {
            let (root, id, workers) = (root.clone(), milestone_id.to_owned(), workers.clone());
            move |for_rows: &[RequirementRow]| {
                acceptance_write_context(&root, &id, for_rows, &workers)
                    .map_err(|e| AppError::new(e.to_string()))
            }
        };
        let context = Rc::new(context);
        let mut done: HashSet<String> = HashSet::new();
        let mut answers: Vec<AcceptanceWriteResult> = Vec::new();
        let can_repair =
            |r: &WriterRepairs| r.compile + r.rebinds < MAX_CHECK_REPAIRS_PER_MILESTONE;
        let body_of = |row: &RequirementRow| -> Option<JsString> {
            let (test, _) = self.stored_test_of(row, &stored.sources)?;
            let check = test.check.as_ref()?;
            let parts: Vec<JsString> = [&check.setup, &check.act, &check.observe, &check.body]
                .into_iter()
                .flatten()
                .filter(|p| !trimmed(p).is_empty())
                .cloned()
                .collect();
            Some(js_join(&parts, "\n"))
        };
        let ask = |repair: Repair| {
            let (author, context) = (author.clone(), context.clone());
            let id = campaign_id.clone();
            let call = for_campaign(campaign_id.clone(), move || {
                start(async move {
                    match repair {
                        Repair::Compile(file, errors, file_rows) => {
                            let mut ctx = context(&file_rows)?;
                            ctx.rows = Some(file_rows);
                            author.repair_compile(&file, &errors, &ctx).await
                        }
                        Repair::Rebind(row, body, ctx) => {
                            author.rebind(&row, &body, &ctx.surface_digest, &ctx).await
                        }
                        Repair::Regenerate(row, detail) => {
                            let ctx = context(std::slice::from_ref(&row))?;
                            author.regenerate(&row, &[detail], &ctx).await
                        }
                        Repair::Revise(row, body, reason, failure) => {
                            let ctx = context(std::slice::from_ref(&row))?;
                            author.revise(&row, &body, &reason, &failure, &ctx).await
                        }
                    }
                })
            });
            async move {
                match call.await {
                    Ok(answer) => Some(answer),
                    Err(err) => {
                        warn(
                            "An acceptance check repair call failed",
                            [
                                ("id", id.as_str().into()),
                                ("milestone", milestone_id.into()),
                                ("error", err.message.clone().into()),
                            ],
                        );
                        None
                    }
                }
            }
        };

        // A FILE THAT NEVER COMPILED: the writer's own error, repaired against the compiler's words.
        for file in &stored.sources {
            let errors: Vec<AcceptanceCompileError> = measured
                .iter()
                .flat_map(|m| &m.run.acceptance_compile_errors)
                .filter(|e| same_path(e.path.clone(), file.path.as_str()))
                .cloned()
                .collect();
            if errors.is_empty() || !can_repair(&repairs) {
                continue;
            }
            let faulted: Vec<&AcceptanceTestRef> = file
                .tests
                .iter()
                .filter(|t| {
                    input.results.iter().any(|(rid, r)| {
                        *rid == t.rid
                            && r.outcome == RowOutcome::CheckFault
                            && r.compiled_before == Some(false)
                    })
                })
                .collect();
            if faulted.is_empty() {
                continue;
            }
            let file_rows: Vec<RequirementRow> = file
                .tests
                .iter()
                .filter_map(|t| ledger.rows.iter().find(|r| r.rid == t.rid))
                .cloned()
                .collect();
            repairs.compile += 1.0;
            done.extend(faulted.iter().map(|t| t.rid.clone()));
            answers.extend(ask(Repair::Compile(file.clone(), errors, file_rows)).await);
        }
        let result_of = |rid: &str| {
            input
                .results
                .iter()
                .find(|(r, _)| r == rid)
                .map(|(_, result)| result)
        };
        for reason in reasons {
            let Some((_, row)) = reason
                .rid
                .as_ref()
                .and_then(|rid| rows.iter().find(|(r, _)| r == rid))
            else {
                continue;
            };
            if done.contains(&row.rid) {
                continue;
            }
            let (Some(result), Some(body)) = (result_of(&row.rid), body_of(row)) else {
                continue;
            };
            // A CHECK A REFACTOR BROKE gets one rebind to the surface as it is now.
            if result.outcome == RowOutcome::Fail
                && result.compiled_before == Some(true)
                && can_repair(&repairs)
            {
                done.insert(row.rid.clone());
                repairs.rebinds += 1.0;
                let ctx = context(std::slice::from_ref(row))?;
                answers.extend(ask(Repair::Rebind(row.clone(), body, ctx)).await);
                continue;
            }
            // A CHECK AT FAULT is written again.
            if matches!(result.outcome, RowOutcome::CheckFault | RowOutcome::Flaky)
                && result.compiled_before.is_none()
                && can_repair(&repairs)
            {
                done.insert(row.rid.clone());
                repairs.rebinds += 1.0;
                answers.extend(ask(Repair::Regenerate(row.clone(), result.detail.clone())).await);
            }
        }
        // A DISPUTED CHECK: the worker's claim goes to the check's writer. It never passes a row.
        for dispute in parse_worker_lines(Some(output)) {
            if repairs.disputes >= MAX_DISPUTES_PER_MILESTONE {
                break;
            }
            let test_name_of = |r: &RequirementRow| {
                self.stored_test_of(r, &stored.sources)
                    .map(|(t, _)| t.test_name.clone())
            };
            let found = rows.iter().map(|(_, r)| r).find(|r| {
                dispute.target == r.rid.as_str()
                    || r.label.as_ref() == Some(&dispute.target)
                    || test_name_of(r).is_some_and(|n| dispute.target == n.as_str())
            });
            let Some(row) = found.filter(|r| !done.contains(&r.rid)) else {
                continue;
            };
            let (Some(result), Some(body)) = (result_of(&row.rid), body_of(row)) else {
                continue;
            };
            if result.outcome != RowOutcome::Fail {
                continue;
            }
            done.insert(row.rid.clone());
            repairs.disputes += 1.0;
            let failure = test_name_of(row)
                .filter(|n| !n.is_empty())
                .and_then(|n| failures.get(&n).cloned())
                .unwrap_or_else(|| result.detail.clone());
            answers.extend(
                ask(Repair::Revise(
                    row.clone(),
                    body,
                    dispute.reason.clone(),
                    failure,
                ))
                .await,
            );
        }
        if done.is_empty() {
            return Ok(false);
        }
        campaign.with(|c| {
            assign_milestone(c, milestone_id, &["writerRepairs"], |m| {
                m.budgets.writer_repairs = Some(repairs);
            });
        });
        let mut rewrote = false;
        let mut ignored: HashMap<String, ScopeFault> = HashMap::new();
        let by_id: Vec<RequirementRow> = rows.into_iter().map(|(_, r)| r).collect();
        for answer in &answers {
            let stored = self.store_checks(campaign, milestone_id, &by_id, answer, &mut ignored);
            if start(std::future::ready(stored)).await? {
                rewrote = true;
            }
        }
        // Committed before the measurement that follows, never after it.
        if rewrote && self.scope_gate_mode == ScopeGateMode::On {
            let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            start(async move { this.commit_acceptance(&cell, &id).await }).await?;
        }
        self.persist(campaign, false)?;
        info(
            "Acceptance checks repaired by their writer",
            [
                ("id", campaign_id.as_str().into()),
                ("milestone", milestone_id.into()),
                ("rows", (done.len() as f64).into()),
                ("rewrote", rewrote.into()),
                (
                    "repairs",
                    Value::Object(
                        [
                            ("compile", repairs.compile),
                            ("rebinds", repairs.rebinds),
                            ("disputes", repairs.disputes),
                        ]
                        .into_iter()
                        .map(|(k, v): (&str, f64)| (JsString::from(k), Value::Number(v)))
                        .collect(),
                    ),
                ),
            ],
        );
        Ok(rewrote)
    }

    /// What the gate does with a verdict when it decides.
    pub(crate) async fn apply_scope_verdict(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        scope: &ScopeMeasurement,
        is_last: bool,
        output: &JsString,
    ) -> Result<Applied, Error> {
        let (state, reasons) = match &scope.judgement {
            Judgement::Green { .. } => {
                campaign.with(|c| {
                    let keys = ["judgementBasis", "parked", "scopeResubmits"];
                    assign_milestone(c, milestone_id, &keys, |m| {
                        m.status = MilestoneStatus::Green;
                        m.evidence.judgement_basis = Some(JudgementBasis::Typed);
                        m.evidence.parked = None;
                        m.budgets.scope_resubmits = None;
                    });
                });
                self.persist(campaign, false)?;
                return Ok(Applied::Continue);
            }
            Judgement::NotGreen { state, reasons } => (*state, reasons),
        };
        let (campaign_id, bounces, resubmits) = campaign.with(|c| {
            let budgets = held(c, milestone_id)
                .map(|m| (m.budgets.scope_bounces, m.budgets.scope_resubmits))
                .unwrap_or_default();
            (c.id.clone(), budgets.0, budgets.1)
        });
        let action = next_scope_action(
            &scope.judgement,
            ScopeBudgets {
                bounces: bounces.unwrap_or(0.0),
                max_bounces: self.max_milestone_attempts,
                resubmits: resubmits.unwrap_or(0.0),
            },
        );
        let named: Vec<String> = reasons
            .iter()
            .take(5)
            .map(|r| match r.rid.as_deref().filter(|rid| !rid.is_empty()) {
                Some(rid) => format!("{} {rid}", r.code.as_str()),
                None => r.code.as_str().to_owned(),
            })
            .collect();
        warn(
            "Scope gate: milestone not green",
            [
                ("id", campaign_id.as_str().into()),
                ("milestone", milestone_id.into()),
                ("state", state.as_str().into()),
                ("action", kind_of(action).into()),
                ("reasons", strings(&named)),
            ],
        );
        match action {
            ScopeAction::Bounce { .. } | ScopeAction::ResubmitUncharged { .. } => {
                let text = scope_bounce_text(state, reasons, &scope.revision, &scope.failures);
                campaign.with(|c| {
                    // Only the key that is assigned takes a place.
                    let keys: &[&str] = match action {
                        ScopeAction::Bounce { .. } => &["scopeBounces"],
                        ScopeAction::ResubmitUncharged {
                            why: ResubmitWhy::Unmeasurable,
                        } => &["scopeResubmits"],
                        _ => &[],
                    };
                    assign_milestone(c, milestone_id, keys, |m| {
                        match action {
                            ScopeAction::Bounce { .. } => {
                                m.budgets.scope_bounces =
                                    Some(m.budgets.scope_bounces.unwrap_or(0.0) + 1.0);
                            }
                            ScopeAction::ResubmitUncharged {
                                why: ResubmitWhy::Unmeasurable,
                            } => {
                                m.budgets.scope_resubmits =
                                    Some(m.budgets.scope_resubmits.unwrap_or(0.0) + 1.0);
                            }
                            _ => {}
                        }
                        // THE LATEST MEASUREMENT, replaced on every bounce.
                        let mut prompt = without_scope_block(&m.spec.prompt);
                        prompt.push(&text);
                        m.spec.prompt = prompt;
                    });
                });
                self.persist(campaign, false)?;
                let count = matches!(
                    action,
                    ScopeAction::Bounce {
                        count_attempt: true
                    }
                );
                self.call_submit_current_milestone(campaign, Some(count))?;
                Ok(Applied::Settled)
            }
            ScopeAction::Outage => {
                self.call_on_milestone_outcome(
                    campaign,
                    milestone_id.to_owned(),
                    TaskStatus::Failed,
                    output.clone(),
                    true,
                )
                .await?;
                Ok(Applied::Settled)
            }
            ScopeAction::Park => {
                let (this, cell, id) = (self.rc(), campaign.clone(), milestone_id.to_owned());
                let reasons = reasons.clone();
                start(async move {
                    this.park_milestone(
                        &cell,
                        &id,
                        &reasons,
                        "its GDD rows did not pass the system's checks within its budget",
                        is_last,
                    )
                    .await
                })
                .await?;
                Ok(if is_last {
                    Applied::Continue
                } else {
                    Applied::Settled
                })
            }
            ScopeAction::Advance => Ok(Applied::Continue),
        }
    }

    /// A milestone whose budget ran out: parked, its open rows queued for later sprints.
    pub(crate) async fn park_milestone(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        reasons: &[GreenReason],
        why: &str,
        fall_through: bool,
    ) -> Result<(), Error> {
        let mut fault_ids: Vec<String> = Vec::new();
        let mut queued: Vec<String> = Vec::new();
        for reason in reasons {
            if reason.reason_class == ReasonClass::CheckFault
                && let Some(rid) = &reason.rid
                && !fault_ids.contains(rid)
            {
                fault_ids.push(rid.clone());
            }
        }
        for rid in reasons.iter().filter_map(|r| r.rid.as_ref()) {
            if !fault_ids.contains(rid) && !queued.contains(rid) {
                queued.push(rid.clone());
            }
        }
        campaign.with(|c| {
            if let Some(ledger) = c.requirements.as_mut()
                && !fault_ids.is_empty()
            {
                for row in &mut ledger.rows {
                    if fault_ids.contains(&row.rid) {
                        row.status = RequirementStatus::CheckFault;
                    }
                }
            }
        });
        self.queue_rows(campaign, &queued)?;
        let at_ms = date_now();
        let kept: Vec<GreenReason> = reasons.iter().take(30).cloned().collect();
        let max = self.max_milestone_attempts;
        let (campaign_id, title) = campaign.with(|c| {
            let mut title = JsString::default();
            assign_milestone(
                c,
                milestone_id,
                &["parked", "scopeBounces", "scopeResubmits"],
                |m| {
                    m.status = MilestoneStatus::Failed;
                    m.budgets.attempts = math_max(m.budgets.attempts, max);
                    m.evidence.parked = Some(ParkedRecord {
                        at_ms,
                        reasons: kept,
                        queued: queued.clone(),
                    });
                    // A revive gives the milestone a fresh budget, and its scope budget with it.
                    m.budgets.scope_bounces = Some(0.0);
                    m.budgets.scope_resubmits = Some(0.0);
                    title = m.spec.title.clone();
                },
            );
            (c.id.clone(), title)
        });
        warn(
            "Milestone parked by the scope gate",
            [
                ("id", campaign_id.as_str().into()),
                ("milestone", milestone_id.into()),
                ("why", why.into()),
                ("queued", (queued.len() as f64).into()),
                ("checkFaults", (fault_ids.len() as f64).into()),
            ],
        );
        if fall_through {
            self.persist(campaign, false)?;
            return Ok(());
        }
        campaign.with(|c| c.current_milestone += 1.0);
        self.persist(campaign, false)?;
        let (current, total) = campaign.with(|c| (c.current_milestone, c.milestones.len() as f64));
        let mut message = joined("\u{23f8}\u{fe0f} **", &title);
        message.push(&JsString::from(
            format!(
                "** — PARKED: {why}. {} GDD row(s) queued for later sprints",
                queued.len()
            )
            .as_str(),
        ));
        if !fault_ids.is_empty() {
            message.push(&JsString::from(
                format!(
                    ", {} row(s) whose system check could not be made to work are left for a person",
                    fault_ids.len()
                )
                .as_str(),
            ));
        }
        message.push(&JsString::from(
            format!(
                ". Sprint {}/{} starts now.",
                number_to_string(current + 1.0),
                number_to_string(total)
            )
            .as_str(),
        ));
        self.tell(campaign, message).await;
        self.resubmit_soon(&campaign_id);
        Ok(())
    }

    /// A milestone over its time box keeps half of its open rows and the rest move to a sprint
    /// split off from it. `None` when it owns no open row.
    pub(crate) fn split_time_box(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        escalation: f64,
    ) -> Result<Option<TimeBoxParts>, Error> {
        let owned: Vec<RequirementRow> = self
            .scope_rows_of(campaign, milestone_id)?
            .into_iter()
            .filter(|r| r.owner.as_deref() == Some(milestone_id))
            .collect();
        let has_ledger = campaign.with(|c| c.requirements.is_some());
        if !has_ledger || owned.is_empty() {
            return Ok(None);
        }
        let split = time_box_split(&owned);
        let (kept, moved) = (split.kept, split.moved);
        if kept.is_empty() {
            return Ok(None);
        }
        let (current, len) = campaign.with(|c| (c.current_milestone, c.milestones.len()));
        if current >= len as f64 - 1.0 {
            return Ok(Some(TimeBoxParts {
                kept,
                moved: Vec::new(),
                into: JsString::default(),
                stayed: moved,
            }));
        }
        if moved.is_empty() {
            return Ok(Some(TimeBoxParts {
                kept,
                moved,
                into: JsString::default(),
                stayed: Vec::new(),
            }));
        }
        let number = number_to_string(escalation);
        let mut id = format!("{milestone_id}-tb{number}");
        let mut n = 2;
        while campaign.with(|c| c.milestones.iter().any(|m| m.spec.id == id)) {
            id = format!("{milestone_id}-tb{number}-{n}");
            n += 1;
        }
        let at_ms = date_now();
        let moved_ids: Vec<String> = moved.iter().map(|r| r.rid.clone()).collect();
        campaign.with(|c| {
            let Some(ledger) = c.requirements.as_mut() else {
                return;
            };
            for row in &mut ledger.rows {
                if moved_ids.contains(&row.rid) {
                    row.owner = Some(id.clone());
                    row.ownership.push(RowOwnership {
                        milestone_id: id.clone(),
                        reason: OwnershipReason::TimeBoxSplit,
                        detail: Some(milestone_id.into()),
                        at_ms,
                    });
                }
            }
        });
        let Some(milestone) = campaign.with(|c| held(c, milestone_id).cloned()) else {
            return Ok(None);
        };
        let mut title = milestone.spec.title.clone();
        title.push(&JsString::from(
            format!(" — time-box split {number}").as_str(),
        ));
        let mut prompt = joined(
            "TIME-BOX SPLIT: these GDD rows moved here from **",
            &milestone.spec.title,
        );
        prompt.push(&JsString::from(
            "** when its time box ran out. Implement each end-to-end (code + bound visual + its acceptance check passing), capture a frame of the running game, and commit:\n",
        ));
        let lines: Vec<JsString> = moved
            .iter()
            .map(|row| {
                let mut line = JsString::from("- ");
                match &row.label {
                    Some(label) => line.push(label),
                    None => line.push_str(&row.rid),
                }
                line.push_str(": \"");
                let said = trimmed(&collapsed(&row.text)).slice(0, Some(300));
                line.push(&said);
                line.push_str("\"");
                line
            })
            .collect();
        prompt.push(&js_join(&lines, "\n"));
        prompt.push(&JsString::from(
            "\n\nThe sprint it was split from was asked:\n",
        ));
        prompt.push(&strip_time_box_directives(&without_scope_block(
            &milestone.spec.prompt,
        ))?);
        let mut next = CampaignMilestone {
            spec: Default::default(),
            status: MilestoneStatus::Pending,
            evidence: Default::default(),
            budgets: Default::default(),
            stored: Default::default(),
        };
        next.spec.id = id.clone();
        next.spec.title = title.clone();
        next.spec.prompt = prompt;
        next.spec.requirement_ids = Some(moved_ids.clone());
        next.spec.visual_gate_armed = milestone.spec.visual_gate_armed;
        next.stored = split_from(&next, milestone_id);
        let at = index_of(current).unwrap_or(0) + 1;
        campaign.with(|c| {
            let at = at.min(c.milestones.len());
            assign_at(
                c,
                at,
                &[
                    "id",
                    "title",
                    "prompt",
                    "status",
                    "attempts",
                    "requirementIds",
                    "visualGateArmed",
                ],
                |c| c.milestones.insert(at, next),
            );
            assign_milestone(c, milestone_id, &["requirementIds"], |m| {
                let mut ids = m.spec.requirement_ids.clone().unwrap_or_default();
                ids.retain(|rid| !moved_ids.contains(rid));
                m.spec.requirement_ids = Some(ids);
            });
        });
        info(
            "Time box split the milestone's open GDD rows",
            [
                ("id", campaign.with(|c| c.id.clone()).into()),
                ("milestone", milestone_id.into()),
                ("into", id.as_str().into()),
                ("kept", (kept.len() as f64).into()),
                ("moved", (moved.len() as f64).into()),
            ],
        );
        Ok(Some(TimeBoxParts {
            kept,
            moved,
            into: title,
            stayed: Vec::new(),
        }))
    }

    /// The independent review as a gate. A review that did not run changed nothing.
    pub(crate) async fn review_as_gate(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<ReviewAsGate, Error> {
        let (this, cell) = (self.rc(), campaign.clone());
        let outcome = start(async move { this.review_outcome(&cell).await }).await?;
        if outcome.changed == 0 {
            return Ok(ReviewAsGate {
                changed: 0.0,
                proof: None,
            });
        }
        let rows = campaign.with(|c| {
            c.requirements
                .as_ref()
                .map(|l| l.rows.clone())
                .unwrap_or_default()
        });
        let named = |rids: &[String]| -> JsString {
            let refs: Vec<JsString> = rids
                .iter()
                .take(4)
                .map(|rid| {
                    rows.iter()
                        .rev()
                        .find(|r| r.rid == *rid)
                        .map_or_else(|| rid.as_str().into(), row_ref)
                })
                .collect();
            let mut out = js_join(&refs, ", ");
            if rids.len() > 4 {
                out.push(&JsString::from(
                    format!(", +{} more", rids.len() - 4).as_str(),
                ));
            }
            out
        };
        let carried: HashSet<String> = self
            .scope_rows_of(campaign, milestone_id)?
            .into_iter()
            .map(|r| r.rid)
            .collect();
        let queued: Vec<String> = outcome
            .reopened
            .iter()
            .chain(&outcome.added)
            .filter(|rid| !carried.contains(*rid))
            .cloned()
            .collect();
        self.queue_rows(campaign, &queued)?;
        self.persist(campaign, false)?;
        let mut parts: Vec<JsString> = Vec::new();
        for (rids, head, tail) in [
            (
                &outcome.reopened,
                "reopened",
                "GDD row(s) whose check it found weak",
            ),
            (
                &outcome.added,
                "added",
                "GDD row(s) the GDD states and no row held",
            ),
        ] {
            if rids.is_empty() {
                continue;
            }
            let mut part = JsString::from(format!("{head} {} {tail} (", rids.len()).as_str());
            part.push(&named(rids));
            part.push_str(")");
            parts.push(part);
        }
        let mut proof = joined("the independent review ", &js_join(&parts, " and "));
        proof.push(&JsString::from("; no check has passed them yet"));
        Ok(ReviewAsGate {
            changed: outcome.changed as f64,
            proof: Some(proof.slice(0, Some(300))),
        })
    }

    /// Rows queued for later sprints through the coverage queue, under the wordings the queue
    /// already holds.
    pub(crate) fn queue_rows(&self, campaign: &CampaignCell, rids: &[String]) -> Result<(), Error> {
        campaign.with(|c| {
            let Some(ledger) = c.requirements.as_ref().filter(|_| !rids.is_empty()) else {
                return Ok(());
            };
            let encoded: Vec<JsString> = rids
                .iter()
                .filter_map(|rid| ledger.rows.iter().rev().find(|r| r.rid == *rid))
                .map(|r| r.encoded.clone())
                .collect();
            let pending = c.delivery.pending_coverage_gaps.clone();
            let named = restore_legacy_wordings(&c.milestones, pending.as_deref(), &encoded)?;
            let held = pending
                .iter()
                .flatten()
                .map(gap_key)
                .collect::<Result<Vec<_>, _>>()?;
            let mut unheld = Vec::new();
            for name in named {
                if !held.contains(&gap_key(&name)?) {
                    unheld.push(name);
                }
            }
            let fresh = unscheduled_gaps(&unheld, &c.milestones, false)?;
            if !fresh.is_empty() {
                let mut all = pending.unwrap_or_default();
                all.extend(fresh);
                c.delivery.pending_coverage_gaps = Some(all);
            }
            Ok(())
        })
    }

    /// What the scope gate still holds against delivery.
    pub(crate) fn scope_delivery_proofs_of(
        &self,
        campaign: &CampaignCell,
        measured: Option<&ScopeMeasurement>,
    ) -> ScopeDeliveryProofs {
        let rows = campaign.with(|c| {
            self.scope_ledger(c)
                .map(|l| l.rows.clone())
                .unwrap_or_default()
        });
        let faulted: Vec<RequirementRow> = rows
            .iter()
            .filter(|r| r.status == RequirementStatus::CheckFault && row_decides(r))
            .cloned()
            .collect();
        scope_delivery_proofs(&ScopeDeliveryInput {
            verdict: measured.map(|m| &m.judgement),
            revision: measured.map_or("", |m| m.revision.as_str()),
            rows: &rows,
            check_fault_rows: &faulted,
        })
    }
}

/// The stored row of a split sprint: `timeBoxSplitFrom` names the sprint it came from. The
/// model has no field for it, since nothing reads it.
fn split_from(split: &CampaignMilestone, from: &str) -> StoredEntry {
    const LAST: [&str; 2] = ["requirementIds", "visualGateArmed"];
    let written = write_milestone(split);
    let Some(fields) = written.as_object() else {
        return StoredEntry::default();
    };
    let mut row = json::Object::new();
    for (key, value) in fields.iter() {
        if !LAST.contains(&&*key.to_string_lossy()) {
            row.insert(key.clone(), value.clone());
        }
    }
    row.insert("timeBoxSplitFrom", Value::from(from));
    for key in LAST {
        if let Some(value) = fields.get(key) {
            row.insert(key, value.clone());
        }
    }
    StoredEntry(Some(Arc::new(Value::Object(row))))
}
