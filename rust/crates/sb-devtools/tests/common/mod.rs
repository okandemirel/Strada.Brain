//! The invented worlds the original was recorded in, built again for the port.

// Test code may unwrap; each test file uses its own part of this.
#![allow(clippy::unwrap_used, dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use sb_js::json::{Value, parse};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-devtools/W11-REL1")
}

pub fn repository() -> PathBuf {
    sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

/// The recorded cases; `SB_DEVTOOLS_FIXTURE` names others, made after the port was written.
pub fn recorded() -> Value {
    let path = std::env::var_os("SB_DEVTOOLS_FIXTURE")
        .map_or_else(|| fixtures().join("cases.json"), PathBuf::from);
    let mut recorded = parse(&sb_replay::read_to_string(&path).unwrap()).unwrap();
    let windows = path.with_file_name("cases.windows.json");
    if cfg!(windows) && sb_replay::exists(&windows) {
        let there = parse(&sb_replay::read_to_string(windows).unwrap()).unwrap();
        lay_over(&mut recorded, &there);
    }
    recorded
}

/// Puts each case of `there` in the place of the one of its kind and name.
fn lay_over(recorded: &mut Value, there: &Value) {
    let mut list = recorded
        .get("cases")
        .and_then(Value::as_array)
        .unwrap()
        .to_vec();
    for case in there.get("cases").and_then(Value::as_array).unwrap() {
        let key = |c: &Value| (text(c, "kind"), text(c, "name"));
        let at = list.iter().position(|c| key(c) == key(case)).unwrap();
        list[at] = case.clone();
    }
    let mut out = recorded.as_object().unwrap().clone();
    out.insert("cases", Value::Array(list));
    *recorded = Value::Object(out);
}

pub fn cases<'a>(recorded: &'a Value, kind: &str) -> Vec<&'a Value> {
    let found: Vec<&Value> = recorded
        .get("cases")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .filter(|case| text(case, "kind") == kind)
        .collect();
    assert!(!found.is_empty(), "no {kind} cases");
    found
}

pub fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

pub fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect()
}

pub fn pairs(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
                .collect()
        })
        .unwrap_or_default()
}

