//! The cases recorded from `scripts/source-launcher.mjs` by
//! `rust/fixtures/sb-launcher/record.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use common::{Said, launcher};
use sb_js::json::{self, Value};
use sb_launcher::scripts::source_launcher::{
    InstallOptions, Launcher, LauncherError, RefreshOptions, UninstallOptions, install_command,
    path_env::{PathUpdate, merge_windows_user_path, remove_windows_user_path},
    refresh_installed_command_bindings, requires_prepared_source_checkout,
    roots::{RootsOptions, resolve_runtime_roots, source_checkout_flag_for_child},
    should_run_from_source,
    supervise::{NpmOptions, PortalOptions, build_npm_spawn, is_served_portal_stale},
    uninstall_command,
};
use sb_log::runtime_paths::{Env, Platform};
use sb_replay::{Case, Outcome, TempDir, object};

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn opt(value: &Value, name: &str) -> Option<String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

fn flag(value: &Value, name: &str) -> Option<bool> {
    value.get(name).and_then(Value::as_bool)
}

fn texts(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(text).collect()
}

fn pairs(value: &Value) -> Vec<(String, &Value)> {
    value
        .as_object()
        .map(|o| o.iter().map(|(k, v)| (k.to_string_lossy(), v)).collect())
        .unwrap_or_default()
}

fn environment(value: &Value) -> Env {
    pairs(value)
        .into_iter()
        .map(|(k, v)| (k, text(v)))
        .collect()
}

fn platform(value: &Value) -> Option<Platform> {
    opt(value, "platform").map(|p| {
        if p == "win32" {
            Platform::Win32
        } else {
            Platform::Posix
        }
    })
}

fn strings(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| s.as_str().into()).collect())
}

fn update(u: &PathUpdate) -> Value {
    object([
        ("updated", u.updated.into()),
        ("path", u.path.as_str().into()),
    ])
}

fn pure(case: &Case) -> Option<Value> {
    let args = case.input.as_array()?;
    let said = Rc::new(Said::default());
    let launcher = launcher("/no-such-repo", &said);
    Some(match case.op.as_str() {
        "merge" | "remove" => {
            let existing = args[0].as_str().map(|s| s.to_string_lossy());
            let change = if case.op == "merge" {
                merge_windows_user_path
            } else {
                remove_windows_user_path
            };
            update(&change(existing.as_deref(), &text(&args[1])))
        }
        "prepared" => {
            let args = texts(&args[0]);
            Value::Array(vec![
                should_run_from_source(&args).into(),
                requires_prepared_source_checkout(&args).into(),
            ])
        }
        "roots" => {
            let given = &args[0];
            let env = environment(given.get("env").unwrap());
            let roots = resolve_runtime_roots(
                &launcher,
                &RootsOptions {
                    platform: platform(given),
                    env: Some(env.clone()),
                    home_dir: opt(given, "homeDir"),
                    root_dir: opt(given, "rootDir"),
                    cwd: opt(given, "cwd"),
                    source_checkout: flag(given, "sourceCheckout"),
                },
            );
            Value::Array(vec![
                roots.install_root.as_str().into(),
                roots.source_checkout.into(),
                roots
                    .config_root
                    .replace(
                        &std::env::current_dir()
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        "$CWD",
                    )
                    .as_str()
                    .into(),
                source_checkout_flag_for_child(&env).into(),
            ])
        }
        "npm" => {
            let env = environment(&args[1]);
            let answers: Vec<bool> = args[3]
                .as_array()?
                .iter()
                .map(|b| b.as_bool().unwrap())
                .collect();
            let asked = RefCell::new(Vec::new());
            let exists = |file: &str| {
                asked.borrow_mut().push(file.to_owned());
                answers
                    .get(asked.borrow().len() - 1)
                    .copied()
                    .unwrap_or(false)
            };
            let extra = texts(&args[4]);
            let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
            let exec = text(&args[2]);
            let found = build_npm_spawn(
                &launcher,
                &extra,
                &NpmOptions {
                    platform: Some(if text(&args[0]) == "win32" {
                        Platform::Win32
                    } else {
                        Platform::Posix
                    }),
                    env: Some(&env),
                    exec_path: Some(&exec),
                    exists: Some(&exists),
                    path_impl: None,
                },
            );
            object([
                ("command", found.command.as_str().into()),
                ("args", strings(&found.args)),
                ("shell", found.shell.into()),
                ("asked", strings(&asked.borrow())),
            ])
        }
        _ => return None,
    })
}

