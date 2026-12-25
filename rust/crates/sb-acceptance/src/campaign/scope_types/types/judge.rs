//! The judge's input and verdict. The input is stored whole with each judgement, so it holds
//! what a stored one may lack: no integrity, no gate, no readable terminal key.

use sb_js::JsString;
use sb_values::agents::autonomy::terminal_key::{RunIntegrity, RunIntegritySource, TerminalKey};

use super::check::AcceptanceSource;
use super::ledger::{RequirementRow, RowResult};
use super::run::AcceptanceRunResult;
use crate::campaign::model::text_enum;
use crate::campaign::scope_types::ScopeGateMode;

text_enum!(
    /// red: charged after the first free bounce. unmeasurable: never charged.
    ReasonClass {
        Red => "red",
        Unmeasurable => "unmeasurable",
        CheckFault => "check-fault",
    }
);

text_enum!(GreenReasonCode {
    CompileNotRun => "compile-not-run",
    CompileFailed => "compile-failed",
    Tamper => "tamper",
    RunNotAdmitted => "run-not-admitted",
    RowFailing => "row-failing",
    Regression => "regression",
    RowNotRun => "row-not-run",
    RowNoCheck => "row-no-check",
    RowCheckFault => "row-check-fault",
    RowFlaky => "row-flaky",
    RowUnmeasured => "row-unmeasured",
    RowUnbound => "row-unbound",
    Terminal => "terminal",
    GateFailed => "gate-failed",
    ProseFailure => "prose-failure",
});

#[derive(Clone, Debug, PartialEq)]
pub struct GreenReason {
    pub reason_class: ReasonClass,
    pub code: GreenReasonCode,
    /// One sentence for the report and the bounce text.
    pub detail: JsString,
    pub rid: Option<String>,
    pub test_name: Option<String>,
    pub terminal: Option<TerminalKey>,
}

text_enum!(
    /// The four completion gates, by their milestone flag names.
    CompletionGate {
        VisualEvidence => "visualEvidence",
        NoWork => "noWork",
        Art => "art",
        ProsOnly => "prosOnly",
    }
);

text_enum!(GateOutcome { Pass => "pass", Fail => "fail", NotArmed => "not-armed" });

/// Each gate's outcome; `None` where none was recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gates {
    pub visual_evidence: Option<GateOutcome>,
    pub no_work: Option<GateOutcome>,
    pub art: Option<GateOutcome>,
    pub pros_only: Option<GateOutcome>,
}

impl Gates {
    pub fn get(&self, gate: CompletionGate) -> Option<GateOutcome> {
        match gate {
            CompletionGate::VisualEvidence => self.visual_evidence,
            CompletionGate::NoWork => self.no_work,
            CompletionGate::Art => self.art,
            CompletionGate::ProsOnly => self.pros_only,
        }
    }
}

text_enum!(
    /// proven: rows passed. vacuous: the milestone owns no rows and passed everything else.
    GreenBasis { Proven => "proven", Vacuous => "vacuous" }
);

#[derive(Clone, Debug, PartialEq)]
pub struct CompileMeasure {
    pub ran: bool,
    pub ok: bool,
    pub detail: Option<JsString>,
}

/// How the run ended, as the input holds it. `terminal_keys` keeps only the keys it could read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GreenIntegrity {
    pub terminal_keys: Vec<TerminalKey>,
    pub worst: Option<TerminalKey>,
    pub source: Option<RunIntegritySource>,
    pub worker_models: Vec<String>,
    /// How many `error` keys the machinery threw, when the settle counted it.
    pub infrastructure_errors: Option<f64>,
}

impl From<RunIntegrity> for GreenIntegrity {
    fn from(run: RunIntegrity) -> Self {
        GreenIntegrity {
            terminal_keys: run.terminal_keys,
            worst: Some(run.worst),
            source: Some(run.source),
            worker_models: run.worker_models,
            infrastructure_errors: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unbound {
    pub missing_observable: JsString,
    pub told: bool,
}

/// Everything the pure judge reads.
#[derive(Clone, Debug, PartialEq)]
pub struct GreenInput {
    pub milestone_id: String,
    pub mode: ScopeGateMode,
    /// The committed revision the measurement was taken on.
    pub revision: String,
    pub compile: CompileMeasure,
    /// Acceptance files restored in this settle.
    pub tamper: Vec<String>,
    /// Rows this milestone owns that a test decides.
    pub own: Vec<RequirementRow>,
    /// Rows that passed before and must still pass.
    pub regression: Vec<RequirementRow>,
    /// This measurement's outcome per row id, in the order the rows were measured: the stored
    /// input's hash covers it.
    pub results: Vec<(String, RowResult)>,
    /// Absent when no run was attempted.
    pub run: Option<AcceptanceRunResult>,
    pub sources: Vec<AcceptanceSource>,
    pub integrity: Option<GreenIntegrity>,
    pub gates: Gates,
    pub prose_failure: bool,
    /// Rows the test writer could not observe through the public surface, in the writer's order.
    pub unbound: Option<Vec<(String, Unbound)>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Judgement {
    Green {
        basis: GreenBasis,
        caveats: Vec<JsString>,
    },
    NotGreen {
        state: ReasonClass,
        reasons: Vec<GreenReason>,
    },
}
