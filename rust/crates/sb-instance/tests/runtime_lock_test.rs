//! `core/runtime-lock.test.ts`: one install gets exactly one live runtime.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "common/child.rs"]
mod child;

use std::cell::{Cell, RefCell};
use std::fs;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use sb_instance::core::runtime_lock::{
    AcquireOptions, AcquireResult, Pause, Release, RuntimeLockHolder, RuntimeLockPauses,
    UnidentifiedHolderReason, acquire_runtime_lock, hooks, install_lock_path,
    legacy_runtime_lock_path, read_runtime_lock_holder,
};
use sb_js::json::{self, Value};
use sb_log::node_process::host_name;
use sb_replay::TempDir;
use sb_rt::core::process_start_time::read_process_start_time;
use sb_rt::start;

struct Roots {
    _config: TempDir,
    _install: TempDir,
    config: String,
    install: String,
}

impl Roots {
    fn new() -> Rc<Self> {
        let (config, install) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        Rc::new(Roots {
            config: config.path(),
            install: install.path(),
            _config: config,
            _install: install,
        })
    }

    /// The authoritative lock, under the config root.
    fn lock_path(&self) -> String {
        install_lock_path(&self.config, &self.install, "runtime")
    }

    fn legacy_path(&self) -> String {
        legacy_runtime_lock_path(&self.install)
    }

    async fn acquire(&self, channel: &str) -> AcquireResult {
        self.acquire_with(channel, RuntimeLockPauses::default())
            .await
    }

    async fn acquire_with(&self, channel: &str, pauses: RuntimeLockPauses) -> AcquireResult {
        let options = AcquireOptions {
            install_root: self.install.clone(),
            config_root: self.config.clone(),
            channel_type: channel.to_owned(),
            logger: None,
            pauses: Some(pauses),
        };
        start(async move { acquire_runtime_lock(options).await })
            .await
            .unwrap()
    }

    async fn holder(&self) -> Option<RuntimeLockHolder> {
        start(read_runtime_lock_holder(
            self.install.clone(),
            self.config.clone(),
        ))
        .await
    }
}

fn block<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}

fn write_lock(path: &str, body: &str) {
    fs::create_dir_all(sb_js::path::dirname(path)).unwrap();
    fs::write(path, body).unwrap();
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap()
}

fn exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

fn field(body: &str, key: &str) -> Option<String> {
    let value = json::parse(body).unwrap();
    value.get(key).map(|v| match v {
        Value::String(s) => s.to_string_lossy(),
        other => json::stringify(other).unwrap(),
    })
}

fn release_of(result: &AcquireResult) -> Option<Release> {
    match result {
        AcquireResult::Acquired(release) => Some(release.clone()),
        AcquireResult::Refused { .. } => None,
    }
}

async fn release(result: &AcquireResult) {
    if let Some(release) = release_of(result) {
        release.release().await.unwrap();
    }
}

fn acquired(result: &AcquireResult) -> bool {
    release_of(result).is_some()
}

fn holder_pid(result: &AcquireResult) -> Option<f64> {
    match result {
        AcquireResult::Refused { holder, .. } => Some(holder.pid),
        AcquireResult::Acquired(_) => None,
    }
}

/// A live foreign process.
struct Sleeper(std::process::Child);