/// The spec with `$T` put in. `native`: a path under it is spelled as this system joins one,
/// which is what a `PATH` entry has to equal.
fn expand(value: &Value, t: &str, native: bool) -> Value {
    match value {
        Value::String(s) => {
            let mut text = s.to_string_lossy();
            if native && text.contains("$T") {
                text = text.replace('/', std::path::MAIN_SEPARATOR_STR);
            }
            text.replace("$T", t).as_str().into()
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| expand(v, t, native)).collect())
        }
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), expand(v, t, native)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn build(spec: &Value, t: &str) {
    let at = |p: &str| PathBuf::from(format!("{t}/{p}"));
    let fill = |s: String| s.replace("$T", t);
    let empty = Value::Array(Vec::new());
    for dir in ["root/scripts".to_owned(), "home".to_owned()]
        .into_iter()
        .chain(texts(spec.get("dirs").unwrap_or(&empty)))
    {
        fs::create_dir_all(at(&dir)).unwrap();
    }
    fs::write(at("root/scripts/source-launcher.mjs"), "").unwrap();
    let section = |name: &str| spec.get(name).map(pairs).unwrap_or_default();
    let parents = |p: &str| fs::create_dir_all(at(p).parent().unwrap()).unwrap();
    for (file, content) in section("files") {
        parents(&file);
        fs::write(at(&file), fill(text(content))).unwrap();
        set_time(&at(&file), WRITTEN);
    }
    for (file, mode) in section("modes") {
        let mode = mode.as_number().unwrap() as u32;
        sb_log::node_fs::set_mode(at(&file), mode).unwrap();
    }
    for (link, target) in section("links") {
        parents(&link);
        sb_log::node_fs::symlink(&fill(text(target)), at(&link).to_str().unwrap()).unwrap();
    }
    if let Some(git) = spec.get("git") {
        if flag(git, "broken") == Some(true) {
            fs::write(at("root/.git"), format!("gitdir: {t}/moved-away\n")).unwrap();
        } else {
            let run = |args: &[&str]| {
                let done = Command::new("git")
                    .args(args)
                    .current_dir(at("root"))
                    .env("HOME", format!("{t}/no-home"))
                    .output()
                    .unwrap();
                assert!(done.status.success(), "git {args:?}");
            };
            run(&["init", "-q"]);
            for file in git.get("tracked").map(texts).unwrap_or_default() {
                run(&["--literal-pathspecs", "add", "-f", "--", &file]);
            }
        }
    }
    for (file, seconds) in section("times") {
        set_time(&at(&file), seconds.as_number().unwrap());
    }
}

/// The time of a file a world writes and says nothing else of.
const WRITTEN: f64 = 1500.0;

fn set_time(file: &Path, seconds: f64) {
    let at_time = UNIX_EPOCH + Duration::from_secs_f64(node_seconds(seconds));
    fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(at_time)
        .unwrap();
}

