//! What the gates share: the process they run in, git, child processes and the few JavaScript
//! operations on values that their messages depend on.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_js::jsre::{self, RegExp};
use sb_log::node_fs;

/// A failure the original would have thrown: the command ends with exit 1 and this text.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Failure(pub String);

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Failure(node_fs::reason(&e))
    }
}

/// Node's error of a file call: `ENOENT: no such file or directory, open '/x'`.
pub fn fs_failure(e: &std::io::Error, call: &str, path: &Path) -> Failure {
    let call = format!("{call} '{}'", path.display());
    Failure(format!("{}, {}", node_fs::reason(e), node_fs::call(&call)))
}

/// Node's error of a program that could not be started: `spawnSync git ENOENT`.
pub fn spawn_failure(e: &std::io::Error, call: &str, program: &str) -> String {
    let reason = node_fs::reason(e);
    let code = reason.split(':').next().unwrap_or_default();
    format!("{call} {program} {code}")
}

/// The message of a program that ended otherwise than with 0, as `execFileSync` throws it.
pub fn command_failure(program: &str, args: &[&str], stderr: &[u8]) -> String {
    let mut message = format!("Command failed: {program} {}", args.join(" "));
    if !stderr.is_empty() {
        message.push('\n');
        message.push_str(&String::from_utf8_lossy(stderr));
    }
    message
}

/// The name of the signal a program ended with.
#[cfg(unix)]
#[must_use]
pub fn signal_name(status: std::process::ExitStatus) -> Option<String> {
    const NAMES: [(i32, &str); 21] = [
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGQUIT, "SIGQUIT"),
        (libc::SIGILL, "SIGILL"),
        (libc::SIGTRAP, "SIGTRAP"),
        (libc::SIGABRT, "SIGABRT"),
        (libc::SIGBUS, "SIGBUS"),
        (libc::SIGFPE, "SIGFPE"),
        (libc::SIGKILL, "SIGKILL"),
        (libc::SIGUSR1, "SIGUSR1"),
        (libc::SIGSEGV, "SIGSEGV"),
        (libc::SIGUSR2, "SIGUSR2"),
        (libc::SIGPIPE, "SIGPIPE"),
        (libc::SIGALRM, "SIGALRM"),
        (libc::SIGTERM, "SIGTERM"),
        (libc::SIGXCPU, "SIGXCPU"),
        (libc::SIGXFSZ, "SIGXFSZ"),
        (libc::SIGVTALRM, "SIGVTALRM"),
        (libc::SIGPROF, "SIGPROF"),
        (libc::SIGSYS, "SIGSYS"),
        (libc::SIGIO, "SIGIO"),
    ];
    let signal = std::os::unix::process::ExitStatusExt::signal(&status)?;
    Some(
        NAMES
            .iter()
            .find(|(n, _)| *n == signal)
            .map_or_else(|| signal.to_string(), |(_, name)| (*name).to_owned()),
    )
}

#[cfg(not(unix))]
#[must_use]
pub fn signal_name(_: std::process::ExitStatus) -> Option<String> {
    None
}

pub type Result<T> = std::result::Result<T, Failure>;

/// The environment a command sees: the process's own, read once.
pub type Env = BTreeMap<OsString, OsString>;

pub struct Ctx<'a> {
    /// The repository the tool belongs to (where the scripts took their own location).
    pub root: PathBuf,
    /// `process.cwd()`.
    pub cwd: PathBuf,
    pub env: Env,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Ctx<'_> {
    pub fn log(&mut self, line: &str) {
        let _ = writeln!(self.out, "{line}");
        let _ = self.out.flush();
    }

    pub fn error(&mut self, line: &str) {
        let _ = writeln!(self.err, "{line}");
        let _ = self.err.flush();
    }

    pub fn var(&self, name: &str) -> Option<String> {
        env_var(&self.env, name).map(|v| v.to_string_lossy().into_owned())
    }
}

/// The repository this binary was built in.
#[must_use]
pub fn repository_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(Path::parent)
        .unwrap_or(manifest)
        .to_path_buf()
}

