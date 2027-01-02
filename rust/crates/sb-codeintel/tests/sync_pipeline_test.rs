//! Port of `intelligence/framework/framework-sync-pipeline.test.ts`, without its cases of the
//! watcher. Where a case synced one package on demand, boot syncs it here.

#![allow(clippy::unwrap_used)]

mod fw_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use fw_support::*;
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_schema_provider::{
    get_framework_schema_provider, initialize_framework_schema_provider,
};
use sb_codeintel::intelligence::framework::framework_sync_pipeline::*;
use sb_codeintel::intelligence::framework::framework_types::FrameworkSyncConfig;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::JsString;
use sb_log::{Level, get_logger};
use sb_replay::TempDir;

const CORE_ONE_BASE: &str = "
namespace Strada.Core.ECS
{
    public abstract class SystemBase { public abstract void OnUpdate(); }
}
";

const CORE_TWO_BASES: &str = "
namespace Strada.Core.ECS
{
    public abstract class SystemBase { public abstract void OnUpdate(); }
    public abstract class NetworkSystemBase : SystemBase { public abstract void OnSync(); }
}
";

const PACKAGE_JSON: &str = r#"{"name":"com.strada.core","version":"1.0.0"}"#;

// ─── The package on disk ────────────────────────────────────────────────────

/// The logger and the log are the process's: one test at a time.
fn alone() -> MutexGuard<'static, ()> {
    static GIT: OnceLock<TempDir> = OnceLock::new();
    static ONE: Mutex<()> = Mutex::new(());
    let guard = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    GIT.get_or_init(|| install_git(NO_GIT));
    sb_log::create_logger("debug", "/dev/null").unwrap();
    guard
}

struct Setup {
    _dir: TempDir,
    tmp: String,
    core: String,
    store: Rc<FrameworkKnowledgeStore>,
}

impl Setup {
    /// Call inside `run`.
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let tmp = real_root(&dir);
        let core = sb_js::path::join(&[&tmp, "Strada.Core"]);
        write_core(&core, CORE_ONE_BASE);
        let store = open_store(&format!("{tmp}/fw.db"));
        Self {
            _dir: dir,
            tmp,
            core,
            store,
        }
    }

    fn source(&self) -> String {
        sb_js::path::join(&[&self.core, "Runtime/SystemBase.cs"])
    }

    fn pipeline(&self) -> FrameworkSyncPipeline {
        let config = FrameworkSyncConfig {
            boot_sync: true,
            git_fallback_enabled: false,
            git_cache_dir: format!("{}/unused-framework-cache", self.tmp),
            git_cache_max_age_ms: 0.0,
            max_drift_score: 30.0,
        };
        let deps = StradaDepsStatus {
            core_installed: true,
            core_path: Some(self.core.clone().into()),
            ..StradaDepsStatus::default()
        };
        FrameworkSyncPipeline::new(Rc::clone(&self.store), config, deps, Some(&self.tmp))
    }

    fn class_names(&self) -> Vec<String> {
        self.store
            .get_latest_snapshot("core", None)
            .unwrap()
            .unwrap()
            .classes
            .iter()
            .map(|c| c.name.to_string_lossy())
            .collect()
    }

    fn sync_count(&self) -> f64 {
        let metadata = self.store.get_metadata("core").unwrap().unwrap();
        sb_replay::to_number(&metadata.sync_count)
    }
}

fn write_core(core: &str, source: &str) {
    write(&format!("{core}/package.json"), PACKAGE_JSON);
    write(&format!("{core}/Runtime/SystemBase.cs"), source);
}

/// Marks a place in the log; answers the lines of a level logged after it.
fn log_after(level: Level) -> impl Fn() -> Vec<String> {
    static NEXT: Mutex<u32> = Mutex::new(0);
    let mark = {
        let mut next = NEXT.lock().unwrap();
        *next += 1;
        JsString::from(format!("mark {next}").as_str())
    };
    let logger = get_logger().unwrap();
    logger.info(mark.clone(), None).unwrap();
    move || {
        let all = logger.ring_buffer();
        let from = all.iter().position(|e| e.message == mark).unwrap();
        all[from..]
            .iter()
            .filter(|e| e.level == level)
            .map(|e| e.message.to_string_lossy())
            .collect()
    }
}