/// `utimesSync` keeps microseconds.
fn node_seconds(seconds: f64) -> f64 {
    (seconds * 1e6).round() / 1e6
}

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
            if child == "root/scripts" || child == "fakebin" {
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
                let exec = sb_log::node_fs::mode_of(&found) & 0o111 != 0;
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

type Events = Rc<RefCell<Vec<Value>>>;

fn event(events: &Events, items: Vec<Value>) {
    events.borrow_mut().push(Value::Array(items));
}

/// The console of a world: what it is told goes to the same list as the hooks' calls.
struct Shared {
    said: Rc<Said>,
    events: Events,
}

impl sb_launcher::scripts::source_launcher::Console for Shared {
    fn log(&self, line: &str) {
        event(&self.events, vec!["log".into(), line.into()]);
    }

    fn error(&self, line: &str) {
        event(&self.events, vec!["error".into(), line.into()]);
    }

    fn write(&self, line: &str) {
        event(&self.events, vec!["write".into(), line.into()]);
    }

    fn is_tty(&self) -> bool {
        self.said.is_tty()
    }

    fn read(&self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.said.read(buffer)
    }
}

fn call(launcher: &Launcher, call: &Value, events: &Events) -> Result<Value, LauncherError> {
    let empty = Value::Null;
    let options = call.get("options").unwrap();
    let hooks = call.get("hooks").unwrap_or(&empty);
    let env = options.get("env").map(environment);
    let sync_hook = |name: &'static str, answer: Option<String>| {
        answer.map(|answer| {
            let events = events.clone();
            move |dir: &str| {
                event(&events, vec![name.into(), dir.into()]);
                if answer == "throw" {
                    return Err(LauncherError::Uncaught("hook failed".to_owned()));
                }
                Ok(PathUpdate {
                    updated: answer == "updated",
                    path: "p".to_owned(),
                })
            }
        })
    };
    let mut sync = sync_hook("sync", opt(hooks, "sync"));
    let mut remove = sync_hook("remove", opt(hooks, "remove"));
    let mut deferred = hooks.get("deferred").map(|answer| {
        let answer = answer.clone();
        let events = events.clone();
        move |targets: &[String], dir: &str| {
            event(
                &events,
                vec!["deferred".into(), strings(targets), dir.into()],
            );
            if answer.as_str().is_some() {
                return Err(LauncherError::Uncaught("hook failed".to_owned()));
            }
            Ok(answer.as_bool() == Some(true))
        }
    });
    let mut confirm = flag(hooks, "confirm").map(|answer| {
        let events = events.clone();
        move |question: &str| {
            event(&events, vec!["confirm".into(), question.into()]);
            answer
        }
    });

    Ok(match text(call.get("fn").unwrap()).as_str() {
        "install" => {
            install_command(
                launcher,
                InstallOptions {
                    platform: platform(options),
                    env,
                    home_dir: opt(options, "homeDir"),
                    launcher_path: opt(options, "launcherPath"),
                    wrapper_kind: opt(options, "wrapperKind"),
                    install_dir: opt(options, "installDir"),
                    windows_path_sync: sync.as_mut().map(|f| f as _),
                },
            )?;
            Value::Null
        }
        "refresh" => refresh_installed_command_bindings(
            launcher,
            &RefreshOptions {
                platform: platform(options),
                env,
                home_dir: opt(options, "homeDir"),
                launcher_path: opt(options, "launcherPath"),
                install_dir: opt(options, "installDir"),
            },
        )?
        .into(),
        "uninstall" => {
            let result = uninstall_command(
                launcher,
                UninstallOptions {
                    platform: platform(options),
                    env,
                    home_dir: opt(options, "homeDir"),
                    purge_config: flag(options, "purgeConfig") == Some(true),
                    force: flag(options, "force") == Some(true),
                    confirm: confirm.as_mut().map(|f| f as _),
                    launcher_path: opt(options, "launcherPath"),
                    wrapper_kind: opt(options, "wrapperKind"),
                    root_dir: opt(options, "rootDir"),
                    source_checkout: flag(options, "sourceCheckout"),
                    cwd: opt(options, "cwd"),
                    install_dir: opt(options, "installDir"),
                    windows_path_remove_sync: remove.as_mut().map(|f| f as _),
                    windows_deferred_delete: deferred.as_mut().map(|f| f as _),
                },
            )?;
            object([
                ("removed", strings(&result.removed)),
                ("skipped", strings(&result.skipped)),
                ("purgeDeclined", result.purge_declined.into()),
                (
                    "purgeBlocked",
                    result
                        .purge_blocked
                        .map_or(Value::Null, |e| e.as_str().into()),
                ),
            ])
        }
        "stale" => is_served_portal_stale(
            launcher,
            &PortalOptions {
                env,
                portal_src_dir: opt(options, "portalSrcDir"),
                served_marker: opt(options, "servedMarker"),
            },
        )
        .into(),
        other => panic!("no such call {other}"),
    })
}

fn world(spec: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let t = temp.path();
    build(spec, &t);
    let events: Events = Rc::default();
    for raw in spec.get("calls").unwrap().as_array().unwrap() {
        let windows = raw
            .get("options")
            .is_some_and(|o| platform(o) == Some(Platform::Win32));
        let one = expand(raw, &t, windows);
        let said = Rc::new(Said::default());
        if let Some(chunks) = one.get("stdin").and_then(Value::as_array) {
            said.tty.set(flag(&one, "tty") != Some(false));
            said.input.borrow_mut().extend(
                chunks
                    .iter()
                    .map(|c| c.as_str().map(|s| s.to_string_lossy())),
            );
        }
        let mut launcher = launcher(&format!("{t}/root"), &said);
        let ceiling = Path::new(&t)
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        launcher
            .env
            .insert("GIT_CEILING_DIRECTORIES".to_owned(), ceiling);
        if let Some(words) = fake_words(spec) {
            fake_git(&format!("{t}/fakebin"), words);
            let path = launcher.env.get("PATH").cloned().unwrap_or_default();
            launcher
                .env
                .insert("PATH".to_owned(), format!("{t}/fakebin:{path}"));
        }
        launcher.console = Rc::new(Shared {
            said,
            events: events.clone(),
        });
        match call(&launcher, &one, &events) {
            Ok(result) => event(&events, vec!["result".into(), result]),
            Err(error) => event(
                &events,
                vec!["threw".into(), error.to_string().as_str().into()],
            ),
        }
    }
    let events = json::stringify(&Value::Array(events.take())).unwrap();
    // As the JSON text spells it: each `\` of a Windows path is doubled there.
    let events = json::parse(&events.replace(&t.replace('\\', "\\\\"), "$T")).unwrap();
    object([("events", events), ("tree", tree(&t))])
}

