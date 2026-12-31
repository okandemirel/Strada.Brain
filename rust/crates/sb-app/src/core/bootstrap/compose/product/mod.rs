//! `BootHost` of a real process: what the original takes from its globals and imports.

mod net;
mod signals;
mod watch;

use std::rc::Rc;

use sb_channels::channels::cli::repl::{ProcessSignals, Terminal};
use sb_channels::channels::cli::stdio::StdTerminal;
use sb_channels::channels::discord::bot::DiscordDeps;
use sb_channels::channels::hub::hub_channel::OwnerStoreOption;
use sb_channels::channels::slack::app::SlackDeps;
use sb_channels::channels::telegram::channel::TelegramDeps;
use sb_config::config::strada_deps::DepsHost;
use sb_contracts::AppError;
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::bundled::web_search::WebWorld;
use sb_extensions::skills::skill_loader::{LoaderWorld, ToolModule, ToolModuleImporter};
use sb_extensions::skills::skill_manager::SkillManager;
use sb_log::runtime_paths::{Env, RuntimePathOptions, resolve_runtime_paths};
use sb_net::net::{Client, Fetch, SocketTransport, Thrown, TlsTrust};
use sb_net::utils::media_processor::MediaNet;
use sb_nodehost::helper::{Helper, HelperPlugins, HelperSpec, HelperStradaModules};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::common::cli_process::SystemSpawnSync;
use sb_retrieval::vault::obsidian_client::NetTransport;
use sb_speech::agents::tools::speech_to_text::SpeechNet;
use sb_speech::core::incoming_audio_transcription::AudioServices;
use sb_speech::core::local_stt_engine::{LocalSttEngine, SttModules, Transformers, WaveFileCtor};
use sb_sqlite::Db;
use sb_toolset::core::tool_registry::{ToolHost, is_dotnet_cli_available, strada_mcp_load};
use sb_unity::agents::tools::strada::module_folders::NodeFs;

pub use net::{ProductPlainFetch, ProductRegistryFetch, ProductResponseReading};
pub use signals::{ProductSignals, kill_self};
pub use watch::ProductWatchFactory;

use super::host::BootHost;
use crate::core::bootstrap_channels::{ChannelHost, DashboardHost};
use crate::core::bootstrap_memory::default_memory_deps;
use crate::core::bootstrap_providers::{ProviderBootDeps, default_embedding_source};
use crate::core::bootstrap_stages::stage_knowledge::default_ops_servers;
use crate::core::response_provider_preflight::preflight_with;
use crate::core::runtime_unity_project::RuntimeUnityProjectDeps;
use crate::core::shutdown_handlers::ShutdownProcess as _;
use crate::core::shutdown_handlers::system::SystemProcess;

/// What the program that starts the application hands over.
pub struct HostOptions {
    /// The `.env` laid over the process environment.
    pub env: Env,
    pub install_root: String,
    /// The folder of `core/bootstrap`: `<install_root>/dist/core` in a built install,
    /// `<install_root>/src/core` in a run from source. What the original finds beside its
    /// modules is found from here.
    pub module_dir: String,
    /// The Node helper's script, `host.mjs`.
    pub nodehost_script: String,
    pub cwd: String,
    /// The process whose signals the shutdown handlers take.
    pub process: Rc<SystemProcess>,
    /// The global `fetch`: `Rc::new(sb_net::net::Client::global())` in the product.
    pub http: Rc<dyn Fetch>,
    /// `import()` of a skill's entry point.
    pub tool_modules: Rc<dyn ToolModuleImporter>,
    /// The two imports of local speech-to-text.
    pub stt_modules: Rc<dyn SttModules>,
}

/// Stands in until the Node helper imports skill modules: there is no module to import.
pub struct NoToolModules;

