//! `intelligence/framework/framework-multi-project.test.ts`: two projects, one knowledge store.

#![allow(clippy::unwrap_used)]

mod framework_helpers;

use std::rc::Rc;
use std::sync::OnceLock;

use framework_helpers::*;
use sb_codeintel::intelligence::framework::framework_knowledge_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_schema_provider::FrameworkSchemaProvider;
use sb_codeintel::intelligence::framework::framework_sync_pipeline::*;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::json::Value;
use sb_log::{create_logger, get_logger};
use sb_replay::TempDir;
use sb_rt::Task;

/// Nothing here starts a watcher.
struct NoWatch;

impl WatchFactory for NoWatch {
    fn watch(&self, _: &[String], _: fn(&str) -> bool, _: bool, _: bool) -> Rc<dyn PackageWatcher> {
        struct Closed;
        impl PackageWatcher for Closed {
            fn on(&self, _: &str, _: Rc<dyn Fn(&str)>) {}
            fn close(&self) -> Task<()> {
                let done = Task::pending();
                done.settle(());
                done
            }
        }
        Rc::new(Closed)
    }
}

/// The logger of this binary; a test reads only the lines that name its own folder.
fn logging() {
    static MADE: OnceLock<()> = OnceLock::new();
    MADE.get_or_init(|| {
        let file =
            std::env::temp_dir().join(format!("sb-multi-project-{}.log", std::process::id()));
        create_logger("debug", &file.to_string_lossy()).unwrap();
    });
}

/// The messages logged at `level` that name `folder`.
fn logged(level: &str, folder: &str) -> Vec<String> {
    get_logger()
        .unwrap()
        .ring_buffer()
        .iter()
        .filter(|entry| entry.level.name() == level)
        .map(|entry| entry.message.to_string_lossy())
        .filter(|message| message.contains(folder))
        .collect()
}

const ONE_BASE: &str = "
namespace Strada.Core.ECS
{
    public abstract class SystemBase { public abstract void OnUpdate(); }
}
";

const TWO_BASES: &str = "
namespace Strada.Core.ECS
{
    public abstract class SystemBase { public abstract void OnUpdate(); }
    public abstract class NetworkSystemBase : SystemBase { public abstract void OnSync(); }
}
";

fn make_config() -> FrameworkSyncConfig {
    FrameworkSyncConfig {
        boot_sync: true,
        watch_enabled: false,
        watch_debounce_ms: 50.0,
        git_fallback_enabled: false,
        git_cache_dir: std::env::temp_dir()
            .join("unused-framework-cache")
            .to_string_lossy()
            .into_owned(),
        git_cache_max_age_ms: 0.0,
        max_drift_score: 30.0,
    }
}

fn fallback_config(cache_dir: &str) -> FrameworkSyncConfig {
    FrameworkSyncConfig {
        git_fallback_enabled: true,
        git_cache_dir: cache_dir.to_owned(),
        git_cache_max_age_ms: 10.0 * 60_000.0,
        ..make_config()
    }
}

fn make_deps(core_path: Option<&str>) -> StradaDepsStatus {
    StradaDepsStatus {
        core_installed: core_path.is_some(),
        core_path: core_path.map(js),
        ..StradaDepsStatus::default()
    }
}

/// A Strada.Core package tree with the given `SystemBase` source.
fn write_core_package(root: &str, source: &str) -> String {
    std::fs::create_dir_all(format!("{root}/Runtime")).unwrap();
    std::fs::write(
        format!("{root}/package.json"),
        r#"{"name":"com.strada.core","version":"1.0.0"}"#,
    )
    .unwrap();
    std::fs::write(format!("{root}/Runtime/SystemBase.cs"), source).unwrap();
    root.to_owned()
}

fn pipeline(
    store: &Rc<FrameworkKnowledgeStore>,
    config: FrameworkSyncConfig,
    core: Option<&str>,
    project_root: Option<&str>,
) -> FrameworkSyncPipeline {
    FrameworkSyncPipeline::new(
        Rc::clone(store),
        config,
        make_deps(core),
        project_root,
        Rc::new(NoWatch),
    )
}

