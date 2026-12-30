//! A completed sprint: the commit, the four completion gates, the test verdict, the compile
//! and play-through proofs, the scope verdict, and the advance of a sprint that is not the
//! last one.

use sb_acceptance::campaign::model::{
    CompileVerdict as StoredCompile, MilestoneStatus, TestRunSource, VisualEvidence,
};
use sb_acceptance::campaign::playmode_run::PlaymodeRunEvidence;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::TaskStatus;
use sb_js::number::number_to_string;
use sb_js::{JsString, trim_units};
use sb_rt::start;

use super::super::manager::{info, warn};
use super::super::scope_gate::ScopeContext;
use super::super::scope_measure::Applied;
use super::super::scope_service::{CompileVerdict, ScopeChecks};
use super::super::transition::joined;
use super::super::{CampaignCell, CampaignManager};
use super::classify::{ScopeMeasurement, capability_gap_in};
use super::common::{head, milestone_of, set, tail};
use super::outcome::shown;
use crate::Error;
use crate::units::{js, sl};

/// What the stages of a completed sprint hand to the gate of the final one.
pub(super) struct Proven {
    pub commit_note: JsString,
    pub compile: CompileVerdict,
    pub compile_broken: bool,
    pub compile_not_run: bool,
    pub playthrough: sb_acceptance::campaign::playthrough_scenarios::ScenarioPlaythroughEvidence,
    pub playthrough_missing: bool,
    pub scope: Option<ScopeMeasurement>,
    pub revision_before: String,
}

const NO_WORK: &str = "\n\nNO WORK DETECTED: the previous attempt reported completion but left the repository \
untouched — no dirty files to commit and no new commits since this sprint began. A sprint \
that changes nothing is not done. Do the sprint's work in the actual project tree and only \
then report completion.";

const PROSE_ONLY: &str = "\n\nDOCUMENTS ARE NOT DELIVERY: your last attempt changed only documentation — no .cs, \
no .unity, no .prefab, no asset. Write code and scenes; the report is the test output and \
the captured frame, not a markdown file.";

const COMPILE_MARKER: &str = "\n\n[COMPILE GATE — latest measurement]";

