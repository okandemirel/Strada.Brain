//! The requirement ledger: read from the approved GDD, kept in step with it, and the add-only
//! model pass over it.

use std::rc::Rc;

use sb_acceptance::campaign::acceptance_prompt::rows_awaiting_prompt;
use sb_acceptance::campaign::model::{CampaignMilestone, CampaignState, MilestoneStatus};
use sb_acceptance::campaign::requirement_ledger::{
    LedgerAmendment, LedgerReadOptions, MODEL_PASS_RETRY, build_ledger, carry_prompted_ids,
    complete_ledger_by_model, describe_amendment, describe_ledger_read, model_pass_owed,
    reread_ledger, sync_requirement_ids,
};
use sb_acceptance::campaign::requirement_rows::{CompleteText, OwnerCandidate};
use sb_acceptance::campaign::scope_report::row_ref;
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::LocalFuture;
use sb_js::json::Value;
use sb_js::{JsString, js_join};
use sb_rt::{date_now, start};

use super::assign::{assign_ladder, assign_milestone};
use super::coverage::coverage_requirement_of;
use super::gdd_repository::sha256_of;
use super::manager::{info, warn};
use super::stubs_cam4::LedgerOutcome;
use super::{CampaignCell, CampaignManager};
use crate::Error;

#[cfg(test)]
thread_local! {
    /// What `readLedger` and `completeLedgerPass` throw while set, as a test's spy makes them.
    pub(super) static READ_FAULT: std::cell::Cell<Option<&'static str>> = const {
        std::cell::Cell::new(None)
    };
    pub(super) static PASS_FAULT: std::cell::Cell<Option<&'static str>> = const {
        std::cell::Cell::new(None)
    };
}

/// What `readLedger` did.
#[derive(Default)]
pub(crate) struct LedgerRead {
    pub changed: bool,
    pub built: Option<(usize, Vec<String>)>,
    pub amendment: Option<LedgerAmendment>,
}

/// What the model pass answers.
#[derive(Clone, Default)]
struct Pass {
    changed: bool,
    note: Option<JsString>,
    added: Option<usize>,
}

/// Which half of the ledger's work failed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    Read,
    Pass,
}

fn candidates(milestones: &[CampaignMilestone]) -> Vec<OwnerCandidate> {
    milestones
        .iter()
        .map(|m| OwnerCandidate {
            id: m.spec.id.clone(),
            covered_sections: m.spec.covered_sections.clone(),
            prompt: Some(m.spec.prompt.clone()),
        })
        .collect()
}

fn joined(notes: &[JsString]) -> Option<JsString> {
    (!notes.is_empty()).then(|| js_join(notes, "\n"))
}

impl CampaignManager {
    pub(crate) async fn ensure_ledger(
        &self,
        campaign: &CampaignCell,
    ) -> Result<LedgerOutcome, Error> {
        if self.scope_gate_mode == ScopeGateMode::Off {
            return Ok(LedgerOutcome::default());
        }
        let mut notes = Vec::new();
        let mut changed = false;
        let done: Result<(), Error> = async {
            let read = self.read_ledger(campaign)?;
            let (this, cell) = (self.rc(), campaign.clone());
            let pass = start(async move { this.complete_ledger_pass(&cell).await }).await;
            // The rows were read: only the pass over them failed, and it stays owed.
            let pass = pass.unwrap_or_else(|err| Pass {
                note: Some(self.ledger_failed(campaign, &err, What::Pass)),
                ..Pass::default()
            });
            changed = read.changed || pass.changed;
            // Told after the model pass, so the counts include what it added.
            notes.extend(self.ledger_read_notes(campaign, &read)?);
            if let Some(note) = pass.note.filter(|n| !n.is_empty()) {
                notes.push(note);
            }
            changed = self.start_scope_gate(campaign) || changed;
            Ok(())
        }
        .await;
        if let Err(err) = done {
            notes.push(self.ledger_failed(campaign, &err, What::Read));
        }
        Ok(LedgerOutcome {
            changed,
            note: joined(&notes),
        })
    }

