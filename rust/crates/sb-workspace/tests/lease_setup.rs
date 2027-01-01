//! `workspace-lease-setup.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::native;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use common::*;
use lease::*;
use sb_contracts::AppError;
use sb_workspace::agents::multi::lease_code_index::{
    CodeIndex, PublishedCodeIndex, checkout_code_index,
};
use sb_workspace::core::bootstrap_stages::workspace_lease_setup::{
    create_workspace_lease_manager, workspace_lease_manager_or_none,
};

/// The process's environment is one for all the cases here, so one runs at a time.
static ENVIRONMENT: Mutex<()> = Mutex::new(());

fn environment() -> MutexGuard<'static, ()> {
    ENVIRONMENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A variable of the process's environment, taken away again when dropped.
struct Stubbed(&'static str);

impl Stubbed {
    #[allow(unsafe_code, clippy::disallowed_methods)]
    fn new(name: &'static str, value: &str) -> Self {
        // SAFETY: every case of this file holds `ENVIRONMENT`, and reads go through std.
        unsafe { std::env::set_var(name, value) };
        Stubbed(name)
    }
}

impl Drop for Stubbed {
    #[allow(unsafe_code, clippy::disallowed_methods)]
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { std::env::remove_var(self.0) };
    }
}

fn project_with_two_folders() -> (TempDir, String, String) {
    let temp = TempDir::new().unwrap();
    let folder = native(temp.join("setup"));
    let project = format!("{folder}/project");
    for dir in ["Keep", "Heavy"] {
        put(&project, &format!("{dir}/file.txt"), &format!("{dir}\n"));
    }
    (temp, folder, project)
}

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    move |name| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    }
}

#[test]
fn makes_leases_under_workspace_lease_root_and_leaves_out_workspace_copy_excludes() {
    let _held = environment();
    let (_temp, folder, project) = project_with_two_folders();
    let lease_root = native(format!("{folder}/leases"));
    let pairs = [
        ("WORKSPACE_LEASE_ROOT", lease_root.as_str()),
        ("WORKSPACE_COPY_EXCLUDES", "Heavy"),
    ];
    let manager = create_workspace_lease_manager(&project, Some(&env(&pairs)), None).unwrap();
    let expected = lease_root.clone();
    run(async move {
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                label: Some("setup".to_owned()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(lease.lease_root(), expected);
        let path = lease.path();
        let (parent, name) = path.rsplit_once(std::path::MAIN_SEPARATOR).unwrap();
        assert_eq!(parent, expected);
        assert!(name.starts_with("setup-"));
        assert!(exists(&path, "Keep/file.txt"));
        assert!(!exists(&path, "Heavy"));
        lease.release().await.unwrap();
        manager.dispose().await;
    });
}

#[test]
fn refuses_a_relative_workspace_lease_root_which_would_resolve_against_the_process_s_directory() {
    let _held = environment();
    let (_temp, _folder, project) = project_with_two_folders();
    let pairs = [("WORKSPACE_LEASE_ROOT", "leases")];
    let failed = create_workspace_lease_manager(&project, Some(&env(&pairs)), None)
        .err()
        .unwrap();
    assert_eq!(
        failed.to_string(),
        "WORKSPACE_LEASE_ROOT must be an absolute path, got \"leases\""
    );
    assert!(!std::env::current_dir().unwrap().join("leases").exists());
}

#[test]
fn takes_a_blank_workspace_lease_root_as_unset_which_a_test_may_not_use() {
    let _held = environment();
    let (_temp, _folder, project) = project_with_two_folders();
    // The manager reads the process's environment: under vitest it refuses the default root.
    let _vitest = Stubbed::new("VITEST", "true");
    let pairs = [("WORKSPACE_LEASE_ROOT", "  ")];
    let failed = create_workspace_lease_manager(&project, Some(&env(&pairs)), None)
        .err()
        .unwrap();
    assert!(failed.to_string().contains("isolated leaseRoot"));
}

struct NoIndex;

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for NoIndex {
    async fn index_file(&self, _path: &str, _content: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn remove_file(&self, _path: &str) -> Result<(), AppError> {
        Ok(())
    }
}

fn is_registered(project: &str, index: &CodeIndex) -> bool {
    checkout_code_index(project).is_some_and(|found| Rc::ptr_eq(&found, index))
}

#[test]
fn a_manager_that_cannot_be_built_still_registers_the_index_for_the_checkout() {
    let _held = environment();
    let (_temp, _folder, project) = project_with_two_folders();
    let index: CodeIndex = Rc::new(NoIndex);
    let _root = Stubbed::new("WORKSPACE_LEASE_ROOT", "relative/leases");
    let manager =
        workspace_lease_manager_or_none(&project, &|_, _| {}, "disabled", Some(index.clone()));
    assert!(manager.is_none());
    assert!(is_registered(&project, &index));
}

#[test]
fn a_built_manager_registers_the_index_once_not_twice() {
    let _held = environment();
    let (_temp, folder, project) = project_with_two_folders();
    let index: CodeIndex = Rc::new(NoIndex);
    let _root = Stubbed::new("WORKSPACE_LEASE_ROOT", &format!("{folder}/leases"));
    run(async move {
        let manager =
            workspace_lease_manager_or_none(&project, &|_, _| {}, "disabled", Some(index.clone()))
                .unwrap();
        assert!(is_registered(&project, &index));
        manager.dispose().await;
        assert!(checkout_code_index(&project).is_none());
    });
}
