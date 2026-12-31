//! The framework sync wiring of the boot, on an empty invented project. No git: the fallback is off.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1b_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap::framework_sync::*;
use sb_app::core::bootstrap_wiring::BootstrapDisposables;
use sb_codeintel::intelligence::framework::framework_sync_pipeline::{
    PackageWatcher, WatchFactory,
};
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::strada::FrameworkSyncConfig;
use sb_config::config::strada_deps::{DepsHost, check_strada_deps};
use sb_sqlite::Db;
use w10_boot1b_support::{TempDir, config, logger};

struct NoWatch;

impl WatchFactory for NoWatch {
    fn watch(&self, _: &[String], _: fn(&str) -> bool, _: bool, _: bool) -> Rc<dyn PackageWatcher> {
        unreachable!("the watcher is off")
    }
}

/// Keeps what the watcher was asked for, and whether it was closed.
#[derive(Clone, Default)]
struct KeptWatch {
    asked: Rc<RefCell<Vec<String>>>,
    closed: Rc<Cell<bool>>,
}

impl PackageWatcher for KeptWatch {
    fn on(&self, _: &str, _: Rc<dyn Fn(&str)>) {}

    fn close(&self) -> sb_rt::Task<()> {
        self.closed.set(true);
        sb_rt::start(async {})
    }
}

impl WatchFactory for KeptWatch {
    fn watch(
        &self,
        paths: &[String],
        _: fn(&str) -> bool,
        _: bool,
        _: bool,
    ) -> Rc<dyn PackageWatcher> {
        self.asked.borrow_mut().extend_from_slice(paths);
        Rc::new(self.clone())
    }
}

fn configured(home: &TempDir) -> Config {
    let mut c = config(&[]);
    c.memory.db_path = home.join("memory");
    c.unity_project_path = home.join("project");
    std::fs::create_dir_all(&c.unity_project_path).unwrap();
    c.strada.framework_sync = Some(FrameworkSyncConfig {
        git_fallback_enabled: Some(false),
        ..FrameworkSyncConfig::default()
    });
    c
}

async fn settle() {
    for _ in 0..50 {
        sb_rt::yield_now().await;
    }
}

fn run(block_the_database: bool) -> (usize, Vec<String>, usize) {
    let log = logger();
    let home: &'static TempDir = Box::leak(Box::new(TempDir::new().unwrap()));
    let c = configured(home);
    if block_the_database {
        // A folder where the database file belongs.
        std::fs::create_dir_all(format!("{}/framework-knowledge.db", c.memory.db_path)).unwrap();
    }
    sb_rt::run(async move {
        let strada_deps = check_strada_deps(
            &DepsHost::process(sb_log::runtime_paths::Env::new()),
            &c.unity_project_path,
            None,
            None,
        );
        let disposables = Rc::new(BootstrapDisposables::new());
        let wired = Rc::new(Cell::new(0));
        let notices = StartupNotices::default();
        let sync = start_framework_sync(FrameworkSyncParams {
            config: Rc::new(c),
            strada_deps,
            db: Db::spawn().unwrap(),
            default_git_cache_dir: home.join("cache"),
            watch: Rc::new(NoWatch),
            disposables: disposables.clone(),
            logger: log,
        });
        let count = wired.clone();
        let _slot = wire_framework_prompt_generator(
            &sync,
            Rc::new(move |_| {
                count.set(count.get() + 1);
                Ok(())
            }),
            notices.clone(),
            log,
        );
        assert_eq!(wired.get(), 0, "wired before the sync settled");
        for _ in 0..3000 {
            if sync.handoff.settled() {
                break;
            }
            sb_rt::sleep(10.0).await;
        }
        settle().await;
        assert!(sync.handoff.settled());
        let registered = disposables.size();
        disposables.teardown().await;
        (wired.get(), notices.borrow().clone(), registered)
    })
    .unwrap()
}

/// `bootstrap.ts` 716-718: once the sync has settled, the watcher of a configuration that asks
/// for one is started, on the package sources.
#[test]
fn a_configuration_that_asks_for_the_watcher_gets_it_after_the_sync() {
    let log = logger();
    let home = TempDir::new().unwrap();
    let mut c = configured(&home);
    c.strada.framework_sync.as_mut().unwrap().watch_enabled = Some(true);
    let source = home.join("mcp-source");
    std::fs::create_dir_all(&source).unwrap();
    let cache = home.join("cache");
    let watch = KeptWatch::default();
    let kept = watch.clone();
    let asked = source.clone();
    sb_rt::run(async move {
        let mut strada_deps = check_strada_deps(
            &DepsHost::process(sb_log::runtime_paths::Env::new()),
            &c.unity_project_path,
            None,
            None,
        );
        strada_deps.mcp_path = Some(asked);
        let disposables = Rc::new(BootstrapDisposables::new());
        let sync = start_framework_sync(FrameworkSyncParams {
            config: Rc::new(c),
            strada_deps,
            db: Db::spawn().unwrap(),
            default_git_cache_dir: cache,
            watch: Rc::new(watch.clone()),
            disposables: disposables.clone(),
            logger: log,
        });
        for _ in 0..3000 {
            if !watch.asked.borrow().is_empty() {
                break;
            }
            sb_rt::sleep(10.0).await;
        }
        assert!(sync.handoff.settled());
        disposables.teardown().await;
    })
    .unwrap();
    assert_eq!(*kept.asked.borrow(), [source]);
    assert!(kept.closed.get(), "the teardown left the watcher open");
}

#[test]
fn the_generator_is_wired_only_once_the_sync_has_settled() {
    let (wired, notices, disposers) = run(false);
    assert_eq!(wired, 1);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(disposers, 2);
}

#[test]
fn a_store_that_cannot_open_is_said_in_the_boot_report() {
    let (wired, notices, _) = run(true);
    assert_eq!(wired, 0);
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0].starts_with("Framework knowledge sync failed: "),
        "{notices:?}"
    );
}
