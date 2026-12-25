//! `src/common/project-write-lock.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use sb_js::json::{self, Value};
use sb_log::node_process::host_name;
use sb_replay::TempDir;
use sb_rt::common::project_write_lock::{
    LockOptions, ProjectWriteLockHandle, acquire_project_write_lock, holder_is_alive,
};
use sb_rt::common::rename::{self, FsError};
use sb_rt::{set_immediate, sleep};

const POLL_MS: f64 = 250.0;
/// "At once" is judged by how many polls an acquire waited.
const MAX_POLLS_FOR_A_DEAD_LOCK: f64 = 4.0;

fn run<F: Future<Output = ()> + 'static>(test: impl FnOnce(TempDir) -> F + 'static) {
    sb_rt::run(async move { test(TempDir::new().unwrap()).await }).unwrap();
    rename::set_stand_in(None);
}

fn lock_dir(root: &TempDir) -> String {
    root.join(".strada/locks/project-write.lock")
}

async fn acquire(root: &TempDir, timeout_ms: f64, stale_ms: Option<f64>) -> ProjectWriteLockHandle {
    let options = LockOptions {
        timeout_ms: Some(timeout_ms),
        stale_ms,
    };
    acquire_project_write_lock(&root.path(), options).await
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

fn owner(root: &TempDir) -> Value {
    json::parse(&fs::read_to_string(format!("{}/owner", lock_dir(root))).unwrap()).unwrap()
}

fn token(root: &TempDir) -> String {
    owner(root)
        .get("token")
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

/// The owner file of a holder that is this pid unless `pid` says otherwise.
fn record(pid: u64, token: &str, extra: &str) -> String {
    format!(
        r#"{{"pid":{pid},"host":{},"token":"{token}","at":"2026-01-01T00:00:00.000Z"{extra}}}"#,
        json::stringify(&Value::from(host_name())).unwrap()
    )
}

const NOBODY: u64 = 1 << 30;

fn this_pid() -> u64 {
    u64::from(std::process::id())
}

fn write_owner(root: &TempDir, text: &str) {
    fs::create_dir_all(lock_dir(root)).unwrap();
    fs::write(format!("{}/owner", lock_dir(root)), text).unwrap();
}

/// Acquires with a generous timeout and counts the polls it waited, on virtual time.
async fn acquire_counting_polls(root: &TempDir) -> (ProjectWriteLockHandle, f64) {
    sb_rt::use_virtual_time();
    let from = sb_rt::date_now();
    let taken = acquire(root, 60_000.0, Some(600_000.0)).await;
    (taken, (sb_rt::date_now() - from) / POLL_MS)
}

/// Makes the next rename fail with this code.
fn fail_next_rename(code: &str) {
    let mut code = Some(code.to_owned());
    rename::set_stand_in(Some(Box::new(move |from, to| match code.take() {
        Some(code) => Err(FsError {
            message: format!("{code}: operation not permitted, rename"),
            code,
        }),
        None => rename::system_rename(from, to),
    })));
}

async fn advance(ms: f64) {
    sleep(ms).await;
    set_immediate().await;
}

#[test]
fn takes_and_releases_the_lock() {
    run(|root| async move {
        let held = acquire(&root, 100.0, None).await;
        assert!(held.acquired);
        assert!(exists(&lock_dir(&root)));
        held.release();
        assert!(!exists(&lock_dir(&root)));
    });
}

#[test]
fn breaks_a_lock_whose_holder_is_gone_at_once_without_waiting_out_the_stale_window() {
    run(|root| async move {
        write_owner(&root, &record(NOBODY, "dead", ""));
        let taken = acquire(&root, 2_000.0, Some(600_000.0)).await;
        assert!(taken.acquired);
        assert_eq!(
            owner(&root).get("pid").and_then(Value::as_number),
            Some(f64::from(std::process::id()))
        );
        taken.release();
    });
}

#[test]
fn a_writer_that_breaks_a_dead_holders_lock_as_its_time_runs_out_takes_it_not_writes_unlocked() {
    run(|root| async move {
        write_owner(&root, &record(NOBODY, "dead", ""));
        // The reclaim's rename outlasts the whole timeout.
        let slow = Cell::new(true);
        rename::set_stand_in(Some(Box::new(move |from, to| {
            if slow.replace(false) {
                std::thread::sleep(Duration::from_millis(300));
            }
            rename::system_rename(from, to)
        })));
        let taken = acquire(&root, 200.0, Some(600_000.0)).await;
        assert!(taken.acquired);
        assert_eq!(
            owner(&root).get("pid").and_then(Value::as_number),
            Some(f64::from(std::process::id()))
        );
        taken.release();
        assert!(!exists(&lock_dir(&root)));
    });
}

#[test]
fn leaves_a_live_holders_lock_alone_however_long_it_has_been_held() {
    run(|root| async move {
        write_owner(&root, &record(this_pid(), "live", ""));
        let denied = acquire(&root, 300.0, Some(1.0)).await;
        assert!(!denied.acquired);
        assert_eq!(token(&root), "live");
    });
}

#[test]
fn a_holder_that_was_taken_over_does_not_delete_the_new_holders_lock() {
    run(|root| async move {
        let first = acquire(&root, 100.0, None).await;
        assert!(first.acquired);
        write_owner(&root, &record(this_pid(), "somebody-else", ""));
        first.release();
        assert!(exists(&lock_dir(&root)));
        assert_eq!(token(&root), "somebody-else");
    });
}

#[test]
fn a_lock_with_no_owner_file_falls_back_to_age() {
    run(|root| async move {
        fs::create_dir_all(lock_dir(&root)).unwrap();
        assert!(!acquire(&root, 200.0, Some(600_000.0)).await.acquired);
        assert!(acquire(&root, 10_000.0, Some(0.0)).await.acquired);
    });
}

#[test]
fn holder_is_alive_says_unknown_for_another_machine() {
    let owner = |host: &str| {
        json::parse(&format!(
            r#"{{"pid":{},"host":"{host}","token":"t","at":""}}"#,
            this_pid()
        ))
        .unwrap()
    };
    assert_eq!(holder_is_alive(Some(&owner("some-other-host"))), None);
    assert_eq!(holder_is_alive(None), None);
    assert_eq!(holder_is_alive(Some(&owner(&host_name()))), Some(true));
}

#[test]
fn breaks_a_lock_left_by_an_earlier_process_with_this_same_pid() {
    run(|root| async move {
        let earlier = r#","incarnation":"an-earlier-process""#;
        write_owner(&root, &record(this_pid(), "dead", earlier));
        let (taken, polls) = acquire_counting_polls(&root).await;
        assert!(taken.acquired);
        assert!(polls <= MAX_POLLS_FOR_A_DEAD_LOCK, "{polls}");
        taken.release();
    });
}

#[test]
fn a_dead_lock_is_still_broken_one_poll_later_when_the_first_break_loses_to_a_busy_rename() {
    run(|root| async move {
        let earlier = r#","incarnation":"an-earlier-process""#;
        write_owner(&root, &record(this_pid(), "dead", earlier));
        fail_next_rename("EPERM");
        let (taken, polls) = acquire_counting_polls(&root).await;
        assert!(taken.acquired);
        // The retry really took the second poll.
        assert!(polls >= 2.0, "{polls}");
        assert!(polls <= MAX_POLLS_FOR_A_DEAD_LOCK, "{polls}");
        taken.release();
    });
}

#[test]
fn still_sees_its_own_held_lock_as_alive() {
    run(|root| async move {
        let held = acquire(&root, 100.0, None).await;
        let written = owner(&root);
        assert_eq!(holder_is_alive(Some(&written)), Some(true));
        held.release();
        assert_eq!(holder_is_alive(Some(&written)), Some(false));
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_running_pid_that_is_a_different_process_than_the_holder_is_not_the_holder() {
    run(|root| async move {
        let held = acquire(&root, 100.0, None).await;
        let started = owner(&root)
            .get("started")
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy();
        held.release();
        let parent = u64::from(std::os::unix::process::parent_id());
        let reused = record(parent, "t", &format!(r#","started":"{started}""#));
        assert_eq!(
            holder_is_alive(Some(&json::parse(&reused).unwrap())),
            Some(false)
        );
        let older = json::parse(&record(parent, "t", "")).unwrap();
        assert_eq!(holder_is_alive(Some(&older)), Some(true));
    });
}

#[test]
fn reclaiming_is_one_step_so_a_lock_that_changed_hands_is_left_alone() {
    run(|root| async move {
        write_owner(&root, &record(NOBODY, "dead", ""));
        let live = acquire(&root, 2_000.0, None).await;
        assert!(live.acquired);
        let live_token = token(&root);
        let second = acquire(&root, 200.0, Some(600_000.0)).await;
        assert!(!second.acquired);
        assert!(exists(&lock_dir(&root)));
        assert_eq!(token(&root), live_token);
        live.release();
    });
}

#[test]
fn a_stale_observation_never_vacates_the_path_so_a_live_holders_lock_cannot_be_deleted() {
    run(|root| async move {
        let mine = acquire(&root, 100.0, None).await;
        assert!(mine.acquired);
        write_owner(&root, &record(this_pid(), "b-is-writing", ""));
        // The moment the canonical path is vacated, a third writer takes it.
        let came = Rc::new(RefCell::new(false));
        let (seen, lock) = (came.clone(), lock_dir(&root));
        let later = record(this_pid(), "c-came-later", "");
        rename::set_stand_in(Some(Box::new(move |from, to| {
            let out = rename::system_rename(from, to);
            *seen.borrow_mut() = true;
            fs::create_dir_all(&lock).unwrap();
            fs::write(format!("{lock}/owner"), &later).unwrap();
            out
        })));
        mine.release();
        // The path was never vacated, so the third writer never got in.
        assert!(!*came.borrow());
        assert!(exists(&lock_dir(&root)));
        assert_eq!(token(&root), "b-is-writing");
    });
}

#[test]
fn a_release_the_marker_blocked_is_retried_not_reported_done() {
    run(|root| async move {
        let held = acquire(&root, 100.0, None).await;
        assert!(held.acquired);
        let marker = format!("{}.reclaiming", lock_dir(&root));
        fs::create_dir_all(&marker).unwrap();
        sb_rt::use_virtual_time();
        held.release();
        assert!(exists(&lock_dir(&root)));
        fs::remove_dir_all(&marker).unwrap();
        advance(1_000.0).await;
        assert!(!exists(&lock_dir(&root)));
    });
}

#[test]
fn a_release_whose_rename_fails_with_eperm_is_retried_not_reported_done() {
    run(|root| async move {
        let held = acquire(&root, 100.0, None).await;
        assert!(held.acquired);
        fail_next_rename("EPERM");
        sb_rt::use_virtual_time();
        held.release();
        assert!(exists(&lock_dir(&root)));
        advance(1_000.0).await;
        assert!(!exists(&lock_dir(&root)));
    });
}

#[test]
fn one_reclaim_decision_at_a_time_a_lock_is_not_broken_under_a_reclaimer_that_is_mid_flight() {
    run(|root| async move {
        write_owner(&root, &record(NOBODY, "dead", ""));
        let marker = format!("{}.reclaiming", lock_dir(&root));
        fs::create_dir_all(&marker).unwrap();
        let denied = acquire(&root, 300.0, Some(600_000.0)).await;
        assert!(!denied.acquired);
        assert_eq!(token(&root), "dead");
        fs::remove_dir_all(&marker).unwrap();
        let taken = acquire(&root, 2_000.0, Some(600_000.0)).await;
        assert!(taken.acquired);
        taken.release();
    });
}
