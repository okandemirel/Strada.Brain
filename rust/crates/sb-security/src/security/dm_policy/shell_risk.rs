//! Which shell commands name a destructive act, and which reach a remote or rewrite history.

use sb_js::jsre::RegExp;
use sb_js::{DepthGuard, JsError, to_lower_case};
use sb_values::common::launcher_guidance::process_platform;

use crate::re::{fixed, test, units};
use crate::security::shell_lexer::{
    ShellHazard, ShellLex, ShellOperator, ShellWord, holds_cmd_expansion, lex_shell,
};

/// Why a command was flagged: it names a destructive act, or has a shape that could carry one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestructiveShellFlag {
    Action,
    Shape,
}

use DestructiveShellFlag::{Action, Shape};

type Flag = Option<DestructiveShellFlag>;
/// Every git invocation found: its subcommand and what follows it.
type SeeGit<'a> = dyn FnMut(&str, &[String]) -> Result<(), JsError> + 'a;

/// Wrappers call each other without bound in the original, which overflows at about this
/// many (2,734 `sudo`, 3,101 `nohup`, measured on Node 26.15.0).
const WRAPPER_DEPTH: usize = 2734;

const DESTRUCTIVE_PROGRAMS: &[&str] = &[
    "rm",
    "unlink",
    "shred",
    "truncate",
    "dd",
    "del",
    "erase",
    "format",
    "remove-item",
    "shutdown",
    "reboot",
    "halt",
    "poweroff",
];
const SHELL_PROGRAMS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "csh",
    "tcsh",
    "pwsh",
    "powershell",
    "cmd",
];
const POSIX_SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh"];
const CMD_SWITCHED: &[&str] = &["rmdir", "rd", "del", "erase", "format"];
const KEYWORDS: &[&str] = &["if", "then", "else", "elif", "do", "while", "until", "!"];

fixed!(
    INTERPRETER,
    r"^(?:python[\d.]*|node|nodejs|perl|ruby|php|deno|bun)$",
    ""
);
fixed!(
    ONE_LINER,
    r"^(?:-[A-Za-z]*[ceE]|--eval(?:=.*)?|--print|-p|-r)$",
    ""
);
fixed!(ASSIGNMENT, r"^[A-Za-z_]\w*=", "");
fixed!(PROGRAM_SUFFIX, r"\.(?:exe|cmd|bat|com)$", "");
fixed!(
    GIT_VALUE_OPTION,
    r"^(?:-C|-c|--git-dir|--work-tree|--namespace)$",
    ""
);
fixed!(CLEAN_DRY, r"^(?:-[A-Za-z]*n[A-Za-z]*|--dry-run)$", "");
fixed!(RESET_HARD, r"^--hard$", "");
fixed!(
    CHECKOUT_DISCARD,
    r"^(?:--|\.|-[A-Za-z]*f[A-Za-z]*|--force)$",
    ""
);
fixed!(RESTORE_STAGED, r"^(?:--staged|-S)$", "");
fixed!(RESTORE_WORKTREE, r"^(?:--worktree|-W)$", "");
fixed!(RM_CACHED, r"^--cached$", "");
fixed!(BRANCH_FORCE_DELETE, r"^-[A-Za-z]*D[A-Za-z]*$", "");
fixed!(BRANCH_DELETE, r"^(?:-d|--delete)$", "");
fixed!(BRANCH_FORCE, r"^(?:-f|--force)$", "");
fixed!(
    RECURSIVE,
    r"^(?:-r[a-z]*|--recursive|(?:\/[a-z?]+)*\/s(?:\/[a-z?]+)*)$",
    ""
);
fixed!(FIND_ACTS, r"^-(?:delete|exec|execdir|ok|okdir)$", "");
fixed!(MODE_777, r"^[0-7]?777$", "");
fixed!(ENCODED, r"^-(?:e|ec|en|enc\w*)$", "");
fixed!(COMMAND_STRING, r"^(?:-[a-z]*c|\/[ck]|-com\w*)$", "");
fixed!(SWITCHED, r"^([a-z]+)((?:\/[^/\\]*)+)$", "i");
fixed!(ETC, r"^\/(?:private\/)?etc\/", "");
fixed!(SYSTEM_DIRS, r"^\/(?:proc|sys|boot|root|var|home)\/", "");
fixed!(DEVICES, r"^\/dev\/(?!(?:null|stdout|stderr)$)", "");
fixed!(HOME_PARAMETER, r"^(?:~|\$home|\$\{home\})\/", "");
fixed!(MAC_HOME, r"^\/users\/[^/]+\/(?:\.|library\/)", "");
fixed!(PARENT, r"^\.\.[\\/]", "");
fixed!(AMEND, r"^--amend$", "");
fixed!(
    REF_REWRITE,
    r"^(?:--delete|--force|-[A-Za-z]*[dDfMC][A-Za-z]*)$",
    ""
);
fixed!(CHECKOUT_B, r"^-[A-Za-z]*B", "");
fixed!(
    SWITCH_FORCE,
    r"^(?:--force-create(?:=.*)?|-[A-Za-z]*C.*)$",
    ""
);
fixed!(WORKTREE_FORCE, r"^(?:--force|-f+)$", "");

