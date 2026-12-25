//! `skills/bundled/github-utils`: pull request, issue and repository information through `gh`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::{JsString, trim_units};
use sb_proc::host::{Host, ProcError, refused_argument};
use sb_proc::utils::execFileNoThrow::{Outcome, exec_file_no_throw_with};
use sb_rt::{Task, start, yield_now};

use super::common::{concat, fail, ok, tool_declaration};

/// `execFileNoThrow(command, args, timeoutMs, undefined, { cwd })`.
pub type ExecFile = Rc<dyn Fn(&str, &[String], f64, Option<&str>) -> Task<Outcome>>;

/// [`ExecFile`] on a machine, whose `env` is `process.env`.
pub fn exec_on(host: Rc<dyn Host>) -> ExecFile {
    Rc::new(move |command, args, timeout_ms, cwd| {
        // No extra variables, but named: without them a child inherits the operating system's
        // environment and not `process.env`.
        exec_file_no_throw_with(
            host.clone(),
            command,
            args,
            Some(timeout_ms),
            Some(&[]),
            cwd,
        )
    })
}

fn is_quote(unit: u16) -> bool {
    unit == u16::from(b'"') || unit == u16::from(b'\'')
}

fn is_space(unit: u16) -> bool {
    trim_units(&[unit]).is_empty()
}

/// Splits an optional args string into tokens. Single and double quotes group words; nothing else
/// is interpreted. `None` when a quote is left open.
pub fn split_args(raw: Option<&Value>) -> Option<Vec<JsString>> {
    let Some(Value::String(raw)) = raw else {
        return Some(Vec::new());
    };
    let units = raw.units();
    let mut tokens = Vec::new();
    let mut current: Option<Vec<u16>> = None;
    let mut last_end = None;
    let mut at = 0;
    while let Some(&unit) = units.get(at) {
        if is_space(unit) {
            at += 1;
            continue;
        }
        let rest = units.get(at + 1..).unwrap_or_default();
        let (piece, end) = if is_quote(unit) {
            let close = rest.iter().position(|&u| u == unit)?;
            (rest.get(..close).unwrap_or_default(), at + close + 2)
        } else {
            let len = units
                .get(at..)
                .unwrap_or_default()
                .iter()
                .position(|&u| is_space(u) || is_quote(u))
                .unwrap_or(units.len() - at);
            (units.get(at..at + len).unwrap_or_default(), at + len)
        };
        // Adjacent pieces with no whitespace between them form one word (--label="a b").
        match current.as_mut() {
            Some(word) if last_end == Some(at) => word.extend_from_slice(piece),
            _ => {
                if let Some(word) = current.replace(piece.to_vec()) {
                    tokens.push(JsString::from_units(word));
                }
            }
        }
        last_end = Some(end);
        at = end;
    }
    tokens.extend(current.map(JsString::from_units));
    Some(tokens)
}

/// Long flag name and whether it takes a value, in the order the refusal lists them; short
/// aliases map onto these.
pub struct FlagSpec {
    pub flags: &'static [(&'static str, bool)],
    pub aliases: &'static [(&'static str, &'static str)],
}

const PR_STATUS_FLAGS: FlagSpec = FlagSpec {
    flags: &[
        ("--json", true),
        ("--jq", true),
        ("--template", true),
        ("--conflict-status", false),
    ],
    aliases: &[
        ("-q", "--jq"),
        ("-t", "--template"),
        ("-c", "--conflict-status"),
    ],
};
const ISSUE_LIST_FLAGS: FlagSpec = FlagSpec {
    flags: &[
        ("--json", true),
        ("--jq", true),
        ("--template", true),
        ("--limit", true),
        ("--state", true),
        ("--label", true),
        ("--assignee", true),
        ("--author", true),
        ("--mention", true),
        ("--milestone", true),
        ("--search", true),
    ],
    aliases: &[
        ("-q", "--jq"),
        ("-t", "--template"),
        ("-L", "--limit"),
        ("-s", "--state"),
        ("-l", "--label"),
        ("-a", "--assignee"),
        ("-A", "--author"),
        ("-m", "--milestone"),
        ("-S", "--search"),
    ],
};
const REPO_VIEW_FLAGS: FlagSpec = FlagSpec {
    flags: &[
        ("--json", true),
        ("--jq", true),
        ("--template", true),
        ("--branch", true),
    ],
    aliases: &[("-q", "--jq"), ("-t", "--template"), ("-b", "--branch")],
};

/// Checks `tokens` against `spec` and returns them as `--flag` or `--flag=value`, or why not.
pub fn filter_gh_args(tokens: &[JsString], spec: &FlagSpec) -> Result<Vec<JsString>, JsString> {
    let mut args = Vec::new();
    let mut rest = tokens.iter();
    while let Some(token) = rest.next() {
        let units = token.units();
        let long = units.starts_with(&[u16::from(b'-'), u16::from(b'-')]);
        let eq = long
            .then(|| units.iter().position(|&u| u == u16::from(b'=')))
            .flatten();
        let written = match eq {
            Some(eq) => JsString::from_units(units.get(..eq).unwrap_or_default().to_vec()),
            None => token.clone(),
        };
        let named = written.to_utf8().unwrap_or_default();
        let name = spec
            .aliases
            .iter()
            .find(|(alias, _)| *alias == named)
            .map_or(named.as_str(), |(_, name)| name);
        let Some(&(name, takes_value)) = spec.flags.iter().find(|(flag, _)| *flag == name) else {
            return Err(if units.first() == Some(&u16::from(b'-')) {
                let allowed: Vec<&str> = spec.flags.iter().map(|(flag, _)| *flag).collect();
                concat(&[
                    &"flag ".into(),
                    &written,
                    &format!(" is not allowed here (allowed: {})", allowed.join(", "))
                        .as_str()
                        .into(),
                ])
            } else {
                concat(&[
                    &"positional argument \"".into(),
                    token,
                    &"\" is not allowed; this tool reads the project's own repository".into(),
                ])
            });
        };
        if !takes_value {
            if eq.is_some() {
                return Err(concat(&[
                    &"flag ".into(),
                    &written,
                    &" takes no value".into(),
                ]));
            }
            args.push(name.into());
            continue;
        }
        let value = match eq {
            Some(eq) => Some(JsString::from_units(
                units.get(eq + 1..).unwrap_or_default().to_vec(),
            )),
            None => rest.next().cloned(),
        };
        let Some(value) = value else {
            return Err(concat(&[
                &"flag ".into(),
                &written,
                &" needs a value".into(),
            ]));
        };
        args.push(concat(&[&format!("{name}=").as_str().into(), &value]));
    }
    Ok(args)
}

