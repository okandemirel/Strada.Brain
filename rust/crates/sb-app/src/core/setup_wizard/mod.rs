//! `core/setup-wizard.ts`: the HTTP server of the first-time configuration.
//!
//! The server serves the web portal, checks what the person picked, merges the answers into
//! `.env` and then shows the hand-off until the main app has started.

mod env_lines;
mod env_schema;
mod handoff;
mod js;
mod project;
mod providers;
mod save;
mod server;
mod static_pages;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use sb_config::common::setup_state::create_setup_status;
use sb_config::config::strada_deps::DepsHost;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::http::{AuthFetch, Http, default_http};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::{ProviderConfig, create_provider};
use sb_providers::common::claude_cli_login::{
    ClaudeLoginStart, StartClaudeLoginOptions, start_claude_login,
};
use sb_providers::common::cli_process::{SpawnSync, SystemSpawnSync};
use sb_providers::common::openai_codex_login::{
    CodexLoginStart, StartCodexLoginOptions, start_codex_login,
};
use sb_providers::common::openai_subscription_auth as openai_auth;
use sb_rt::Task;
use sb_security::security::host_validation::resolve_allowed_hosts;
use sb_values::common::setup_contract::SetupStatusResponse;

pub use env_lines::{
    DotenvPlace, build_setup_env_lines, has_configured_embedding_candidate,
    read_existing_budget_setting, read_existing_daemon_setting,
};
pub use env_schema::{SETUP_DEFAULT_ENV_KEYS, SETUP_OWNED_ENV_KEYS, setup_owned_env_keys_for};
pub use js::Thrown;
pub use providers::{LiveModelIds, validate_provider_model_selection};
pub use static_pages::inject_setup_mode_marker;

use super::response_provider_preflight::{Preflight, preflight_with};
pub use server::{ListenError, build_setup_access_url, build_setup_ready_url};

/// `createProvider` as the model probe calls it.
pub type ProbeFactory = Rc<dyn Fn(&ProviderConfig) -> Result<Rc<dyn IAIProvider>, AppError>>;

/// What the wizard takes from the process it runs in. [`WizardDeps::process`] is what the
/// product passes; a test replaces what it must not start.
#[derive(Clone)]
pub struct WizardDeps {
    /// `process.env`, the `.env` laid under it, as it is now: what calls a provider shares it.
    pub env: Rc<RefCell<Env>>,
    /// The folder the original's module is in, `dist/core` of the install.
    pub module_dir: String,
    /// `os.homedir()`.
    pub home_dir: String,
    /// `process.platform`.
    pub platform: String,
    pub preflight: Preflight,
    pub probe_factory: ProbeFactory,
    /// What the Strada dependencies are looked up and installed with.
    pub deps_host: Rc<DepsHost>,
    pub spawn_sync: Rc<dyn SpawnSync>,
    /// `fetch` of the OpenAI token refresh.
    pub auth_fetch: Rc<dyn openai_auth::Fetch>,
    pub start_codex_login: Rc<dyn Fn() -> Task<CodexLoginStart>>,
    pub start_claude_login: Rc<dyn Fn() -> Task<ClaudeLoginStart>>,
    /// `randomUUID()`.
    pub uuid: Rc<dyn Fn() -> String>,
    /// `console.log`.
    pub log: Rc<dyn Fn(&str)>,
}

impl WizardDeps {
    /// `process.env`, as it is now.
    pub fn env(&self) -> Env {
        self.env.borrow().clone()
    }

    /// Has the preflight and the model probe call providers through `http`.
    #[cfg(feature = "test-hooks")]
    pub fn use_providers(&mut self, http: Http) {
        let (env, spawn_sync) = (self.env.clone(), self.spawn_sync.clone());
        self.auth_fetch = Rc::new(AuthFetch(http.clone()));
        (self.preflight, self.probe_factory) = provider_calls(http, env, spawn_sync);
    }

    pub fn process(env: Env, module_dir: String) -> Self {
        let platform = sb_values::common::launcher_guidance::process_platform().to_owned();
        let spawn_sync: Rc<dyn SpawnSync> = Rc::new(SystemSpawnSync);
        let http: Http = default_http();
        let deps_host = Rc::new(DepsHost::process(env.clone()));
        let env = Rc::new(RefCell::new(env));
        let (preflight, probe_factory) =
            provider_calls(http.clone(), env.clone(), spawn_sync.clone());
        let codex = platform.clone();
        let claude = platform.clone();
        Self {
            home_dir: sb_log::runtime_paths::home_dir(),
            module_dir,
            preflight,
            probe_factory,
            deps_host,
            spawn_sync,
            auth_fetch: Rc::new(AuthFetch(http)),
            start_codex_login: Rc::new(move || {
                start_codex_login(StartCodexLoginOptions {
                    platform: Some(codex.clone()),
                    ..StartCodexLoginOptions::default()
                })
            }),
            start_claude_login: Rc::new(move || {
                start_claude_login(StartClaudeLoginOptions {
                    platform: Some(claude.clone()),
                    ..StartClaudeLoginOptions::default()
                })
            }),
            uuid: Rc::new(random_uuid),
            log: Rc::new(|line| sb_log::patient::console_log(line)),
            platform,
            env,
        }
    }
}