fn system_bases() -> Vec<String> {
    get_framework_schema_provider()
        .unwrap()
        .get_system_base_classes()
        .unwrap()
        .iter()
        .map(JsString::to_string_lossy)
        .collect()
}

// ─── bootSync re-syncs on content change ────────────────────────────────────

#[test]
fn stores_a_new_snapshot_when_the_api_changed_but_version_and_git_head_did_not() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline();

        let first = pipeline.clone().boot_sync().await.unwrap();
        assert_eq!(first.reports.len(), 1);
        assert_eq!(setup.class_names(), ["SystemBase"]);
        let first_sync_count = setup.sync_count();

        write(&setup.source(), CORE_TWO_BASES);

        let second = pipeline.boot_sync().await.unwrap();
        assert_eq!(second.reports.len(), 1);
        assert!(second.reports[0].drift_score > 0.0);
        assert_eq!(setup.class_names(), ["SystemBase", "NetworkSystemBase"]);
        assert_eq!(setup.sync_count(), first_sync_count + 1.0);
    });
}

#[test]
fn still_skips_an_identical_package_and_the_skip_line_names_what_it_compared() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline();
        pipeline.clone().boot_sync().await.unwrap();
        let sync_count = setup.sync_count();

        let debug = log_after(Level::Debug);
        let second = pipeline.boot_sync().await.unwrap();
        assert_eq!(second.reports.len(), 0);
        assert_eq!(setup.sync_count(), sync_count);

        let skip_line = debug()
            .into_iter()
            .find(|m| m.contains("Strada.Core") && m.contains("skipp"))
            .unwrap();
        // The line says what was measured.
        assert!(skip_line.to_lowercase().contains("content"), "{skip_line}");
        assert!(skip_line.contains("version 1.0.0"), "{skip_line}");
    });
}

// ─── Snapshot readers are invalidated ───────────────────────────────────────

#[test]
fn the_schema_provider_singleton_serves_the_newly_synced_base_classes() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline();
        pipeline.clone().boot_sync().await.unwrap();
        initialize_framework_schema_provider(Rc::clone(&setup.store), None);
        assert_eq!(system_bases(), ["SystemBase"]);

        write(&setup.source(), CORE_TWO_BASES);
        let result = pipeline.boot_sync().await.unwrap();
        assert!(result.reports[0].drift_score > 0.0);

        assert_eq!(system_bases(), ["SystemBase", "NetworkSystemBase"]);
    });
}

#[test]
fn notifies_registered_listeners_so_the_prompt_generator_can_drop_its_memo() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline();
        pipeline.clone().boot_sync().await.unwrap();
        let generator = Rc::new(FrameworkPromptGenerator::new(
            Rc::clone(&setup.store),
            None,
            None,
        ));
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let (into, dropping) = (Rc::clone(&seen), Rc::clone(&generator));
        let unsubscribe = pipeline.on_snapshot_stored(Rc::new(move |package| {
            into.borrow_mut().push(package.to_owned());
            dropping.invalidate_cache();
            Ok(())
        }));
        let section = || {
            generator
                .build_framework_knowledge_section()
                .unwrap()
                .unwrap()
                .to_string_lossy()
        };

        let before = section();
        assert!(before.contains("`SystemBase`"));
        assert!(!before.contains("NetworkSystemBase"));

        write(&setup.source(), CORE_TWO_BASES);
        pipeline.clone().boot_sync().await.unwrap();

        assert_eq!(*seen.borrow(), ["core"]);
        assert!(section().contains("`NetworkSystemBase`"));

        unsubscribe();
        write(&setup.source(), CORE_ONE_BASE);
        pipeline.boot_sync().await.unwrap();
        assert_eq!(*seen.borrow(), ["core"]);
    });
}
