//! `src/index.ts`: the root commands, run in this process when `STRADA_ENGINE` is `rust`, in
//! the place of the Node launcher and of the app it starts.

pub mod args;
pub mod launcher;
pub mod modules;
pub mod process;
pub mod start;
pub mod update;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_js::{DepthGuard, template_string};
use sb_log::logger::{Meta, get_logger_safe};
use sb_log::runtime_paths::{self, Env, RuntimePaths};
use sb_net::common::env_proxy::{EnvProxySetup, install_env_proxy};
use sb_values::cli::Widths;
use sb_values::common::errors::{Rejection, emit_unhandled_rejection, setup_global_error_handlers};

use crate::core::launcher::get_configured_default_channel;
use crate::core::shutdown_handlers::system::SystemProcess;
use crate::core::shutdown_handlers::{Failure, ProcEvent, ShutdownProcess as _};

use self::args::Parsed;

/// `console.log` and `console.error` (`console.warn` writes where `error` does).
pub trait Output {
    fn log(&self, line: &str);
    fn error(&self, line: &str);
}

/// The process's own streams.
pub struct StdOutput;

impl Output for StdOutput {
    fn log(&self, line: &str) {
        sb_log::patient::console_log(line);
    }

    fn error(&self, line: &str) {
        sb_log::patient::console_error(line);
    }
}

/// How a command ends other than by returning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leave {
    /// `process.exit(code)`.
    Exit(i32),
    /// The action threw; `program.parseAsync().catch` hears the message.
    Thrown(String),
}

impl Leave {
    pub fn thrown(error: impl std::fmt::Display) -> Self {
        Self::Thrown(error.to_string())
    }
}

/// What the commands take from the process they run in.
pub struct Cli {
    /// `process.env`, the `.env` laid under it. The setup hand-off reloads it.
    pub env: RefCell<Env>,
    /// `runtimePaths`.
    pub paths: RuntimePaths,
    /// The folder of the module the original would run, `src/core` or `dist/core` of the
    /// install.
    pub module_dir: String,
    pub widths: Widths,
    pub output: Rc<dyn Output>,
    pub env_proxy: EnvProxySetup,
    /// The process whose signals the shutdown handlers take.
    pub process: Rc<SystemProcess>,
    /// Removes the startup rejection handler.
    pub armed: Rc<Cell<bool>>,
    /// `bootstrap`.
    pub boot: start::Boot,
}

impl Cli {
    /// `process.env`, as it is now.
    pub fn env(&self) -> Env {
        self.env.borrow().clone()
    }

    pub fn log(&self, line: &str) {
        self.output.log(line);
    }

    pub fn error(&self, line: &str) {
        self.output.error(line);
    }

    pub fn default_channel(&self) -> String {
        get_configured_default_channel(&self.env.borrow())
    }
}

/// `cliVersion`, as commander prints it.
pub fn cli_version(install_root: &str) -> String {
    let file = sb_js::path::join(&[install_root, "package.json"]);
    std::fs::read(file)
        .ok()
        .and_then(|bytes| json::parse(&String::from_utf8_lossy(&bytes)).ok())
        .and_then(|package| match package.get("version") {
            None | Some(Value::Null) => None,
            Some(version) => template_string(version, &mut DepthGuard::new(3000)).ok(),
        })
        .unwrap_or_else(|| "0.0.0".to_owned())
}

/// The launcher's own commands, which never reach the app.
const LAUNCHER_COMMANDS: [&str; 4] = [
    "install-command",
    "refresh-command-bindings",
    "uninstall-command",
    "uninstall",
];

fn exit_code(code: i32) -> u8 {
    u8::try_from(code.rem_euclid(256)).unwrap_or(1)
}

/// Whether `src/index.ts` refuses this `process.versions.node`. An empty text, which is a Node
/// that could not be asked, is not refused.
fn refuses_node(version: &str) -> bool {
    if version.is_empty() {
        return false;
    }
    let mut parts = version.split('.').map(sb_js::number::to_number);
    let major = parts.next().unwrap_or(0.0);
    let minor = parts.next().unwrap_or(0.0);
    (major == 20.0 && minor < 19.0)
        || major == 21.0
        || (major == 22.0 && minor < 12.0)
        || major < 20.0
}

/// `prepare_environment` for the app as `node dist/index.js` starts it, with no launcher before it.
fn prepare_app_env(
    mut env: Env,
    install_root: &str,
) -> Result<(RuntimePaths, Env), crate::PrepareError> {
    crate::overlay_dotenv(&mut env)?;
    let mut options = crate::options(&env);
    options.module_dir = Some(sb_js::path::join(&[install_root, "dist"]));
    let paths = runtime_paths::initialize_runtime_environment(&options)?;
    Ok((paths, env))
}

