//! `core/launcher.ts`: which channel `strada` opens, and the menu that asks.

use std::rc::Rc;

use sb_js::{to_lower_case, trim};
use sb_log::runtime_paths::Env;
use sb_rt::{Task, start};
use sb_values::channels::channel_spec::{
    describe_channel_spec, format_channel_spec, is_valid_channel_spec, parse_channel_spec,
};
use sb_values::common::constants::{CHANNEL_DEFAULTS, SupportedChannelType};

/// A channel type, or several joined by commas: "web,telegram".
pub type ChannelSpec = String;

#[derive(Clone, Copy, Debug, Default)]
pub struct RootLaunchOptions {
    pub daemon: Option<bool>,
    pub web: bool,
    pub terminal: bool,
    pub cli: bool,
    pub telegram: bool,
    pub discord: bool,
    pub slack: bool,
    pub teams: bool,
}

#[derive(Clone, Debug)]
pub struct LauncherMenuContext {
    pub default_channel: ChannelSpec,
    pub web_port: f64,
    pub dashboard_port: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherAction {
    Start {
        channel_type: ChannelSpec,
        daemon_mode: bool,
    },
    Setup,
    Doctor,
    Exit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherMenuEntry {
    pub key: String,
    pub label: String,
    pub detail: Option<String>,
    pub action: LauncherAction,
}

pub fn get_configured_default_channel(env: &Env) -> ChannelSpec {
    let default = || CHANNEL_DEFAULTS.default_type.as_str().to_owned();
    let raw = env.get("DEFAULT_CHANNEL").map(|v| to_lower_case(trim(v)));
    let Some(raw) = raw.filter(|v| !v.is_empty()) else {
        return default();
    };
    // "web,telegram" is a valid default: both channels boot behind one hub.
    if is_valid_channel_spec(Some(&raw)) {
        return format_channel_spec(&parse_channel_spec(Some(&raw)));
    }
    default()
}

pub fn resolve_quick_launch_action(options: RootLaunchOptions) -> Option<LauncherAction> {
    use SupportedChannelType as C;
    let flags = [
        (options.web, C::Web),
        (options.terminal, C::Cli),
        (options.cli, C::Cli),
        (options.telegram, C::Telegram),
        (options.discord, C::Discord),
        (options.slack, C::Slack),
        (options.teams, C::Teams),
    ];
    let mut selected = Vec::new();
    for (set, channel) in flags {
        if set && !selected.contains(&channel) {
            selected.push(channel);
        }
    }
    (!selected.is_empty()).then(|| LauncherAction::Start {
        channel_type: format_channel_spec(&selected),
        daemon_mode: options.daemon.unwrap_or(false),
    })
}

pub fn build_launcher_menu(context: &LauncherMenuContext) -> Vec<LauncherMenuEntry> {
    let mut entries: Vec<LauncherMenuEntry> = Vec::new();
    let mut add = |label: String, detail: Option<String>, action: LauncherAction| {
        entries.push(LauncherMenuEntry {
            key: (entries.len() + 1).to_string(),
            label,
            detail,
            action,
        });
    };
    let start = |channel: &str| LauncherAction::Start {
        channel_type: channel.to_owned(),
        daemon_mode: false,
    };
    let web_port = sb_js::number::number_to_string(context.web_port);
    let dashboard_port = sb_js::number::number_to_string(context.dashboard_port);
    let members = parse_channel_spec(Some(&context.default_channel));
    let has = |channel| members.contains(&channel);

    add(
        format!(
            "Open configured default channel ({})",
            describe_channel_spec(&context.default_channel)
        ),
        Some(if has(SupportedChannelType::Web) {
            format!("Starts Strada on http://127.0.0.1:{web_port}")
        } else {
            "Uses the DEFAULT_CHANNEL from your saved setup".to_owned()
        }),
        start(&context.default_channel),
    );
    if !has(SupportedChannelType::Web) {
        add(
            "Open local web dashboard".to_owned(),
            Some(format!(
                "Starts local web access on http://127.0.0.1:{web_port} (dashboard {dashboard_port})"
            )),
            start("web"),
        );
    }
    if !has(SupportedChannelType::Cli) {
        add(
            "Start interactive CLI chat".to_owned(),
            Some("Best choice when you want to stay in the terminal".to_owned()),
            start("cli"),
        );
    }
    add(
        "Open setup / reconfigure".to_owned(),
        Some("Launch the setup chooser again".to_owned()),
        LauncherAction::Setup,
    );
    add(
        "Run doctor".to_owned(),
        Some("Verify build artifacts, config validity, and embedding readiness".to_owned()),
        LauncherAction::Doctor,
    );
    add("Exit".to_owned(), None, LauncherAction::Exit);
    entries
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum PromptError {
    /// `ABORT_ERR`: Ctrl+C or Ctrl+D at the prompt.
    #[error("Aborted with Ctrl+C")]
    Aborted,
    #[error("{0}")]
    Other(String),
}

/// The terminal the menu is shown on: `console.log` and `rl.question`. Input that ends without
/// a line never settles the question, as `readline` does not.
pub trait Prompt {
    fn print(&self, line: &str);
    fn question(&self, prompt: &str) -> Task<Result<String, PromptError>>;
    fn close(&self);
}

#[derive(Debug, thiserror::Error, Clone)]
pub enum LauncherError {
    #[error("Maximum launcher retries exceeded.")]
    Retries,
    #[error("{0}")]
    Prompt(String),
}

pub fn prompt_launcher_action(
    context: &LauncherMenuContext,
    terminal: Rc<dyn Prompt>,
) -> Task<Result<LauncherAction, LauncherError>> {
    let entries = build_launcher_menu(context);
    let channel = describe_channel_spec(&context.default_channel);
    start(async move {
        let outcome = async {
            terminal.print("\nStrada Launcher");
            terminal.print("===============");
            terminal.print(&format!("Default channel: {channel}"));
            terminal.print("Choose how you want to open Strada on this machine:\n");
            for entry in &entries {
                terminal.print(&format!("{}) {}", entry.key, entry.label));
                if let Some(detail) = &entry.detail {
                    terminal.print(&format!("   {detail}"));
                }
            }
            for _ in 0..3 {
                let question = format!("\nChoose [1-{}] (default: 1): ", entries.len());
                let answer = terminal.question(&question).await?;
                let answer = trim(&answer);
                let key = if answer.is_empty() { "1" } else { answer };
                if let Some(selected) = entries.iter().find(|e| e.key == key) {
                    terminal.print("");
                    return Ok(Some(selected.action.clone()));
                }
                terminal.print("Please choose one of the listed options.");
            }
            Ok(None)
        }
        .await;
        let result = match outcome {
            Ok(Some(action)) => Ok(action),
            Ok(None) => Err(LauncherError::Retries),
            Err(PromptError::Aborted) => {
                terminal.print("");
                Ok(LauncherAction::Exit)
            }
            Err(PromptError::Other(message)) => Err(LauncherError::Prompt(message)),
        };
        terminal.close();
        result
    })
}
