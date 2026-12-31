//! The framework knowledge sync and the prompt generator wired from it (`bootstrap.ts`
//! 647-741 and 1642-1705).

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::FrameworkKnowledge;
use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_schema_provider::initialize_framework_schema_provider;
use sb_codeintel::intelligence::framework::framework_store::FrameworkKnowledgeStore;
use sb_codeintel::intelligence::framework::framework_sync_pipeline::{
    FrameworkSyncPipeline, WatchFactory,
};
use sb_codeintel::intelligence::framework::framework_types::FrameworkSyncConfig;
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_js::json::Value;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_rt::{start, yield_now};
use sb_sqlite::Db;

use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::framework_store_handoff::{FrameworkStoreHandoff, FrameworkSyncOutcome};
use crate::core::promise::resolved;

pub type Handoff = FrameworkStoreHandoff<Rc<FrameworkKnowledgeStore>>;

/// The lines boot collects for its report.
pub type StartupNotices = Rc<RefCell<Vec<String>>>;

/// What the sync has opened so far; shutdown reads it, so it is filled as the sync goes.
#[derive(Clone, Default)]
pub struct FrameworkSync {
    pub store: Rc<RefCell<Option<Rc<FrameworkKnowledgeStore>>>>,
    pub pipeline: Rc<RefCell<Option<FrameworkSyncPipeline>>>,
    pub handoff: Rc<Handoff>,
}

pub struct FrameworkSyncParams {
    pub config: Rc<Config>,
    pub strada_deps: StradaDepsStatus,
    pub db: Db,
    /// `resolveStradaHomeEntry("framework-cache")`.
    pub default_git_cache_dir: String,
    pub watch: Rc<dyn WatchFactory>,
    pub disposables: Rc<BootstrapDisposables>,
    pub logger: &'static Logger,
}

fn sync_config(config: &Config, default_git_cache_dir: String) -> FrameworkSyncConfig {
    let set = config.strada.framework_sync.clone().unwrap_or_default();
    FrameworkSyncConfig {
        boot_sync: set.boot_sync.unwrap_or(true),
        watch_enabled: set.watch_enabled.unwrap_or(false),
        watch_debounce_ms: set.watch_debounce_ms.unwrap_or(2000.0),
        git_fallback_enabled: set.git_fallback_enabled.unwrap_or(true),
        git_cache_dir: set.git_cache_dir.unwrap_or(default_git_cache_dir),
        git_cache_max_age_ms: set
            .git_cache_max_age_ms
            .unwrap_or(24.0 * 60.0 * 60.0 * 1000.0),
        max_drift_score: set.max_drift_score.unwrap_or(30.0),
    }
}

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

/// Starts the boot sync without waiting for it.
pub fn start_framework_sync(params: FrameworkSyncParams) -> FrameworkSync {
    let sync = FrameworkSync::default();
    let config = sync_config(&params.config, params.default_git_cache_dir.clone());
    if config.boot_sync {
        let kept = sync.clone();
        drop(start(async move {
            if let Err(reason) = run_sync(&params, config, &kept).await {
                let reason_meta = meta([("reason", Value::from(reason.as_str()))]);
                let _ = params
                    .logger
                    .warn("Framework knowledge sync failed", reason_meta);
                let store = kept.store.borrow().clone();
                kept.handoff.settle(FrameworkSyncOutcome {
                    store,
                    failure: Some(reason),
                });
            }
        }));
    }
    sync
}