async fn boot(p: &FrameworkSyncPipeline) -> FrameworkSyncResult {
    p.clone().boot_sync().await.unwrap()
}

fn synced(result: &FrameworkSyncResult) -> Vec<&str> {
    result
        .reports
        .iter()
        .map(|r| r.package_id.as_str())
        .collect()
}

fn provider(
    store: &Rc<FrameworkKnowledgeStore>,
    binding: Option<FrameworkSourceBinding>,
) -> FrameworkSchemaProvider {
    FrameworkSchemaProvider::new(Rc::clone(store), binding)
}

fn bases(provider: &FrameworkSchemaProvider) -> Vec<sb_js::JsString> {
    provider.get_system_base_classes().unwrap()
}

fn section(
    store: &Rc<FrameworkKnowledgeStore>,
    binding: Option<FrameworkSourceBinding>,
) -> Option<String> {
    FrameworkPromptGenerator::new(Rc::clone(store), None, binding)
        .build_framework_knowledge_section()
        .unwrap()
        .map(|s| s.to_string_lossy())
}

fn section_of(store: &Rc<FrameworkKnowledgeStore>, p: &FrameworkSyncPipeline) -> String {
    section(store, Some(p.get_source_binding())).unwrap()
}

fn class_names(snapshot: &FrameworkApiSnapshot) -> Vec<sb_js::JsString> {
    snapshot.classes.iter().map(|c| c.name.clone()).collect()
}

fn live_path(store: &FrameworkKnowledgeStore) -> Option<String> {
    store.get_live_source_path("core").unwrap()
}

// ─── Two projects share one knowledge store ─────────────────────────────────

struct TwoProjects {
    project_a: String,
    project_b: String,
    store: Rc<FrameworkKnowledgeStore>,
    tmp: TempDir,
}

/// Runs a case with two projects and ONE store: the store is per machine, not per project.
fn two_projects(case: impl AsyncFnOnce(TwoProjects) + 'static) {
    logging();
    sb_rt::run(async move {
        let tmp = TempDir::new().unwrap();
        let project_a =
            write_core_package(&under(&tmp, "project-a/Packages/Strada.Core"), ONE_BASE);
        let project_b =
            write_core_package(&under(&tmp, "project-b/Packages/Strada.Core"), TWO_BASES);
        let db = under(&tmp, "framework-knowledge.db");
        let store = Rc::new(open_store(&db));
        case(TwoProjects {
            project_a,
            project_b,
            store,
            tmp,
        })
        .await;
    })
    .unwrap();
}

#[test]
fn each_project_s_readers_keep_its_own_api_across_alternating_syncs_and_an_unchanged_restart() {
    two_projects(async |t| {
        let pipe_a = pipeline(&t.store, make_config(), Some(&t.project_a), None);
        let pipe_b = pipeline(&t.store, make_config(), Some(&t.project_b), None);

        boot(&pipe_a).await;
        boot(&pipe_b).await;

        // Project A restarts. Its source is unchanged, so its per-source sync is skipped.
        let restart_a = boot(&pipe_a).await;
        assert_eq!(restart_a.reports.len(), 0);

        let provider_a = provider(&t.store, Some(pipe_a.get_source_binding()));
        let provider_b = provider(&t.store, Some(pipe_b.get_source_binding()));
        assert_eq!(bases(&provider_a), strings(&["SystemBase"]));
        assert_eq!(
            bases(&provider_b),
            strings(&["SystemBase", "NetworkSystemBase"])
        );

        let section_a = section_of(&t.store, &pipe_a);
        assert!(section_a.contains("`SystemBase`"));
        assert!(!section_a.contains("NetworkSystemBase"));
        // A's own tree is installed here, so its section is still "live".
        assert!(section_a.contains("(live —"));

        assert!(section_of(&t.store, &pipe_b).contains("`NetworkSystemBase`"));
    });
}

