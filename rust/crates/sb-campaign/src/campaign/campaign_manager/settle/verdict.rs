//! What the final sprint's proofs decide: the structural, scene and look gates, the coverage
//! work still open, and then delivery, another round, or a stop.

use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus};
use sb_acceptance::campaign::requirement_identity::requirement_texts;
use sb_acceptance::campaign::scene_hygiene::{DefaultSceneHygieneIo, assess_scene_hygiene};
use sb_acceptance::campaign::visual_conformance::{
    AcceptanceOptions, VisualCheckStatus, VisualNotMeasuredReason, extract_look_description,
    judge_visual_conformance, render_visual_acceptance, select_gameplay_frame, visual_acceptance,
    visual_acceptance_not_run,
};
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_js::number::{number_to_string, round};
use sb_js::{JsString, trim_units};
use sb_rt::{date_now, start};

use super::super::coverage::unscheduled_gaps;
use super::super::gdd_repository::read_gdd_file;
use super::super::ledger_sync::reconcile_capability_gaps;
use super::super::manager::{info, warn};
use super::super::retry_policy::{capability_gap_work, with_repair_budget};
use super::super::transition::joined;
use super::super::{CampaignCell, CampaignManager};
use super::classify::{
    MAX_DELIVERY_REVIVES, MAX_DELIVERY_ROUNDS_TOTAL, MAX_UNMEASURABLE_REVIVES,
    has_unmeasurable_proof, proof_signature, proofs_span_two_revisions,
};
use super::common::{head, milestone_of, set};
use super::completion::Proven;
use super::final_gate::{Proofs, errors_note, join, short, tree_moved};
use crate::Error;
use crate::campaign::delivery_failure_kinds::STRUCTURED_SIGNATURE_PREFIX;
use crate::units::{self, js, sl};

const DEVAM: &str = "kampanya devam";

/// The larger `N` of the `mcovN` sprints on the ladder, plus one.
pub(super) fn next_gap_round(ids: &[String]) -> f64 {
    let mut max = 0.0_f64;
    for id in ids {
        let Some(rest) = id.strip_prefix("mcov") else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            max = max.max(sb_js::number::to_number(&digits));
        }
    }
    max + 1.0
}

