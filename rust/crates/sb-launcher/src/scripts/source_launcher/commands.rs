//! `install-command`, `refresh-command-bindings`, `uninstall` and `main`.

use std::path::Path;

use sb_log::runtime_paths::{Env, Platform};

use super::bindings::{posix, windows};
use super::context::{Launcher, LauncherError, said};
use super::path;
use super::path_env::{self, PathUpdate, paths_equal};
use super::purge::{self, Plan};
use super::roots::{
    RootsOptions, resolve_launch_cwd, resolve_runtime_roots, source_checkout_flag_for_child,
};
use super::supervise;

/// `windowsPathSync` and `windowsPathRemoveSync`; an error is what they threw.
pub type PathSync<'a> = &'a mut dyn FnMut(&str) -> Result<PathUpdate, LauncherError>;
/// `windowsDeferredDelete`.
pub type DeferredDelete<'a> = &'a mut dyn FnMut(&[String], &str) -> Result<bool, LauncherError>;
/// `confirm`.
pub type Confirm<'a> = &'a mut dyn FnMut(&str) -> bool;

/// `getDefaultLauncherPath`.
fn default_launcher_path(launcher: &Launcher, wrapper_kind: Option<&str>) -> String {
    let name = match wrapper_kind {
        Some("powershell") => "strada.ps1",
        Some("cmd") => "strada.cmd",
        _ => "strada",
    };
    path::join(&[&launcher.root_dir, name])
}

/// The options of `installCommand`.
#[derive(Default)]
pub struct InstallOptions<'a> {
    pub platform: Option<Platform>,
    pub env: Option<Env>,
    pub home_dir: Option<String>,
    pub launcher_path: Option<String>,
    pub wrapper_kind: Option<String>,
    pub install_dir: Option<String>,
    pub windows_path_sync: Option<PathSync<'a>>,
}

struct Wrappers {
    dir: String,
    first: String,
    second: String,
}

fn windows_wrappers(env: &Env, home_dir: &str, install_dir: Option<&str>) -> Wrappers {
    let dir = said(install_dir).map_or_else(|| windows::install_dir(env, home_dir), str::to_owned);
    Wrappers {
        first: path::join(&[&dir, "strada.cmd"]),
        second: path::join(&[&dir, "strada.ps1"]),
        dir,
    }
}

fn posix_wrappers(env: &Env, home_dir: &str, install_dir: Option<&str>) -> Wrappers {
    let dir = said(install_dir).map_or_else(|| posix::install_dir(env, home_dir), str::to_owned);
    Wrappers {
        first: path::join(&[&dir, "strada"]),
        second: path::join(&[&dir, "strada-brain"]),
        dir,
    }
}

fn write_windows_wrappers(launcher: &Launcher, wrappers: &Wrappers) -> Result<(), LauncherError> {
    let root = &launcher.root_dir;
    path_env::write_text_file(&wrappers.first, &windows::cmd_wrapper(root), None)?;
    path_env::write_text_file(&wrappers.second, &windows::powershell_wrapper(root), None)
}

fn write_posix_wrappers(launcher: &Launcher, wrappers: &Wrappers) -> Result<(), LauncherError> {
    for file in [&wrappers.first, &wrappers.second] {
        let text = posix::wrapper(&launcher.root_dir, file);
        path_env::write_text_file(file, &text, Some(0o755))?;
    }
    Ok(())
}

