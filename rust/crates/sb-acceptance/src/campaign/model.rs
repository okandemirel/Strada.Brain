//! `campaign/types.ts`: the campaign aggregate. A milestone is its spec, its status, what its
//! attempts left and the budgets its gates spent; a campaign's delivery counters are one record.
//! Whoever stores these keeps the flat keys of the original. Stored rows may also carry
//! `reconcileDeferred`, `acceptanceFile` and `timeBoxSplitFrom`, which nothing here reads.

use sb_js::JsString;
use sb_js::json::Value;

use super::device_run::DeviceRunEvidence;
use super::scope_types::{
    JudgementBasis, ParkedRecord, RequirementLedger, ScopeVerdictRecord, WriterRepairs,
};
use super::types::{PlayerBuildEvidence, PlaythroughEvidence};
use super::visual_conformance::VisualAcceptance;

/// An enum whose values are the original's strings.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }

            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($text => Some($name::$variant),)+
                    _ => None,
                }
            }
        }
    };
}
pub(crate) use text_enum;

text_enum!(
    /// drafting-gdd and awaiting-approval (idea mode), planning, executing; then terminal.
    CampaignState {
        DraftingGdd => "drafting-gdd",
        AwaitingApproval => "awaiting-approval",
        Planning => "planning",
        Executing => "executing",
        Done => "done",
        Failed => "failed",
        Cancelled => "cancelled",
    }
);

pub const ACTIVE_CAMPAIGN_STATES: [CampaignState; 4] = [
    CampaignState::DraftingGdd,
    CampaignState::AwaitingApproval,
    CampaignState::Planning,
    CampaignState::Executing,
];

text_enum!(MilestoneStatus {
    Pending => "pending",
    Running => "running",
    Green => "green",
    Failed => "failed",
});

text_enum!(TestRunSource { Nunit => "nunit", Prose => "prose" });

text_enum!(
    /// What the capture scan found when the milestone went green.
    VisualEvidence {
        Observed => "observed",
        NoneGateNotDemanded => "none-gate-not-demanded",
        NoneGateSpent => "none-gate-spent",
    }
);

text_enum!(
    /// Which door a campaign came through.
    StartedFrom {
        Idea => "idea",
        NamedDesign => "named-design",
        ConfirmedDesign => "confirmed-design",
    }
);

text_enum!(GateMode { Shadow => "shadow", On => "on" });

