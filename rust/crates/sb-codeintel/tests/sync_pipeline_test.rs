//! Port of `intelligence/framework/framework-sync-pipeline.test.ts`. A fake watcher stands
//! for chokidar; what the original learns from a spy on `syncPackage` is read from the
//! listeners and the store.

#![allow(clippy::unwrap_used)]

mod fw_support;

use std::cell::{Cell, RefCell};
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
use sb_rt::{Task, sleep};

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

// ─── The fake watcher ───────────────────────────────────────────────────────

type Handlers = Vec<(String, Rc<dyn Fn(&str)>)>;

struct FakeWatch {
    paths: Vec<String>,
    ignored: fn(&str) -> bool,
    handlers: RefCell<Handlers>,
}

impl FakeWatch {
    fn count(&self, event: &str) -> usize {
        self.handlers
            .borrow()
            .iter()
            .filter(|(name, _)| name == event)
            .count()
    }

    fn emit(&self, event: &str, path: &str) {
        let handlers: Vec<_> = self
            .handlers
            .borrow()
            .iter()
            .filter(|(name, _)| name == event)
            .map(|(_, handler)| Rc::clone(handler))
            .collect();
        for handler in handlers {
            handler(path);
        }
    }
}

impl PackageWatcher for FakeWatch {
    fn on(&self, event: &str, listener: Rc<dyn Fn(&str)>) {
        self.handlers
            .borrow_mut()
            .push((event.to_owned(), listener));
    }

    fn close(&self) -> Task<()> {
        let done = Task::pending();
        done.settle(());
        done
    }
}

#[derive(Default)]
struct FakeChokidar(RefCell<Vec<Rc<FakeWatch>>>);

impl FakeChokidar {
    fn first(&self) -> Rc<FakeWatch> {
        Rc::clone(&self.0.borrow()[0])
    }
}

impl WatchFactory for FakeChokidar {
    fn watch(
        &self,
        paths: &[String],
        ignored: fn(&str) -> bool,
        _: bool,
        _: bool,
    ) -> Rc<dyn PackageWatcher> {
        let watch = Rc::new(FakeWatch {
            paths: paths.to_vec(),
            ignored,
            handlers: RefCell::default(),
        });
        self.0.borrow_mut().push(Rc::clone(&watch));
        watch
    }
}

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
    watch: Rc<FakeChokidar>,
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
            watch: Rc::default(),
        }
    }

    fn source(&self) -> String {
        sb_js::path::join(&[&self.core, "Runtime/SystemBase.cs"])
    }

    fn pipeline(&self, watch_enabled: bool) -> FrameworkSyncPipeline {
        let config = FrameworkSyncConfig {
            boot_sync: true,
            watch_enabled,
            watch_debounce_ms: 50.0,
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
        let watch: Rc<dyn WatchFactory> = Rc::<FakeChokidar>::clone(&self.watch);
        FrameworkSyncPipeline::new(Rc::clone(&self.store), config, deps, Some(&self.tmp), watch)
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

/// The packages the listeners of a pipeline heard of.
fn heard(pipeline: &FrameworkSyncPipeline) -> Rc<RefCell<Vec<String>>> {
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let into = Rc::clone(&seen);
    let _keep = pipeline.on_snapshot_stored(Rc::new(move |package| {
        into.borrow_mut().push(package.to_owned());
        Ok(())
    }));
    seen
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
        let pipeline = setup.pipeline(false);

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
        let pipeline = setup.pipeline(false);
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
        let pipeline = setup.pipeline(false);
        pipeline.clone().boot_sync().await.unwrap();
        initialize_framework_schema_provider(Rc::clone(&setup.store), None);
        assert_eq!(system_bases(), ["SystemBase"]);

        write(&setup.source(), CORE_TWO_BASES);
        let report = pipeline.sync_package("core".to_owned()).await.unwrap();
        assert!(report.map_or(0.0, |r| r.drift_score) > 0.0);

        assert_eq!(system_bases(), ["SystemBase", "NetworkSystemBase"]);
    });
}

