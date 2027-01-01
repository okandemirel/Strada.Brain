//! The parts `setup --web` needs: building the portal, choosing a port, starting the web
//! wizard and opening the browser.

use std::rc::Rc;

use sb_config::common::web_static_dir::dir_has_built_assets;
use sb_js::json::Value;
use sb_js::number::{number_to_string, parse_int};
use sb_js::{path, trim};
use sb_net::net::RequestInit;
use sb_providers::agents::providers::http::Http;
use sb_rt::{Task, next_tick, sleep, start, try_all};

use super::TerminalWizardDeps;
use crate::core::setup_wizard::{
    ListenError, SetupWizard, SetupWizardOptions, build_setup_access_url,
};

const SETUP_HOST: &str = "127.0.0.1";

/// The ports tried when the range from the preferred one is taken.
const FALLBACK_PORTS: [f64; 10] = [
    5050.0, 5100.0, 5173.0, 8080.0, 8787.0, 9000.0, 9100.0, 10000.0, 12000.0, 18080.0,
];

/// No port could be chosen.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub struct PortError(pub String);

/// What the launch throws.
#[derive(Clone, Debug, thiserror::Error)]
pub enum LaunchError {
    #[error(transparent)]
    Port(#[from] PortError),
    #[error(transparent)]
    Listen(#[from] ListenError),
}

/// The program that opens a URL, and its arguments.
pub fn get_browser_command(url: &str, platform: &str) -> (&'static str, Vec<String>) {
    match platform {
        "darwin" => ("open", vec![url.to_owned()]),
        "win32" => {
            // Escape CMD meta-characters so & does not split the command.
            let mut escaped = String::new();
            for c in url.chars() {
                if "&|<>^%".contains(c) {
                    escaped.push('^');
                }
                escaped.push(c);
            }
            let args = ["/c", "start", "\"\""].map(str::to_owned);
            ("cmd", args.into_iter().chain([escaped]).collect())
        }
        _ => ("xdg-open", vec![url.to_owned()]),
    }
}

fn open_browser(url: &str, deps: &TerminalWizardDeps) {
    let platform = deps.wizard.platform.as_str();
    let (program, args) = get_browser_command(url, platform);
    let spawned =
        deps.commands
            .spawn_detached(program, &args, &deps.wizard.env(), platform == "win32");
    if spawned.is_err() {
        // The `error` event of the child, which comes after the call.
        let (terminal, url) = (deps.terminal.clone(), url.to_owned());
        drop(start(async move {
            next_tick().await;
            terminal.log("\n  Could not open browser automatically.");
            terminal.log(&format!("  Please open: {url}\n"));
        }));
    }
}

/// Whether both the page and its token route answer.
async fn setup_surface_ready(url: &str, csrf_url: &str, http: &Http) -> bool {
    let (root, csrf) = (
        http.fetch(url, RequestInit::default()),
        http.fetch(csrf_url, RequestInit::default()),
    );
    let Ok(responses) = try_all(vec![root, csrf]).await else {
        return false;
    };
    let [root, csrf] = responses.as_slice() else {
        return false;
    };
    if !root.ok() || !csrf.ok() {
        return false;
    }
    let Ok(body) = csrf.text().await else {
        return false;
    };
    let Ok(body) = sb_js::json::parse(&body) else {
        return false;
    };
    let token = body.as_object().and_then(|payload| payload.get("token"));
    matches!(token, Some(Value::String(token)) if !token.is_empty())
}

async fn wait_for_setup_url_ready(url: String, http: Http) {
    // `new URL(url).origin` of a URL this module made: everything before its path.
    let origin = url
        .find("://")
        .and_then(|at| url.get(at + 3..)?.find('/').map(|end| at + 3 + end))
        .and_then(|end| url.get(..end))
        .unwrap_or(&url);
    let csrf_url = format!("{origin}/api/setup/csrf");
    for _ in 0..20 {
        if setup_surface_ready(&url, &csrf_url, &http).await {
            return;
        }
        // The setup server may need a moment to expose the freshly built assets.
        sleep(150.0).await;
    }
}

/// `server.listen(port, "127.0.0.1")`, closed at once. A port that is none throws.
async fn can_bind_localhost_port(port: f64) -> Result<bool, PortError> {
    if !(port.fract() == 0.0 && (0.0..=65535.0).contains(&port)) {
        return Err(PortError(format!(
            "options.port should be >= 0 and < 65536. Received type number ({}).",
            number_to_string(port)
        )));
    }
    // In range and whole, as checked above.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let port = port as u16;
    Ok(tokio::net::TcpListener::bind((SETUP_HOST, port))
        .await
        .is_ok())
}

/// The first free port from `preferred_port` on, then from a list of others.
pub async fn find_available_setup_wizard_port(
    preferred_port: f64,
    max_attempts: u32,
    can_use_port: Option<&dyn Fn(f64) -> Task<Result<bool, PortError>>>,
    fallback_ports: Option<&[f64]>,
) -> Result<f64, PortError> {
    let can_use = |port: f64| match can_use_port {
        Some(can_use) => can_use(port),
        None => start(can_bind_localhost_port(port)),
    };
    for offset in 0..max_attempts {
        let candidate = preferred_port + f64::from(offset);
        if can_use(candidate).await? {
            return Ok(candidate);
        }
    }
    let end = preferred_port + f64::from(max_attempts);
    for &candidate in fallback_ports.unwrap_or(&FALLBACK_PORTS) {
        if candidate >= preferred_port && candidate < end {
            continue;
        }
        if can_use(candidate).await? {
            return Ok(candidate);
        }
    }
    Err(PortError(format!(
        "Could not find an available setup wizard port after checking {max_attempts} ports starting at {}.",
        number_to_string(preferred_port)
    )))
}

/// Whether one of the portal's two folders holds a build.
fn has_web_setup_assets(module_dir: &str) -> bool {
    let cwd = || sb_log::runtime_paths::safe_current_working_directory(module_dir);
    [
        path::resolve(&[module_dir, "../../web-portal/dist"], cwd),
        path::resolve(&[module_dir, "../channels/web/static"], cwd),
    ]
    .iter()
    .any(|root| dir_has_built_assets(root))
}

/// WHERE THE CODE IS, which is not where the runtime state is: the process runs in the
/// configuration root, and the portal's source belongs to the install root.
pub fn code_root(install_root: Option<&str>, module_dir: &str) -> String {
    if let Some(configured) = install_root.map(trim).filter(|v| !v.is_empty()) {
        return configured.to_owned();
    }
    path::resolve(&[module_dir, "..", ".."], || {
        sb_log::runtime_paths::safe_current_working_directory(module_dir)
    })
}

/// Installs and builds the portal when there is no build. False when that did not give one.
pub(super) fn ensure_web_setup_assets_ready(deps: &TerminalWizardDeps) -> bool {
    let module_dir = deps.wizard.module_dir.as_str();
    if has_web_setup_assets(module_dir) {
        return true;
    }
    let root = code_root(deps.env("STRADA_INSTALL_ROOT").as_deref(), module_dir);
    let windows = deps.wizard.platform == "win32";
    let npm = if windows { "npm.cmd" } else { "npm" };
    let run = |args: &[&str]| {
        deps.commands
            .run_inherited(npm, args, &root, &deps.wizard.env(), windows)
    };

    if std::fs::metadata(path::join(&[&root, "web-portal", "node_modules"])).is_err() {
        deps.log("\n  Installing web setup dependencies...");
        if run(&["install", "--prefix", "web-portal"]) != Some(0) {
            return false;
        }
    }

    deps.log("\n  Preparing web setup assets...");
    run(&["--prefix", "web-portal", "run", "build"]) == Some(0) && has_web_setup_assets(module_dir)
}

/// What the launch needs of the web wizard.
pub trait WebWizard: Clone + 'static {
    fn listen(&self) -> Task<Result<(), ListenError>>;
    fn wait_for_completion(&self) -> Task<()>;
}

impl WebWizard for SetupWizard {
    fn listen(&self) -> Task<Result<(), ListenError>> {
        let wizard = self.clone();
        start(async move { wizard.listen().await })
    }