/// What one target's player run showed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerRun {
    pub target: Option<JsString>,
    /// The artifact this target's run played.
    pub artifact_path: Option<JsString>,
    pub ok: bool,
    pub detail: JsString,
    pub evidence: Option<PlaythroughEvidence>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompileVerdict {
    pub ok: bool,
    pub ran: bool,
    pub errors: Option<f64>,
    pub detail: Option<JsString>,
    /// The verifier's receipt, stored with what it answered.
    pub receipt: Option<JsString>,
    pub refused: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlaceholderArt {
    pub sprites: f64,
    pub placeholders: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BudgetWait {
    pub clock: f64,
    pub task_id: String,
    pub seen_at: f64,
    pub waited_ms: f64,
}

/// What a sprint is: set when the ladder is built or a sprint is added to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MilestoneSpec {
    /// Stable id inside the campaign ("m1", "m2", ...).
    pub id: String,
    pub title: JsString,
    /// The full self-contained sprint kick prompt.
    pub prompt: JsString,
    /// For a coverage-remediation sprint, the requirement it exists to close, in full.
    pub coverage_gap: Option<JsString>,
    /// Set on a coverage sprint an audit created.
    pub from_audit: Option<bool>,
    pub covered_sections: Option<Vec<JsString>>,
    pub deliverables: Option<Vec<JsString>>,
    /// Whether the planner's own prompt demanded a captured frame.
    pub visual_gate_armed: Option<bool>,
    /// The requirement rows this milestone owns, in GDD order.
    pub requirement_ids: Option<Vec<String>>,
}

/// What the milestone's attempts left behind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttemptEvidence {
    pub task_id: Option<String>,
    /// Every task this milestone has owned, newest last.
    pub task_ids: Option<Vec<String>>,
    pub result_excerpt: Option<JsString>,
    pub commit_note: Option<JsString>,
    /// The full shas this milestone's own commits landed as, oldest first.
    pub commits: Option<Vec<String>>,
    pub capability_gap: Option<JsString>,
    pub test_verdict: Option<JsString>,
    /// Whether that verdict came from the whole suite.
    pub test_verdict_unfiltered: Option<bool>,
    pub test_run_source: Option<TestRunSource>,
    pub suite_run_missing: Option<JsString>,
    pub test_failures: Option<Vec<JsString>>,
    pub test_failures_omitted: Option<f64>,
    pub coverage_closed: Option<bool>,
    pub coverage_closed_revision: Option<String>,
    pub coverage_judged_at_ms: Option<f64>,
    pub delivery_failure_kinds: Option<Vec<String>>,
    pub player_runs_by_target: Option<Vec<PlayerRun>>,
    pub placeholder_art_at_start: Option<PlaceholderArt>,
    pub compile_verdict: Option<CompileVerdict>,
    pub build_verdict: Option<PlayerBuildEvidence>,
    /// The project's own build target, kept once a phone build was made beside it.
    pub project_build_target: Option<JsString>,
    pub asset_sourcing_blind: Option<JsString>,
    pub asset_sourcing_blind_told: Option<bool>,
    pub visual_evidence: Option<VisualEvidence>,
    pub delivery_proofs_missing: Option<Vec<JsString>>,
    pub scene_hygiene_unresolved: Option<JsString>,
    pub structure_findings: Option<Vec<JsString>>,
    pub structure_refused: Option<bool>,
    /// The rendered look-vs-GDD block of rows written before the verdict existed.
    pub visual_conformance: Option<JsString>,
    pub visual_verdict: Option<VisualAcceptance>,
    pub playthrough_verdict: Option<PlaythroughEvidence>,
    /// What the proven mobile build did on a device.
    pub device_runs: Option<Vec<DeviceRunEvidence>>,
    pub player_playthrough: Option<PlaythroughEvidence>,
    pub gdd_claims: Option<Vec<JsString>>,
    /// When this milestone's current run began (epoch ms).
    pub started_at_ms: Option<f64>,
    /// When the current attempt was submitted.
    pub attempt_started_at_ms: Option<f64>,
    /// The rows the current attempt's prompt was built with.
    pub prompted_requirement_ids: Option<Vec<String>>,
    pub scope_verdict: Option<ScopeVerdictRecord>,
    pub parked: Option<ParkedRecord>,
    pub judgement_basis: Option<JudgementBasis>,
}

/// What the gates and retries have spent on the milestone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GateBudgets {
    /// One retry is automatic; the second failure fails the campaign.
    pub attempts: f64,
    pub reconcile_deferred_since: Option<f64>,
    pub visual_evidence_bounced: Option<bool>,
    pub art_bounced: Option<bool>,
    pub no_work_bounced: Option<bool>,
    pub pros_only_bounced: Option<bool>,
    pub delivery_verification_bounced: Option<bool>,
    pub delivery_verification_bounces: Option<f64>,
    pub scene_hygiene_bounces: Option<f64>,
    pub visual_mismatch_bounces: Option<f64>,
    pub budget_wait: Option<BudgetWait>,
    pub time_box_escalations: Option<f64>,
    pub scope_bounces: Option<f64>,
    pub writer_repairs: Option<WriterRepairs>,
    pub scope_resubmits: Option<f64>,
}

/// The stored entry a milestone was read from. The original's milestone IS that object, so a save
/// writes what changed over it, whatever values of another type it holds and wherever the ladder
/// has moved it. It says nothing of what the milestone is, so all of them compare equal.
#[derive(Clone, Debug, Default)]
pub struct StoredEntry(pub Option<std::sync::Arc<Value>>);

