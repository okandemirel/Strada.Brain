//! The command table of `src/index.ts` (lines 1-496) and the part of commander 12 that reads it:
//! a program with positional options that has options, subcommands and an action of its own.
//! What follows a command name is read by [`sb_values::cli`].

use sb_values::cli::{
    self, Argument, Command, Flag, OptionValue, Outcome, Stream, Widths, action_program_help,
    suggest_similar,
};

use crate::core::launcher::RootLaunchOptions;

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

/// A command of its own, without subcommands. `name` is what help shows (`kill|stop`).
const fn leaf(name: &'static str, description: &'static str, options: &'static [Flag]) -> Command {
    Command {
        name,
        description,
        arguments: &[] as &[Argument],
        options,
        commands: &[],
    }
}

/// The text of `CHANNEL_DEFAULTS.SUPPORTED_TYPES.join(", ")`, checked against it by a test.
macro_rules! channel_help {
    ($use:literal) => {
        concat!(
            "Channel to use",
            $use,
            ": web, telegram, discord, cli, slack, teams (or several, e.g. web,telegram)"
        )
    };
}

// Commander shows a boolean option's default in the description; `--channel` has a value.
pub const START: Command = leaf(
    "start",
    "Start Strada Brain",
    &[
        valued("--channel", "<type>", Some("web"), false, channel_help!("")),
        flag("--daemon", "Enable daemon heartbeat mode (default: false)"),
    ],
);
pub const CLI: Command = leaf(
    "cli",
    "Start Strada Brain in CLI mode (for local testing)",
    &[],
);
pub const STATUS: Command = leaf(
    "status",
    "Show local runtime status for this Strada install",
    &[],
);
pub const KILL: Command = leaf(
    "kill|stop",
    "Stop local Strada runtime processes for this install",
    &[flag(
        "--force",
        "Use SIGKILL immediately instead of graceful shutdown (default: false)",
    )],
);
pub const RESTART: Command = leaf(
    "restart",
    "Restart Strada Brain for this install",
    &[
        valued(
            "--channel",
            "<type>",
            None,
            false,
            channel_help!(" after restart"),
        ),
        flag("--daemon", "Enable daemon heartbeat mode after restart"),
        flag(
            "--force",
            "Use SIGKILL immediately instead of graceful shutdown (default: false)",
        ),
    ],
);
pub const SUPERVISE: Command = leaf(
    "supervise",
    "Run Strada Brain as an always-on supervisor with auto-restart",
    &[valued(
        "--channel",
        "<type>",
        Some("web"),
        false,
        channel_help!(""),
    )],
);
pub const SYNC: Command = leaf(
    "sync",
    "Validate and sync Brain's Strada.Core API knowledge against source",
    &[
        valued(
            "--core-path",
            "<path>",
            None,
            true,
            "Path to Strada.Core source directory",
        ),
        flag(
            "--dry-run",
            "Show drift report without applying changes (default: false)",
        ),
        flag(
            "--apply",
            "Apply auto-generated API updates (default: false)",
        ),
        flag("--json", "Output the drift report as JSON (default: false)"),
        valued(
            "--max-drift-score",
            "<score>",
            None,
            false,
            "Fail if drift score exceeds this integer threshold",
        ),
        flag(
            "--fail-on-warnings",
            "Fail if any drift warnings are detected (default: false)",
        ),
    ],
);
pub const SETUP: Command = leaf(
    "setup",
    "Interactive setup wizard for first-time configuration",
    &[
        flag(
            "--web",
            "Launch the browser wizard directly (default: false)",
        ),
        flag(
            "--terminal",
            "Use the terminal wizard directly (default: false)",
        ),
    ],
);
pub const DOCTOR: Command = leaf(
    "doctor",
    "Check install, build, config, and embedding readiness",
    &[],
);
pub const ASSETS_LOCAL_SETUP: Command = leaf(
    "assets-local-setup",
    "Install free open-weights generation models (2D/3D) this device supports",
    &[
        valued(
            "--model",
            "<id>",
            None,
            false,
            "Install a specific catalog model",
        ),
        flag(
            "--all-supported",
            "Install every model this device supports",
        ),
    ],
);
pub const UNITY_LINK: Command = leaf(
    "unity-link",
    "Link your Unity account for Asset Store access (one-time sign-in dialog, then fully headless)",
    &[],
);
pub const UPDATE: Command = leaf(
    "update",
    "Check for and apply updates",
    &[flag("--check", "Only check for updates, do not apply")],
);
pub const UNINSTALL: Command = leaf(
    "uninstall",
    "Remove installed bare-command bindings and optionally purge Strada runtime state",
    &[
        flag(
            "--purge-config",
            "Also remove Strada runtime files and source-checkout generated artifacts for a zero-install rerun (default: false)",
        ),
        flag(
            "--force",
            "With --purge-config in a source checkout, delete without asking (default: false)",
        ),
    ],
);
pub const VERSION_INFO: Command = leaf("version-info", "Show version and update status", &[]);

