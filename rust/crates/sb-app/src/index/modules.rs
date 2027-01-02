//! `src/index.ts`, lines 62-496: the actions that load a module and run it.

use sb_nodehost::helper::{Helper, HelperSpec, NodeToolModuleImporter};
use std::io::{self, Write};
use std::rc::Rc;

use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_loader::LoaderWorld;
use sb_instance::core::daemon_dashboard_client::{FetchError, FetchInit, FetchLike, FetchResponse};
use sb_net::net::{Body, Client, Fetch as _, RequestInit, Thrown};
use sb_rt::{Task, start};
use sb_security::security::browser_security::FetchBody;
use sb_sqlite::Db;
use sb_values::cli::Stream;

use super::{Cli, Leave};
use crate::core::bootstrap::compose::product::ProductRegistryFetch;

/// What `commander` wrote before it ended the process.
pub fn write_exit(stream: Stream, text: &str, code: u8) -> u8 {
    let (mut out, mut err) = streams();
    let target: &mut dyn Write = match stream {
        Stream::Stdout => &mut out,
        Stream::Stderr => &mut err,
    };
    // A stream that is gone takes nothing, and there is nobody to tell.
    let _ = target
        .write_all(text.as_bytes())
        .and_then(|()| target.flush());
    code
}

#[cfg(unix)]
fn streams() -> (impl Write, impl Write) {
    use std::os::fd::AsFd;

    use crate::node_stdio::NodeStdio;
    (
        NodeStdio::new(io::stdout().as_fd()),
        NodeStdio::new(io::stderr().as_fd()),
    )
}

#[cfg(not(unix))]
fn streams() -> (impl Write, impl Write) {
    (io::stdout(), io::stderr())
}

/// `process.cwd()`.
pub fn current_dir() -> String {
    std::env::current_dir()
        .map(|folder| folder.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The Node executable the launcher would run.
fn node(cli: &Cli) -> String {
    cli.env
        .borrow()
        .get("STRADA_NODE_PATH")
        .filter(|node| !node.is_empty())
        .cloned()
        .unwrap_or_else(|| "node".to_owned())
}

fn finished(code: i32) -> Result<(), Leave> {
    if code == 0 {
        Ok(())
    } else {
        Err(Leave::Exit(code))
    }
}

/// The command groups other modules register: `preset`, `daemon`, `skill`, `learning`,
/// `metrics` and `cross-session`.
pub async fn run(cli: Rc<Cli>, name: &'static str, argv: Vec<String>) -> Result<(), Leave> {
    let (mut out, mut err) = streams();
    let mut console = sb_config::preset_cli::Console::new(&mut out, &mut err);
    let widths = cli.widths;
    let env = cli.env();
    let home = sb_log::runtime_paths::home_dir();
    let storage = crate::storage_world::StorageWorld {
        env: &env,
        home: &home,
    };
    let code = match name {
        "preset" => sb_config::preset_cli::run(&argv, ".env", widths, &mut console).await,
        "daemon" => {
            let deps = crate::daemon::daemon_cli::client_deps(
                crate::daemon::daemon_cli::ClientWorld {
                    env: env.clone(),
                    home: home.clone(),
                    config_root: cli.paths.config_root.clone(),
                    install_root: cli.paths.install_root.clone(),
                    fetch: direct_fetch(),
                },
                crate::daemon::daemon_cli::JobWaitOptions::default(),
            );
            crate::daemon::daemon_cli::run(&argv, widths, &mut console, &deps).await
        }
        "learning" => crate::learning::ledger_cli::run(&argv, widths, &mut console, &storage),
        "metrics" => {
            crate::metrics::metrics_cli::run_metrics(&argv, widths, &mut console, &storage)
        }
        "cross-session" => {
            crate::metrics::metrics_cli::run_cross_session(&argv, widths, &mut console, &storage)
        }
        _ => {
            let process_env = ProcessEnv::process();
            let built = sb_js::path::dirname(&cli.module_dir);
            let bundled_dir = sb_js::path::join(&[&built, "skills", "bundled"]);
            let helper = Helper::new(HelperSpec {
                node: env
                    .get("STRADA_NODE_PATH")
                    .filter(|path| !path.is_empty())
                    .cloned()
                    .unwrap_or_else(|| "node".to_owned()),
                script: nodehost_script(&cli),
                cwd: None,
            });
            let importer = NodeToolModuleImporter::new(
                helper,
                &bundled_dir,
                EnvHost::system(process_env.clone()),
            );
            let deps = crate::skills::skill_cli::SkillCliDeps {
                loader: LoaderWorld {
                    world: World {
                        host: EnvHost::system(process_env.clone()),
                        env: process_env,
                        db: Db::spawn().map_err(Leave::thrown)?,
                    },
                    bundled_dir,
                    importer: Rc::new(importer),
                },
                fetch: Rc::new(ProductRegistryFetch(Client::global())),
            };
            crate::skills::skill_cli::run(&argv, widths, &mut console, &deps).await
        }
    };
    finished(i32::from(code))
}

/// The Node helper's script in this install.
pub(super) fn nodehost_script(cli: &Cli) -> String {
    sb_js::path::join(&[
        &cli.paths.install_root,
        "rust/crates/sb-nodehost/nodehost/host.mjs",
    ])
}

/// `undici.fetch` with an agent of its own, which follows no proxy.
fn direct_fetch() -> FetchLike {
    // The dashboard is spoken to over plain HTTP, so the agent needs no certificate.
    let client = Client::agent_with_ca(&[]);
    Rc::new(move |url: String, init: FetchInit| {
        let answered = client.fetch(
            &url,
            RequestInit {
                method: Some(init.method.to_owned()),
                headers: init
                    .headers
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.to_string_lossy()))
                    .collect(),
                body: init.body.map(FetchBody::Text),
                signal: Some(init.signal),
                ..Default::default()
            },
        );
        start(async move {
            let response = answered.await.map_err(fetch_error)?;
            let body = response.body;
            let status = response.status;
            Ok(FetchResponse {
                ok: (200.0..300.0).contains(&status),
                status,
                text: Rc::new(move || read_text(body.clone())),
            })
        })
    })
}

