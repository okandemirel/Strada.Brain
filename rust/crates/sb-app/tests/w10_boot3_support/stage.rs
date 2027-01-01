//! The task runtime stage, booted as the original's wiring tests boot it.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use sb_app::core::auto_updater::Machine;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::SharedIdentity;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    CampaignBuilt, TaskRuntimeStageDeps, TaskRuntimeStageResult,
};
use sb_app::core::bootstrap_stages::device_installer::HoldTarget;
use sb_app::core::bootstrap_stages::stage_runtime::task_runtime::{
    TaskOrchestrator, TaskRuntimeParams, initialize_task_runtime_stage,
};
use sb_app::core::bootstrap_stages::stage_runtime::tools::StageTools;
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_config::config::config::{load_config, reset_config_cache};
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::traits::{CommandGate, TaskControl};
use sb_log::Level;
use sb_log::logger::{Logger, LoggerConfig};
use sb_log::runtime_paths::Env;
use sb_proc::host::SystemHost;
use sb_records::tasks::chat_work_store::ChatWorkStore;
use sb_sqlite::Db;
use sb_tasks::tasks::command_handler::ProviderRouterRef;
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use super::providers::{Providers, providers};
use super::w10_boot3_support::{Channel_, TempDir, resolved};

/// The configuration of a project under `root`, from `env` and nothing of the process's.
pub fn config(root: &str, env: &[(&str, &str)]) -> Config {
    static LOADING: Mutex<()> = Mutex::new(());
    let _loading = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    let key = ["invented", "-anthropic"].concat();
    let strada_home = format!("{root}/strada-home");
    let env: Env = [
        ("ANTHROPIC_API_KEY", key.as_str()),
        ("UNITY_PROJECT_PATH", root),
        ("HOME", root),
        ("STRADA_HOME", strada_home.as_str()),
    ]
    .into_iter()
    .chain(env.iter().copied())
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    reset_config_cache();
    let mut config = (*load_config(Some(&env)).unwrap()).clone();
    reset_config_cache();
    config.unity_project_path = root.to_owned();
    config.memory.enabled = true;
    config.memory.db_path = format!("{root}/memory");
    config.tasks.concurrency_limit = 1.0;
    config.tasks.message_burst_window_ms = 0.0;
    config.tasks.message_burst_max_messages = 1.0;
    config.auto_update.enabled = false;
    config.streaming_enabled = true;
    config.autonomous_default_enabled = false;
    config.autonomous_default_hours = 1.0;
    config
}

/// A logger of this boot's own.
pub fn logger(root: &str) -> &'static Logger {
    let mut config = LoggerConfig::new("debug", format!("{root}/test.log").into());
    config.console = Box::new(std::io::sink());
    Box::leak(Box::new(Logger::new(config).unwrap()))
}

struct Unused;

impl IOrchestrator for Unused {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
}

struct Orchestration;

impl TaskOrchestrator for Orchestration {
    fn runner(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(Unused)
    }
    fn set_task_manager(&self, _: Rc<dyn TaskControl>) {}
    fn set_command_gate(&self, _: Rc<dyn CommandGate>) {}
}

/// A case's last change of the configuration, given the project's root.
pub type Configure = Box<dyn FnOnce(&mut Config, &str)>;

/// What a case changes of the boot.
#[derive(Default)]
pub struct Boot<'a> {
    pub env: &'a [(&'a str, &'a str)],
    pub seats: &'a [&'a str],
    pub tools: Option<Rc<dyn StageTools>>,
    pub held_tools: Option<Rc<dyn HoldTarget>>,
    pub streaming_off: bool,
    pub code_index: Option<sb_workspace::agents::multi::lease_code_index::CodeIndex>,
    pub configure: Option<Configure>,
    pub deps: TaskRuntimeStageDeps,
    /// Stand-ins for what the stage is handed; each has a default here.
    pub orchestrator: Option<Rc<dyn TaskOrchestrator>>,
    pub channel: Option<Rc<dyn HubMember>>,
    pub activity: Option<Rc<ChannelActivityRegistry>>,
    pub identity: Option<SharedIdentity>,
    pub router: Option<Rc<dyn ProviderRouterRef>>,
}

/// What the stage built, and what it was built with.
pub struct Booted {
    pub root: String,
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub providers: Providers,
    pub result: TaskRuntimeStageResult,
    pub built: Option<CampaignBuilt>,
    _dir: TempDir,
}