const USAGE: &str = "usage: cargo xtask [-C <dir>] <audit-gate|check-publish-lock|verify-installed-shrinkwrap|\
test-integrity|fix-guarded|gates|hooks-install|test-batches|repo-map|clean-checkout|checks> [args]";

/// The command line: `-C <dir>` is `cd <dir>` from the repository root first (audit of web-portal).
#[must_use]
pub fn run(args: &[String]) -> i32 {
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    let root = repository_root();
    let mut cwd = match std::env::current_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Error: {e}");
            return 1;
        }
    };
    let mut args = args;
    if let [flag, dir, rest @ ..] = args
        && flag == "-C"
    {
        cwd = root.join(dir);
        if let Err(e) = std::env::set_current_dir(&cwd) {
            eprintln!("Error: {dir}: {e}");
            return 1;
        }
        args = rest;
    }
    let env: Env = std::env::vars_os().collect();
    let mut ctx = Ctx {
        root,
        cwd,
        env,
        out: &mut out,
        err: &mut err,
    };
    dispatch(&mut ctx, args)
}

/// Runs one command and gives its exit code.
pub fn dispatch(ctx: &mut Ctx<'_>, args: &[String]) -> i32 {
    let Some((command, rest)) = args.split_first() else {
        ctx.error(USAGE);
        return 2;
    };
    let result = match command.as_str() {
        "audit-gate" => crate::audit_gate::main(ctx),
        "check-publish-lock" => crate::publish_lock::main(ctx),
        "verify-installed-shrinkwrap" => crate::shrinkwrap::main(ctx, rest),
        "test-integrity" => crate::test_integrity::main(ctx, rest),
        "fix-guarded" => crate::fix_guarded::main(ctx, rest),
        "gates" => crate::gates::main(ctx, rest),
        "hooks-install" => crate::hooks::main(ctx),
        "test-batches" => crate::test_batches::main(ctx, rest),
        "repo-map" => crate::ratchets::repo_map::main(
            ctx,
            rest,
            &crate::ratchets::repo_map::Layout::rust(),
            &crate::ratchets::repo_map::scan_crates,
        ),
        "clean-checkout" => crate::ratchets::clean_checkout::main(ctx, rest),
        "checks" => checks(ctx),
        _ => {
            ctx.error(USAGE);
            return 2;
        }
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            ctx.error(&format!("Error: {e}"));
            1
        }
    }
}

/// `cargo xtask checks`: the ratchets and hygiene checks over this tree, as `cargo test` runs
/// them.
fn checks(ctx: &mut Ctx<'_>) -> Result<i32> {
    let mut words = vec!["test", "-p", "xtask"];
    for (package, _) in CRATE_CHECK_TESTS {
        words.extend(["-p", package]);
    }
    for test in CHECK_TESTS
        .into_iter()
        .chain(CRATE_CHECK_TESTS.map(|(_, test)| test))
    {
        words.extend(["--test", test]);
    }
    let status = command("cargo", &ctx.env)
        .args(words)
        .current_dir(ctx.root.join("rust"))
        .status()
        .map_err(|e| Failure(spawn_failure(&e, "spawnSync", "cargo")))?;
    Ok(status.code().unwrap_or(1))
}

/// The test programs of `cargo xtask checks` in this package.
pub const CHECK_TESTS: [&str; 15] = [
    "contracts_test",
    "file_size_ratchet_test",
    "fix_guarded_test",
    "governance_test",
    "no_require_in_esm_test",
    "path_containment_ratchet_test",
    "repo_map_test",
    "clean_checkout_test",
    "hermetic_roots_test",
    "provider_key_literals_test",
    "wall_clock_assertions_test",
    "universality_test",
    "no_tracked_secrets_test",
    "test_integrity_test",
    "ratchet_replay_test",
];

/// The detectors of a contract that lie in another package, with it.
pub const CRATE_CHECK_TESTS: [(&str, &str); 2] = [
    ("sb-goals", "gate_askers_test"),
    ("sb-budget", "billed_call_tripwire_test"),
];

