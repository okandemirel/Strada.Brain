//! `src/core/bootstrap-stages.test.ts`: the daemon's triggers and its heartbeat, over the real
//! collaborators of a booted task runtime.

#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::type_complexity
)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
#[path = "w10_itg1_bootstrap_stages_support/mod.rs"]
mod support;
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    DaemonHeartbeatStageDeps, DaemonTriggerStageDeps,
};
use sb_app::core::bootstrap_stages::stage_daemon::{
    DaemonHeartbeatParams, DaemonTriggersParams, initialize_daemon_heartbeat_stage,
    load_daemon_triggers_stage,
};
use sb_app::core::file_watch_backend::NativeFileWatchBackend;
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, CronTriggerDef, FileWatchTriggerDef, HeartbeatTriggerDef, ITrigger,
    TriggerMetadata, TriggerState, TriggerType, WebhookTriggerDef,
};
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::heartbeat_loop::{HeartbeatLoop, HeartbeatParts, IdentityActivity};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger;
use sb_log::Level;
use sb_log::runtime_paths::Env;
use sb_records::daemon::daemon_storage::DaemonStorage;
use stage::{Boot, boot};
use support::{logged, messages};
use w10_boot3_support::{TempDir, resolved, run, tool_registry};

/// A registered trigger that never fires; it stands for a mock the original builds.
struct Stub(TriggerMetadata);

impl ITrigger for Stub {
    fn metadata(&self) -> TriggerMetadata {
        self.0.clone()
    }
    fn should_fire(&self, _: f64) -> Result<bool, AppError> {
        Ok(false)
    }
    fn on_fired(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        Ok(None)
    }
    fn get_state(&self) -> TriggerState {
        TriggerState::Active
    }
}

fn stub(name: &str, kind: TriggerType) -> Rc<dyn ITrigger> {
    Rc::new(Stub(TriggerMetadata {
        name: name.to_owned(),
        description: "stub".into(),
        r#type: kind,
        cooldown_seconds: None,
    }))
}

fn base(name: &str, action: &str, cooldown: Option<f64>) -> BaseTriggerDef {
    BaseTriggerDef {
        name: name.to_owned(),
        action: action.into(),
        timeout: None,
        enabled: None,
        cooldown,
    }
}

fn watch(name: &str, path: &str) -> HeartbeatTriggerDef {
    HeartbeatTriggerDef::FileWatch(FileWatchTriggerDef {
        base: base(name, "Watch", None),
        path: path.to_owned(),
        pattern: None,
        debounce: Some(100.0),
        recursive: None,
        ignore: None,
    })
}

/// A folder `workspace` in a fresh directory; the directory outlives it.
fn workspace() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let workspace = format!("{}/workspace", resolved(&dir));
    std::fs::create_dir_all(&workspace).unwrap();
    (dir, workspace)
}

