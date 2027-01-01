//! `auto-updater-flow.test.ts`.

use std::rc::Rc;

use sb_app::core::auto_updater::InstallMethod;
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_instance::core::runtime_lock::install_lock_path;
use sb_replay::TempDir;
use sb_rt::date_now;

use super::updater_common::Rig;

/// Its own install and state root: with neither, the updater would take this checkout's lock.
fn rig(dir: &str) -> Rig {
    let mut rig = Rig::new(dir, dir);
    rig.config.auto_restart = true;
    rig.registry = Rc::new(ChannelActivityRegistry::new(None, None, None));
    rig
}

#[test]
fn should_complete_full_lockfile_lifecycle() {
    super::support::run(async {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        let updater = rig(&dir).build();
        let lock = install_lock_path(&dir, &dir, "update");
        let legacy = sb_js::path::join(&[&dir, ".strada-update.lock"]);
        let exists = |path: &str| std::path::Path::new(path).exists();

        assert!(updater.acquire_lock().unwrap());
        assert!(exists(&lock));
        assert!(exists(&legacy));
        // The same PID, within 30 minutes.
        assert!(!updater.acquire_lock().unwrap());
        updater.release_lock();
        assert!(!exists(&lock));
        assert!(!exists(&legacy));
        assert!(updater.acquire_lock().unwrap());
        updater.release_lock();
    });
}

#[test]
fn should_integrate_channel_activity_registry_for_idle_detection() {
    super::support::run(async {
        // A past startup time gets past the grace period.
        let registry =
            ChannelActivityRegistry::new(Some(date_now() - 6.0 * 60.0 * 1000.0), None, None);
        assert!(registry.is_idle(5.0));
        registry.record_activity("web", "chat-1");
        assert!(!registry.is_idle(5.0));
        let chats = registry.get_active_chat_ids(None);
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].channel_name, "web");
    });
}

#[test]
fn should_shutdown_cleanly_without_errors() {
    super::support::run(async {
        let tmp = TempDir::new().unwrap();
        rig(&tmp.path()).build().shutdown();
    });
}

#[test]
fn should_detect_install_method_based_on_directory_contents() {
    super::support::run(async {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        let global = sb_js::path::join(&[&dir, "global-node-modules"]);
        let install = sb_js::path::join(&[&global, "strada-brain"]);
        std::fs::create_dir_all(&install).unwrap();

        let updater = || {
            let mut rig = rig(&install);
            let global = global.clone();
            rig.options.state_root = None;
            rig.options.global_npm_root_resolver = Some(Rc::new(move || Some(global.clone())));
            rig.build()
        };
        // An install root under the global npm root.
        assert_eq!(updater().detect_install_method(), InstallMethod::NpmGlobal);
        std::fs::create_dir(sb_js::path::join(&[&install, ".git"])).unwrap();
        assert_eq!(updater().detect_install_method(), InstallMethod::Git);
    });
}
