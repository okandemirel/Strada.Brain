//! `daemon/daemon-cli.ts`, the `strada daemon …` commands as a shell runs them: each reaches the
//! running runtime over its dashboard API. This module is the command table; the other modules
//! are the client, the job wait, the response schemas and the printers.
//!
//! The original's other half, for a command run inside the runtime, has no caller and is not
//! here ([W10-03]).

mod client;
mod commands;
mod jobs;
mod render;
mod resolvers;
mod wire;

use std::rc::Rc;

use sb_config::preset_cli::Console;
use sb_instance::core::daemon_dashboard_client::{
    DashboardClientResolution, OperatorClientResolution,
};
use sb_rt::Task;
use sb_values::cli::{self, Argument, Command, Flag, OptionValue, Widths};

pub use jobs::{Interrupt, JobWaitOptions, ProgressStream};
pub use resolvers::{ClientWorld, client_deps};

use crate::command_io::Io;

/// `getDashboardClient`, `getOperatorClient` and `jobWait` of `registerDaemonCommands`.
#[derive(Default)]
pub struct DaemonCliDeps {
    pub dashboard: Option<Rc<dyn Fn() -> DashboardClientResolution>>,
    pub operator: Option<Rc<dyn Fn() -> Task<OperatorClientResolution>>>,
    pub job_wait: JobWaitOptions,
}

const fn arg(name: &'static str) -> Argument {
    Argument {
        name,
        required: true,
    }
}

const fn flag(long: &'static str, description: &'static str) -> Flag {
    Flag {
        long,
        description,
        value: None,
    }
}

const fn valued(
    long: &'static str,
    placeholder: &'static str,
    default: Option<&'static str>,
    mandatory: bool,
    description: &'static str,
) -> Flag {
    Flag {
        long,
        description,
        value: Some(OptionValue {
            placeholder,
            default,
            mandatory,
        }),
    }
}

const fn leaf(
    name: &'static str,
    description: &'static str,
    arguments: &'static [Argument],
    options: &'static [Flag],
) -> Command {
    Command {
        name,
        description,
        arguments,
        options,
        commands: &[],
    }
}

const fn group(
    name: &'static str,
    description: &'static str,
    commands: &'static [Command],
) -> Command {
    Command {
        name,
        description,
        arguments: &[],
        options: &[],
        commands,
    }
}

const NAME: &[Argument] = &[arg("name")];
const ID: &[Argument] = &[arg("id")];
const JSON_TABLE: &[Flag] = &[flag("--json", "Output as JSON instead of table")];
const JSON: &[Flag] = &[flag("--json", "Output as JSON")];
const LIMIT_20: Flag = valued(
    "--limit",
    "<n>",
    Some("20"),
    false,
    "Number of entries to show",
);

const AGENT_BUDGET: &[Command] = &[leaf(
    "set",
    "Set per-agent budget cap (USD)",
    &[arg("id"), arg("amount")],
    &[],
)];

const AGENT: &[Command] = &[
    leaf("list", "List all agent sessions", &[], JSON),
    leaf("status", "Show detailed agent status", ID, JSON),
    leaf(
        "stop",
        "Stop an agent session",
        ID,
        &[flag("--force", "Hard stop (close memory immediately)")],
    ),
    leaf("start", "Resume a stopped agent", ID, &[]),
    group("budget", "Agent budget management", AGENT_BUDGET),
];

