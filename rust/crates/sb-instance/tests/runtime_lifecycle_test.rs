//! `core/runtime-lifecycle.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "common/child.rs"]
mod child;

use std::cell::{Cell, RefCell};
use std::fs;
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::rc::Rc;

use sb_contracts::core::auto_updater::{LocalRuntimeInspection, RuntimeProcessInfo};
use sb_instance::core::runtime_lifecycle::{
    DEFAULT_STOP_TIMEOUT_MS, Signal, SignalError, StopRuntimeProcessesOptions,
    StopRuntimeProcessesResult, describe_unsignalled_lock_holder,
    get_matching_local_runtime_processes, infer_channel_from_runtime_command, is_tcp_port_busy,
    restart_needs_web_ports, stop_runtime_processes,
};
use sb_instance::core::runtime_lock::{
    AcquireOptions, AcquireResult, LockPayload, RuntimeLockHolder, UnidentifiedHolderReason,
    acquire_runtime_lock, install_lock_path, read_runtime_lock_holder,
};
use sb_instance::core::shutdown_exit_code::SHUTDOWN_TIMEOUT_MS;
use sb_js::json::{self, Value};
use sb_js::{JsString, date};
use sb_replay::TempDir;
use sb_rt::start;

fn block<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}

fn process(pid: f64, cwd: Option<&str>, command: &str) -> RuntimeProcessInfo {
    RuntimeProcessInfo {
        pid,
        cwd: cwd.map(str::to_owned),
        command: command.to_owned(),
    }
}

fn own_pid() -> f64 {
    f64::from(std::process::id())
}

const INSTALL: &str = "/repo/Strada.Brain";
const COMMAND: &str = "node src/index.ts start --channel web";

fn inspection(runtimes: Vec<RuntimeProcessInfo>) -> LocalRuntimeInspection {
    LocalRuntimeInspection {
        install_root: INSTALL.to_owned(),
        matching_runtime: runtimes.first().cloned(),
        runtimes,
    }
}

fn pids(list: &[RuntimeProcessInfo]) -> Vec<f64> {
    list.iter().map(|r| r.pid).collect()
}

#[test]
fn child_holder() {
    child::hold_if_asked();
}

#[test]
fn filters_matching_runtime_processes_by_install_root_and_excludes_the_current_pid() {
    let found = inspection(vec![
        process(101.0, Some(INSTALL), COMMAND),
        process(202.0, Some("/other/Strada.Brain"), COMMAND),
        process(own_pid(), Some(INSTALL), COMMAND),
    ]);
    assert_eq!(
        get_matching_local_runtime_processes(&found, None, None),
        [process(101.0, Some(INSTALL), COMMAND)]
    );
}

const LOCK_FILE: &str = "/home/u/.strada/locks/0123456789abcdef.runtime.lock";

fn holder(pid: f64, local: bool, identified: bool) -> RuntimeLockHolder {
    RuntimeLockHolder {
        holder: LockPayload {
            pid,
            started_at_iso: JsString::from("2026-10-11T00:00:00Z"),
            channel: JsString::from("web,telegram"),
            host: Some(JsString::from("box-b")),
            pid_namespace: None,
            process_started_at_ms: None,
            process_boot_start: None,
            token: None,
        },
        local,
        identified,
        unidentified_because: None,
        lock_file: LOCK_FILE.to_owned(),
    }
}

fn matching(
    runtimes: Vec<RuntimeProcessInfo>,
    current: f64,
    held: &RuntimeLockHolder,
) -> Vec<RuntimeProcessInfo> {
    get_matching_local_runtime_processes(&inspection(runtimes), Some(current), Some(held))
}

#[test]
fn is_found_through_the_runtime_lock() {
    let found = matching(vec![], own_pid(), &holder(4242.0, true, true));
    assert_eq!(pids(&found), [4242.0]);
    assert_eq!(
        infer_channel_from_runtime_command(&found[0].command, "cli"),
        "web,telegram"
    );
}

#[test]
fn is_listed_once_when_the_scan_found_it_too() {
    let scanned = process(
        101.0,
        Some(INSTALL),
        "node dist/index.js start --channel web",
    );
    let found = matching(vec![scanned.clone()], own_pid(), &holder(101.0, true, true));
    assert_eq!(found, [scanned]);
}

