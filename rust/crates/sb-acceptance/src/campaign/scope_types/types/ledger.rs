//! The requirement ledger.

use sb_js::JsString;
use sb_js::json::Value;

use crate::campaign::gdd_claims::ClaimKind;
use crate::campaign::model::text_enum;

text_enum!(
    /// What a row is. `aspiration` is excluded and disclosed; `judgement` never blocks.
    RequirementKind {
        Rule => "rule",
        Constant => "constant",
        Range => "range",
        Input => "input",
        Flow => "flow",
        Screen => "screen",
        Claim => "claim",
        Aspiration => "aspiration",
        Judgement => "judgement",
    }
);

pub const REQUIREMENT_KINDS: [RequirementKind; 9] = [
    RequirementKind::Rule,
    RequirementKind::Constant,
    RequirementKind::Range,
    RequirementKind::Input,
    RequirementKind::Flow,
    RequirementKind::Screen,
    RequirementKind::Claim,
    RequirementKind::Aspiration,
    RequirementKind::Judgement,
];

text_enum!(RequirementStatus {
    Open => "open",
    Passing => "passing",
    Failing => "failing",
    CheckFault => "check-fault",
    Unmeasured => "unmeasured",
    Excluded => "excluded",
    Waived => "waived",
});

pub const REQUIREMENT_STATUSES: [RequirementStatus; 7] = [
    RequirementStatus::Open,
    RequirementStatus::Passing,
    RequirementStatus::Failing,
    RequirementStatus::CheckFault,
    RequirementStatus::Unmeasured,
    RequirementStatus::Excluded,
    RequirementStatus::Waived,
];

text_enum!(
    /// Where a row came from.
    RequirementSource {
        Extracted => "extracted",
        LlmAdded => "llm-added",
        AuditAdded => "audit-added",
        ReviewAdded => "review-added",
    }
);

/// Bounds code parsed out of the GDD. An absent `lo`/`hi`/flag is an absent key.
#[derive(Clone, Debug, PartialEq)]
pub enum RequirementBounds {
    Exact {
        value: f64,
        tolerance: f64,
        unit: Option<JsString>,
    },
    Range {
        lo: Option<f64>,
        hi: Option<f64>,
        lo_exclusive: Option<bool>,
        hi_exclusive: Option<bool>,
        unit: Option<JsString>,
        /// The object holds `hi` before `lo`: a claim whose maximum was read first.
        hi_first: bool,
    },
}

text_enum!(OwnershipReason {
    CoveredSection => "covered-section",
    SectionReference => "section-reference",
    FinalMilestone => "final-milestone",
    TimeBoxSplit => "time-box-split",
});

#[derive(Clone, Debug, PartialEq)]
pub struct RowOwnership {
    pub milestone_id: String,
    pub reason: OwnershipReason,
    /// What matched: the heading, the `§` reference, the milestone it was split from.
    pub detail: Option<JsString>,
    pub at_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowWaiver {
    pub user_id: String,
    pub at_ms: f64,
    pub reason: JsString,
}

/// What decides a row.
#[derive(Clone, Debug, PartialEq)]
pub enum AcceptanceCheckRef {
    Test {
        /// The full NUnit name the system chose.
        test_name: String,
        /// Project-relative path of the acceptance file that holds it.
        path: String,
        /// sha256 of the body the writer returned.
        body_sha: String,
        /// The framework constructs this check's own body names.
        constructs: Option<Vec<String>>,
        /// When a later test replaced this one.
        superseded_at_ms: Option<f64>,
        /// Why the independent review called it weak.
        weak: Option<JsString>,
    },
    Scenario {
        requirement: JsString,
    },
    Claim {
        claim_kind: ClaimKind,
    },
}

text_enum!(RowOutcome {
    Pass => "pass",
    Fail => "fail",
    Flaky => "flaky",
    NotRun => "not-run",
    CheckFault => "check-fault",
    Unmeasured => "unmeasured",
});

#[derive(Clone, Debug, PartialEq)]
pub struct RowResult {
    /// The project revision this was measured on.
    pub revision: String,
    pub run_id: Option<String>,
    pub at_ms: f64,
    pub outcome: RowOutcome,
    /// What the run said.
    pub detail: JsString,
    pub compiled_before: Option<bool>,
    /// The system's bytes the check last compiled from.
    pub check_sha: Option<String>,
    /// The body sha of the check this row last passed with.
    pub passed_with: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowSpan {
    /// UTF-16 offsets in the approved GDD text, end exclusive.
    pub start: f64,
    pub end: f64,
}

/// The value a row was read from. The original's row is that object, so its key order (and the
/// keys nothing here reads) is part of what it writes again. It does not take part in equality.
#[derive(Clone, Debug, Default)]
pub struct StoredRow(pub Option<Box<Value>>);

impl PartialEq for StoredRow {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl StoredRow {
    /// `delete row[key]`: a later assignment of the key puts it at the end.
    pub fn forget(&mut self, key: &str) {
        if let Some(Value::Object(object)) = self.0.as_deref_mut() {
            object.remove(key);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequirementRow {
    /// The requirement's identity (`req-<ordinal>-<fingerprint>`).
    pub rid: String,
    /// The text with its identity tail, as the coverage queue stores it.
    pub encoded: JsString,
    /// The GDD's own label, when it has one.
    pub label: Option<JsString>,
    /// The GDD's words, verbatim.
    pub text: JsString,
    /// The innermost heading the row sits under.
    pub section: JsString,
    /// The heading path, outermost first.
    pub section_path: Option<Vec<JsString>>,
    /// The heading's number ("7.4"), when it has one.
    pub section_number: Option<JsString>,
    /// 1-based line in the approved GDD text.
    pub line: f64,
    pub span: RowSpan,
    pub kind: RequirementKind,
    pub source: RequirementSource,
    pub bounds: Option<RequirementBounds>,
    /// The milestone that owns it now.
    pub owner: Option<String>,
    /// Every owner it has had, oldest first.
    pub ownership: Vec<RowOwnership>,
    pub status: RequirementStatus,
    pub excluded_because: Option<JsString>,
    pub waiver: Option<RowWaiver>,
    pub checks: Vec<AcceptanceCheckRef>,
    pub last: Option<RowResult>,
    pub gdd_sha256: String,
    pub gdd_revision: f64,
    pub stored: StoredRow,
}

/// A numbered series the GDD defines only in part.
#[derive(Clone, Debug, PartialEq)]
pub struct NumberingGap {
    pub series: JsString,
    pub missing: Vec<JsString>,
    pub detail: JsString,
}

/// Rows past the extraction caps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequirementOverflow {
    pub count: f64,
    pub sections: Vec<JsString>,
}

/// `version` is always 1.
#[derive(Clone, Debug, PartialEq)]
pub struct RequirementLedger {
    pub version: f64,
    pub gdd_sha256: String,
    pub gdd_revision: f64,
    pub extracted_at_ms: f64,
    pub rows: Vec<RequirementRow>,
    pub overflow: RequirementOverflow,
    pub numbering_gaps: Vec<NumberingGap>,
    /// Rows the add-only LLM pass contributed.
    pub llm_added: f64,
    /// The GDD revision the add-only pass last read.
    pub model_pass_revision: Option<f64>,
}
