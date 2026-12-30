//! `review`: the independent reviewer, asked before a delivery report goes out. Where a
//! requirement ledger exists its findings are applied to it.

use sb_acceptance::campaign::model::{Campaign, GateMode, IndependentReview, ReviewGate};
use sb_acceptance::campaign::requirement_ledger::sync_requirement_ids;
use sb_acceptance::campaign::review_findings::{
    ApplyOptions, ReviewGateOutcome, ReviewGateRecord, apply_review_findings,
    parse_review_findings, review_gate_outcome, review_gate_record, review_gate_unchanged,
    review_rows_of,
};
use sb_acceptance::campaign::scope_report::carry_waivers;
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::logger::{Meta, get_logger_safe};
use sb_providers::agents::review::codex_second_opinion::{DeliveryReview, delivery_review_prompt};
use sb_rt::{date_now, start};
use sb_values::common::launcher_guidance::process_platform;

use super::super::{CampaignCell, CampaignManager};
use super::cat;
use crate::Error;
use crate::units::units;

fn gate_of(record: ReviewGateRecord) -> ReviewGate {
    let ids = |list: &[JsString]| list.iter().map(JsString::to_string_lossy).collect();
    ReviewGate {
        reopened: ids(&record.reopened),
        added: ids(&record.added),
        disclosed: record.disclosed,
        mode: Some(record.mode),
    }
}

fn unavailable(model: &str, error: JsString) -> IndependentReview {
    IndependentReview {
        ok: false,
        model: model.to_owned(),
        text: JsString::default(),
        ms: 0.0,
        error: Some(error),
        gate: None,
    }
}

