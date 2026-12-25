//! The checks: who wrote them and the files that hold them.

use sb_js::JsString;

use crate::campaign::model::text_enum;

text_enum!(
    /// Whether the check's writer is a model that did not work on the milestone.
    WriterIndependence {
        DifferentModel => "different-model",
        SameModel => "same-model",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceWriter {
    pub provider: String,
    pub model: String,
    pub independence: WriterIndependence,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceTestRef {
    pub rid: String,
    pub test_name: String,
    pub body_sha: String,
    /// The framework constructs this test's own body names.
    pub constructs: Option<Vec<String>>,
    /// Set when this test was written by another call than the file's.
    pub writer: Option<AcceptanceWriter>,
    /// The writer's parts as it returned them.
    pub check: Option<AcceptanceCheckBody>,
}

/// One acceptance file.
#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceSource {
    pub milestone_id: String,
    /// Project-relative, under `ACCEPTANCE_DIR`.
    pub path: String,
    pub sha256: String,
    pub source: JsString,
    pub writer: AcceptanceWriter,
    /// How many times the system has rewritten this file.
    pub revisions: f64,
    pub tests: Vec<AcceptanceTestRef>,
}

/// A compile error the run attributed to an acceptance file.
#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceCompileError {
    pub path: JsString,
    pub line: Option<f64>,
    pub code: Option<JsString>,
    pub message: JsString,
}

/// A test body as the writer returns it; the system wraps it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AcceptanceCheckBody {
    pub rid: String,
    pub setup: Option<JsString>,
    pub act: Option<JsString>,
    /// For constant and range rows: the expression the system asserts.
    pub observe: Option<JsString>,
    pub body: Option<JsString>,
}