fn read_text(body: Option<Body>) -> Task<Result<String, FetchError>> {
    start(async move {
        let mut bytes = Vec::new();
        if let Some(body) = body {
            while let Some(chunk) = body.read().await.map_err(fetch_error)? {
                bytes.extend_from_slice(&chunk);
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
    })
}

fn fetch_error(thrown: Thrown) -> FetchError {
    if thrown.is_error() {
        FetchError::Error {
            name: thrown.name().to_owned(),
            message: thrown.message_js().to_string_lossy(),
            cause_code: thrown.cause().and_then(Thrown::code),
        }
    } else {
        FetchError::Other(thrown.to_string())
    }
}

/// The options of `strada sync`, as `commander` gives them.
pub struct SyncArgs {
    pub core_path: String,
    pub dry_run: bool,
    pub apply: bool,
    pub json: bool,
    pub max_drift_score: Option<String>,
    pub fail_on_warnings: bool,
}

pub async fn sync(_cli: Rc<Cli>, args: SyncArgs) -> Result<(), Leave> {
    use sb_codeintel::intelligence::strada_api_sync::{StdConsole, SyncOptions, run_sync_command};
    // `await import("./intelligence/strada-api-sync.js")`.
    sb_rt::yield_now().await;
    let options = SyncOptions {
        core_path: args.core_path,
        dry_run: args.dry_run,
        apply: args.apply,
        json: args.json,
        max_drift_score: args
            .max_drift_score
            .map(|text| sb_js::number::parse_int(&text, 10)),
        fail_on_warnings: args.fail_on_warnings,
        package_filter: None,
        sync_all: false,
        git_fallback: false,
    };
    let failed = start(run_sync_command(options, Rc::new(StdConsole)))
        .await
        .map_err(Leave::thrown)?;
    finished(i32::from(failed))
}

/// What `node --version` answers, without its `v`: nothing when there is no Node to ask.
pub(super) fn node_version(node: &str) -> String {
    std::process::Command::new(node)
        .arg("--version")
        .output()
        .map(|out| {
            let text = String::from_utf8_lossy(&out.stdout);
            sb_js::trim(&text).trim_start_matches('v').to_owned()
        })
        .unwrap_or_default()
}

pub async fn doctor(cli: Rc<Cli>) -> Result<(), Leave> {
    use sb_config::config::strada_deps::DepsHost;
    use sb_log::runtime_paths::Platform;
    use sb_proc::host::SystemHost;
    use sb_providers::agents::providers::openai::ProviderDeps;
    use sb_providers::common::cli_process::SystemSpawnSync;

    use crate::core::response_provider_preflight::preflight_with;
    use crate::core::setup_doctor::{DoctorDeps, run_doctor_command};

    // `await import("./core/setup-doctor.js")`.
    sb_rt::yield_now().await;
    let env = cli.env();
    let node = node(&cli);
    // `process.versions.node`: of a Node that runs before the `.env` is loaded, so it is given
    // the environment of the start. A `NODE_OPTIONS` of the `.env` could stop it.
    let node_version = node_version(&node);
    let spawn_sync = Rc::new(SystemSpawnSync);
    let providers = ProviderDeps {
        http: sb_providers::agents::providers::http::default_http(),
        env: env.clone().into(),
        spawn_sync: spawn_sync.clone(),
    };
    let deps = DoctorDeps {
        env: env.clone(),
        module_dir: cli.module_dir.clone(),
        node_version,
        host: Rc::new(SystemHost::with_exec_path(node)),
        pid: f64::from(std::process::id()),
        preflight: preflight_with(Rc::new(providers)),
        deps_host: Rc::new(DepsHost {
            env,
            cwd: current_dir(),
            install_root: cli.paths.install_root.clone(),
            platform: Platform::current(),
        }),
        spawn_sync,
        fetch: Rc::new(Client::global()),
        log: Rc::new(|line| cli_line(&line.to_string_lossy())),
    };
    let code = start(async move { run_doctor_command(&deps).await })
        .await
        .map_err(Leave::thrown)?;
    finished(code)
}

fn cli_line(line: &str) {
    sb_log::patient::console_log(line);
}

pub async fn assets_local_setup(
    _cli: Rc<Cli>,
    model: Option<String>,
    all_supported: bool,
) -> Result<(), Leave> {
    use sb_unity::core::assets_local_setup::{
        AssetsLocalSetupOptions, SetupWorld, run_assets_local_setup,
    };
    // `await import("./core/assets-local-setup.js")`.
    sb_rt::yield_now().await;
    let options = AssetsLocalSetupOptions {
        model,
        all_supported: Some(all_supported),
        non_interactive: None,
    };
    let code = start(run_assets_local_setup(options, SetupWorld::default())).await;
    finished(code)
}

pub async fn unity_link(cli: Rc<Cli>) -> Result<(), Leave> {
    use sb_unity::agents::tools::unity::asset_store_cloud::is_unity_linked;
    use sb_unity::agents::tools::unity::unity_link_runner::{
        UnityLinkRunnerOptions, run_unity_link,
    };
    // The two `await import`s.
    sb_rt::yield_now().await;
    sb_rt::yield_now().await;
    if is_unity_linked() {
        cli.log(
            "Unity account is already linked. Delete ~/.strada/unity-asset-store.json to re-link.",
        );
        return Ok(());
    }
    cli.log("Launching Unity sign-in \u{2014} a browser/dialog will appear once. Complete the sign-in there.");
    let result = start(run_unity_link(UnityLinkRunnerOptions::default()))
        .await
        .map_err(Leave::thrown)?;
    cli.log(&result.detail.to_string());
    finished(i32::from(!result.ok))
}

pub async fn uninstall(cli: Rc<Cli>, purge_config: bool, force: bool) -> Result<(), Leave> {
    let root = cli.paths.install_root.clone();
    let launcher = sb_js::path::join(&[&root, "scripts", "source-launcher.mjs"]);
    if !std::path::Path::new(&launcher).exists() {
        cli.error("Source launcher not found in this install. Manual cleanup is required.");
        return Err(Leave::Exit(1));
    }
    let node = node(&cli);
    let mut command = std::process::Command::new(&node);
    command.arg(&launcher).arg("uninstall-command");
    if purge_config {
        command.arg("--purge-config");
    }
    if force {
        command.arg("--force");
    }
    let status = command
        .current_dir(&root)
        .env_clear()
        .envs(cli.env())
        .status()
        .map_err(|error| {
            let code = if error.kind() == io::ErrorKind::NotFound {
                "ENOENT"
            } else {
                "EACCES"
            };
            Leave::Thrown(format!("spawnSync {node} {code}"))
        })?;
    // `status` is null when a signal ended it, which `?? 0` takes for success.
    finished(status.code().unwrap_or(0))
}