/// `process.argv.indexOf(name)` and the word after it: `None` when the flag is absent,
/// `Some(None)` when it is the last word.
#[must_use]
pub fn arg_value<'a>(args: &'a [String], name: &str) -> Option<Option<&'a str>> {
    let i = args.iter().position(|a| a == name)?;
    Some(args.get(i + 1).map(String::as_str))
}

#[must_use]
pub fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[must_use]
pub fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

#[must_use]
pub fn re(source: &str, flags: &str) -> RegExp {
    jsre::fixed(source, flags)
}

/// `re.test(s)` of a regular expression without the g flag.
#[must_use]
pub fn matches(re: &mut RegExp, s: &str) -> bool {
    re.exec(&units(s)).is_some()
}

/// `(s.match(re_with_g) ?? []).length`.
#[must_use]
pub fn count(re: &RegExp, s: &str) -> usize {
    jsre::match_all(&units(s), re).map_or(0, |m| m.len())
}

/// `String.prototype.split` by a regular expression.
#[must_use]
pub fn split(re: &RegExp, s: &str) -> Vec<String> {
    jsre::split(&units(s), re, None)
        .into_iter()
        .map(|p| text(&p.unwrap_or_default()))
        .collect()
}

/// `String(value)`.
#[must_use]
pub fn string_of(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Undefined) => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => sb_js::number::number_to_string(*n),
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(Value::Array(a)) => join(a, ","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// `array.join(separator)`: null and undefined are empty.
#[must_use]
pub fn join(items: &[Value], separator: &str) -> String {
    items
        .iter()
        .map(|v| match v {
            Value::Null | Value::Undefined => String::new(),
            other => string_of(Some(other)),
        })
        .collect::<Vec<_>>()
        .join(separator)
}

/// `value ?? fallback`: absent and null fall through.
#[must_use]
pub fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

/// `value.key`, where reading a property of null or undefined throws.
pub fn property<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>> {
    match value {
        Value::Null | Value::Undefined => Err(Failure(format!(
            "Cannot read properties of {} (reading '{key}')",
            string_of(Some(value))
        ))),
        other => Ok(other.get(key)),
    }
}

/// What `for (const x of value)` visits.
pub fn iterate(value: &Value) -> Result<Vec<Value>> {
    match value {
        Value::Array(a) => Ok(a.clone()),
        Value::String(s) => Ok(char::decode_utf16(s.units().iter().copied())
            .map(|c| match c {
                Ok(c) => Value::String(JsString::from(c.to_string().as_str())),
                Err(e) => Value::String(JsString::from_units(vec![e.unpaired_surrogate()])),
            })
            .collect()),
        other => {
            let shown = match other {
                Value::Number(_) => format!("number {}", string_of(Some(other))),
                Value::Bool(_) => format!("boolean {}", string_of(Some(other))),
                _ => "object".to_owned(),
            };
            Err(Failure(format!(
                "{shown} is not iterable (cannot read property Symbol(Symbol.iterator))"
            )))
        }
    }
}

/// `Object.entries(value)`.
#[must_use]
pub fn entries(value: &Value) -> Vec<(String, Value)> {
    let indexed = |items: Vec<Value>| {
        items
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect()
    };
    match value {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        Value::Array(a) => indexed(a.clone()),
        Value::String(s) => indexed(
            s.units()
                .iter()
                .map(|u| Value::String(JsString::from_units(vec![*u])))
                .collect(),
        ),
        _ => Vec::new(),
    }
}

/// A file read as `readFileSync(file, "utf8")` reads it.
pub fn read_text(file: &Path) -> Result<String> {
    // Node opens a folder on Windows too, and fails at the read.
    let asked = sb_js::path::named(file);
    if cfg!(windows) && asked.is_dir() {
        return Err(Failure(
            "EISDIR: illegal operation on a directory, read".to_owned(),
        ));
    }
    let mut open = std::fs::File::open(asked).map_err(|e| fs_failure(&e, "open", file))?;
    let mut bytes = Vec::new();
    open.read_to_end(&mut bytes)
        .map_err(|e| Failure(format!("{}, read", node_fs::reason(&e))))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn read_json(file: &Path) -> Result<Value> {
    json::parse(&read_text(file)?).map_err(|e| Failure(e.message))
}

/// `npm` and `npx` are `.cmd` files on Windows.
#[must_use]
pub fn npm_tool(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.cmd")
    } else {
        name.to_owned()
    }
}

/// A command with the given environment and no other.
#[must_use]
pub fn command(program: &str, env: &Env) -> Command {
    #[cfg(windows)]
    let mut command = crate::windows::command(program, None, env);
    #[cfg(not(windows))]
    let mut command = Command::new(program);
    command.env_clear().envs(handed_on(env));
    command
}

/// `command` started in `cwd`, where Windows looks for the program before it looks in `PATH`.
#[must_use]
pub fn command_in(program: &str, env: &Env, cwd: &Path) -> Command {
    #[cfg(windows)]
    let mut command = crate::windows::command(program, Some(cwd), env);
    #[cfg(not(windows))]
    let mut command = Command::new(program);
    command.env_clear().envs(handed_on(env)).current_dir(cwd);
    command
}

/// What Node gives a child of `env`: on Windows, of names that differ in their case alone, the
/// first in the order of the names.
fn handed_on(env: &Env) -> impl Iterator<Item = (&OsString, &OsString)> {
    let mut seen = std::collections::HashSet::new();
    env.iter().filter(move |(k, _)| {
        !cfg!(windows) || seen.insert(sb_js::to_upper_case(&k.to_string_lossy()))
    })
}

/// Whether two names are one variable: on Windows their case does not count.
fn same_name(held: &std::ffi::OsStr, name: &str) -> bool {
    held == name || cfg!(windows) && held.to_string_lossy().eq_ignore_ascii_case(name)
}

/// `process.env[name]`.
#[must_use]
pub fn env_var<'a>(env: &'a Env, name: &str) -> Option<&'a OsString> {
    env.iter().find(|(k, _)| same_name(k, name)).map(|(_, v)| v)
}