/// The program's options, in the order help lists them. `-V, --version` is read by name.
const ROOT_OPTIONS: &[Flag] = &[
    flag("-V, --version", "output the version number"),
    flag("--daemon", "Run the selected launch target in daemon mode"),
    flag(
        "--web",
        "Open or resume Strada through the local web channel",
    ),
    flag(
        "--terminal",
        "Open Strada in the terminal (or use terminal setup if not configured)",
    ),
    flag("--cli", "Open Strada in the interactive CLI"),
    flag("--telegram", "Start the Telegram channel directly"),
    flag("--discord", "Start the Discord channel directly"),
    flag("--slack", "Start the Slack channel directly"),
    flag("--teams", "Start the Teams channel directly"),
];

/// The commands other modules define, after those of `index.ts` itself.
fn groups() -> [&'static Command; 4] {
    [
        &sb_config::preset_cli::PRESET_COMMAND,
        &crate::daemon::daemon_cli::DAEMON_COMMAND,
        &crate::skills::skill_cli::SKILL_COMMAND,
        &crate::learning::ledger_cli::LEARNING_COMMAND,
    ]
}

/// What the root help lists for a command: its name, its description, and whether it has
/// options.
fn listed() -> Vec<(&'static str, &'static str, bool)> {
    let metrics = &crate::metrics::metrics_cli::METRICS_COMMAND;
    let cross = &crate::metrics::metrics_cli::CROSS_SESSION_COMMAND;
    [
        &START,
        &CLI,
        &STATUS,
        &KILL,
        &RESTART,
        &SUPERVISE,
        metrics,
        cross,
        &SYNC,
        &SETUP,
        &DOCTOR,
        &ASSETS_LOCAL_SETUP,
        &UNITY_LINK,
        &UPDATE,
        &UNINSTALL,
        &VERSION_INFO,
    ]
    .into_iter()
    .chain(groups())
    .map(|c| (c.name, c.description, !c.options.is_empty()))
    .collect()
}

/// `strada --help`.
pub fn program_help(width: usize) -> String {
    // The listing needs only whether a command has options, and owns nothing of it.
    const ANY: &[Flag] = &[flag("", "")];
    let commands: Vec<Command> = listed()
        .into_iter()
        .map(|(name, description, options)| {
            leaf(name, description, if options { ANY } else { &[] })
        })
        .collect();
    let program = Command {
        name: "strada",
        description: "AI-powered Unity development assistant for Strada.Core projects",
        arguments: &[],
        options: ROOT_OPTIONS,
        commands: commands.leak(),
    };
    action_program_help(&program, width)
}

/// The name a command line gives a command by, and its canonical one. `kill` has an alias.
fn command_name(arg: &str) -> Option<&'static str> {
    if arg == "kill" || arg == "stop" {
        return Some("kill");
    }
    listed()
        .into_iter()
        .map(|(name, ..)| name)
        .find(|name| *name == arg && !name.contains('|'))
}

#[derive(Debug)]
pub enum Parsed {
    /// Help, the version, or a command line that cannot be read.
    Exit {
        stream: Stream,
        text: String,
        code: u8,
    },
    /// No command: the root action.
    Root(RootLaunchOptions),
    /// A command of `index.ts`, by its canonical name, with what it was given.
    Own {
        name: &'static str,
        flags: Vec<&'static str>,
        values: Vec<(&'static str, String)>,
    },
    /// A command another module reads: its name and what follows it.
    Module {
        name: &'static str,
        argv: Vec<String>,
    },
}

fn own(name: &str) -> Option<&'static Command> {
    Some(match name {
        "start" => &START,
        "cli" => &CLI,
        "status" => &STATUS,
        "kill" => &KILL,
        "restart" => &RESTART,
        "supervise" => &SUPERVISE,
        "sync" => &SYNC,
        "setup" => &SETUP,
        "doctor" => &DOCTOR,
        "assets-local-setup" => &ASSETS_LOCAL_SETUP,
        "unity-link" => &UNITY_LINK,
        "update" => &UPDATE,
        "uninstall" => &UNINSTALL,
        "version-info" => &VERSION_INFO,
        _ => return None,
    })
}