#[test]
fn is_not_offered_for_signalling_when_it_runs_on_another_host_or_in_another_container_or_is_this_process()
 {
    assert!(matching(vec![], own_pid(), &holder(4242.0, false, false)).is_empty());
    assert!(matching(vec![], 4242.0, &holder(4242.0, true, true)).is_empty());
}

#[test]
fn is_not_offered_for_signalling_when_the_process_at_its_pid_is_not_the_one_that_wrote_the_lock() {
    assert!(matching(vec![], own_pid(), &holder(4242.0, true, false)).is_empty());
    let scanned = process(
        101.0,
        Some("/elsewhere"),
        "node dist/index.js start --channel web",
    );
    assert!(matching(vec![scanned], own_pid(), &holder(101.0, true, false)).is_empty());
}

async fn held(install: &str, config: &str) -> Option<RuntimeLockHolder> {
    start(read_runtime_lock_holder(
        install.to_owned(),
        config.to_owned(),
    ))
    .await
}

async fn stop(
    runtimes: Vec<RuntimeProcessInfo>,
    options: StopRuntimeProcessesOptions,
) -> Rc<StopRuntimeProcessesResult> {
    start(async move { Rc::new(stop_runtime_processes(runtimes, options).await) }).await
}

// Unix only: start times are read under a Unix locale, and the holder is ended with `kill -9`.
#[cfg(unix)]
#[test]
fn a_live_runtime_that_chdird_to_its_config_root_is_found_and_stopped_whatever_language_its_user_speaks()
 {
    let (config, install) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (config_root, install_root) = (config.path(), install.path());
    // The language is the environment of the processes that read start times, the holder and
    // this one. A test cannot change its own, so the checks run in a child that has it.
    if std::env::var_os("SB_TURKISH").is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "a_live_runtime_that_chdird_to_its_config_root_is_found_and_stopped_whatever_language_its_user_speaks",
                "--exact",
            ])
            .envs([
                ("SB_TURKISH", "1"),
                ("LANG", "tr_TR.UTF-8"),
                ("LC_ALL", "tr_TR.UTF-8"),
                ("LC_TIME", "tr_TR.UTF-8"),
            ])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let (mut holder, said) = child::spawn_holder(&install_root, &config_root);
    assert_eq!(said, "acquired");
    let pid = f64::from(holder.id());
    // Node reaps its children as they exit; here a thread does.
    let exited = std::thread::spawn(move || holder.wait().unwrap());

    // What the scan reports for this install: nothing, the cwd is not the install root.
    let inspection = LocalRuntimeInspection {
        install_root: install_root.clone(),
        runtimes: vec![],
        matching_runtime: None,
    };
    let (stopped, found) = block(async move {
        let lock = held(&install_root, &config_root).await;
        let found = get_matching_local_runtime_processes(&inspection, None, lock.as_ref());
        let options = StopRuntimeProcessesOptions {
            timeout_ms: Some(10_000.0),
            poll_ms: Some(50.0),
            ..Default::default()
        };
        let result = stop(found.clone(), options).await;
        (pids(&result.stopped), pids(&found))
    });
    // Before the asserts, so that a failure cannot leave the holder running.
    end_holder(pid);
    assert_eq!(found, [pid]);
    assert_eq!(stopped, [pid]);
    exited.join().unwrap();
}

/// Ends a process of this test that is still there.
// Unix only: start times are read under a Unix locale, and the holder is ended with `kill -9`.
#[cfg(unix)]
fn end_holder(pid: f64) {
    let _ = Command::new("kill")
        .args(["-9", &sb_js::number::number_to_string(pid)])
        .stderr(Stdio::null())
        .status();
}

