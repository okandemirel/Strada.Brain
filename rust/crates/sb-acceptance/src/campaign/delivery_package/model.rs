//! The shapes: the facts that go in, and the document that comes out. The document is kept as
//! JSON with its keys in the original's order: it is stored, compared and served as such.

use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_sqlite::DbError;

use crate::campaign::evidence_ledger::LedgerRow;
use crate::campaign::model::{Campaign, CampaignMilestone, CampaignState, PlanCoverage};
use crate::campaign::types::PlayerBuildEvidence;

/// What a call of this module throws.
#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error("{}", .0.message)]
    Js(JsError),
    #[error("{0}")]
    Db(#[from] DbError),
}

impl From<JsError> for DeliveryError {
    fn from(error: JsError) -> Self {
        Self::Js(error)
    }
}

/// The seven things a reviewer needs, in the order they are read.
pub const DELIVERY_PIECE_ORDER: [DeliveryPieceId; 7] = [
    DeliveryPieceId::Diff,
    DeliveryPieceId::Artifact,
    DeliveryPieceId::RunCommand,
    DeliveryPieceId::Playthrough,
    DeliveryPieceId::Checklist,
    DeliveryPieceId::Gaps,
    DeliveryPieceId::Cost,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryPieceId {
    Diff,
    Artifact,
    RunCommand,
    Playthrough,
    Checklist,
    Gaps,
    Cost,
}

impl DeliveryPieceId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Diff => "diff",
            Self::Artifact => "artifact",
            Self::RunCommand => "run-command",
            Self::Playthrough => "playthrough",
            Self::Checklist => "checklist",
            Self::Gaps => "gaps",
            Self::Cost => "cost",
        }
    }
}

/// What is known about one piece. `missing` and `not-measured` never collapse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryPieceState {
    Present,
    Failed,
    Missing,
    NotMeasured,
}

impl DeliveryPieceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Failed => "failed",
            Self::Missing => "missing",
            Self::NotMeasured => "not-measured",
        }
    }
}

/// At most this many checklist/gap items per piece; the rest are counted.
pub const MAX_DELIVERY_ITEMS: usize = 40;
/// At most this many receipt lines.
pub const MAX_DELIVERY_RECEIPTS: usize = 12;
/// At most this many false greens.
pub const MAX_FALSE_GREENS: usize = 30;

/// The campaign fields the package is assembled from.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliveryCampaignFacts {
    pub id: String,
    pub project_root: String,
    pub state: CampaignState,
    pub milestones: Vec<CampaignMilestone>,
    pub created_at: f64,
    pub updated_at: f64,
    pub gdd_path: Option<String>,
    pub pending_coverage_gaps: Option<Vec<JsString>>,
    pub coverage_audit_note: Option<JsString>,
    pub last_error: Option<JsString>,
    pub plan_coverage: Option<PlanCoverage>,
    pub delivery_rounds_total: Option<f64>,
}

impl From<&Campaign> for DeliveryCampaignFacts {
    fn from(c: &Campaign) -> Self {
        Self {
            id: c.id.clone(),
            project_root: c.project_root.clone(),
            state: c.state,
            milestones: c.milestones.clone(),
            created_at: c.created_at,
            updated_at: c.updated_at,
            gdd_path: c.gdd_path.clone(),
            pending_coverage_gaps: c.delivery.pending_coverage_gaps.clone(),
            coverage_audit_note: c.delivery.coverage_audit_note.clone(),
            last_error: c.last_error.clone(),
            plan_coverage: c.plan_coverage.clone(),
            delivery_rounds_total: c.delivery.delivery_rounds_total,
        }
    }
}

impl DeliveryCampaignFacts {
    /// The last milestone, which is the final sprint.
    pub(super) fn final_milestone(&self) -> Option<&CampaignMilestone> {
        self.milestones.last()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeliveryCommit {
    pub sha: JsString,
    pub subject: JsString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryDiffAttribution {
    /// The campaign's own recorded shas.
    Campaign,
    /// Every commit since the sprint's clock started.
    TimeWindow,
}

/// The change the delivery is: commits and the command that shows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeliveryDiffFacts {
    /// The commit history could not be read at all, which is not an empty one.
    pub unreadable: Option<bool>,
    pub range: Option<JsString>,
    pub attribution: Option<DeliveryDiffAttribution>,
    pub commits: Vec<DeliveryCommit>,
    pub files_changed: Option<f64>,
    pub insertions: Option<f64>,
    pub deletions: Option<f64>,
    pub command: Option<JsString>,
    pub note: Option<JsString>,
}

/// The artifact, as the build verdict recorded it and as disk answers now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeliveryArtifactFacts {
    pub verdict: Option<PlayerBuildEvidence>,
    pub on_disk: Option<bool>,
    pub sha256: Option<JsString>,
    pub run_command: Option<JsString>,
    pub note: Option<JsString>,
}

/// `HOW_TO_RUN.md`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeliveryHowToRunFacts {
    pub path: Option<JsString>,
    pub written_at: Option<f64>,
    pub suite_command: Option<JsString>,
    pub note: Option<JsString>,
}

/// The play-through recording: the file, not the verdict about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeliveryRecordingFacts {
    pub path: Option<JsString>,
    pub size_bytes: Option<f64>,
    pub kind: Option<JsString>,
    pub href: Option<JsString>,
    pub note: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeliverySpendFacts {
    pub usd: Option<f64>,
    pub usd_note: Option<JsString>,
    pub duration_ms: Option<f64>,
    pub duration_note: Option<JsString>,
    pub source: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeliveryPackageFacts {
    pub campaign: DeliveryCampaignFacts,
    pub now: Option<f64>,
    pub diff: Option<DeliveryDiffFacts>,
    pub artifact: Option<DeliveryArtifactFacts>,
    pub how_to_run: Option<DeliveryHowToRunFacts>,
    pub recording: Option<DeliveryRecordingFacts>,
    pub spend: Option<DeliverySpendFacts>,
    /// The dispatch ledger for the delivering sprint, already read.
    pub receipts: Option<Vec<LedgerRow>>,
    pub receipts_note: Option<JsString>,
}

impl DeliveryPackageFacts {
    /// Nothing measured: what a caller that passes only the campaign hands in.
    pub fn new(campaign: DeliveryCampaignFacts) -> Self {
        Self {
            campaign,
            now: None,
            diff: None,
            artifact: None,
            how_to_run: None,
            recording: None,
            spend: None,
            receipts: None,
            receipts_note: None,
        }
    }
}

/// The package: `schemaVersion` 1, as `JSON.stringify` writes it.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliveryPackage {
    document: Object,
}

impl DeliveryPackage {
    pub(super) fn from_document(document: Object) -> Self {
        Self { document }
    }

    pub fn document(&self) -> &Object {
        &self.document
    }

    pub fn to_value(&self) -> Value {
        Value::Object(self.document.clone())
    }

    fn text(&self, key: &str) -> Option<&JsString> {
        self.document.get(key).and_then(Value::as_str)
    }

    pub fn campaign_id(&self) -> Option<&JsString> {
        self.text("campaignId")
    }

    pub fn task_id(&self) -> Option<&JsString> {
        self.text("taskId")
    }

    pub fn title(&self) -> Option<&JsString> {
        self.text("title")
    }

    pub fn campaign_state(&self) -> Option<&JsString> {
        self.text("campaignState")
    }
}