const DAEMON: &[Command] = &[
    leaf(
        "status",
        "Show daemon heartbeat state, triggers, budget, and pending approvals",
        &[],
        &[],
    ),
    leaf(
        "trigger",
        "Fire a named trigger now, through the same gates as a scheduled fire",
        NAME,
        &[],
    ),
    leaf(
        "reset",
        "Reset circuit breaker for a named trigger to CLOSED",
        NAME,
        &[],
    ),
    leaf(
        "audit",
        "Show recent approval/denial decisions",
        &[],
        &[LIMIT_20],
    ),
    leaf(
        "approve",
        "Approve a pending approval (e.g. a deployment proposal)",
        ID,
        &[],
    ),
    leaf("deny", "Deny a pending approval", ID, &[]),
    leaf("config", "Show all daemon settings", &[], &[]),
    group(
        "budget",
        "Budget management commands",
        &[leaf("reset", "Clear the budget counter", &[], &[])],
    ),
    leaf(
        "digest",
        "Send an immediate digest to the active channel",
        &[],
        &[flag(
            "--dry-run",
            "Format digest and print to stdout instead of sending",
        )],
    ),
    leaf(
        "notifications",
        "Show recent notification history",
        &[],
        &[
            valued("--level", "<level>", None, false, "Filter by urgency level"),
            LIMIT_20,
        ],
    ),
    leaf(
        "notify",
        "Send a test notification",
        &[],
        &[
            valued(
                "--level",
                "<level>",
                None,
                true,
                "Urgency level (silent, low, medium, high, critical)",
            ),
            valued("--message", "<message>", None, true, "Notification message"),
        ],
    ),
    leaf(
        "memory:decay-status",
        "Show memory decay status per tier",
        &[],
        JSON_TABLE,
    ),
    leaf(
        "chain:status",
        "Show tool chain resilience status",
        &[],
        JSON_TABLE,
    ),
    group("agent", "Multi-agent management commands", AGENT),
    leaf(
        "delegation:history",
        "Show delegation audit log entries",
        &[],
        &[
            LIMIT_20,
            valued("--type", "<type>", None, false, "Filter by delegation type"),
            flag("--json", "Output as JSON"),
        ],
    ),
    leaf(
        "delegation:stats",
        "Show aggregate delegation statistics",
        &[],
        JSON,
    ),
    leaf(
        "delegation:watch",
        "Show currently active delegations",
        &[],
        &[],
    ),
    leaf(
        "delegation:tier",
        "Set runtime tier override for a delegation type",
        &[arg("type"), arg("tier")],
        &[],
    ),
    leaf(
        "memory:consolidation-status",
        "Show memory consolidation status per tier",
        &[],
        JSON_TABLE,
    ),
    leaf(
        "memory:consolidation-preview",
        "Dry-run showing clusters, similarity scores, estimated cost",
        &[],
        JSON_TABLE,
    ),
    leaf(
        "memory:consolidate",
        "Manually trigger memory consolidation",
        &[],
        &[flag("--force", "Bypass idle check")],
    ),
    leaf(
        "memory:consolidation-undo",
        "Undo a consolidation by restoring originals and removing summary",
        &[arg("logId")],
        &[],
    ),
    leaf(
        "deploy:status",
        "Show current deployment state, circuit breaker, last readiness check",
        &[],
        JSON_TABLE,
    ),
    leaf(
        "deploy:history",
        "Show recent deployment history",
        &[],
        &[
            valued(
                "--limit",
                "<n>",
                Some("10"),
                false,
                "Number of entries to show",
            ),
            flag("--json", "Output as JSON instead of table"),
        ],
    ),
    leaf(
        "deploy:check",
        "Run deployment readiness check",
        &[],
        &[
            flag("--execute", "If ready, propose deployment"),
            flag(
                "--force",
                "Skip interactive confirmation (for scripted use)",
            ),
        ],
    ),
    leaf(
        "job",
        "Show a memory:consolidate or deploy:check job started from a shell",
        ID,
        &[],
    ),
];

/// The `daemon` command and everything below it.
pub const DAEMON_COMMAND: Command = group("daemon", "Daemon management commands", DAEMON);

/// Runs `strada daemon <argv>` and returns the exit code.
pub async fn run(
    argv: &[String],
    widths: Widths,
    console: &mut Console<'_>,
    deps: &DaemonCliDeps,
) -> u8 {
    let tty = widths.stderr.is_some();
    let mut io = Io::new(console);
    let invocation = match io.parsed(cli::dispatch(&["strada"], &DAEMON_COMMAND, argv, widths)) {
        Ok(invocation) => invocation,
        Err(code) => return code,
    };
    let ended = commands::action(&invocation, deps, tty, &mut io).await;
    io.finish(ended)
}
