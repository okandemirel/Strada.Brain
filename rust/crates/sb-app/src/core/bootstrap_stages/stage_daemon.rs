//! `bootstrap-stages/stage-daemon.ts`: the heartbeat file's triggers and the heartbeat loop.

use std::collections::HashSet;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::{
    FileWatchTriggerDef, HeartbeatTriggerDef, ITrigger, TriggerMetadata, TriggerType,
};
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::heartbeat_loop::{HeartbeatLoop, HeartbeatParts, IdentityActivity};
use sb_daemon::daemon::heartbeat_parser::{TimeConfig, parse_heartbeat_file};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::checklist_trigger::ChecklistTrigger;
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
use sb_daemon::daemon::triggers::file_watch_trigger::{FileWatchBackend, FileWatchTrigger};
use sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger;
use sb_js::json::{Object, Value};
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_log::runtime_paths::{Env, RuntimePathOptions, resolve_runtime_paths};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::common::path_containment::{PathRules, is_at_or_inside};
use sb_tasks::tasks::background_executor::BackgroundExecutor;
use sb_tasks::tasks::command_handler::CommandHandler;
use sb_tasks::tasks::heartbeat_loop_ref::{AutonomousOverride, DaemonStatus, HeartbeatLoopRef};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_toolset::core::tool_registry::ToolRegistry;

use crate::core::bootstrap_stages::bootstrap_stages_types::{
    DaemonHeartbeatStageDeps, DaemonHeartbeatStageResult, DaemonTriggerStageDeps,
    DaemonTriggerStageResult, HeartbeatLoopParts, SharedIdentity,
};
use crate::core::budget_storage::{BudgetBus, BudgetDaemonStorage};

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

fn cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn resolve(parts: &[&str]) -> String {
    if cfg!(windows) {
        sb_js::path::win32::resolve(parts, cwd)
    } else {
        sb_js::path::resolve(parts, cwd)
    }
}

fn at_or_inside(root: &str, candidate: &str) -> bool {
    #[cfg(windows)]
    let rules: &dyn PathRules = &sb_rt::common::path_containment::Win32;
    #[cfg(not(windows))]
    let rules: &dyn PathRules = &sb_rt::common::path_containment::Posix;
    is_at_or_inside(root, candidate, rules)
}

type ToolLookup = Box<dyn Fn(&str) -> Option<bool>>;

pub struct DaemonTriggersParams<'a> {
    pub config: &'a Config,
    pub logger: &'static Logger,
    pub trigger_registry: Rc<TriggerRegistry>,
    pub project_root: Option<String>,
    /// Watches the directories of the file-watch triggers.
    pub file_watch: Rc<dyn FileWatchBackend>,
    // What `resolveRuntimePaths` reads of the process.
    pub env: &'a Env,
    pub module_dir: &'a str,
}