fn any(re: &RegExp, args: &[String]) -> Result<bool, JsError> {
    for arg in args {
        if test(re, arg)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Options of a wrapper that take a separate value.
struct WrapperSpec {
    short: &'static str,
    long: &'static [&'static str],
}

fn wrapper(name: &str) -> Option<WrapperSpec> {
    let (short, long): (&str, &[&str]) = match name {
        "sudo" => (
            "ugCDprtUT",
            &[
                "--user",
                "--group",
                "--chdir",
                "--prompt",
                "--role",
                "--type",
                "--other-user",
                "--close-from",
            ],
        ),
        "doas" => ("uC", &[]),
        "env" => ("uCS", &["--unset", "--chdir", "--split-string"]),
        "nice" => ("n", &["--adjustment"]),
        "ionice" => (
            "cnpPu",
            &["--class", "--classdata", "--pid", "--pgid", "--uid"],
        ),
        "timeout" => ("sk", &["--signal", "--kill-after"]),
        "xargs" => (
            "IELnPsda",
            &[
                "--replace",
                "--eof",
                "--max-lines",
                "--max-args",
                "--max-procs",
                "--max-chars",
                "--delimiter",
                "--arg-file",
            ],
        ),
        "stdbuf" => ("ioe", &["--input", "--output", "--error"]),
        "time" => ("fo", &["--format", "--output"]),
        "exec" => ("a", &[]),
        "nohup" | "command" | "builtin" | "busybox" => ("", &[]),
        _ => return None,
    };
    Some(WrapperSpec { short, long })
}

/// The program a wrapper runs, and any command line it re-splits (`env -S`).
fn unwrap_program<'a>(
    name: &str,
    spec: &WrapperSpec,
    words: &'a [ShellWord],
) -> Result<(&'a [ShellWord], Vec<String>), JsError> {
    let mut split = Vec::new();
    let mut duration_pending = name == "timeout";
    let mut k = 0;
    while let Some(word) = words.get(k) {
        let w = word.value.as_str();
        let next = words.get(k + 1).map_or("", |w| w.value.as_str());
        if w == "--" {
            k += 1;
            break;
        }
        if name == "env" && test(&ASSIGNMENT, w)? {
            k += 1;
        } else if w.starts_with("--") {
            let (opt, value) = w.split_once('=').map_or((w, None), |(o, v)| (o, Some(v)));
            let takes_next = value.is_none() && spec.long.contains(&opt);
            if opt == "--split-string" {
                // Without `=`, `indexOf` gave -1 and the whole word is the value.
                split.push(if takes_next { next } else { value.unwrap_or(w) }.to_owned());
            }
            k += if takes_next { 2 } else { 1 };
        } else if w.strip_prefix('-').is_some_and(|rest| !rest.is_empty()) {
            // The position counts characters and then indexes code units, as the original's
            // does.
            let found = w.chars().skip(1).position(|ch| spec.short.contains(ch));
            let code_units = units(w);
            let attached = found.map_or(String::new(), |at| {
                String::from_utf16_lossy(code_units.get(at + 2..).unwrap_or_default())
            });
            if name == "env"
                && found.is_some_and(|at| code_units.get(at + 1) == Some(&u16::from(b'S')))
            {
                split.push(if attached.is_empty() {
                    next.to_owned()
                } else {
                    attached.clone()
                });
            }
            k += if found.is_some() && attached.is_empty() {
                2
            } else {
                1
            };
        } else if duration_pending {
            duration_pending = false;
            k += 1;
        } else {
            break;
        }
    }
    Ok((words.get(k..).unwrap_or_default(), split))
}