/// The preflight and the model probe, each call with the environment of its moment.
fn provider_calls(
    http: Http,
    env: Rc<RefCell<Env>>,
    spawn_sync: Rc<dyn SpawnSync>,
) -> (Preflight, ProbeFactory) {
    let deps = Rc::new(move || ProviderDeps {
        http: http.clone(),
        env: env.borrow().clone(),
        spawn_sync: spawn_sync.clone(),
    });
    let probe = deps.clone();
    (
        Rc::new(move |names, credentials, models, base_urls| {
            preflight_with(Rc::new(deps()))(names, credentials, models, base_urls)
        }),
        Rc::new(move |config| create_provider(config, &probe())),
    )
}

/// A version 4 UUID. Without random bytes there is none, and no request can name it.
fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return String::new();
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let cut = |from: usize, to: usize| hex.get(from..to).unwrap_or_default();
    format!(
        "{}-{}-{}-{}-{}",
        cut(0, 8),
        cut(8, 12),
        cut(12, 16),
        cut(16, 20),
        cut(20, 32)
    )
}

#[derive(Clone, Debug, Default)]
pub struct SetupWizardOptions {
    /// 3000 when absent.
    pub port: Option<u16>,
    /// Hostnames besides loopback and IP literals; those of the environment when absent.
    pub allowed_hosts: Option<Vec<String>>,
}

struct Inner {
    deps: WizardDeps,
    port: u16,
    ready_url: String,
    csrf_token: String,
    /// Model ids this wizard served from a live provider listing, so that Save does not refuse
    /// what the wizard itself offered.
    live_model_ids: RefCell<LiveModelIds>,
    /// Projects the operator installed Strada.MCP into through this wizard.
    mcp_installed_in_project: RefCell<HashSet<String>>,
    status: RefCell<SetupStatusResponse>,
    /// Keys the saves of this wizard removed from `.env`, in the order they were first removed.
    removed_env_keys: RefCell<Vec<String>>,
    completion: RefCell<Task<()>>,
    completion_signaled: Cell<bool>,
    allowed_hosts: Vec<String>,
    server: RefCell<Option<Rc<server::Server>>>,
}

/// One wizard; a clone is the same one.
#[derive(Clone)]
pub struct SetupWizard(Rc<Inner>);

impl SetupWizard {
    pub fn new(options: SetupWizardOptions, deps: WizardDeps) -> Self {
        let port = options.port.unwrap_or(3000);
        let allowed_hosts = options
            .allowed_hosts
            .unwrap_or_else(|| resolve_allowed_hosts(|key| deps.env.borrow().get(key).cloned()));
        let csrf_token = (deps.uuid)();
        let wizard = Self(Rc::new(Inner {
            ready_url: build_setup_ready_url(port),
            port,
            csrf_token,
            live_model_ids: RefCell::default(),
            mcp_installed_in_project: RefCell::default(),
            status: RefCell::new(create_setup_status("collecting")),
            removed_env_keys: RefCell::default(),
            completion: RefCell::new(Task::pending()),
            completion_signaled: Cell::new(false),
            allowed_hosts,
            server: RefCell::default(),
            deps,
        }));
        wizard.arm_completion();
        wizard
    }

    /// The `.env` was loaded again: what this wizard reads from now on is `env`.
    pub fn set_env(&self, env: Env) {
        *self.0.deps.env.borrow_mut() = env;
    }

    fn env(&self) -> Env {
        self.0.deps.env()
    }

    /// What `git` and `npm` are run with, and where they look.
    fn deps_host(&self) -> Rc<DepsHost> {
        Rc::new(DepsHost {
            env: self.env(),
            ..(*self.0.deps.deps_host).clone()
        })
    }

    pub(super) fn dotenv_place(&self) -> DotenvPlace {
        DotenvPlace {
            env: self.env(),
            module_dir: self.0.deps.module_dir.clone(),
        }
    }
}
