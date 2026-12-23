//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum VaultInitStateStatus {
    Indexing,
    Ready,
    Error,
}

#[derive(Clone)]
pub struct VaultInitState {
    pub status: crate::vault_vault_registry::VaultInitStateStatus,
    pub error: Option<String>,
}