    /// `ensureLedger` without the model pass, and so without an await.
    pub(crate) fn ensure_ledger_read(
        &self,
        campaign: &CampaignCell,
    ) -> Result<LedgerOutcome, Error> {
        if self.scope_gate_mode == ScopeGateMode::Off {
            return Ok(LedgerOutcome::default());
        }
        let mut notes = Vec::new();
        let mut changed = false;
        let done = (|| -> Result<(), Error> {
            let read = self.read_ledger(campaign)?;
            notes.extend(self.ledger_read_notes(campaign, &read)?);
            changed = self.start_scope_gate(campaign) || read.changed;
            Ok(())
        })();
        if let Err(err) = done {
            notes.push(self.ledger_failed(campaign, &err, What::Read));
        }
        Ok(LedgerOutcome {
            changed,
            note: joined(&notes),
        })
    }

    /// The add-only pass a revive owes, run once its sprint is submitted, applied only while the
    /// stored ledger is still the one the pass read.
    pub(crate) async fn complete_ledger_pass_after_submit(
        &self,
        campaign_id: &str,
    ) -> Result<(), Error> {
        if self.scope_gate_mode == ScopeGateMode::Off || !self.storage.is_open() {
            return Ok(());
        }
        let Some(held) = self.storage.get(campaign_id)? else {
            return Ok(());
        };
        // A sprint the submit parked or refused is not running: the pass waits for a revive.
        if held.requirements.is_none() || held.state != CampaignState::Executing {
            return Ok(());
        }
        let read = held.requirements_json()?;
        let held: CampaignCell = sb_rt::Owned::new(held);
        let (this, cell) = (self.rc(), held.clone());
        let pass = start(async move { this.complete_ledger_pass(&cell).await }).await;
        let pass = match pass {
            Ok(pass) => pass,
            Err(err) => {
                let said = self.ledger_failed(&held, &err, What::Pass);
                self.tell(&held, said).await;
                return Ok(());
            }
        };
        let mut waiting = None;
        let ledger = held.with(|c| c.requirements.clone());
        if pass.changed
            && let Some(ledger) = ledger
        {
            if !self.storage.is_open() {
                return Ok(());
            }
            let now = self.storage.get(campaign_id)?;
            let same = match &now {
                Some(now) => now.requirements_json()? == read,
                None => false,
            };
            let Some(mut now) = now.filter(|_| same) else {
                info(
                    "The requirement ledger changed while the add-only pass ran; the pass stays owed",
                    [("id", campaign_id.into())],
                );
                return Ok(());
            };
            assign_ladder(&mut now, &["requirementIds"], |now| {
                sync_requirement_ids(&mut now.milestones, &ledger.rows);
            });
            now.requirements = Some(ledger);
            let now: CampaignCell = sb_rt::Owned::new(now);
            if !self.persist(&now, false)? {
                return Ok(());
            }
            // The running prompt was built before the pass.
            waiting = self.awaiting_prompt_note(&now);
        }
        let mut lines: Vec<JsString> = Vec::new();
        if let Some(added) = pass.added.filter(|a| *a != 0) {
            lines.push(
                format!(
                    "📋 The add-only pass over the GDD added {added} row(s), each quoting it verbatim."
                )
                .into(),
            );
        }
        lines.extend(waiting);
        lines.extend(pass.note.filter(|n| !n.is_empty()));
        if !lines.is_empty() {
            self.tell(&held, js_join(&lines, "\n")).await;
        }
        Ok(())
    }

    /// The chat's line for rows the running sprint owns that its prompt did not list.
    pub(crate) fn awaiting_prompt_note(&self, campaign: &CampaignCell) -> Option<JsString> {
        campaign.with(|c| {
            let running = c.campaign.milestones.get(index_of(c.current_milestone)?)?;
            let ledger = c.requirements.as_ref()?;
            if c.state != CampaignState::Executing || running.status != MilestoneStatus::Running {
                return None;
            }
            let waiting = rows_awaiting_prompt(ledger, running);
            if waiting.is_empty() {
                return None;
            }
            let mut note = JsString::from(format!("{} row(s) of **", waiting.len()).as_str());
            note.push(&running.spec.title);
            note.push_str("** were not in the prompt its running attempt was sent with (");
            let refs: Vec<JsString> = waiting.iter().take(6).map(row_ref).collect();
            note.push(&js_join(&refs, ", "));
            if waiting.len() > 6 {
                note.push_str(&format!(", …and {} more", waiting.len() - 6));
            }
            note.push_str("): this attempt is not judged on them; the next attempt whose prompt lists them is.");
            Some(note)
        })
    }