#[test]
fn notifies_registered_listeners_so_the_prompt_generator_can_drop_its_memo() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline(false);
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
        pipeline
            .clone()
            .sync_package("core".to_owned())
            .await
            .unwrap();

        assert_eq!(*seen.borrow(), ["core"]);
        assert!(section().contains("`NetworkSystemBase`"));

        unsubscribe();
        write(&setup.source(), CORE_ONE_BASE);
        pipeline.sync_package("core".to_owned()).await.unwrap();
        assert_eq!(*seen.borrow(), ["core"]);
    });
}

// ─── The watcher ────────────────────────────────────────────────────────────

#[test]
fn hands_chokidar_a_function_matcher_that_ignores_node_modules_git_bin_obj_and_keeps_runtime_cs() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline(true);
        pipeline.clone().start_watcher().await;

        assert_eq!(setup.watch.0.borrow().len(), 1);
        let watch = setup.watch.first();
        assert_eq!(watch.paths, std::slice::from_ref(&setup.core));
        let is_ignored = |under: &str| (watch.ignored)(&format!("{}/{under}", setup.core));

        // The folder itself, so that the watcher never goes into it.
        assert!(is_ignored("node_modules"));
        assert!(is_ignored("node_modules/chalk/index.js"));
        assert!(is_ignored(".git"));
        assert!(is_ignored(".git/index.lock"));
        assert!(is_ignored("bin/Debug/Strada.Core.dll"));
        assert!(is_ignored("obj/project.assets.json"));

        assert!(!is_ignored("Runtime/SystemBase.cs"));
        assert!(!is_ignored("Runtime"));
        // "bin"/"obj" are whole path segments, not name prefixes.
        assert!(!is_ignored("Runtime/Binding/ObjectPool.cs"));
        assert!(!is_ignored("Runtime/bin.cs"));
        pipeline.stop().await;
    });
}

#[test]
fn syncs_an_edit_that_arrived_during_an_in_flight_flush_on_the_next_flush() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline(true);
        let file = setup.source();
        pipeline.clone().start_watcher().await;
        let watcher = setup.watch.first();

        // The first flush finds the folder gone, so it stores nothing; its listeners run
        // while it is in flight, and the edit lands from there.
        std::fs::remove_dir_all(&setup.core).unwrap();
        let synced: Rc<RefCell<Vec<String>>> = Rc::default();
        let into = Rc::clone(&synced);
        let (core, edited, emitter) = (setup.core.clone(), file.clone(), Rc::clone(&watcher));
        let store = Rc::clone(&setup.store);
        let parked = Rc::new(Cell::new(false));
        let was_parked = Rc::clone(&parked);
        let _keep = pipeline.on_snapshot_stored(Rc::new(move |package| {
            into.borrow_mut().push(package.to_owned());
            if into.borrow().len() == 1 {
                was_parked.set(store.get_metadata("core").unwrap().is_none());
                write_core(&core, CORE_TWO_BASES);
                emitter.emit("change", &edited);
            }
            Ok(())
        }));

        watcher.emit("change", &file);
        sleep(400.0).await;
        pipeline.stop().await;

        // The mid-flush edit produced a second flush...
        assert!(parked.get());
        assert_eq!(*synced.borrow(), ["core", "core"]);
        // ...and that flush extracted the edited API into the store.
        assert_eq!(setup.sync_count(), 1.0);
        assert_eq!(setup.class_names(), ["SystemBase", "NetworkSystemBase"]);
    });
}

#[test]
fn subscribes_the_same_handler_to_change_add_and_unlink_audit_u3() {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline(true);
        pipeline.clone().start_watcher().await;

        let watch = setup.watch.first();
        for event in ["change", "add", "unlink"] {
            assert_eq!(watch.count(event), 1, "{event}");
        }
        {
            let handlers = watch.handlers.borrow();
            assert!(Rc::ptr_eq(&handlers[0].1, &handlers[1].1));
            assert!(Rc::ptr_eq(&handlers[0].1, &handlers[2].1));
        }
        pipeline.stop().await;
    });
}

