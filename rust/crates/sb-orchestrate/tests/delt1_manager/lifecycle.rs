//! Timeout, escalation, cancel and shutdown.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_rt::{date_now, sleep, start};

use super::leases::{Commit, FakeLeases, Shared};
use super::*;

#[test]
fn times_out_via_abort_controller_and_cleans_up_sub_agent() {
    run(async || {
        let w = world();
        w.run_with(hangs());
        let manager = w.manager(|o| {
            o.config.types = vec![type_config("local_fast", ModelTier::Local, 10.0, 1.0)];
        });
        assert!(
            manager
                .delegate(request("local_fast", "Quick task"))
                .await
                .is_err()
        );
        assert!(manager.get_active_delegations(None).is_empty());
    });
}

/// Fails the first run; the next one says `text`.
fn fails_once(text: &'static str) -> Script {
    let calls = Rc::new(Cell::new(0));
    script(move |call| {
        let current = calls.get();
        calls.set(current + 1);
        async move {
            if current == 0 {
                return Err(AppError::new("Model failed"));
            }
            call.say(text).await;
            Ok(completed(text))
        }
    })
}

#[test]
fn escalates_on_failure_cheap_to_standard_max_1_retry() {
    run(async || {
        let w = world();
        w.run_with(fails_once("Escalated result"));
        let result = w.manager(|_| {}).delegate(review()).await.unwrap();
        assert!(result.metadata.escalated);
        assert_eq!(result.metadata.escalated_from, Some(ModelTier::Cheap));
        assert_eq!(result.content, JsString::from("Escalated result"));
    });
}

fn fails_without_retry(kind: &'static str, task: &'static str, message: &'static str) {
    run(async move || {
        let w = world();
        w.run_with(fails(message));
        let error = refused(w.manager(|_| {}).delegate(request(kind, task)).await);
        assert!(error.contains(message), "{error}");
        assert_eq!(w.runs.get(), 1);
    });
}

#[test]
fn does_not_escalate_local_tier_failures() {
    // The local tier runs on a verified local provider or its own spec.
    run(async || {
        let w = world();
        w.run_with(fails("Local model failed"));
        let error = refused(
            w.manager(|_| {})
                .delegate(request("local_task", "Local task"))
                .await,
        );
        assert!(error.contains("Local model failed"), "{error}");
        assert_eq!(w.runs.get(), 1);
    });
}

#[test]
fn does_not_escalate_premium_tier_no_higher_tier() {
    fails_without_retry("premium_task", "Premium task", "Premium failed");
}

#[test]
fn aborts_a_running_delegation_and_cleans_up() {
    run(async || {
        let w = world();
        w.run_with(hangs());
        let manager = w.manager(|_| {});
        let delegation = start(manager.delegate(review()));
        sleep(50.0).await;
        let before = manager.get_active_delegations(Some(PARENT));
        assert_eq!(before.len(), 1);
        manager.cancel_delegation(&before[0].0).unwrap();
        assert!(delegation.await.is_err());
        assert!(manager.get_active_delegations(Some(PARENT)).is_empty());
    });
}

#[test]
fn leaves_the_log_row_cancelled_and_names_the_cancellation_in_the_event() {
    run(async || {
        let w = world();
        w.run_with(hangs());
        let manager = w.manager(|_| {});
        let delegation = start(manager.delegate(review()));
        sleep(20.0).await;
        let active = manager.get_active_delegations(Some(PARENT));
        manager.cancel_delegation(&active[0].0).unwrap();
        assert!(delegation.await.is_err());

        assert_eq!(w.history()[0].status, "cancelled");
        let failed = w.failed_reasons();
        assert_eq!(failed.len(), 1);
        assert!(failed[0].to_lowercase().contains("cancel"), "{}", failed[0]);
        assert!(!failed[0].to_lowercase().contains("timed out"));
    });
}

#[test]
fn returns_currently_running_delegations_for_a_parent() {
    run(async || {
        let w = world();
        assert!(
            w.manager(|_| {})
                .get_active_delegations(Some(PARENT))
                .is_empty()
        );
    });
}

#[test]
fn cancels_all_active_delegations() {
    run(async || {
        let w = world();
        let manager = w.manager(|_| {});
        manager.shutdown(None).await.unwrap();
        assert!(manager.get_active_delegations(Some(PARENT)).is_empty());
    });
}

/// A lease whose commit takes `commit_ms`, and whether it ended.
fn slow(commit_ms: f64) -> (Rc<FakeLeases>, Rc<Cell<bool>>) {
    let resolved = Rc::new(Cell::new(false));
    let done = resolved.clone();
    let commit: Commit = Rc::new(move || {
        let done = done.clone();
        Box::pin(async move {
            sleep(commit_ms).await;
            done.set(true);
            Ok(WorkspaceCommitResult {
                written: vec!["Assets/Scripts/Telescope.cs".to_owned()],
                ..clean_commit()
            })
        })
    });
    (FakeLeases::new(commit), resolved)
}

#[test]
fn waits_for_in_flight_lease_commits_before_returning_then_disposes_the_lease_manager() {
    run(async || {
        let w = world();
        w.run_with(hangs());
        let (leases, resolved) = slow(60.0);
        let source = Rc::new(Shared(leases.clone()));
        let manager = w.manager(|o| o.workspace_lease_manager = Some(source));
        let delegation = start(manager.delegate(request("code_review", "Write Telescope.cs")));
        sleep(20.0).await;
        assert_eq!(manager.get_active_delegations(Some(PARENT)).len(), 1);

        manager.shutdown(None).await.unwrap();

        assert_eq!(leases.commits.get(), 1);
        assert!(
            resolved.get(),
            "shutdown returned while the commit was still running"
        );
        assert_eq!(leases.releases.get(), 1);
        assert_eq!(leases.disposals.get(), 1);
        assert!(delegation.await.is_err());
    });
}

#[test]
fn bounds_the_wait_and_says_how_many_delegations_were_still_committing() {
    run(async || {
        let w = world();
        w.run_with(hangs());
        let (leases, resolved) = slow(10_000.0);
        let source = Rc::new(Shared(leases.clone()));
        let manager = w.manager(|o| o.workspace_lease_manager = Some(source));
        let delegation = start(manager.delegate(request("code_review", "Write Telescope.cs")));
        sleep(20.0).await;

        let started = date_now();
        let outcome = manager.shutdown_and_report(Some(50.0)).await.unwrap();

        assert!(date_now() - started < 2_000.0);
        assert_eq!(outcome.still_committing, 1);
        assert!(!resolved.get());
        assert_eq!(leases.disposals.get(), 1);
        drop(delegation);
    });
}
