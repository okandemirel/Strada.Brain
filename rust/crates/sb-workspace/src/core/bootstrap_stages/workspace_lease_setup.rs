//! `core/bootstrap-stages/workspace-lease-setup.ts`: the workspace lease manager a bootstrap
//! stage builds, from `WORKSPACE_COPY_EXCLUDES` and `WORKSPACE_LEASE_ROOT`.

use sb_js::{path, trim};
use sb_log::logger::{Meta, MetaValue};

use crate::agents::multi::lease_code_index::{CodeIndex, register_checkout_code_index};
use crate::agents::multi::lease_copy_excludes::{process_env, workspace_copy_excludes};
use crate::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions,
};
use crate::error::{Error, Result};

/// The variables of an environment.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// `env` is `process.env`, unless a caller has its own.
pub fn create_workspace_lease_manager(
    project_root: &str,
    env: Option<Env<'_>>,
    code_index: Option<CodeIndex>,
) -> Result<WorkspaceLeaseManager> {
    let env = env.unwrap_or(&process_env);
    let additional_excludes = workspace_copy_excludes(env);
    let named = env("WORKSPACE_LEASE_ROOT");
    #[cfg(any(test, feature = "test-hooks"))]
    let named = test_edges::lease_root().or(named);
    let lease_root = named
        .map(|value| trim(&value).to_owned())
        .filter(|value| !value.is_empty());
    if let Some(root) = &lease_root
        && !path::is_absolute(root)
    {
        return Err(Error::Message(format!(
            "WORKSPACE_LEASE_ROOT must be an absolute path, got \"{root}\""
        )));
    }
    // The manager reads the process's own environment, not `env`.
    WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: project_root.to_owned(),
        additional_excludes: Some(additional_excludes),
        lease_root,
        code_index,
        ..WorkspaceLeaseManagerOptions::default()
    })
}

/// What the stage's logger is asked to do.
pub type Warn<'a> = &'a dyn Fn(&str, Meta);

/// The stage's lease manager, or nothing when it cannot be made: the error is logged under
/// `disabled_message`, and the stage's runs work without isolation.
pub fn workspace_lease_manager_or_none(
    project_root: &str,
    warn: Warn<'_>,
    disabled_message: &str,
    code_index: Option<CodeIndex>,
) -> Option<WorkspaceLeaseManager> {
    match create_workspace_lease_manager(project_root, None, code_index.clone()) {
        Ok(manager) => Some(manager),
        Err(error) => {
            let meta: Meta = [("error", MetaValue::from(error.to_string()))]
                .into_iter()
                .collect();
            warn(disabled_message, meta);
            // No manager means no lease, so every run works in the checkout; only a manager
            // registers its index by the checkout.
            if let Some(index) = code_index {
                let _ = register_checkout_code_index(project_root, index);
            }
            None
        }
    }
}

/// `vi.stubEnv("WORKSPACE_LEASE_ROOT")` of the original's tests: a Rust test cannot change the
/// environment of its own process. Never in a product build.
#[cfg(any(test, feature = "test-hooks"))]
pub mod test_edges {
    use std::cell::RefCell;

    thread_local! {
        static LEASE_ROOT: RefCell<Option<String>> = RefCell::default();
    }

    /// `WORKSPACE_LEASE_ROOT` reads as `root` on this thread from now on.
    pub fn set_lease_root(root: Option<String>) {
        LEASE_ROOT.set(root);
    }

    pub(super) fn lease_root() -> Option<String> {
        LEASE_ROOT.with_borrow(Clone::clone)
    }
}