    /// What the chat is told about a read of the ledger: the build, or the amendment.
    fn ledger_read_notes(
        &self,
        campaign: &CampaignCell,
        read: &LedgerRead,
    ) -> Result<Vec<JsString>, Error> {
        campaign.with(|c| {
            let mut notes = Vec::new();
            let Some(ledger) = c.requirements.as_ref() else {
                return Ok(notes);
            };
            if let Some((adopted, legacy)) = &read.built {
                let ids: Vec<&str> = c.milestones.iter().map(|m| m.spec.id.as_str()).collect();
                notes.push(describe_ledger_read(ledger, &ids)?);
                if !legacy.is_empty() {
                    notes.push(
                        format!(
                            "Went green before the scope gate and keep their status (basis: legacy): {}.",
                            legacy.join(", ")
                        )
                        .into(),
                    );
                }
                if *adopted > 0 {
                    notes.push(
                        format!(
                            "{adopted} row(s) are requirements the coverage queue already held; their repair budgets carry over."
                        )
                        .into(),
                    );
                }
            }
            if let Some(amendment) = &read.amendment {
                let now = LedgerAmendment {
                    ledger: ledger.clone(),
                    ..amendment.clone()
                };
                notes.push(describe_amendment(&now));
            }
            Ok(notes)
        })
    }

    /// The first time the gate DECIDES with a ledger: stamp it and start the delivery counters
    /// again, once.
    fn start_scope_gate(&self, campaign: &CampaignCell) -> bool {
        campaign.with(|c| {
            if self.scope_gate_mode != ScopeGateMode::On
                || c.requirements.is_none()
                || c.scope_gate_since.is_some()
            {
                return false;
            }
            c.scope_gate_since = Some(date_now());
            c.delivery.delivery_revives = None;
            c.delivery.delivery_proofs_signature = None;
            true
        })
    }

    /// Logged, and the sentence the chat is told: what failed, and the retry that runs.
    fn ledger_failed(&self, campaign: &CampaignCell, err: &Error, what: What) -> JsString {
        let error = err.message();
        let id = campaign.with(|c| c.id.clone());
        let said = collapsed(&error.as_str().into()).slice(0, Some(200));
        let meta = [
            ("id", Value::from(id)),
            ("error", Value::from(error.as_str())),
        ];
        let (before, after) = match what {
            What::Pass => {
                warn("The add-only pass over the GDD failed; it stays owed", meta);
                (
                    "📋 The add-only pass over the GDD could not run (",
                    format!(
                        "); the rows already read stand, and the pass stays owed: {MODEL_PASS_RETRY}."
                    ),
                )
            }
            What::Read => {
                warn("The requirement ledger could not be built", meta);
                (
                    "📋 The GDD rows could not be read (",
                    "); they stay as they were, and the next revive reads them again.".to_owned(),
                )
            }
        };
        let mut note = JsString::from(before);
        note.push(&said);
        note.push_str(&after);
        note
    }

    pub(crate) fn ledger_options(
        &self,
        campaign: &CampaignCell,
    ) -> Result<LedgerReadOptions, Error> {
        Ok(LedgerReadOptions {
            at_ms: date_now(),
            max_rows: self.max_requirement_rows,
            excluded: campaign.with(|c| {
                c.plan_coverage
                    .as_ref()
                    .map(|p| p.excluded.clone())
                    .unwrap_or_default()
            }),
        })
    }