impl CampaignManager {
    pub(super) async fn judge_delivery(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: Proven,
        mut proofs: Proofs,
        bounces_spent: f64,
        scope_decides: bool,
    ) -> Result<(), Error> {
        if self.refuse_structure(campaign, milestone_id, bounces_spent)? {
            return Ok(());
        }
        if self.refuse_scenes(campaign, milestone_id)? {
            return Ok(());
        }
        if self
            .judge_look(campaign, milestone_id, bounces_spent)
            .await?
        {
            return Ok(());
        }
        // A GAP IS WORK, NOT A VERDICT. Coverage gate: "done" is measured against the GDD.
        let reconciled = campaign.with(|c| reconcile_capability_gaps(&mut c.milestones))?;
        if !reconciled.is_empty() {
            info(
                "Capability gaps closed by their repair sprints",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("closed", strings(&reconciled)),
                ],
            );
        }
        let candidates = campaign.with(|c| {
            let gaps: Vec<JsString> = c
                .milestones
                .iter()
                .filter_map(|m| m.evidence.capability_gap.as_ref())
                .map(capability_gap_work)
                .collect();
            unscheduled_gaps(&gaps, &c.milestones, true)
        })?;
        // A REQUIREMENT HAS A REPAIR BUDGET.
        let budget = campaign.with(|c| with_repair_budget(&candidates, &c.milestones))?;
        if !budget.spent.is_empty() {
            warn(
                "A capability requirement has spent its repair budget — reporting it instead",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("requirements", strings(&budget.spent)),
                ],
            );
        }
        let remediation = {
            let (this, cell) = (self.rc(), campaign.clone());
            start(async move { this.build_coverage_remediation(&cell).await }).await?
        };
        // AN AUDIT THAT COULD NOT RUN is not an audit that passed.
        let note = campaign.with(|c| c.delivery.coverage_audit_note.clone());
        if let Some(note) = note.filter(|n| {
            n.units()
                .starts_with(&units::units("coverage audit could not run"))
        }) {
            let why = js(sl(note.units(), 29, 200.min(note.units().len())).to_vec());
            let proof = joined(&["the GDD coverage audit did not run: ".into(), why]);
            add_proof(campaign, milestone_id, &mut proofs, proof);
        }
        let ids: Vec<String> =
            campaign.with(|c| c.milestones.iter().map(|m| m.spec.id.clone()).collect());
        let gap_round = next_gap_round(&ids);
        let mut scheduled = remediation.unwrap_or_default();
        let base = scheduled.len();
        for (i, item) in budget.schedulable.iter().take(2).enumerate() {
            let snapshot = campaign.with(|c| c.campaign.clone());
            scheduled.push(self.gap_sprint(&snapshot, gap_round, base + i, item)?);
        }
        if !scheduled.is_empty() {
            return self
                .schedule_remediation(campaign, milestone_id, &proven, scheduled, scope_decides)
                .await;
        }
        self.decide_delivery(
            campaign,
            milestone_id,
            proven,
            proofs,
            budget.spent,
            scope_decides,
        )
        .await
    }

    /// STRUCTURAL DELIVERY GATE: what the delivered scenes contain. True when it bounced.
    fn refuse_structure(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        bounces_spent: f64,
    ) -> Result<bool, Error> {
        let snapshot = campaign.with(|c| c.campaign.clone());
        let structure = self.measure_delivery_structure(&snapshot)?;
        let lines = structure.lines.clone();
        let refused = structure.refusal.is_some();
        // The flag follows the CURRENT measurement.
        set(
            campaign,
            milestone_id,
            &["structureFindings", "structureRefused"],
            |m| {
                m.evidence.structure_findings = Some(lines);
                m.evidence.structure_refused = Some(refused);
            },
        );
        let refusal = structure.refusal.as_deref().filter(|r| !r.is_empty());
        if let Some(refusal) = refusal
            && bounces_spent < self.max_milestone_attempts
        {
            let Some(milestone) = milestone_of(campaign, milestone_id) else {
                return Ok(true);
            };
            let marker = "\n\nDELIVERY REFUSED — THE GAME IS NOT BUILT AS THE GDD SPECIFIES:";
            // Carry the LATEST measurement, not a stack of stale ones.
            let prompt = cut_at(&milestone.spec.prompt, marker);
            let prompt = joined(&[
                prompt,
                marker.into(),
                " ".into(),
                refusal.into(),
                "\nFix the game, not the report: place the project's own prefabs in the scenes the build ships, bind \
real materials/meshes/sprites to their renderers instead of engine primitives, and re-verify with a \
captured frame of the entry scene. Then report what the scenes contain.\n\
DO NOT AUDIT: counting what exists is not the task — binding it into the shipped scenes is."
                    .into(),
            ]);
            set(
                campaign,
                milestone_id,
                &[
                    "deliveryVerificationBounced",
                    "deliveryVerificationBounces",
                    "structureRefused",
                    "prompt",
                ],
                |m| {
                    m.budgets.delivery_verification_bounced = Some(true);
                    m.budgets.delivery_verification_bounces = Some(bounces_spent + 1.0);
                    m.evidence.structure_refused = Some(true);
                    m.spec.prompt = prompt;
                },
            );
            self.persist(campaign, false)?;
            warn(
                "Delivery blocked: the shipped scenes are not built as specified",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                    ("bounce", (bounces_spent + 1.0).into()),
                    ("refusal", head(&refusal.into(), 300).into()),
                ],
            );
            self.call_submit_current_milestone(campaign, Some(bounces_spent > 0.0))?;
            return Ok(true);
        }
        if let Some(refusal) = refusal {
            // Budget spent: the delivery proceeds, but it must NOT read like one that passed.
            let mut findings: Vec<JsString> =
                vec![format!("REFUSAL STANDS, bounce budget spent: {refusal}").into()];
            findings.extend(structure.lines.iter().cloned());
            set(
                campaign,
                milestone_id,
                &["structureRefused", "structureFindings"],
                |m| {
                    m.evidence.structure_refused = Some(true);
                    m.evidence.structure_findings = Some(findings);
                },
            );
        }
        Ok(false)
    }

    /// SCENE HYGIENE GATE: a delivery nobody can open. True when it bounced.
    fn refuse_scenes(&self, campaign: &CampaignCell, milestone_id: &str) -> Result<bool, Error> {
        let hygiene = assess_scene_hygiene(&self.project_root, &DefaultSceneHygieneIo)?;
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(true);
        };
        let spent = milestone.budgets.scene_hygiene_bounces.unwrap_or(0.0);
        if let Some(refusal) = hygiene.refusal.as_ref()
            && spent < self.max_milestone_attempts
        {
            let directive: JsString = format!(
                "\n\nNO ENTRY SCENE: {}. A delivery nobody can open is not a delivery. Put the obvious entry scene FIRST in Build Settings — the scene that runs the game — with every verification/scaffolding scene deleted or disabled, and name that scene in your final report.",
                refusal.detail
            )
            .into();
            let add = units::index_of(
                milestone.spec.prompt.units(),
                &units::units("NO ENTRY SCENE"),
                0,
            )
            .is_none();
            let keys: &[&str] = if add {
                &["sceneHygieneBounces", "prompt"]
            } else {
                &["sceneHygieneBounces"]
            };
            set(campaign, milestone_id, keys, |m| {
                m.budgets.scene_hygiene_bounces = Some(spent + 1.0);
                if add {
                    m.spec.prompt.push(&directive);
                }
            });
            self.persist(campaign, false)?;
            warn(
                "Delivery blocked: the build has no scene a person can open",
                [
                    ("id", campaign.with(|c| c.id.clone()).into()),
                    ("milestone", milestone_id.into()),
                    ("refusal", refusal.kind.as_str().into()),
                    ("bounce", (spent + 1.0).into()),
                ],
            );
            // The first bounce is free, repeats are charged.
            self.call_submit_current_milestone(campaign, Some(spent > 0.0))?;
            return Ok(true);
        }
        // A gate that ran out of bounces must not read like one that passed.
        let unresolved = hygiene.refusal.map(|r| JsString::from(r.detail.as_str()));
        set(campaign, milestone_id, &["sceneHygieneUnresolved"], |m| {
            m.evidence.scene_hygiene_unresolved = unresolved;
        });
        Ok(false)
    }

    /// DOES IT LOOK LIKE THE GDD? One bounce on an explicit "no". True when it bounced.
    async fn judge_look(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        bounces_spent: f64,
    ) -> Result<bool, Error> {
        match self
            .try_judge_look(campaign, milestone_id, bounces_spent)
            .await
        {
            Ok(bounced) => Ok(bounced),
            Err(error) => {
                // A check that threw measured nothing. Named as such, with its cause.
                let verdict = visual_acceptance_not_run(
                    joined(&[
                        "the look check itself failed (".into(),
                        error.message().into(),
                        ")".into(),
                    ]),
                    Some(VisualNotMeasuredReason::CheckThrew),
                );
                let rendered = render_visual_acceptance(Some(&verdict));
                set(
                    campaign,
                    milestone_id,
                    &["visualVerdict", "visualConformance"],
                    |m| {
                        m.evidence.visual_verdict = Some(verdict);
                        m.evidence.visual_conformance = Some(rendered);
                    },
                );
                Ok(false)
            }
        }
    }

    async fn try_judge_look(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        bounces_spent: f64,
    ) -> Result<bool, Error> {
        let (id, text, path) =
            campaign.with(|c| (c.id.clone(), c.gdd_text.clone(), c.gdd_path.clone()));
        let gdd = text.or_else(|| {
            path.filter(|p| !p.is_empty())
                .and_then(|p| read_gdd_file(&self.project_root, &p))
        });
        let look = extract_look_description(gdd.unwrap_or_default())?;
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(true);
        };
        let frame = select_gameplay_frame(&self.project_root, self.sprint_start_ms(&milestone))?;
        let vision = self
            .vision_provider
            .as_ref()
            .map(|v| (v.provider.clone(), v.name.clone()));
        let (asked_look, asked_frame) = (look, frame.clone());
        let verdict = for_campaign(id.clone(), move || {
            start(judge_visual_conformance(asked_look, asked_frame, vision))
        })
        .await?;
        // VISUAL FITNESS IS ITS OWN VERDICT.
        let spent = milestone_of(campaign, milestone_id)
            .and_then(|m| m.budgets.visual_mismatch_bounces)
            .unwrap_or(0.0);
        let mismatch =
            verdict.status == VisualCheckStatus::Checked && verdict.matches == Some(false);
        let will_bounce = mismatch && spent < 1.0 && bounces_spent < self.max_milestone_attempts;
        let accepted = visual_acceptance(
            &verdict,
            &frame,
            AcceptanceOptions {
                unresolved: !will_bounce && mismatch,
                bounces: Some(if will_bounce { spent + 1.0 } else { spent }),
            },
        );
        let rendered = render_visual_acceptance(Some(&accepted));
        set(
            campaign,
            milestone_id,
            &["visualVerdict", "visualConformance"],
            |m| {
                m.evidence.visual_verdict = Some(accepted);
                m.evidence.visual_conformance = Some(rendered);
            },
        );
        if !will_bounce {
            return Ok(false);
        }
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(true);
        };
        let marker = "\n\nLOOK DOES NOT MATCH THE GDD:";
        let prompt = joined(&[
            cut_at(&milestone.spec.prompt, marker),
            marker.into(),
            " a vision model judged the newest captured frame (".into(),
            frame.path.as_deref().unwrap_or("?").into(),
            ") against the GDD's own look description and said: ".into(),
            verdict.detail.clone(),
            ". Bind the GDD's art and style into the shipped scenes (sprites, materials, palette, camera framing), capture a new frame of the running game, and report what changed. DO NOT AUDIT: change the scenes, not the description.".into(),
        ]);
        set(
            campaign,
            milestone_id,
            &[
                "visualMismatchBounces",
                "deliveryVerificationBounced",
                "deliveryVerificationBounces",
                "prompt",
            ],
            |m| {
                m.budgets.visual_mismatch_bounces = Some(spent + 1.0);
                m.budgets.delivery_verification_bounced = Some(true);
                m.budgets.delivery_verification_bounces = Some(bounces_spent + 1.0);
                m.spec.prompt = prompt;
            },
        );
        self.persist(campaign, false)?;
        warn(
            "Delivery bounced: the frame does not show the described game",
            [
                ("id", id.into()),
                ("milestone", milestone_id.into()),
                ("detail", head(&verdict.detail, 200).into()),
            ],
        );
        self.call_submit_current_milestone(campaign, Some(bounces_spent > 0.0))?;
        Ok(true)
    }

    /// Remediation sprints are appended before delivery instead of delivering short.
    async fn schedule_remediation(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: &Proven,
        scheduled: Vec<sb_acceptance::campaign::model::CampaignMilestone>,
        scope_decides: bool,
    ) -> Result<(), Error> {
        let count = scheduled.len();
        let titles: Vec<JsString> = scheduled
            .iter()
            .map(|m| joined(&["**".into(), m.spec.title.clone(), "**".into()]))
            .collect();
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        // With the gate deciding, only its green verdict got here as green.
        let status = if scope_decides && milestone.evidence.parked.is_some() {
            MilestoneStatus::Failed
        } else {
            MilestoneStatus::Green
        };
        set(campaign, milestone_id, &["status"], |m| m.status = status);
        campaign.with(|c| self.schedule_before_final(c, scheduled));
        self.persist(campaign, false)?;
        let head_line = if status == MilestoneStatus::Green {
            joined(&["✅ ".into(), milestone.spec.title, " — green.".into()])
        } else {
            joined(&[
                "⏸️ ".into(),
                milestone.spec.title,
                " — PARKED: its GDD rows did not pass.".into(),
            ])
        };
        let line = joined(&[
            head_line,
            proven.commit_note.clone(),
            format!(
                "\n⚠️ {count} gap{} between the GDD and what is delivered — appending ",
                if count == 1 { "" } else { "s" }
            )
            .into(),
            join(&titles, ", "),
            " before delivery.".into(),
        ]);
        self.tell(campaign, line).await;
        self.resubmit_soon(&campaign.with(|c| c.id.clone()));
        Ok(())
    }

    async fn decide_delivery(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: Proven,
        mut proofs: Proofs,
        capability_spent: Vec<JsString>,
        scope_decides: bool,
    ) -> Result<(), Error> {
        // EXHAUSTION STOPS THE REPAIR, NOT THE REQUIREMENT: evidence decides instead.
        let outstanding = {
            let (this, cell) = (self.rc(), campaign.clone());
            start(async move { this.open_requirements(&cell).await }).await?
        };
        let mut unclosed = capability_spent;
        unclosed.extend(outstanding.open.iter().cloned());
        if let Some(failed) = outstanding.audit_failed {
            add_proof(campaign, milestone_id, &mut proofs, failed);
        }
        if !unclosed.is_empty() {
            let named = requirement_texts(&unclosed[..unclosed.len().min(2)])?;
            let proof = head(
                &joined(&[
                    format!(
                        "{} GDD requirement(s) no sprint closed: ",
                        number_to_string(unclosed.len() as f64)
                    )
                    .into(),
                    join(&named, "; "),
                ]),
                220,
            );
            add_proof(campaign, milestone_id, &mut proofs, proof);
        }
        // …AND AGAIN, AFTER EVERYTHING.
        let revision_at_gate = self.start_revision().await?;
        if proofs_span_two_revisions(&proven.revision_before, &revision_at_gate)
            && !proofs.tree_moved_mid_gate
        {
            let proof = tree_moved(&proven.revision_before, &revision_at_gate);
            add_proof(campaign, milestone_id, &mut proofs, proof);
        }
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let no_entry_scene = milestone.evidence.scene_hygiene_unresolved.clone();
        let structure_refused = milestone.evidence.structure_refused == Some(true);
        // THE REVIEW IS A GATE (scope gate on).
        let mut reviewed_this_round = false;
        let mut review_reopened = 0.0;
        if scope_decides
            && !structure_refused
            && !proven.compile_broken
            && no_entry_scene.is_none()
            && proofs.missing.is_empty()
        {
            reviewed_this_round = true;
            let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
            let review = start(async move { this.review_as_gate(&cell, &mid).await }).await?;
            review_reopened = review.changed;
            if let Some(proof) = review.proof {
                add_proof(campaign, milestone_id, &mut proofs, proof);
            }
        }
        if structure_refused
            || proven.compile_broken
            || no_entry_scene.is_some()
            || !proofs.missing.is_empty()
        {
            let kinds = RoundKinds {
                structure_refused,
                unclosed: !unclosed.is_empty(),
                review_reopened: review_reopened > 0.0,
            };
            return self
                .fail_delivery(
                    campaign,
                    milestone_id,
                    &proven,
                    &proofs.missing,
                    no_entry_scene,
                    kinds,
                    reviewed_this_round,
                )
                .await;
        }
        self.declare_delivered(campaign, milestone_id, &proven, reviewed_this_round)
            .await
    }

    /// The independent review before a report, unless it already ran this round.
    async fn review_before_report(
        &self,
        campaign: &CampaignCell,
        reviewed: bool,
    ) -> Result<(), Error> {
        if reviewed {
            return Ok(());
        }
        let (this, cell) = (self.rc(), campaign.clone());
        start(async move { this.review_outcome(&cell).await }).await?;
        Ok(())
    }

    pub(super) async fn delivery_report(
        &self,
        campaign: &CampaignCell,
        negative_controls: bool,
    ) -> Result<JsString, Error> {
        let (this, cell) = (self.rc(), campaign.clone());
        start(async move { this.build_delivery_report(&cell, negative_controls).await }).await
    }

    /// Tells the report; a report that landed is recorded as sent.
    pub(super) async fn report_and_record(
        &self,
        campaign: &CampaignCell,
        line: JsString,
    ) -> Result<(), Error> {
        if self.tell(campaign, line).await {
            campaign.with(|c| c.delivery.delivery_reported = Some(true));
            self.persist(campaign, false)?;
        }
        Ok(())
    }

    async fn delivery_evidence(&self, campaign: &CampaignCell, milestone_id: &str) {
        let (this, cell, mid) = (self.rc(), campaign.clone(), milestone_id.to_owned());
        start(async move { this.attach_delivery_evidence(&cell, &mid).await }).await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn fail_delivery(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: &Proven,
        missing: &[JsString],
        no_entry_scene: Option<JsString>,
        found: RoundKinds,
        reviewed: bool,
    ) -> Result<(), Error> {
        let first_two = join(&missing[..missing.len().min(2)], "; ");
        let last_error = if proven.compile_broken {
            joined(&[
                "the project does not compile".into(),
                errors_note(proven.compile.errors, " (", " error(s))"),
                ", and the delivery bounce budget is spent".into(),
            ])
        } else if found.structure_refused {
            "the shipped scenes do not render the project's own art, and the structural bounce budget is spent".into()
        } else if let Some(scene) = no_entry_scene {
            head(
                &joined(&["the build has no scene a person can open: ".into(), scene]),
                600,
            )
        } else {
            head(
                &joined(&[
                    "delivery proofs still missing after the bounce budget: ".into(),
                    join(missing, "; "),
                ]),
                600,
            )
        };
        campaign.with(|c| {
            c.state = CampaignState::Failed;
            c.last_error = Some(last_error);
        });
        // A proof this MACHINE cannot produce: revive twice, then ask a person.
        let unmeasurable = has_unmeasurable_proof(missing)?;
        let revives = campaign.with(|c| {
            let next = if unmeasurable {
                c.delivery.unmeasurable_revives.unwrap_or(0.0) + 1.0
            } else {
                0.0
            };
            c.delivery.unmeasurable_revives = Some(next);
            next
        });
        if unmeasurable && revives > MAX_UNMEASURABLE_REVIVES {
            let error = head(
                &joined(&[
                    "NOT DELIVERED — this machine cannot produce the missing proof: ".into(),
                    first_two.clone(),
                ]),
                600,
            );
            campaign.with(|c| {
                c.auto_revive_at = None;
                c.last_error = Some(error);
                c.delivery.delivery_reported = Some(false);
            });
            self.persist(campaign, false)?;
            self.cancel_live_lineages(campaign, "campaign stopped short of delivery", true)?;
            self.review_before_report(campaign, reviewed).await?;
            // …and only a LOST notice is sent again after a restart.
            let report = self.delivery_report(campaign, false).await?;
            let line = joined(&[
                report,
                proven.commit_note.clone(),
                "\n\nThis machine cannot produce the missing proof, so retrying changes nothing: ".into(),
                first_two,
                format!(
                    ". Connect the verification tooling (Unity bridge, build/test runners) or run the campaign where it exists, then reply **{DEVAM}**."
                )
                .into(),
            ]);
            self.report_and_record(campaign, line).await?;
            self.delivery_evidence(campaign, milestone_id).await;
            return Ok(());
        }
        // A DELIVERY ROUND IS CHARGED, per DISTINCT set of missing proofs.
        let Some(milestone) = milestone_of(campaign, milestone_id) else {
            return Ok(());
        };
        let mut kinds: Vec<String> = Vec::new();
        let held = milestone
            .evidence
            .delivery_failure_kinds
            .clone()
            .unwrap_or_default();
        let extra = [
            (found.structure_refused, "structureRefused"),
            (found.unclosed, "unclosedGaps"),
            (found.review_reopened, "reviewReopened"),
        ];
        for kind in held
            .into_iter()
            .filter(|k| k != "structureRefused" && k != "unclosedGaps")
            .chain(
                extra
                    .into_iter()
                    .filter(|(on, _)| *on)
                    .map(|(_, k)| k.to_owned()),
            )
        {
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        kinds.sort_by(|a, b| sb_js::cmp16(a, b));
        let stored_kinds = kinds.clone();
        set(campaign, milestone_id, &["deliveryFailureKinds"], |m| {
            m.evidence.delivery_failure_kinds = Some(stored_kinds);
        });
        let signature: JsString = if kinds.is_empty() {
            proof_signature(missing, found.structure_refused, proven.compile_broken)?
        } else {
            format!("{STRUCTURED_SIGNATURE_PREFIX}{}", kinds.join(" | ")).into()
        };
        let (rounds, total) = campaign.with(|c| {
            let prefix = units::units(STRUCTURED_SIGNATURE_PREFIX);
            // An upgrade is not progress.
            let repeating = c
                .delivery
                .delivery_proofs_signature
                .as_ref()
                .is_some_and(|stored| {
                    *stored == signature
                        || stored.units().starts_with(&prefix)
                            != signature.units().starts_with(&prefix)
                });
            let rounds = if repeating {
                c.delivery.delivery_revives.unwrap_or(0.0) + 1.0
            } else {
                1.0
            };
            let total = c.delivery.delivery_rounds_total.unwrap_or(0.0) + 1.0;
            c.delivery.delivery_revives = Some(rounds);
            c.delivery.delivery_rounds_total = Some(total);
            c.delivery.delivery_proofs_signature = Some(signature);
            (rounds, total)
        });
        let max = number_to_string(MAX_DELIVERY_REVIVES);
        if rounds > MAX_DELIVERY_REVIVES || total > MAX_DELIVERY_ROUNDS_TOTAL {
            let error = if rounds > MAX_DELIVERY_REVIVES {
                joined(&[
                    format!(
                        "NOT DELIVERED — {max} delivery rounds ended with the same proofs missing: "
                    )
                    .into(),
                    first_two.clone(),
                ])
            } else {
                joined(&[
                    format!(
                        "NOT DELIVERED — {} delivery rounds ran and the proofs still do not stand: ",
                        number_to_string(total)
                    )
                    .into(),
                    first_two.clone(),
                ])
            };
            let error = head(&error, 600);
            campaign.with(|c| {
                c.auto_revive_at = None;
                c.last_error = Some(error);
                c.delivery.delivery_reported = Some(false);
            });
            self.persist(campaign, false)?;
            self.cancel_live_lineages(campaign, "campaign stopped short of delivery", true)?;
            self.review_before_report(campaign, reviewed).await?;
            let report = self.delivery_report(campaign, false).await?;
            let line = joined(&[
                report,
                proven.commit_note.clone(),
                format!("\n\n{max} delivery rounds ended with exactly the same proofs missing, so another round changes nothing: ")
                    .into(),
                first_two,
                format!(". Reply **{DEVAM}** to try again anyway, or change the GDD.").into(),
            ]);
            self.report_and_record(campaign, line).await?;
            self.delivery_evidence(campaign, milestone_id).await;
            return Ok(());
        }
        let resume_ms = self.delivery_resume_delay_ms;
        let at = date_now() + resume_ms;
        campaign.with(|c| c.auto_revive_at = Some(at));
        self.persist(campaign, false)?;
        self.cancel_live_lineages(campaign, "campaign stopped short of delivery", true)?;
        self.review_before_report(campaign, reviewed).await?;
        let report = self.delivery_report(campaign, false).await?;
        let line = joined(&[
            report,
            proven.commit_note.clone(),
            format!(
                "\n\nThe final sprint resumes by itself in {} min with a fresh budget against this (delivery round {} of {max} on these proofs). Reply **{DEVAM}** to resume now, or change the GDD if this is the game you wanted.",
                number_to_string(round(resume_ms / 60_000.0)),
                number_to_string(rounds)
            )
            .into(),
        ]);
        self.tell(campaign, line).await;
        let (id, at) = campaign.with(|c| (c.id.clone(), c.auto_revive_at));
        self.schedule_auto_revive(&id, resume_ms, at);
        self.delivery_evidence(campaign, milestone_id).await;
        Ok(())
    }

    /// DELIVERY. A stop recorded while this handler was mid-flight wins over it.
    async fn declare_delivered(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
        proven: &Proven,
        reviewed: bool,
    ) -> Result<(), Error> {
        let id = campaign.with(|c| c.id.clone());
        if self.stored_stop(&id)? {
            campaign.with(|c| {
                c.state = CampaignState::Failed;
                c.last_error = Some(
                    "NOT DELIVERED — the campaign was stopped while the final proofs were settling"
                        .into(),
                );
                // A person's stop owes no delivery report.
                c.delivery.delivery_reported = Some(true);
            });
            self.persist(campaign, false)?;
            self.cancel_live_lineages(campaign, "campaign stopped while delivering", true)?;
            self.tell(
                campaign,
                format!(
                    "🛑 The campaign was stopped while its final proofs were settling, so it is NOT delivered. Reply **{DEVAM}** to run the delivery gate again."
                )
                .into(),
            )
            .await;
            return Ok(());
        }
        campaign.with(|c| {
            c.state = CampaignState::Done;
            // Written only AFTER the report actually leaves.
            c.delivery.delivery_reported = Some(false);
        });
        // A DELIVERY THE STORE REFUSED IS NOT A DELIVERY.
        if !self.persist(campaign, false)? {
            self.warn_superseded(
                "Delivery transition refused: the campaign moved on to a newer generation",
                campaign,
            )?;
            return Ok(());
        }
        self.cancel_live_lineages(campaign, "campaign delivered", false)?;
        self.review_before_report(campaign, reviewed).await?;
        // …AND THE REVIEWER'S AWAIT IS ANOTHER WINDOW.
        if !self.generation_is_current(campaign)? {
            self.warn_superseded(
                "Delivery report withheld: the campaign moved on while its review was gathered",
                campaign,
            )?;
            return Ok(());
        }
        let report = self.delivery_report(campaign, true).await?;
        let line = joined(&[report, proven.commit_note.clone()]);
        self.report_and_record(campaign, line).await?;
        self.delivery_evidence(campaign, milestone_id).await;
        let _ = (short, trim_units);
        Ok(())
    }

    fn warn_superseded(&self, message: &str, campaign: &CampaignCell) -> Result<(), Error> {
        let (id, writing) = campaign.with(|c| (c.id.clone(), c.stop_generation.unwrap_or(0.0)));
        let stored = self
            .storage
            .get(&id)?
            .and_then(|c| c.stop_generation)
            .unwrap_or(0.0);
        warn(
            message,
            [
                ("id", id.into()),
                ("writing", writing.into()),
                ("stored", stored.into()),
            ],
        );
        Ok(())
    }

    /// Whether the stored row carries a stop.
    pub(super) fn stored_stop(&self, campaign_id: &str) -> Result<bool, Error> {
        Ok(self
            .storage
            .get(campaign_id)?
            .is_some_and(|c| c.stop_requested_at.is_some()))
    }
}

/// What this round adds to the failure kinds the gates named.
pub(super) struct RoundKinds {
    pub structure_refused: bool,
    pub unclosed: bool,
    pub review_reopened: bool,
}

/// The text before the last block this gate appended.
fn cut_at(prompt: &JsString, marker: &str) -> JsString {
    match units::index_of(prompt.units(), &units::units(marker), 0) {
        Some(at) => js(sl(prompt.units(), 0, at).to_vec()),
        None => prompt.clone(),
    }
}

fn strings(items: &[JsString]) -> sb_js::json::Value {
    sb_js::json::Value::Array(
        items
            .iter()
            .map(|g| sb_js::json::Value::from(head(g, 80)))
            .collect(),
    )
}

/// The original stores the list of missing proofs by reference and goes on adding to it: what
/// is added later reaches the milestone's stored copy too.
fn add_proof(campaign: &CampaignCell, milestone_id: &str, proofs: &mut Proofs, proof: JsString) {
    proofs.missing.push(proof);
    let held = proofs.missing.clone();
    set(campaign, milestone_id, &["deliveryProofsMissing"], |m| {
        if m.evidence.delivery_proofs_missing.is_some() {
            m.evidence.delivery_proofs_missing = Some(held);
        }
    });
}
