//! `daemon/security/daemon-security-policy.test.ts`, case by case.

#![allow(clippy::unwrap_used)]

mod support_a;

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::daemon::daemon_types::ApprovalStatus;
use sb_daemon::daemon::security::daemon_security_policy::{DaemonSecurityPolicy, PermissionResult};
use sb_rt::{date_now, pass_virtual_time};
use support_a::{World, frozen, params};

const ALLOW: PermissionResult = PermissionResult::Allow;
const QUEUE: PermissionResult = PermissionResult::Queue;

fn lookup(name: &str) -> Option<bool> {
    match name {
        "file_read" | "grep_search" | "git_status" | "analyze_project" => Some(true),
        "file_write" | "file_create" | "file_edit" | "shell_exec" | "git_commit" | "auto_tool" => {
            Some(false)
        }
        _ => None,
    }
}

fn set(names: &[&str]) -> HashSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn policy_of(w: &World, auto: &[&str], full: bool) -> DaemonSecurityPolicy {
    DaemonSecurityPolicy::new(Box::new(lookup), Rc::clone(&w.queue), set(auto), full)
}

/// The policy each case starts with.
fn with(body: impl FnOnce(&World, &DaemonSecurityPolicy) + 'static) {
    frozen(|| {
        let w = World::new();
        let policy = policy_of(&w, &["auto_tool", "file_write"], false);
        body(&w, &policy);
    });
}

#[test]
fn check_permission_returns_allow_for_read_only_tool() {
    with(|_, policy| {
        for tool in ["file_read", "grep_search", "git_status"] {
            assert_eq!(policy.check_permission(tool), ALLOW);
        }
    });
}

#[test]
fn check_permission_returns_queue_for_write_tool() {
    with(|_, policy| {
        assert_eq!(policy.check_permission("shell_exec"), QUEUE);
        assert_eq!(policy.check_permission("git_commit"), QUEUE);
    });
}

#[test]
fn check_permission_returns_allow_for_auto_approved_tool_even_if_not_read_only() {
    with(|_, policy| assert_eq!(policy.check_permission("auto_tool"), ALLOW));
}

#[test]
fn check_permission_returns_queue_for_tool_not_in_registry() {
    with(|_, policy| assert_eq!(policy.check_permission("unknown_tool"), QUEUE));
}

#[test]
fn check_permission_returns_queue_for_file_write_even_if_in_auto_approve_list() {
    with(|_, policy| assert_eq!(policy.check_permission("file_write"), QUEUE));
}

#[test]
fn check_permission_returns_queue_for_file_create_even_if_not_in_auto_approve_list() {
    with(|_, policy| assert_eq!(policy.check_permission("file_create"), QUEUE));
}

#[test]
fn check_permission_returns_queue_for_file_edit() {
    with(|_, policy| assert_eq!(policy.check_permission("file_edit"), QUEUE));
}

#[test]
fn check_permission_allows_all_tools_during_a_valid_time_bounded_autonomous_override() {
    with(|_, policy| {
        policy.set_autonomous_override(true, Some(date_now() + 60_000.0));
        assert_eq!(policy.check_permission("shell_exec"), ALLOW);
        assert_eq!(policy.check_permission("file_write"), ALLOW);
    });
}

#[test]
fn check_permission_fails_closed_when_override_is_enabled_without_an_expiry() {
    with(|_, policy| {
        policy.set_autonomous_override(true, None);
        assert_eq!(policy.check_permission("shell_exec"), QUEUE);
        assert_eq!(policy.check_permission("file_write"), QUEUE);
    });
}

#[test]
fn check_permission_fails_closed_when_override_is_enabled_with_a_stale_expiry() {
    with(|_, policy| {
        policy.set_autonomous_override(true, Some(date_now() - 1.0));
        assert_eq!(policy.check_permission("shell_exec"), QUEUE);
        assert_eq!(policy.check_permission("file_write"), QUEUE);
    });
}

#[test]
fn check_permission_disabling_autonomous_override_reverts_to_normal_policy() {
    with(|_, policy| {
        policy.set_autonomous_override(true, Some(date_now() + 60_000.0));
        assert_eq!(policy.check_permission("file_write"), ALLOW);
        policy.set_autonomous_override(false, None);
        assert_eq!(policy.check_permission("file_write"), QUEUE);
    });
}

#[test]
fn check_permission_auto_revokes_override_when_expiry_passes_mid_session() {
    with(|_, policy| {
        policy.set_autonomous_override(true, Some(date_now() + 10.0));
        assert_eq!(policy.check_permission("shell_exec"), ALLOW);
        pass_virtual_time(20);
        assert_eq!(policy.check_permission("shell_exec"), QUEUE);
    });
}

#[test]
fn check_permission_queues_all_always_queue_tools_even_with_metadata_and_auto_approve() {
    with(|w, _| {
        let tools = [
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
        let permissive = DaemonSecurityPolicy::new(
            Box::new(move |name| tools.contains(&name).then_some(false)),
            Rc::clone(&w.queue),
            set(&tools),
            false,
        );
        for tool in tools {
            assert_eq!(permissive.check_permission(tool), QUEUE);
        }
    });
}

#[test]
fn check_permission_allows_read_only_tool_even_if_not_in_auto_approve_list() {
    with(|_, policy| assert_eq!(policy.check_permission("analyze_project"), ALLOW));
}

#[test]
fn check_permission_fails_closed_when_override_expiry_equals_exactly_now() {
    with(|_, policy| {
        policy.set_autonomous_override(true, Some(date_now()));
        assert_eq!(policy.check_permission("shell_exec"), QUEUE);
    });
}

#[test]
fn request_approval_write_tool_enqueues_for_approval_and_returns_pending_entry() {
    with(|_, policy| {
        let sent = params(&[("command", "rm -rf /")]);
        let entry = policy
            .request_approval("shell_exec", &sent, Some("cleanup-trigger"))
            .unwrap();
        assert_eq!(entry.status, ApprovalStatus::Pending);
        assert_eq!(entry.tool_name, "shell_exec");
        assert_eq!(entry.params, sent);
        assert_eq!(entry.trigger_name.as_deref(), Some("cleanup-trigger"));
    });
}

#[test]
fn request_approval_enqueued_entry_is_visible_in_approval_queue() {
    with(|w, policy| {
        let entry = policy
            .request_approval("git_commit", &params(&[("message", "test")]), None)
            .unwrap();
        let pending = w.queue.get_pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, entry.id);
    });
}

#[test]
fn full_autonomy_mode_allows_all_tools_including_file_write() {
    with(|w, _| {
        let full = policy_of(w, &[], true);
        for tool in ["file_write", "git_commit", "shell_exec", "unknown_tool"] {
            assert_eq!(full.check_permission(tool), ALLOW);
        }
    });
}

#[test]
fn full_security_flow_read_only_tool_bypasses_queue_entirely() {
    with(|w, policy| {
        assert_eq!(policy.check_permission("file_read"), ALLOW);
        assert!(w.queue.get_pending().unwrap().is_empty());
    });
}

#[test]
fn full_security_flow_file_write_tools_always_require_approval_even_if_auto_approved() {
    with(|_, policy| assert_eq!(policy.check_permission("file_write"), QUEUE));
}

#[test]
fn full_security_flow_auto_approved_non_file_write_tool_executes_immediately() {
    with(|_, policy| assert_eq!(policy.check_permission("auto_tool"), ALLOW));
}