/// `installCommand`.
pub fn install_command(
    launcher: &Launcher,
    options: InstallOptions<'_>,
) -> Result<(), LauncherError> {
    let platform = options.platform.unwrap_or(launcher.platform);
    let env = launcher.env_or_own(options.env.as_ref());
    let home_dir = said(options.home_dir.as_deref()).unwrap_or(&launcher.home_dir);
    let launcher_path = said(options.launcher_path.as_deref()).map_or_else(
        || default_launcher_path(launcher, options.wrapper_kind.as_deref()),
        str::to_owned,
    );
    let console = &launcher.console;
    let say = |line: &str| console.log(line);
    let hint = |launcher_path: &str| {
        say("");
        say("You can keep using this checkout immediately without changing directories:");
        say(&format!("  {launcher_path} setup"));
        say(&format!("  {launcher_path} doctor"));
    };

    if platform == Platform::Win32 {
        let wrappers = windows_wrappers(env, home_dir, options.install_dir.as_deref());
        let install_dir = &wrappers.dir;
        path_env::make_dirs(install_dir)?;
        write_windows_wrappers(launcher, &wrappers)?;

        let synced = match options.windows_path_sync {
            Some(sync) => sync(install_dir),
            None => path_env::sync_windows_path(launcher, install_dir),
        };
        say("Installed user-local Strada commands:");
        say(&format!("  {}", wrappers.first));
        say(&format!("  {}", wrappers.second));
        match synced {
            Err(_) => {
                say("Could not update the Windows user PATH automatically.");
                say("Add this directory to your user PATH manually:");
            }
            Ok(result) if result.updated => say("Updated Windows user PATH:"),
            Ok(_) => say("Windows user PATH already contains the Strada install directory:"),
        }
        say(&format!("  {install_dir}"));

        let current = ["PATH", "Path"]
            .iter()
            .filter_map(|name| said(env.get(*name).map(String::as_str)))
            .collect::<Vec<_>>()
            .join(";");
        if path_env::merge_windows_user_path(Some(&current), install_dir).updated {
            say("");
            say(
                "Open a new PowerShell or Command Prompt window to pick up the new PATH automatically.",
            );
            say("If you want it in this session immediately, run:");
            say(&format!(
                "  PowerShell: $env:PATH = \"{install_dir};$env:PATH\""
            ));
            say(&format!("  CMD:        set PATH={install_dir};%PATH%"));
        }
        hint(&launcher_path);
        return Ok(());
    }

    let wrappers = posix_wrappers(env, home_dir, options.install_dir.as_deref());
    let install_dir = &wrappers.dir;
    path_env::make_dirs(install_dir)?;
    write_posix_wrappers(launcher, &wrappers)?;

    let profile = path_env::detect_profile(env, home_dir);
    let updated = path_env::append_block(&profile.profile_path, install_dir, &profile.shell_name)?;

    say("Installed user-local Strada commands:");
    say(&format!("  {}", wrappers.first));
    say(&format!("  {}", wrappers.second));
    if updated {
        say("Updated shell profile:");
    } else {
        say("Shell profile already contains the Strada PATH entry:");
    }
    say(&format!("  {}", profile.profile_path));

    let on_path = env.get("PATH").map(String::as_str).unwrap_or_default();
    if !on_path.split(':').any(|entry| entry == install_dir) {
        say("");
        say("Open a new terminal to pick up the new PATH automatically.");
        say("If you want it in this shell immediately, run:");
        let source = if profile.shell_name == "fish" {
            "source"
        } else {
            "."
        };
        say(&format!("  {source} \"{}\"", profile.profile_path));
    }
    hint(&launcher_path);
    Ok(())
}

/// The options of `refreshInstalledCommandBindings`.
#[derive(Clone, Debug, Default)]
pub struct RefreshOptions {
    pub platform: Option<Platform>,
    pub env: Option<Env>,
    pub home_dir: Option<String>,
    pub launcher_path: Option<String>,
    pub install_dir: Option<String>,
}

/// `refreshInstalledCommandBindings`: writes the wrappers again when one of them is what runs.
pub fn refresh_installed_command_bindings(
    launcher: &Launcher,
    options: &RefreshOptions,
) -> Result<bool, LauncherError> {
    let platform = options.platform.unwrap_or(launcher.platform);
    let env = launcher.env_or_own(options.env.as_ref());
    let home_dir = said(options.home_dir.as_deref()).unwrap_or(&launcher.home_dir);
    let Some(launcher_path) = said(options.launcher_path.as_deref())
        .or_else(|| said(env.get("STRADA_LAUNCHER_PATH").map(String::as_str)))
    else {
        return Ok(false);
    };
    let wrappers = if platform == Platform::Win32 {
        windows_wrappers(env, home_dir, options.install_dir.as_deref())
    } else {
        posix_wrappers(env, home_dir, options.install_dir.as_deref())
    };
    if !paths_equal(launcher_path, &wrappers.first, platform)
        && !paths_equal(launcher_path, &wrappers.second, platform)
    {
        return Ok(false);
    }
    path_env::make_dirs(&wrappers.dir)?;
    if platform == Platform::Win32 {
        write_windows_wrappers(launcher, &wrappers)?;
    } else {
        write_posix_wrappers(launcher, &wrappers)?;
    }
    Ok(true)
}

