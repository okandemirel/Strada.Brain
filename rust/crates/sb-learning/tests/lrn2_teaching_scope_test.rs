//! `src/learning/feedback/teaching-scope.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::learning::types::ScopeType;
use sb_learning::learning::feedback::teaching_parser::TeachingParser;
use sb_learning::learning::feedback::teaching_scope::{
    authorized_teaching_scope, may_teach_for_everyone,
};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};

struct Shared {
    owner: &'static str,
    issued: Vec<&'static str>,
    broken: bool,
}

impl InstanceIdentityStoreView for Shared {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }

    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        if self.broken {
            return Err(AppError::new("database is locked"));
        }
        Ok(Some(self.owner.to_owned()))
    }

    fn has(&self, id: &str) -> Result<bool, AppError> {
        Ok(!self.broken && self.issued.contains(&id))
    }

    fn count(&self) -> Result<f64, AppError> {
        Ok(if self.broken {
            1.0
        } else {
            self.issued.len() as f64
        })
    }
}

/// The store of this test's thread, cleared when dropped.
struct Injected;

impl Drop for Injected {
    fn drop(&mut self) {
        set_instance_identity_store(None);
    }
}

fn inject(owner: &'static str, guests: &[&'static str], broken: bool) -> Injected {
    let mut issued = vec![owner];
    issued.extend_from_slice(guests);
    set_instance_identity_store(Some(Rc::new(Shared {
        owner,
        issued,
        broken,
    })));
    Injected
}

#[test]
fn keeps_a_teaching_the_teachers_own_without_asking_anything() {
    let calls = Cell::new(0);
    let check = || {
        calls.set(calls.get() + 1);
        false
    };
    assert_eq!(
        authorized_teaching_scope(Some(ScopeType::User), check),
        ScopeType::User
    );
    assert_eq!(authorized_teaching_scope(None, check), ScopeType::User);
    assert_eq!(calls.get(), 0);
}

#[test]
fn grants_the_project_scope_the_wording_asked_for_to_someone_who_may_configure_the_instance() {
    assert_eq!(
        authorized_teaching_scope(Some(ScopeType::Project), || true),
        ScopeType::Project
    );
    assert_eq!(
        authorized_teaching_scope(Some(ScopeType::Global), || true),
        ScopeType::Global
    );
}

#[test]
fn keeps_anyone_elses_in_this_project_teaching_user_scoped() {
    let parsed =
        TeachingParser::parse("remember: in this project always run the deploy script first");

    assert_eq!(parsed.scope, Some(ScopeType::Project));
    assert_eq!(
        authorized_teaching_scope(parsed.scope, || false),
        ScopeType::User
    );
    assert_eq!(
        authorized_teaching_scope(Some(ScopeType::Global), || false),
        ScopeType::User
    );
}

#[test]
fn allows_the_instance_owner() {
    let _store = inject("owner-1", &["mallory"], false);
    assert!(may_teach_for_everyone(Some("owner-1")));
}

#[test]
fn refuses_a_guest_on_a_shared_instance() {
    let _store = inject("owner-1", &["mallory"], false);
    assert!(!may_teach_for_everyone(Some("mallory")));
}

#[test]
fn refuses_an_identity_the_instance_never_issued_and_a_message_with_none() {
    let _store = inject("owner-1", &[], false);
    assert!(!may_teach_for_everyone(Some("telegram-12345")));
    assert!(!may_teach_for_everyone(None));
    assert!(!may_teach_for_everyone(Some("  ")));
}

#[test]
fn refuses_when_the_identity_store_cannot_be_read() {
    let _store = inject("owner-1", &[], true);
    assert!(!may_teach_for_everyone(Some("owner-1")));
}

#[test]
fn allows_the_operator_of_an_instance_that_has_issued_no_identity_cli_only() {
    // No store injected and no configuration loaded: nobody to separate from.
    assert!(may_teach_for_everyone(Some("cli-user")));
}
