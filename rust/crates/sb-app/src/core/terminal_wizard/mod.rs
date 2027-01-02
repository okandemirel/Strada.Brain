//! `core/terminal-wizard.ts`: `strada setup` in a terminal.
//!
//! [`run_terminal_wizard`] asks for the setup method. The web method is in [`web_launch`]; the
//! terminal interview is `catalog`, `answers`, `env_render` and `interview`.

mod answers;
mod catalog;
mod env_render;
mod interview;
pub mod line_editor;
#[cfg(unix)]
mod line_terminal;
mod prompt;
mod system;
mod web_launch;

use std::rc::Rc;

use sb_channels::channels::cli::repl::Terminal;
use sb_config::env_file::EnvFileError;
use sb_js::JsError;
use sb_js::trim;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::http::{Http, default_http};
use sb_values::common::launcher_guidance::get_source_setup_command;

use crate::core::setup_wizard::{SetupWizard, WizardDeps};
use prompt::Prompter;
use web_launch::ensure_web_setup_assets_ready;

pub use answers::{
    ChannelCredentialField, ProviderAuthMode, RagDecision, RagInput, ValidationResult,
    WizardAnswers, get_remaining_response_provider_choices, has_auto_embedding_candidate,
    resolve_rag_setup, sanitize_env_value, validate_channel_credentials, validate_unity_path,
};
pub use catalog::{
    TERMINAL_WIZARD_DEFAULT_ENV_KEYS, TERMINAL_WIZARD_OWNED_ENV_KEYS,
    get_channel_credential_fields, get_opencode_base_url, terminal_wizard_owned_env_keys_for,
};
pub use env_render::{McpDeps, generate_env_content, project_local_mcp_awaiting_trust};
pub use system::{Commands, SystemCommands, SystemTerminal, comspec};
pub use web_launch::{
    LaunchError, LaunchWebSetupWizardOptions, PortError, WebWizard, code_root,
    find_available_setup_wizard_port, get_browser_command, launch_web_setup_wizard,
};

/// `"cancelled"`, `"maximum retries"` and what a step throws.
#[derive(Debug, thiserror::Error)]
pub enum TerminalWizardError {
    #[error("Maximum retries exceeded.")]
    MaximumRetries,
    #[error(transparent)]
    Launch(#[from] LaunchError),
    #[error("{0}")]
    Persist(String),
    #[error(transparent)]
    EnvFile(#[from] EnvFileError),
    #[error("{0}")]
    Js(#[from] JsError),
}

/// What the wizard takes from the process it runs in.
#[derive(Clone)]
pub struct TerminalWizardDeps {
    /// The web wizard's: the environment, the module folder, the platform, the preflight and
    /// the Strada dependency host are the terminal wizard's too.
    pub wizard: WizardDeps,
    /// `console` and `readline`.
    pub terminal: Rc<dyn Terminal>,
    /// `process.exit`.
    pub exit: Rc<dyn Fn(i32)>,
    pub commands: Rc<dyn Commands>,
    /// The global `fetch`, for waiting until the web wizard answers.
    pub http: Http,
}

impl TerminalWizardDeps {
    pub fn process(env: Env, module_dir: String) -> Self {
        let wizard = WizardDeps::process(env.clone(), module_dir);
        let terminal = Rc::new(SystemTerminal::new(&env));
        Self {
            wizard,
            terminal,
            exit: Rc::new(|code| std::process::exit(code)),
            commands: Rc::new(SystemCommands),
            http: default_http(),
        }
    }

    fn env(&self, key: &str) -> Option<String> {
        self.wizard.env.borrow().get(key).cloned()
    }

    fn log(&self, text: &str) {
        self.terminal.log(text);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupMethod {
    Terminal,
    Web,
}

/// Asks for what `mode` leaves open and runs that setup. The web wizard is returned when it
/// saved the configuration.
pub async fn run_terminal_wizard(
    mode: Option<SetupMethod>,
    deps: &TerminalWizardDeps,
) -> Result<Option<SetupWizard>, TerminalWizardError> {
    let rl = Prompter::new(deps);
    let outcome = run(mode, deps, &rl).await;
    if let Err(error) = &outcome {
        rl.close();
        if error.to_string() == "Maximum retries exceeded." {
            deps.terminal
                .error("\nToo many invalid attempts. Please try again.");
            (deps.exit)(1);
        }
    }
    outcome
}

async fn run(
    mode: Option<SetupMethod>,
    deps: &TerminalWizardDeps,
    rl: &Prompter,
) -> Result<Option<SetupWizard>, TerminalWizardError> {
    let platform = deps.wizard.platform.as_str();
    deps.log("\n\u{1F989} Strada Brain Setup");
    deps.log(&"\u{2501}".repeat(30));
    deps.log("");

    let mut use_web_wizard = mode == Some(SetupMethod::Web);
    if mode.is_none() {
        deps.log("? Setup method:");
        deps.log("  1) Web Browser (recommended)");
        deps.log("  2) Terminal");
        deps.log(&format!(
            "     Tip: next time you can jump straight in with `{}`.",
            get_source_setup_command(platform, Some("web"))
        ));
        let method = rl.question("  Choose [1/2] (default: 1): ").await;
        use_web_wizard = trim(&method) != "2";
    }

    if use_web_wizard {
        if !ensure_web_setup_assets_ready(deps) {
            deps.log("  Unable to prepare the web setup bundle right now.");
            let answer = rl
                .question("  Continue with terminal setup instead? [Y/n]: ")
                .await;
            if sb_js::to_lower_case(trim(&answer)) == "n" {
                deps.log(&format!(
                    "\n  Fix the build issue and rerun `{}`.\n",
                    get_source_setup_command(platform, Some("web"))
                ));
                rl.close();
                return Ok(None);
            }
        } else {
            rl.close();
            let options = LaunchWebSetupWizardOptions::process(deps);
            let wizard = sb_rt::start(launch_web_setup_wizard(options)).await?;
            return Ok(Some(wizard));
        }
    }

    interview::run(deps, rl).await?;
    Ok(None)
}
