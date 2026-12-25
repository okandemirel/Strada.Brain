//! One acceptance run.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;

use super::check::AcceptanceCompileError;
use crate::campaign::model::text_enum;

text_enum!(
    /// Why a run was not admitted as evidence.
    AcceptanceRefusalKind {
        NoRunner => "no-runner",
        NoAssembly => "no-assembly",
        Lock => "lock",
        NoRecord => "no-record",
        ForeignRecord => "foreign-record",
        CountMismatch => "count-mismatch",
        Skipped => "skipped",
        TreeMoved => "tree-moved",
        RunnerError => "runner-error",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceRefusal {
    pub kind: AcceptanceRefusalKind,
    pub detail: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceFailure {
    pub name: JsString,
    pub message: JsString,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AcceptanceRunResult {
    pub admitted: bool,
    pub refusal: Option<AcceptanceRefusal>,
    pub run_id: Option<String>,
    /// The committed revision the run measured.
    pub revision: String,
    /// The full test names the run was asked for.
    pub expected: Vec<JsString>,
    pub total: Option<f64>,
    pub failed_names: Vec<JsString>,
    /// Failures the run counted that no name accounts for.
    pub unattributed: f64,
    pub flaky: Vec<JsString>,
    pub acceptance_compile_errors: Vec<AcceptanceCompileError>,
    /// Acceptance files that differed from the stored bytes, and were restored.
    pub tamper: Vec<String>,
    /// Failure messages parsed from the run's output.
    pub failures: Vec<AcceptanceFailure>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SuiteFilter {
    pub test_filter: Option<String>,
    pub categories: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SuiteAnswer {
    pub receipt: Option<JsString>,
    pub detail: Option<JsString>,
    pub content: Option<JsString>,
}

/// What runs a filtered acceptance batch under a ticket the campaign issued.
pub type AcceptanceSuiteRunner =
    Rc<dyn Fn(String, String, SuiteFilter) -> LocalFuture<'static, Result<SuiteAnswer, AppError>>>;
