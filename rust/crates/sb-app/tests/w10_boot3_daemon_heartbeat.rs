//! `initializeDaemonHeartbeatStage` of `src/core/bootstrap-stages.test.ts`, over the real
//! collaborators of a booted task runtime.

#![allow(clippy::unwrap_used)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::rc::Rc;

use sb_app::core::bootstrap_stages::bootstrap_stages_types::DaemonHeartbeatStageDeps;
use sb_app::core::bootstrap_stages::stage_daemon::{
    DaemonHeartbeatParams, initialize_daemon_heartbeat_stage,
};
use sb_app::core::file_watch_backend::NativeFileWatchBackend;
use sb_log::runtime_paths::Env;
use sb_records::daemon::daemon_storage::DaemonStorage;
use stage::{Boot, boot};
use w10_boot3_support::{run, tool_registry};

const HOOK: &str = "### Hook 1\n- type: webhook\n- action: Run webhook\n";
const RAN: &str = "Daemon starting after crash recovery (it was running before the crash; the start is the default-on boot policy, not a crash-recovery decision)";
const STOPPED: &str = "Daemon starting after crash recovery although it was explicitly stopped before the crash: daemon autonomy is default-on and the stored flag does not gate start; use /daemon stop to stop it again";

/// Starts the daemon after a crash that left `flag`, and answers the lines about the start.
fn start_line(was_crash: bool, flag: Option<&'static str>) -> Vec<String> {
    run(async move {
        let booted = boot(Boot::default()).await;
        let root = booted.root.clone();
        let home = format!("{root}/strada-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(format!("{home}/HEARTBEAT.md"), HOOK).unwrap();
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = Rc::new(DaemonStorage::new(db.clone(), format!("{root}/daemon.db")));
        storage.initialize().unwrap();
        if let Some(flag) = flag {
            storage
                .set_daemon_state("daemon_was_running", flag)
                .unwrap();
        }
        let env: Env = [("HOME", root.clone()), ("STRADA_HOME", home)]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        let started = initialize_daemon_heartbeat_stage(
            DaemonHeartbeatParams {
                config: booted.config.clone(),
                logger: booted.logger,
                tool_registry: tool_registry(),
                background_executor: booted.result.background_executor.clone(),
                task_manager: booted.result.task_manager.clone(),
                command_handler: booted.result.command_handler.clone(),
                daemon_event_bus: sb_contracts::core::event_bus::typed_event_bus(),
                identity_manager: None,
                was_crash,
                daemon_storage: Some(storage.clone()),
                unified_budget_manager: None,
                file_watch: Rc::new(NativeFileWatchBackend),
                db,
                env,
                module_dir: format!("{root}/dist/core"),
                provider_health: booted.providers.health.clone(),
            },
            &DaemonHeartbeatStageDeps::default(),
        )
        .unwrap();
        // The start is unconditional, whatever the flag said.
        assert!(started.heartbeat_loop.is_running());
        assert!(Rc::ptr_eq(&started.daemon_storage, &storage));
        assert!(started.webhook_triggers.contains_key("hook-1"));
        assert_eq!(started.trigger_registry.count(), 1);
        started.heartbeat_loop.stop().unwrap();
        let lines = booted
            .logger
            .ring_buffer()
            .iter()
            .map(|line| line.message.to_string_lossy())
            .filter(|line| line.starts_with("Daemon starting"))
            .collect();
        drop(started);
        booted.close().await;
        lines
    })
}

#[test]
fn starts_the_heartbeat_after_a_crash_and_says_the_flag_did_not_decide_it() {
    assert_eq!(start_line(true, Some("true")), [RAN]);
    assert_eq!(start_line(true, None), [RAN]);
    assert_eq!(start_line(false, Some("true")), Vec::<String>::new());
}

#[test]
fn names_the_default_on_start_when_the_daemon_was_explicitly_stopped_before_the_crash() {
    assert_eq!(start_line(true, Some("false")), [STOPPED]);
}
