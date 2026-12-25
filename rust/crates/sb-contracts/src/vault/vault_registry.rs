//! `VaultInitState` of `vault/vault-registry.ts`.

use crate::str_union::str_union;

str_union!(VaultInitStatus {
    Indexing = "indexing",
    Ready = "ready",
    Error = "error",
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultInitState {
    pub status: VaultInitStatus,
    pub error: Option<String>,
}
