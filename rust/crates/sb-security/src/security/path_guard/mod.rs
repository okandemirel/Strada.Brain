//! `src/security/path-guard.ts`: which paths a tool may reach.

mod confinement;
mod csharp_names;
mod lease_redirect;
mod sensitive_paths;

pub(crate) use confinement::real_path as real_path_of;
pub use confinement::{
    NormalizedPath, PathApi, PathValidationResult, ValidatePathOptions, is_path_target_refusal,
    normalize_tool_path_input, project_relative_target, validate_path,
};
pub use csharp_names::{is_valid_csharp_identifier, is_valid_csharp_type};
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub use lease_redirect::observers;
pub use lease_redirect::{lease_owner_root_of, redirect_real_checkout_path};
pub use sensitive_paths::is_sensitive_path;

/// Both caches are keyed by project root, and every task lease is a new root, so each keeps at
/// most this many.
pub const PATH_GUARD_CACHE_MAX_ROOTS: usize = 256;

/// The number of roots each cache holds.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn path_guard_cache_sizes() -> (usize, usize) {
    (confinement::cached_roots(), lease_redirect::cached_owners())
}

/// A map in the order of last use, the least recently used first.
struct Lru<V>(hashlink::LinkedHashMap<String, V>);

impl<V: Clone> Lru<V> {
    fn new() -> Self {
        Self(hashlink::LinkedHashMap::new())
    }

    /// Reads `key`, refreshing its recency.
    fn get(&mut self, key: &str) -> Option<V> {
        let value = self.0.remove(key)?;
        self.0.insert(key.to_owned(), value.clone());
        Some(value)
    }

    fn set(&mut self, key: &str, value: V) {
        self.0.remove(key);
        self.0.insert(key.to_owned(), value);
        while self.0.len() > PATH_GUARD_CACHE_MAX_ROOTS {
            self.0.pop_front();
        }
    }
}
