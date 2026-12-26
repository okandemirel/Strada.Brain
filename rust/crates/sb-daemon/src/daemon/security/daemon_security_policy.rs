//! `daemon/security/daemon-security-policy.ts`: read-only tools run, writes are queued for
//! approval. It classifies only; it runs nothing.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::daemon::daemon_types::ApprovalEntry;
use sb_js::json::Object;
use sb_rt::date_now;

use super::approval_queue::ApprovalQueue;
use crate::daemon::error::DaemonError;

/// `metadataLookup(name)`: the tool's `readOnly`, `None` for a tool nobody registered.
pub type MetadataLookup = Box<dyn Fn(&str) -> Option<bool>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionResult {
    Allow,
    Queue,
}

/// Queued even when the tool is auto-approved.
const ALWAYS_QUEUE_TOOLS: [&str; 10] = [
    "file_write",
    "file_create",
    "file_edit",
    "file_delete",
    "file_rename",
    "file_delete_directory",
    "shell_exec",
    "git_commit",
    "git_push",
    "git_stash",
];

pub struct DaemonSecurityPolicy {
    metadata_lookup: MetadataLookup,
    approval_queue: Rc<ApprovalQueue>,
    auto_approve_list: HashSet<String>,
    full_autonomy: bool,
    /// Until when an autonomous override holds.
    override_until: Cell<Option<f64>>,
}

impl DaemonSecurityPolicy {
    pub fn new(
        metadata_lookup: MetadataLookup,
        approval_queue: Rc<ApprovalQueue>,
        auto_approve_list: HashSet<String>,
        full_autonomy: bool,
    ) -> Self {
        DaemonSecurityPolicy {
            metadata_lookup,
            approval_queue,
            auto_approve_list,
            full_autonomy,
            override_until: Cell::new(None),
        }
    }

    /// An override needs an expiry that lies ahead, else it is off.
    pub fn set_autonomous_override(&self, enabled: bool, expires_at: Option<f64>) {
        let until = expires_at.filter(|at| {
            // `expiresAt <= Date.now()` is false for NaN, which then never expires.
            let past = *at <= date_now();
            enabled && !past
        });
        self.override_until.set(until);
    }

    pub fn check_permission(&self, tool_name: &str) -> PermissionResult {
        if self.full_autonomy {
            return PermissionResult::Allow;
        }
        if let Some(until) = self.override_until.get() {
            if until <= date_now() {
                self.override_until.set(None);
            } else {
                return PermissionResult::Allow;
            }
        }
        if ALWAYS_QUEUE_TOOLS.contains(&tool_name) {
            return PermissionResult::Queue;
        }
        match (self.metadata_lookup)(tool_name) {
            None => PermissionResult::Queue,
            Some(true) => PermissionResult::Allow,
            Some(false) if self.auto_approve_list.contains(tool_name) => PermissionResult::Allow,
            Some(false) => PermissionResult::Queue,
        }
    }

    pub fn request_approval(
        &self,
        tool_name: &str,
        params: &Object,
        trigger_name: Option<&str>,
    ) -> Result<ApprovalEntry, DaemonError> {
        self.approval_queue
            .enqueue(tool_name, params, trigger_name, None)
    }
}
