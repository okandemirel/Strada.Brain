//! The scope gate's shared types and the read-only replay.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_acceptance::campaign::acceptance_files::acceptance_fixture_source;
use sb_acceptance::campaign::scope_report::format_rows;
use sb_acceptance::campaign::scope_types::{
    AcceptanceCheckRef, AcceptanceSource, ReasonClass, RequirementRow,
};
use sb_js::JsString;
use sha2::{Digest, Sha256};

use super::CampaignManager;
use crate::Error;

/// Rewrites of one milestone's broken check files before the check is given up.
pub const MAX_CHECK_REPAIRS_PER_MILESTONE: f64 = 2.0;
/// Worker disputes one milestone may send to its checks' writer.
pub const MAX_DISPUTES_PER_MILESTONE: f64 = 3.0;

/// What a compile check answers; `ran: false` means nothing was measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompileVerdict {
    pub ok: bool,
    pub receipt: Option<JsString>,
    pub ran: bool,
    pub errors: Option<f64>,
    pub detail: Option<JsString>,
    pub refused: Option<JsString>,
}

/// Why a row has no usable system check this settle; never charged to the worker.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeFault {
    pub reason_class: ReasonClass,
    pub detail: JsString,
}

/// What writing a milestone's checks left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScopeChecks {
    /// Rows with no check.
    pub faults: HashMap<String, ScopeFault>,
    /// Row id → what would make it observable, in the writer's words.
    pub unbound: Vec<(String, JsString)>,
}

/// The identity of a check file together with the harness it runs on.
pub(crate) fn check_bytes_sha(file: &AcceptanceSource) -> String {
    let text = format!("{}\n{}", file.sha256, acceptance_fixture_source());
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A row's current system test, if it has one.
pub(crate) fn current_test_ref(row: &RequirementRow) -> Option<&AcceptanceCheckRef> {
    row.checks.iter().find(|check| {
        matches!(
            check,
            AcceptanceCheckRef::Test {
                superseded_at_ms: None,
                ..
            }
        )
    })
}

/// The stored acceptance files; damaged bytes are reported, never read as "no checks".
pub(crate) struct AcceptanceSources {
    pub sources: Vec<AcceptanceSource>,
    pub error: Option<String>,
}

impl CampaignManager {
    /// `/campaign rows [milestone]`: the GDD rows of the campaign `findForStatus` picks.
    pub fn describe_rows(
        &self,
        chat_id: Option<&str>,
        milestone_id: Option<&JsString>,
    ) -> Result<Option<JsString>, Error> {
        let Some(campaign) = self.find_for_status(chat_id)? else {
            return Ok(None);
        };
        let milestone = milestone_id.filter(|m| !m.is_empty());
        Ok(Some(format_rows(
            &campaign.campaign,
            milestone,
            self.scope_gate_mode,
        )?))
    }

    pub(crate) fn acceptance_sources_of(&self, campaign_id: &str) -> AcceptanceSources {
        match self.storage.list_acceptance(campaign_id, None) {
            Ok(stored) => AcceptanceSources {
                sources: stored.into_iter().map(|s| s.file).collect(),
                error: None,
            },
            Err(error) => AcceptanceSources {
                sources: Vec::new(),
                error: Some(Error::from(error).message()),
            },
        }
    }
}

// ─── W6-26: `/campaign rejudge`, the read-only replay ───────────────────────────────────────
// Removable as a whole: nothing outside this block calls it but the command handler.
mod rejudge {
    use super::*;

    use sb_acceptance::campaign::scope_report::{
        RecordedTip, RejudgeDeps, format_rejudge, rejudge_campaign,
    };
    use sb_acceptance::campaign::scope_types::GreenIntegrity;
    use sb_values::agents::autonomy::terminal_outcome::system_stamps_in;
    use sb_verify::agents::autonomy::verifier_pipeline::is_terminal_failure_report;

    impl CampaignManager {
        /// Replay the scope judge on every settled milestone. Nothing is stored, sent or
        /// changed.
        pub fn rejudge_by_command(
            &self,
            chat_id: Option<&str>,
            campaign_id: Option<&JsString>,
        ) -> Result<Option<JsString>, Error> {
            let typed = campaign_id
                .map(|id| JsString::from_units(sb_js::trim_units(id.units()).to_vec()))
                .filter(|id| !id.is_empty());
            let id = typed.as_ref().map(JsString::to_string_lossy);
            let campaign = match id.as_deref() {
                Some(id) => self.storage.get(id)?,
                None => self.find_for_status(chat_id)?,
            };
            let Some(campaign) = campaign.filter(|c| self.is_ours(c)) else {
                let head: Vec<u16> = "No campaign ".encode_utf16().collect();
                let tail: Vec<u16> = " on this project.".encode_utf16().collect();
                return Ok(typed
                    .map(|id| JsString::from_units([&head[..], id.units(), &tail[..]].concat())));
            };
            let checks = self.acceptance_sources_of(&campaign.id);
            let judgements = self.storage.list_judgements(&campaign.id, None)?;
            let thrown = RefCell::new(None::<Error>);
            let tip_of = |m: &sb_acceptance::campaign::model::CampaignMilestone| {
                let task_id = m.evidence.task_id.as_deref().filter(|t| !t.is_empty())?;
                let tip = self
                    .task_manager
                    .find_latest_lineage_task(task_id)
                    .and_then(|tip| match tip {
                        Some(tip) => Ok(Some(tip)),
                        None => self.task_manager.get_status(task_id),
                    })
                    .unwrap_or_else(|e| {
                        thrown.borrow_mut().get_or_insert(e.into());
                        None
                    })?;
                Some(RecordedTip {
                    status: tip.status.as_str().to_owned(),
                    result: tip.result,
                    run_integrity: tip.verification.and_then(|v| v.run_integrity).map(|r| {
                        let mut integrity = GreenIntegrity::from(r.run);
                        integrity.infrastructure_errors = r.infrastructure_errors;
                        integrity
                    }),
                })
            };
            let stamps_in = |text: &JsString| {
                system_stamps_in(Some(text))
                    .into_iter()
                    .map(Some)
                    .collect::<Vec<_>>()
            };
            let prose_failure = |text: &JsString| {
                is_terminal_failure_report(Some(text), true).unwrap_or_else(|e| {
                    thrown.borrow_mut().get_or_insert(e.into());
                    false
                })
            };
            let judged = rejudge_campaign(
                &campaign.campaign,
                &RejudgeDeps {
                    judgements: &judgements,
                    sources: &checks.sources,
                    tip_of: &tip_of,
                    stamps_in: &stamps_in,
                    prose_failure: &prose_failure,
                    mode: self.scope_gate_mode,
                },
            );
            if let Some(error) = thrown.into_inner() {
                return Err(error);
            }
            let mut text = format_rejudge(&campaign.id, &judged)?;
            if let Some(error) = checks.error.filter(|e| !e.is_empty()) {
                text.push_str(&format!(
                    "\n⚠️ The stored acceptance checks could not be read: {error}"
                ));
            }
            Ok(Some(text))
        }
    }
}