#[test]
fn a_reader_bound_to_this_project_ignores_the_other_project_s_newer_sync() {
    two_projects(async |t| {
        let pipe_a = pipeline(&t.store, make_config(), Some(&t.project_a), None);
        boot(&pipe_a).await;
        let provider_a = provider(&t.store, Some(pipe_a.get_source_binding()));
        assert_eq!(bases(&provider_a), strings(&["SystemBase"]));

        // B syncs later: the newest snapshot, and the live pointer now names B's tree.
        boot(&pipeline(&t.store, make_config(), Some(&t.project_b), None)).await;
        assert_eq!(live_path(&t.store), Some(t.project_b.clone()));

        provider_a.invalidate_cache();
        assert_eq!(bases(&provider_a), strings(&["SystemBase"]));
    });
}

#[test]
fn guard_a_reader_with_no_binding_still_serves_the_live_snapshot_as_before() {
    two_projects(async |t| {
        boot(&pipeline(&t.store, make_config(), Some(&t.project_a), None)).await;
        let unbound = provider(&t.store, None);
        assert_eq!(bases(&unbound), strings(&["SystemBase"]));
        assert!(section(&t.store, None).unwrap().contains("`SystemBase`"));
    });
}

#[test]
fn guard_a_package_this_project_has_no_source_for_is_still_served_from_a_clone_labelled_as_one() {
    two_projects(async |t| {
        let pipe_a = pipeline(&t.store, make_config(), Some(&t.project_a), None);
        boot(&pipe_a).await;
        // Knowledge about Strada.Modules exists only as a cached clone.
        let modules = FrameworkApiSnapshot {
            package_id: "modules".to_owned(),
            package_name: js("Strada.Modules"),
            version: Value::from("2.0.0"),
            git_hash: Value::Null,
            namespaces: strings(&["Strada.Modules.Inventory"]),
            base_classes: vec![],
            attributes: vec![],
            interfaces: vec![],
            enums: vec![],
            classes: vec![ClassInfo {
                name: js("InventoryModule"),
                namespace: js("Strada.Modules.Inventory"),
                base_types: vec![],
                is_abstract: false,
            }],
            structs: vec![],
            exported_functions: vec![],
            tools: vec![],
            resources: vec![],
            prompts: vec![],
            extracted_at: sb_rt::date_now(),
            source_path: under(&t.tmp, "cache/modules"),
            source_origin: "cached".to_owned(),
            source_language: "csharp".to_owned(),
            file_count: 3.0,
        };
        t.store.store_snapshot(&modules, None).unwrap();

        let section = section_of(&t.store, &pipe_a);
        assert!(section.contains("`InventoryModule`"));
        assert!(section.contains("from a cached clone, not installed here"));
    });
}

#[test]
fn one_project_s_source_vanishing_takes_only_its_own_knowledge_and_hands_the_live_pointer_over() {
    two_projects(async |t| {
        let pipe_a = pipeline(&t.store, make_config(), Some(&t.project_a), None);
        let pipe_b = pipeline(&t.store, make_config(), Some(&t.project_b), None);
        boot(&pipe_b).await;
        boot(&pipe_a).await;
        // A synced last, so the package-wide live pointer names A's tree.
        assert_eq!(live_path(&t.store), Some(t.project_a.clone()));

        std::fs::remove_dir_all(&t.project_a).unwrap();
        let gone = pipe_a
            .clone()
            .sync_package("core".to_owned())
            .await
            .unwrap();
        assert_eq!(gone, None);

        // A's knowledge and bookkeeping are gone…
        let latest = |path: &str| t.store.get_latest_snapshot("core", Some(path)).unwrap();
        assert_eq!(latest(&t.project_a), None);
        assert_eq!(
            t.store.get_source_metadata("core", &t.project_a).unwrap(),
            None
        );
        // …B keeps its own, and the installation pointer is handed to it.
        assert_eq!(
            class_names(&latest(&t.project_b).unwrap()),
            strings(&["SystemBase", "NetworkSystemBase"])
        );
        assert_eq!(live_path(&t.store), Some(t.project_b.clone()));
        assert_eq!(
            bases(&provider(&t.store, Some(pipe_b.get_source_binding()))),
            strings(&["SystemBase", "NetworkSystemBase"])
        );
    });
}

