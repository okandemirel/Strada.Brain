//! The test writer's contract.

use sb_contracts::AppError;
use sb_js::JsString;

use super::check::{
    AcceptanceCheckBody, AcceptanceCompileError, AcceptanceSource, AcceptanceWriter,
};
use super::ledger::RequirementRow;
use crate::campaign::model::text_enum;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AcceptanceWriteContext {
    pub milestone_id: String,
    /// Models that worked on the milestone.
    pub worker_models: Vec<String>,
    /// What the system's test harness offers.
    pub harness_doc: JsString,
    /// Public type and member signatures of the project.
    pub surface_digest: JsString,
    /// The most model calls this request may spend.
    pub max_calls: Option<f64>,
    /// The ledger rows a file's tests check.
    pub rows: Option<Vec<RequirementRow>>,
}

/// A row the writer could not observe through the public surface.
#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceUnbound {
    pub rid: String,
    pub missing_observable: JsString,
}

text_enum!(
    /// Why the writer returned no usable check for a row.
    AcceptanceWriteFaultCause {
        NoWriter => "no-writer",
        CallFailed => "call-failed",
        Unparseable => "unparseable",
        Missing => "missing",
        Lint => "lint",
        Budget => "budget",
        NoRow => "no-row",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct AcceptanceWriteFault {
    pub rid: String,
    pub cause: AcceptanceWriteFaultCause,
    pub problems: Vec<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AcceptanceWriteResult {
    pub checks: Vec<AcceptanceCheckBody>,
    pub unbound: Vec<AcceptanceUnbound>,
    /// Rows that got neither a check nor an unbound answer.
    pub faulted: Vec<AcceptanceWriteFault>,
    pub writer: Option<AcceptanceWriter>,
    /// Model calls this request spent.
    pub calls: f64,
    pub disclosure: Option<JsString>,
}

/// The test writer.
#[async_trait::async_trait(?Send)]
pub trait AcceptanceAuthorLike {
    async fn write(
        &self,
        rows: &[RequirementRow],
        ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError>;
    async fn regenerate(
        &self,
        row: &RequirementRow,
        problems: &[JsString],
        ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError>;
    async fn repair_compile(
        &self,
        file: &AcceptanceSource,
        errors: &[AcceptanceCompileError],
        ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError>;
    async fn rebind(
        &self,
        row: &RequirementRow,
        body: &JsString,
        surface: &JsString,
        ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError>;
    async fn revise(
        &self,
        row: &RequirementRow,
        body: &JsString,
        reason: &JsString,
        failure_message: &JsString,
        ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError>;
    /// One line naming the configured writer.
    fn describe(&self) -> String;
}
