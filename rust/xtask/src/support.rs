//! What the gates share: the process they run in, git, child processes and the few JavaScript
//! operations on values that their messages depend on.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_js::jsre::{self, RegExp};

/// A failure the original would have thrown: the command ends with exit 1 and this text.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Failure(pub String);

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Failure(e.to_string())
    }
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
        self.env
            .get(&OsString::from(name))
            .map(|v| v.to_string_lossy().into_owned())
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
test-integrity|fix-guarded|gates|hooks-install|test-batches> [args]";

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
        other => Err(Failure(format!(
            "{} is not iterable",
            string_of(Some(other))
        ))),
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
        Value::String(_) => indexed(iterate(value).unwrap_or_default()),
        _ => Vec::new(),
    }
}

/// A file read as `readFileSync(file, "utf8")` reads it.
pub fn read_text(file: &Path) -> Result<String> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) => Err(Failure(format!("{e}, open '{}'", file.display()))),
    }
}

pub fn read_json(file: &Path) -> Result<Value> {
    json::parse(&read_text(file)?).map_err(|e| Failure(e.to_string()))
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
    let mut command = Command::new(program);
    command.env_clear().envs(env);
    command
}

/// The environment without `GIT_*`: a hook's `GIT_DIR` would aim git at another repository.
#[must_use]
pub fn without_git(env: &Env) -> Env {
    env.iter()
        .filter(|(k, _)| !k.to_string_lossy().starts_with("GIT_"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `execFileSync("git", args)`: stdout, or the error it throws.
pub fn git(cwd: &Path, env: &Env, args: &[&str]) -> Result<String> {
    let output = command("git", &without_git(env))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Failure(format!("spawnSync git: {e}")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(Failure(format!(
            "Command failed: git {}\n{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        )))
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

/// A fresh directory under `os.tmpdir()`, as `mkdtempSync` makes one.
pub fn mkdtemp(env: &Env, prefix: &str) -> Result<PathBuf> {
    let base = env
        .get(&OsString::from("TMPDIR"))
        .filter(|v| !v.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    let mut n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    for _ in 0..1000 {
        let dir = base.join(format!("{prefix}{:x}{n:x}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n = n.wrapping_add(1),
            Err(e) => return Err(Failure(format!("{e}, mkdtemp '{}'", dir.display()))),
        }
    }
    Err(Failure("mkdtemp: no free name".to_owned()))
}