impl ToolModuleImporter for NoToolModules {
    fn import(&self, entry_path: &str, _nonce: u64) -> sb_rt::Task<Result<ToolModule, SkillError>> {
        let message = format!("Cannot find module '{entry_path}'");
        sb_rt::start(async { Err(SkillError::Refused(message)) })
    }
}

/// Stands in until the Node helper imports the speech packages: neither is there.
pub struct NoSttModules;

impl SttModules for NoSttModules {
    fn import_transformers(&self) -> sb_rt::Task<Result<Rc<dyn Transformers>, Thrown>> {
        sb_rt::start(async { Err(missing("@huggingface/transformers")) })
    }

    fn import_wavefile(&self) -> sb_rt::Task<Result<Option<Rc<dyn WaveFileCtor>>, Thrown>> {
        sb_rt::start(async { Err(missing("wavefile")) })
    }
}

fn missing(package: &str) -> Thrown {
    Thrown::coded(
        "Error",
        format!("Cannot find package '{package}'"),
        "ERR_MODULE_NOT_FOUND",
    )
}

/// The product's platform objects.
pub fn product_host(options: HostOptions) -> Result<BootHost, AppError> {
    let HostOptions {
        env,
        install_root,
        module_dir,
        nodehost_script,
        cwd,
        process,
        http,
        tool_modules,
        stt_modules,
    } = options;
    let shared = Rc::new(env.clone());
    let db = Db::spawn().map_err(|e| AppError::new(e.to_string()))?;
    let home = env
        .get("HOME")
        .filter(|_| cfg!(unix))
        .cloned()
        .unwrap_or_else(sb_log::runtime_paths::home_dir);
    let fetch = Client::global();
    let pinned = Rc::new(SocketTransport::new(TlsTrust::default()));
    let speech = SpeechNet {
        fetch: http.clone(),
        media: MediaNet {
            transport: pinned.clone(),
            resolver: None,
        },
    };

    let skill_env = sb_extensions::env::ProcessEnv::from_entries(
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
    );
    let world = World::system(skill_env, db.clone());

    let channel_env = env.clone();
    // `static/` beside the channel, then the two fallbacks of a source checkout.
    let web_static = [
        [&module_dir, "../channels/web/static"],
        [&install_root, "dist/channels/web/static"],
        [&install_root, "web-portal/dist"],
    ]
    .map(|parts| format!("{}/", sb_js::path::join(&parts)));
    let terminal_signals = process.clone();
    let channel_host = ChannelHost {
        telegram: Rc::new(TelegramDeps::process),
        discord: DiscordDeps::process(None),
        slack: Rc::new(SlackDeps::process),
        cli: Rc::new(move || {
            (
                Rc::new(StdTerminal) as Rc<dyn Terminal>,
                Rc::new(ProductSignals(terminal_signals.clone())) as Rc<dyn ProcessSignals>,
            )
        }),
        web: sb_web::channels::web::channel::WebChannelDeps::new(
            db.clone(),
            channel_env.clone(),
            web_static.to_vec(),
            sb_js::path::join(&[&home, ".strada"]),
        ),
        env: channel_env,
        hub_owners: Rc::new(|| OwnerStoreOption::Default),
    };

    let deps_host = DepsHost {
        env: env.clone(),
        cwd: cwd.clone(),
        install_root: install_root.clone(),
        platform: sb_log::runtime_paths::Platform::current(),
    };
    let node = env
        .get("STRADA_NODE_PATH")
        .filter(|path| !path.is_empty())
        .cloned()
        .unwrap_or_else(|| "node".to_owned());
    let helper = Helper::new(HelperSpec {
        node,
        script: nodehost_script,
        cwd: None,
    });

    let runtime_paths = resolve_runtime_paths(&RuntimePathOptions {
        module_dir: Some(module_dir.clone()),
        cwd: Some(cwd),
        env: Some(env.clone()),
        install_root: Some(install_root.clone()),
        ..Default::default()
    });
    let registry_fetch = Rc::new(ProductRegistryFetch(fetch.clone()));
    let dashboard_world = world.clone();
    let dashboard_host = DashboardHost {
        runtime_paths,
        env: shared.clone(),
        machine: Rc::new(move || sb_web::dashboard::server_types::Machine {
            world: dashboard_world.clone(),
            registry_fetch: registry_fetch.clone(),
        }),
    };

    let loader_world = world.clone();
    let bundled_dir = sb_js::path::join(&[&module_dir, "../skills/bundled"]);
    let create_skill_manager = Rc::new(move || {
        SkillManager::new(LoaderWorld {
            world: loader_world.clone(),
            bundled_dir: bundled_dir.clone(),
            importer: tool_modules.clone(),
        })
    });

    let audio = AudioServices {
        engine: LocalSttEngine::new(Rc::new(sb_proc::host::SystemHost::default()), stt_modules),
        net: speech.clone(),
    };
    let health = ProviderHealthRegistry::new(Default::default(), env.clone());
    let spawn_sync = Rc::new(SystemSpawnSync);
    let providers = ProviderDeps {
        http: http.clone(),
        env: env.clone(),
        spawn_sync: spawn_sync.clone(),
    };
    let provider_deps = Rc::new(ProviderBootDeps {
        preflight: preflight_with(Rc::new(ProviderDeps {
            http: providers.http.clone(),
            env: providers.env.clone(),
            spawn_sync: providers.spawn_sync.clone(),
        })),
        providers,
        health: health.clone(),
        db: db.clone(),
    });

    let updater_env = env.clone();
    let updater_dir = module_dir.clone();
    let machine = Rc::new(move || crate::core::auto_updater::Machine {
        env: updater_env.clone(),
        host: Rc::new(sb_proc::host::SystemHost::default()),
        pid: f64::from(std::process::id()),
        module_dir: updater_dir.clone(),
        terminate_self: Rc::new(|| kill_self("SIGTERM")),
    });

    let skill_world = world.clone();
    let key_env = env.clone();
    let tool_speech = speech;
    let tool_host = ToolHost {
        plugins: Rc::new(HelperPlugins(helper.clone())),
        strada_mcp: strada_mcp_load(deps_host.clone(), Rc::new(HelperStradaModules(helper))),
        browser: Rc::new(|| Ok(sb_browser::playwright::product_deps())),
        speech: Rc::new(move || Ok(tool_speech.clone())),
        create_skill: Rc::new(move || skill_world.clone()),
        openai_api_key: Rc::new(move || key_env.get("OPENAI_API_KEY").cloned()),
        dotnet_available: Rc::new(is_dotnet_cli_available),
    };

    let obsidian_http = http.clone();
    Ok(BootHost {
        machine,
        module_dir,
        env: shared.clone(),
        deps_host,
        unity: RuntimeUnityProjectDeps::new(spawn_sync),
        embedding_source: default_embedding_source(http.clone()),
        http,
        provider_deps,
        provider_health: health,
        memory_deps: Rc::new(default_memory_deps(db.clone())),
        channel_host: Rc::new(channel_host),
        dashboard_host: Rc::new(dashboard_host),
        ops_servers: Rc::new(default_ops_servers(shared)),
        tool_host,
        layout_fs: Rc::new(NodeFs),
        watch: Rc::new(ProductWatchFactory),
        db,
        obsidian_transport: Rc::new(NetTransport(obsidian_http)),
        create_skill_manager,
        audio,
        exit: Rc::new(move |code| process.exit(code)),
    })
}

/// What the web-search skill's two tools reach the network through, for the loader that
/// builds them.
pub fn web_world() -> WebWorld {
    WebWorld {
        transport: Rc::new(SocketTransport::new(TlsTrust::default())),
        reading: Rc::new(ProductResponseReading),
        fetch: Rc::new(ProductPlainFetch(Client::global())),
        resolver: None,
    }
}
