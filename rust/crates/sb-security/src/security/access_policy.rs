//! `src/security/access-policy.ts`: who an allowlist lets in.

use std::collections::HashSet;
use std::hash::Hash;

/// What an empty allowlist means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyAllowlistMode {
    Open,
    Closed,
}

pub fn is_allowed_by_single_id_policy<T: Eq + Hash>(
    subject_id: &T,
    allowlist: &HashSet<T>,
    empty_allowlist_mode: EmptyAllowlistMode,
) -> bool {
    if allowlist.is_empty() {
        return empty_allowlist_mode == EmptyAllowlistMode::Open;
    }
    allowlist.contains(subject_id)
}

pub fn is_allowed_by_any_of_policy<S: Eq + Hash, A: Eq + Hash>(
    subject_id: &S,
    subject_allowlist: &HashSet<S>,
    attributes: &[A],
    attribute_allowlist: &HashSet<A>,
    empty_allowlist_mode: EmptyAllowlistMode,
) -> bool {
    if subject_allowlist.is_empty() && attribute_allowlist.is_empty() {
        return empty_allowlist_mode == EmptyAllowlistMode::Open;
    }
    subject_allowlist.contains(subject_id)
        || attributes.iter().any(|a| attribute_allowlist.contains(a))
}