pub fn load_daemon_triggers_stage(
    params: DaemonTriggersParams<'_>,
    deps: &DaemonTriggerStageDeps,
) -> Result<DaemonTriggerStageResult, AppError> {
    let daemon = &params.config.daemon;
    let logger = params.logger;
    let project_root = resolve(&[&params.project_root.clone().unwrap_or_else(|| {
        resolve_runtime_paths(&RuntimePathOptions {
            module_dir: Some(params.module_dir.to_owned()),
            env: Some(params.env.clone()),
            ..RuntimePathOptions::default()
        })
        .config_root
    })]);
    let heartbeat_path = resolve(&[&project_root, &daemon.heartbeat.heartbeat_file]);
    // Not a string-prefix test: the root arrives as configured.
    if !at_or_inside(&project_root, &heartbeat_path) {
        let mut error = AppError::new("HEARTBEAT file path is outside project root");
        error.name = "AppError".to_owned();
        error.code = Some("DAEMON_CONFIG_ERROR".to_owned());
        return Err(error);
    }

    let mut webhook_triggers: LinkedHashMap<String, Rc<WebhookTrigger>> = LinkedHashMap::new();
    let mut type_counts: Vec<(&str, f64)> = Vec::new();
    let read = match &deps.read_file {
        Some(read) => read(&heartbeat_path),
        None => std::fs::read(&heartbeat_path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            // Windows refuses to open a folder this way; Node opens it and fails at the read.
            .map_err(|error| {
                if cfg!(windows) && std::path::Path::new(&heartbeat_path).is_dir() {
                    sb_log::node_fs::node_error("EISDIR")
                } else {
                    error
                }
            }),
    };
    let content = match read {
        Ok(content) => Some(content),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let _ = logger.warn(
                "HEARTBEAT.md not found",
                meta([("path", heartbeat_path.as_str().into())]),
            );
            None
        }
        Err(error) => {
            let reason = sb_log::node_fs::reason(&error);
            // A directory opens and fails at the read; the rest fail at the open.
            let mut failure = AppError::new(if sb_log::node_fs::code(&error) == "EISDIR" {
                format!("{reason}, read")
            } else {
                format!("{reason}, open '{heartbeat_path}'")
            });
            failure.code = reason.split_once(':').map(|(code, _)| code.to_owned());
            return Err(failure);
        }
    };
    if let Some(content) = content {
        let time = TimeConfig {
            morning_hour: daemon.triggers.checklist_morning_hour,
            afternoon_hour: daemon.triggers.checklist_afternoon_hour,
            evening_hour: daemon.triggers.checklist_evening_hour,
        };
        let definitions = match &deps.parse_heartbeat_file {
            Some(parse) => parse(&content, time),
            None => parse_heartbeat_file(&content, Some(time)),
        };
        let timezone = Some(daemon.timezone.as_str()).filter(|t| !t.is_empty());
        for definition in definitions {
            let (base, kind) = match &definition {
                HeartbeatTriggerDef::Cron(def) => (&def.base, "cron"),
                HeartbeatTriggerDef::FileWatch(def) => (&def.base, "file-watch"),
                HeartbeatTriggerDef::Checklist(def) => (&def.base, "checklist"),
                HeartbeatTriggerDef::Webhook(def) => (&def.base, "webhook"),
            };
            if base.enabled == Some(false) {
                continue;
            }
            let trigger: Rc<dyn ITrigger> = match &definition {
                HeartbeatTriggerDef::Cron(def) => {
                    let metadata = TriggerMetadata {
                        name: def.base.name.clone(),
                        description: def.base.action.clone(),
                        r#type: TriggerType::Cron,
                        cooldown_seconds: def.base.cooldown,
                    };
                    match &deps.create_cron_trigger {
                        Some(create) => create(metadata, &def.cron, timezone),
                        None => Rc::new(CronTrigger::new(metadata, &def.cron, timezone)?),
                    }
                }
                HeartbeatTriggerDef::FileWatch(def) => {
                    let resolved = resolve(&[&project_root, &def.path]);
                    if !at_or_inside(&project_root, &resolved) {
                        let _ = logger.warn(
                            "File-watch path outside project root, skipping",
                            meta([
                                ("trigger", def.base.name.as_str().into()),
                                ("path", def.path.as_str().into()),
                            ]),
                        );
                        continue;
                    }
                    let def = FileWatchTriggerDef {
                        path: resolved,
                        debounce: def.debounce.or(Some(daemon.triggers.default_debounce_ms)),
                        ..def.clone()
                    };
                    match &deps.create_file_watch_trigger {
                        Some(create) => create(&def),
                        None => Rc::new(FileWatchTrigger::new(&def, params.file_watch.as_ref())?),
                    }
                }
                HeartbeatTriggerDef::Checklist(def) => {
                    Rc::new(ChecklistTrigger::new(def, timezone)?)
                }
                HeartbeatTriggerDef::Webhook(def) => {
                    let webhook = match &deps.create_webhook_trigger {
                        Some(create) => create(&def.base.name, &def.base.action, def.base.cooldown),
                        None => Rc::new(WebhookTrigger::new(
                            &def.base.name,
                            &def.base.action,
                            def.base.cooldown,
                        )),
                    };
                    webhook_triggers.replace(def.base.name.clone(), webhook.clone());
                    webhook
                }
            };
            params.trigger_registry.register(trigger)?;
            match type_counts.iter_mut().find(|(name, _)| *name == kind) {
                Some(entry) => entry.1 += 1.0,
                None => type_counts.push((kind, 1.0)),
            }
        }

        let mut by_type = Object::new();
        for (kind, count) in type_counts {
            by_type.insert(kind, count);
        }
        let _ = logger.info(
            "Daemon triggers loaded",
            meta([
                ("total", (params.trigger_registry.count() as f64).into()),
                ("byType", Value::Object(by_type)),
                ("file", heartbeat_path.as_str().into()),
            ]),
        );
    }

    Ok(DaemonTriggerStageResult {
        heartbeat_path,
        webhook_triggers,
    })
}

