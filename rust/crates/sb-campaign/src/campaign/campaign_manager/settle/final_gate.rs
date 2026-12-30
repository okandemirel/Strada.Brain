//! The final sprint: the player is built, played and put on a device, the document's numbers
//! are checked, and every missing proof is named. What follows the delivery bounce is in
//! [`verdict`](super::verdict).

use std::rc::Rc;

use sb_acceptance::campaign::device_run::{
    DeviceRunEvidence, DeviceStage, Receipted, TicketRequest, TicketRun, Ticketed,
    device_artifacts_of, device_defect_clause, device_proofs, device_stage_answers,
    run_device_stage,
};
use sb_acceptance::campaign::playthrough_scenarios::ScenarioPlaythroughEvidence;
use sb_acceptance::campaign::playthrough_verdict::{describe_playthrough, playthrough_directive};
use sb_acceptance::campaign::producer_evidence::{AskedMedium, EvidenceKind, EvidenceMedium};
use sb_acceptance::campaign::requirement_identity::requirement_texts;
use sb_acceptance::campaign::scope_settle::ScopeDeliveryProofs;
use sb_acceptance::campaign::types::PlayerBuildEvidence;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::{number_to_string, round};
use sb_rt::start;

use super::super::delivery::Claims;
use super::super::delivery::ticket::{TicketBinding, TicketFailure};
use super::super::manager::{info, warn};
use super::super::project_repo::attempt_run_id;
use super::super::transition::joined;
use super::super::{CampaignCell, CampaignManager};
use super::classify::proofs_span_two_revisions;
use super::common::{head, milestone_of, set};
use super::completion::Proven;
use crate::Error;
use crate::campaign::delivery_failure_kinds::{DeliveryFailureFlags, delivery_failure_kinds};
use crate::campaign::phone_build::{phone_build_clause, phone_build_proofs};
use crate::units::{self, js, sl};

/// What the proofs of the final sprint came to.
pub(super) struct Proofs {
    pub missing: Vec<JsString>,
    /// Some proof the delivery needs does not stand.
    pub proof_missing: bool,
    pub build: PlayerBuildEvidence,
    pub player: Option<ScenarioPlaythroughEvidence>,
    pub player_broken: bool,
    pub devices: Option<Vec<DeviceRunEvidence>>,
    pub claims: Claims,
    pub build_broken: bool,
    pub tree_moved_mid_gate: bool,
}

/// `text.slice(0, n)` of a sentence.
pub(super) fn cut(text: JsString, n: usize) -> JsString {
    head(&text, n)
}

pub(super) fn or_reason(first: JsString, then: Option<&JsString>) -> JsString {
    if !first.is_empty() {
        return first;
    }
    then.filter(|d| !d.is_empty())
        .cloned()
        .unwrap_or_else(|| "no reason recorded".into())
}

pub(super) fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out: Vec<u16> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.extend(separator.encode_utf16());
        }
        out.extend_from_slice(part.units());
    }
    js(out)
}

pub(super) fn errors_note(errors: Option<f64>, open: &str, close: &str) -> JsString {
    errors.map_or_else(JsString::new, |n| {
        format!("{open}{}{close}", number_to_string(n)).into()
    })
}

impl CampaignManager {
    pub(super) async fn deliver_final(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: Proven,
        bounces_spent: f64,
        scope_decides: bool,
    ) -> Result<(), Error> {
        let proofs = self
            .measure_delivery(campaign, milestone_id, &proven, scope_decides)
            .await?;
        if proofs.proof_missing && bounces_spent < self.max_milestone_attempts {
            return self.bounce_delivery(campaign, milestone_id, &proven, &proofs, bounces_spent);
        }
        self.judge_delivery(
            campaign,
            milestone_id,
            proven,
            proofs,
            bounces_spent,
            scope_decides,
        )
        .await
    }