/// The options of `uninstallCommand`.
#[derive(Default)]
pub struct UninstallOptions<'a> {
    pub platform: Option<Platform>,
    pub env: Option<Env>,
    pub home_dir: Option<String>,
    pub purge_config: bool,
    pub force: bool,
    pub confirm: Option<Confirm<'a>>,
    pub launcher_path: Option<String>,
    pub wrapper_kind: Option<String>,
    pub root_dir: Option<String>,
    pub source_checkout: Option<bool>,
    pub cwd: Option<String>,
    pub install_dir: Option<String>,
    pub windows_path_remove_sync: Option<PathSync<'a>>,
    pub windows_deferred_delete: Option<DeferredDelete<'a>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallResult {
    pub removed: Vec<String>,
    pub skipped: Vec<String>,
    pub purge_declined: bool,
    pub purge_blocked: Option<String>,
}

/// `uninstallCommand`.
pub fn uninstall_command(
    launcher: &Launcher,
    options: UninstallOptions<'_>,
) -> Result<UninstallResult, LauncherError> {
    let platform = options.platform.unwrap_or(launcher.platform);
    let env = launcher.env_or_own(options.env.as_ref());
    let home_dir = said(options.home_dir.as_deref()).unwrap_or(&launcher.home_dir);
    let wrapper_kind = options.wrapper_kind.as_deref();
    let launcher_path = said(options.launcher_path.as_deref())
        .or_else(|| said(env.get("STRADA_LAUNCHER_PATH").map(String::as_str)))
        .map_or_else(
            || default_launcher_path(launcher, wrapper_kind),
            str::to_owned,
        );
    let cwd = said(options.cwd.as_deref())
        .map_or_else(|| resolve_launch_cwd(env, home_dir), str::to_owned);
    let roots = resolve_runtime_roots(
        launcher,
        &RootsOptions {
            platform: Some(platform),
            env: Some(env.clone()),
            home_dir: Some(home_dir.to_owned()),
            root_dir: options.root_dir.clone(),
            source_checkout: options.source_checkout,
            cwd: Some(cwd),
        },
    );
    let mut removed: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();

    if platform == Platform::Win32 {
        let wrappers = windows_wrappers(env, home_dir, options.install_dir.as_deref());
        let install_dir = &wrappers.dir;
        let mut deferred: Vec<String> = Vec::new();
        for target in [&wrappers.first, &wrappers.second] {
            if !Path::new(target).exists() {
                continue;
            }
            if paths_equal(&launcher_path, target, platform) {
                deferred.push(target.clone());
                continue;
            }
            if purge::remove_entry_if_exists(target)? {
                removed.push(target.clone());
            }
        }
        if deferred.is_empty() {
            purge::remove_directory_if_empty(install_dir)?;
        } else {
            let scheduled = match options.windows_deferred_delete {
                Some(schedule) => schedule(&deferred, install_dir),
                None => Ok(windows::deferred_delete(launcher, &deferred, install_dir)),
            };
            if matches!(scheduled, Ok(true)) {
                removed.extend(
                    deferred
                        .iter()
                        .map(|t| format!("{t} (scheduled for deletion after process exit)")),
                );
            } else {
                skipped.push(format!(
                    "Could not schedule deletion of active Windows launcher(s) under {install_dir}"
                ));
            }
        }

        let synced = match options.windows_path_remove_sync {
            Some(sync) => sync(install_dir),
            None => path_env::remove_from_windows_path(launcher, install_dir),
        };
        match synced {
            Ok(result) if result.updated => removed.push(format!("PATH:{install_dir}")),
            Ok(_) => {}
            Err(_) => skipped.push(format!(
                "Could not update Windows user PATH for {install_dir}"
            )),
        }
    } else {
        let wrappers = posix_wrappers(env, home_dir, options.install_dir.as_deref());
        for file in [&wrappers.first, &wrappers.second] {
            if purge::remove_entry_if_exists(file)? {
                removed.push(file.clone());
            }
        }
        purge::remove_directory_if_empty(&wrappers.dir)?;
        for profile in path_env::managed_profiles(env, home_dir) {
            if path_env::remove_block(&profile)? {
                removed.push(profile);
            }
        }
    }

    let mut purged = false;
    let mut git_error = None;
    if options.purge_config {
        let config_root = &roots.config_root;
        let runtime = purge::plan_runtime_purge(launcher, config_root, roots.source_checkout)?;
        let prepared = if roots.source_checkout {
            purge::plan_prepared_purge(launcher, &roots.install_root)
        } else {
            Plan::default()
        };
        let targets: Vec<String> = [runtime.targets, prepared.targets].concat();
        skipped.extend(runtime.skipped);
        skipped.extend(prepared.skipped);
        git_error = runtime.git_error.or(prepared.git_error);

        if !targets.is_empty() && git_error.is_none() {
            launcher.console.log("--purge-config will delete:");
            for target in &targets {
                launcher.console.log(&format!("  {target}"));
            }
        }
        purged = git_error.is_none()
            && (!roots.source_checkout || targets.is_empty() || options.force || {
                let question = format!(
                    "Delete these {} path(s) from {config_root}? [y/N] ",
                    targets.len()
                );
                match options.confirm {
                    Some(confirm) => confirm(&question),
                    None => purge::ask_on_terminal(launcher, &question),
                }
            });

        if purged {
            for target in targets {
                if purge::remove_entry_if_exists(&target)? {
                    removed.push(target);
                }
            }
            let data_dir = path::join(&[config_root, "data"]);
            if purge::remove_directory_if_empty(&data_dir)? {
                removed.push(data_dir);
            }
            if !roots.source_checkout && purge::remove_directory_if_empty(config_root)? {
                removed.push(config_root.clone());
            }
        }
    }

    let say = |line: &str| launcher.console.log(line);
    say("Removed Strada user-local command bindings.");
    if removed.is_empty() {
        say("No installed user-local command bindings were found.");
    } else {
        say("Removed:");
        for item in &removed {
            say(&format!("  {item}"));
        }
    }
    if !skipped.is_empty() {
        say("Skipped:");
        for item in &skipped {
            say(&format!("  {item}"));
        }
    }

    let rerun = |args: &str| {
        let command =
            purge::checkout_launcher_command(&roots.install_root, wrapper_kind, platform, args);
        say(&format!("  {command}"));
    };
    let config_root = &roots.config_root;
    if options.purge_config && purged {
        say("");
        say(&format!(
            "Strada runtime files under {config_root} were purged."
        ));
        if roots.source_checkout {
            say(
                "Generated source-checkout dependencies and build artifacts were also removed for a zero-install rerun.",
            );
        }
    } else if let Some(git_error) = &git_error {
        say("");
        say(&format!(
            "Nothing under {config_root} was purged: git could not say which of these paths it tracks, and a tracked path is never deleted."
        ));
        say(&format!("git said: {git_error}"));
        say("Once git answers in this checkout, rerun:");
        rerun("uninstall --purge-config");
    } else if options.purge_config {
        say("");
        say(&format!(
            "Nothing under {config_root} was purged. To delete the paths listed above without being asked, run:"
        ));
        rerun("uninstall --purge-config --force");
    }

    say("The repository checkout itself was not deleted.");
    Ok(UninstallResult {
        removed,
        skipped,
        purge_declined: options.purge_config && !purged && git_error.is_none(),
        purge_blocked: git_error,
    })
}