/// `process.env[name] = value`, or `delete process.env[name]`.
pub fn set_env_var(env: &mut Env, name: &str, value: Option<&str>) {
    let held = env.keys().find(|k| same_name(k, name)).cloned();
    match value {
        Some(value) => env.insert(held.unwrap_or_else(|| name.into()), value.into()),
        None => held.and_then(|held| env.remove(&held)),
    };
}

/// The environment without `GIT_*`, for reading history.
#[must_use]
pub fn without_git(env: &Env) -> Env {
    env.iter()
        .filter(|(k, _)| !k.to_string_lossy().starts_with("GIT_"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `execFileSync("git", args)` without `GIT_*`: stdout, or the error it throws.
pub fn git(cwd: &Path, env: &Env, args: &[&str]) -> Result<String> {
    let output = command_in("git", &without_git(env), cwd)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Failure(spawn_failure(&e, "spawnSync", "git")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(Failure(command_failure("git", args, &output.stderr)))
    }
}

#[must_use]
pub fn try_git(cwd: &Path, env: &Env, args: &[&str]) -> Option<String> {
    git(cwd, env, args).ok()
}

/// `new Date().toISOString().slice(0, 10)`.
#[must_use]
pub fn utc_date(now: std::time::SystemTime) -> String {
    let secs = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0) + 719_468;
    let era = days / 146_097;
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `spawn(program, args, { shell: process.platform === "win32" })` in `cwd`: on Windows Node joins
/// the words with spaces, quoting none, and hands the line to the shell.
#[cfg(windows)]
#[must_use]
pub fn node_shell(program: &str, args: &[&str], env: &Env, cwd: &Path) -> Command {
    crate::windows::shell(program, args, env, cwd)
}

#[cfg(not(windows))]
#[must_use]
pub fn node_shell(program: &str, args: &[&str], env: &Env, cwd: &Path) -> Command {
    let mut command = command_in(program, env, cwd);
    command.args(args);
    command
}

/// `process.execPath` of the `node` on `PATH`, where its spelling counts: on Windows.
#[must_use]
pub fn node_path(env: &Env, cwd: &Path) -> Option<String> {
    #[cfg(windows)]
    return crate::windows::node_path(env, cwd);
    #[cfg(not(windows))]
    {
        let _ = (env, cwd);
        None
    }
}

/// The program `node_shell` starts, which a failure to start it names.
#[must_use]
pub fn node_shell_name(program: &str, env: &Env) -> String {
    if cfg!(windows) {
        env_var(env, "ComSpec")
            .map(|v| v.to_string_lossy().into_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "cmd.exe".to_owned())
    } else {
        program.to_owned()
    }
}

/// An exit code as Node gives it: Windows' have no sign.
#[must_use]
pub fn exit_code(code: i32) -> i64 {
    if cfg!(windows) {
        i64::from(code.cast_unsigned())
    } else {
        i64::from(code)
    }
}

/// `os.tmpdir()` on Windows, whose environment names are in any case.
#[cfg(any(windows, test))]
fn windows_tmpdir(env: &Env) -> String {
    let var = |name: &str| {
        env.iter()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.to_string_lossy().into_owned())
            .filter(|v| !v.is_empty())
    };
    let dir = var("TEMP").or_else(|| var("TMP")).unwrap_or_else(|| {
        let root = var("SystemRoot").or_else(|| var("windir"));
        format!("{}\\temp", root.unwrap_or_else(|| "undefined".to_owned()))
    });
    match dir.strip_suffix('\\') {
        Some(shorter) if !shorter.is_empty() && !shorter.ends_with(':') => shorter.to_owned(),
        _ => dir,
    }
}

#[cfg(windows)]
fn tmpdir(env: &Env) -> String {
    windows_tmpdir(env)
}

/// `os.tmpdir()`.
#[cfg(not(windows))]
fn tmpdir(env: &Env) -> String {
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|name| env.get(&OsString::from(name)))
        .find(|value| !value.is_empty())
        .map_or_else(
            || "/tmp".to_owned(),
            |value| value.to_string_lossy().into_owned(),
        );
    match dir.strip_suffix('/') {
        Some(shorter) if !shorter.is_empty() => shorter.to_owned(),
        _ => dir,
    }
}

#[cfg(unix)]
fn create_private(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn create_private(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dir)
}

/// A fresh directory of the user's own, as `mkdtempSync(join(tmpdir(), prefix))` makes one. A
/// relative TMPDIR stays relative, to `cwd`.
pub fn mkdtemp(cwd: &Path, env: &Env, prefix: &str) -> Result<String> {
    let base = tmpdir(env);
    let mut n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    for _ in 0..1000 {
        let name = format!("{prefix}{:x}{n:x}", std::process::id());
        let dir = sb_js::path::join(&[&base, &name]);
        match create_private(&cwd.join(&dir)) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n = n.wrapping_add(1),
            Err(e) => {
                // libuv on Windows names the folder by its template.
                let shown = if cfg!(windows) {
                    sb_js::path::join(&[&base, &format!("{prefix}XXXXXX")])
                } else {
                    dir
                };
                return Err(fs_failure(&e, "mkdtemp", Path::new(&shown)));
            }
        }
    }
    Err(Failure("mkdtemp: no free name".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::{Env, windows_tmpdir};

    #[test]
    fn the_windows_temporary_folder_is_temp_then_tmp_then_the_systems() {
        let env = |pairs: &[(&str, &str)]| -> Env {
            pairs.iter().map(|(k, v)| (k.into(), v.into())).collect()
        };
        assert_eq!(windows_tmpdir(&env(&[("TMP", "b"), ("Temp", "a\\")])), "a");
        assert_eq!(
            windows_tmpdir(&env(&[("TEMP", ""), ("TMP", "C:\\")])),
            "C:\\"
        );
        assert_eq!(
            windows_tmpdir(&env(&[("TMPDIR", "x"), ("SYSTEMROOT", "C:\\Windows")])),
            "C:\\Windows\\temp"
        );
    }
}
