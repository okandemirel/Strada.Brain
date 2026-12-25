//! What the lease cases share: real git on temporary folders, and a manager over them.

#![allow(dead_code, clippy::unwrap_used)]

use std::process::Command;

pub use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions, WorkspaceLeaseRequest,
};

/// `git -C <dir> <args>`, what it wrote; panics when git fails.
pub fn git(dir: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {dir}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A repository with an identity of its own and nothing that signs.
pub fn init_repo(dir: &str) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.name", "Test Baker"]);
    git(dir, &["config", "user.email", "baker@example.invalid"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
}

pub fn commit_all(dir: &str, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--no-verify", "-m", message]);
}

pub fn manager(project: &str, lease_root: &str) -> WorkspaceLeaseManager {
    WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: project.to_owned(),
        lease_root: Some(lease_root.to_owned()),
        ..Default::default()
    })
    .unwrap()
}

pub fn request(worker: &str) -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        worker_id: Some(worker.to_owned()),
        ..Default::default()
    }
}