    async fn measure_delivery(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: &Proven,
        scope_decides: bool,
    ) -> Result<Proofs, Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Err(Error::new("the settled milestone left the ladder"));
        };
        // THE ARTIFACT, built by the campaign itself once the other proofs stand.
        let tests_unproven = milestone
            .evidence
            .test_verdict
            .as_ref()
            .is_none_or(|v| v.is_empty())
            || milestone.evidence.test_verdict_unfiltered != Some(true);
        let earlier_proofs_missing = tests_unproven
            || proven.compile_broken
            || proven.compile_not_run
            || proven.playthrough_missing;
        let build = if earlier_proofs_missing {
            PlayerBuildEvidence {
                ran: false,
                detail: Some(
                    "not attempted: earlier delivery proofs are missing (suite, compile or play-through)"
                        .into(),
                ),
                ..PlayerBuildEvidence::default()
            }
        } else {
            let (this, cell) = (self.rc(), campaign.clone());
            start(async move { this.measure_build(Some(&cell)).await }).await?
        };
        let stored = build.clone();
        set(campaign, milestone_id, &["buildVerdict"], |m| {
            m.evidence.build_verdict = Some(stored);
        });
        let built = build.ran && build.ok == Some(true);
        let build_broken = build.ran && build.ok != Some(true);
        let build_not_run = !earlier_proofs_missing && !build.ran;
        // THE PLAYER, PLAYED.
        let player = if built {
            let (this, cell, mid, asked) = (
                self.rc(),
                campaign.clone(),
                milestone_id.to_owned(),
                build.clone(),
            );
            let measured =
                start(async move { this.measure_player_run(Some(&cell), &mid, &asked).await })
                    .await?;
            let mut verdict = measured.verdict;
            verdict.evidence.unrunnable_here = measured.unrunnable_here;
            verdict.evidence.missing_runner = measured.missing_runner;
            let stored = verdict.evidence.clone();
            set(campaign, milestone_id, &["playerPlaythrough"], |m| {
                m.evidence.player_playthrough = Some(stored);
            });
            Some(verdict)
        } else {
            None
        };
        // …AND ON A DEVICE, when the design is for one.
        let devices = match self.device_installer.clone() {
            Some(installer) => {
                let gdd = self.call_gdd_text_of(Some(campaign))?;
                let stage = DeviceStage {
                    project_root: self.project_root.clone(),
                    installer,
                    artifacts: device_artifacts_of(gdd.as_ref(), Some(&build))?,
                    ticketed: self.device_tickets(campaign, milestone_id),
                };
                let runs = start(run_device_stage(stage)).await?;
                let stored = runs.clone();
                set(campaign, milestone_id, &["deviceRuns"], |m| {
                    m.evidence.device_runs = Some(stored);
                });
                Some(runs)
            }
            None => None,
        };
        let mut device_failures = phone_build_proofs(Some(&build));
        device_failures.extend(device_proofs(devices.as_deref()));
        let player_broken = player
            .as_ref()
            .is_some_and(|p| p.found && p.ok != Some(true));
        // An artifact in hand that was never played to a verdict is a missing proof too.
        let player_unrunnable_here = player.as_ref().and_then(|p| p.unrunnable_here.clone());
        let player_missing = built
            && player
                .as_ref()
                .is_none_or(|p| !p.found && player_unrunnable_here.is_none());
        // THE GDD'S OWN NUMBERS.
        let claims = self.measure_gdd_claims(
            campaign,
            Some(&proven.playthrough.evidence),
            player.as_ref().map(|p| &p.evidence),
            Some(&build),
        )?;
        // …AND FOR EVERY OTHER TARGET THAT RAN.
        let by_target = milestone_of(campaign, milestone_id)
            .and_then(|m| m.evidence.player_runs_by_target)
            .unwrap_or_default();
        let mut per_target_claims: Vec<JsString> = Vec::new();
        for run in by_target.iter().skip(1) {
            let Some(evidence) = run.evidence.as_ref() else {
                continue;
            };
            // …and against ITS artifact's coverage, not the primary's.
            let mut theirs = build.clone();
            theirs.target = run.target.clone().or(theirs.target);
            if let Some(path) = run.artifact_path.clone() {
                theirs.artifact_path = Some(path);
            }
            let judged = self.measure_gdd_claims(
                campaign,
                Some(&proven.playthrough.evidence),
                Some(evidence),
                Some(&theirs),
            )?;
            if let Some(refusal) = judged.refusal {
                per_target_claims.push(joined(&[
                    "in the built player for ".into(),
                    run.target
                        .clone()
                        .unwrap_or_else(|| "a second target".into()),
                    ": ".into(),
                    refusal,
                ]));
            }
        }
        let lines = claims.lines.clone();
        set(campaign, milestone_id, &["gddClaims"], |m| {
            m.evidence.gdd_claims = Some(lines);
        });
        let claims_broken = claims.refusal.as_ref().is_some_and(|r| !r.is_empty());
        // THE TREE MOVED WHILE ITS PROOFS WERE BEING READ.
        let revision_after = self.start_revision().await?;
        let tree_moved_mid_gate =
            proofs_span_two_revisions(&proven.revision_before, &revision_after);
        if tree_moved_mid_gate {
            warn(
                "Delivery proofs span two revisions — re-measuring instead of delivering",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                    ("before", short(&proven.revision_before).into()),
                    ("after", short(&revision_after).into()),
                ],
            );
        }
        // THE DOCUMENT THE PROOFS ARE ABOUT.
        let gdd_drift = self.gdd_drift_of(campaign)?;
        let proof_missing = earlier_proofs_missing
            || build_broken
            || build_not_run
            || player_broken
            || player_missing
            || claims_broken
            || tree_moved_mid_gate
            || gdd_drift.is_some()
            || !device_failures.is_empty();
        // What is missing, in words.
        let mut missing: Vec<JsString> = Vec::new();
        let scope_proofs: Option<ScopeDeliveryProofs> = if scope_decides {
            Some(self.scope_delivery_proofs_of(campaign, proven.scope.as_ref()))
        } else {
            None
        };
        if tree_moved_mid_gate {
            missing.push(tree_moved(&proven.revision_before, &revision_after));
        }
        if let Some(drift) = gdd_drift {
            missing.push(drift.as_str().into());
        }
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Err(Error::new("the settled milestone left the ladder"));
        };
        let observed = milestone
            .evidence
            .test_verdict
            .as_ref()
            .is_some_and(|v| !v.is_empty());
        if !observed {
            missing.push(
                milestone
                    .evidence
                    .suite_run_missing
                    .as_ref()
                    .map_or_else(|| "no test run was observed".into(), |m| head(m, 220)),
            );
        } else if milestone.evidence.test_verdict_unfiltered != Some(true) {
            missing.push("the only green test run was FILTERED (a subset the sprint chose)".into());
        }
        if proven.compile_broken {
            missing.push(joined(&[
                "the project does not compile".into(),
                errors_note(proven.compile.errors, " (", " error(s))"),
            ]));
        }
        if proven.compile_not_run {
            missing.push(cut(
                joined(&[
                    "the compile check did not run: ".into(),
                    proven
                        .compile
                        .detail
                        .clone()
                        .unwrap_or_else(|| "no reason recorded".into()),
                ]),
                220,
            ));
        }
        if proven.playthrough_missing {
            missing.push(head(&describe_playthrough(Some(&proven.playthrough)), 220));
        }
        if build_broken {
            let reasons = build.reasons.as_deref().unwrap_or_default();
            let first = join(&reasons[..reasons.len().min(2)], "; ");
            missing.push(cut(
                joined(&[
                    "the player build failed: ".into(),
                    or_reason(first, build.detail.as_ref()),
                ]),
                220,
            ));
        }
        if build_not_run {
            missing.push(cut(
                joined(&[
                    "the player build did not run: ".into(),
                    build
                        .detail
                        .clone()
                        .unwrap_or_else(|| "no reason recorded".into()),
                ]),
                220,
            ));
        }
        if player_missing {
            let runner = player
                .as_ref()
                .and_then(|p| p.missing_runner.clone())
                .filter(|r| !r.is_empty());
            missing.push(match runner {
                Some(runner) => joined(&["the built player was never played: ".into(), runner]),
                None => "the built player was never played to a verdict (unity_run_player left no verdict)".into(),
            });
        }
        if let Some(why) = player_unrunnable_here {
            let mut claims_so_far = milestone.evidence.gdd_claims.clone().unwrap_or_default();
            claims_so_far.push(joined(&[
                "NOT MEASURED: the built artifact cannot be run on this machine — ".into(),
                why.clone(),
            ]));
            set(campaign, milestone_id, &["gddClaims"], |m| {
                m.evidence.gdd_claims = Some(claims_so_far);
            });
            // A GAME NOBODY HAS RUN IS NOT PROVEN. An .apk or an Xcode export is run by
            // the device stage, which answers for it.
            let subject = build.target.as_ref().or(build.artifact_path.as_ref());
            let subject = subject.map(JsString::to_string_lossy);
            if !device_stage_answers(devices.as_deref(), subject.as_deref())? {
                missing.push(joined(&[
                    "the built player was never run on a machine that can run it: ".into(),
                    head(&why, 160),
                ]));
            }
        }
        if player_broken && let Some(player) = player.as_ref() {
            missing.push(cut(
                joined(&[
                    "inside the built player: ".into(),
                    describe_playthrough(Some(player)),
                ]),
                220,
            ));
        }
        // EVERY REQUIRED TARGET, not just the first.
        let by_target = milestone
            .evidence
            .player_runs_by_target
            .clone()
            .unwrap_or_default();
        let cannot = units::units("cannot run here");
        for run in by_target.iter().skip(1) {
            let cannot_run = run.detail.units().starts_with(&cannot);
            let target = run.target.as_ref().map(JsString::to_string_lossy);
            if run.ok
                || (cannot_run && device_stage_answers(devices.as_deref(), target.as_deref())?)
            {
                continue;
            }
            let name = run
                .target
                .clone()
                .unwrap_or_else(|| "a second target".into());
            missing.push(if cannot_run {
                joined(&[
                    "the built player for ".into(),
                    name,
                    " was never run on a machine that can run it: ".into(),
                    js(sl(run.detail.units(), 17, 160.min(run.detail.units().len())).to_vec()),
                ])
            } else {
                cut(
                    joined(&[
                        "inside the built player for ".into(),
                        name,
                        ": ".into(),
                        run.detail.clone(),
                    ]),
                    220,
                )
            });
        }
        // A PLATFORM the document asked for and nobody built is missing work too.
        missing.extend(device_failures);
        let unbuilt = build.unbuilt_targets.clone().unwrap_or_default();
        if !unbuilt.is_empty() {
            missing.push(joined(&[
                "the GDD asks for ".into(),
                join(&unbuilt, ", "),
                " and no build of ".into(),
                if unbuilt.len() == 1 { "it" } else { "them" }.into(),
                " exists".into(),
            ]));
        }
        // A requirement the audit NAMED and no sprint has run yet is missing work.
        let queued =
            campaign.with(|c| c.delivery.pending_coverage_gaps.clone().unwrap_or_default());
        if !queued.is_empty() {
            let named = requirement_texts(&queued[..queued.len().min(2)])?;
            missing.push(cut(
                joined(&[
                    format!(
                        "{} GDD requirement(s) the audit named have no sprint yet: ",
                        number_to_string(queued.len() as f64)
                    )
                    .into(),
                    join(&named, "; "),
                ]),
                220,
            ));
        }
        // …and an UNREADABLE queue is an unknown number of them.
        if campaign.with(|c| c.delivery.coverage_queue_unreadable) == Some(true) {
            missing.push(
                "the persisted GDD requirement queue could not be read — the requirements a previous round found are unknown until a fresh audit re-establishes them"
                    .into(),
            );
        }
        // THE SCOPE GATE'S OWN PROOFS (on).
        if let Some(scope) = scope_proofs.as_ref() {
            missing.extend(scope.proofs.iter().cloned());
        }
        if let Some(refusal) = claims.refusal.as_ref().filter(|r| !r.is_empty()) {
            missing.push(head(refusal, 220));
        }
        for per_target in &per_target_claims {
            missing.push(head(per_target, 220));
        }
        let held = missing.clone();
        set(campaign, milestone_id, &["deliveryProofsMissing"], |m| {
            m.evidence.delivery_proofs_missing = Some(held);
        });
        // …and the IDENTITY of this round's failure, computed from the gate outcomes.
        let played = &proven.playthrough;
        let refused = played.found && played.ok != Some(true);
        let queued_gaps = campaign.with(|c| {
            c.delivery
                .pending_coverage_gaps
                .as_ref()
                .is_some_and(|q| !q.is_empty())
        });
        let kinds = delivery_failure_kinds(DeliveryFailureFlags {
            tests_not_run: !observed,
            tests_filtered: observed && milestone.evidence.test_verdict_unfiltered != Some(true),
            compile_broken: proven.compile_broken,
            compile_not_run: proven.compile_not_run,
            playthrough_missing: proven.playthrough_missing,
            // STALE IS A REASON, NOT A SECOND OBLIGATION.
            playthrough_refused: refused,
            playthrough_undriveable: played.missing.as_ref().is_some_and(|m| !m.is_empty()),
            playthrough_no_actions: refused && played.actions.unwrap_or(0.0) == 0.0,
            playthrough_no_frames: refused
                && played.frames.as_ref().map_or(0.0, |f| f.count) == 0.0,
            build_broken: build_broken || !phone_build_proofs(Some(&build)).is_empty(),
            build_not_run,
            player_missing,
            player_broken,
            claims_broken,
            structure_refused: milestone.evidence.structure_refused == Some(true),
            queued_gaps,
            device_broken: !device_proofs(devices.as_deref()).is_empty(),
            target_unbuilt: !unbuilt.is_empty(),
            scope_rows_failing: scope_proofs.as_ref().is_some_and(|s| s.rows_failing),
            scope_checks_faulted: scope_proofs.as_ref().is_some_and(|s| s.checks_faulted),
            scope_unmeasured: scope_proofs.as_ref().is_some_and(|s| s.unmeasured),
        });
        set(campaign, milestone_id, &["deliveryFailureKinds"], |m| {
            m.evidence.delivery_failure_kinds =
                Some(kinds.iter().map(|k| (*k).to_owned()).collect());
        });
        Ok(Proofs {
            missing,
            proof_missing,
            build,
            player,
            player_broken,
            devices,
            claims,
            build_broken,
            tree_moved_mid_gate,
        })
    }

    /// The coordinator's tickets for what is installed on a device.
    fn device_tickets(&self, campaign: &CampaignCell, milestone_id: &str) -> Ticketed {
        let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
        Rc::new(move |request: TicketRequest, run: TicketRun, on_decision| {
            let (this, cell, mid) = (this.clone(), cell.clone(), mid.clone());
            let binding = match request {
                TicketRequest::Install(install) => {
                    let mut binding =
                        TicketBinding::new(install.kind, AskedMedium::AnyOf(install.medium));
                    binding.target = Some(install.target.as_str().to_owned());
                    binding.artifact_path = Some(install.artifact_path);
                    binding.process_owned = Some(install.process_owned);
                    binding.artifact_built_in_place = install.artifact_built_in_place;
                    binding
                }
                TicketRequest::SimulatorBuild => {
                    let mut binding = TicketBinding::new(
                        EvidenceKind::PlayerBuild,
                        AskedMedium::One(EvidenceMedium::Builder),
                    );
                    binding.target = Some("ios".to_owned());
                    binding
                }
            };
            start(async move {
                this.under_ticket(
                    Some(&cell),
                    Some(&mid),
                    binding,
                    move |run_id| {
                        let task = run(run_id);
                        async move {
                            match task.await {
                                Ok(Receipted { value, receipt }) => Ok((value, receipt)),
                                Err(error) => Err(TicketFailure::from(Error::App(error))),
                            }
                        }
                    },
                    move |decision| on_decision(decision.clone()),
                )
                .await
                .map_err(Error::into_app)
            })
        })
    }

    /// DELIVERY GATE: one free bounce, then charged ones, then the ladder proceeds so an
    /// honest report can still be delivered.
    fn bounce_delivery(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: &Proven,
        proofs: &Proofs,
        bounces_spent: f64,
    ) -> Result<(), Error> {
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        set(
            campaign,
            milestone_id,
            &["deliveryVerificationBounced", "deliveryVerificationBounces"],
            |m| {
                m.budgets.delivery_verification_bounced = Some(true);
                m.budgets.delivery_verification_bounces = Some(bounces_spent + 1.0);
            },
        );
        let observed = milestone
            .evidence
            .test_verdict
            .as_ref()
            .is_some_and(|v| !v.is_empty());
        let unfiltered = milestone.evidence.test_verdict_unfiltered == Some(true);
        let observed_but_filtered = observed && !unfiltered;
        let suite_proof_missing = !observed || !unfiltered || proven.compile_broken;
        let claims_refusal = proofs.claims.refusal.clone().filter(|r| !r.is_empty());
        let claims_broken = claims_refusal.is_some();
        let playthrough_clause = if proven.playthrough_missing {
            joined(&[
                "\n".into(),
                playthrough_directive(Some(&proven.playthrough)),
            ])
        } else {
            JsString::new()
        };
        let claims_clause =
            claims_refusal.map_or_else(JsString::new, |r| joined(&["\n".into(), r]));
        let build_clause = if proofs.build_broken {
            let reasons = proofs.build.reasons.as_deref().unwrap_or_default();
            let named = or_reason(
                join(&reasons[..reasons.len().min(4)], "; "),
                proofs.build.detail.as_ref(),
            );
            joined(&[
                "\nPLAYER BUILD FAILED: the campaign built the player from the project root and it did not produce a runnable artifact — ".into(),
                named,
                ". Run unity_build_player yourself, fix what it names, and run it again until it reports the artifact's path and size; a delivery is a runnable artifact.".into(),
            ])
        } else {
            JsString::new()
        };
        let player_clause = match proofs.player.as_ref() {
            Some(player) if proofs.player_broken => joined(&[
                "\nPLAYER PLAY-THROUGH FAILED: the campaign built the player and played it (unity_run_player); ".into(),
                describe_playthrough(Some(player)),
                ". Fix what it names and run unity_run_player yourself until its verdict is ok.".into(),
            ]),
            _ => JsString::new(),
        };
        let playthrough_missing = proven.playthrough_missing;
        let suite_clause = if !suite_proof_missing
            && !playthrough_missing
            && !claims_broken
            && proofs.build_broken
        {
            "the suite is green, the game was played and the GDD's numbers hold, but the PLAYER DOES NOT BUILD. "
        } else if !suite_proof_missing && !playthrough_missing && claims_broken {
            "the suite is green, the project compiles and the game was played, but the GDD's own numbers are NOT met. "
        } else if !suite_proof_missing {
            "the suite is green and the project compiles, but the game was not shown to be PLAYABLE. "
        } else if proven.compile_broken && observed && unfiltered {
            "the suite's green run means nothing while the project does not compile. "
        } else if observed_but_filtered {
            "the only green test run observed was FILTERED — a subset you chose. "
        } else {
            "no test run was observed in the last attempt. "
        };
        // The id that binds a record to THIS attempt is the one of the milestone as it
        // stands now.
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let directive = joined(&[
            "\n\nDELIVERY VERIFICATION REQUIRED: this is the final sprint, and ".into(),
            suite_clause.into(),
            "Run the FULL PlayMode suite UNFILTERED against the assembled scene, capture a frame of \
the running game, and report the suite's actual pass/fail counts. Delivery is not declared on a sprint \
whose whole suite was never seen to pass.\n\
Before delivery the campaign runs the whole suite ITSELF: your run is how you find what fails, and a \
record you leave behind is not the proof.\n\
DO NOT AUDIT. An inventory of modules, prefabs, scenes or tests is not work and will be \
rejected: run the tools, change the code, and let the suite's own output be your report.\n"
                .into(),
            format!("RUN ID for this attempt: {}", attempt_run_id(&milestone)).into(),
            " — pass it to the verification tools (runId) so the records they write name the attempt that asked for them."
                .into(),
            playthrough_clause,
            claims_clause,
            build_clause,
            player_clause,
            device_defect_clause(proofs.devices.as_deref()),
            phone_build_clause(Some(&proofs.build)),
        ]);
        // SAY EVERYTHING THAT IS WRONG. `structureNow` feeds the log only.
        let snapshot = campaign.with(|c| c.campaign.clone());
        let structure = self.measure_delivery_structure(&snapshot)?;
        // Lead with the compiler when the compiler is the problem.
        let refused = proven.compile.refused.as_ref();
        let compile_first = match refused {
            Some(refused) if proven.compile_broken => joined(&[
                "THE COMPILE PROOF WAS REFUSED: ".into(),
                refused.clone(),
                ". Re-run the compile check so its receipt is admitted; the tree is not judged broken by this.\n\n".into(),
            ]),
            _ if proven.compile_broken => joined(&[
                "THE PROJECT DOES NOT COMPILE".into(),
                errors_note(proven.compile.errors, " — ", " error(s)"),
                ". Fix that before anything else; no test run means anything until it builds.".into(),
                proven
                    .compile
                    .detail
                    .clone()
                    .filter(|d| !d.is_empty())
                    .map_or_else(JsString::new, |d| {
                        joined(&[" The verifier said: ".into(), d])
                    }),
                "\n\n".into(),
            ]),
            _ => JsString::new(),
        };
        let combined = joined(&[compile_first, directive]);
        let refusal = structure.refusal.as_deref().filter(|r| !r.is_empty());
        let id = campaign.with(|c| c.id.clone());
        if let Some(refusal) = refusal {
            info(
                "Delivery gate bounce — structural refusal carried by <<MEASURED NOW>>, not repeated in the gate",
                [
                    ("id", id.clone().into()),
                    ("milestone", milestone_id.into()),
                    ("refusal", head(&refusal.into(), 200).into()),
                ],
            );
        }
        // The CURRENT reason, not the first one.
        let marker = "\n\n[DELIVERY GATE — latest measurement]";
        let prompt = milestone.spec.prompt.units().to_vec();
        let cut_at = [marker, "\n\nDELIVERY VERIFICATION REQUIRED"]
            .iter()
            .filter_map(|needle| units::index_of(&prompt, &units::units(needle), 0))
            .min();
        let kept = match cut_at {
            Some(at) => js(sl(&prompt, 0, at).to_vec()),
            None => milestone.spec.prompt.clone(),
        };
        let prompt = joined(&[kept, marker.into(), "\n".into(), combined]);
        set(campaign, milestone_id, &["prompt"], |m| {
            m.spec.prompt = prompt
        });
        self.persist(campaign, false)?;
        let cause = if proven.compile_broken {
            "does not compile"
        } else if observed_but_filtered {
            "filtered test run"
        } else if !observed {
            "no test verdict"
        } else {
            "no ok play-through"
        };
        warn(
            "Delivery blocked: the final milestone lacks its proof",
            [
                ("id", id.into()),
                ("milestone", milestone_id.into()),
                ("bounce", (bounces_spent + 1.0).into()),
                ("cause", cause.into()),
                (
                    "playthrough",
                    head(&describe_playthrough(Some(&proven.playthrough)), 200).into(),
                ),
                (
                    "structuralRefusal",
                    Value::Bool(structure.refusal.is_some()),
                ),
            ],
        );
        // The FIRST bounce is free; a repeat is charged.
        self.call_submit_current_milestone(campaign, Some(bounces_spent > 0.0))?;
        let _ = round;
        Ok(())
    }
}

/// The first eight units of a revision.
pub(super) fn short(revision: &str) -> String {
    head(&revision.into(), 8).to_string_lossy()
}

pub(super) fn tree_moved(before: &str, after: &str) -> JsString {
    format!(
        "the project changed while its proofs were being read ({} → {}), so they do not all describe one revision of the game",
        short(before),
        short(after)
    )
    .into()
}
