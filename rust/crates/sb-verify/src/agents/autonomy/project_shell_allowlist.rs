//! `agents/autonomy/project-shell-allowlist.ts`: the deterministic project-scoped shell
//! allowlist consulted BEFORE the LLM shell reviewer.
//!
//! A match overrides a reviewer rejection, so it must be earned by the WHOLE line: every rule
//! sees the command as the shared shell lexer reads it, one invocation or a `|` pipeline whose
//! every stage is checked. A line with anything else in it is not matched.

use sb_js::JsError;
use sb_js::path::{self, win32};
use sb_log::runtime_paths::safe_current_working_directory;
use sb_security::agents::tools::shell_exec::{
    redirect_source_project_path, redirect_source_working_directory,
};
use sb_security::security::dm_policy::destructive_shell_flag;
use sb_security::security::path_guard::PathApi;
use sb_security::security::shell_lexer::{ShellOperator, ShellWord, plain_commands};

use crate::text::exists;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectShellAllowlistMatch {
    /// Human-readable rule that approved the command.
    pub rule: &'static str,
}

fn cwd() -> String {
    safe_current_working_directory("/")
}

/// The calls of a `path.PlatformPath`: a drive-letter or UNC root reads as Windows on any host.
fn resolve(paths: PathApi, parts: &[&str]) -> String {
    match paths {
        PathApi::Posix => path::resolve(parts, cwd),
        PathApi::Win32 => win32::resolve(parts, cwd),
    }
}

fn relative(paths: PathApi, from: &str, to: &str) -> String {
    match paths {
        PathApi::Posix => path::relative(from, to, cwd),
        PathApi::Win32 => win32::relative(from, to, cwd),
    }
}

fn is_absolute(paths: PathApi, p: &str) -> bool {
    match paths {
        PathApi::Posix => path::is_absolute(p),
        PathApi::Win32 => win32::is_absolute(p),
    }
}

fn normalize(paths: PathApi, p: &str) -> String {
    match paths {
        PathApi::Posix => path::normalize(p),
        PathApi::Win32 => win32::normalize(p),
    }
}

struct Scope {
    /// The root as given, and its real path when that differs.
    names: Vec<String>,
    /// Where the shell runs the line: the root, or `working_directory` under it.
    cwd: String,
    paths: PathApi,
}

fn paths_for(root: &str) -> Result<PathApi, JsError> {
    Ok(if re!(r"^[A-Za-z]:[\\/]|^\\\\", "").test(root)? {
        PathApi::Win32
    } else {
        PathApi::Posix
    })
}

/// `realpathSync.native`.
fn real_path(p: &str) -> Option<String> {
    std::fs::canonicalize(p)
        .ok()
        .map(|real| real.to_string_lossy().into_owned())
}

fn names_for(root: &str) -> Vec<String> {
    match real_path(root) {
        Some(real) if real != root => vec![root.to_owned(), real],
        // A root this host cannot resolve is known by the name it was given.
        _ => vec![root.to_owned()],
    }
}

/// True when the absolute `target` is the root or under it, by one of the root's names.
fn within(target: &str, names: &[String], paths: PathApi) -> bool {
    let sep = match paths {
        PathApi::Posix => "/",
        PathApi::Win32 => "\\",
    };
    names.iter().any(|name| {
        let rel = relative(paths, name, target);
        rel.is_empty()
            || (!is_absolute(paths, &rel) && rel != ".." && !rel.starts_with(&format!("..{sep}")))
    })
}

/// True when `candidate`, resolved where the shell runs, stays inside the root.
fn inside(candidate: &str, scope: &Scope) -> bool {
    within(
        &resolve(scope.paths, &[&scope.cwd, candidate]),
        &scope.names,
        scope.paths,
    )
}

/// The directory `shell_exec` runs the line in; `None` outside the root.
fn working_directory_of(
    requested: &str,
    source_root: Option<&str>,
    root: &str,
    names: &[String],
    paths: PathApi,
) -> Option<String> {
    if requested.is_empty() {
        return Some(root.to_owned());
    }
    let redirected = redirect_source_working_directory(requested, source_root, root, paths);
    let lexical = resolve(paths, &[root, &redirected]);
    // Not on disk: known by its name.
    let cwd = real_path(&lexical).unwrap_or(lexical);
    within(&cwd, names, paths).then_some(cwd)
}