struct Sleeper(std::process::Child);

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_lock_whose_pid_now_belongs_to_an_unrelated_process_is_never_offered_for_signalling() {
    let (config, install) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (config_root, install_root) = (config.path(), install.path());
    let lock_path = install_lock_path(&config_root, &install_root, "runtime");
    // Windows has no `sleep`; `ping` waits as long.
    let mut command = Command::new(if cfg!(windows) { "ping" } else { "sleep" });
    if cfg!(windows) {
        command
            .args(["-n", "600", "127.0.0.1"])
            .stdout(Stdio::null());
    } else {
        command.arg("600");
    }
    let unrelated = Sleeper(command.spawn().unwrap());
    let pid = unrelated.0.id();
    block(async move {
        // This machine's host and pid namespace as a runtime records them.
        let options = AcquireOptions {
            install_root: install_root.clone(),
            config_root: config_root.clone(),
            channel_type: "web".to_owned(),
            ..AcquireOptions::default()
        };
        let AcquireResult::Acquired(taken) =
            start(async move { acquire_runtime_lock(options).await })
                .await
                .unwrap()
        else {
            panic!("the test could not take its own lock");
        };
        let written = json::parse(&fs::read_to_string(&lock_path).unwrap()).unwrap();
        taken.release().await.unwrap();

        let an_hour_ago = sb_rt::date_now() - 3_600_000.0;
        let started_at_iso = date::to_iso_string(an_hour_ago).unwrap();
        let quoted = |key: &str| {
            written
                .get(key)
                .map(|v: &Value| json::stringify(v).unwrap())
        };
        let namespace = quoted("pidNamespace")
            .map_or_else(String::new, |ns| format!(r#","pidNamespace":{ns}"#));
        let crashed = format!(
            r#""pid":{pid},"startedAtIso":"{started_at_iso}","channel":"web","host":{}{namespace}"#,
            quoted("host").unwrap()
        );
        let left_behind = [
            (
                "a runtime that recorded when it started",
                format!(
                    r#"{{{crashed},"processStartedAtMs":{}}}"#,
                    an_hour_ago - 5_000.0
                ),
                UnidentifiedHolderReason::StartedAtAnotherTime,
            ),
            (
                "a runtime that recorded no start time",
                format!("{{{crashed}}}"),
                UnidentifiedHolderReason::NoStartRecorded,
            ),
            (
                "a runtime from before owners recorded their host",
                format!(r#"{{"pid":{pid},"startedAtIso":"{started_at_iso}","channel":"web"}}"#),
                UnidentifiedHolderReason::NoStartRecorded,
            ),
        ];
        for (writer, lock, because) in left_behind {
            fs::write(&lock_path, lock).unwrap();
            let holder = held(&install_root, &config_root).await.unwrap();
            // Still read as held, so a start is refused as before; only signalling is withheld.
            assert_eq!(holder.holder.pid, f64::from(pid), "{writer}");
            assert!(holder.local && !holder.identified, "{writer}");
            assert_eq!(holder.unidentified_because, Some(because), "{writer}");
            assert_eq!(holder.lock_file, lock_path, "{writer}");

            let inspection = LocalRuntimeInspection {
                install_root: install_root.clone(),
                runtimes: vec![],
                matching_runtime: None,
            };
            let found = get_matching_local_runtime_processes(&inspection, None, Some(&holder));
            assert!(found.is_empty(), "{writer}");
            let told = describe_unsignalled_lock_holder(Some(&holder), None).unwrap();
            assert!(
                told.join("\n").contains(&format!("delete {lock_path}")),
                "{writer}"
            );
        }
    });
}

#[test]
fn says_nothing_when_there_is_no_holder_or_one_kill_and_restart_will_stop() {
    assert_eq!(describe_unsignalled_lock_holder(None, None), None);
    assert_eq!(
        describe_unsignalled_lock_holder(Some(&holder(4242.0, true, true)), None),
        None
    );
}

#[test]
fn names_the_pid_why_it_is_left_alone_and_the_lock_file_to_remove() {
    use UnidentifiedHolderReason as Reason;
    let reasons = [
        (Reason::NoStartRecorded, "records no start time"),
        (Reason::StartUnreadable, "could not be read here"),
        (
            Reason::StartedAtAnotherTime,
            "after a crash its pid can pass to another process",
        ),
    ];
    for (because, says) in reasons {
        let mut named = holder(4242.0, true, false);
        named.unidentified_because = Some(because);
        let [first, second] = describe_unsignalled_lock_holder(Some(&named), None).unwrap();
        assert!(first.contains(&format!("({LOCK_FILE}) names PID 4242")));
        assert!(first.contains(says), "{}", because.as_str());
        assert!(first.contains("kill and restart leave it alone"));
        assert_eq!(
            second,
            format!("If PID 4242 is not a Strada runtime, delete {LOCK_FILE} and start again.")
        );
    }
}

#[test]
fn sends_the_operator_to_where_a_holder_in_another_container_or_host_runs() {
    let [first, second] =
        describe_unsignalled_lock_holder(Some(&holder(4242.0, false, false)), None).unwrap();
    assert!(first.contains(&format!("({LOCK_FILE}) is held by PID 4242 on box-b")));
    assert!(second.contains("Stop it where it runs"));
}

#[test]
fn infers_channel_from_runtime_command() {
    let infer = infer_channel_from_runtime_command;
    assert_eq!(
        infer("node dist/index.js start --channel web", "cli"),
        "web"
    );
    assert_eq!(infer("node dist/index.js cli", "web"), "cli");
    assert_eq!(infer("node dist/index.js start", "web"), "web");
    assert_eq!(
        infer("node dist/index.js start --channel web,telegram", "cli"),
        "web,telegram"
    );
    assert_eq!(
        infer("node dist/index.js start --channel web,whatsapp", "cli"),
        "cli"
    );
}

#[test]
fn does_not_swap_the_default_in_for_a_removed_channel() {
    let infer = infer_channel_from_runtime_command;
    for (command, expected) in [
        ("node dist/index.js start --channel teams", "teams"),
        ("node dist/index.js start --channel web,teams", "web,teams"),
        ("node dist/index.js --teams --daemon", "teams"),
    ] {
        assert_eq!(infer(command, "web"), expected, "{command}");
    }
}

#[test]
fn falls_back_to_default_channel_for_invalid_channel_values() {
    let infer = infer_channel_from_runtime_command;
    assert_eq!(
        infer("node dist/index.js start --channel foobar", "web"),
        "web"
    );
    assert_eq!(
        infer("node dist/index.js start --channel INVALID", "telegram"),
        "telegram"
    );
}

#[test]
fn detects_when_a_tcp_port_is_busy() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = f64::from(server.local_addr().unwrap().port());
    assert_eq!(block(start_probe(port)), Ok(true));
}

async fn start_probe(port: f64) -> Result<bool, sb_instance::core::runtime_lifecycle::ListenError> {
    start(is_tcp_port_busy(port, None)).await
}

#[test]
fn waits_for_the_web_ports_on_restart_for_every_spec_that_includes_web() {
    assert!(restart_needs_web_ports("web"));
    assert!(restart_needs_web_ports("web,telegram"));
    assert!(restart_needs_web_ports("telegram,web"));
    assert!(!restart_needs_web_ports("telegram"));
    assert!(!restart_needs_web_ports("cli"));
}

fn gone() -> SignalError {
    SignalError {
        code: Some("ESRCH".to_owned()),
    }
}

#[test]
fn gracefully_stops_running_runtime_processes() {
    let runtime = process(1234.0, Some(INSTALL), COMMAND);
    let alive = Rc::new(Cell::new(true));
    let sent: Rc<RefCell<Vec<Signal>>> = Rc::default();
    let (seen, living) = (sent.clone(), alive.clone());
    let options = StopRuntimeProcessesOptions {
        timeout_ms: Some(1.0),
        poll_ms: Some(1.0),
        signal_process: Some(Rc::new(move |pid, signal| {
            assert_eq!(pid, 1234.0);
            seen.borrow_mut().push(signal);
            if signal == Signal::Probe && !living.get() {
                return Err(gone());
            }
            Ok(())
        })),
        delay_ms: Some(Rc::new(move |_| {
            alive.set(false);
            start(async {})
        })),
        ..Default::default()
    };
    let wanted = runtime.clone();
    block(async move {
        let result = stop(vec![runtime], options).await;
        assert_eq!(result.stopped, [wanted]);
        assert!(result.failed.is_empty());
    });
    assert!(sent.borrow().contains(&Signal::Term));
}

#[test]
fn gives_a_runtime_its_whole_graceful_shutdown_budget_before_sigkill() {
    const { assert!(DEFAULT_STOP_TIMEOUT_MS > SHUTDOWN_TIMEOUT_MS) };
    let runtime = process(4242.0, Some(INSTALL), "node dist/index.js start");
    let sent: Rc<RefCell<Vec<Signal>>> = Rc::default();
    let seen = sent.clone();
    let wanted = runtime.clone();
    block(async move {
        sb_rt::use_virtual_time();
        // A shutdown that settles the background executor, commits leases and flushes stores:
        // well inside the runtime's own budget.
        let exits_at = sb_rt::date_now() + 30_000.0;
        let options = StopRuntimeProcessesOptions {
            signal_process: Some(Rc::new(move |_, signal| {
                seen.borrow_mut().push(signal);
                if signal == Signal::Probe && sb_rt::date_now() >= exits_at {
                    return Err(gone());
                }
                Ok(())
            })),
            ..Default::default()
        };
        let result = stop(vec![runtime], options).await;
        assert_eq!(result.stopped, [wanted]);
    });
    assert!(!sent.borrow().contains(&Signal::Kill));
}
