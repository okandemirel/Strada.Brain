//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum RunEvidenceChanged {
    Unknown,
    Yes,
    No,
}

#[derive(Clone)]
pub struct RunEvidence {
    pub admits: bool,
    pub undone: bool,
    pub changed: crate::agents_providers_selection_run_evidence::RunEvidenceChanged,
    pub claims: bool,
}