impl CampaignManager {
    pub(super) async fn settle_completed(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        output: JsString,
        scope_decides: bool,
        visual_gate_armed: bool,
    ) -> Result<(), Error> {
        let id = campaign.with(|c| c.id.clone());
        // Commit gate: the envelope commits. THE SYSTEM'S CHECKS GO BACK FIRST (scope gate
        // on), so it commits the stored bytes; what differed is tamper.
        let scope_tamper = if scope_decides {
            self.restore_acceptance(&id).await
        } else {
            Vec::new()
        };
        let commit_note = {
            let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            start(async move { this.commit_milestone_work(&cell, &mid).await }).await?
        };
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        // NO-WORK GATE: one bounce per milestone.
        if commit_note.is_empty()
            && milestone.budgets.no_work_bounced != Some(true)
            && !self.repo_changed_since(&milestone)
        {
            set(campaign, milestone_id, &["noWorkBounced", "prompt"], |m| {
                m.budgets.no_work_bounced = Some(true);
                m.spec.prompt.push(&NO_WORK.into());
            });
            return self.bounce_uncharged(
                campaign,
                "Milestone completion rejected: repository unchanged",
                milestone_id,
                None,
            );
        }
        // ART NOT PRODUCED, said once while the sprint can still act on it.
        let art_gate = {
            let snapshot = campaign.with(|c| c.campaign.clone());
            let Some(milestone) = milestone_of(campaign, milestone_id) else {
                return Ok(());
            };
            self.placeholder_art_gate(&snapshot, &milestone)?
                .map(|text| JsString::from(text.as_str()))
        };
        if let Some(gate) = art_gate.as_ref()
            && milestone.budgets.art_bounced != Some(true)
        {
            set(campaign, milestone_id, &["artBounced", "prompt"], |m| {
                m.budgets.art_bounced = Some(true);
                m.spec.prompt.push(&joined(&["\n\n".into(), gate.clone()]));
            });
            let at_start = milestone
                .evidence
                .placeholder_art_at_start
                .as_ref()
                .map(|art| {
                    let mut value = sb_js::json::Object::new();
                    value.insert("sprites", sb_js::json::Value::from(art.sprites));
                    value.insert("placeholders", sb_js::json::Value::from(art.placeholders));
                    sb_js::json::Value::Object(value)
                });
            return self.bounce_uncharged(
                campaign,
                "Milestone completion rejected: placeholder art count did not drop",
                milestone_id,
                Some(("atStart", at_start.unwrap_or(sb_js::json::Value::Undefined))),
            );
        }
        // PROSE IS NOT WORK.
        if milestone.budgets.pros_only_bounced != Some(true)
            && self.call_changed_only_prose(&milestone)
        {
            set(
                campaign,
                milestone_id,
                &["prosOnlyBounced", "prompt"],
                |m| {
                    m.budgets.pros_only_bounced = Some(true);
                    m.spec.prompt.push(&PROSE_ONLY.into());
                },
            );
            return self.bounce_uncharged(
                campaign,
                "Milestone completion rejected: the sprint changed only documentation",
                milestone_id,
                None,
            );
        }
        self.record_completion(
            campaign,
            milestone_id,
            &output,
            &commit_note,
            scope_decides,
            visual_gate_armed,
        )?;

        // THE SCOPE GATE'S INPUTS FROM HERE (shadow and on, with a ledger): both land before
        // the revision the proofs are read on is taken.
        let has_ledger = campaign.with(|c| self.scope_ledger(&c.campaign).is_some());
        let scope_gates = match milestone_of(campaign, milestone_id) {
            Some(milestone) if has_ledger => {
                Some(self.completion_gate_outcomes(&milestone, &commit_note, art_gate.as_ref()))
            }
            _ => None,
        };
        let scope_checks: Option<ScopeChecks> = if scope_gates.is_some() {
            let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            Some(start(async move { this.ensure_acceptance(&cell, &mid).await }).await?)
        } else {
            None
        };
        self.read_test_verdict(campaign, milestone_id).await?;
        // Persist the green BEFORE the coverage audit: a DURABLE record of it.
        self.persist(campaign, false)?;
        let is_last = campaign.with(|c| c.current_milestone >= c.milestones.len() as f64 - 1.0);
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        // The gate spends one bounce per ATTEMPT the milestone still has.
        let bounces_spent = bounces_spent(&milestone);
        // ONE TREE FOR ALL THE PROOFS.
        let mut revision_before = self.start_revision().await?;
        // ASK THE COMPILER, not the agent.
        let compile = {
            let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            start(async move { this.measure_compile(Some(&cell), Some(&mid)).await }).await
        };
        let stored = stored_compile(&compile);
        set(campaign, milestone_id, &["compileVerdict"], |m| {
            m.evidence.compile_verdict = Some(stored);
        });
        let compile_broken = (compile.ran && !compile.ok) || compile.refused.is_some();
        // A verifier that could not run proves nothing at the final sprint.
        let compile_not_run = is_last && !compile.ran;
        // A non-final sprint that does not compile is not green either.
        if !is_last && compile_broken {
            return self
                .block_uncompiled(campaign, milestone_id, &compile, bounces_spent)
                .await;
        }
        // PLAY-THROUGH PROOF, measured at every sprint; only the final one is held to it.
        let playthrough = self.measure_playthrough(campaign, milestone_id);
        let evidence = playthrough.evidence.clone();
        set(campaign, milestone_id, &["playthroughVerdict"], |m| {
            m.evidence.playthrough_verdict = Some(evidence);
        });
        let playthrough_missing = is_last && (!playthrough.found || playthrough.ok != Some(true));
        // THE SCOPE VERDICT. Shadow records it and decides nothing; on, it decides green.
        let mut scope: Option<ScopeMeasurement> = None;
        if let Some(gates) = scope_gates {
            let context = ScopeContext {
                gates,
                compile: compile.clone(),
                tamper: scope_tamper,
                checks: scope_checks,
                output: output.clone(),
                repaired: false,
            };
            let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            let measured =
                start(async move { this.measure_scope(&cell, &mid, context).await }).await?;
            if scope_decides {
                let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
                let (verdict, said) = (measured.clone(), output.clone());
                let applied = start(async move {
                    this.apply_scope_verdict(&cell, &mid, &verdict, is_last, &said)
                        .await
                })
                .await?;
                if applied == Applied::Settled {
                    return Ok(());
                }
            }
            scope = Some(measured);
            // THE SYSTEM'S OWN CHECKS ARE NOT THE TREE MOVING.
            if is_last {
                let (this, since) = (self.rc(), revision_before.clone());
                revision_before =
                    start(async move { this.past_acceptance_commits(&since).await }).await;
            }
        }
        let proven = Proven {
            commit_note,
            compile,
            compile_broken,
            compile_not_run,
            playthrough,
            playthrough_missing,
            scope,
            revision_before,
        };
        if is_last {
            return self
                .deliver_final(campaign, milestone_id, proven, bounces_spent, scope_decides)
                .await;
        }
        self.advance_green(campaign, milestone_id, &proven).await
    }

