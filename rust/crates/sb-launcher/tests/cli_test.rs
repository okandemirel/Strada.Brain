//! The launcher run as a command, against what `rust/fixtures/sb-launcher/record-cli.ts`
//! recorded from `strada` and `strada.js`: standard output, standard error, the exit status,
//! the calls of npm and the files left behind.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
use {
    sb_js::json::Value,
    sb_replay::{Outcome, TempDir, assert_replay, object},
    std::fs,
    std::os::unix::fs::{PermissionsExt, symlink},
    std::os::unix::process::ExitStatusExt,
    std::path::{Path, PathBuf},
    std::process::Command,
    std::time::{Duration, UNIX_EPOCH},
};

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn pairs(value: Option<&Value>) -> Vec<(String, &Value)> {
    value
        .and_then(Value::as_object)
        .map(|o| o.iter().map(|(k, v)| (k.to_string_lossy(), v)).collect())
        .unwrap_or_default()
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn list(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).unwrap_or_default()
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn repository() -> String {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    fs::canonicalize(repo)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn on_path(tool: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|d| d.join(tool)).find(|f| f.exists())
}

/// The `node` of this machine, links followed.
// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn node() -> String {
    let dirs: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    let found = on_path("node", &dirs).expect("node on PATH");
    fs::canonicalize(found)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
const APP: &str = r#"import { execSync } from "node:child_process";
const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => k.startsWith("STRADA_")).sort());
process.stdout.write(JSON.stringify({ entry: "ENTRY", argv: process.argv.slice(2), cwd: process.cwd(), env }) + "\n");
process.stderr.write("app stderr\n");
const how = process.env.APP || "0";
if (how.startsWith("sig:")) { execSync("kill -" + how.slice(4) + " " + process.pid); setTimeout(() => process.exit(99), 3000); }
else process.exitCode = Number(how);
"#;

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
const NPM: &str = r#"#!/bin/sh
echo "npm $* | $PWD" >> "$SB_LOG"
if [ "$1" = "--version" ]; then echo 9.9.9; echo noise >&2; exit ${NPM_VERSION_STATUS:-0}; fi
echo "npm says $*"
[ -n "$NPM_KILL" ] && kill -9 $$
[ "${NPM_STATUS:-0}" != 0 ] && exit $NPM_STATUS
if [ "$1" = install ]; then ln -s "$SB_REPO/node_modules" node_modules; fi
if [ "$2" = bootstrap ]; then mkdir -p dist; cp app.js dist/index.js; fi
exit 0
"#;

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn executable(path: &str) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn tree(t: &str) -> Value {
    fn walk(t: &str, rel: &str, out: &mut Vec<Value>) {
        let mut names: Vec<_> = fs::read_dir(format!("{t}/{rel}"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        for name in names {
            let child = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let ours = [
                "bin",
                "sys",
                "root/scripts",
                "root/strada",
                "root/strada.js",
                "root/app.js",
                "log",
            ];
            if ours.contains(&child.as_str()) {
                continue;
            }
            let full = format!("{t}/{child}");
            let found = fs::symlink_metadata(&full).unwrap();
            let mut row: Vec<Value> = vec![child.as_str().into()];
            if found.is_symlink() {
                row.push("link".into());
                out.push(Value::Array(row));
            } else if found.is_dir() {
                row.push("dir".into());
                out.push(Value::Array(row));
                if name != ".git" {
                    walk(t, &child, out);
                }
            } else {
                let exec = found.permissions().mode() & 0o111 != 0;
                row.push(if exec { "exec" } else { "file" }.into());
                let content = String::from_utf8_lossy(&fs::read(&full).unwrap()).replace(t, "$T");
                row.push(content.as_str().into());
                out.push(Value::Array(row));
            }
        }
    }
    let mut out = Vec::new();
    walk(t, "", &mut out);
    Value::Array(out)
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn world(spec: &Value, node: &str, repository: &str) -> Value {
    let temp = TempDir::new().unwrap();
    let t = temp.path();
    let at = |p: &str| format!("{t}/{p}");
    let fill = |s: &str| s.replace("$T", &t);
    let parents = |p: &str| fs::create_dir_all(Path::new(p).parent().unwrap()).unwrap();
    for dir in ["root/scripts", "home", "launch", "bin", "sys"] {
        fs::create_dir_all(at(dir)).unwrap();
    }
    symlink(env!("CARGO_BIN_EXE_sb-launcher"), at("root/strada")).unwrap();
    symlink(env!("CARGO_BIN_EXE_sb-launcher"), at("root/strada.js")).unwrap();
    // The wrappers the launcher writes name this file, and nothing here runs it.
    fs::write(at("root/scripts/source-launcher.mjs"), "").unwrap();
    fs::write(at("root/app.js"), APP.replace("ENTRY", "built")).unwrap();
    fs::write(at("bin/npm"), NPM).unwrap();
    executable(&at("bin/npm"));
    symlink(node, at("sys/node")).unwrap();
    let without: Vec<String> = list(spec.get("without")).iter().map(text).collect();
    for tool in [
        "bash", "sh", "env", "dirname", "git", "ln", "cp", "mkdir", "kill",
    ] {
        if without.iter().any(|w| w == tool) {
            continue;
        }
        if let Some(found) = on_path(tool, &["/usr/bin".into(), "/bin".into()]) {
            symlink(found, at(&format!("sys/{tool}"))).unwrap();
        }
    }
    for tool in &without {
        let _ = fs::remove_file(at(&format!("bin/{tool}")));
    }
    for (file, content) in pairs(spec.get("files")) {
        let content = match text(content).as_str() {
            "APP:source" => APP.replace("ENTRY", "source"),
            "APP:built" => APP.replace("ENTRY", "built"),
            other => fill(other),
        };
        parents(&at(&file));
        fs::write(at(&file), content).unwrap();
        fs::File::options()
            .write(true)
            .open(at(&file))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1500))
            .unwrap();
        // A file in `bin/` stands in for a program of the system.
        if file.starts_with("bin/") {
            executable(&at(&file));
        }
    }
    for (link, target) in pairs(spec.get("links")) {
        parents(&at(&link));
        let target = match text(target).as_str() {
            "$REPO/node_modules" => format!("{repository}/node_modules"),
            other => fill(other),
        };
        symlink(target, at(&link)).unwrap();
    }
    if spec.get("git").and_then(Value::as_bool) == Some(true) {
        let done = Command::new("git")
            .args(["init", "-q"])
            .current_dir(at("root"))
            .status()
            .unwrap();
        assert!(done.success());
    } else if !without.iter().any(|w| w == "git")
        && spec.get("files").and_then(|f| f.get("bin/git")).is_none()
    {
        // With no repository, git's words come from a git of fixed words, not an installed one.
        fs::write(
            at("bin/git"),
            "#!/bin/sh\necho 'fatal: the fake git finds no repository' >&2\nexit 128\n",
        )
        .unwrap();
        executable(&at("bin/git"));
    }
    for (file, seconds) in pairs(spec.get("times")) {
        let when = UNIX_EPOCH + Duration::from_secs_f64(seconds.as_number().unwrap());
        fs::File::options()
            .write(true)
            .open(at(&file))
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    let ceiling = Path::new(&t)
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut env = vec![
        ("PATH".to_owned(), format!("{}:{}", at("bin"), at("sys"))),
        ("HOME".to_owned(), at("home")),
        ("SB_LOG".to_owned(), at("log")),
        ("SB_REPO".to_owned(), repository.to_owned()),
        ("GIT_CEILING_DIRECTORIES".to_owned(), ceiling),
    ];
    env.extend(
        pairs(spec.get("env"))
            .into_iter()
            .map(|(k, v)| (k, fill(&text(v)))),
    );
    let tokens = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .replace(&t, "$T")
            .replace(node, "$NODE")
            .replace(repository, "$REPO")
            .split("(node:")
            .enumerate()
            .map(|(i, part)| {
                let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
                match rest.strip_prefix(')') {
                    Some(rest) if i > 0 => format!("$PID){rest}"),
                    _ => part.to_owned(),
                }
            })
            .collect::<Vec<_>>()
            .join("(node:")
    };
    let runs: Vec<Value> = list(spec.get("runs"))
        .iter()
        .map(|run| {
            let js = run.get("via").map(text).as_deref() == Some("js");
            let folder = run.get("at").map_or_else(|| "root".to_owned(), text);
            let name = if js { "strada.js" } else { "strada" };
            let program = at(&format!("{folder}/{name}"));
            let gone = run.get("gone").and_then(Value::as_bool) == Some(true);
            let mut command = if gone {
                fs::create_dir(at("gone")).unwrap();
                let mut shell = Command::new("/bin/sh");
                shell.args(["-c", "/bin/rmdir \"$PWD\" && exec \"$@\"", "sh"]);
                shell.arg(&program);
                shell.current_dir(at("gone"));
                shell
            } else {
                let mut command = Command::new(&program);
                command.current_dir(at("launch"));
                command
            };
            let done = command
                .args(list(run.get("args")).iter().map(|a| fill(&text(a))))
                .env_clear()
                .envs(env.iter().map(|(k, v)| (k, v)))
                .output()
                .unwrap();
            let signal = done.status.signal().map(|s| match s {
                libc::SIGHUP => "SIGHUP",
                libc::SIGINT => "SIGINT",
                libc::SIGABRT => "SIGABRT",
                libc::SIGKILL => "SIGKILL",
                libc::SIGUSR2 => "SIGUSR2",
                libc::SIGALRM => "SIGALRM",
                libc::SIGTERM => "SIGTERM",
                libc::SIGUSR1 => "SIGUSR1",
                _ => "other",
            });
            Value::Array(vec![
                done.status
                    .code()
                    .map_or(Value::Null, |c| f64::from(c).into()),
                signal.map_or(Value::Null, Into::into),
                tokens(&done.stdout).as_str().into(),
                tokens(&done.stderr).as_str().into(),
            ])
        })
        .collect();
    let log = fs::read_to_string(at("log"))
        .unwrap_or_default()
        .replace(&t, "$T");
    object([
        ("runs", Value::Array(runs)),
        ("log", log.as_str().into()),
        ("tree", tree(&t)),
    ])
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
fn replay_file(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-launcher");
    let (node, repository) = (node(), repository());
    let report = assert_replay(&path.join(name), |case| {
        Outcome::Ok(world(&case.input, &node, &repository))
    });
    println!("{report}");
}

// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
#[test]
fn recorded_commands() {
    replay_file("cli.json");
}

/// Inputs drawn after the port and its review (`SB_SEED=7340981`).
// Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git.
#[cfg(unix)]
#[test]
fn held_out_commands() {
    replay_file("heldout-cli.json");
}

/// Signal numbers that are Linux's own, and a current folder that is gone.
#[cfg(target_os = "linux")]
#[test]
fn recorded_commands_with_the_systems_own_answers() {
    replay_file("cli-linux.json");
}

/// A version manager's `node` is a link to a program of its own, which goes by the name it is
/// called with: followed, the link would name that program and not the Node it starts. Here it is
/// `echo`, which answers with the question.
#[cfg(unix)]
#[test]
fn a_node_that_is_a_link_to_another_program_is_asked_its_path() {
    let dir = sb_replay::TempDir::new().unwrap();
    std::os::unix::fs::symlink("/bin/echo", dir.join("node")).unwrap();
    let search = std::ffi::OsString::from(dir.path());
    assert_eq!(
        sb_launcher::strada::exec_path("node", Some(&search)),
        "-p process.execPath"
    );
}