impl Sleeper {
    fn new() -> Self {
        // Windows has no `sleep`; `ping` waits as long.
        let mut command = Command::new(if cfg!(windows) { "ping" } else { "sleep" });
        if cfg!(windows) {
            command.args(["-n", "600", "127.0.0.1"]);
        } else {
            command.arg("600");
        }
        Sleeper(command.stdout(Stdio::null()).spawn().unwrap())
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

const STALE: &str =
    r#"{"pid":134217728,"startedAtIso":"2026-01-01T00:00:00Z","channel":"telegram"}"#;

fn lock_of(pid: u32, channel: &str) -> String {
    format!(r#"{{"pid":{pid},"startedAtIso":"2026-01-01T00:00:00Z","channel":"{channel}"}}"#)
}

#[test]
fn a_release_waits_for_the_system_over_turns_of_the_loop() {
    let turns = block(async {
        let roots = Roots::new();
        let release = release_of(&roots.acquire("web").await).unwrap();
        let done = Rc::new(Cell::new(false));
        let settled = done.clone();
        let released = start(async move {
            release.release().await.unwrap();
            settled.set(true);
        });
        for _ in 0..100 {
            sb_rt::yield_now().await;
        }
        assert!(
            !done.get(),
            "the queue of promises alone does not settle it"
        );
        let mut turns = 0;
        while !done.get() {
            sb_rt::set_immediate().await;
            turns += 1;
        }
        released.await;
        assert!(!exists(&roots.lock_path()) && !exists(&roots.legacy_path()));
        turns
    });
    // The rename, the read and the removal, of the lock and then of its copy for older builds.
    assert_eq!(turns, 6);
}

#[test]
fn child_holder() {
    child::hold_if_asked();
}

#[test]
fn acquires_cleanly_on_an_empty_install() {
    let roots = Roots::new();
    block(async move {
        let result = roots.acquire("web").await;
        assert!(acquired(&result));
        let written = read(&roots.lock_path());
        assert_eq!(field(&written, "pid"), Some(std::process::id().to_string()));
        assert_eq!(field(&written, "channel").unwrap(), "web");
        release(&result).await;
        assert!(!exists(&roots.lock_path()));
    });
}

#[test]
fn refuses_when_a_live_foreign_process_holds_the_lock() {
    let roots = Roots::new();
    let sleeper = Sleeper::new();
    let pid = sleeper.pid();
    write_lock(&roots.lock_path(), &lock_of(pid, "cli"));
    block(async move {
        let result = roots.acquire("web").await;
        assert_eq!(holder_pid(&result), Some(f64::from(pid)));
    });
}

#[test]
fn takes_over_a_stale_lock_whose_pid_is_gone() {
    let roots = Roots::new();
    write_lock(&roots.lock_path(), STALE);
    block(async move {
        let result = roots.acquire("web").await;
        assert!(acquired(&result));
        release(&result).await;
    });
}

#[test]
fn treats_a_corrupt_lock_file_as_stale_instead_of_wedging_startup() {
    let roots = Roots::new();
    write_lock(&roots.lock_path(), "{not json at all");
    block(async move {
        let result = roots.acquire("slack").await;
        assert!(acquired(&result));
        release(&result).await;
    });
}

type Slot = Rc<RefCell<Option<AcquireResult>>>;

/// A pause in which another starter runs to the end.
fn second_starter(roots: &Rc<Roots>, slot: &Slot, then: impl Fn() + Clone + 'static) -> Pause {
    let (roots, slot) = (roots.clone(), slot.clone());
    Rc::new(move || {
        let (roots, slot, then) = (roots.clone(), slot.clone(), then.clone());
        start(async move {
            let second = roots.acquire("discord").await;
            slot.replace(Some(second));
            then();
        })
    })
}

#[test]
fn a_delayed_stale_lock_removal_cannot_delete_a_fresh_claim() {
    let roots = Roots::new();
    write_lock(&roots.lock_path(), STALE);
    block(async move {
        let second = Slot::default();
        let pauses = RuntimeLockPauses {
            after_judging: Some(second_starter(&roots, &second, || {})),
            before_publish: None,
        };
        let first = roots.acquire_with("web", pauses).await;
        let second = second.take().unwrap();
        assert!(acquired(&second));
        assert!(!acquired(&first));
        assert_eq!(
            field(&read(&roots.lock_path()), "channel").unwrap(),
            "discord"
        );
        release(&second).await;
    });
}

fn temporary_files(dir: &str) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect()
}

#[test]
fn a_claim_is_published_whole_never_as_an_empty_file_another_starter_could_call_stale() {
    let roots = Roots::new();
    block(async move {
        let second = Slot::default();
        let watched = roots.clone();
        let (inner, slot) = (roots.clone(), second.clone());
        let pause: Pause = Rc::new(move || {
            // Mid-claim, the lock path shows nothing half-written.
            assert!(!exists(&watched.lock_path()));
            let (inner, slot) = (inner.clone(), slot.clone());
            start(async move {
                let second = inner.acquire("discord").await;
                slot.replace(Some(second));
            })
        });
        let pauses = RuntimeLockPauses {
            after_judging: None,
            before_publish: Some(pause),
        };
        let first = roots.acquire_with("web", pauses).await;
        let second = second.take().unwrap();
        assert_eq!(
            [&first, &second]
                .into_iter()
                .filter(|r| acquired(r))
                .count(),
            1
        );
        for path in [roots.lock_path(), roots.legacy_path()] {
            assert!(temporary_files(&sb_js::path::dirname(&path)).is_empty());
        }
        release(&first).await;
        release(&second).await;
    });
}

#[test]
fn release_is_idempotent_and_never_clobbers_a_successors_claim() {
    let roots = Roots::new();
    block(async move {
        let first = roots.acquire("web").await;
        assert!(acquired(&first));
        release(&first).await;
        release(&first).await;

        let second = roots.acquire("discord").await;
        assert!(acquired(&second));
        // First holder releases late, after a successor took over.
        release(&first).await;
        assert!(exists(&roots.lock_path()));
        assert_eq!(
            field(&read(&roots.lock_path()), "channel").unwrap(),
            "discord"
        );
        release(&second).await;
    });
}

/// Puts back what a test made unwritable, however it ends.
struct Unwritable;

impl Unwritable {
    fn new(root: &str, code: &str) -> Self {
        hooks::set_unwritable(Some((root, code)));
        Unwritable
    }
}

impl Drop for Unwritable {
    fn drop(&mut self) {
        hooks::set_unwritable(None);
    }
}

#[test]
fn starts_from_a_read_only_install_root_erofs_the_lock_lives_under_the_config_root() {
    let roots = Roots::new();
    let _unwritable = Unwritable::new(&roots.install, "EROFS");
    block(async move {
        let result = roots.acquire("web").await;
        assert!(
            acquired(&result),
            "a read-only install root must not stop startup"
        );
        assert!(exists(&roots.lock_path()));
        assert!(!exists(&roots.legacy_path()));
        release(&result).await;
        assert!(!exists(&roots.lock_path()));
    });
}

#[test]
fn starts_from_a_root_owned_install_root_eacces() {
    let roots = Roots::new();
    let install = roots.install.clone();
    let mode = |mode| sb_log::node_fs::set_mode(&install, mode).unwrap();
    mode(0o555);
    let probe = format!("{install}/probe");
    // Root ignores the mode; the writes under it are then failed as that file system fails them.
    let unwritable = fs::write(&probe, "").is_ok().then(|| {
        fs::remove_file(&probe).unwrap();
        mode(0o755);
        Unwritable::new(&install, "EACCES")
    });
    let kept = roots.clone();
    block(async move {
        let result = roots.acquire("web").await;
        assert!(
            acquired(&result),
            "an unwritable install root must not stop startup"
        );
        assert!(exists(&roots.lock_path()));
        assert!(!exists(&roots.legacy_path()));
        release(&result).await;
    });
    drop(unwritable);
    mode(0o755);
    drop(kept);
}

#[test]
fn mirrors_the_claim_at_the_legacy_path_when_the_install_root_is_writable_and_releases_both() {
    let roots = Roots::new();
    block(async move {
        let result = roots.acquire("web").await;
        assert!(acquired(&result));
        assert_eq!(read(&roots.legacy_path()), read(&roots.lock_path()));
        release(&result).await;
        assert!(!exists(&roots.legacy_path()));
        assert!(!exists(&roots.lock_path()));
    });
}

#[test]
fn a_live_legacy_lock_still_blocks_a_second_instance_and_nothing_is_claimed() {
    let roots = Roots::new();
    let sleeper = Sleeper::new();
    let pid = sleeper.pid();
    write_lock(&roots.legacy_path(), &lock_of(pid, "telegram"));
    block(async move {
        let result = roots.acquire("web").await;
        assert_eq!(holder_pid(&result), Some(f64::from(pid)));
        assert!(!exists(&roots.lock_path()));
    });
}

#[test]
fn a_live_legacy_lock_blocks_even_when_the_install_root_is_read_only() {
    let roots = Roots::new();
    let sleeper = Sleeper::new();
    write_lock(&roots.legacy_path(), &lock_of(sleeper.pid(), "telegram"));
    let _unwritable = Unwritable::new(&roots.install, "EROFS");
    block(async move {
        assert!(!acquired(&roots.acquire("web").await));
    });
}

#[test]
fn two_new_style_starters_exclude_each_other_through_the_config_root_lock() {
    let roots = Roots::new();
    let (mut holder, said) = child::spawn_holder(&roots.install, &roots.config);
    assert_eq!(said, "acquired");
    // Only the config-root lock is left, as on a read-only install root.
    fs::remove_file(roots.legacy_path()).unwrap();
    let pid = holder.id();
    let checked = roots.clone();
    let refused = block(async move {
        match checked.acquire("web").await {
            AcquireResult::Refused { holder, .. } => {
                Some((holder.pid, holder.channel.to_string_lossy()))
            }
            AcquireResult::Acquired(_) => None,
        }
    });
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(refused, Some((f64::from(pid), "web".to_owned())));
    // The holder is gone: its lock is stale and the next starter takes it.
    block(async move {
        let third = roots.acquire("web").await;
        assert!(acquired(&third));
        release(&third).await;
    });
}

fn age(path: &str, seconds: u64) {
    let when = SystemTime::now() - Duration::from_secs(seconds);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_times(fs::FileTimes::new().set_accessed(when).set_modified(when))
        .unwrap();
}

/// A runtime in a sibling container on the same volume: same hostname, its own pid namespace.
fn other_container_lock(token: &str) -> String {
    format!(
        r#"{{"pid":{},"host":{},"pidNamespace":"another-container","startedAtIso":"2026-01-01T00:00:00Z","channel":"web","token":"{token}"}}"#,
        std::process::id(),
        json::stringify(&Value::from(host_name().as_str())).unwrap()
    )
}

#[test]
fn refuses_a_live_lock_that_another_container_wrote_with_this_processs_own_pid() {
    let roots = Roots::new();
    let theirs = other_container_lock("container-A");
    write_lock(&roots.lock_path(), &theirs);
    block(async move {
        assert!(!acquired(&roots.acquire("web").await));
        assert_eq!(read(&roots.lock_path()), theirs);
    });
}

#[test]
fn refuses_that_containers_lock_at_the_legacy_path_too() {
    let roots = Roots::new();
    let theirs = other_container_lock("container-A");
    write_lock(&roots.legacy_path(), &theirs);
    block(async move {
        assert!(!acquired(&roots.acquire("web").await));
        assert_eq!(read(&roots.legacy_path()), theirs);
        assert!(!exists(&roots.lock_path()));
    });
}

#[test]
fn refuses_a_live_lock_from_another_host_whatever_its_pid_looks_like_here() {
    let roots = Roots::new();
    let theirs = r#"{"pid":134217728,"host":"another-host","startedAtIso":"2026-01-01T00:00:00Z","channel":"web","token":"host-B"}"#;
    write_lock(&roots.lock_path(), theirs);
    block(async move {
        match roots.acquire("web").await {
            AcquireResult::Refused { holder, .. } => {
                assert_eq!(holder.pid, 134_217_728.0);
                assert_eq!(holder.host.unwrap().to_string_lossy(), "another-host");
            }
            AcquireResult::Acquired(_) => panic!("expected a refusal"),
        }
        assert_eq!(read(&roots.lock_path()), theirs);
    });
}

#[test]
fn takes_over_a_foreign_lock_once_its_owner_stopped_refreshing_it() {
    let roots = Roots::new();
    write_lock(
        &roots.lock_path(),
        &other_container_lock("crashed-container"),
    );
    age(&roots.lock_path(), 600);
    block(async move {
        let result = roots.acquire("web").await;
        assert!(acquired(&result));
        release(&result).await;
    });
}

#[test]
fn takes_over_its_own_pids_lock_in_its_own_namespace_when_this_process_did_not_write_it() {
    let roots = Roots::new();
    block(async move {
        let first = roots.acquire("web").await;
        let ours = read(&roots.lock_path());
        release(&first).await;
        let token = field(&ours, "token").unwrap();
        write_lock(
            &roots.lock_path(),
            &ours.replace(&token, "an-earlier-incarnation"),
        );

        let result = roots.acquire("discord").await;
        assert!(acquired(&result));
        assert_eq!(
            field(&read(&roots.lock_path()), "channel").unwrap(),
            "discord"
        );
        release(&result).await;
    });
}

#[test]
fn the_holder_keeps_its_locks_fresh_so_a_starter_elsewhere_can_tell_it_from_a_crashed_one() {
    let roots = Roots::new();
    block(async move {
        sb_rt::use_virtual_time();
        let result = roots.acquire("web").await;
        assert!(acquired(&result));
        let paths = [roots.lock_path(), roots.legacy_path()];
        for path in &paths {
            age(path, 600);
        }
        sb_rt::sleep(60_000.0).await;
        for path in &paths {
            let modified = fs::metadata(path).unwrap().modified().unwrap();
            let since = modified.duration_since(SystemTime::UNIX_EPOCH).unwrap();
            assert!(sb_rt::date_now() - (since.as_millis() as f64) < 60_000.0);
        }
        release(&result).await;
    });
}

#[test]
fn is_known_on_linux_by_its_start_counted_from_boot_which_a_clock_step_does_not_move() {
    let roots = Roots::new();
    let own = f64::from(std::process::id());
    hooks::set_boot_start(own, Some("boot-a:99"));
    // A live process here that is not this one.
    let sleeper = Sleeper::new();
    let pid = f64::from(sleeper.pid());
    let started_at = read_process_start_time(pid).expect("this machine cannot read a start time");
    block(async move {
        let first = roots.acquire("web").await;
        let identity = read(&roots.lock_path());
        release(&first).await;
        // The writer records it, or a checker has nothing exact to compare.
        assert_eq!(field(&identity, "processBootStart").unwrap(), "boot-a:99");

        let lock = |started: f64, boot: &str| {
            let text = |key: &str| {
                field(&identity, key).map(|v| json::stringify(&Value::from(v.as_str())).unwrap())
            };
            let namespace = text("pidNamespace")
                .map_or_else(String::new, |ns| format!(r#","pidNamespace":{ns}"#));
            format!(
                r#"{{"pid":{pid},"startedAtIso":"2026-01-01T00:00:00Z","channel":"web","host":{}{namespace},"processStartedAtMs":{started},"processBootStart":"{boot}"}}"#,
                text("host").unwrap()
            )
        };
        hooks::set_boot_start(pid, Some("boot-a:4242"));

        // The wall clock stepped an hour since the runtime recorded its start.
        write_lock(
            &roots.lock_path(),
            &lock(started_at - 3_600_000.0, "boot-a:4242"),
        );
        assert!(roots.holder().await.unwrap().identified);

        // A later process given the pid: its epoch start matches, its start since boot does not.
        write_lock(&roots.lock_path(), &lock(started_at, "boot-a:17"));
        let held = roots.holder().await.unwrap();
        assert!(!held.identified);
        assert_eq!(
            held.unidentified_because,
            Some(UnidentifiedHolderReason::StartedAtAnotherTime)
        );
        hooks::set_boot_start(pid, None);
        hooks::set_boot_start(own, None);
    });
}

#[test]
fn three_starters_on_one_stale_lock_yield_one_runtime_even_while_a_removal_leaves_the_path_vacant()
{
    let roots = Roots::new();
    // A read-only install root skips the legacy mirror, the only other gate.
    let _unwritable = Unwritable::new(&roots.install, "EROFS");
    write_lock(&roots.lock_path(), STALE);
    block(async move {
        let third: Arc<Mutex<Option<bool>>> = Arc::default();
        let b = Slot::default();
        let (config, install, path) = (
            roots.config.clone(),
            roots.install.clone(),
            roots.lock_path(),
        );
        let seen = third.clone();
        // C arrives the moment anything renames the lock away: on a thread of its own, so that
        // the renamer waits for it as the original's does.
        let arm = move || {
            let (config, install, seen) = (config.clone(), install.clone(), seen.clone());
            sb_config::env_file::hooks::after_next_rename(&path, move || {
                std::thread::spawn(move || {
                    hooks::set_unwritable(Some((&install, "EROFS")));
                    let got = sb_rt::run(async move {
                        let options = AcquireOptions {
                            install_root: install,
                            config_root: config,
                            channel_type: "slack".to_owned(),
                            ..AcquireOptions::default()
                        };
                        acquired(&acquire_runtime_lock(options).await.unwrap())
                    })
                    .unwrap();
                    *seen.lock().unwrap() = Some(got);
                })
                .join()
                .unwrap();
            });
        };
        let pauses = RuntimeLockPauses {
            after_judging: Some(second_starter(&roots, &b, arm)),
            before_publish: None,
        };
        let a = roots.acquire_with("web", pauses).await;
        let b = b.take().unwrap();
        let by_hook = *third.lock().unwrap();
        let c = match by_hook {
            Some(_) => None,
            None => Some(roots.acquire("slack").await),
        };
        let c_acquired = by_hook.unwrap_or_else(|| c.as_ref().is_some_and(acquired));

        let winners = [acquired(&a), acquired(&b), c_acquired];
        assert_eq!(winners.iter().filter(|won| **won).count(), 1);
        assert!(acquired(&b));
        assert_eq!(
            field(&read(&roots.lock_path()), "channel").unwrap(),
            "discord"
        );
        sb_config::env_file::hooks::clear();
        release(&a).await;
        release(&b).await;
    });
}

#[test]
fn a_takeover_that_a_crashed_starter_left_unfinished_is_refused_never_broken() {
    let roots = Roots::new();
    write_lock(&roots.lock_path(), STALE);
    let recovery = format!("{}.recovery", roots.lock_path());
    fs::write(
        &recovery,
        format!(
            r#"{{"pid":134217728,"host":{},"startedAtIso":"2026-01-01T00:00:00Z","channel":"web"}}"#,
            json::stringify(&Value::from(host_name().as_str())).unwrap()
        ),
    )
    .unwrap();
    block(async move {
        match roots.acquire("web").await {
            AcquireResult::Refused { recovery_file, .. } => {
                assert_eq!(recovery_file, Some(recovery.clone()));
            }
            AcquireResult::Acquired(_) => panic!("expected a refusal"),
        }
        assert_eq!(read(&roots.lock_path()), STALE);
        assert!(exists(&recovery));
    });
}