    fn wait_for_completion(&self) -> Task<()> {
        let wizard = self.clone();
        start(async move { wizard.wait_for_completion().await })
    }
}

type FindPort = Rc<dyn Fn(f64) -> Task<Result<f64, PortError>>>;

pub struct LaunchWebSetupWizardOptions<W> {
    /// `SETUP_WIZARD_PORT`, or 3000, when absent.
    pub requested_port: Option<f64>,
    pub find_port: FindPort,
    pub create_wizard: Rc<dyn Fn(f64) -> Task<W>>,
    pub wait_for_url_ready: Rc<dyn Fn(String) -> Task<()>>,
    pub open_browser: Rc<dyn Fn(&str)>,
    pub deps: TerminalWizardDeps,
}

impl LaunchWebSetupWizardOptions<SetupWizard> {
    pub fn process(deps: &TerminalWizardDeps) -> Self {
        let wizard = deps.wizard.clone();
        let http = deps.http.clone();
        let opening = deps.clone();
        Self {
            requested_port: None,
            find_port: Rc::new(|port| {
                start(find_available_setup_wizard_port(port, 1000, None, None))
            }),
            create_wizard: Rc::new(move |port| {
                let deps = wizard.clone();
                start(async move {
                    // The port search gives a port that could be bound.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let port = Some(port as u16);
                    let options = SetupWizardOptions {
                        port,
                        allowed_hosts: None,
                    };
                    SetupWizard::new(options, deps)
                })
            }),
            wait_for_url_ready: Rc::new(move |url| {
                start(wait_for_setup_url_ready(url, http.clone()))
            }),
            open_browser: Rc::new(move |url| open_browser(url, &opening)),
            deps: deps.clone(),
        }
    }
}

/// Starts the web wizard, opens it and waits until the configuration is saved.
pub async fn launch_web_setup_wizard<W: WebWizard>(
    options: LaunchWebSetupWizardOptions<W>,
) -> Result<W, LaunchError> {
    let deps = &options.deps;
    let requested_port = options.requested_port.unwrap_or_else(|| {
        match deps.env("SETUP_WIZARD_PORT").filter(|v| !v.is_empty()) {
            Some(text) => parse_int(&text, 10),
            None => 3000.0,
        }
    });
    let port = (options.find_port)(requested_port).await?;
    let wizard = (options.create_wizard)(port).await;
    // The port search gives a port that could be bound.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let url = build_setup_access_url(port as u16, None);

    #[allow(clippy::float_cmp)]
    if port != requested_port {
        deps.log(&format!(
            "\n\u{26A0}\u{FE0F}  Port {} is already in use. Starting the setup wizard on {url} instead.",
            number_to_string(requested_port)
        ));
    }

    wizard.listen().await?;
    (options.wait_for_url_ready)(url.clone()).await;
    deps.log(&format!("\n\u{1F310} Opening setup at {url}..."));
    deps.log("   (Open this URL in your browser if it didn't open automatically)\n");
    (options.open_browser)(&url);
    wizard.wait_for_completion().await;
    deps.log(&format!(
        "\nConfiguration saved. Launching Strada web app at http://{SETUP_HOST}:{}/ ...\n",
        number_to_string(port)
    ));

    Ok(wizard)
}