/// The pieces of a word that can name a path: `--out=x`, `-p:x`, `a,b`; a drive colon stays
/// whole.
fn path_pieces(text: &str) -> Result<Vec<String>, JsError> {
    let piece = re!(r"[A-Za-z]:[^:]*|[^:]+", "g");
    let mut out = Vec::new();
    for part in text.split(['=', ',', ';']) {
        out.extend(
            piece
                .all(part)?
                .into_iter()
                .filter_map(|m| m.groups.into_iter().next().flatten()),
        );
    }
    Ok(out)
}

/// A word as cmd.exe passes it: `^` escapes the next character, quotes are dropped, `\` is
/// literal.
fn cmd_view(word: &ShellWord) -> Result<String, JsError> {
    let unescaped = re!(r"\^(.)", "g").replace(&word.raw, "$1")?;
    Ok(unescaped.replace('"', ""))
}

/// An argument that reads or writes only inside the project.
fn bounded_word(word: &ShellWord, scope: &Scope) -> Result<bool, JsError> {
    // Only $PWD may expand.
    if word.expands.iter().any(|name| name != "PWD") {
        return Ok(false);
    }
    // A glob that can begin with `-` can expand to an option, and a `.`-led glob component can
    // match `..`.
    if word.glob
        && (re!(r"^[-*?[]", "").test(&word.value)?
            || re!(r"(?:^|[\\/])\.[^\\/]*[*?[]", "").test(&word.value)?)
    {
        return Ok(false);
    }
    let pwd = re!(r"\$\{PWD\}|\$PWD(?!\w)", "g");
    for view in [word.value.clone(), cmd_view(word)?] {
        for piece in path_pieces(&pwd.replace(&view, &scope.cwd)?)? {
            if !inside(&piece, scope) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

struct OptionSpec {
    /// Short flags that take no value.
    flags: &'static str,
    /// Short flags that take a value: the rest of the cluster, or the next word.
    valued: &'static str,
    /// Long options refused, under any abbreviation GNU getopt accepts.
    denied_long: &'static [&'static str],
    max_operands: Option<usize>,
}

/// GNU-style options checked against a whitelist of short flags.
fn options_allowed(args: &[String], spec: &OptionSpec) -> bool {
    let mut operands = 0;
    let mut k = 0;
    while let Some(arg) = args.get(k) {
        if arg == "--" {
            operands += args.len() - k - 1;
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or("");
            if spec.denied_long.iter().any(|d| d.starts_with(name)) {
                return false;
            }
        } else if matches!(arg.as_bytes(), [b'-', _, ..]) {
            let mut flags = arg.chars().skip(1).peekable();
            while let Some(flag) = flags.next() {
                if spec.valued.contains(flag) {
                    if flags.peek().is_none() {
                        k += 1;
                    }
                    break;
                }
                if !spec.flags.contains(flag) {
                    return false;
                }
            }
        } else {
            operands += 1;
        }
        k += 1;
    }
    spec.max_operands.is_none_or(|max| operands <= max)
}

/// awk that only prints.
fn awk_only_prints(args: &[String]) -> Result<bool, JsError> {
    let attached = re!(r"^-[Fv].", "");
    let mut k = 0;
    while let Some(arg) = args.get(k) {
        if arg == "-F" || arg == "-v" {
            k += 1;
        } else if !attached.test(arg)? {
            if arg.starts_with('-') {
                return Ok(false);
            }
            return Ok(!re!(r"system|getline|ENVIRON|PROCINFO|[|>@]", "").test(arg)?);
        }
        k += 1;
    }
    Ok(false)
}

fn none_match(args: &[String], pattern: crate::re::Pattern) -> Result<bool, JsError> {
    for arg in args {
        if pattern.test(arg)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Read-only programs, each with the check that keeps it read-only. `None` for a program that is
/// not one. `env` and `printenv` are not here, nor `tree` or `date`.
fn read_only_check(program: &str, args: &[String]) -> Result<Option<bool>, JsError> {
    let allowed = match program {
        "ls" | "cat" | "head" | "tail" | "grep" | "egrep" | "fgrep" | "wc" | "cut" | "tr"
        | "basename" | "dirname" | "realpath" | "pwd" | "echo" | "printf" | "stat" | "du"
        | "df" | "diff" | "cmp" | "md5" | "md5sum" | "shasum" | "sha1sum" | "sha256sum"
        | "which" | "true" | "test" => true,
        // `file -C` compiles a magic file and writes it out.
        "file" => {
            none_match(args, re!(r"^--c", ""))? && none_match(args, re!(r"^-[A-Za-z]*C", ""))?
        }
        // `rg --pre` / `--hostname-bin` run a program of the caller's choosing.
        "rg" => none_match(args, re!(r"^--(?:pre|hostname-bin)(?:=|$)", ""))?,
        // find's action family deletes, runs programs or writes files.
        "find" => none_match(
            args,
            re!(
                r"^-(?:delete|exec|execdir|ok|okdir|fprint|fprint0|fprintf|fls)$",
                ""
            ),
        )?,
        // `sort -o` writes a file and `--compress-program` runs one.
        "sort" => options_allowed(
            args,
            &OptionSpec {
                flags: "bcCdfghiMmnRrsuVz",
                valued: "ktS",
                denied_long: &["output", "compress-program", "temporary-directory"],
                max_operands: None,
            },
        ),
        // uniq's second operand is an OUTPUT file.
        "uniq" => options_allowed(
            args,
            &OptionSpec {
                flags: "cdDiuz",
                valued: "fsw",
                denied_long: &[],
                max_operands: Some(1),
            },
        ),
        "awk" => awk_only_prints(args)?,
        _ => return Ok(None),
    };
    Ok(Some(allowed))
}

const INSPECT_VERBS: [&str; 8] = [
    "md5",
    "md5sum",
    "shasum",
    "sha1sum",
    "sha256sum",
    "file",
    "stat",
    "wc",
];

/// One program invocation: its words as the shell will pass them.
type Invocation = [ShellWord];

fn program_of(stage: &Invocation) -> &str {
    stage.first().map_or("", |w| w.value.as_str())
}

fn arg_values(stage: &Invocation) -> Vec<String> {
    stage.iter().skip(1).map(|w| w.value.clone()).collect()
}

fn read_only_stage(stage: &Invocation) -> Result<bool, JsError> {
    Ok(read_only_check(program_of(stage), &arg_values(stage))? == Some(true))
}

/// Is this the Unity editor binary, at an install location, for the project's platform?
fn is_unity_editor(program: &str, scope: &Scope) -> Result<bool, JsError> {
    let installed = match scope.paths {
        PathApi::Win32 => re!(
            r"^[A-Za-z]:\\Program Files\\Unity\\Hub\\Editor\\[^\\]+\\Editor\\Unity\.exe$",
            "i"
        )
        .test(program)?,
        PathApi::Posix => {
            re!(
                r"^\/Applications\/Unity\/\S*\/Unity\.app\/Contents\/MacOS\/Unity$",
                ""
            )
            .test(program)?
                // Unity Hub's Linux layout and the CI images' /opt/unity.
                || re!(
                    r"^(?:\/home\/[^/\s]+|\/root)\/Unity\/Hub\/Editor\/[^/\s]+\/Editor\/Unity$|^\/opt\/unity\/Editor\/Unity$",
                    ""
                )
                .test(program)?
        }
    };
    Ok(installed && normalize(scope.paths, program) == program)
}

/// dotnet build/test options that take a value.
const DOTNET_VALUED: [&str; 10] = [
    "-c",
    "--configuration",
    "-f",
    "--framework",
    "-v",
    "--verbosity",
    "-r",
    "--runtime",
    "-a",
    "--arch",
];

/// dotnet flags from a whitelist. `MSBuild`'s own switches are not on it.
fn dotnet_args_allowed(verb: &str, args: &[String]) -> Result<bool, JsError> {
    let msbuild = re!(r"^\/[A-Za-z]+(?::|$)", "");
    let switches = re!(
        r"^(?:--?nologo|--no-restore|--no-build|--no-incremental|--no-dependencies|--?tl(?::(?:on|off|auto))?)$",
        "i"
    );
    let shape = re!(r"^(--?[A-Za-z-]+)(?:[=:](.*))?$", "");
    let mut k = 0;
    while let Some(arg) = args.get(k) {
        if arg.starts_with('@') || msbuild.test(arg)? {
            return Ok(false);
        }
        if arg.starts_with('-') && !switches.test(arg)? {
            let option = shape.exec(arg)?;
            let group = |i| option.as_ref().and_then(|m| crate::re::group(m, i));
            let name = sb_js::to_lower_case(&group(1).unwrap_or_default());
            let test_only = name == "--filter" || name == "--logger";
            let valued = DOTNET_VALUED.contains(&name.as_str()) || name == "--os";
            if !valued && !(test_only && verb == "test") {
                return Ok(false);
            }
            if group(2).is_none() {
                k += 1;
            }
        }
        k += 1;
    }
    Ok(true)
}

const GIT_READ_VERBS: [&str; 7] = [
    "status",
    "diff",
    "log",
    "show",
    "rev-parse",
    "ls-files",
    "blame",
];

/// A branch or ref name: not an option, not `.`/`..`, no path traversal.
fn is_git_ref(arg: &str) -> Result<bool, JsError> {
    re!(r"^(?![-./])(?!.*\.\.)(?!.*[./]$)(?!.*\.lock$)[\w./-]+$", "").test(arg)
}

/// `git branch` that only lists.
fn git_branch_lists(args: &[String]) -> Result<bool, JsError> {
    let list_flag = re!(
        r"^(?:--list|-a|--all|-r|--remotes|-v|-vv|--verbose|--show-current|-i|--ignore-case|--no-color|--color(?:=\w+)?|--no-column|--column(?:=[\w,]+)?|--sort=.+|--format=.*|--(?:no-)?(?:contains|merged)(?:=.+)?|--points-at(?:=.+)?)$",
        ""
    );
    let lists = re!(r"^--(?:list|(?:no-)?(?:contains|merged)|points-at)", "");
    let takes_next = re!(r"^--(?:(?:no-)?(?:contains|merged)|points-at)$", "");
    let mut listing = false;
    let mut k = 0;
    while let Some(arg) = args.get(k) {
        k += 1;
        if !arg.starts_with('-') {
            if !listing {
                return Ok(false);
            }
            continue;
        }
        if !list_flag.test(arg)? {
            return Ok(false);
        }
        if lists.test(arg)? {
            listing = true;
        }
        if takes_next.test(arg)? {
            k += 1;
        }
    }
    Ok(true)
}

/// `git merge` of one branch, with only the flags that choose how the merge commit is made.
fn git_merge_integrates(args: &[String]) -> Result<bool, JsError> {
    let flag = re!(r"^(?:--no-ff|--ff-only|--no-edit|-m.+|--message=.*)$", "");
    let mut refs = 0;
    let mut k = 0;
    while let Some(arg) = args.get(k) {
        if arg == "-m" {
            k += 1;
        } else if !flag.test(arg)? {
            if !is_git_ref(arg)? {
                return Ok(false);
            }
            refs += 1;
        }
        k += 1;
    }
    Ok(refs == 1)
}

/// `git checkout <branch>`. A name that exists where git resolves the pathspec is left to the
/// reviewer.
fn git_checkout_switches(args: &[String], scope: &Scope) -> Result<bool, JsError> {
    let [name] = args else { return Ok(false) };
    if !is_git_ref(name)? {
        return Ok(false);
    }
    Ok(!exists(&resolve(scope.paths, &[&scope.cwd, name])))
}

type Rule = fn(&[Vec<ShellWord>], &Scope) -> Result<bool, JsError>;

/// Exactly one stage, for the rules that take a single invocation.
fn only(stages: &[Vec<ShellWord>]) -> Option<&Invocation> {
    match stages {
        [stage] if !stage.is_empty() => Some(stage),
        _ => None,
    }
}

fn unity_batchmode(stages: &[Vec<ShellWord>], scope: &Scope) -> Result<bool, JsError> {
    // ONE Unity invocation whose every path stays inside the project.
    let Some(stage) = only(stages) else {
        return Ok(false);
    };
    // Under a Windows root cmd.exe runs the line, and it reads `\` literally.
    let mut words = Vec::new();
    for word in stage {
        words.push(match scope.paths {
            PathApi::Win32 => cmd_view(word)?,
            PathApi::Posix => word.value.clone(),
        });
    }
    let Some((program, flags)) = words.split_first() else {
        return Ok(false);
    };
    let has = |flag: &str| flags.iter().any(|f| f == flag);
    if !is_unity_editor(program, scope)? || !has("-batchmode") {
        return Ok(false);
    }
    // One of the three bounded purposes: open-and-quit, run tests, run a method.
    if !has("-quit") && !has("-runTests") && !has("-executeMethod") {
        return Ok(false);
    }
    // The project it touches must be THIS project.
    let project = flags
        .iter()
        .position(|f| f == "-projectPath")
        .and_then(|at| flags.get(at + 1));
    let Some(project) = project else {
        return Ok(false);
    };
    // $PWD is the project only when the shell runs at its root.
    let opened = if project == "$PWD" || project == "${PWD}" {
        &scope.cwd
    } else {
        project
    };
    Ok(is_absolute(scope.paths, opened)
        && scope
            .names
            .iter()
            .any(|name| relative(scope.paths, name, opened).is_empty()))
}

fn dotnet_in_project(stages: &[Vec<ShellWord>], _scope: &Scope) -> Result<bool, JsError> {
    let Some(stage) = only(stages) else {
        return Ok(false);
    };
    let verb = stage.get(1).map_or("", |w| w.value.as_str());
    if program_of(stage) != "dotnet" || !matches!(verb, "build" | "test" | "vstest") {
        return Ok(false);
    }
    let args = arg_values(stage);
    dotnet_args_allowed(verb, args.get(1..).unwrap_or_default())
}

fn inspection(stages: &[Vec<ShellWord>], _scope: &Scope) -> Result<bool, JsError> {
    // The arguments were bounded to the project before any rule ran.
    let Some(stage) = only(stages) else {
        return Ok(false);
    };
    Ok(INSPECT_VERBS.contains(&program_of(stage)) && read_only_stage(stage)?)
}

/// A pipeline whose every stage is a read-only inspection command cannot change anything.
fn inspection_pipeline(stages: &[Vec<ShellWord>], _scope: &Scope) -> Result<bool, JsError> {
    if stages.is_empty() {
        return Ok(false);
    }
    for stage in stages {
        if !read_only_stage(stage)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn git_in_project(stages: &[Vec<ShellWord>], scope: &Scope) -> Result<bool, JsError> {
    let Some(stage) = only(stages) else {
        return Ok(false);
    };
    if program_of(stage) != "git" {
        return Ok(false);
    }
    // The subcommand comes first: global options can run programs.
    let all = arg_values(stage);
    let Some((verb, args)) = all.split_first() else {
        return Ok(false);
    };
    if GIT_READ_VERBS.contains(&verb.as_str()) {
        return none_match(args, re!(r"^--(?:ou(?!rs$)|ext-diff)", ""));
    }
    match verb.as_str() {
        "branch" => git_branch_lists(args),
        "merge" => git_merge_integrates(args),
        "checkout" => git_checkout_switches(args, scope),
        _ => Ok(false),
    }
}

const RULES: [(&str, Rule); 5] = [
    (
        "unity-batchmode (build/test/run the current project headlessly)",
        unity_batchmode,
    ),
    ("dotnet build/test inside the project", dotnet_in_project),
    ("read-only file inspection (hash/stat/file/wc)", inspection),
    (
        "read-only inspection pipeline (ls/cat/grep/head/tail/find/wc/sort…)",
        inspection_pipeline,
    ),
    (
        "git inspection + in-project integration (merge/checkout, no force, no push)",
        git_in_project,
    ),
];

/// The matching rule when the command is pre-approved without an LLM review; `None` when it must
/// go to the reviewer.
///
/// `project_root` is where the command runs: under a workspace lease, the lease. `source_root` is
/// the project the lease was cut from. `working_directory` is `shell_exec`'s input of that name.
///
/// # Errors
///
/// The `RangeError` of a line nested deeper than Node's stack.
pub fn match_project_scoped_allowlist(
    requested: &str,
    project_root: Option<&str>,
    source_root: Option<&str>,
    working_directory: &str,
) -> Result<Option<ProjectShellAllowlistMatch>, JsError> {
    let Some(project_root) = project_root.filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    if sb_js::trim(requested).is_empty() {
        return Ok(None);
    }
    let command = redirect_source_project_path(requested, source_root, project_root);
    // Nothing destructive_shell_flag names or suspects is pre-approved.
    if destructive_shell_flag(&command, None)?.is_some() {
        return Ok(None);
    }
    let names = names_for(project_root);
    let paths = paths_for(project_root)?;
    let Some(cwd) =
        working_directory_of(working_directory, source_root, project_root, &names, paths)
    else {
        return Ok(None);
    };
    let scope = Scope { names, cwd, paths };
    let cmd = cfg!(windows) || scope.paths == PathApi::Win32;
    let Some(stages) = plain_commands(sb_js::trim(&command), &[ShellOperator::Pipe], Some(cmd))?
    else {
        return Ok(None);
    };
    // The program itself is named literally; every argument stays in the project.
    for stage in &stages {
        let Some((program, args)) = stage.split_first() else {
            return Ok(None);
        };
        if !program.expands.is_empty() || program.glob {
            return Ok(None);
        }
        for word in args {
            if !bounded_word(word, &scope)? {
                return Ok(None);
            }
        }
    }
    for (name, matches) in RULES {
        // A malformed rule must never block the review pipeline.
        if matches(&stages, &scope).unwrap_or(false) {
            return Ok(Some(ProjectShellAllowlistMatch { rule: name }));
        }
    }
    Ok(None)
}
