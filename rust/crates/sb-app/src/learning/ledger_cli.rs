//! `learning/ledger-cli.ts`, `strada learning …`: the ledger's commands. The CLI opens
//! `learning.db` itself, the way `strada metrics` and `strada cross-session` do.

use sb_config::preset_cli::Console;
use sb_js::number::{parse_float, parse_int};
use sb_learning::learning::ledger::{
    CoverageOptions, LedgerOptions, SuspectOptions, build_instinct_ledger, exposure_coverage,
    find_suspect_guidance, render_exposure_coverage, render_ledger_entry, render_suspects,
    retire_guidance, search_guidance,
};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_values::cli::{self, Argument, Command, Flag, OptionValue, Widths};

use crate::command_io::{Invocation, Io, Thrown};
use crate::storage_world::StorageWorld;

use super::ledger_json;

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

const fn arg(name: &'static str) -> Argument {
    Argument {
        name,
        required: true,
    }
}

const JSON: Flag = flag("--json", "Output as JSON");

const LEARNING: &[Command] = &[
    leaf(
        "suspects",
        "Guidance still in effect that carries evidence against it (most suspect first)",
        &[],
        &[
            valued("--limit", "<n>", Some("10"), false, "How many to list"),
            flag(
                "--include-retired",
                "Also list retired rules (to check nothing still carries them)",
            ),
            JSON,
        ],
    ),
    leaf(
        "search",
        "Find guidance by a substring of its name, trigger or action",
        &[arg("text")],
        &[
            valued("--limit", "<n>", Some("20"), false, "How many to list"),
            JSON,
        ],
    ),
    leaf(
        "coverage",
        "How much of the guidance this installation shows is ever judged (the misfire measurement's denominator)",
        &[],
        &[
            valued(
                "--since-days",
                "<n>",
                None,
                false,
                "Only exposures shown in the last N days (default: everything on record)",
            ),
            JSON,
        ],
    ),
    leaf(
        "ledger",
        "The whole record for one piece of guidance: origin, evidence, runs, status changes, effect",
        &[arg("instinctId")],
        &[
            valued(
                "--runs",
                "<n>",
                Some("50"),
                false,
                "How many influenced runs to load",
            ),
            JSON,
        ],
    ),
    leaf(
        "retire",
        "Stop a piece of guidance having an effect, and print the ledger that proves it stopped",
        &[arg("instinctId")],
        &[
            valued(
                "--reason",
                "<text>",
                None,
                true,
                "Why it is being retired (recorded in the lifecycle log)",
            ),
            valued("--actor", "<who>", Some("cli"), false, "Who is retiring it"),
            flag(
                "--quarantine",
                "Quarantine instead of deprecate: it must never come back",
            ),
            JSON,
        ],
    ),
];

/// The `learning` command and everything below it.
pub const LEARNING_COMMAND: Command = Command {
    name: "learning",
    description: "Audit the learning ledger: where guidance came from, what it has done, and retire it",
    arguments: &[],
    options: &[],
    commands: LEARNING,
};

/// Runs `strada learning <argv>` and returns the exit code. Must run inside `sb_rt`.
pub fn run(
    argv: &[String],
    widths: Widths,
    console: &mut Console<'_>,
    world: &StorageWorld<'_>,
) -> u8 {
    let mut io = Io::new(console);
    let invocation = match io.parsed(cli::dispatch(&["strada"], &LEARNING_COMMAND, argv, widths)) {
        Ok(invocation) => invocation,
        Err(code) => return code,
    };
    match action(&invocation, world, &mut io) {
        Ok(()) => io.finish(Ok(())),
        // `process.exit(1)`: what has no room is lost.
        Err(message) => {
            io.error(&message);
            1
        }
    }
}

/// Opens `learning.db` the way the other read-only commands do.
fn with_learning_storage<T>(
    world: &StorageWorld<'_>,
    run: impl FnOnce(&LearningStorage) -> Result<T, Thrown>,
) -> Result<T, Thrown> {
    let config = world
        .load_config()
        .map_err(|error| format!("Configuration error: {error}"))?;
    let storage = world.learning_storage(&config)?;
    storage.initialize().map_err(|e| e.to_string())?;
    let result = run(&storage);
    // `finally`: a failure to close replaces what the action threw.
    storage.close().map_err(|e| e.to_string())?;
    result
}

/// `Number.parseInt(value ?? fallback, 10)`, which must be a positive number.
fn positive_count(invocation: &Invocation, long: &str, fallback: &str) -> Result<f64, Thrown> {
    let given = invocation.value(long);
    let count = parse_int(given.unwrap_or(fallback), 10);
    if !count.is_finite() || count <= 0.0 {
        return Err(format!(
            "{long} must be a positive number, got \"{}\"",
            given.unwrap_or(fallback)
        ));
    }
    Ok(count)
}

/// `value.slice(0, 120)`, lossy where the cut splits a pair, as the terminal writes it.
fn head(value: &sb_js::JsString) -> String {
    value.slice(0, Some(120)).to_string_lossy()
}

