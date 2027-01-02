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
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_loader::{LoaderWorld, ToolModuleImporter};
use sb_extensions::skills::skill_manager::SkillManager;
use sb_log::runtime_paths::{Env, LiveEnv, RuntimePathOptions, resolve_runtime_paths};
use sb_net::net::{Client, Fetch, SocketTransport, TlsTrust};
use sb_net::utils::media_processor::MediaNet;
use sb_nodehost::helper::{
    Helper, HelperPlugins, HelperSpec, HelperStradaModules, NodeSttModules, NodeToolModuleImporter,
};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::common::cli_process::SystemSpawnSync;
use sb_retrieval::vault::obsidian_client::NetTransport;
use sb_speech::agents::tools::speech_to_text::SpeechNet;
use sb_speech::core::incoming_audio_transcription::AudioServices;
use sb_speech::core::local_stt_engine::LocalSttEngine;
use sb_sqlite::Db;
use sb_toolset::core::tool_registry::{ToolHost, is_dotnet_cli_available, strada_mcp_load};
use sb_unity::agents::tools::strada::module_folders::NodeFs;

pub use net::ProductRegistryFetch;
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
    /// The `.env` laid over the process environment: the whole `process.env`, `PATH` included.
    /// Skill modules and the programs the shipped skills run are given it.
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
    /// `process.env` as the skills write it: [`ProcessEnv::process`] in the product.
    pub skill_env: Rc<ProcessEnv>,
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
        skill_env,
    } = options;
    let shared = Rc::new(env.clone());
    let db = Db::spawn().map_err(|e| AppError::new(e.to_string()))?;
    let home = env
        .get("HOME")
        .filter(|_| cfg!(unix))
        .cloned()
        .unwrap_or_else(sb_log::runtime_paths::home_dir);
    let launch_cwd = sb_log::runtime_paths::resolve_launch_cwd(&env, &home);
    let strada_home = sb_log::runtime_paths::resolve_strada_home(
        &env,
        &home,
        &launch_cwd,
        sb_log::runtime_paths::Platform::current(),
    );
    let fetch = Client::global();
    let pinned = Rc::new(SocketTransport::new(TlsTrust::default()));
    let speech = SpeechNet {
        fetch: http.clone(),
        media: MediaNet {
            transport: pinned.clone(),
            resolver: None,
        },
    };

    // One host, made before any skill is loaded: `process.execPath` does not change.
    let env_host = EnvHost::system(skill_env.clone());
    let world = World {
        env: skill_env.clone(),
        host: env_host.clone(),
        db: db.clone(),
    };

    // What reads `process.env` after the skills were loaded sees what they set.
    let live = skill_env.clone();
    let live = LiveEnv::new(move || live.entries().into_iter().collect());
    let channel_env = env.clone();
    // Slack reads `process.env` for itself; `SlackDeps::process` takes this process's own.
    let slack_env = live.clone();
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
        slack: Rc::new(move || SlackDeps {
            env: slack_env.clone(),
            ..SlackDeps::process()
        }),
        cli: Rc::new(move || {
            (
                Rc::new(StdTerminal) as Rc<dyn Terminal>,
                Rc::new(ProductSignals(terminal_signals.clone())) as Rc<dyn ProcessSignals>,
            )
        }),
        web: sb_web::channels::web::channel::WebChannelDeps::new(
            db.clone(),
            live.clone(),
            web_static.to_vec(),
            strada_home,
        ),
        env: channel_env,
        hub_owners: Rc::new(|| OwnerStoreOption::Default),
    };
    #[cfg(any(test, feature = "test-hooks"))]
    let channel_host = crate::core::test_edges::fake_chat::replaced(channel_host, &env);

    let deps_host = DepsHost {
        env: env.clone(),
        cwd: cwd.clone(),
        install_root: install_root.clone(),
        platform: sb_log::runtime_paths::Platform::current(),
    };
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
        env: live.clone(),
        machine: Rc::new(move || sb_web::dashboard::server_types::Machine {
            world: dashboard_world.clone(),
            registry_fetch: registry_fetch.clone(),
        }),
    };

    // The helper plugins, Strada.MCP, the skill imports and local speech share.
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

    let loader_world = world.clone();
    let bundled_dir = sb_js::path::join(&[&module_dir, "../skills/bundled"]);
    let importer: Rc<dyn ToolModuleImporter> = Rc::new(NodeToolModuleImporter::new(
        helper.clone(),
        &bundled_dir,
        env_host.clone(),
    ));
    let create_skill_manager = Rc::new(move || {
        SkillManager::new(LoaderWorld {
            world: loader_world.clone(),
            bundled_dir: bundled_dir.clone(),
            importer: importer.clone(),
        })
    });

    let audio = AudioServices {
        engine: LocalSttEngine::new(
            env_host.clone(),
            Rc::new(NodeSttModules::new(helper.clone())),
        ),
        net: speech.clone(),
    };
    let health = ProviderHealthRegistry::with_live_env(Default::default(), live.clone());
    let spawn_sync = Rc::new(SystemSpawnSync);
    let providers = ProviderDeps {
        http: http.clone(),
        env: live,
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

    let updater_env = skill_env.clone();
    let updater_dir = module_dir.clone();
    let machine = Rc::new(move || crate::core::auto_updater::Machine {
        env: updater_env.entries().into_iter().collect(),
        host: env_host.clone(),
        pid: f64::from(std::process::id()),
        module_dir: updater_dir.clone(),
        terminate_self: Rc::new(|| kill_self("SIGTERM")),
    });

    let skill_world = world.clone();
    let key_env = skill_env.clone();
    let tool_speech = speech;
    let tool_host = ToolHost {
        plugins: Rc::new(HelperPlugins(helper.clone())),
        strada_mcp: strada_mcp_load(deps_host.clone(), Rc::new(HelperStradaModules(helper))),
        browser: Rc::new(|| Ok(sb_browser::playwright::product_deps())),
        speech: Rc::new(move || Ok(tool_speech.clone())),
        create_skill: Rc::new(move || skill_world.clone()),
        openai_api_key: Rc::new(move || key_env.get("OPENAI_API_KEY")),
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