#[test]
fn guard_a_project_whose_core_is_not_installed_gets_no_other_project_s_installation() {
    two_projects(async |t| {
        boot(&pipeline(&t.store, make_config(), Some(&t.project_b), None)).await;
        // This project resolved no Core path at all.
        let orphan = pipeline(&t.store, make_config(), None, None);
        let provider = provider(&t.store, Some(orphan.get_source_binding()));
        // Falls back to the static contracts rather than B's tree.
        assert!(!bases(&provider).contains(&js("NetworkSystemBase")));
    });
}

// ─── Origin reconciliation is independent of the API fingerprint ────────────

struct OneStore {
    store: Rc<FrameworkKnowledgeStore>,
    db: String,
    tmp: TempDir,
}

fn one_store(case: impl AsyncFnOnce(OneStore) + 'static) {
    logging();
    sb_rt::run(async move {
        let tmp = TempDir::new().unwrap();
        let db = under(&tmp, "framework-knowledge.db");
        let store = Rc::new(open_store(&db));
        case(OneStore { store, db, tmp }).await;
    })
    .unwrap();
}

fn project_view(
    store: &FrameworkKnowledgeStore,
    p: &FrameworkSyncPipeline,
) -> FrameworkApiSnapshot {
    store
        .get_project_snapshot("core", &p.get_source_binding())
        .unwrap()
        .unwrap()
}

#[test]
fn promotes_a_cached_source_to_the_installation_when_the_project_now_resolves_it_with_no_content_change()
 {
    one_store(async |t| {
        let core_path = write_core_package(&under(&t.tmp, "Strada.Core"), ONE_BASE);
        let p = pipeline(&t.store, make_config(), Some(&core_path), None);
        boot(&p).await;

        // Rewrite history: this tree was only ever a cached clone.
        raw_exec(
            &t.db,
            "
      UPDATE framework_snapshots SET source_origin = 'cached' WHERE package_id = 'core';
      UPDATE framework_source_metadata SET source_origin = 'cached' WHERE package_id = 'core';
      UPDATE framework_project_source SET source_origin = 'cached' WHERE package_id = 'core';
      DELETE FROM framework_live_source WHERE package_id = 'core';
    ",
        );
        assert_eq!(live_snapshot(&t.store, &t.db, "core"), None);
        let sync_count = t.store.get_metadata("core").unwrap().unwrap().sync_count;

        let second = boot(&p).await;

        // Still skipped, and nothing was re-stored…
        assert_eq!(second.reports.len(), 0);
        assert_eq!(
            t.store.get_metadata("core").unwrap().unwrap().sync_count,
            sync_count
        );
        // …but the origin/installation binding is corrected anyway.
        let project = p.get_source_binding().project_id;
        assert_eq!(project_view(&t.store, &p).source_origin, "local");
        assert_eq!(
            project_live_source_path(&t.db, &project, "core"),
            Some(core_path.clone())
        );
        assert_eq!(live_path(&t.store), Some(core_path.clone()));
        let mut lines = logged("info", &core_path);
        lines.extend(logged("debug", &core_path));
        let line = lines.iter().find(|m| m.contains("origin")).unwrap();
        assert!(line.contains("local"));
    });
}