/// Lower-cased program names a word can run as: bash's reading and cmd.exe's.
fn program_names(word: &ShellWord) -> Result<Vec<String>, JsError> {
    let mut names: Vec<String> = Vec::new();
    for view in [word.value.clone(), word.raw.replace(['"', '^'], "")] {
        let base = view.rsplit(['\\', '/']).next().unwrap_or_default();
        let lower = to_lower_case(base);
        let cut = sb_js::jsre::try_replace(&units(&lower), &mut PROGRAM_SUFFIX.clone(), &[])?;
        let name = String::from_utf16_lossy(&cut);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

fn git_flag(args: &[String], see: &mut SeeGit) -> Result<Flag, JsError> {
    // Global options before the subcommand; -C/-c take a value.
    let mut k = 0;
    while let Some(option) = args.get(k).filter(|a| a.starts_with('-')) {
        k += if test(&GIT_VALUE_OPTION, option)? {
            2
        } else {
            1
        };
    }
    let sub = args.get(k).map(String::as_str);
    let rest = args.get(k + 1..).unwrap_or_default();
    let has = |re: &RegExp| any(re, rest);
    if let Some(sub) = sub.filter(|s| !s.is_empty()) {
        see(sub, rest)?;
    }
    let action = |yes: bool| yes.then_some(Action);
    Ok(match sub {
        Some("clean") => action(!has(&CLEAN_DRY)?),
        Some("reset") => action(has(&RESET_HARD)?),
        Some("checkout") => action(has(&CHECKOUT_DISCARD)?),
        Some("restore") => action(!(has(&RESTORE_STAGED)? && !has(&RESTORE_WORKTREE)?)),
        Some("rm") => action(!has(&RM_CACHED)?),
        Some("branch") => {
            action(has(&BRANCH_FORCE_DELETE)? || (has(&BRANCH_DELETE)? && has(&BRANCH_FORCE)?))
        }
        Some("stash") => action(matches!(
            rest.first().map(String::as_str),
            Some("drop" | "clear")
        )),
        _ => None,
    })
}

struct Walk<'s, 'a> {
    cmd: bool,
    depth: DepthGuard,
    see: &'s mut SeeGit<'a>,
}

impl Walk<'_, '_> {
    fn program(
        &mut self,
        name: &str,
        args: &[String],
        piped: bool,
        depth: usize,
    ) -> Result<Flag, JsError> {
        let lower: Vec<String> = args.iter().map(|a| to_lower_case(a)).collect();
        if DESTRUCTIVE_PROGRAMS.contains(&name) || name.starts_with("mkfs") {
            return Ok(Some(Action));
        }
        // `rmdir` removes only empty directories; a recursive one is `rm -rf`.
        if name == "rmdir" || name == "rd" {
            return Ok(any(&RECURSIVE, &lower)?.then_some(Action));
        }
        if name == "find" {
            return Ok(any(&FIND_ACTS, &lower)?.then_some(Action));
        }
        if name == "chmod" {
            return Ok(any(&MODE_777, &lower)?.then_some(Action));
        }
        if name == "git" {
            return git_flag(args, self.see);
        }
        if name == "eval" {
            return Ok(Some(Shape));
        }
        if SHELL_PROGRAMS.contains(&name) {
            // A pipe into a shell runs whatever the pipe carries.
            if piped || ((name == "pwsh" || name == "powershell") && any(&ENCODED, &lower)?) {
                return Ok(Some(Action));
            }
            let mut at = None;
            for (k, arg) in lower.iter().enumerate() {
                if test(&COMMAND_STRING, arg)? {
                    at = Some(k);
                    break;
                }
            }
            let Some(at) = at else { return Ok(None) };
            let body = if POSIX_SHELLS.contains(&name) {
                args.get(at + 1).cloned().unwrap_or_default()
            } else {
                args.get(at + 1..).unwrap_or_default().join(" ")
            };
            return self.text(&body, depth + 1);
        }
        if test(&INTERPRETER, name)? {
            // With no program argument the interpreter runs what the pipe carries.
            if piped && args.iter().all(|a| a == "-") {
                return Ok(Some(Action));
            }
            return Ok(any(&ONE_LINER, args)?.then_some(Shape));
        }
        Ok(None)
    }

    /// One simple command: the program it runs, seen through assignments and wrappers.
    fn words(&mut self, words: &[ShellWord], piped: bool, depth: usize) -> Result<Flag, JsError> {
        let mut k = 0;
        while let Some(word) = words.get(k) {
            if !(test(&ASSIGNMENT, &word.value)? || KEYWORDS.contains(&word.value.as_str())) {
                break;
            }
            k += 1;
        }
        let Some(head) = words.get(k) else {
            return Ok(None);
        };
        // A program named by an expansion is not one this can read.
        if !head.expands.is_empty() || (self.cmd && holds_cmd_expansion(&head.raw)?) {
            return Ok(Some(Shape));
        }
        let rest = words.get(k + 1..).unwrap_or_default();
        let values: Vec<String> = rest.iter().map(|w| w.value.clone()).collect();
        let mut candidates: Vec<(String, Vec<String>)> = program_names(head)?
            .into_iter()
            .map(|name| (name, values.clone()))
            .collect();
        // cmd.exe reads `rmdir/s/q` as `rmdir /s /q`.
        let head_units = units(&head.value);
        if let Some(found) = SWITCHED.clone().try_exec(&head_units)? {
            let group =
                |i| String::from_utf16_lossy(found.group(&head_units, i).unwrap_or_default());
            let verb = to_lower_case(&group(1));
            if CMD_SWITCHED.contains(&verb.as_str()) {
                let mut args: Vec<String> = group(2)
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("/{s}"))
                    .collect();
                args.extend(values);
                candidates.push((verb, args));
            }
        }
        let mut flag = None;
        for (name, args) in candidates {
            if let Some(spec) = wrapper(&name) {
                let (program, split) = unwrap_program(&name, &spec, rest)?;
                flag = worse(flag, self.wrapped(program, piped, depth)?);
                for line in split {
                    flag = worse(flag, self.text(&line, depth + 1)?);
                }
            } else {
                flag = worse(flag, self.program(&name, &args, piped, depth)?);
            }
        }
        Ok(flag)
    }

    fn wrapped(&mut self, words: &[ShellWord], piped: bool, depth: usize) -> Result<Flag, JsError> {
        // The guard is moved out so that the level can borrow the walk.
        let mut guard = std::mem::replace(&mut self.depth, DepthGuard::new(0));
        let out = guard.enter(|inner| {
            std::mem::swap(&mut self.depth, inner);
            let out = self.words(words, piped, depth);
            std::mem::swap(&mut self.depth, inner);
            out
        });
        self.depth = guard;
        out?
    }

    fn lex(&mut self, read: &ShellLex, depth: usize) -> Result<Flag, JsError> {
        for target in &read.redirect_targets {
            if protected_target(target)? {
                return Ok(Some(Action));
            }
        }
        // A substitution runs a command whose output becomes part of this one; and when
        // cmd.exe would split the line differently, the words read here are not what it runs.
        let mut flag = (read.has(ShellHazard::Substitution)
            || (self.cmd && read.has(ShellHazard::CmdQuoting)))
        .then_some(Shape);
        for (k, words) in read.commands.iter().enumerate() {
            let before = k.checked_sub(1).and_then(|k| read.operators.get(k));
            let piped = matches!(before, Some(ShellOperator::Pipe | ShellOperator::PipeBoth));
            flag = worse(flag, self.words(words, piped, depth)?);
        }
        for inner in &read.nested {
            flag = worse(flag, self.lex(inner, depth)?);
        }
        Ok(flag)
    }

    fn text(&mut self, command: &str, depth: usize) -> Result<Flag, JsError> {
        // Shells inside shells this deep are left to the reviewer.
        if depth > 4 {
            return Ok(Some(Shape));
        }
        let read = lex_shell(command, Some(self.cmd))?;
        self.lex(&read, depth)
    }
}

fn worse(a: Flag, b: Flag) -> Flag {
    if a == Some(Action) || b == Some(Action) {
        Some(Action)
    } else {
        a.or(b)
    }
}

/// A redirection target outside the work: system directories, raw devices, home, a parent.
fn protected_target(target: &str) -> Result<bool, JsError> {
    let t = to_lower_case(target);
    for re in [
        &ETC,
        &SYSTEM_DIRS,
        &DEVICES,
        &HOME_PARAMETER,
        &MAC_HOME,
        &PARENT,
    ] {
        if test(re, &t)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn walk(command: &str, platform: Option<&str>, see: &mut SeeGit) -> Result<Flag, JsError> {
    Walk {
        cmd: platform.unwrap_or_else(|| process_platform()) == "win32",
        depth: DepthGuard::new(WRAPPER_DEPTH),
        see,
    }
    .text(command, 0)
}

/// Which kind of flag this command raises, if any. `platform` adds cmd.exe's reading on
/// `win32`; `None` is this process's platform.
pub fn destructive_shell_flag(command: &str, platform: Option<&str>) -> Result<Flag, JsError> {
    walk(command, platform, &mut |_, _| Ok(()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryKind {
    Push,
    History,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryCommand {
    pub kind: HistoryKind,
    pub command: String,
}

fn history_kind(sub: &str, rest: &[String]) -> Result<Option<HistoryKind>, JsError> {
    let has = |re: &RegExp| any(re, rest);
    let first = rest.first().map(String::as_str);
    if sub == "push" || sub == "send-pack" {
        return Ok(Some(HistoryKind::Push));
    }
    let history = matches!(sub, "reset" | "rebase" | "filter-branch" | "update-ref")
        || (sub == "commit" && has(&AMEND)?)
        || ((sub == "branch" || sub == "tag") && has(&REF_REWRITE)?)
        || (sub == "checkout" && has(&CHECKOUT_B)?)
        || (sub == "switch" && has(&SWITCH_FORCE)?)
        || (sub == "worktree" && first == Some("remove") && has(&WORKTREE_FORCE)?)
        || (sub == "reflog" && matches!(first, Some("delete" | "expire")))
        || (sub == "stash" && matches!(first, Some("drop" | "clear")));
    Ok(history.then_some(HistoryKind::History))
}

/// The first thing in this command that reaches a remote or deletes or rewrites history.
pub fn history_shell_command(
    command: &str,
    platform: Option<&str>,
) -> Result<Option<HistoryCommand>, JsError> {
    let mut found: Option<HistoryCommand> = None;
    walk(command, platform, &mut |sub, rest| {
        if let Some(kind) = history_kind(sub, rest)? {
            found.get_or_insert_with(|| HistoryCommand {
                kind,
                command: format!("git {sub}"),
            });
        }
        Ok(())
    })?;
    Ok(found)
}
