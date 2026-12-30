//! `ledger_sync`: the GDD's numbers against the play-through, the ledger the independent
//! review argues against, and the stored checks it reads.

use sb_acceptance::campaign::gdd_claims::{
    AssessOptions, assess_numeric_claims, claims_refusal, describe_claims,
    document_requires_an_outcome, extract_numeric_claims,
};
use sb_acceptance::campaign::gdd_platform::gdd_platform;
use sb_acceptance::campaign::model::Campaign;
use sb_acceptance::campaign::scope_types::RequirementLedger;
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_acceptance::campaign::types::{PlayerBuildEvidence, PlaythroughEvidence};
use sb_js::JsString;
use sb_providers::agents::review::codex_second_opinion::ReviewCheckFile;

use super::super::CampaignManager;
use super::super::gdd_repository::read_gdd_file;
use super::super::manager::warn;
use crate::Error;

/// The lines of the measured GDD numbers, and why they refuse a delivery.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Claims {
    pub lines: Vec<JsString>,
    pub refusal: Option<JsString>,
}

impl CampaignManager {
    /// Each number the document states, held against what was measured.
    pub(crate) fn measure_gdd_claims(
        &self,
        campaign: &Campaign,
        playthrough: Option<&PlaythroughEvidence>,
        player: Option<&PlaythroughEvidence>,
        build: Option<&PlayerBuildEvidence>,
    ) -> Result<Claims, Error> {
        let mut gdd_text = campaign.gdd_text.clone();
        if gdd_text.as_ref().is_none_or(JsString::is_empty)
            && let Some(path) = campaign.gdd_path.as_deref().filter(|p| !p.is_empty())
        {
            gdd_text = read_gdd_file(&self.project_root, path);
        }
        // A DELIVERY WITHOUT THE DOCUMENT IS NOT A DELIVERY.
        let Some(gdd_text) = gdd_text.filter(|t| !sb_js::trim_units(t.units()).is_empty()) else {
            let shown = campaign.gdd_path.as_deref().unwrap_or("no path");
            let recorded = campaign.gdd_path.as_deref().unwrap_or("no path recorded");
            return Ok(Claims {
                lines: vec![format!(
                    "GDD numbers: the GDD text was not available at delivery ({shown}), so none were checked"
                )
                .into()],
                refusal: Some(
                    format!(
                        "the GDD could not be read at delivery ({recorded}), so nothing here was measured against the document"
                    )
                    .into(),
                ),
            });
        };
        let found = extract_numeric_claims(gdd_text.clone())?;
        let platform = gdd_platform(Some(gdd_text.clone()))?;
        // HOW MANY SESSIONS ONE RUN COULD ASK FOR, from the same spec the run was
        // dispatched with.
        let sessions_per_run = self.call_sessions_one_run_asks_for(campaign)?;
        // …AND THE SESSIONS EARLIER RUNS ON THIS ARTIFACT ALREADY PLAYED.
        let verified = self
            .call_verified_sessions_for(campaign, build.and_then(|b| b.artifact_path.as_ref()))?;
        let assessments = assess_numeric_claims(
            &found.claims,
            playthrough,
            player,
            Some(&AssessOptions {
                platform: Some(platform),
                built_target: build
                    .and_then(|b| b.target.clone().or_else(|| b.requested_target.clone())),
                sessions_per_run: Some(sessions_per_run),
                verified_sessions: Some(verified),
                outcome_required: Some(document_requires_an_outcome(Some(gdd_text))?),
            }),
        )?;
        let refusal = claims_refusal(&assessments).filter(|r| !r.is_empty());
        Ok(Claims {
            lines: describe_claims(&assessments, found.truncated, &found.other_level_counts),
            refusal,
        })
    }

    /// The ledger the independent review argues against: none with the gate off, and an
    /// unreadable one is not an empty one.
    pub(crate) fn reviewed_ledger<'a>(
        &self,
        campaign: &'a Campaign,
    ) -> Option<&'a RequirementLedger> {
        if self.scope_gate_mode == ScopeGateMode::Off
            || campaign.requirements_unreadable == Some(true)
        {
            return None;
        }
        campaign.requirements.as_ref()
    }

    /// The acceptance files as stored, for the reviewer to read; a store that cannot hand
    /// them over leaves the rows alone in the prompt.
    pub(crate) fn stored_checks_for(&self, campaign_id: &str) -> Vec<ReviewCheckFile> {
        match self.storage.list_acceptance(campaign_id, None) {
            Ok(files) => files
                .into_iter()
                .map(|stored| ReviewCheckFile {
                    path: stored.file.path.into(),
                    source: stored.file.source,
                })
                .collect(),
            Err(error) => {
                warn(
                    "The stored acceptance checks could not be read for the independent review",
                    [
                        ("id", campaign_id.into()),
                        ("error", Error::from(error).message().into()),
                    ],
                );
                Vec::new()
            }
        }
    }
}