/// What the program reads of its own: its options up to a command, `parseOptions`.
struct Program {
    flags: Vec<&'static str>,
    operands: Vec<String>,
    unknown: Vec<String>,
}

fn is_option(arg: &str) -> bool {
    arg.strip_prefix('-').is_some_and(|rest| !rest.is_empty())
}

/// `None` when `-V` or `--version` was read: commander prints the version there and then.
fn read_program(argv: &[String]) -> Option<Program> {
    let mut read = Program {
        flags: Vec::new(),
        operands: Vec::new(),
        unknown: Vec::new(),
    };
    let mut to_unknown = false;
    let mut args = argv.iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            if to_unknown {
                read.unknown.push(arg.clone());
                read.unknown.extend(args.cloned());
            } else {
                read.operands.extend(args.cloned());
            }
            break;
        }
        if is_option(arg) {
            // A short option with more behind it, `-Vx`, is that option and the rest.
            if arg == "--version" || arg.starts_with("-V") {
                return None;
            }
            if let Some(found) = ROOT_OPTIONS.iter().find(|f| f.long == arg) {
                read.flags.push(found.long);
                continue;
            }
            to_unknown = true;
        }
        // Positional options: everything after a command is the command's.
        if read.operands.is_empty() && read.unknown.is_empty() && command_name(arg).is_some() {
            read.operands.push(arg.clone());
            read.unknown.extend(args.cloned());
            break;
        }
        if to_unknown {
            read.unknown.push(arg.clone());
        } else {
            read.operands.push(arg.clone());
        }
    }
    Some(read)
}

fn error(text: String) -> Parsed {
    Parsed::Exit {
        stream: Stream::Stderr,
        text: format!("{text}\n"),
        code: 1,
    }
}

fn root_unknown(arg: &str) -> Parsed {
    let suggestion = if arg.starts_with("--") {
        let mut candidates: Vec<&str> = ROOT_OPTIONS
            .iter()
            .map(|f| {
                if f.value.is_none() && f.long.starts_with("-V") {
                    "--version"
                } else {
                    f.long
                }
            })
            .collect();
        candidates.push("--help");
        suggest_similar(arg, &candidates)
    } else {
        String::new()
    };
    error(format!("error: unknown option '{arg}'{suggestion}"))
}

/// Reads the arguments that follow the program name. `version` is that of `package.json`.
pub fn parse(argv: &[String], version: &str, widths: Widths) -> Parsed {
    let Some(read) = read_program(argv) else {
        return Parsed::Exit {
            stream: Stream::Stdout,
            text: format!("{version}\n"),
            code: 0,
        };
    };
    if let Some(name) = read.operands.first().and_then(|o| command_name(o)) {
        // Operands a `--` left behind the name are arguments, whatever they look like.
        let rest = read.operands.get(1..).unwrap_or_default();
        let sub: Vec<String> = if rest.is_empty() {
            read.unknown
        } else {
            std::iter::once("--".to_owned())
                .chain(rest.iter().cloned())
                .chain(read.unknown)
                .collect()
        };
        let Some(command) = own(name) else {
            return Parsed::Module { name, argv: sub };
        };
        return match cli::dispatch(&["strada"], command, &sub, widths) {
            Outcome::Exit { stream, text, code } => Parsed::Exit { stream, text, code },
            Outcome::Action { flags, values, .. } => Parsed::Own {
                name,
                flags,
                values,
            },
        };
    }
    if read.unknown.iter().any(|a| a == "-h" || a == "--help") {
        let width = widths.stdout.filter(|&w| w > 0).map_or(80, usize::from);
        return Parsed::Exit {
            stream: Stream::Stdout,
            text: program_help(width),
            code: 0,
        };
    }
    if let Some(first) = read.unknown.first() {
        return root_unknown(first);
    }
    let has = |long| read.flags.contains(&long);
    Parsed::Root(RootLaunchOptions {
        daemon: has("--daemon").then_some(true),
        web: has("--web"),
        terminal: has("--terminal"),
        cli: has("--cli"),
        telegram: has("--telegram"),
        discord: has("--discord"),
        slack: has("--slack"),
        teams: has("--teams"),
    })
}

#[cfg(test)]
mod tests {
    use sb_values::common::constants::CHANNEL_DEFAULTS;

    #[test]
    fn the_channel_help_names_every_supported_type() {
        let joined: Vec<&str> = CHANNEL_DEFAULTS
            .supported_types
            .iter()
            .map(|t| t.as_str())
            .collect();
        assert!(
            channel_help!("").contains(&format!(": {} (or", joined.join(", "))),
            "{joined:?}"
        );
    }
}