/// Where git cannot answer, a git of fixed words answers, so that no installed git decides.
fn fake_words(spec: &Value) -> Option<&'static str> {
    match spec.get("git") {
        None => Some("the fake git finds no repository"),
        Some(git) if flag(git, "broken") == Some(true) => {
            Some("the fake git finds the checkout broken")
        }
        Some(_) => None,
    }
}

fn fake_git(dir: &str, words: &str) {
    let file = format!("{dir}/git");
    fs::create_dir_all(dir).unwrap();
    let script = format!(
        "#!/bin/sh\nprintf '\\n  fatal: {words}  \\nhint: a second line\\n' >&2\nexit 128\n"
    );
    fs::write(&file, script).unwrap();
    sb_log::node_fs::set_mode(&file, 0o755).unwrap();
}

/// As recorded: with `/`, and no drive where `path.resolve` put the working directory's.
fn slashed(value: &Value) -> Value {
    match value {
        Value::String(text) => {
            let cwd = std::env::current_dir().unwrap();
            let drive: String = cwd.to_string_lossy().chars().take(2).collect();
            let text = text.to_string_lossy().replace('\\', "/").replace("//", "/");
            text.replace(&drive, "").as_str().into()
        }
        Value::Array(items) => Value::Array(items.iter().map(slashed).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), slashed(v))).collect())
        }
        other => other.clone(),
    }
}

/// Whether a POSIX install of the world is recorded as finding its own folder on a `PATH`
/// under `$T`.
fn found_on_a_posix_path(case: &Case) -> bool {
    let found = |call: &Value| {
        let Some(options) = call.get("options") else {
            return false;
        };
        let folder = opt(options, "installDir").unwrap_or_else(|| {
            format!("{}/.local/bin", opt(options, "homeDir").unwrap_or_default())
        });
        let path = options.get("env").and_then(|e| opt(e, "PATH"));
        opt(call, "fn").as_deref() == Some("install")
            && platform(options) != Some(Platform::Win32)
            && folder.contains("$T")
            && path.is_some_and(|p| p.split(':').any(|entry| entry == folder))
    };
    let calls = case.input.get("calls").and_then(Value::as_array);
    calls.is_some_and(|calls| calls.iter().any(found))
}

fn replay_file(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-launcher");
    let mut cases = sb_replay::load_here(&path.join(name)).unwrap();
    if cfg!(windows) {
        // Left out on Windows: a POSIX `PATH` is split on `:`, the drive's colon too, so no
        // entry of it is the folder the launcher was installed in.
        cases.retain(|case| !found_on_a_posix_path(case));
        for case in &mut cases {
            if let Outcome::Ok(value) = &mut case.expect {
                *value = slashed(value);
            }
        }
    }
    let run = |case: &Case| {
        let got = if case.op == "world" {
            world(&case.input)
        } else {
            pure(case).unwrap()
        };
        Outcome::Ok(if cfg!(windows) { slashed(&got) } else { got })
    };
    let report = sb_replay::replay(&cases, run);
    assert!(report.failed == 0, "{name}: {report}");
    println!("{report}");
}

#[test]
fn recorded_functions() {
    replay_file("functions.json");
}

/// What git says when it cannot answer is in these, the words being the fake git's.
// Unix only: the words are a `#!/bin/sh` fake git's.
#[cfg(unix)]
#[test]
fn recorded_functions_with_gits_words() {
    replay_file("functions-git.json");
}

/// The three functions taken from the runtime paths (`record-fold.ts`).
#[test]
fn recorded_folded_functions() {
    replay_file("fold.json");
}

/// Inputs drawn after the port and its review (`SB_SEED=7340981`).
#[test]
fn held_out_functions() {
    replay_file("heldout-functions.json");
}