    /// `projectRevision()`.
    pub(super) async fn start_revision(&self) -> Result<String, Error> {
        self.call_project_revision().await
    }

    fn bounce_uncharged(
        &self,
        campaign: &CampaignCell,
        message: &str,
        milestone_id: &str,
        detail: Option<(&str, sb_js::json::Value)>,
    ) -> Result<(), Error> {
        self.persist(campaign, false)?;
        let id = campaign.with(|c| c.id.clone());
        match detail {
            Some(detail) => warn(
                message,
                [
                    ("id", id.into()),
                    ("milestone", milestone_id.into()),
                    detail,
                ],
            ),
            None => warn(
                message,
                [("id", id.into()), ("milestone", milestone_id.into())],
            ),
        }
        self.call_submit_current_milestone(campaign, Some(false))
    }

    /// What a sprint that passed the completion gates records of itself.
    fn record_completion(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        output: &JsString,
        commit_note: &JsString,
        scope_decides: bool,
        visual_gate_armed: bool,
    ) -> Result<(), Error> {
        // With the gate deciding, green is the verdict's to write.
        let excerpt = tail(output, 500);
        // THIS RUN'S gap, out of the full output.
        let gap = capability_gap_in(output)?;
        let trimmed = trim_units(commit_note.units());
        let note = (!trimmed.is_empty()).then(|| js(trimmed.to_vec()));
        set(
            campaign,
            milestone_id,
            &["resultExcerpt", "capabilityGap", "commitNote"],
            |m| {
                if !scope_decides {
                    m.status = MilestoneStatus::Green;
                }
                m.evidence.result_excerpt = Some(excerpt);
                m.evidence.capability_gap = gap;
                m.evidence.commit_note = note;
            },
        );
        // Record what the capture scan saw for EVERY green.
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        // `catch { /* evidence capture is best-effort */ }`
        if let Ok(found) = self.fresh_capture_evidence(&milestone) {
            let seen = if found {
                VisualEvidence::Observed
            } else if visual_gate_armed {
                VisualEvidence::NoneGateSpent
            } else {
                VisualEvidence::NoneGateNotDemanded
            };
            set(campaign, milestone_id, &["visualEvidence"], |m| {
                m.evidence.visual_evidence = Some(seen);
            });
        }
        Ok(())
    }