#[test]
fn corrects_a_legacy_row_wrongly_stamped_local_back_to_the_cache_it_really_is() {
    one_store(async |t| {
        let cache_root = under(&t.tmp, "cache");
        let cached_core = write_core_package(&sb_js::path::join(&[&cache_root, "core"]), ONE_BASE);
        // Fresh cache dirs for the other packages too: the fallback reuses them.
        write_core_package(&sb_js::path::join(&[&cache_root, "modules"]), ONE_BASE);
        write_core_package(&sb_js::path::join(&[&cache_root, "mcp"]), ONE_BASE);
        let p = pipeline(&t.store, fallback_config(&cache_root), None, None);
        boot(&p).await;
        let latest = t
            .store
            .get_latest_snapshot("core", Some(&cached_core))
            .unwrap();
        assert_eq!(latest.unwrap().source_origin, "cached");
        assert_eq!(live_path(&t.store), None);

        // What the per-source upgrade backfill does with a legacy database.
        raw_exec(
            &t.db,
            &format!(
                "
      UPDATE framework_snapshots SET source_origin = 'local' WHERE package_id = 'core';
      UPDATE framework_source_metadata SET source_origin = 'local' WHERE package_id = 'core';
      UPDATE framework_project_source SET source_origin = 'local' WHERE package_id = 'core';
      INSERT OR REPLACE INTO framework_live_source (package_id, source_path, updated_at)
        VALUES ('core', '{cached_core}', 1);
    "
            ),
        );
        assert!(live_snapshot(&t.store, &t.db, "core").is_some());

        let second = boot(&p).await;

        // Core's content is unchanged, so nothing is re-extracted for it…
        assert!(!synced(&second).contains(&"core"));
        // …yet the origin claim is corrected.
        let project = p.get_source_binding().project_id;
        assert_eq!(project_view(&t.store, &p).source_origin, "cached");
        assert_eq!(project_live_source_path(&t.db, &project, "core"), None);
        assert_eq!(live_path(&t.store), None);
        assert_eq!(live_snapshot(&t.store, &t.db, "core"), None);
        // …and no prompt claims the framework is installed here.
        let section = section_of(&t.store, &p);
        assert!(section.contains("from a cached clone, not installed here"));
        assert!(!section.contains("This project has Strada installed"));
    });
}

#[test]
fn guard_an_unchanged_source_whose_origin_is_already_right_is_left_alone_and_still_skipped() {
    one_store(async |t| {
        let core_path = write_core_package(&under(&t.tmp, "Strada.Core"), ONE_BASE);
        let p = pipeline(&t.store, make_config(), Some(&core_path), None);
        boot(&p).await;
        let before = t
            .store
            .get_source_metadata("core", &core_path)
            .unwrap()
            .unwrap();

        let second = boot(&p).await;

        assert_eq!(second.reports.len(), 0);
        let after = t.store.get_source_metadata("core", &core_path).unwrap();
        assert_eq!(after, Some(before));
        assert_eq!(live_path(&t.store), Some(core_path.clone()));
        let about_origin: Vec<String> = logged("info", &core_path)
            .into_iter()
            .filter(|m| m.contains("origin"))
            .collect();
        assert_eq!(about_origin, Vec::<String>::new());
    });
}

// ─── One physical source, two projects, opposite installation status ────────

struct Shared {
    cache_dir: String,
    core: String,
    project_a_root: String,
    project_b_root: String,
    store: Rc<FrameworkKnowledgeStore>,
    db: String,
    _tmp: TempDir,
}

impl Shared {
    /// A installs the shared directory as its own Strada.Core.
    fn installing_project(&self) -> FrameworkSyncPipeline {
        pipeline(
            &self.store,
            make_config(),
            Some(&self.core),
            Some(&self.project_a_root),
        )
    }

    /// B has no Core of its own and falls back to the same shared directory.
    fn fallback_project(&self) -> FrameworkSyncPipeline {
        pipeline(
            &self.store,
            fallback_config(&self.cache_dir),
            None,
            Some(&self.project_b_root),
        )
    }

    fn core_header(&self, p: &FrameworkSyncPipeline) -> String {
        section(&self.store, Some(p.get_source_binding()))
            .unwrap_or_default()
            .split('\n')
            .find(|l| l.starts_with("## Strada.Core"))
            .unwrap_or("(no Strada.Core section)")
            .to_owned()
    }
}

