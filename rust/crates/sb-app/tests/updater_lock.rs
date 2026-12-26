//! `core/auto-updater-lock.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod updater_common;

use std::process::{Child, Command, Stdio};

use sb_app::core::auto_updater::{AutoUpdater, refuse_writes_under};
use sb_instance::core::runtime_lock::install_lock_path;
use sb_replay::TempDir;
use updater_common::*;

/// A live process of somebody else's, killed with the case.
struct Holder(Child);

impl Holder {
    fn new() -> Self {
        Self(
            Command::new("sleep")
                .arg("60")
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }

    fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Made {
    updater: AutoUpdater,
    legacy: String,
    lock: String,
    install: String,
    state: String,
}

fn make(install: &TempDir, state: &TempDir) -> Made {
    let mut rig = Rig::new(&install.path(), &state.path());
    rig.config.notify = false;
    Made {
        updater: rig.build(),
        legacy: install.join(".strada-update.lock"),
        lock: install_lock_path(&state.path(), &install.path(), "update"),
        install: install.path(),
        state: state.path(),
    }
}

fn dirs() -> (TempDir, TempDir) {
    (TempDir::new().unwrap(), TempDir::new().unwrap())
}

#[test]
fn a_live_holder_that_started_long_before_the_checker_keeps_its_lock() {
    let (install, state) = dirs();
    run(async move {
        let mut holder = Holder::new();
        let made = make(&install, &state);
        write(
            &made.legacy,
            &format!(
                r#"{{"pid":{},"timestamp":{},"startTime":{}}}"#,
                holder.pid(),
                now(),
                now()
            ),
        );

        assert!(!made.updater.acquire_lock().unwrap());
        assert!(made.updater.was_locked_out());

        holder.stop();
        // Once the holder is gone, the lock is recovered.
        assert!(made.updater.acquire_lock().unwrap());
        made.updater.release_lock();
        assert!(!exists(&made.legacy));
    });
}

#[test]
fn a_live_holder_it_cannot_identify_keeps_its_lock_for_as_long_as_a_failing_update_can_run() {
    let (install, state) = dirs();
    run(async move {
        let holder = Holder::new();
        let made = make(&install, &state);
        let body = |age: f64| {
            format!(
                r#"{{"pid":{},"timestamp":{}}}"#,
                holder.pid(),
                now() - age * 60_000.0
            )
        };
        write(&made.legacy, &body(45.0));
        assert!(!made.updater.acquire_lock().unwrap());
        assert!(made.updater.was_locked_out());

        write(&made.legacy, &body(180.0));
        assert!(made.updater.acquire_lock().unwrap());
        made.updater.release_lock();
    });
}

/// The original stands in for `/proc`; here the machine's own answers, which only Linux has.
#[cfg(target_os = "linux")]
#[test]
fn a_live_holder_keeps_its_lock_after_the_wall_clock_stepped_linux() {
    use sb_app::core::auto_updater::read_process_start_time;
    use sb_rt::core::process_start_time::{get_process_boot_start, read_process_boot_start};

    let (install, state) = dirs();
    run(async move {
        let holder = Holder::new();
        let pid = f64::from(holder.pid());
        let started_at = read_process_start_time(pid).unwrap();
        let holder_boot = read_process_boot_start(pid).unwrap();
        let made = make(&install, &state);

        // The writer records it, or a checker has nothing exact to compare.
        assert!(made.updater.acquire_lock().unwrap());
        let written = sb_js::json::parse(&read(&made.lock)).unwrap();
        assert_eq!(
            field(&written, "bootStart"),
            get_process_boot_start().unwrap()
        );
        made.updater.release_lock();

        let body = |start: f64, boot: &str| {
            format!(
                r#"{{"pid":{pid},"timestamp":{},"startTime":{start},"bootStart":"{boot}"}}"#,
                now()
            )
        };
        write(&made.legacy, &body(started_at - 3_600_000.0, &holder_boot));
        assert!(!made.updater.acquire_lock().unwrap());

        // A later process given the pid: its epoch start happens to match, its start since
        // boot does not.
        write(&made.legacy, &body(started_at, "boot-a:17"));
        assert!(made.updater.acquire_lock().unwrap());
        made.updater.release_lock();
    });
}

#[test]
fn release_leaves_a_lock_that_is_no_longer_ours_alone() {
    let (install, state) = dirs();
    run(async move {
        let made = make(&install, &state);
        assert!(made.updater.acquire_lock().unwrap());
        // Another updater broke ours as stale and holds the path now.
        let theirs = format!(
            r#"{{"pid":{},"timestamp":{},"token":"theirs"}}"#,
            std::process::id(),
            now()
        );
        write(&made.legacy, &theirs);

        made.updater.release_lock();

        assert_eq!(read(&made.legacy), theirs);
    });
}

#[test]
fn an_update_runs_from_a_read_only_install_root_the_lock_lives_under_the_config_root() {
    let (install, state) = dirs();
    run(async move {
        let made = make(&install, &state);
        refuse_writes_under(Some((&made.install, "EROFS")));

        assert!(made.updater.acquire_lock().unwrap());
        assert!(exists(&made.lock));
        assert!(!exists(&made.legacy));

        made.updater.release_lock();
        assert!(!exists(&made.lock));
        refuse_writes_under(None);
    });
}

#[test]
fn a_lock_that_cannot_be_created_is_an_error_naming_it_not_another_update_is_running() {
    let (install, state) = dirs();
    run(async move {
        let made = make(&install, &state);
        refuse_writes_under(Some((&made.state, "EACCES")));

        let message = made.updater.acquire_lock().unwrap_err().to_string();
        assert!(
            message.starts_with("Cannot take the update lock at "),
            "{message}"
        );
        assert!(message.contains("EACCES"), "{message}");
        assert!(!made.updater.was_locked_out());
        let rejected = made.updater.perform_update().await.unwrap_err();
        assert!(rejected.to_string().contains("EACCES"));
        assert!(!made.updater.was_locked_out());
        refuse_writes_under(None);
    });
}

#[test]
fn mirrors_the_claim_where_older_updaters_look_when_the_install_root_is_writable() {
    let (install, state) = dirs();
    run(async move {
        let made = make(&install, &state);
        assert!(made.updater.acquire_lock().unwrap());
        assert_eq!(read(&made.legacy), read(&made.lock));
        made.updater.release_lock();
        assert!(!exists(&made.legacy));
        assert!(!exists(&made.lock));
    });
}

#[test]
fn two_new_style_updaters_exclude_each_other_through_the_config_root_lock() {
    let (install, state) = dirs();
    run(async move {
        let first = make(&install, &state);
        let second = make(&install, &state);
        assert!(first.updater.acquire_lock().unwrap());
        // Only the config-root lock is left, as on a read-only install root.
        std::fs::remove_file(&first.legacy).unwrap();

        assert!(!second.updater.acquire_lock().unwrap());
        assert!(second.updater.was_locked_out());

        first.updater.release_lock();
        assert!(second.updater.acquire_lock().unwrap());
        second.updater.release_lock();
    });
}