impl Booted {
    pub fn warnings(&self) -> Vec<String> {
        self.logger
            .ring_buffer()
            .into_iter()
            .filter(|e| e.level == Level::Warn)
            .map(|e| {
                let meta =
                    sb_js::json::stringify(&sb_js::json::Value::Object(e.meta.unwrap_or_default()))
                        .unwrap();
                format!("{} {meta}", e.message.to_string_lossy())
            })
            .collect()
    }

    pub fn built(&self) -> &CampaignBuilt {
        self.built.as_ref().expect("the campaign layer was built")
    }

    /// Stops what the boot started, then takes its root away.
    pub async fn close(self) {
        if let Some(guardian) = &self.result.real_tree_guardian {
            guardian.stop();
        }
        if let Some(built) = &self.built {
            built.manager.dispose().unwrap().await;
        }
        self.providers.manager.shutdown();
        let root = self.root.clone();
        drop(self);
        // Windows removes no folder while a file in it is open: the stores close on their threads.
        let start = std::time::Instant::now();
        while cfg!(windows)
            && std::path::Path::new(&root).exists()
            && start.elapsed().as_secs() < 60
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let _ = std::fs::remove_dir_all(&root);
        }
        assert!(!std::path::Path::new(&root).exists(), "{root} remains");
    }
}

/// `initializeTaskRuntimeStage`; must run on the product's executor.
pub async fn boot(options: Boot<'_>) -> Booted {
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    std::fs::create_dir_all(format!("{root}/Assets")).unwrap();
    std::fs::create_dir_all(format!("{root}/bin")).unwrap();
    let mut config = config(&root, options.env);
    config.streaming_enabled = !options.streaming_off;
    if let Some(configure) = options.configure {
        configure(&mut config, &root);
    }
    let config = Rc::new(config);
    let logger = logger(&root);
    let seats = if options.seats.is_empty() {
        &["kimi"][..]
    } else {
        options.seats
    };
    let providers = providers(&root, seats);
    let db = Db::spawn().unwrap();
    let chat_work: ChatWork = {
        let connection = db.open(":memory:").unwrap();
        let store = Rc::new(ChatWorkStore::new(db.clone(), connection).unwrap());
        Rc::new(move || Ok(store.clone()))
    };
    // Nothing on the PATH: no external tool is found, let alone started.
    let env: Env = [("HOME", root.clone()), ("PATH", format!("{root}/bin"))]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    let machine = Machine {
        env,
        host: Rc::new(SystemHost::default()),
        pid: f64::from(std::process::id()),
        module_dir: format!("{root}/dist/core"),
        terminate_self: Rc::new(|| {}),
    };
    let built: Rc<RefCell<Option<CampaignBuilt>>> = Rc::default();
    let mut deps = options.deps;
    let seen = built.clone();
    deps.observe_campaign = Some(Box::new(move |campaign| {
        *seen.borrow_mut() = Some(campaign);
    }));
    let result = initialize_task_runtime_stage(
        TaskRuntimeParams {
            daemon_mode: false,
            config: config.clone(),
            logger,
            orchestrator: options
                .orchestrator
                .unwrap_or_else(|| Rc::new(Orchestration)),
            provider_manager: providers.manager.clone(),
            channel: options
                .channel
                .unwrap_or_else(|| Rc::new(Channel_::named("invented"))),
            dm_policy: Rc::new(sb_security::security::dm_policy::DMPolicy::new()),
            user_profile_store: None,
            soul_loader: sb_prompt::agents::soul::soul_loader::SoulLoader::new(
                &root,
                Default::default(),
            ),
            runtime_artifact_manager: None,
            activity_registry: options
                .activity
                .unwrap_or_else(|| Rc::new(ChannelActivityRegistry::new(None, None, None))),
            goal_decomposer: None,
            goal_storage: None,
            identity_manager: options.identity,
            provider_router: options.router,
            startup_notices: Vec::new(),
            metrics: None,
            tools: options.tools,
            held_tools: options.held_tools,
            run_responses: None,
            code_index: options.code_index,
            provider_health: providers.health.clone(),
            chat_work,
            db,
            machine,
        },
        &deps,
    )
    .await
    .unwrap();
    let built = built.borrow_mut().take();
    Booted {
        root,
        config,
        logger,
        providers,
        result,
        built,
        _dir: dir,
    }
}
