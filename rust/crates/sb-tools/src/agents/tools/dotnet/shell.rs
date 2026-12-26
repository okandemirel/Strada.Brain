//! `dotnet` through `shell_exec`: `dotnet build` and `dotnet test --no-build` judged against
//! the same record as `dotnet_build` and `dotnet_test`.

use std::future::ready;
use std::rc::Rc;

use sb_js::{JsError, JsString, path, to_lower_case};
use sb_rt::start;
use sb_security::security::shell_lexer::{ShellHazard, ShellLex, ShellOperator, lex_shell};

use super::ledger::{
    BuildTarget, Built, has_error_line, outstanding_failures, record_build, stale_bin_notice,
    workspace_key,
};
use super::runner::trimmed_units;
use crate::agents::tools::fsx;
use crate::agents::tools::js::{cwd as process_cwd, join};
use crate::agents::tools::shell_guard::{Carried, exec, fixed, group, lossy, test, units};

/// Options of `dotnet build|test` that take the next word as their value.
const DOTNET_VALUE_OPTIONS: [&str; 33] = [
    "-c",
    "--configuration",
    "-f",
    "--framework",
    "-o",
    "--output",
    "-r",
    "--runtime",
    "-v",
    "--verbosity",
    "-a",
    "--arch",
    "--os",
    "-s",
    "--source",
    "--settings",
    "--filter",
    "-l",
    "--logger",
    "--results-directory",
    "--collect",
    "-e",
    "--environment",
    "-d",
    "--diag",
    "--test-adapter-path",
    "--blame-crash-dump-type",
    "--blame-hang-dump-type",
    "--blame-hang-timeout",
    "--version-suffix",
    "--artifacts-path",
    "-p",
    "--property",
];

struct ShellDotnetCommand {
    verb: &'static str,
    /// Compiles first: `dotnet build`, and `dotnet test` without --no-build.
    builds: bool,
    /// Runs test DLLs as bin/ holds them.
    runs_built_tests: bool,
    target: BuildTarget,
    config: JsString,
}

fixed!(ASSIGNMENT, r"^[A-Za-z_]\w*=", "");
fixed!(ATTACHED, r"^(-{1,2}[^:=]+)[:=](.*)$", "");
fixed!(DLL, r"\.(?:dll|exe)$", "i");
fixed!(DOTNET, r"\bdotnet", "i");

fn program_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or_default();
    let lower = to_lower_case(base);
    match lower.strip_suffix(".exe") {
        Some(name) => name.to_owned(),
        None => lower,
    }
}

/// The `dotnet build|test|vstest` commands of a shell line run in `cwd`, keyed as
/// `dotnet_build` keys the same target, so either one clears the other's failure. `cd` moves
/// the directory the later commands run in.
async fn dotnet_commands_in(
    read: ShellLex,
    cwd: String,
    workspace: String,
    carried: Rc<Carried>,
) -> Result<Rc<Vec<ShellDotnetCommand>>, JsError> {
    let mut found = Vec::new();
    let mut dir = cwd;
    for words in &read.commands {
        let values: Vec<&str> = words.iter().map(|word| word.value.as_str()).collect();
        let mut at = 0;
        while let Some(value) = values.get(at) {
            if !test(&ASSIGNMENT, &units(value))? {
                break;
            }
            at += 1;
        }
        let name = program_name(values.get(at).copied().unwrap_or_default());
        if name == "cd" {
            let to = values
                .iter()
                .skip(at + 1)
                .find(|value| !value.starts_with('-') && to_lower_case(value) != "/d");
            if let Some(to) = to.filter(|to| !to.is_empty()) {
                dir = path::resolve(&[&dir, to], process_cwd);
            }
            continue;
        }
        let verb = match values.get(at + 1).copied() {
            Some("build") => "build",
            Some("test") => "test",
            Some("vstest") => "vstest",
            _ => continue,
        };
        if name != "dotnet" {
            continue;
        }
        let mut config = "Debug".to_owned();
        let mut target_word: Option<String> = None;
        let mut no_build = false;
        let rest = values.get(at + 2..).unwrap_or_default();
        let mut i = 0;
        while let Some(&word) = rest.get(i) {
            i += 1;
            if !word.starts_with('-') {
                target_word.get_or_insert_with(|| word.to_owned());
                continue;
            }
            if word == "--no-build" {
                no_build = true;
            }
            let word_units = units(word);
            let attached = exec(&ATTACHED, &word_units)?;
            let (option, value) = match &attached {
                Some(m) => {
                    let part = |n| lossy(&group(m, &word_units, n).unwrap_or_default());
                    (part(1), Some(part(2)))
                }
                None => {
                    let value = if DOTNET_VALUE_OPTIONS.contains(&word) {
                        let next = rest.get(i).map(|v| (*v).to_owned());
                        i += 1;
                        next
                    } else {
                        None
                    };
                    (word.to_owned(), value)
                }
            };
            if (option == "-c" || option == "--configuration")
                && let Some(value) = value.filter(|v| !v.is_empty())
            {
                config = value;
            }
        }
        let runs_dll = match &target_word {
            Some(word) => test(&DLL, &units(word))?,
            None => false,
        };
        let named = match &target_word {
            None => dir.clone(),
            Some(word) => path::resolve(&[&dir, word], process_cwd),
        };
        let real = ready(fsx::real_path(&carried.for_system(&named)))
            .await
            .unwrap_or(named);
        let mut target = BuildTarget {
            full_path: None,
            label: JsString::from("the project root"),
        };
        if target_word.is_some() || real != workspace {
            target.full_path = Some(carried.restore(&real));
            let label = match &target_word {
                Some(word) => word.clone(),
                None => path::relative(&workspace, &real, process_cwd),
            };
            target.label = carried.restore(&label);
        }
        found.push(ShellDotnetCommand {
            verb,
            builds: verb == "build" || (verb == "test" && !no_build && !runs_dll),
            runs_built_tests: verb == "vstest" || (verb == "test" && (no_build || runs_dll)),
            target,
            config: carried.restore(&config),
        });
    }
    Ok(Rc::new(found))
}