/// Runs `strada <args>` for the install at `install_root` and returns the exit code. Must be
/// called before the program starts a thread.
#[cfg(unix)]
pub fn run(install_root: &str, args: &[String], widths: Widths) -> u8 {
    // The original is a Node process from its first line, and so are the launcher's children.
    crate::environment::start_as_node();
    let output: Rc<dyn Output> = Rc::new(StdOutput);
    let node = sb_launcher::strada::exec_path(
        &runtime_paths::env_var("STRADA_NODE_PATH")
            .filter(|node| !node.is_empty())
            .unwrap_or_else(|| "node".to_owned()),
        runtime_paths::env_var_os("PATH").as_ref(),
    );
    let launcher = sb_launcher::scripts::source_launcher::Launcher::from_process(
        install_root.to_owned(),
        node.clone(),
    );
    let wrapper = sb_js::path::join(&[install_root, "strada"]);
    // The npm package's `strada` (`bin/dist/index.js`) is the app itself, not the launcher.
    let app_entry =
        runtime_paths::env_var_os("STRADA_NATIVE_ENTRY").is_some_and(|entry| entry == "dist");
    if !app_entry
        && args
            .first()
            .is_some_and(|first| LAUNCHER_COMMANDS.contains(&first.as_str()))
    {
        let mut all = vec![
            "--wrapper-kind".to_owned(),
            "posix".to_owned(),
            "--wrapper-path".to_owned(),
            wrapper,
        ];
        all.extend_from_slice(args);
        return exit_code(sb_launcher::scripts::source_launcher::main(&launcher, &all));
    }
    if !app_entry
        && let Err(error) = sb_launcher::scripts::source_launcher::prepare_for(&launcher, args)
    {
        use sb_launcher::scripts::source_launcher::LauncherError;
        return match error {
            LauncherError::Exit(code) => exit_code(code),
            LauncherError::Uncaught(message) => {
                output.error(&format!("Error: {message}"));
                1
            }
        };
    }
    // The guard at the top of `src/index.ts`, before anything of the app runs. The supervisor's
    // child was started by a program that asked already.
    if runtime_paths::env_var_os(process::NODE_ASKED).is_some() {
        runtime_paths::remove_env_var(process::NODE_ASKED);
    } else {
        let version = modules::node_version(&node);
        if refuses_node(&version) {
            output.error(&format!(
                "Strada Brain requires Node.js 20.19+ or 22.12+. Current: {version}"
            ));
            return 1;
        }
    }
    let from_source =
        !app_entry && sb_launcher::scripts::source_launcher::should_run_from_source(args);

    let mut env = runtime_paths::process_env();
    // `runNode` sets both over what is there, so a `.env` never decides them. With no launcher
    // before it, the app has only the Node that started it.
    env.insert("STRADA_NODE_PATH".to_owned(), node);
    let prepared = if app_entry {
        prepare_app_env(env, install_root)
    } else {
        env.insert("STRADA_LAUNCHER_PATH".to_owned(), wrapper);
        crate::prepare_environment(env, install_root, args)
    };
    let (paths, env) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            output.error(&format!("Error: {error}"));
            return 1;
        }
    };
    // From here on this is `process.env`: to every lookup and to every child.
    crate::environment::adopt(&env);
    let env_proxy = install_env_proxy(&|name| env.get(name).cloned());
    let version = cli_version(install_root);
    let built = if from_source { "src" } else { "dist" };
    let module_dir = sb_js::path::join(&[install_root, built, "core"]);
    let parsed = args::parse(args, &version, widths);

    let process = Rc::new(SystemProcess::new(env.clone()));
    let armed = Rc::new(Cell::new(true));
    let cli = Rc::new(Cli {
        env: RefCell::new(env),
        paths,
        module_dir,
        widths,
        output: output.clone(),
        env_proxy,
        process: process.clone(),
        armed,
        boot: product_boot(),
    });
    let hooks = process.hooks();
    let ran = sb_rt::run_with(hooks, async move {
        startup_rejections(&cli);
        program(cli, parsed).await
    });
    match ran {
        Ok(code) => code,
        Err(error) => {
            output.error(&format!("Error: {error}"));
            1
        }
    }
}

/// `bootstrap` over the product's host.
#[cfg(unix)]
fn product_boot() -> start::Boot {
    use crate::core::bootstrap::compose::product::{HostOptions, product_host};
    Rc::new(|cli, options| {
        sb_rt::start(async move {
            let host = product_host(HostOptions {
                env: cli.env(),
                install_root: cli.paths.install_root.clone(),
                module_dir: cli.module_dir.clone(),
                nodehost_script: modules::nodehost_script(&cli),
                cwd: modules::current_dir(),
                process: cli.process.clone(),
                http: Rc::new(sb_net::net::Client::global()),
                skill_env: sb_extensions::env::ProcessEnv::process(),
            })?;
            let app = crate::core::bootstrap::bootstrap(options, Rc::new(host)).await?;
            Ok(start::Running {
                shutdown: app.shutdown,
            })
        })
    })
}