/// The identity manager as the heartbeat loop touches it.
struct Activity(SharedIdentity);

impl IdentityActivity for Activity {
    fn record_activity(&self) -> Result<(), AppError> {
        self.0.borrow_mut().record_activity();
        Ok(())
    }
}

/// The security policy as `/daemon` overrides it.
struct Override(Rc<DaemonSecurityPolicy>);

impl AutonomousOverride for Override {
    fn set_autonomous_override(&self, enabled: bool, expires_at: Option<f64>) {
        self.0.set_autonomous_override(enabled, expires_at);
    }
}

/// The heartbeat loop as the command handler sees it.
struct LoopRef(Rc<HeartbeatLoop>, Rc<DaemonSecurityPolicy>);

impl HeartbeatLoopRef for LoopRef {
    fn start(&self) -> Result<(), AppError> {
        Ok(self.0.start()?)
    }

    fn stop(&self) -> Result<(), AppError> {
        Ok(self.0.stop()?)
    }

    fn is_running(&self) -> bool {
        self.0.is_running()
    }

    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError> {
        let status = self.0.get_daemon_status()?;
        Ok(DaemonStatus {
            running: status.running,
            interval_ms: status.interval_ms,
            trigger_count: status.trigger_count,
            last_tick: status.last_tick,
        })
    }

    fn get_security_policy(&self) -> Option<Rc<dyn AutonomousOverride>> {
        Some(Rc::new(Override(self.1.clone())))
    }
}

pub struct DaemonHeartbeatParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub tool_registry: Rc<ToolRegistry>,
    pub background_executor: Rc<BackgroundExecutor>,
    pub task_manager: Rc<TaskManager>,
    pub command_handler: Rc<CommandHandler>,
    pub daemon_event_bus: sb_rt::Bus<DaemonEvent>,
    pub identity_manager: Option<SharedIdentity>,
    /// `crashContext?.wasCrash`.
    pub was_crash: bool,
    pub daemon_storage: Option<Rc<DaemonStorage>>,
    pub unified_budget_manager: Option<Rc<UnifiedBudgetManager>>,
    pub file_watch: Rc<dyn FileWatchBackend>,

    // What the original takes from the process.
    pub db: sb_sqlite::Db,
    pub env: Env,
    pub module_dir: String,
    pub provider_health: ProviderHealthRegistry,
}