impl PartialEq for StoredEntry {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CampaignMilestone {
    pub spec: MilestoneSpec,
    pub status: MilestoneStatus,
    pub evidence: AttemptEvidence,
    pub budgets: GateBudgets,
    pub stored: StoredEntry,
}

impl CampaignMilestone {
    /// `milestone.title ?? undefined`: the title, unless the stored entry has none.
    pub fn held_title(&self) -> Option<JsString> {
        let held = self
            .stored
            .0
            .as_deref()
            .and_then(|entry| entry.get("title"));
        let absent = matches!(held, None | Some(Value::Null | Value::Undefined));
        (self.stored.0.is_none() || !absent).then(|| self.spec.title.clone())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanCoverage {
    pub covered: f64,
    pub total: f64,
    pub uncovered: Vec<JsString>,
    pub excluded: Vec<JsString>,
    pub min_milestones: f64,
    pub max_milestones: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewGate {
    /// Each names a row, and its reason cut at a length in UTF-16 units.
    pub reopened: Vec<JsString>,
    pub added: Vec<JsString>,
    /// A record a review just made lists `mode` first; one read from storage lists it last.
    pub mode_first: bool,
    pub disclosed: Vec<JsString>,
    pub mode: Option<GateMode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IndependentReview {
    pub ok: bool,
    pub model: String,
    pub text: JsString,
    pub ms: f64,
    pub error: Option<JsString>,
    pub gate: Option<ReviewGate>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtifactPerf {
    pub avg_fps: Option<f64>,
    pub worst_frame_ms: Option<f64>,
    pub boot_seconds: Option<f64>,
}

/// Session coverage accumulated across runs. The maps keep insertion order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VerifiedSessions {
    pub artifact: String,
    pub indices: Vec<f64>,
    pub by_artifact: Option<Vec<(String, Vec<f64>)>>,
    pub catalogue_by_artifact: Option<Vec<(String, f64)>>,
    pub perf_by_artifact: Option<Vec<(String, ArtifactPerf)>>,
}

/// What the delivery rounds have found and spent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeliveryState {
    pub unmeasurable_revives: Option<f64>,
    pub implementation_revives: Option<f64>,
    /// Coverage gaps the audit named and no round has scheduled yet.
    pub pending_coverage_gaps: Option<Vec<JsString>>,
    pub delivery_revives: Option<f64>,
    pub delivery_rounds_total: Option<f64>,
    pub delivery_proofs_signature: Option<JsString>,
    pub delivery_reported: Option<bool>,
    pub independent_review: Option<IndependentReview>,
    pub coverage_audit_note: Option<JsString>,
    /// Derived at load, never a column.
    pub coverage_queue_unreadable: Option<bool>,
    pub verified_sessions: Option<VerifiedSessions>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Campaign {
    pub id: String,
    pub chat_id: String,
    pub channel_type: String,
    pub user_id: String,
    pub conversation_id: Option<String>,
    pub project_root: String,
    pub state: CampaignState,
    /// Raw idea text (idea mode).
    pub idea_text: Option<JsString>,
    pub started_from: Option<StartedFrom>,
    /// Project-relative path to the GDD once known.
    pub gdd_path: Option<String>,
    pub gdd_to_confirm: Option<bool>,
    pub plan_coverage: Option<PlanCoverage>,
    pub gdd_text: Option<JsString>,
    /// sha256 of the approved document.
    pub gdd_sha256: Option<String>,
    pub gdd_revision: Option<f64>,
    pub draft_task_id: Option<String>,
    pub draft_attempts: f64,
    pub draft_deferred_since: Option<f64>,
    pub milestones: Vec<CampaignMilestone>,
    /// Index into milestones of the current/next work item.
    pub current_milestone: f64,
    pub created_at: f64,
    pub updated_at: f64,
    pub last_error: Option<JsString>,
    pub auto_revive_at: Option<f64>,
    pub stop_requested_at: Option<f64>,
    pub stop_generation: Option<f64>,
    pub requirements: Option<RequirementLedger>,
    /// Derived at load, never a column.
    pub requirements_unreadable: Option<bool>,
    /// Derived at load from the ledger rows whose status is `check-fault`.
    pub check_faults: Option<Vec<String>>,
    /// When the scope gate first decided for this campaign (epoch ms).
    pub scope_gate_since: Option<f64>,
    pub delivery: DeliveryState,
}