    /// The deterministic half of `ensureLedger`: build the ledger, or bring it to the approved
    /// text. No model call.
    pub(crate) fn read_ledger(&self, campaign: &CampaignCell) -> Result<LedgerRead, Error> {
        #[cfg(test)]
        if let Some(message) = READ_FAULT.get() {
            return Err(Error::new(message));
        }
        if self.scope_gate_mode == ScopeGateMode::Off {
            return Ok(LedgerRead::default());
        }
        // AN UNREADABLE LEDGER IS NOT AN ABSENT ONE.
        if campaign.with(|c| c.requirements.is_none() && c.requirements_unreadable == Some(true)) {
            let id = campaign.with(|c| c.id.clone());
            warn(
                "The requirement ledger is unreadable — not rebuilt over it",
                [("id", id.into())],
            );
            return Ok(LedgerRead::default());
        }
        // THE APPROVED TEXT ONLY.
        let text = campaign.with(|c| {
            c.gdd_text
                .clone()
                .filter(|t| !sb_js::trim_units(t.units()).is_empty() && !c.milestones.is_empty())
        });
        let Some(text) = text else {
            return Ok(LedgerRead::default());
        };
        let mut changed = false;
        campaign.with(|c| {
            if c.gdd_sha256.is_none() {
                c.gdd_sha256 = Some(sha256_of(&text));
                changed = true;
            }
            if c.gdd_revision.is_none() {
                c.gdd_revision = Some(1.0);
                changed = true;
            }
        });
        let options = self.ledger_options(campaign)?;
        let ledger = campaign.with(|c| c.requirements.clone());
        let Some(ledger) = ledger else {
            let in_flight = self.in_flight_requirements(campaign)?;
            let built = campaign.with(|c| {
                build_ledger(
                    (&c.campaign).into(),
                    &candidates(&c.milestones),
                    &options,
                    &in_flight,
                )
            })?;
            let Some(built) = built else {
                return Ok(LedgerRead {
                    changed,
                    ..LedgerRead::default()
                });
            };
            let (rows, revision) = (built.ledger.rows.len(), built.ledger.gdd_revision);
            let adopted = built.adopted;
            let (id, legacy) = campaign.with(|c| {
                c.requirements = Some(built.ledger);
                assign_ladder(c, &["requirementIds"], |c| {
                    let campaign = &mut c.campaign;
                    if let Some(ledger) = &campaign.requirements {
                        sync_requirement_ids(&mut campaign.milestones, &ledger.rows);
                    }
                });
                let greens = c.milestones.iter().filter(|m| {
                    m.status == MilestoneStatus::Green && m.evidence.judgement_basis.is_none()
                });
                let legacy: Vec<String> = greens.map(|m| m.spec.id.clone()).collect();
                for id in &legacy {
                    assign_milestone(c, id, &["judgementBasis"], |m| {
                        m.evidence.judgement_basis =
                            Some(sb_acceptance::campaign::scope_types::JudgementBasis::Legacy);
                    });
                }
                (c.id.clone(), legacy)
            });
            info(
                "Requirement ledger built from the approved GDD",
                [
                    ("id", id.into()),
                    ("rows", (rows as f64).into()),
                    ("adoptedIdentities", (adopted as f64).into()),
                    ("legacyGreens", strings(&legacy)),
                    ("revision", revision.into()),
                ],
            );
            return Ok(LedgerRead {
                changed: true,
                built: Some((adopted, legacy)),
                amendment: None,
            });
        };
        let (sha, revision) = campaign.with(|c| {
            (
                c.gdd_sha256.clone().unwrap_or_default(),
                c.gdd_revision.unwrap_or(0.0),
            )
        });
        if ledger.gdd_sha256 == sha && ledger.gdd_revision == revision {
            return Ok(LedgerRead {
                changed,
                ..LedgerRead::default()
            });
        }
        let gdd = sb_acceptance::campaign::requirement_ledger::GddRef {
            gdd_sha256: sha,
            gdd_revision: revision,
        };
        let milestones = campaign.with(|c| candidates(&c.milestones));
        let amendment = reread_ledger(&ledger, &text, &gdd, &milestones, &options)?;
        let id = campaign.with(|c| {
            c.requirements = Some(amendment.ledger.clone());
            assign_ladder(c, &["requirementIds"], |c| {
                sync_requirement_ids(&mut c.campaign.milestones, &amendment.ledger.rows);
                carry_prompted_ids(&mut c.campaign.milestones, &amendment.renamed);
            });
            c.id.clone()
        });
        let rids = |rows: &[sb_acceptance::campaign::scope_types::RequirementRow]| {
            strings(&rows.iter().map(|r| r.rid.clone()).collect::<Vec<_>>())
        };
        info(
            "Requirement ledger re-read from the amended GDD",
            [
                ("id", id.into()),
                ("revision", amendment.ledger.gdd_revision.into()),
                ("unchanged", (amendment.unchanged as f64).into()),
                ("cosmetic", (amendment.cosmetic as f64).into()),
                ("reopened", rids(&amendment.reopened)),
                (
                    "changedExcluded",
                    (amendment.changed_excluded as f64).into(),
                ),
                ("added", (amendment.added as f64).into()),
                ("kept", (amendment.kept as f64).into()),
                ("retired", rids(&amendment.retired)),
            ],
        );
        Ok(LedgerRead {
            changed: true,
            built: None,
            amendment: Some(amendment),
        })
    }