/// A folder of its own, removed when dropped.
pub struct World {
    pub root: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn worlds_file(name: &str) -> String {
    std::fs::read_to_string(fixtures().join("worlds").join(name)).unwrap()
}

impl World {
    pub fn empty() -> World {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let at = std::env::temp_dir().join(format!(
            "sb-devtools-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&at).unwrap();
        World {
            root: sb_log::node_fs::canonicalize(at).unwrap(),
        }
    }

    /// `makeWorld` of `record.ts`.
    pub fn new(recorded: &Value, recipe: Option<&Value>) -> World {
        let world = World::empty();
        let root = &world.root;
        put(root, "package.json", &text(recorded, "package"));
        put(
            root,
            "dist/channels/web/static/index.html",
            "<html></html>\n",
        );
        for dir in ["tmp", "home"] {
            std::fs::create_dir(root.join(dir)).unwrap();
        }
        // `backup.sh` is run by `bash`, which Windows finds in the world alone.
        if cfg!(windows) {
            std::fs::create_dir_all(root.join("bin")).unwrap();
            sb_replay::stand_in(&root.join("bin"), "bash", "exec /usr/bin/bash \"$@\"\n").unwrap();
        }
        let mode = recipe.map(|r| text(r, "mode")).filter(|m| !m.is_empty());
        for (rel, source) in pairs(recorded.get("base")) {
            let body =
                worlds_file(&source).replacen("__MODE__", mode.as_deref().unwrap_or("ok"), 1);
            put(root, &rel, &body);
            if rel.starts_with("bin/") {
                program(root, &rel);
            }
        }
        for (rel, body) in pairs(recipe.and_then(|r| r.get("files"))) {
            match body.strip_prefix('@') {
                Some(name) => put(root, &rel, &worlds_file(name)),
                None => put(root, &rel, &body),
            }
            if rel.starts_with("bin/") {
                program(root, &rel);
            }
        }
        if let Some(remove) = recipe.and_then(|r| r.get("remove")) {
            for rel in strings(remove) {
                let path = root.join(rel);
                if path.is_dir() {
                    std::fs::remove_dir_all(path).unwrap();
                } else {
                    std::fs::remove_file(path).unwrap();
                }
            }
        }
        // What the port takes from a checkout to stage the binary's install.
        for rel in ["strada", "strada.js", "scripts/source-launcher.mjs"] {
            put(root, rel, "");
        }
        sb_log::node_fs::symlink(
            repository().join("node_modules").to_str().unwrap(),
            root.join("node_modules").to_str().unwrap(),
        )
        .unwrap();
        world
    }

    /// `strada-dev` in this world, with the environment the recording gave the script.
    pub fn tool(&self, args: &[String], env: &[(String, String)]) -> Ran {
        let root = self.root.to_str().unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_strada-dev"))
            .args(args)
            .current_dir(&self.root)
            .env_clear()
            // Without it Windows opens no socket; libuv hands it on. Unset elsewhere.
            .envs(std::env::var_os("SystemRoot").map(|v| ("SystemRoot", v)))
            // What libuv gave the recording's script on Windows, which hands it on.
            .envs(
                WINDOWS_GIVES
                    .iter()
                    .filter(|_| cfg!(windows))
                    .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
            )
            .env("PATH", search_path(root))
            .env("HOME", format!("{root}/home"))
            .env("TMPDIR", format!("{root}/tmp"))
            // Node asks `TEMP` for the temporary folder on Windows.
            .envs(cfg!(windows).then(|| ("TEMP", format!("{root}/tmp"))))
            .env("STRADA_DEV_REPO_ROOT", root)
            .env(
                "STRADA_DEV_BINARY",
                format!("{root}/bin/strada{}", std::env::consts::EXE_SUFFIX),
            )
            .envs(env.iter().map(|(k, v)| {
                // The Node of the recording's machine stands for the one here.
                let own = k == "STRADA_NODE_PATH";
                let v = if own {
                    format!("{}/node", node_folder())
                } else {
                    v.replace("<ROOT>", root)
                };
                (k, v)
            }))
            // A case's `TMPDIR` is its `TEMP` on Windows.
            .envs(
                env.iter()
                    .filter(|(name, _)| cfg!(windows) && name == "TMPDIR")
                    .map(|(_, v)| ("TEMP", v.replace("<ROOT>", root))),
            )
            .output()
            .unwrap();
        Ran {
            code: out.status.code().map(f64::from),
            out: self.mask(&String::from_utf8_lossy(&out.stdout)),
            err: self.mask(&String::from_utf8_lossy(&out.stderr)),
        }
    }

    /// The `mask` of `record.ts`.
    pub fn mask(&self, text: &str) -> String {
        let root = self.root.to_str().unwrap();
        // Inside JSON a Windows path has its separators doubled.
        let text = text.replace(&root.replace('\\', r"\\"), "<ROOT>");
        let text = text.replace(root, "<ROOT>");
        // A stack names a module by its URL, whose separators are `/` on Windows too.
        let text = under_root(&text.replace(&root.replace('\\', "/"), "<ROOT>"));
        mask_times(&mask_temp_names(&text))
    }

    /// The folders the tool left in its temporary folder.
    pub fn left(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root.join("tmp"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("strada-"))
            .map(|n| {
                let keep = n.chars().count().saturating_sub(6);
                format!("{}XXXXXX", n.chars().take(keep).collect::<String>())
            })
            .collect();
        names.sort();
        names
    }
}

/// What follows `<ROOT>` with `/` for Windows' separators: the cases were recorded on Unix.
fn under_root(text: &str) -> String {
    if !cfg!(windows) {
        return text.to_owned();
    }
    let mut pieces = text.split("<ROOT>");
    let mut out = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let path: String = piece
            .chars()
            .take_while(|&c| c.is_ascii_alphanumeric() || r"._-\".contains(c))
            .collect();
        let rest = piece.strip_prefix(path.as_str()).unwrap_or_default();
        out.push_str("<ROOT>");
        out.push_str(&path.replace(r"\\", "/").replace('\\', "/"));
        out.push_str(rest);
    }
    out
}

/// `mkdtemp`'s six letters after one of the tools' prefixes.
fn mask_temp_names(text: &str) -> String {
    let mut text = text.to_owned();
    for tool in [
        "acceptance",
        "boot-smoke",
        "release-smoke",
        "previous-release",
    ] {
        let prefix = format!("strada-{tool}-");
        let mut pieces = text.split(&prefix);
        let mut masked = pieces.next().unwrap_or_default().to_owned();
        for piece in pieces {
            let name: Vec<char> = piece.chars().take(6).collect();
            masked.push_str(&prefix);
            if name.len() == 6 && name.iter().all(char::is_ascii_alphanumeric) {
                masked.push_str("XXXXXX");
                masked.extend(piece.chars().skip(6));
            } else {
                masked.push_str(piece);
            }
        }
        text = masked;
    }
    text
}

/// `12.3 s` becomes `N s`.
fn mask_times(text: &str) -> String {
    let mut pieces = text.split(" s");
    let mut masked = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        let word_goes_on = piece.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let chars: Vec<char> = masked.chars().collect();
        let digits = |end: usize| {
            chars[..end]
                .iter()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .count()
        };
        let n = chars.len();
        let timed =
            !word_goes_on && n >= 3 && digits(n) == 1 && chars[n - 2] == '.' && digits(n - 2) > 0;
        if timed {
            masked = chars[..n - 2 - digits(n - 2)].iter().collect();
            masked.push('N');
        }
        masked.push_str(" s");
        masked.push_str(piece);
    }
    masked
}

pub struct Ran {
    pub code: Option<f64>,
    pub out: String,
    pub err: String,
}

/// Libuv's required variables, less those the tool is given its own of.
const WINDOWS_GIVES: [&str; 7] = [
    "HOMEDRIVE",
    "HOMEPATH",
    "LOGONSERVER",
    "SYSTEMDRIVE",
    "USERDOMAIN",
    "USERNAME",
    "WINDIR",
];

/// A program of the world: a mode bit, and on Windows a stand-in `.exe` that runs the script.
fn program(root: &Path, rel: &str) {
    let file = root.join(rel);
    if !cfg!(windows) {
        return executable(&file);
    }
    let body = std::fs::read_to_string(&file).unwrap();
    let body = body.strip_prefix("#!/bin/sh\n").unwrap_or(&body);
    let name = file.file_name().unwrap().to_str().unwrap();
    sb_replay::stand_in(file.parent().unwrap(), name, body).unwrap();
    // The stand-in for the binary is copied into a staged install, alone: it carries its script.
    if name == "strada" {
        use std::io::Write;
        let exe = file.with_extension("exe");
        let mut exe = std::fs::OpenOptions::new().append(true).open(exe).unwrap();
        write!(exe, "\n#!SB-CARRIED\n{body}").unwrap();
    }
}

/// The world's programs first, then what `/usr/bin` and `/bin` hold: the system's own on Windows,
/// where a script of the world finds Git's tools through its launcher.
fn search_path(root: &str) -> std::ffi::OsString {
    let mut dirs = vec![
        PathBuf::from(format!("{root}/bin")),
        PathBuf::from(node_folder()),
    ];
    if cfg!(windows) {
        let system = std::env::var_os("SystemRoot").unwrap_or_default();
        dirs.push(Path::new(&system).join("System32"));
    } else {
        dirs.extend([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);
    }
    std::env::join_paths(dirs).unwrap()
}

pub fn executable(path: &Path) {
    sb_log::node_fs::set_mode(path, 0o755).unwrap();
}

pub fn node_folder() -> String {
    let path = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&path)
        .find(|dir| {
            dir.join(format!("node{}", std::env::consts::EXE_SUFFIX))
                .is_file()
        })
        .expect("node on PATH")
        .to_string_lossy()
        .into_owned()
}

/// What GNU tar says of a file that is no archive, as the recording holds it.
const GNU_TAR: &str = "\ngzip: stdin: not in gzip format\ntar: Child returned status 1\ntar: Error is not recoverable: exiting now\n";

/// A recorded text with the words of this system's own `tar` in the place of GNU tar's.
pub fn with_own_tar(recorded: &str) -> String {
    if !recorded.contains("not in gzip format") {
        return recorded.to_owned();
    }
    let world = World::empty();
    let file = world.root.join("x.tgz");
    std::fs::write(&file, "not a tarball").unwrap();
    // By its bare name, as the tool calls it: GNU tar signs its messages with the name it was given.
    let ran = Command::new("tar")
        .env("PATH", "/usr/bin:/bin")
        .arg("-xzOf")
        .arg(&file)
        .arg("package/package.json")
        .output()
        .unwrap();
    assert!(!ran.status.success());
    let own = String::from_utf8(ran.stderr).unwrap();
    // As it stands in a text, and as it stands in a JSON string.
    let escaped = |text: &str| text.replace('\n', "\\n");
    recorded
        .replace(GNU_TAR, &own)
        .replace(&escaped(GNU_TAR), &escaped(&own))
}

/// Runs every case, a few at a time, and reports every one that differs.
pub fn each(cases: &[&Value], run: impl Fn(&Value) -> Vec<String> + Sync) {
    let next = AtomicUsize::new(0);
    let failures: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut failures = Vec::new();
                    while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        for failure in run(case) {
                            failures.push(format!("{}: {failure}", text(case, "name")));
                        }
                    }
                    failures
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    assert!(
        failures.is_empty(),
        "{} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

pub fn same<T: PartialEq + std::fmt::Debug>(out: &mut Vec<String>, what: &str, got: T, want: T) {
    if got != want {
        out.push(format!("{what}\n  got:  {got:?}\n  want: {want:?}"));
    }
}