/// `shouldRunFromSource`.
pub fn should_run_from_source(args: &[String]) -> bool {
    const FROM_SOURCE: [&str; 16] = [
        "start",
        "cli",
        "setup",
        "doctor",
        "update",
        "version-info",
        "kill",
        "stop",
        "restart",
        "status",
        "--help",
        "-h",
        "--version",
        "-V",
        "--web",
        "--terminal",
    ];
    args.is_empty() || args.iter().any(|a| FROM_SOURCE.contains(&a.as_str()))
}

/// `requiresPreparedSourceCheckout`.
pub fn requires_prepared_source_checkout(args: &[String]) -> bool {
    let has = |wanted: &str| args.iter().any(|a| a == wanted);
    let Some(first) = args.first() else {
        return true;
    };
    if has("--web") {
        return true;
    }
    match first.as_str() {
        "setup" => !has("--terminal"),
        "start" => match args.iter().position(|a| a == "--channel") {
            None => true,
            Some(at) => args
                .get(at + 1)
                .is_none_or(|channel| channel.is_empty() || channel == "web"),
        },
        _ => false,
    }
}

/// What `main` readies before it runs the app with `user`, for a caller that is the app itself:
/// a source checkout with its dependencies, and a build where the command needs one.
///
/// # Errors
///
/// `npm` is missing, or the preparation left with a code of its own.
pub fn prepare_for(launcher: &Launcher, user: &[String]) -> Result<(), LauncherError> {
    if !should_run_from_source(user) || requires_prepared_source_checkout(user) {
        supervise::ensure_prepared(launcher)
    } else {
        supervise::ensure_source_checkout(launcher)
    }
}