impl CampaignManager {
    /// Ask the independent reviewer before a delivery report goes out, with the campaign's
    /// own measurements in hand. It can never close a row, its verdict decides nothing, and
    /// a review that did not run changes nothing.
    pub(crate) async fn gather_independent_review(
        &self,
        campaign: &CampaignCell,
    ) -> Result<ReviewGateOutcome, Error> {
        // Explicit opt-in: a manager built without one says so in the report.
        let Some(reviewer) = self.independent_reviewer.clone() else {
            campaign.with(|c| {
                c.campaign.delivery.independent_review =
                    Some(unavailable("none", "disabled by configuration".into()));
            });
            self.persist(campaign, false)?;
            return Ok(review_gate_unchanged(vec![
                "no independent reviewer is configured, so no review reopened or added a GDD row"
                    .into(),
            ]));
        };
        let has_ledger;
        let prompt = {
            let snapshot: Campaign = campaign.with(|c| c.campaign.clone());
            let ledger = self.reviewed_ledger(&snapshot);
            has_ledger = ledger.is_some();
            let structural = snapshot.milestones.iter().rev().find(|m| {
                m.evidence
                    .structure_findings
                    .as_ref()
                    .is_some_and(|f| !f.is_empty())
            });
            let rows = ledger.map(review_rows_of);
            let checks = ledger.map(|_| self.stored_checks_for(&snapshot.id));
            delivery_review_prompt(
                &DeliveryReview {
                    gdd_path: snapshot.gdd_path.as_deref().map(JsString::from),
                    // A GDD that is not in the project travels as text.
                    gdd_text: snapshot.gdd_text.clone(),
                    measurements: structural
                        .and_then(|m| m.evidence.structure_findings.clone())
                        .unwrap_or_else(|| vec!["(no structural measurement recorded)".into()]),
                    ladder: snapshot
                        .milestones
                        .iter()
                        .map(|m| {
                            cat(&[
                                &units(&format!("{} ", m.spec.id)),
                                m.spec.title.units(),
                                &units(&format!(": {}", m.status.as_str())),
                            ])
                        })
                        .collect(),
                    rows,
                    checks,
                    platform: None,
                },
                process_platform(),
            )
        };
        let answer = start(reviewer(self.project_root.clone(), prompt)).await;
        let review = match answer {
            Ok(said) => IndependentReview {
                ok: said.ok,
                model: said.model,
                text: said.text,
                ms: said.ms,
                error: said.error,
                gate: None,
            },
            Err(error) => unavailable("unknown", Error::from(error).message().into()),
        };
        campaign.with(|c| c.campaign.delivery.independent_review = Some(review.clone()));
        let mut outcome = review_gate_unchanged(Vec::new());
        if has_ledger && !review.ok {
            let why = review.error.clone().unwrap_or_else(|| "no answer".into());
            outcome = review_gate_unchanged(vec![cat(&[
                &units("the independent review did not run ("),
                why.units(),
                &units("), so it reopened and added nothing; it blocks nothing"),
            ])]);
        } else if has_ledger {
            let mode = if self.scope_gate_mode == ScopeGateMode::On {
                GateMode::On
            } else {
                GateMode::Shadow
            };
            let current = campaign.with(|c| self.reviewed_ledger(&c.campaign).cloned());
            match current {
                None => {
                    outcome = review_gate_unchanged(vec![
                        "the requirement ledger could not be read when the review answered, so its findings were not applied"
                            .into(),
                    ]);
                }
                // persist() refuses a copy from before a revive: findings applied to it
                // would be reported as reopened and never saved.
                Some(current) if !self.generation_is_current(campaign)? => {
                    outcome = review_gate_unchanged(vec![
                        "the campaign was revived while the review ran, so this copy's save is refused and its findings were not saved; they reopened and added nothing"
                            .into(),
                    ]);
                    let gate = gate_of(review_gate_record(
                        &sb_acceptance::campaign::review_findings::ReviewApplication {
                            ledger: current,
                            reopened: Vec::new(),
                            added: Vec::new(),
                            disclosed: outcome.disclosed.clone(),
                        },
                        mode,
                    ));
                    campaign.with(|c| {
                        c.campaign.delivery.independent_review = Some(IndependentReview {
                            gate: Some(gate),
                            ..review.clone()
                        });
                    });
                }
                Some(current) => {
                    // THE STORED LEDGER, read now: a waiver or an amendment that lands
                    // while the reviewer runs is saved from a copy of its own. Nothing
                    // awaits between this read and the save.
                    let id = campaign.with(|c| c.id.clone());
                    let stored = self.storage.get(&id)?;
                    let amended = stored.as_ref().filter(|s| {
                        s.requirements
                            .as_ref()
                            .is_some_and(|r| r.gdd_revision > current.gdd_revision)
                    });
                    let base = amended
                        .and_then(|s| s.requirements.clone())
                        .unwrap_or(current);
                    let gdd_text = campaign.with(|c| {
                        c.campaign.requirements = Some(base.clone());
                        carry_waivers(
                            stored.as_ref().and_then(|s| s.requirements.as_ref()),
                            &mut c.campaign,
                        )?;
                        Ok::<_, Error>(match amended {
                            Some(amended) => amended.gdd_text.clone(),
                            None => c.gdd_text.clone(),
                        })
                    })?;
                    // carryWaivers may have written into the ledger being applied to.
                    let base = campaign.with(|c| c.requirements.clone()).unwrap_or(base);
                    let applied = apply_review_findings(
                        &base,
                        &parse_review_findings(Some(&review.text))?,
                        ApplyOptions {
                            gdd_text: gdd_text.as_ref(),
                            at_ms: date_now(),
                        },
                    )?;
                    let gate = gate_of(review_gate_record(&applied, mode));
                    campaign.with(|c| {
                        c.campaign.requirements = Some(applied.ledger.clone());
                        if amended.is_some() {
                            sync_requirement_ids(&mut c.campaign.milestones, &applied.ledger.rows);
                        }
                        c.campaign.delivery.independent_review = Some(IndependentReview {
                            gate: Some(gate),
                            ..review.clone()
                        });
                    });
                    outcome = review_gate_outcome(&applied);
                }
            }
        }
        self.persist(campaign, false)?;
        let id = campaign.with(|c| c.id.clone());
        let mut fields: Vec<(&str, Value)> = vec![
            ("id", id.as_str().into()),
            ("ok", review.ok.into()),
            ("model", review.model.as_str().into()),
            ("ms", Value::from(review.ms)),
        ];
        if let Some(error) = &review.error {
            fields.push(("error", Value::from(error.to_string_lossy())));
        }
        if has_ledger {
            let list = |ids: &[String]| {
                Value::Array(ids.iter().map(|i| Value::from(i.as_str())).collect())
            };
            fields.push(("reopened", list(&outcome.reopened)));
            fields.push(("added", list(&outcome.added)));
            fields.push(("disclosed", Value::from(outcome.disclosed.len() as f64)));
        }
        let mut meta = Meta::new();
        for (key, value) in fields {
            meta.insert(key, value);
        }
        let _ = get_logger_safe().info("Independent delivery review", Some(meta));
        Ok(outcome)
    }
}