pub fn initialize_daemon_heartbeat_stage(
    params: DaemonHeartbeatParams,
    deps: &DaemonHeartbeatStageDeps,
) -> Result<DaemonHeartbeatStageResult, AppError> {
    let config = params.config.clone();
    let daemon = &config.daemon;
    let logger = params.logger;
    let db_path = sb_js::path::join(&[&config.memory.db_path, "daemon.db"]);
    let daemon_storage = match &params.daemon_storage {
        Some(storage) => storage.clone(),
        None => {
            let storage = match &deps.create_daemon_storage {
                Some(create) => create(&db_path),
                None => Rc::new(DaemonStorage::new(params.db.clone(), db_path)),
            };
            storage.initialize()?;
            storage
        }
    };

    let trigger_registry = match &deps.create_trigger_registry {
        Some(create) => create(),
        None => Rc::new(TriggerRegistry::new()),
    };
    let budget_storage = Rc::new(BudgetDaemonStorage(daemon_storage.clone()));
    let budget_tracker = match &deps.create_budget_tracker {
        Some(create) => create(daemon_storage.clone(), &config),
        None => Rc::new(BudgetTracker::new(
            budget_storage.clone(),
            daemon.budget.clone(),
        )),
    };
    params
        .background_executor
        .set_daemon_budget_tracker(budget_tracker.clone());

    let unified_budget_manager = match &params.unified_budget_manager {
        Some(manager) => manager.clone(),
        None => {
            let env = params.env.clone();
            let manager = Rc::new(UnifiedBudgetManager::new(
                budget_storage,
                Rc::new(BudgetBus(params.daemon_event_bus.clone())),
                Some(Rc::new(move |name: &str| env.get(name).cloned())),
                Default::default(),
            ));
            #[cfg(feature = "test-hooks")]
            crate::core::test_edges::budget_built(Rc::as_ptr(&manager).addr());
            daemon_storage.migrate_budget_source()?;
            manager
        }
    };
    // A previous run that died holding a reservation spent money the ledger never saw.
    unified_budget_manager
        .reconcile_orphaned_reservations()
        .map_err(|error| AppError::new(error.to_string()))?;
    params
        .background_executor
        .set_unified_budget_manager(unified_budget_manager.clone());

    let event_bus: Rc<dyn sb_rt::Emit<DaemonEvent>> = Rc::new(params.daemon_event_bus.clone());
    let approval_queue = match &deps.create_approval_queue {
        Some(create) => create(
            daemon_storage.clone(),
            daemon.security.approval_timeout_min,
            Some(event_bus.clone()),
        ),
        None => Rc::new(ApprovalQueue::new(
            daemon_storage.clone(),
            daemon.security.approval_timeout_min,
            Some(event_bus.clone()),
        )),
    };
    let registry = params.tool_registry.clone();
    let lookup: ToolLookup =
        Box::new(move |name| registry.get_metadata(name).map(|tool| tool.read_only));
    let auto_approve: Vec<String> = daemon.security.auto_approve_tools.clone();
    let security_policy = match &deps.create_security_policy {
        Some(create) => create(lookup, approval_queue.clone(), auto_approve),
        None => Rc::new(DaemonSecurityPolicy::new(
            lookup,
            approval_queue.clone(),
            auto_approve.into_iter().collect::<HashSet<_>>(),
            config.daemon_full_autonomy,
        )),
    };

    let DaemonTriggerStageResult {
        webhook_triggers, ..
    } = load_daemon_triggers_stage(
        DaemonTriggersParams {
            config: &config,
            logger,
            trigger_registry: trigger_registry.clone(),
            project_root: None,
            file_watch: params.file_watch.clone(),
            env: &params.env,
            module_dir: &params.module_dir,
        },
        &deps.triggers,
    )?;

    let window = daemon.triggers.dedup_window_ms;
    let deduplicator = match &deps.create_trigger_deduplicator {
        Some(create) => create(window),
        None => Rc::new(TriggerDeduplicator::new(window)),
    };
    let heartbeat_loop = match &deps.create_heartbeat_loop {
        Some(create) => create(HeartbeatLoopParts {
            trigger_registry: trigger_registry.clone(),
            task_manager: params.task_manager.clone(),
            budget_tracker: budget_tracker.clone(),
            security_policy: security_policy.clone(),
            approval_queue: approval_queue.clone(),
            daemon_storage: daemon_storage.clone(),
            identity_manager: params.identity_manager.clone(),
            daemon_event_bus: event_bus,
            config: config.clone(),
            deduplicator,
        }),
        None => Rc::new(HeartbeatLoop::new(HeartbeatParts {
            registry: trigger_registry.clone(),
            task_manager: params.task_manager.clone(),
            budget_tracker: budget_tracker.clone(),
            security_policy: security_policy.clone(),
            approval_queue: approval_queue.clone(),
            storage: daemon_storage.clone(),
            identity_manager: params
                .identity_manager
                .clone()
                .map(|identity| Rc::new(Activity(identity)) as Rc<dyn IdentityActivity>),
            event_bus,
            config: daemon.clone(),
            deduplicator: Some(deduplicator),
            provider_health: params.provider_health.clone(),
        })),
    };

    // `daemon_was_running` gates nothing: autonomy is default-on.
    if params.was_crash {
        if daemon_storage
            .get_daemon_state("daemon_was_running")?
            .as_deref()
            == Some("false")
        {
            let _ = logger.info(
                "Daemon starting after crash recovery although it was explicitly stopped before the crash: \
                 daemon autonomy is default-on and the stored flag does not gate start; use /daemon stop to stop it again",
                None,
            );
        } else {
            let _ = logger.info(
                "Daemon starting after crash recovery (it was running before the crash; the start is the \
                 default-on boot policy, not a crash-recovery decision)",
                None,
            );
        }
    }

    heartbeat_loop.set_unified_budget_manager(unified_budget_manager.clone());

    heartbeat_loop.start()?;
    params.command_handler.set_heartbeat_loop(Rc::new(LoopRef(
        heartbeat_loop.clone(),
        security_policy.clone(),
    )));

    Ok(DaemonHeartbeatStageResult {
        daemon_storage,
        trigger_registry,
        budget_tracker,
        approval_queue,
        security_policy,
        heartbeat_loop,
        webhook_triggers,
        unified_budget_manager,
    })
}