struct CliArgs<'a> {
    wrapper_kind: Option<&'a str>,
    wrapper_path: Option<&'a str>,
    user: &'a [String],
}

/// `parseCliArgs`: the wrapper's own options stand first.
fn parse_cli_args(argv: &[String]) -> CliArgs<'_> {
    let mut parsed = CliArgs {
        wrapper_kind: None,
        wrapper_path: None,
        user: argv,
    };
    while let Some((head, rest)) = parsed.user.split_first() {
        let slot = match head.as_str() {
            "--wrapper-kind" => &mut parsed.wrapper_kind,
            "--wrapper-path" => &mut parsed.wrapper_path,
            _ => break,
        };
        *slot = said(rest.first().map(String::as_str));
        parsed.user = rest.get(1..).unwrap_or_default();
    }
    parsed
}

fn dispatch(launcher: &Launcher, argv: &[String]) -> Result<i32, LauncherError> {
    let parsed = parse_cli_args(argv);
    let kind = parsed
        .wrapper_kind
        .unwrap_or(if launcher.platform == Platform::Win32 {
            "powershell"
        } else {
            "posix"
        });
    let resolved = parsed.wrapper_path.map_or_else(
        || default_launcher_path(launcher, Some(kind)),
        str::to_owned,
    );
    let installed = || {
        said(launcher.var("STRADA_LAUNCHER_PATH"))
            .unwrap_or(&resolved)
            .to_owned()
    };
    let user = parsed.user;
    let command = user.first().map(String::as_str);
    let has = |wanted: &str| user.iter().any(|a| a == wanted);

    match command {
        Some("install-command") => {
            install_command(
                launcher,
                InstallOptions {
                    wrapper_kind: Some(kind.to_owned()),
                    launcher_path: Some(resolved.clone()),
                    ..InstallOptions::default()
                },
            )?;
            return Ok(0);
        }
        Some("refresh-command-bindings") => {
            refresh_installed_command_bindings(
                launcher,
                &RefreshOptions {
                    launcher_path: Some(installed()),
                    ..RefreshOptions::default()
                },
            )?;
            return Ok(0);
        }
        Some("uninstall-command" | "uninstall") => {
            let result = uninstall_command(
                launcher,
                UninstallOptions {
                    wrapper_kind: Some(kind.to_owned()),
                    launcher_path: Some(installed()),
                    purge_config: has("--purge-config"),
                    force: has("--force"),
                    ..UninstallOptions::default()
                },
            )?;
            let failed = result.purge_declined || result.purge_blocked.is_some();
            return Ok(i32::from(failed));
        }
        _ => {}
    }

    let root = &launcher.root_dir;
    let from_source = should_run_from_source(user);
    prepare_for(launcher, user)?;
    let mut args: Vec<String> = if from_source {
        vec![
            "--import".to_owned(),
            "tsx".to_owned(),
            path::join(&[root, "src", "index.ts"]),
        ]
    } else {
        vec![path::join(&[root, "dist", "index.js"])]
    };
    args.extend_from_slice(user);
    let mut extra = vec![("STRADA_INSTALL_ROOT", root.as_str())];
    if from_source {
        extra.push((
            "STRADA_SOURCE_CHECKOUT",
            source_checkout_flag_for_child(&launcher.env),
        ));
    }
    extra.push(("STRADA_LAUNCHER_PATH", &resolved));
    supervise::run_node(launcher, &args, &extra)
}

/// `main(argv)`: the code the process leaves with. An error nobody catches is written to
/// standard error and leaves with 1.
pub fn main(launcher: &Launcher, argv: &[String]) -> i32 {
    match dispatch(launcher, argv) {
        Ok(code) | Err(LauncherError::Exit(code)) => code,
        Err(LauncherError::Uncaught(message)) => {
            launcher.console.error(&format!("Error: {message}"));
            1
        }
    }
}