fn action(
    invocation: &Invocation,
    world: &StorageWorld<'_>,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let json = invocation.flag("--json");
    match invocation.command.as_str() {
        "learning suspects" => {
            let limit = positive_count(invocation, "--limit", "10")?;
            let include_retired = invocation.flag("--include-retired").then_some(true);
            let rows = with_learning_storage(world, |storage| {
                find_suspect_guidance(
                    storage,
                    SuspectOptions {
                        limit: Some(limit),
                        now: None,
                        include_retired,
                    },
                )
                .map_err(|e| e.to_string())
            })?;
            if json {
                io.print_json(&ledger_json::suspects(&rows))
            } else {
                io.log(
                    &render_suspects(&rows)
                        .map_err(|e| e.to_string())?
                        .to_string_lossy(),
                );
                Ok(())
            }
        }
        "learning search" => {
            let limit = positive_count(invocation, "--limit", "20")?;
            let text = invocation.argument(0);
            let rows = with_learning_storage(world, |storage| {
                search_guidance(storage, &text.into(), Some(limit)).map_err(|e| e.to_string())
            })?;
            if json {
                return io.print_json(&ledger_json::matches(&rows));
            }
            if rows.is_empty() {
                io.log(&format!("No guidance matches \"{text}\"."));
                return Ok(());
            }
            for row in &rows {
                let confidence =
                    sb_js::number::to_fixed(row.confidence, 3).map_err(|e| e.message)?;
                io.log(&format!(
                    "{}  [{}, {confidence}]  {}",
                    row.id,
                    row.status,
                    row.name.to_string_lossy()
                ));
                io.log(&format!("    when: {}", head(&row.trigger)));
                io.log(&format!("    then: {}", head(&row.action)));
            }
            io.log(&format!(
                "\n{} match(es). Full record: strada learning ledger <id>",
                rows.len()
            ));
            Ok(())
        }
        "learning coverage" => {
            let since_ms = match invocation.value("--since-days") {
                Some(given) => {
                    let days = parse_float(given);
                    if !days.is_finite() || days <= 0.0 {
                        return Err(format!(
                            "--since-days must be a positive number, got \"{given}\""
                        ));
                    }
                    Some(sb_rt::date_now() - days * 86_400_000.0)
                }
                None => None,
            };
            // The retained window is part of the answer: rows older than it are swept.
            let retention_days =
                sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG.exposure_retention_days;
            let coverage = with_learning_storage(world, |storage| {
                exposure_coverage(
                    storage,
                    CoverageOptions {
                        since_ms,
                        now: None,
                        retention_days: Some(retention_days),
                    },
                )
                .map_err(|e| e.to_string())
            })?;
            if json {
                io.print_json(&ledger_json::coverage(&coverage))
            } else {
                io.log(&render_exposure_coverage(&coverage).map_err(|e| e.to_string())?);
                Ok(())
            }
        }
        "learning ledger" => {
            let run_limit = positive_count(invocation, "--runs", "50")?;
            let id = invocation.argument(0);
            let entry = with_learning_storage(world, |storage| {
                build_instinct_ledger(
                    storage,
                    id,
                    LedgerOptions {
                        run_limit: Some(run_limit),
                        now: None,
                    },
                )
                .map_err(|e| e.to_string())
            })?;
            let Some(entry) = entry else {
                return Err(format!(
                    "No guidance with id {id}. Find it with: strada learning search <text>"
                ));
            };
            if json {
                io.print_json(&ledger_json::entry(&entry))
            } else {
                io.log(
                    &render_ledger_entry(&entry)
                        .map_err(|e| e.to_string())?
                        .to_string_lossy(),
                );
                Ok(())
            }
        }
        "learning retire" => retire(invocation, world, io),
        _ => Ok(()),
    }
}

fn retire(
    invocation: &Invocation,
    world: &StorageWorld<'_>,
    io: &mut Io<'_, '_>,
) -> Result<(), Thrown> {
    let reason = sb_js::trim(invocation.value("--reason").unwrap_or_default()).to_owned();
    if reason.is_empty() {
        return Err("--reason must not be empty: the ledger records why it was retired".to_owned());
    }
    let actor = invocation.value("--actor").unwrap_or("cli");
    let quarantine = invocation.flag("--quarantine").then_some(true);
    let id = invocation.argument(0);
    let result = with_learning_storage(world, |storage| {
        retire_guidance(storage, id, reason.as_str(), actor, quarantine, None)
            .map_err(|e| e.to_string())
    })?;
    if invocation.flag("--json") {
        io.print_json(&ledger_json::retired(&result))?;
    } else {
        let what = if result.ok { "Retired" } else { "NOT retired" };
        io.log(&format!("{what}: {}", result.detail));
        if let Some(entry) = &result.entry {
            io.log("");
            io.log(
                &render_ledger_entry(entry)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy(),
            );
        }
    }
    if !result.ok {
        io.exit_code = 1;
    }
    Ok(())
}