    /// The add-only model pass this ledger's revision still owes; a pass whose every call failed
    /// stays owed.
    async fn complete_ledger_pass(&self, campaign: &CampaignCell) -> Result<Pass, Error> {
        #[cfg(test)]
        if let Some(message) = PASS_FAULT.get() {
            return Err(Error::new(message));
        }
        let (ledger, text, id) =
            campaign.with(|c| (c.requirements.clone(), c.gdd_text.clone(), c.id.clone()));
        let (Some(ledger), Some(text)) = (ledger, text) else {
            return Ok(Pass::default());
        };
        // Only the text the ledger was read from.
        if !model_pass_owed(&ledger)
            || !self.planner.has_complete()
            || ledger.gdd_sha256 != sha256_of(&text)
        {
            return Ok(Pass::default());
        }
        let planner = self.planner.clone();
        let billed = id.clone();
        let ask: CompleteText = Rc::new(move |system: &str, user: JsString| {
            let (planner, system) = (planner.clone(), system.to_owned());
            let asked = for_campaign(billed.clone(), move || {
                start(async move {
                    planner
                        .complete(&system, &user)
                        .await
                        .map_err(Error::into_app)
                })
            });
            Box::pin(async move { asked.await }) as LocalFuture<'static, _>
        });
        let milestones = campaign.with(|c| candidates(&c.milestones));
        let options = self.ledger_options(campaign)?;
        let pass = start(complete_ledger_by_model(
            ledger.clone(),
            text,
            ask,
            milestones,
            options,
        ))
        .await?;
        if !pass.ran {
            warn(
                "Every call of the add-only pass over the GDD failed; it stays owed",
                [("id", id.into()), ("calls", (pass.calls as f64).into())],
            );
            return Ok(Pass {
                note: Some(
                    format!(
                        "The add-only pass over the GDD could not run ({} call(s) failed); it stays owed: {MODEL_PASS_RETRY}.",
                        pass.calls
                    )
                    .into(),
                ),
                ..Pass::default()
            });
        }
        // The ledger moved while the model was asked: the pass stays owed.
        if campaign.with(|c| c.requirements.as_ref() != Some(&ledger)) {
            return Ok(Pass::default());
        }
        let note = (pass.failed_calls > 0).then(|| {
            JsString::from(
                format!(
                    "The add-only pass read the GDD with {} of {} call(s) failing; those sections were read by code alone.",
                    pass.failed_calls, pass.calls
                )
                .as_str(),
            )
        });
        let added = pass.added;
        campaign.with(|c| {
            assign_ladder(c, &["requirementIds"], |c| {
                sync_requirement_ids(&mut c.campaign.milestones, &pass.ledger.rows);
            });
            c.requirements = Some(pass.ledger);
        });
        Ok(Pass {
            changed: true,
            note,
            added: Some(added),
        })
    }

    /// Requirements the campaign already names: the coverage queue and what its repair sprints
    /// were appended to close.
    fn in_flight_requirements(&self, campaign: &CampaignCell) -> Result<Vec<JsString>, Error> {
        campaign.with(|c| {
            let mut out = c.delivery.pending_coverage_gaps.clone().unwrap_or_default();
            for m in c
                .milestones
                .iter()
                .filter(|m| m.spec.id.starts_with("mcov"))
            {
                let requirement = coverage_requirement_of(m)?;
                if requirement.identified {
                    out.push(requirement.text);
                }
            }
            Ok(out)
        })
    }
}

/// `text.replace(/\s+/g, " ")`.
pub(crate) fn collapsed(text: &JsString) -> JsString {
    let mut out: Vec<u16> = Vec::new();
    let mut in_space = false;
    for unit in text.units() {
        let space = char::from_u32(u32::from(*unit)).is_some_and(sb_js::is_js_space);
        if !space {
            out.push(*unit);
        } else if !in_space {
            out.push(0x20);
        }
        in_space = space;
    }
    JsString::from_units(out)
}

pub(crate) fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.as_str())).collect())
}

/// `milestones[currentMilestone]`: nothing for a position that is no index.
pub(crate) fn index_of(position: f64) -> Option<usize> {
    (position >= 0.0 && position.fract() == 0.0).then_some(position as usize)
}