pub(crate) struct ShellDotnet {
    /// Why the line must not run at all: it would only test a stale bin/.
    pub refusal: Option<JsString>,
    workspace: String,
    read: ShellLex,
    commands: Rc<Vec<ShellDotnetCommand>>,
    first_runner: Option<usize>,
}

pub(crate) struct LineResult {
    pub exit_code: i32,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

impl ShellDotnet {
    /// Records the line's builds; returns the NOT MEASURED notice when it tested a stale bin/.
    pub(crate) async fn settle(
        self: Rc<Self>,
        result: LineResult,
    ) -> Result<Option<JsString>, JsError> {
        let output = format!("{}\n{}", result.stdout, result.stderr);
        // One exit status and one output for the whole line, so every build in it shares the
        // verdict: an error line or a timeout fails them all; only an all-`&&` line that
        // exited 0 proves each compiled.
        let read = &self.read;
        let unmasked = read.operators.iter().all(|&op| op == ShellOperator::And)
            && read.hazards.iter().all(|&h| h == ShellHazard::Redirection)
            && read.commands.iter().all(|words| !words.is_empty());
        let failed = result.timed_out
            || has_error_line(&output)?
            || (result.exit_code != 0
                && unmasked
                && (self.commands.iter().all(|c| c.verb == "build")
                    || trimmed_units(&output).is_empty()));
        let clean = !failed && result.exit_code == 0 && unmasked;
        if failed || clean {
            let built = Built {
                exit_code: result.exit_code,
                timed_out: result.timed_out,
                output: &output,
            };
            for c in self.commands.iter() {
                if c.builds {
                    record_build(
                        &self.workspace,
                        &format!("shell_exec dotnet {}", c.verb),
                        &c.target,
                        &c.config,
                        &built,
                        failed,
                    )?;
                }
            }
        }
        let after = if self.first_runner.is_some() {
            outstanding_failures(&self.workspace)
        } else {
            Vec::new()
        };
        Ok((!after.is_empty())
            .then(|| stale_bin_notice("Not measured: the tests this command ran read", &after)))
    }
}

/// Without this a failed `dotnet_build` followed by shell `dotnet test --no-build`, or a
/// failed shell build followed by `dotnet_test {no_build}`, read the stale DLL as PASSED.
/// `None` for a line with neither.
pub(crate) async fn shell_dotnet(
    command: Rc<Carried>,
    cwd: String,
    project_path: String,
) -> Result<Option<Rc<ShellDotnet>>, JsError> {
    if !test(&DOTNET, &units(&command.text))? {
        return Ok(None);
    }
    let workspace = start(workspace_key(project_path)).await;
    let read = lex_shell(&command.text, None)?;
    let commands = start(dotnet_commands_in(
        read.clone(),
        cwd,
        workspace.clone(),
        command.clone(),
    ))
    .await?;
    if commands.is_empty() {
        return Ok(None);
    }
    let first_runner = commands.iter().position(|c| c.runs_built_tests);
    let first_build = commands.iter().position(|c| c.builds);
    let before = outstanding_failures(&workspace);
    // A build earlier in the line may clear the record, so that line runs and is judged after.
    let refusal = first_runner
        .filter(|&runner| !before.is_empty() && first_build.is_none_or(|build| build > runner))
        .map(|_| {
            join(&[
                &JsString::from("$ "),
                &command.restore(&command.text),
                &JsString::from("\n\n"),
                &stale_bin_notice("Not run: this command tests", &before),
            ])
        });
    Ok(Some(Rc::new(ShellDotnet {
        refusal,
        workspace,
        read,
        commands,
        first_runner,
    })))
}
