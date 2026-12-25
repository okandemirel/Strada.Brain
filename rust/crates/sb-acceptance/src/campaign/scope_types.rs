//! `campaign/scope-types.ts`: the scope gate's contracts. Types and pure constants only.

mod types;

pub use sb_config::config::scope_gate_mode::{
    DEFAULT_SCOPE_GATE_MODE, SCOPE_GATE_ENV, SCOPE_GATE_MODES, ScopeGate, ScopeGateMode,
    parse_scope_gate_mode,
};
pub use sb_values::campaign::scope_types::ACCEPTANCE_DIR;

pub use types::check::*;
pub use types::judge::*;
pub use types::ledger::*;
pub use types::record::*;
pub use types::run::*;
pub use types::writer::*;

/// Every acceptance test the system writes lives in this namespace (`Strada.Acceptance.<Mid>`).
pub const ACCEPTANCE_TEST_NAMESPACE: &str = "Strada.Acceptance";

/// The NUnit category on every acceptance fixture.
pub const ACCEPTANCE_TEST_CATEGORY: &str = "StradaAcceptance";

/// A full NUnit test name that belongs to the system's acceptance tests.
pub fn is_acceptance_test_name(full_name: &str) -> bool {
    let name = sb_js::trim(full_name);
    name.strip_prefix(ACCEPTANCE_TEST_NAMESPACE)
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|rest| !rest.is_empty())
}