#[test]
fn an_added_runtime_file_and_an_unlinked_one_each_re_extract_the_package_audit_u3_real_sync_package()
 {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline(true);
        pipeline.clone().boot_sync().await.unwrap();
        assert_eq!(setup.class_names(), ["SystemBase"]);
        pipeline.clone().start_watcher().await;

        // The watcher's own handler marks the package; the flush is driven here.
        let added = sb_js::path::join(&[&setup.core, "Runtime/RenderSystemBase.cs"]);
        write(
            &added,
            "
namespace Strada.Core.ECS
{
    public abstract class RenderSystemBase : SystemBase { public abstract void OnRender(); }
}
",
        );
        setup.watch.first().emit("add", &added);
        pipeline.clone().flush_pending_sync().await;
        assert!(setup.class_names().contains(&"RenderSystemBase".to_owned()));

        std::fs::remove_file(&added).unwrap();
        setup.watch.first().emit("unlink", &added);
        pipeline.clone().flush_pending_sync().await;
        assert_eq!(setup.class_names(), ["SystemBase"]);
        pipeline.stop().await;
    });
}

#[test]
fn a_package_whose_directory_is_gone_stops_being_served_snapshot_dropped_readers_invalidated_logged()
 {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline(true);
        pipeline.clone().boot_sync().await.unwrap();
        initialize_framework_schema_provider(Rc::clone(&setup.store), None);
        assert_eq!(system_bases(), ["SystemBase"]);
        let notified = heard(&pipeline);
        pipeline.clone().start_watcher().await;
        let warned = log_after(Level::Warn);

        std::fs::remove_dir_all(&setup.core).unwrap();
        setup.watch.first().emit("unlink", &setup.source());
        sleep(400.0).await;
        pipeline.clone().flush_pending_sync().await;
        pipeline.stop().await;

        assert!(
            setup
                .store
                .get_latest_snapshot("core", None)
                .unwrap()
                .is_none()
        );
        assert!(setup.store.get_metadata("core").unwrap().is_none());
        // The provider falls back to the static reference, not the stale snapshot.
        let reference = sb_values::agents::context::strada_api_reference::strada_api().unwrap();
        let systems = reference
            .get("baseClasses")
            .and_then(|b| b.get("systems"))
            .unwrap();
        let sb_js::json::Value::Array(systems) = systems else {
            panic!("no systems");
        };
        let systems: Vec<String> = systems
            .iter()
            .map(|s| s.as_str().unwrap().to_string_lossy())
            .collect();
        assert_eq!(system_bases(), systems);
        assert_eq!(*notified.borrow(), ["core"]);
        let line = warned()
            .into_iter()
            .find(|m| m.contains("is gone from"))
            .unwrap();
        assert!(line.contains("1 stored snapshot(s) dropped"), "{line}");
        assert!(line.contains(&setup.core), "{line}");
    });
}

#[test]
fn guard_a_package_that_comes_back_after_being_dropped_is_extracted_and_stored_again_not_skipped_as_identical()
 {
    let _alone = alone();
    run(async {
        let setup = Setup::new();
        let pipeline = setup.pipeline(false);
        pipeline.clone().boot_sync().await.unwrap();
        std::fs::remove_dir_all(&setup.core).unwrap();
        let gone = pipeline.clone().sync_package("core".to_owned()).await;
        assert!(gone.unwrap().is_none());
        assert!(
            setup
                .store
                .get_latest_snapshot("core", None)
                .unwrap()
                .is_none()
        );
        write_core(&setup.core, CORE_ONE_BASE);
        let back = pipeline.boot_sync().await.unwrap();
        assert_eq!(back.reports.len(), 1);
        assert_eq!(setup.class_names(), ["SystemBase"]);
    });
}

/// Events for paths outside every package sync nothing.
fn nothing_is_synced_for(events: &'static [(&'static str, &'static str)]) {
    let _alone = alone();
    run(async move {
        let setup = Setup::new();
        let pipeline = setup.pipeline(true);
        let synced = heard(&pipeline);
        pipeline.clone().start_watcher().await;

        for (event, file) in events {
            let path = sb_js::path::join(&[&setup.tmp, "Elsewhere", file]);
            setup.watch.first().emit(event, &path);
        }
        sleep(200.0).await;
        pipeline.stop().await;

        assert!(synced.borrow().is_empty());
        assert!(setup.store.get_metadata("core").unwrap().is_none());
    });
}

#[test]
fn guard_an_add_or_unlink_outside_every_package_schedules_nothing_audit_u3() {
    nothing_is_synced_for(&[("add", "Other.cs"), ("unlink", "Gone.cs")]);
}

#[test]
fn does_not_re_sync_a_package_no_event_touched() {
    nothing_is_synced_for(&[("change", "Other.cs")]);
}