#[test]
fn loads_heartbeat_triggers_into_the_shared_trigger_registry_and_tracks_webhook_triggers() {
    let (_dir, root) = workspace();
    let logger = stage::logger(&root);
    let mut config = stage::config(&root, &[]);
    config.daemon.heartbeat.heartbeat_file = "HEARTBEAT.md".to_owned();
    config.daemon.triggers.default_debounce_ms = 250.0;
    config.daemon.timezone = "Europe/Istanbul".to_owned();
    let registry = Rc::new(TriggerRegistry::new());
    type Webhook = (String, String, Option<f64>);
    let asked: Rc<RefCell<Vec<(Webhook, Rc<WebhookTrigger>)>>> = Rc::default();
    let file_watches: Rc<RefCell<usize>> = Rc::default();
    let deps = DaemonTriggerStageDeps {
        read_file: Some(Box::new(|_| Ok("# heartbeat".to_owned()))),
        parse_heartbeat_file: Some(Box::new(|_, _| {
            vec![
                HeartbeatTriggerDef::Cron(CronTriggerDef {
                    base: base("cron-1", "Run cron", None),
                    cron: "0 * * * *".to_owned(),
                }),
                HeartbeatTriggerDef::Webhook(WebhookTriggerDef {
                    base: base("hook-1", "Run webhook", Some(900.0)),
                }),
                watch("watch-1", "../outside"),
            ]
        })),
        create_cron_trigger: Some(Box::new(|metadata, _, _| {
            stub(&metadata.name, TriggerType::Cron)
        })),
        create_file_watch_trigger: Some(Box::new({
            let kept = file_watches.clone();
            move |def| {
                *kept.borrow_mut() += 1;
                stub(&def.base.name, TriggerType::FileWatch)
            }
        })),
        create_webhook_trigger: Some(Box::new({
            let kept = asked.clone();
            move |name, action, cooldown| {
                let made = Rc::new(WebhookTrigger::new(name, action, cooldown));
                kept.borrow_mut().push((
                    (name.to_owned(), action.to_string_lossy(), cooldown),
                    made.clone(),
                ));
                made
            }
        })),
    };
    let env = Env::default();
    let result = load_daemon_triggers_stage(
        DaemonTriggersParams {
            config: &config,
            logger,
            trigger_registry: registry.clone(),
            project_root: Some(root.clone()),
            file_watch: Rc::new(NativeFileWatchBackend),
            env: &env,
            module_dir: &format!("{root}/dist/core"),
        },
        &deps,
    )
    .unwrap();

    assert_eq!(
        result.heartbeat_path,
        sb_js::path::resolve(&[&root, "HEARTBEAT.md"], String::new)
    );
    let asked = asked.borrow();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].0,
        ("hook-1".to_owned(), "Run webhook".to_owned(), Some(900.0))
    );
    assert!(Rc::ptr_eq(&result.webhook_triggers["hook-1"], &asked[0].1));
    assert_eq!(registry.count(), 2);
    assert_eq!(*file_watches.borrow(), 0);
    let warned = logged(logger, Level::Warn);
    assert!(
        warned.iter().any(
            |(m, meta)| m == "File-watch path outside project root, skipping"
                && meta.contains(r#""trigger":"watch-1""#)
        ),
        "{warned:?}"
    );
    let informed = logged(logger, Level::Info);
    assert!(
        informed
            .iter()
            .any(|(m, meta)| m == "Daemon triggers loaded"
                && meta.contains(r#""byType":{"cron":1,"webhook":1}"#)),
        "{informed:?}"
    );
}

#[test]
fn finds_the_heartbeat_and_watch_paths_inside_a_root_given_with_a_trailing_separator() {
    let (_dir, root) = workspace();
    let with_separator = format!("{root}{}", std::path::MAIN_SEPARATOR);
    let watched: Rc<RefCell<Vec<String>>> = Rc::default();
    let run_with = |heartbeat_file: &str| {
        let mut config = stage::config(&root, &[]);
        config.daemon.heartbeat.heartbeat_file = heartbeat_file.to_owned();
        config.daemon.timezone = String::new();
        let deps = DaemonTriggerStageDeps {
            read_file: Some(Box::new(|_| Ok("# heartbeat".to_owned()))),
            parse_heartbeat_file: Some(Box::new(|_, _| {
                vec![
                    watch("watch-in", "Assets"),
                    watch("watch-sibling", "../workspace-other"),
                ]
            })),
            create_file_watch_trigger: Some(Box::new({
                let kept = watched.clone();
                move |def| {
                    kept.borrow_mut().push(def.path.clone());
                    stub(&def.base.name, TriggerType::FileWatch)
                }
            })),
            ..DaemonTriggerStageDeps::default()
        };
        load_daemon_triggers_stage(
            DaemonTriggersParams {
                config: &config,
                logger: stage::logger(&root),
                trigger_registry: Rc::new(TriggerRegistry::new()),
                project_root: Some(with_separator.clone()),
                file_watch: Rc::new(NativeFileWatchBackend),
                env: &Env::default(),
                module_dir: &format!("{root}/dist/core"),
            },
            &deps,
        )
    };
    let resolve = |part: &str| sb_js::path::resolve(&[&root, part], String::new);

    assert_eq!(
        run_with("HEARTBEAT.md").unwrap().heartbeat_path,
        resolve("HEARTBEAT.md")
    );
    assert_eq!(*watched.borrow(), [resolve("Assets")]);

    for escape in ["../HEARTBEAT.md", "/elsewhere/HEARTBEAT.md"] {
        let error = run_with(escape).err().expect(escape);
        assert!(error.message.contains("outside project root"));
    }
}

/// What each factory of the heartbeat stage built, and what the stage answered and left.
#[derive(Default)]
struct Built {
    storage: RefCell<Option<Rc<DaemonStorage>>>,
    registry: RefCell<Option<Rc<TriggerRegistry>>>,
    budget: RefCell<Option<Rc<BudgetTracker>>>,
    approvals: RefCell<Option<Rc<ApprovalQueue>>>,
    policy: RefCell<Option<Rc<DaemonSecurityPolicy>>>,
    heartbeat: RefCell<Option<Rc<HeartbeatLoop>>>,
    webhook: RefCell<Option<Rc<WebhookTrigger>>>,
}

struct NoActivity;

impl IdentityActivity for NoActivity {
    fn record_activity(&self) -> Result<(), AppError> {
        Ok(())
    }
}

/// The original's factories, building the real collaborators and keeping them.
fn factories(
    built: &Rc<Built>,
    path: String,
    db: sb_sqlite::Db,
    definitions: Vec<HeartbeatTriggerDef>,
    stored: Option<&'static str>,
    health: sb_providers::agents::providers::provider_health::ProviderHealthRegistry,
) -> DaemonHeartbeatStageDeps {
    let mut deps = DaemonHeartbeatStageDeps::default();
    let kept = built.clone();
    deps.create_daemon_storage = Some(Box::new(move |_| {
        if let Some(flag) = stored {
            let seed = DaemonStorage::new(db.clone(), path.as_str());
            seed.initialize().unwrap();
            seed.set_daemon_state("daemon_was_running", flag).unwrap();
        }
        // Not initialized here: the stage does that.
        let made = Rc::new(DaemonStorage::new(db.clone(), path.as_str()));
        *kept.storage.borrow_mut() = Some(made.clone());
        made
    }));
    let kept = built.clone();
    deps.create_trigger_registry = Some(Box::new(move || {
        let made = Rc::new(TriggerRegistry::new());
        *kept.registry.borrow_mut() = Some(made.clone());
        made
    }));
    let kept = built.clone();
    deps.create_budget_tracker = Some(Box::new(move |storage, config| {
        let made = Rc::new(BudgetTracker::new(
            Rc::new(sb_app::core::budget_storage::BudgetDaemonStorage(storage)),
            config.daemon.budget.clone(),
        ));
        *kept.budget.borrow_mut() = Some(made.clone());
        made
    }));
    let kept = built.clone();
    deps.create_approval_queue = Some(Box::new(move |storage, timeout, bus| {
        let made = Rc::new(ApprovalQueue::new(storage, timeout, bus));
        *kept.approvals.borrow_mut() = Some(made.clone());
        made
    }));
    let kept = built.clone();
    deps.create_security_policy = Some(Box::new(move |lookup, queue, auto_approve| {
        let made = Rc::new(DaemonSecurityPolicy::new(
            lookup,
            queue,
            auto_approve.into_iter().collect(),
            false,
        ));
        *kept.policy.borrow_mut() = Some(made.clone());
        made
    }));
    deps.triggers.read_file = Some(Box::new(|_| Ok("# heartbeat".to_owned())));
    deps.triggers.parse_heartbeat_file = Some(Box::new(move |_, _| definitions.clone()));
    let kept = built.clone();
    deps.triggers.create_webhook_trigger = Some(Box::new(move |name, action, cooldown| {
        let made = Rc::new(WebhookTrigger::new(name, action, cooldown));
        *kept.webhook.borrow_mut() = Some(made.clone());
        made
    }));
    deps.create_trigger_deduplicator =
        Some(Box::new(|window| Rc::new(TriggerDeduplicator::new(window))));
    let kept = built.clone();
    deps.create_heartbeat_loop = Some(Box::new(move |parts| {
        let made = Rc::new(HeartbeatLoop::new(HeartbeatParts {
            registry: parts.trigger_registry,
            task_manager: parts.task_manager,
            budget_tracker: parts.budget_tracker,
            security_policy: parts.security_policy,
            approval_queue: parts.approval_queue,
            storage: parts.daemon_storage,
            identity_manager: Some(Rc::new(NoActivity)),
            event_bus: parts.daemon_event_bus,
            config: parts.config.daemon.clone(),
            deduplicator: Some(parts.deduplicator),
            provider_health: health.clone(),
        }));
        *kept.heartbeat.borrow_mut() = Some(made.clone());
        made
    }));
    deps
}

fn same<T>(made: &RefCell<Option<Rc<T>>>, got: &Rc<T>) -> bool {
    Rc::ptr_eq(made.borrow().as_ref().unwrap(), got)
}

/// Starts the daemon after a crash over the factories, checks the wiring, and answers the
/// info lines.
fn wired(definitions: Vec<HeartbeatTriggerDef>, stored: &'static str) -> Vec<String> {
    run(async move {
        let booted = boot(Boot::default()).await;
        let root = booted.root.clone();
        let db = sb_sqlite::Db::spawn().unwrap();
        let built: Rc<Built> = Rc::default();
        let webhooks = definitions.len();
        let deps = factories(
            &built,
            format!("{root}/factory-daemon.db"),
            db.clone(),
            definitions,
            Some(stored),
            booted.providers.health.clone(),
        );
        let env: Env = [
            ("HOME", root.clone()),
            ("STRADA_HOME", format!("{root}/strada-home")),
        ]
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
                was_crash: true,
                daemon_storage: None,
                unified_budget_manager: None,
                file_watch: Rc::new(NativeFileWatchBackend),
                db,
                env,
                module_dir: format!("{root}/dist/core"),
                provider_health: booted.providers.health.clone(),
            },
            &deps,
        )
        .unwrap();

        assert!(same(&built.storage, &started.daemon_storage));
        // Initialized by the stage: an uninitialized storage answers nothing.
        assert!(
            started
                .daemon_storage
                .get_daemon_state("daemon_was_running")
                .unwrap()
                .is_some()
        );
        assert!(same(&built.registry, &started.trigger_registry));
        assert!(same(&built.budget, &started.budget_tracker));
        assert!(same(&built.approvals, &started.approval_queue));
        assert!(same(&built.policy, &started.security_policy));
        assert!(same(&built.heartbeat, &started.heartbeat_loop));
        assert!(Rc::ptr_eq(
            &booted
                .result
                .background_executor
                .daemon_budget_tracker_for_tests()
                .unwrap(),
            &started.budget_tracker
        ));
        assert!(started.heartbeat_loop.is_running());
        if webhooks > 0 {
            assert!(same(&built.webhook, &started.webhook_triggers["hook-1"]));
        }

        // The command handler works on this loop, through every method it is handed.
        let bound = booted
            .result
            .command_handler
            .heartbeat_loop_for_tests()
            .unwrap();
        assert!(bound.is_running());
        assert!(bound.get_daemon_status().unwrap().running);
        assert!(bound.get_security_policy().is_some());
        bound.stop().unwrap();
        assert!(!started.heartbeat_loop.is_running());
        bound.start().unwrap();
        assert!(started.heartbeat_loop.is_running());

        let lines = messages(booted.logger, Level::Info);
        started.heartbeat_loop.stop().unwrap();
        drop((bound, started, deps, built));
        booted.close().await;
        lines
    })
}

#[test]
fn initializes_daemon_heartbeat_wiring_and_binds_the_command_handler() {
    let lines = wired(
        vec![HeartbeatTriggerDef::Webhook(WebhookTriggerDef {
            base: base("hook-1", "Run webhook", None),
        })],
        "true",
    );
    assert!(
        lines.iter().any(|line| line.starts_with(
            "Daemon starting after crash recovery (it was running before the crash; the start is the default-on boot policy"
        )),
        "{lines:?}"
    );
}

#[test]
fn names_the_default_on_start_when_the_daemon_was_explicitly_stopped_before_the_crash() {
    let lines = wired(Vec::new(), "false");
    assert!(
        lines.iter().any(|line| line
            .split_once("explicitly stopped before the crash")
            .is_some_and(|(_, rest)| rest.contains("default-on"))),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("auto-restarting")),
        "{lines:?}"
    );
}