fn shared(case: impl AsyncFnOnce(Shared) + 'static) {
    logging();
    sb_rt::run(async move {
        let tmp = TempDir::new().unwrap();
        // The shared framework cache: one physical directory.
        let cache_dir = under(&tmp, "framework-cache");
        let core = write_core_package(&sb_js::path::join(&[&cache_dir, "core"]), ONE_BASE);
        // The other packages too, so the git fallback never reaches for the network.
        write_core_package(&sb_js::path::join(&[&cache_dir, "modules"]), ONE_BASE);
        write_core_package(&sb_js::path::join(&[&cache_dir, "mcp"]), ONE_BASE);
        let project_a_root = under(&tmp, "project-a");
        let project_b_root = under(&tmp, "project-b");
        std::fs::create_dir_all(&project_a_root).unwrap();
        std::fs::create_dir_all(&project_b_root).unwrap();
        let db = under(&tmp, "framework-knowledge.db");
        let store = Rc::new(open_store(&db));
        case(Shared {
            cache_dir,
            core,
            project_a_root,
            project_b_root,
            store,
            db,
            _tmp: tmp,
        })
        .await;
    })
    .unwrap();
}

#[test]
fn the_installing_project_still_reads_its_framework_as_installed_after_the_fallback_project_syncs_the_same_directory()
 {
    shared(async |t| {
        let installing = t.installing_project();
        let fallback = t.fallback_project();

        boot(&installing).await;
        assert!(t.core_header(&installing).contains("(live —"));

        // B uses the very same directory as fallback knowledge; nothing is re-extracted…
        let b_sync = boot(&fallback).await;
        assert!(!synced(&b_sync).contains(&"core"));

        // …and A's installation is still A's installation.
        assert!(t.core_header(&installing).contains("(live —"));
        assert!(t.core_header(&fallback).contains("not installed here"));
    });
}

#[test]
fn guard_one_project_alone_installing_that_directory_reads_it_as_its_installation() {
    shared(async |t| {
        let installing = t.installing_project();
        boot(&installing).await;

        assert!(t.core_header(&installing).contains("(live —"));
        let project = installing.get_source_binding().project_id;
        assert_eq!(
            project_live_source_path(&t.db, &project, "core"),
            Some(t.core.clone())
        );
        // Restarting with nothing changed must not lose the installation.
        boot(&installing).await;
        assert!(t.core_header(&installing).contains("(live —"));
    });
}

#[test]
fn guard_one_project_alone_only_falling_back_to_that_directory_never_reads_it_as_installed() {
    shared(async |t| {
        let fallback = t.fallback_project();
        boot(&fallback).await;

        let header = t.core_header(&fallback);
        assert!(header.contains("not installed here"));
        assert!(!header.contains("(live —"));
        let project = fallback.get_source_binding().project_id;
        assert_eq!(project_live_source_path(&t.db, &project, "core"), None);
        let section = section_of(&t.store, &fallback);
        assert!(!section.contains("This project has Strada installed"));
    });
}

#[test]
fn each_project_s_own_binding_is_recorded_and_neither_reads_the_other_s() {
    shared(async |t| {
        let installing = t.installing_project();
        let fallback = t.fallback_project();
        boot(&installing).await;
        boot(&fallback).await;

        let a = installing.get_source_binding().project_id;
        let b = fallback.get_source_binding().project_id;
        let origin = |p: &str| {
            t.store
                .get_project_source_origin(p, "core", &t.core)
                .unwrap()
        };
        assert_eq!(origin(&a).as_deref(), Some("local"));
        assert_eq!(origin(&b).as_deref(), Some("cached"));
        assert_eq!(
            project_live_source_path(&t.db, &a, "core"),
            Some(t.core.clone())
        );
        assert_eq!(project_live_source_path(&t.db, &b, "core"), None);
        // The shared knowledge itself is still shared.
        let stored = t
            .store
            .get_latest_snapshot("core", Some(&t.core))
            .unwrap()
            .unwrap();
        assert_eq!(class_names(&stored), strings(&["SystemBase"]));
    });
}

#[test]
fn the_fallback_project_does_not_inherit_the_installing_project_s_installed_here_in_the_reverse_order()
 {
    shared(async |t| {
        let fallback = t.fallback_project();
        let installing = t.installing_project();

        boot(&fallback).await;
        assert!(t.core_header(&fallback).contains("not installed here"));

        let a_sync = boot(&installing).await;
        assert!(!synced(&a_sync).contains(&"core"));

        assert!(t.core_header(&fallback).contains("not installed here"));
        assert!(t.core_header(&installing).contains("(live —"));
    });
}