async fn run_sync(
    params: &FrameworkSyncParams,
    config: FrameworkSyncConfig,
    sync: &FrameworkSync,
) -> Result<(), String> {
    // `await import("../intelligence/framework/index.js")`
    yield_now().await;
    let db_path = sb_js::path::join(&[&params.config.memory.db_path, "framework-knowledge.db"]);
    let store = Rc::new(
        FrameworkKnowledgeStore::new(params.db.clone(), &db_path).map_err(|e| e.to_string())?,
    );
    // Held before `initialize`, so a schema that fails still leaves a store to close.
    *sync.store.borrow_mut() = Some(store.clone());
    store.initialize().map_err(|e| e.to_string())?;
    let held = sync.store.clone();
    params.disposables.push(
        "frameworkStore",
        Box::new(move || {
            resolved(match held.borrow().as_ref() {
                Some(store) => store.close().map_err(|e| e.to_string()),
                None => Ok(()),
            })
        }),
    );

    let max_drift_score = config.max_drift_score;
    let watch_enabled = config.watch_enabled;
    let pipeline = FrameworkSyncPipeline::new(
        store.clone(),
        config,
        params.strada_deps.clone(),
        Some(params.config.unity_project_path.as_str()),
        params.watch.clone(),
    );
    *sync.pipeline.borrow_mut() = Some(pipeline);
    let held = sync.pipeline.clone();
    params.disposables.push(
        "frameworkSyncPipeline",
        Box::new(move || {
            start(async move {
                let pipeline = held.borrow().clone();
                if let Some(pipeline) = pipeline {
                    start(pipeline.stop()).await;
                }
                Ok(())
            })
        }),
    );
    let pipeline = sync.pipeline.borrow().clone();
    let Some(pipeline) = pipeline else {
        return Ok(());
    };
    let result = start(pipeline.clone().boot_sync())
        .await
        .map_err(|e| e.to_string())?;

    // Bound to this project's own sources: the store serves every project of the machine.
    initialize_framework_schema_provider(store.clone(), Some(pipeline.get_source_binding()));

    for report in &result.reports {
        if report.drift_score > max_drift_score {
            let report_meta = meta([
                ("driftScore", Value::Number(report.drift_score)),
                ("errors", Value::Number(report.errors.len() as f64)),
                ("version", report.current_version.clone()),
            ]);
            let _ = params.logger.warn(
                format!("Framework drift detected for {}", report.package_id),
                report_meta,
            );
        }
    }
    let packages: Vec<String> = result
        .reports
        .iter()
        .map(|r| {
            let version = match &r.current_version {
                Value::Null => "?".to_owned(),
                Value::Number(n) => sb_js::number::number_to_string(*n),
                Value::String(text) => text.to_string(),
                other => sb_js::json::stringify(other).unwrap_or_default(),
            };
            format!("{}:v{version}", r.package_id)
        })
        .collect();
    let packages = meta([("packages", Value::from(packages.join(", ").as_str()))]);
    let _ = params
        .logger
        .info("Framework Knowledge Layer synced", packages);

    // The prompt generator may or may not have asked yet; the handoff orders both cases.
    sync.handoff.settle(FrameworkSyncOutcome {
        store: Some(store),
        failure: None,
    });
    if watch_enabled {
        start(pipeline.start_watcher()).await;
    }
    Ok(())
}

pub type SetFrameworkKnowledge = Rc<dyn Fn(Rc<dyn FrameworkKnowledge>) -> Result<(), AppError>>;
pub type PromptGeneratorSlot = Rc<RefCell<Option<Rc<FrameworkPromptGenerator>>>>;

/// Gives the orchestrator its prompt generator once the sync has settled. The answered slot
/// is what the agent and delegation stages read the generator from.
pub fn wire_framework_prompt_generator(
    sync: &FrameworkSync,
    set: SetFrameworkKnowledge,
    startup_notices: StartupNotices,
    logger: &'static Logger,
) -> PromptGeneratorSlot {
    let slot = PromptGeneratorSlot::default();
    let kept = slot.clone();
    let pipeline = sync.pipeline.clone();
    sync.handoff.on_settled(move |outcome| {
        if let Some(failure) = &outcome.failure
            && !failure.is_empty()
        {
            startup_notices.borrow_mut().push(format!(
                "Framework knowledge sync failed: {failure}. Prompts carry the static Strada contracts \
                 plus whatever snapshot an earlier sync persisted — no fresh class inventory this session."
            ));
        }
        let Some(store) = outcome.store.clone() else {
            return;
        };
        let (kept, pipeline, set) = (kept.clone(), pipeline.clone(), set.clone());
        drop(start(async move {
            yield_now().await;
            let pipeline = pipeline.borrow().clone();
            let binding = pipeline.as_ref().map(FrameworkSyncPipeline::get_source_binding);
            let generator = Rc::new(FrameworkPromptGenerator::new(store, None, binding));
            *kept.borrow_mut() = Some(generator.clone());
            // A newer snapshot drops the memoised section.
            if let Some(pipeline) = &pipeline {
                let memo = Rc::downgrade(&generator);
                // The subscription lasts as long as the pipeline.
                let _unsubscribe = pipeline.on_snapshot_stored(Rc::new(move |_| {
                    if let Some(generator) = memo.upgrade() {
                        generator.invalidate_cache();
                    }
                    Ok(())
                }));
            }
            match set(generator) {
                Ok(()) => {
                    let _ = logger.debug("FrameworkPromptGenerator wired to orchestrator", None);
                }
                Err(error) => {
                    let reason = meta([("reason", Value::from(error.message.as_str()))]);
                    let _ =
                        logger.debug("FrameworkPromptGenerator wiring failed (non-fatal)", reason);
                }
            }
        }));
    });
    slot
}
