//! What a producer's receipt has to say before this part takes its run as evidence.

use sb_acceptance::campaign::playthrough_verdict::PLAYER_PLAYTHROUGH_VERDICT_REL;
use sb_acceptance::campaign::producer_evidence::{EvidenceDecision, EvidenceRefusal};
use sb_acceptance::campaign::types::PlaythroughEvidence;
use sb_js::JsString;
use sb_js::json::Value;

use super::CampaignManager;
use super::git_run::clip;
use super::project_repo::normalize_rel;
use crate::Error;

impl CampaignManager {
    /// Why an admitted-or-refused receipt counts against the run, if it does.
    pub(crate) fn refused_proof(
        &self,
        decision: Option<&EvidenceDecision>,
        what: &str,
    ) -> Option<JsString> {
        let Some(EvidenceDecision::Refused { refusal, detail }) = decision else {
            return None;
        };
        if *refusal == EvidenceRefusal::EvidenceMissing {
            // A producer this deployment knows to stamp receipts sent none.
            return self.receipts_expected.then(|| {
                format!("the {what} producer returned no receipt, and this deployment's producers emit one — nothing binds its answer to the run").as_str().into()
            });
        }
        let mut out = JsString::from(
            format!("the {what} receipt was refused ({}): ", refusal.as_str()).as_str(),
        );
        out.push(detail);
        Some(out)
    }

    /// Whether the bytes of the verdict this run wrote still match the admitted receipt.
    pub(crate) fn verdict_disagrees_with_receipt(
        &self,
        decision: Option<&EvidenceDecision>,
        verdict: Option<&PlaythroughEvidence>,
        reads_from: Option<&str>,
    ) -> Result<Option<JsString>, Error> {
        let reads_from = reads_from.unwrap_or(PLAYER_PLAYTHROUGH_VERDICT_REL);
        let Some(EvidenceDecision::Admitted { record, .. }) = decision else {
            return Ok(None);
        };
        let field = |key: &str| match record.payload.as_ref().and_then(|p| p.get(key)) {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        };
        let (Some(rel), Some(stated)) = (field("verdictPath"), field("verdictSha256")) else {
            return Ok(Some(
                format!("the producer's receipt was admitted but names no verdict digest — nothing authenticates the bytes at {reads_from} as this run's").as_str().into(),
            ));
        };
        let same = normalize_rel(&rel.to_string_lossy())? == normalize_rel(reads_from)?;
        if !same {
            let mut out = JsString::from("the producer's receipt measured ");
            out.push(&rel);
            out.push(&format!(", and this delivery reads {reads_from} — the bytes it authenticated are not the bytes being judged").as_str().into());
            return Ok(Some(out));
        }
        let Some(now) = verdict.and_then(|v| v.bytes_sha256.as_deref()) else {
            return Ok(None);
        };
        if stated == now {
            return Ok(None);
        }
        let mut out = JsString::from(
            format!("the play-through verdict at {reads_from} is not the file the producer wrote (its receipt names ").as_str(),
        );
        out.push(&clip_units(&stated, 12));
        out.push(
            &format!(", the file reads {})", clip(now, 12).to_string_lossy())
                .as_str()
                .into(),
        );
        Ok(Some(out))
    }

    /// A passing verdict written by a run that then reported failure.
    pub(crate) fn green_verdict_after_failure(
        &self,
        verdict: &PlaythroughEvidence,
        failure: Option<&JsString>,
    ) -> Option<JsString> {
        let failure = failure?;
        if !verdict.found || verdict.ok != Some(true) {
            return None;
        }
        let mut out = JsString::from("the run reported failure after writing a passing verdict: ");
        out.push(&clip_units(failure, 200));
        Some(out)
    }
}

fn clip_units(text: &JsString, units: i64) -> JsString {
    text.slice(0, Some(units))
}