    /// The verdict this attempt's tools left. A failure to read it clears the verdict.
    async fn read_test_verdict(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<(), Error> {
        if let Err(error) = self.test_verdict_of(campaign, milestone_id).await {
            // NOT best-effort: no reading, no verdict.
            set(
                campaign,
                milestone_id,
                &["testVerdict", "testVerdictUnfiltered", "testRunSource"],
                |m| {
                    m.evidence.test_verdict = None;
                    m.evidence.test_verdict_unfiltered = None;
                    m.evidence.test_run_source = None;
                },
            );
            warn(
                "Test evidence unreadable — the sprint's verdict is cleared, not carried over",
                [
                    ("milestone", milestone_id.into()),
                    ("error", head(&error.message().into(), 200).into()),
                ],
            );
        }
        Ok(())
    }

    async fn test_verdict_of(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<(), Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let tip = match milestone
            .evidence
            .task_id
            .as_deref()
            .filter(|t| !t.is_empty())
        {
            Some(task_id) => self.task_manager.find_latest_lineage_task(task_id)?,
            None => None,
        };
        let verdict: Option<TaskTestVerdict> = tip.and_then(|t| t.verification);
        // THE ONLY REAL-ART SOURCE BEING DEAD IS NEWS, told once per campaign.
        if let Some(blind) = verdict
            .as_ref()
            .and_then(|v| v.asset_sourcing_blind.clone())
            .filter(|b| !b.is_empty())
        {
            let held = blind.clone();
            set(campaign, milestone_id, &["assetSourcingBlind"], |m| {
                m.evidence.asset_sourcing_blind = Some(held);
            });
            let already_told = campaign.with(|c| {
                c.milestones
                    .iter()
                    .any(|m| m.evidence.asset_sourcing_blind_told == Some(true))
            });
            if !already_told {
                set(campaign, milestone_id, &["assetSourcingBlindTold"], |m| {
                    m.evidence.asset_sourcing_blind_told = Some(true);
                });
                let line = joined(&[
                    "⚠️ Asset sourcing is BLIND: ".into(),
                    blind,
                    "\nThe purchased library (unity_my_assets_cloud) cannot be reached until you run `strada unity-link` in a terminal — sprints can only fall back to procedural placeholders until then.".into(),
                ]);
                self.tell(campaign, line).await;
            }
        }
        // THE NUNIT FILE OVER THE PROSE; the final sprint is held to the file, and its suite
        // is run by the campaign.
        let final_sprint =
            campaign.with(|c| c.current_milestone >= c.milestones.len() as f64 - 1.0);
        set(campaign, milestone_id, &["suiteRunMissing"], |m| {
            m.evidence.suite_run_missing = None;
        });
        let run: PlaymodeRunEvidence = if final_sprint {
            let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            let suite =
                start(async move { this.measure_delivery_suite(&cell, &mid).await }).await?;
            if let Some(missing) = suite.missing {
                set(campaign, milestone_id, &["suiteRunMissing"], |m| {
                    m.evidence.suite_run_missing = Some(missing);
                });
            }
            suite.run
        } else {
            let Some(milestone) = milestone_of(campaign, milestone_id) else {
                return Ok(());
            };
            self.sprint_record(&milestone)
        };
        record_test_run(campaign, milestone_id, final_sprint, &run, verdict.as_ref());
        Ok(())
    }

    async fn block_uncompiled(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        compile: &CompileVerdict,
        bounces_spent: f64,
    ) -> Result<(), Error> {
        let detail = compile.detail.clone().filter(|d| !d.is_empty());
        if bounces_spent < self.max_milestone_attempts {
            let Some(milestone) = milestone_of(campaign, milestone_id) else {
                return Ok(());
            };
            let bounces = bounces_spent + 1.0;
            let mut prompt = milestone.spec.prompt.units().to_vec();
            if let Some(cut) =
                crate::units::index_of(&prompt, &crate::units::units(COMPILE_MARKER), 0)
            {
                prompt = sl(&prompt, 0, cut).to_vec();
            }
            let text = joined(&[
                js(prompt),
                COMPILE_MARKER.into(),
                "\nTHE PROJECT DOES NOT COMPILE".into(),
                compile.errors.map_or_else(JsString::new, |n| {
                    format!(" — {} error(s)", number_to_string(n)).into()
                }),
                ". Fix that before anything else; a sprint is not green while the tree does not build.".into(),
                detail.map_or_else(JsString::new, |d| {
                    joined(&[" The verifier said: ".into(), d])
                }),
            ]);
            set(
                campaign,
                milestone_id,
                &[
                    "deliveryVerificationBounced",
                    "deliveryVerificationBounces",
                    "prompt",
                ],
                |m| {
                    m.budgets.delivery_verification_bounced = Some(true);
                    m.budgets.delivery_verification_bounces = Some(bounces);
                    m.spec.prompt = text;
                },
            );
            self.persist(campaign, false)?;
            warn(
                "Sprint blocked: the tree does not compile",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                    ("bounce", bounces.into()),
                    (
                        "errors",
                        compile
                            .errors
                            .map_or(sb_js::json::Value::Undefined, Into::into),
                    ),
                ],
            );
            return self.call_submit_current_milestone(campaign, Some(bounces_spent > 0.0));
        }
        let text = joined(&[
            "The tree does not compile".into(),
            compile.errors.map_or_else(JsString::new, |n| {
                format!(" ({} error(s))", number_to_string(n)).into()
            }),
            ": ".into(),
            compile.detail.clone().unwrap_or_default(),
        ]);
        self.call_on_milestone_outcome(
            campaign,
            milestone_id.to_owned(),
            TaskStatus::Failed,
            head(&text, 600),
            true,
        )
        .await
    }

    /// A green sprint that is not the last one: the ladder moves on.
    async fn advance_green(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: &Proven,
    ) -> Result<(), Error> {
        // WHAT THE SCENES HOLD, EVERY SPRINT: disclosure here.
        let snapshot = campaign.with(|c| c.campaign.clone());
        // `catch { /* measured at delivery regardless */ }`
        if let Ok(structure) = self.measure_delivery_structure(&snapshot) {
            set(campaign, milestone_id, &["structureFindings"], |m| {
                m.evidence.structure_findings = Some(structure.lines);
            });
        }
        campaign.with(|c| c.current_milestone += 1.0);
        self.persist(campaign, false)?;
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let entry = crate::units::units("The entry scene ");
        let entry_line = milestone
            .evidence
            .structure_findings
            .unwrap_or_default()
            .into_iter()
            .find(|l| l.units().starts_with(&entry))
            .unwrap_or_default();
        let (next, total) =
            campaign.with(|c| (c.current_milestone + 1.0, c.milestones.len() as f64));
        let line = joined(&[
            "✅ ".into(),
            milestone.spec.title,
            " — green.".into(),
            proven.commit_note.clone(),
            if entry_line.is_empty() {
                JsString::new()
            } else {
                joined(&[" ".into(), entry_line])
            },
            format!(
                " Sprint {}/{} starts now.",
                number_to_string(next),
                number_to_string(total)
            )
            .into(),
        ]);
        self.tell(campaign, line).await;
        // Defer out of the event handler.
        self.resubmit_soon(&campaign.with(|c| c.id.clone()));
        let _ = (info::<0>, shown);
        Ok(())
    }
}

