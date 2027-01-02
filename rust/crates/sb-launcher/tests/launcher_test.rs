//! Counterparts of `src/tests/integration/source-launcher.test.ts`, those about the Windows
//! scripts apart (`windows_scripts_test.rs`); `rust/fixtures/sb-launcher/ported-tests.txt`
//! names them.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use common::{Said, env, launcher};
use sb_launcher::scripts::source_launcher::{
    InstallOptions, Launcher, LauncherError, RefreshOptions, UninstallOptions, UninstallResult,
    install_command,
    path_env::{PathUpdate, merge_windows_user_path, remove_windows_user_path},
    refresh_installed_command_bindings, requires_prepared_source_checkout,
    roots::{RootsOptions, resolve_runtime_roots, source_checkout_flag_for_child},
    should_run_from_source,
    supervise::{
        NpmInvocation, NpmOptions, PortalOptions, build_npm_spawn, is_served_portal_stale,
        resolve_npm_invocation,
    },
    uninstall_command,
};
use sb_log::runtime_paths::{Env, Platform};
use sb_replay::TempDir;

fn exists(file: &str) -> bool {
    Path::new(file).exists()
}

fn read(file: &str) -> String {
    fs::read_to_string(file).unwrap()
}

fn write(file: &str, text: &str) {
    fs::create_dir_all(Path::new(file).parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn mkdir(dir: &str) {
    fs::create_dir_all(dir).unwrap();
}

fn silent(root: &str) -> (Launcher, Rc<Said>) {
    let said = Rc::new(Said::default());
    (launcher(root, &said), said)
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|a| (*a).to_owned()).collect()
}

fn source_launcher_script() -> String {
    sb_js::path::join(&["scripts", "source-launcher.mjs"])
}

// ----- isServedPortalStale -----

struct Portal {
    _temp: TempDir,
    source: String,
    marker: String,
}

fn portal() -> Portal {
    let temp = TempDir::new().unwrap();
    let source = temp.join("web-portal/src");
    let served = temp.join("dist/channels/web/static");
    mkdir(&source);
    mkdir(&served);
    Portal {
        source,
        marker: format!("{served}/index.html"),
        _temp: temp,
    }
}

fn stamp(file: &str, offset_seconds: i64) {
    let now = SystemTime::now();
    let by = Duration::from_secs(offset_seconds.unsigned_abs());
    let when = if offset_seconds < 0 {
        now - by
    } else {
        now + by
    };
    fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

fn stale(source: &str, marker: &str, variables: &[(&str, &str)]) -> bool {
    let (launcher, _) = silent("/no-such-root");
    is_served_portal_stale(
        &launcher,
        &PortalOptions {
            env: Some(env(variables)),
            portal_src_dir: Some(source.to_owned()),
            served_marker: Some(marker.to_owned()),
        },
    )
}

#[test]
fn is_stale_when_portal_source_is_newer_than_the_served_bundle() {
    let p = portal();
    write(&p.marker, "<html></html>");
    stamp(&p.marker, -10);
    let file = format!("{}/App.tsx", p.source);
    write(&file, "export const App = 1;");
    stamp(&file, 10);
    assert!(stale(&p.source, &p.marker, &[]));
}

#[test]
fn is_fresh_when_the_served_bundle_is_newer_than_all_portal_source() {
    let p = portal();
    let file = format!("{}/App.tsx", p.source);
    write(&file, "export const App = 1;");
    stamp(&file, -10);
    write(&p.marker, "<html></html>");
    stamp(&p.marker, 10);
    assert!(!stale(&p.source, &p.marker, &[]));
}

#[test]
fn treats_a_missing_served_bundle_as_stale() {
    let p = portal();
    write(&format!("{}/App.tsx", p.source), "x");
    assert!(stale(&p.source, &p.marker, &[]));
}

#[test]
fn is_never_stale_for_a_packaged_install_with_no_portal_source_dir() {
    let p = portal();
    write(&p.marker, "<html></html>");
    let missing = format!("{}-does-not-exist", p.source);
    assert!(!stale(&missing, &p.marker, &[]));
}

#[test]
fn respects_the_strada_skip_stale_rebuild_opt_out_even_when_stale() {
    let p = portal();
    write(&p.marker, "<html></html>");
    stamp(&p.marker, -10);
    let file = format!("{}/App.tsx", p.source);
    write(&file, "x");
    stamp(&file, 10);
    assert!(!stale(
        &p.source,
        &p.marker,
        &[("STRADA_SKIP_STALE_REBUILD", "1")]
    ));
}

// ----- install, refresh, uninstall -----

fn unix_env(home: &str, extra: &[(&str, &str)]) -> Env {
    let mut vars = env(&[
        ("PATH", &std::env::var("PATH").unwrap()),
        ("HOME", home),
        ("SHELL", "/bin/zsh"),
    ]);
    vars.insert("XDG_BIN_HOME".to_owned(), format!("{home}/.local/bin"));
    vars.extend(env(extra));
    vars
}

fn install_posix(launcher: &Launcher, vars: &Env, home: &str) {
    install_command(
        launcher,
        InstallOptions {
            platform: Some(Platform::Posix),
            env: Some(vars.clone()),
            home_dir: Some(home.to_owned()),
            launcher_path: Some(format!("{}/strada", launcher.root_dir)),
            ..InstallOptions::default()
        },
    )
    .unwrap();
}

fn install_windows(launcher: &Launcher, vars: Env, home: &str, updated: bool, calls: &mut usize) {
    let mut sync = |dir: &str| -> Result<PathUpdate, LauncherError> {
        *calls += 1;
        Ok(PathUpdate {
            updated,
            path: dir.to_owned(),
        })
    };
    install_command(
        launcher,
        InstallOptions {
            platform: Some(Platform::Win32),
            env: Some(vars),
            home_dir: Some(home.to_owned()),
            launcher_path: Some("C:\\Repo\\Strada.Brain\\strada.ps1".to_owned()),
            windows_path_sync: Some(&mut sync),
            ..InstallOptions::default()
        },
    )
    .unwrap();
}

#[cfg(unix)]
use sb_launcher::scripts::source_launcher::supervise::{PathFlavour, npm_command};

#[cfg(unix)]
#[test]
fn installs_user_local_wrappers_and_updates_the_detected_zsh_profile_idempotently() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    let temp = TempDir::new().unwrap();
    let home = temp.join("launcher home");
    let bin = format!("{home}/.local/bin");
    let outside = format!("{home}/outside");
    let root = temp.join("checkout");
    mkdir(&outside);
    mkdir(&root);
    let script = format!("{root}/strada");
    symlink(env!("CARGO_BIN_EXE_sb-launcher"), &script).unwrap();
    write(&format!("{root}/scripts/source-launcher.mjs"), "");
    let run = |program: &str, arguments: &[&str], path: Option<String>| {
        let mut vars = unix_env(&home, &[]);
        if let Some(path) = path {
            vars.insert("PATH".to_owned(), path);
        }
        let done = Command::new(program)
            .args(arguments)
            .current_dir(&outside)
            .env_clear()
            .envs(&vars)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
        String::from_utf8(done.stdout).unwrap()
    };

    let first = run(&script, &["install-command"], None);
    assert!(first.contains("Installed user-local Strada commands:"));
    assert!(first.contains("Updated shell profile:"));
    assert!(first.contains("without changing directories"));
    assert!(first.contains(&format!("{script} setup")));
    assert!(first.contains(&format!("{script} doctor")));
    assert!(exists(&format!("{bin}/strada")));
    assert!(exists(&format!("{bin}/strada-brain")));

    let profile = read(&format!("{home}/.zshrc"));
    assert!(profile.contains("# >>> Strada command >>>"));
    assert!(profile.contains(&format!("export PATH=\"{bin}:$PATH\"")));

    let second = run(&script, &["install-command"], None);
    assert!(second.contains("Shell profile already contains the Strada PATH entry:"));
    let profile = read(&format!("{home}/.zshrc"));
    assert_eq!(profile.matches("# >>> Strada command >>>").count(), 1);

    // The written wrapper starts `source-launcher.mjs` with Node; it is the repository's here,
    // so `--help` is asked of the real app.
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    fs::remove_dir_all(format!("{root}/scripts")).unwrap();
    symlink(repository.join("scripts"), format!("{root}/scripts")).unwrap();
    let path = format!("{bin}:{}", std::env::var("PATH").unwrap());
    let help = run(&format!("{bin}/strada"), &["--help"], Some(path));
    for expected in ["Usage: strada", "--web", "--terminal"] {
        assert!(help.contains(expected), "{help}");
    }
}

#[test]
fn generates_windows_launchers_in_localappdata_strada_bin_and_keeps_path_updates_idempotent() {
    let temp = TempDir::new().unwrap();
    let home = temp.join("windows launcher");
    let local = format!("{home}/AppData/Local");
    let installed = sb_js::path::join(&[&local, "Strada", "bin"]);
    let (launcher, _) = silent(&temp.join("checkout"));
    let mut calls = 0;
    let vars = |path: &str| env(&[("LOCALAPPDATA", &local), ("PATH", path)]);
    install_windows(&launcher, vars(""), &home, true, &mut calls);
    install_windows(&launcher, vars(&installed), &home, false, &mut calls);

    for name in ["strada.cmd", "strada.ps1"] {
        assert!(read(&format!("{installed}/{name}")).contains(&source_launcher_script()));
    }
    assert_eq!(calls, 2);
    assert_eq!(
        merge_windows_user_path(Some(""), &installed),
        PathUpdate {
            updated: true,
            path: installed.clone()
        }
    );
    let both = format!("{installed};C:\\Tools");
    assert_eq!(
        merge_windows_user_path(Some(&both), &installed),
        PathUpdate {
            updated: false,
            path: both.clone()
        }
    );
}

#[test]
fn refreshes_existing_posix_user_local_wrappers_without_reinstalling_shell_profile_state() {
    let temp = TempDir::new().unwrap();
    let home = temp.join("refresh");
    let bin = format!("{home}/.local/bin");
    for name in ["strada", "strada-brain"] {
        write(&format!("{bin}/{name}"), "#!/bin/sh\necho stale\n");
    }
    let (launcher, _) = silent(&temp.join("checkout"));
    let refreshed = refresh_installed_command_bindings(
        &launcher,
        &RefreshOptions {
            platform: Some(Platform::Posix),
            env: Some(env(&[("HOME", &home), ("XDG_BIN_HOME", &bin)])),
            home_dir: Some(home.clone()),
            install_dir: Some(bin.clone()),
            launcher_path: Some(format!("{bin}/strada")),
        },
    )
    .unwrap();
    assert!(refreshed);
    for name in ["strada", "strada-brain"] {
        assert!(read(&format!("{bin}/{name}")).contains(&source_launcher_script()));
    }
    assert!(!exists(&format!("{home}/.zshrc")));
}

#[test]
fn skips_wrapper_refresh_when_the_current_launcher_is_repo_local() {
    let temp = TempDir::new().unwrap();
    let home = temp.join("no-refresh");
    let bin = format!("{home}/.local/bin");
    let (launcher, _) = silent(&temp.join("checkout"));
    let refreshed = refresh_installed_command_bindings(
        &launcher,
        &RefreshOptions {
            env: Some(unix_env(&home, &[])),
            home_dir: Some(home.clone()),
            launcher_path: Some(temp.join("checkout/strada")),
            ..RefreshOptions::default()
        },
    )
    .unwrap();
    assert!(!refreshed);
    assert!(!exists(&format!("{bin}/strada")));
    assert!(!exists(&format!("{bin}/strada-brain")));
}

#[test]
fn refreshes_existing_windows_user_local_wrappers_without_rerunning_path_setup() {
    let temp = TempDir::new().unwrap();
    let home = temp.join("windows refresh");
    let local = format!("{home}/AppData/Local");
    let installed = sb_js::path::join(&[&local, "Strada", "bin"]);
    write(
        &format!("{installed}/strada.cmd"),
        "@echo off\r\necho stale\r\n",
    );
    write(&format!("{installed}/strada.ps1"), "Write-Host 'stale'\n");
    let (launcher, _) = silent(&temp.join("checkout"));
    let refreshed = refresh_installed_command_bindings(
        &launcher,
        &RefreshOptions {
            platform: Some(Platform::Win32),
            env: Some(env(&[("LOCALAPPDATA", &local), ("PATH", "")])),
            home_dir: Some(home),
            launcher_path: Some(format!("{installed}/strada.ps1")),
            install_dir: None,
        },
    )
    .unwrap();
    assert!(refreshed);
    for name in ["strada.cmd", "strada.ps1"] {
        assert!(read(&format!("{installed}/{name}")).contains(&source_launcher_script()));
    }
}

/// The `shouldRunFromSource` half stands in sb-app too, for the copy that crate keeps.
#[test]
fn runs_repo_cli_commands_from_source_and_only_prepares_web_launches() {
    for list in [
        &["cli"][..],
        &["start", "--channel", "cli"],
        &["doctor"],
        &["update"],
        &["version-info"],
        &["kill"],
        &["stop"],
        &["restart"],
        &["status"],
    ] {
        assert!(should_run_from_source(&args(list)), "{list:?}");
    }
    for list in [
        &[][..],
        &["setup", "--web"],
        &["--web"],
        &["start"],
        &["start", "--channel", "web"],
    ] {
        assert!(requires_prepared_source_checkout(&args(list)), "{list:?}");
    }
    for list in [
        &["setup", "--terminal"][..],
        &["doctor"],
        &["update"],
        &["version-info"],
        &["kill"],
        &["stop"],
        &["restart"],
        &["status"],
        &["start", "--channel", "cli"],
    ] {
        assert!(!requires_prepared_source_checkout(&args(list)), "{list:?}");
    }
}

fn git_init(repo: &str) {
    let done = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(done.status.success());
}

#[test]
fn uninstalls_posix_wrappers_removes_managed_profile_files_and_resets_a_source_checkout_with_purge_config()
 {
    let temp = TempDir::new().unwrap();
    let home = temp.join("home");
    let repo = temp.join("repo");
    let external = format!("{home}/external-strada.log");
    let bin = format!("{home}/.local/bin");
    let vars = unix_env(&home, &[]);
    mkdir(&home);
    mkdir(&repo);
    let (mut launcher, _) = silent(&temp.join("checkout"));
    launcher.env.clone_from(&vars);
    install_posix(&launcher, &vars, &home);

    // A real repository: the purge asks git what it tracks and keeps all of it.
    git_init(&repo);
    let folders = [
        ".strada-memory",
        ".whatsapp-session",
        "data",
        "node_modules",
        "dist",
        "web-portal/node_modules",
        "web-portal/dist",
    ];
    for folder in folders {
        mkdir(&format!("{repo}/{folder}"));
    }
    write(
        &format!("{repo}/.env"),
        &[
            "MEMORY_DB_PATH=.strada-memory",
            "WHATSAPP_SESSION_PATH=.whatsapp-session",
            &format!("LOG_FILE={external}"),
            "DAEMON_HEARTBEAT_FILE=./HEARTBEAT.md",
        ]
        .join("\n"),
    );
    let files = [
        "strada-brain-error.log",
        "strada-brain-sync.log",
        "HEARTBEAT.md",
        "data/tasks.db",
        "data/learning.db",
        "dist/index.js",
        "web-portal/dist/index.html",
    ];
    for file in files {
        write(&format!("{repo}/{file}"), "x\n");
    }
    write(&external, "external\n");

    uninstall_command(
        &launcher,
        UninstallOptions {
            platform: Some(Platform::Posix),
            env: Some(vars),
            home_dir: Some(home.clone()),
            root_dir: Some(repo.clone()),
            source_checkout: Some(true),
            purge_config: true,
            force: true,
            ..UninstallOptions::default()
        },
    )
    .unwrap();

    assert!(!exists(&format!("{bin}/strada")));
    assert!(!exists(&format!("{bin}/strada-brain")));
    assert!(!exists(&format!("{home}/.zshrc")));
    for gone in folders.into_iter().chain(files).chain([".env"]) {
        assert!(!exists(&format!("{repo}/{gone}")), "{gone}");
    }
    assert!(exists(&external));
}

/// Installs, then purges a packaged install whose state is where `STRADA_HOME` says.
fn purge_packaged(temp: &TempDir, extra: &[(&str, &str)], state: &str) -> String {
    let home = temp.join("home");
    let install_root = temp.join("install");
    mkdir(&home);
    mkdir(&install_root);
    let vars = unix_env(&home, extra);
    let (launcher, _) = silent(&temp.join("checkout"));
    install_posix(&launcher, &vars, &home);
    write(&format!("{state}/.env"), "MEMORY_DB_PATH=.strada-memory\n");
    mkdir(&format!("{state}/.strada-memory"));
    write(&format!("{state}/strada-brain-sync.log"), "sync\n");
    uninstall_command(
        &launcher,
        UninstallOptions {
            platform: Some(Platform::Posix),
            env: Some(vars),
            home_dir: Some(home.clone()),
            root_dir: Some(install_root),
            source_checkout: Some(false),
            purge_config: true,
            ..UninstallOptions::default()
        },
    )
    .unwrap();
    for gone in [".local/bin/strada", ".local/bin/strada-brain", ".zshrc"] {
        assert!(!exists(&format!("{home}/{gone}")), "{gone}");
    }
    home
}

#[test]
fn purges_packaged_runtime_state_from_strada_home_instead_of_assuming_the_install_root() {
    let temp = TempDir::new().unwrap();
    let state = temp.join("home/.portable-strada");
    purge_packaged(&temp, &[("STRADA_HOME", &state)], &state);
    assert!(!exists(&state));
}

#[test]
fn resolves_relative_strada_home_against_the_original_launch_cwd_during_uninstall() {
    let temp = TempDir::new().unwrap();
    let launch = temp.join("launch");
    let state = format!("{launch}/portable-strada-home");
    let home = purge_packaged(
        &temp,
        &[
            ("STRADA_HOME", "portable-strada-home"),
            ("STRADA_LAUNCH_CWD", &launch),
        ],
        &state,
    );
    assert!(!exists(&state));
    assert!(!exists(&format!("{home}/portable-strada-home")));
}

struct WindowsInstall {
    temp: TempDir,
    home: String,
    local: String,
    installed: String,
}

fn windows_install() -> WindowsInstall {
    let temp = TempDir::new().unwrap();
    let home = temp.join("windows uninstall");
    let local = format!("{home}/AppData/Local");
    let installed = sb_js::path::join(&[&local, "Strada", "bin"]);
    let (launcher, _) = silent(&temp.join("checkout"));
    let vars = env(&[("LOCALAPPDATA", &local), ("PATH", "")]);
    install_windows(&launcher, vars, &home, true, &mut 0);
    WindowsInstall {
        temp,
        home,
        local,
        installed,
    }
}

#[test]
fn uninstalls_windows_wrappers_and_removes_the_install_dir_from_the_user_path() {
    let w = windows_install();
    let (launcher, _) = silent(&w.temp.join("checkout"));
    let mut removed_from_path = Vec::new();
    let mut remove = |dir: &str| -> Result<PathUpdate, LauncherError> {
        removed_from_path.push(dir.to_owned());
        Ok(PathUpdate {
            updated: true,
            path: String::new(),
        })
    };
    uninstall_command(
        &launcher,
        UninstallOptions {
            platform: Some(Platform::Win32),
            env: Some(env(&[("LOCALAPPDATA", &w.local), ("PATH", &w.installed)])),
            home_dir: Some(w.home.clone()),
            windows_path_remove_sync: Some(&mut remove),
            ..UninstallOptions::default()
        },
    )
    .unwrap();
    assert!(!exists(&format!("{}/strada.cmd", w.installed)));
    assert!(!exists(&format!("{}/strada.ps1", w.installed)));
    assert_eq!(removed_from_path, std::slice::from_ref(&w.installed));
    assert_eq!(
        remove_windows_user_path(Some(&format!("{};C:\\Tools", w.installed)), &w.installed),
        PathUpdate {
            updated: true,
            path: "C:\\Tools".to_owned()
        }
    );
}

#[test]
fn schedules_deletion_of_the_active_windows_launcher_when_uninstall_runs_through_the_bare_command()
{
    let w = windows_install();
    let (launcher, _) = silent(&w.temp.join("checkout"));
    let mut scheduled = Vec::new();
    let mut deferred = |targets: &[String], dir: &str| -> Result<bool, LauncherError> {
        scheduled.push((targets.to_vec(), dir.to_owned()));
        for target in targets {
            fs::remove_file(target).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
        Ok(true)
    };
    let mut removed_from_path = Vec::new();
    let mut remove = |dir: &str| -> Result<PathUpdate, LauncherError> {
        removed_from_path.push(dir.to_owned());
        Ok(PathUpdate {
            updated: true,
            path: String::new(),
        })
    };
    uninstall_command(
        &launcher,
        UninstallOptions {
            platform: Some(Platform::Win32),
            env: Some(env(&[("LOCALAPPDATA", &w.local), ("PATH", &w.installed)])),
            home_dir: Some(w.home.clone()),
            launcher_path: Some(format!("{}/strada.cmd", w.installed)),
            windows_path_remove_sync: Some(&mut remove),
            windows_deferred_delete: Some(&mut deferred),
            ..UninstallOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        scheduled,
        [(
            vec![sb_js::path::join(&[&w.installed, "strada.cmd"])],
            w.installed.clone()
        )]
    );
    assert_eq!(removed_from_path, std::slice::from_ref(&w.installed));
    for gone in ["strada.cmd", "strada.ps1", ""] {
        assert!(!exists(&format!("{}/{gone}", w.installed)));
    }
}

// ----- uninstall --purge-config in a source checkout -----

struct Checkout {
    _temp: TempDir,
    home: String,
    repo: String,
}

fn git(repo: &str, arguments: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(arguments)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

fn checkout() -> Checkout {
    let temp = TempDir::new().unwrap();
    // Spelled as `path` joins it, which is how the launcher names it.
    let (home, repo) = (
        temp.join("home"),
        sb_js::path::join(&[&temp.path(), "repo"]),
    );
    mkdir(&home);
    mkdir(&repo);
    git(&repo, &["init", "-q"]);
    write(&format!("{repo}/src/index.ts"), "export {};\n");
    write(
        &format!("{repo}/HEARTBEAT.md"),
        "# Strada Brain Daemon Triggers\n",
    );
    git(&repo, &["add", "src/index.ts", "HEARTBEAT.md"]);
    git(&repo, &["commit", "-q", "-m", "fixture"]);
    write(
        &format!("{repo}/.env"),
        "MEMORY_DB_PATH=src\nLOG_FILE=.git/config\nWHATSAPP_SESSION_PATH=notes",
    );
    write(&format!("{repo}/notes/todo.txt"), "mine\n");
    write(&format!("{repo}/strada-brain-sync.log"), "sync\n");
    mkdir(&format!("{repo}/dist"));
    Checkout {
        _temp: temp,
        home,
        repo,
    }
}

fn expect_developer_files_kept(repo: &str) {
    assert_eq!(read(&format!("{repo}/src/index.ts")), "export {};\n");
    assert_eq!(
        read(&format!("{repo}/HEARTBEAT.md")),
        "# Strada Brain Daemon Triggers\n"
    );
    for kept in [".git/HEAD", ".git/config", "notes/todo.txt"] {
        assert!(exists(&format!("{repo}/{kept}")), "{kept}");
    }
}

#[derive(Default)]
struct Purge<'a> {
    platform: Option<Platform>,
    wrapper_kind: Option<&'a str>,
    force: bool,
    confirm: Option<&'a mut dyn FnMut(&str) -> bool>,
    said: Rc<Said>,
}

fn uninstall_from(home: &str, repo: &str, purge: Purge<'_>) -> (UninstallResult, String) {
    let platform = purge.platform.unwrap_or(Platform::Posix);
    let vars = unix_env(
        home,
        &[
            ("ZDOTDIR", home),
            ("XDG_CONFIG_HOME", &format!("{home}/.config")),
            ("LOCALAPPDATA", &format!("{home}/AppData/Local")),
        ],
    );
    let mut launcher = launcher(&format!("{home}/elsewhere"), &purge.said);
    launcher.env.clone_from(&vars);
    let mut remove = |_: &str| -> Result<PathUpdate, LauncherError> {
        Ok(PathUpdate {
            updated: false,
            path: String::new(),
        })
    };
    let mut deferred = |_: &[String], _: &str| -> Result<bool, LauncherError> { Ok(true) };
    // The hooks share one lifetime, so the caller's is called through one of this function's.
    let asks = purge.confirm.is_some();
    let mut outer = purge.confirm;
    let mut confirm = |question: &str| outer.as_mut().is_some_and(|ask| ask(question));
    let result = uninstall_command(
        &launcher,
        UninstallOptions {
            platform: Some(platform),
            env: Some(vars),
            home_dir: Some(home.to_owned()),
            root_dir: Some(repo.to_owned()),
            source_checkout: Some(true),
            purge_config: true,
            force: purge.force,
            confirm: asks.then_some(&mut confirm as _),
            wrapper_kind: purge.wrapper_kind.map(str::to_owned),
            windows_path_remove_sync: Some(&mut remove),
            windows_deferred_delete: Some(&mut deferred),
            ..UninstallOptions::default()
        },
    )
    .unwrap();
    let output = purge.said.lines();
    (result, output)
}

#[test]
fn names_what_it_would_delete_asks_and_deletes_nothing_on_a_no() {
    let c = checkout();
    let said = Rc::new(Said::default());
    let seen = said.clone();
    let mut asked = 0;
    let mut named_before_asking = String::new();
    let mut confirm = |_: &str| {
        asked += 1;
        named_before_asking = seen.lines();
        false
    };
    let (result, _) = uninstall_from(
        &c.home,
        &c.repo,
        Purge {
            confirm: Some(&mut confirm),
            said,
            ..Purge::default()
        },
    );

    assert_eq!(asked, 1);
    for doomed in [".env", "strada-brain-sync.log", "dist"] {
        assert!(named_before_asking.contains(&sb_js::path::join(&[&c.repo, doomed])));
    }
    let kept = sb_js::path::join(&[&c.repo, "src"]);
    assert!(!named_before_asking.contains(&format!("  {kept}\n")));
    expect_developer_files_kept(&c.repo);
    assert!(read(&format!("{}/.env", c.repo)).contains("MEMORY_DB_PATH=src"));
    assert!(exists(&format!("{}/strada-brain-sync.log", c.repo)));
    assert!(exists(&format!("{}/dist", c.repo)));
    assert!(
        !result
            .removed
            .iter()
            .any(|entry| entry.starts_with(&c.repo))
    );
}

#[test]
fn with_force_deletes_stradas_state_and_the_env_but_never_a_tracked_path_or_a_folder_the_env_names()
{
    let c = checkout();
    let mut asked = 0;
    let mut confirm = |_: &str| {
        asked += 1;
        true
    };
    uninstall_from(
        &c.home,
        &c.repo,
        Purge {
            force: true,
            confirm: Some(&mut confirm),
            ..Purge::default()
        },
    );
    assert_eq!(asked, 0);
    expect_developer_files_kept(&c.repo);
    for gone in [".env", "strada-brain-sync.log", "dist"] {
        assert!(!exists(&format!("{}/{gone}", c.repo)), "{gone}");
    }
}

fn names_the_launcher_after_a_no(platform: Platform, kind: &str, command: impl Fn(&str) -> String) {
    let c = checkout();
    let mut confirm = |_: &str| false;
    let (result, output) = uninstall_from(
        &c.home,
        &c.repo,
        Purge {
            platform: Some(platform),
            wrapper_kind: Some(kind),
            confirm: Some(&mut confirm),
            ..Purge::default()
        },
    );
    let line = format!("{} uninstall --purge-config --force", command(&c.repo));
    assert!(output.contains(&line), "{output}");
    assert!(result.purge_declined);
    assert!(exists(&format!("{}/.env", c.repo)));
}

#[test]
fn after_a_no_it_names_the_checkouts_own_posix_launcher_to_rerun_with_force() {
    names_the_launcher_after_a_no(Platform::Posix, "posix", |repo| {
        format!("'{}'", sb_js::path::join(&[repo, "strada"]))
    });
}

#[test]
fn after_a_no_it_names_the_checkouts_own_powershell_launcher_to_rerun_with_force() {
    names_the_launcher_after_a_no(Platform::Win32, "powershell", |repo| {
        format!("& '{}'", sb_js::path::join(&[repo, "strada.ps1"]))
    });
}

#[test]
fn after_a_no_it_names_the_checkouts_own_cmd_launcher_to_rerun_with_force() {
    names_the_launcher_after_a_no(Platform::Win32, "cmd", |repo| {
        format!("\"{}\"", sb_js::path::join(&[repo, "strada.cmd"]))
    });
}

#[test]
fn says_nothing_was_purged_and_gits_reason_when_git_cannot_say_what_it_tracks() {
    let temp = TempDir::new().unwrap();
    let (home, repo) = (temp.join("home"), temp.join("repo"));
    mkdir(&home);
    write(
        &format!("{repo}/.git"),
        &format!("gitdir: {repo}/moved-away\n"),
    );
    write(&format!("{repo}/.env"), "KIMI_API_KEY=k\n");
    write(&format!("{repo}/strada-brain-sync.log"), "sync\n");
    mkdir(&format!("{repo}/dist"));

    let (result, output) = uninstall_from(
        &home,
        &repo,
        Purge {
            force: true,
            ..Purge::default()
        },
    );
    assert!(!output.contains("were purged"));
    assert!(output.contains(&format!("Nothing under {repo} was purged")));
    assert!(output.lines().any(|line| {
        line.strip_prefix("git said: ")
            .is_some_and(|r| !r.is_empty())
    }));
    assert!(result.purge_blocked.is_some());
    for kept in [".env", "strada-brain-sync.log", "dist"] {
        assert!(exists(&format!("{repo}/{kept}")), "{kept}");
    }
}

/// Runs only where the volume opens a file by a differently-cased name, as macOS does.
#[test]
fn keeps_tracked_files_and_git_metadata_that_a_differently_cased_env_value_names() {
    let c = checkout();
    if !exists(&format!("{}/SRC/index.ts", c.repo)) {
        return;
    }
    write(
        &format!("{}/.env", c.repo),
        "LOG_FILE=.GIT/config\nMEMORY_DB_PATH=heartbeat.md\nWHATSAPP_SESSION_PATH=SRC/index.ts",
    );
    uninstall_from(
        &c.home,
        &c.repo,
        Purge {
            force: true,
            ..Purge::default()
        },
    );
    expect_developer_files_kept(&c.repo);
    assert!(!exists(&format!("{}/strada-brain-sync.log", c.repo)));
}

#[test]
fn finds_the_heartbeat_file_under_the_apps_strada_daemon_heartbeat_file_and_under_the_old_name_too()
{
    for key in ["STRADA_DAEMON_HEARTBEAT_FILE", "DAEMON_HEARTBEAT_FILE"] {
        let c = checkout();
        write(&format!("{}/.env", c.repo), &format!("{key}=triggers.md\n"));
        write(&format!("{}/triggers.md", c.repo), "# mine\n");
        uninstall_from(
            &c.home,
            &c.repo,
            Purge {
                force: true,
                ..Purge::default()
            },
        );
        assert!(!exists(&format!("{}/triggers.md", c.repo)), "{key}");
        expect_developer_files_kept(&c.repo);
    }
}

#[cfg(unix)]
#[test]
fn exits_non_zero_and_keeps_gits_error_off_the_terminal_when_git_cannot_answer() {
    use std::os::unix::fs::symlink;

    let temp = TempDir::new().unwrap();
    let (home, root) = (temp.join("home"), temp.join("checkout"));
    mkdir(&home);
    mkdir(&root);
    symlink(env!("CARGO_BIN_EXE_sb-launcher"), format!("{root}/strada")).unwrap();
    write(&format!("{root}/scripts/source-launcher.mjs"), "");
    // `STRADA_SOURCE_CHECKOUT=true` forced over a tree with no `.git`.
    write(&format!("{root}/.env"), "KIMI_API_KEY=k\n");
    write(&format!("{root}/strada-brain-sync.log"), "sync\n");

    let run = std::process::Command::new(format!("{root}/strada"))
        .args(["uninstall", "--purge-config", "--force"])
        .current_dir(&root)
        .env_clear()
        .envs(unix_env(
            &home,
            &[
                ("ZDOTDIR", &home),
                ("XDG_CONFIG_HOME", &format!("{home}/.config")),
                ("STRADA_SOURCE_CHECKOUT", "true"),
                ("GIT_CEILING_DIRECTORIES", &temp.path()),
            ],
        ))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains(&format!("Nothing under {root} was purged")),
        "{stdout}"
    );
    assert!(stdout.contains("git said: "));
    assert!(!String::from_utf8_lossy(&run.stderr).contains("fatal:"));
    assert_eq!(run.status.code(), Some(1));
    assert!(exists(&format!("{root}/.env")));
    assert!(exists(&format!("{root}/strada-brain-sync.log")));
}

// ----- STRADA_SOURCE_CHECKOUT in three states -----

#[test]
fn false_moves_the_config_root_to_the_app_home_even_inside_a_checkout() {
    let temp = TempDir::new().unwrap();
    let checkout = temp.join("checkout");
    mkdir(&format!("{checkout}/.git"));
    let (launcher, _) = silent(&checkout);
    let roots = |platform, home: &str, vars: Env| {
        resolve_runtime_roots(
            &launcher,
            &RootsOptions {
                platform: Some(platform),
                env: Some(vars),
                home_dir: Some(home.to_owned()),
                root_dir: Some(checkout.clone()),
                cwd: Some("/Users/tester/.strada".to_owned()),
                source_checkout: None,
            },
        )
    };
    let unix = |vars: &[(&str, &str)]| roots(Platform::Posix, "/Users/tester", env(vars));
    let off = unix(&[("STRADA_SOURCE_CHECKOUT", "false")]);
    assert!(!off.source_checkout);
    let config = sb_js::path::join(&["/Users/tester", ".strada"]);
    assert_eq!(off.config_root, config);
    let local = "C:\\Users\\tester\\AppData\\Local";
    let windows = roots(
        Platform::Win32,
        "C:\\Users\\tester",
        env(&[("STRADA_SOURCE_CHECKOUT", "false"), ("LOCALAPPDATA", local)]),
    );
    assert!(!windows.source_checkout);
    assert_eq!(windows.config_root, sb_js::path::join(&[local, "Strada"]));
    for yes in ["true", "1", "YES"] {
        assert!(
            unix(&[("STRADA_SOURCE_CHECKOUT", yes)]).source_checkout,
            "{yes}"
        );
    }
    for no in ["0", " No "] {
        assert!(
            !unix(&[("STRADA_SOURCE_CHECKOUT", no)]).source_checkout,
            "{no}"
        );
    }
    assert!(unix(&[]).source_checkout);
    for quiet in ["", "maybe"] {
        assert!(
            unix(&[("STRADA_SOURCE_CHECKOUT", quiet)]).source_checkout,
            "{quiet}"
        );
    }
}

fn purge_with_an_explicit_false(platform: Platform) {
    let temp = TempDir::new().unwrap();
    let (home, repo) = (temp.join("home"), temp.join("repo"));
    let local = format!("{home}/AppData/Local");
    let app_home = if platform == Platform::Win32 {
        format!("{local}/Strada")
    } else {
        format!("{home}/.strada")
    };
    mkdir(&format!("{repo}/.git"));
    write(&format!("{app_home}/.env"), "KIMI_API_KEY=k\n");
    write(&format!("{repo}/.env"), "DEVELOPER=me\n");
    let (launcher, _) = silent(&temp.join("checkout"));
    let mut remove = |_: &str| -> Result<PathUpdate, LauncherError> {
        Ok(PathUpdate {
            updated: false,
            path: String::new(),
        })
    };
    let mut deferred = |_: &[String], _: &str| -> Result<bool, LauncherError> { Ok(true) };
    uninstall_command(
        &launcher,
        UninstallOptions {
            platform: Some(platform),
            env: Some(env(&[
                ("STRADA_SOURCE_CHECKOUT", "false"),
                ("HOME", &home),
                ("LOCALAPPDATA", &local),
            ])),
            home_dir: Some(home.clone()),
            root_dir: Some(repo.clone()),
            purge_config: true,
            windows_path_remove_sync: Some(&mut remove),
            windows_deferred_delete: Some(&mut deferred),
            ..UninstallOptions::default()
        },
    )
    .unwrap();
    assert!(!exists(&format!("{app_home}/.env")));
    assert!(exists(&format!("{repo}/.env")));
}

#[test]
fn purge_config_with_an_explicit_false_leaves_the_checkout_alone_and_clears_the_app_home_darwin() {
    purge_with_an_explicit_false(Platform::Posix);
}

#[test]
fn purge_config_with_an_explicit_false_leaves_the_checkout_alone_and_clears_the_app_home_win32() {
    purge_with_an_explicit_false(Platform::Win32);
}

#[test]
fn keeps_an_explicit_false_instead_of_forcing_true() {
    let flag = |vars: &[(&str, &str)]| source_checkout_flag_for_child(&env(vars));
    assert_eq!(flag(&[("STRADA_SOURCE_CHECKOUT", "false")]), "false");
    assert_eq!(flag(&[("STRADA_SOURCE_CHECKOUT", "0")]), "false");
    assert_eq!(flag(&[]), "true");
    assert_eq!(flag(&[("STRADA_SOURCE_CHECKOUT", "true")]), "true");
    assert_eq!(flag(&[("STRADA_SOURCE_CHECKOUT", "maybe")]), "true");
}

// ----- signals (OPS-25) and a symlinked checkout: the launcher as a process -----

#[cfg(unix)]
mod processes {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::symlink;
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    /// A checkout whose `src/index.ts` is a stand-in app, its launcher the Rust one.
    fn stand_in(temp: &TempDir, app: &str) -> String {
        let root = temp.join("checkout");
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        write(&format!("{root}/package.json"), "{\"type\":\"module\"}\n");
        write(&format!("{root}/src/index.ts"), app);
        symlink(
            repository.join("node_modules"),
            format!("{root}/node_modules"),
        )
        .unwrap();
        symlink(env!("CARGO_BIN_EXE_sb-launcher"), format!("{root}/strada")).unwrap();
        write(&format!("{root}/scripts/source-launcher.mjs"), "");
        root
    }

    fn signal(pid: u32, signal: libc::c_int) -> bool {
        // SAFETY: a signal to a process this test started.
        #[allow(unsafe_code)]
        let sent = unsafe { libc::kill(pid.cast_signed(), signal) };
        sent == 0
    }

    struct Run {
        launcher: Child,
        child: u32,
        output: Arc<Mutex<String>>,
    }

    impl Drop for Run {
        /// Whatever a failing run left behind, an orphaned child included.
        fn drop(&mut self) {
            if self.launcher.try_wait().unwrap().is_none() {
                signal(self.child, libc::SIGKILL);
                let _ = self.launcher.kill();
                let _ = self.launcher.wait();
            }
        }
    }

    const APP: &str = "const say = (line: string): void => { process.stdout.write(`${line}\\n`); };
for (const signal of [\"SIGINT\", \"SIGHUP\"] as const) process.on(signal, () => say(`child got ${signal}`));
process.on(\"SIGTERM\", () => { say(\"child got SIGTERM\"); process.exit(7); });
setInterval(() => undefined, 60_000);
say(`child ready ${process.pid}`);
";

    fn start(root: &str) -> Run {
        let mut launcher = Command::new(format!("{root}/strada"))
            .arg("cli")
            .current_dir(root)
            .env("STRADA_SKIP_STALE_REBUILD", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = Arc::new(Mutex::new(String::new()));
        let kept = output.clone();
        let lines = BufReader::new(launcher.stdout.take().unwrap()).lines();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                let mut kept = kept.lock().unwrap();
                kept.push_str(&line);
                kept.push('\n');
            }
        });
        let mut run = Run {
            launcher,
            child: 0,
            output,
        };
        let deadline = Instant::now() + Duration::from_secs(45);
        while run.child == 0 {
            assert!(Instant::now() < deadline, "the stand-in app never started");
            assert!(
                run.launcher.try_wait().unwrap().is_none(),
                "the launcher left"
            );
            std::thread::sleep(Duration::from_millis(50));
            run.child = said(&run)
                .lines()
                .find_map(|l| l.strip_prefix("child ready "))
                .map_or(0, |pid| pid.parse().unwrap());
        }
        run
    }

    fn said(run: &Run) -> String {
        run.output.lock().unwrap().clone()
    }

    fn ended(run: &mut Run) -> (Option<i32>, Option<i32>) {
        let status = run.launcher.wait().unwrap();
        (status.code(), status.signal())
    }

    #[test]
    fn forwards_sigterm_to_the_app_and_exits_with_the_apps_code() {
        let temp = TempDir::new().unwrap();
        let mut run = start(&stand_in(&temp, APP));
        assert!(signal(run.launcher.id(), libc::SIGTERM));
        assert_eq!(ended(&mut run), (Some(7), None));
        std::thread::sleep(Duration::from_millis(200));
        assert!(said(&run).contains("child got SIGTERM"));
        assert!(!signal(run.child, 0));
    }

    fn does_not_forward(name: &str, which: libc::c_int) {
        let temp = TempDir::new().unwrap();
        let mut run = start(&stand_in(&temp, APP));
        assert!(signal(run.launcher.id(), which));
        std::thread::sleep(Duration::from_secs(1));
        assert!(run.launcher.try_wait().unwrap().is_none());
        assert!(!said(&run).contains(&format!("child got {name}")));
        assert!(signal(run.child, libc::SIGTERM));
        assert_eq!(ended(&mut run), (Some(7), None));
    }

    #[test]
    fn does_not_forward_sigint_the_terminal_already_sent_it_to_the_app_and_waits_for_the_app_to_exit()
     {
        does_not_forward("SIGINT", libc::SIGINT);
    }

    #[test]
    fn does_not_forward_sighup_the_terminal_already_sent_it_to_the_app_and_waits_for_the_app_to_exit()
     {
        does_not_forward("SIGHUP", libc::SIGHUP);
    }

    #[test]
    fn dies_of_the_same_signal_as_the_app() {
        let temp = TempDir::new().unwrap();
        let mut run = start(&stand_in(&temp, APP));
        assert!(signal(run.child, libc::SIGKILL));
        assert_eq!(ended(&mut run), (None, Some(libc::SIGKILL)));
    }

    /// What the app finds in its environment, by the names asked for.
    const TELLS: &str = "import fs from \"node:fs\";
const env = fs.readFileSync(0, \"utf8\").split(\" \").map((name) => `${name}=${process.env[name]}`);
process.stdout.write(env.join(\"\\n\"));
";

    fn told(mut command: Command, names: &str) -> String {
        use std::io::Write;
        let mut child = command
            .env("STRADA_SKIP_STALE_REBUILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(names.as_bytes()).unwrap();
        drop(input);
        let done = child.wait_with_output().unwrap();
        assert!(done.status.success(), "{done:?}");
        String::from_utf8(done.stdout).unwrap()
    }

    /// `strada` is a shell script, and a shell sets `PWD` right for what it starts.
    #[test]
    fn the_app_gets_the_shells_pwd() {
        let temp = TempDir::new().unwrap();
        let root = stand_in(&temp, TELLS);
        let link = temp.join("link");
        symlink(&root, &link).unwrap();
        for (given, expected) in [
            (None, &root),
            (Some("/no/such/folder"), &root),
            (Some("."), &root),
            (Some(link.as_str()), &link),
        ] {
            let mut command = Command::new("./strada");
            command.arg("cli").current_dir(&root).env_remove("PWD");
            if let Some(given) = given {
                command.env("PWD", given);
            }
            assert_eq!(
                told(command, "PWD STRADA_LAUNCHER_PATH"),
                format!("PWD={expected}\nSTRADA_LAUNCHER_PATH={expected}/strada"),
                "{given:?}"
            );
        }
    }

    /// `process.env` is text: Node hands a byte that is not UTF-8 on replaced. A shell script
    /// stands for the Node of the app, because Node itself would replace the byte too.
    #[test]
    fn the_app_gets_the_environment_as_text() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new().unwrap();
        let root = stand_in(&temp, "");
        let node = temp.join("node");
        write(
            &node,
            "#!/bin/sh\n[ \"$1\" = -p ] && { echo \"$0\"; exit; }\nprintf %s \"$ODD\" | od -An -tx1\n",
        );
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
        let done = Command::new(format!("{root}/strada"))
            .arg("cli")
            .env("STRADA_NODE_PATH", &node)
            .env("ODD", OsStr::from_bytes(b"a\xffb"))
            .output()
            .unwrap();
        let bytes = String::from_utf8_lossy(&done.stdout);
        assert_eq!(
            bytes.split_whitespace().collect::<Vec<_>>(),
            ["61", "ef", "bf", "bd", "62"]
        );
    }

    /// A script found on `PATH` is told the whole name it was found by.
    #[test]
    fn strada_found_on_path_is_named_as_path_names_it() {
        let temp = TempDir::new().unwrap();
        let root = stand_in(&temp, TELLS);
        let link = temp.join("link");
        symlink(&root, &link).unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "PATH=\"$0:$PATH\"; exec strada cli", &link])
            .current_dir(temp.path());
        assert_eq!(
            told(command, "STRADA_LAUNCHER_PATH STRADA_INSTALL_ROOT"),
            format!("STRADA_LAUNCHER_PATH={link}/strada\nSTRADA_INSTALL_ROOT={root}")
        );
    }

    #[test]
    fn with_no_node_and_nobody_reading_it_still_leaves_with_one() {
        let temp = TempDir::new().unwrap();
        let root = stand_in(&temp, TELLS);
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let done = Command::new(format!("{root}/strada"))
            .env("STRADA_NODE_PATH", "/no/such/node")
            .stdout(writer)
            .output()
            .unwrap();
        assert_eq!(done.status.code(), Some(1));
        assert!(done.stderr.is_empty(), "{done:?}");
    }

    /// The symlinked checkout: what is run and what `dirname $0` gives both go through a link.
    fn through_a_link(command: impl Fn(&str) -> Command) {
        let temp = TempDir::new().unwrap();
        let root = stand_in(
            &temp,
            "process.stdout.write(`stand-in app ran: ${process.argv.slice(2).join(\" \")}\\n`);\nprocess.exitCode = 3;\n",
        );
        let link = temp.join("checkout-link");
        symlink(&root, &link).unwrap();
        let done = command(&link)
            .current_dir(&link)
            .env("STRADA_SKIP_STALE_REBUILD", "1")
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&done.stdout);
        assert!(output.contains("stand-in app ran: cli"), "{done:?}");
        assert_eq!(done.status.code(), Some(3));
    }

    /// Node is handed the launcher by a symlinked path; here `strada.js`'s way in.
    #[test]
    fn runs_the_app_when_node_is_handed_the_launcher_by_a_symlinked_path() {
        through_a_link(|link| {
            let program = format!("{link}/strada.js");
            symlink(env!("CARGO_BIN_EXE_sb-launcher"), &program).unwrap();
            let mut command = Command::new(program);
            command.arg("cli");
            command
        });
    }

    #[test]
    fn runs_the_app_when_strada_is_started_inside_a_symlinked_checkout() {
        through_a_link(|link| {
            let mut command = Command::new(format!("{link}/strada"));
            command.arg("cli");
            command
        });
    }
}

// ----- npm, with a Node path that has a space (OPS-2) -----

const PROGRAM_FILES_NODE: &str = "C:\\Program Files\\nodejs\\node.exe";

fn npm_spawn(
    npm_args: &[&str],
    variables: &[(&str, &str)],
    exec: &str,
    found: &str,
) -> NpmInvocation {
    let (launcher, _) = silent("/repo");
    let vars = env(variables);
    let exists = |candidate: &str| candidate == found;
    build_npm_spawn(
        &launcher,
        npm_args,
        &NpmOptions {
            platform: Some(Platform::Win32),
            env: Some(&vars),
            exec_path: Some(exec),
            exists: Some(&exists),
            path_impl: None,
        },
    )
}

#[test]
fn runs_npm_cli_js_with_this_node_binary_and_no_shell_when_it_sits_next_to_node_exe() {
    let cli = "C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js";
    let got = npm_spawn(
        &["--version"],
        &[("STRADA_NODE_PATH", PROGRAM_FILES_NODE)],
        PROGRAM_FILES_NODE,
        cli,
    );
    assert_eq!(got.command, PROGRAM_FILES_NODE);
    assert_eq!(got.args, [cli, "--version"]);
    assert!(!got.shell);
}

#[test]
fn quotes_the_npm_cmd_path_for_cmd_exe_when_only_the_cmd_stub_is_present() {
    let stub = "C:\\Program Files\\nodejs\\npm.cmd";
    let got = npm_spawn(
        &["run", "bootstrap"],
        &[("STRADA_NODE_PATH", PROGRAM_FILES_NODE)],
        "C:\\hostedtoolcache\\node\\node.exe",
        stub,
    );
    assert!(got.shell);
    let mut line = vec![got.command];
    line.extend(got.args);
    assert_eq!(line.join(" "), format!("\"{stub}\" run bootstrap"));
}

#[test]
fn falls_back_to_the_bare_npm_cmd_name_path_lookup_nothing_to_split() {
    let got = npm_spawn(&[], &[], PROGRAM_FILES_NODE, "nothing");
    assert_eq!(got.command, "npm.cmd");
    assert!(got.args.is_empty());
    assert!(got.shell);
}

#[test]
fn never_looks_for_npm_next_to_a_bare_node_that_would_be_the_launch_directory() {
    let cli = "C:\\Program Files\\nodejs\\node_modules\\npm\\bin\\npm-cli.js";
    let (launcher, _) = silent("/repo");
    let vars = env(&[("STRADA_NODE_PATH", "node")]);
    let exists = |candidate: &str| {
        candidate == cli
            || !(candidate.chars().nth(1) == Some(':') && candidate.chars().nth(2) == Some('\\'))
    };
    let got = resolve_npm_invocation(
        &launcher,
        &NpmOptions {
            platform: Some(Platform::Win32),
            env: Some(&vars),
            exec_path: Some(PROGRAM_FILES_NODE),
            exists: Some(&exists),
            path_impl: None,
        },
    );
    assert_eq!(got.command, PROGRAM_FILES_NODE);
    assert_eq!(got.args, [cli]);
    assert!(!got.shell);
}

#[test]
fn leaves_posix_npm_alone_no_shell() {
    let (launcher, _) = silent("/repo");
    let got = build_npm_spawn(
        &launcher,
        &["install"],
        &NpmOptions {
            platform: Some(Platform::Posix),
            ..NpmOptions::default()
        },
    );
    assert_eq!(
        (got.command.as_str(), got.args, got.shell),
        ("npm", args(&["install"]), false)
    );
}

#[cfg(unix)]
#[test]
fn executes_a_cmd_stub_in_a_directory_with_a_space_through_the_real_shell() {
    use std::os::unix::fs::PermissionsExt;

    let temp = TempDir::new().unwrap();
    let dir = temp.join("strada node dir");
    let stub = format!("{dir}/npm.cmd");
    write(&stub, "#!/bin/sh\necho \"npm-stub-ok $1\"\n");
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let (launcher, _) = silent("/repo");
    let vars = env(&[("STRADA_NODE_PATH", &format!("{dir}/node.exe"))]);
    let exec = format!("{dir}/missing-node/node.exe");
    let got = build_npm_spawn(
        &launcher,
        &["--version"],
        &NpmOptions {
            platform: Some(Platform::Win32),
            env: Some(&vars),
            exec_path: Some(&exec),
            exists: None,
            path_impl: Some(PathFlavour::Host),
        },
    );
    assert!(got.shell);
    let output = npm_command(&launcher, &got).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "npm-stub-ok --version"
    );
}

/// A folder and all below it.
#[cfg(windows)]
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// OPS-13: "runs the generated Windows wrappers with a Node path containing a space"
#[cfg(windows)]
#[test]
fn runs_the_generated_windows_wrappers_with_a_node_path_containing_a_space() {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};

    let checkout = sb_js::path::join(&[env!("CARGO_MANIFEST_DIR"), "..", "..", ".."]);
    assert!(
        exists(&format!("{checkout}\\node_modules")),
        "run `npm ci` before this test"
    );
    let temp = TempDir::new().unwrap();
    let home = temp.join("strada windows run").replace('/', "\\");
    let local = format!("{home}\\AppData\\Local");
    let install = format!("{local}\\Strada\\bin");
    let mut sync = |_: &str| {
        Ok(PathUpdate {
            updated: false,
            path: install.clone(),
        })
    };
    install_command(
        &silent(&checkout).0,
        InstallOptions {
            platform: Some(Platform::Win32),
            env: Some(env(&[("LOCALAPPDATA", &local), ("PATH", "")])),
            home_dir: Some(home.clone()),
            launcher_path: Some(format!("{checkout}\\strada.ps1")),
            windows_path_sync: Some(&mut sync),
            ..InstallOptions::default()
        },
    )
    .unwrap();

    // A Node install laid out like the official one (node.exe, npm.cmd and node_modules/npm
    // side by side), under a directory with a space.
    let asked = Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .unwrap();
    let node = String::from_utf8(asked.stdout).unwrap().trim().to_owned();
    let node_dir = Path::new(&node).parent().unwrap();
    let npm = node_dir.join("node_modules").join("npm");
    assert!(npm.is_dir(), "no npm next to {node}");
    let spaced = format!("{home}\\Program Files\\nodejs");
    fs::create_dir_all(&spaced).unwrap();
    fs::copy(&node, format!("{spaced}\\node.exe")).unwrap();
    fs::copy(node_dir.join("npm.cmd"), format!("{spaced}\\npm.cmd")).unwrap();
    copy_tree(&npm, Path::new(&format!("{spaced}\\node_modules\\npm")));

    let run = |mut command: Command| {
        command
            .current_dir(&checkout)
            .env("LOCALAPPDATA", &local)
            .env("STRADA_NODE_PATH", format!("{spaced}\\node.exe"))
            .stdin(Stdio::null());
        let output = common::finished(command);
        assert!(output.status.success(), "{output:?}");
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(help.contains("Usage: strada"), "{output:?}");
    };
    // A .cmd needs cmd.exe, and this path has spaces, so it is quoted for cmd, as the
    // original's `shell: true` hands it over.
    let mut cmd = Command::new("cmd.exe");
    cmd.raw_arg(format!("/d /s /c \"\"{install}\\strada.cmd\" --help\""));
    run(cmd);
    let mut powershell = Command::new("powershell.exe");
    powershell.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        &format!("{install}\\strada.ps1"),
        "--help",
    ]);
    run(powershell);
}
