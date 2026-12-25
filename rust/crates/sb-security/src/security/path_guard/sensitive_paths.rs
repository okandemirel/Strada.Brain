//! The files no tool may reach, wherever they are.

use std::sync::LazyLock;

use sb_js::JsError;
use sb_js::jsre::RegExp;

use crate::re::{compile, units};

static BLOCKED_PATTERNS: LazyLock<Vec<RegExp>> = LazyLock::new(|| {
    [
        // The lease's ownership and seed sidecars are the lease manager's.
        r"(?:^|[/\\])\.strada-lease-(?:owner|seed)\.json$",
        // A basename that is .env plus any suffix chain, or one ending in .env.
        r"(?:^|[/\\])\.env(\.[A-Za-z0-9_-]+)*$",
        r"(?:^|[/\\])[^/\\]*\.env$",
        r"\.git[/\\]config$",
        r"\.git[/\\]credentials$",
        r"credentials\.json$",
        r"secrets?\.json$",
        r"secrets?\.ya?ml$",
        r"\.ssh[/\\]",
        r"node_modules[/\\]",
        r"\.pem$",
        r"\.key$",
        r"id_rsa",
        r"id_ed25519",
        r"\.pfx$",
        r"\.p12$",
        r"\.keystore$",
        r"\.jks$",
        r"keystore\.properties$",
        r"google-services\.json$",
        r"GoogleService-Info\.plist$",
        r"\.npmrc$",
        r"\.netrc$",
        // Home-directory credential stores.
        r"(?:^|[/\\])\.aws[/\\](?:credentials|config)$",
        r"(?:^|[/\\])\.git-credentials$",
        r"(?:^|[/\\])git[/\\]credentials$",
        r"(?:^|[/\\])\.docker[/\\]config\.json$",
        r"(?:^|[/\\])\.kube[/\\]config$",
        r"(?:^|[/\\])gh[/\\]hosts\.ya?ml$",
        r"(?:^|[/\\])\.pgpass$",
        r"(?:^|[/\\])\.codex[/\\]auth\.json$",
        r"(?:^|[/\\])opencode[/\\]auth\.json$",
        r"(?:^|[/\\])\.strada[/\\]locks[/\\][^/\\]*\.operator\.json$",
    ]
    .iter()
    .map(|source| compile(source, "i"))
    .collect()
});

/// Does this path match the sensitive-file blocklist? Apart from confinement, so that a caller
/// which relaxes that one can still keep this one.
pub fn is_sensitive_path(path: &str) -> Result<bool, JsError> {
    let input = units(path);
    for pattern in BLOCKED_PATTERNS.iter() {
        if pattern.clone().try_test(&input)? {
            return Ok(true);
        }
    }
    Ok(false)
}