/// `deliveryVerificationBounces ?? (deliveryVerificationBounced ? 1 : 0)`.
pub(super) fn bounces_spent(milestone: &sb_acceptance::campaign::model::CampaignMilestone) -> f64 {
    milestone.budgets.delivery_verification_bounces.unwrap_or(
        if milestone.budgets.delivery_verification_bounced == Some(true) {
            1.0
        } else {
            0.0
        },
    )
}

fn stored_compile(compile: &CompileVerdict) -> StoredCompile {
    StoredCompile {
        ok: compile.ok,
        ran: compile.ran,
        errors: compile.errors,
        detail: compile.detail.clone(),
        refused: compile.refused.clone(),
        receipt: compile.receipt.clone(),
    }
}

/// The milestone's test fields from the run record, else from the verdict the settle carries.
fn record_test_run(
    campaign: &CampaignCell,
    milestone_id: &str,
    final_sprint: bool,
    run: &PlaymodeRunEvidence,
    verdict: Option<&TaskTestVerdict>,
) {
    let failed: Option<Vec<JsString>> = verdict
        .and_then(|v| v.failed_tests.as_ref())
        .map(|names| names.iter().map(|n| n.as_str().into()).collect());
    let omitted = verdict.and_then(|v| v.failed_tests_omitted);
    // THE FINAL SPRINT NEEDS THE RECORD, not prose, and the record must say WHEN it ran.
    if final_sprint && !(run.found && run.total.is_some() && run.stamp_missing != Some(true)) {
        set(
            campaign,
            milestone_id,
            &[
                "testVerdict",
                "testVerdictUnfiltered",
                "testRunSource",
                "testFailures",
                "testFailuresOmitted",
            ],
            |m| {
                m.evidence.test_verdict = None;
                m.evidence.test_verdict_unfiltered = None;
                m.evidence.test_run_source = Some(TestRunSource::Nunit);
                m.evidence.test_failures = failed;
                m.evidence.test_failures_omitted = omitted;
            },
        );
    } else if run.found && run.total.is_some() {
        let green = run.green == Some(true);
        let names = run.failed_names.as_deref().unwrap_or_default();
        let shown_names = if names.is_empty() {
            failed
        } else {
            Some(names.iter().take(5).cloned().collect())
        };
        let omitted = if names.len() > 5 {
            Some(names.len() as f64 - 5.0)
        } else {
            omitted
        };
        set(
            campaign,
            milestone_id,
            &[
                "testVerdict",
                "testVerdictUnfiltered",
                "testFailures",
                "testFailuresOmitted",
                "testRunSource",
            ],
            |m| {
                m.evidence.test_verdict = green.then(|| run.detail.clone()).flatten();
                m.evidence.test_verdict_unfiltered = green.then_some(run.unfiltered).flatten();
                m.evidence.test_failures = shown_names;
                m.evidence.test_failures_omitted = omitted;
                m.evidence.test_run_source = Some(TestRunSource::Nunit);
            },
        );
    } else {
        let green = verdict.is_some_and(|v| v.tests_green == Some(true));
        set(
            campaign,
            milestone_id,
            &[
                "testVerdict",
                "testVerdictUnfiltered",
                "testFailures",
                "testFailuresOmitted",
                "testRunSource",
            ],
            |m| {
                m.evidence.test_verdict = verdict.filter(|_| green).map(|v| v.detail.clone());
                m.evidence.test_verdict_unfiltered =
                    verdict.filter(|_| green).and_then(|v| v.unfiltered);
                // Red names are kept even though the milestone is green.
                m.evidence.test_failures = failed;
                m.evidence.test_failures_omitted = omitted;
                m.evidence.test_run_source = verdict.map(|_| TestRunSource::Prose);
            },
        );
    }
}