fn start_error(error: ProcError) -> AppError {
    let mut out = AppError::new(error.to_string());
    out.name = error.name().to_owned();
    out.code = error.code().map(str::to_owned);
    out
}

/// Runs `gh <subcommand...> <filtered args>` in the project directory.
async fn run_gh(
    exec: ExecFile,
    subcommand: &'static [&'static str],
    input: Object,
    spec: &'static FlagSpec,
    context: ToolContext,
    when_empty: &'static str,
) -> Result<ToolExecutionResult, AppError> {
    let words: Vec<&str> = subcommand
        .iter()
        .copied()
        .filter(|s| !s.starts_with('-'))
        .collect();
    let label = format!("gh {}", words.join(" "));
    let Some(tokens) = split_args(input.get("args")) else {
        return Ok(fail(format!("{label}: unterminated quote in args")));
    };
    let filtered = match filter_gh_args(&tokens, spec) {
        Ok(args) => args,
        Err(error) => {
            return Ok(fail(concat(&[
                &format!("{label}: ").as_str().into(),
                &error,
            ])));
        }
    };
    // The project's repository, not whatever the process was started in.
    let cwd = Some(context.project_path.as_str()).filter(|p| !p.is_empty());
    let args: Vec<JsString> = subcommand
        .iter()
        .map(|&s| s.into())
        .chain(filtered)
        .collect();
    if let Some(refused) = refused_argument(&args) {
        return Err(start_error(refused));
    }
    let args: Vec<String> = args.iter().map(JsString::to_string_lossy).collect();
    let result = exec("gh", &args, 15_000.0, cwd)
        .await
        .map_err(start_error)?;
    if result.exit_code != 0 {
        let said = if result.stderr.is_empty() {
            &result.stdout
        } else {
            &result.stderr
        };
        return Ok(fail(concat(&[
            &format!("{label} failed (exit {}): ", result.exit_code)
                .as_str()
                .into(),
            said,
        ])));
    }
    Ok(if result.stdout.is_empty() {
        ok(when_empty)
    } else {
        ok(result.stdout)
    })
}

/// `return runGh(…)` from an async function: the caller waits two turns more.
async fn handed_on(
    run: impl Future<Output = Result<ToolExecutionResult, AppError>> + 'static,
) -> Result<ToolExecutionResult, AppError> {
    let result = start(run).await;
    yield_now().await;
    yield_now().await;
    result
}

struct PrStatus(ExecFile);
struct IssueList(ExecFile);
struct RepoView(ExecFile);

#[async_trait::async_trait(?Send)]
impl IToolBase for PrStatus {
    tool_declaration!(
        "gh_pr_status",
        "Show the status of pull requests related to the current branch of the project using the GitHub CLI.",
        r#"{"type":"object","properties":{"args":{"type":"string","description":"Optional extra flags for `gh pr status`: --json, --jq, --template, --conflict-status"}},"required":[]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        handed_on(run_gh(
            self.0.clone(),
            &["pr", "status"],
            input,
            &PR_STATUS_FLAGS,
            context,
            "",
        ))
        .await
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for IssueList {
    tool_declaration!(
        "gh_issue_list",
        "List open issues for the project's repository using the GitHub CLI.",
        r#"{"type":"object","properties":{"args":{"type":"string","description":"Optional extra flags for `gh issue list`: --limit, --state, --label, --assignee, --author, --mention, --milestone, --search, --json, --jq, --template"}},"required":[]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        handed_on(run_gh(
            self.0.clone(),
            &["issue", "list", "--limit", "10"],
            input,
            &ISSUE_LIST_FLAGS,
            context,
            "No open issues.",
        ))
        .await
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for RepoView {
    tool_declaration!(
        "gh_repo_view",
        "View repository information for the project's repository using the GitHub CLI.",
        r#"{"type":"object","properties":{"args":{"type":"string","description":"Optional extra flags for `gh repo view`: --branch, --json, --jq, --template"}},"required":[]}"#
    );

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        handed_on(run_gh(
            self.0.clone(),
            &["repo", "view"],
            input,
            &REPO_VIEW_FLAGS,
            context,
            "",
        ))
        .await
    }
}

impl ITool for PrStatus {}
impl ITool for IssueList {}
impl ITool for RepoView {}

pub fn tools(exec: &ExecFile) -> Vec<Rc<dyn ITool>> {
    vec![
        Rc::new(PrStatus(exec.clone())),
        Rc::new(IssueList(exec.clone())),
        Rc::new(RepoView(exec.clone())),
    ]
}
