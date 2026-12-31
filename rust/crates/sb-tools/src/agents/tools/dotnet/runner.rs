//! How `dotnet` is run, and what `dotnet_build` and `dotnet_test` read of their input alike.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::JsString;
use sb_js::json::Object;
use sb_proc::agents::tools::shell_env_policy::build_shell_env;
use sb_proc::host::Host;
use sb_proc::utils::process_runner::{Outcome, RunOptions, run_process_with};
use sb_rt::{AbortSignal, Task};
use sb_security::security::path_guard::{PathApi, ValidatePathOptions, normalize_tool_path_input};

use super::ledger::BuildTarget;
use crate::agents::tools::js::{self, fail, truthy};
use crate::agents::tools::shell_guard::{Carried, fixed, test, units};

pub(crate) const BUILD_TIMEOUT_MS: f64 = 120_000.0; // 2 minutes
pub(crate) const TEST_TIMEOUT_MS: f64 = 300_000.0; // 5 minutes

/// `{ ...process.env }` as the child is given it by `buildShellEnv`.
pub(crate) fn shell_env(host: &dyn Host) -> Vec<(String, String)> {
    let source: Vec<(String, Option<String>)> = host
        .env()
        .into_iter()
        .map(|(key, value)| (key, Some(value)))
        .collect();
    build_shell_env(&source, &[]).env
}

pub(crate) fn run(
    host: Rc<dyn Host>,
    command: &str,
    args: Vec<String>,
    cwd: &str,
    timeout_ms: f64,
    signal: Option<AbortSignal>,
) -> Task<Outcome> {
    // Default-deny environment, as for shell_exec: build and test run the project's own
    // MSBuild targets and test code. English whatever the machine's UI language.
    let mut env = shell_env(&*host);
    for (key, value) in [
        ("DOTNET_CLI_TELEMETRY_OPTOUT", "1"),
        ("DOTNET_NOLOGO", "1"),
        ("DOTNET_CLI_UI_LANGUAGE", "en"),
    ] {
        match env.iter_mut().find(|(held, _)| held == key) {
            Some((_, held)) => value.clone_into(held),
            None => env.push((key.to_owned(), value.to_owned())),
        }
    }
    run_process_with(
        host,
        RunOptions {
            command: command.to_owned(),
            args,
            cwd: cwd.to_owned(),
            timeout_ms,
            env: Some(env.into_iter().map(|(k, v)| (k, Some(v))).collect()),
            max_output: None,
            signal,
        },
    )
}

fixed!(CONFIGURATION, r"^[A-Za-z][\w.-]{0,63}$", "");

/// The `-c` value: a configuration NAME.
fn configuration_arg(input: &Object) -> Result<Option<String>, AppError> {
    let config = match js::member(input, "configuration") {
        None => JsString::from("Debug"),
        Some(sb_js::json::Value::String(s)) => s.clone(),
        Some(_) => return Ok(None),
    };
    let valid = test(&CONFIGURATION, config.units()).map_err(js::js_error)?;
    Ok(valid.then(|| config.to_string_lossy()))
}

pub(crate) const CONFIGURATION_ERROR: &str =
    "Error: 'configuration' must be a build configuration name such as Debug or Release";

/// The project and configuration both tools read: their arguments so far, the target and the
/// configuration, or the refusal to answer with. Awaited directly, as the code is inline in
/// the original.
pub(crate) async fn project_and_configuration(
    verb: &str,
    input: &Object,
    context: &ToolContext,
) -> Result<Result<(Vec<String>, BuildTarget, String), ToolExecutionResult>, AppError> {
    let mut args = vec![verb.to_owned()];
    let mut target = BuildTarget {
        full_path: None,
        label: JsString::from("the project root"),
    };
    if truthy(input.get("project")) {
        let project = Carried::new(&js::string_member(input, "project", "")?);
        let relative = match normalize_tool_path_input(
            &context.project_path,
            &project.text,
            PathApi::native(),
        ) {
            Ok(relative) => relative,
            Err(error) => return Ok(Err(fail(format!("Error: {error}").as_str()))),
        };
        let check = js::validate(
            &context.project_path,
            &project.for_system(&relative),
            ValidatePathOptions::default(),
        )
        .await?;
        if !check.valid {
            return Ok(Err(fail(
                format!("Error: {}", js::refusal(&check)).as_str(),
            )));
        }
        args.push(check.full_path.clone());
        target.full_path = Some(JsString::from(check.full_path.as_str()));
        target.label = project.restore(&relative);
    }

    let Some(config) = configuration_arg(input)? else {
        return Ok(Err(fail(CONFIGURATION_ERROR)));
    };
    args.push("-c".to_owned());
    args.push(config.clone());
    Ok(Ok((args, target, config)))
}

pub(crate) fn trimmed_units(text: &str) -> Vec<u16> {
    sb_js::trim_units(&units(text)).to_vec()
}