/// Until the runtime installs its own handlers, a rejection is reported and survived.
fn startup_rejections(cli: &Rc<Cli>) {
    let output = cli.output.clone();
    let remove = setup_global_error_handlers(
        Rc::new(move |line| output.error(&line.to_string_lossy())),
        Some(Rc::new(|rejection: &Rejection| {
            let mut meta = Meta::new();
            meta.insert("error", rejection.message.clone());
            if let Some(stack) = &rejection.stack {
                meta.insert("stack", stack.clone());
            }
            let _ = get_logger_safe().error("Unhandled rejection", Some(meta));
        })),
    );
    let armed = cli.armed.clone();
    let remove = Rc::new(remove);
    cli.process.on(
        "unhandledRejection",
        Rc::new(move |event| {
            if !armed.get() {
                remove();
                return;
            }
            if let ProcEvent::Failure(failure) = event {
                let (message, stack) = match failure {
                    Failure::Error { message, stack } => (message, stack),
                    Failure::Other(text) => (text, None),
                };
                emit_unhandled_rejection(&Rejection {
                    name: "Error".into(),
                    message: message.into(),
                    stack: stack.map(Into::into),
                });
            }
        }),
    );
}

async fn program(cli: Rc<Cli>, parsed: Parsed) -> u8 {
    let ended = match parsed {
        Parsed::Exit { stream, text, code } => return modules::write_exit(stream, &text, code),
        Parsed::Root(options) => {
            sb_rt::start(launcher::run_root_launcher(cli.clone(), options)).await
        }
        Parsed::Own {
            name,
            flags,
            values,
        } => own(&cli, name, &flags, &values).await,
        Parsed::Module { name, argv } => sb_rt::start(modules::run(cli.clone(), name, argv)).await,
    };
    match ended {
        Ok(()) => 0,
        Err(Leave::Exit(code)) => exit_code(code),
        Err(Leave::Thrown(message)) => {
            cli.error(&message);
            let mut meta = Meta::new();
            meta.insert("error", message.as_str());
            meta.insert(
                "stack",
                start::stack("Error", &message, "Command.parseAsync").as_str(),
            );
            let _ = get_logger_safe().error("Command failed", Some(meta));
            1
        }
    }
}

/// The action of a command of `index.ts`.
async fn own(
    cli: &Rc<Cli>,
    name: &'static str,
    flags: &[&'static str],
    values: &[(&'static str, String)],
) -> Result<(), Leave> {
    let flag = |long: &str| flags.contains(&long);
    let value = |long: &str| {
        values
            .iter()
            .find(|(of, _)| *of == long)
            .map(|(_, v)| v.clone())
    };
    let cli = cli.clone();
    let channel = value("--channel");
    match name {
        "start" => {
            let channel = channel.unwrap_or_else(|| "web".to_owned());
            sb_rt::start(start::start_app(cli, channel, flag("--daemon"), None)).await
        }
        "cli" => sb_rt::start(start::start_app(cli, "cli".to_owned(), false, None)).await,
        "status" => sb_rt::start(process::run_status_command(cli)).await,
        "kill" => sb_rt::start(process::run_kill_command(cli, flag("--force"))).await,
        "restart" => {
            let daemon = flag("--daemon").then_some(true);
            sb_rt::start(process::run_restart_command(
                cli,
                channel,
                daemon,
                flag("--force"),
            ))
            .await
        }
        "supervise" => {
            let channel = channel.unwrap_or_else(|| "web".to_owned());
            sb_rt::start(process::supervise(cli, channel)).await
        }
        "sync" => {
            sb_rt::start(modules::sync(
                cli,
                modules::SyncArgs {
                    core_path: value("--core-path").unwrap_or_default(),
                    dry_run: flag("--dry-run"),
                    apply: flag("--apply"),
                    json: flag("--json"),
                    max_drift_score: value("--max-drift-score"),
                    fail_on_warnings: flag("--fail-on-warnings"),
                },
            ))
            .await
        }
        "setup" => {
            if flag("--web") && flag("--terminal") {
                cli.error("Choose either --web or --terminal, not both.");
                return Err(Leave::Exit(1));
            }
            let mode = if flag("--web") {
                Some(crate::core::terminal_wizard::SetupMethod::Web)
            } else if flag("--terminal") {
                Some(crate::core::terminal_wizard::SetupMethod::Terminal)
            } else {
                None
            };
            sb_rt::start(start::run_setup_flow(cli, mode)).await
        }
        "doctor" => sb_rt::start(modules::doctor(cli)).await,
        "assets-local-setup" => {
            let model = value("--model").filter(|m| !m.is_empty());
            sb_rt::start(modules::assets_local_setup(
                cli,
                model,
                flag("--all-supported"),
            ))
            .await
        }
        "unity-link" => sb_rt::start(modules::unity_link(cli)).await,
        "update" => sb_rt::start(update::update_command(cli, flag("--check"))).await,
        // The launcher takes `uninstall` itself when it is the first argument.
        "uninstall" => {
            sb_rt::start(modules::uninstall(
                cli,
                flag("--purge-config"),
                flag("--force"),
            ))
            .await
        }
        "version-info" => sb_rt::start(update::version_info_command(cli)).await,
        other => Err(Leave::thrown(format!("unknown command {other}"))),
    }
}
