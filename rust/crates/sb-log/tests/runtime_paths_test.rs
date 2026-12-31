//! `runtime-paths.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use common::TempDir;
use sb_js::path;
use sb_log::runtime_paths::{
    Env, Platform, RuntimePathOptions, initialize_runtime_environment, resolve_dotenv_path,
    resolve_install_root, resolve_runtime_paths,
};

/// Some tests move the process: one runs at a time.
fn here() -> MutexGuard<'static, ()> {
    static HERE: Mutex<()> = Mutex::new(());
    HERE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn env(entries: &[(&str, &str)]) -> Option<Env> {
    Some(
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    )
}

/// `process.cwd()`, for `path.resolve`: on Windows it gives the drive.
fn current() -> String {
    std::env::current_dir()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn repo_root() -> String {
    let manifest = env!("CARGO_MANIFEST_DIR");
    path::resolve(&[manifest, "..", "..", ".."], String::new)
}

/// `{ installRoot, sourceCheckout: false, cwd, homeDir, env }` with invented folders.
fn packaged(entries: &[(&str, &str)]) -> RuntimePathOptions {
    RuntimePathOptions {
        install_root: Some("/opt/strada-brain".into()),
        source_checkout: Some(false),
        cwd: Some("/Users/tester/projects".into()),
        home_dir: Some("/Users/tester".into()),
        env: env(entries),
        ..RuntimePathOptions::default()
    }
}

#[test]
fn keeps_source_checkouts_rooted_at_the_current_working_directory() {
    let _here = here();
    let paths = resolve_runtime_paths(&RuntimePathOptions {
        install_root: Some("/tmp/Strada.Brain".into()),
        source_checkout: Some(true),
        cwd: Some("/tmp/Strada.Brain".into()),
        home_dir: Some("/Users/tester".into()),
        env: env(&[]),
        ..RuntimePathOptions::default()
    });
    assert_eq!(paths.config_root, "/tmp/Strada.Brain");
    assert_eq!(paths.install_root, "/tmp/Strada.Brain");
    assert!(paths.source_checkout);
}

#[test]
fn honors_launcher_provided_source_checkout_env_overrides() {
    let _here = here();
    let paths = resolve_runtime_paths(&RuntimePathOptions {
        cwd: Some("/Users/tester/.strada".into()),
        home_dir: Some("/Users/tester".into()),
        env: env(&[
            ("STRADA_INSTALL_ROOT", "/Users/tester/Strada.Brain"),
            ("STRADA_SOURCE_CHECKOUT", "true"),
        ]),
        ..RuntimePathOptions::default()
    });
    assert_eq!(paths.install_root, "/Users/tester/Strada.Brain");
    assert!(paths.source_checkout);
    assert_eq!(paths.config_root, "/Users/tester/Strada.Brain");
}

#[test]
fn moves_packaged_installs_into_the_user_app_home_by_default() {
    let _here = here();
    let options = RuntimePathOptions {
        platform: Some(Platform::Posix),
        ..packaged(&[])
    };
    let paths = resolve_runtime_paths(&options);
    assert_eq!(paths.config_root, path::join(&["/Users/tester", ".strada"]));
    assert_eq!(
        resolve_dotenv_path(&options),
        path::join(&["/Users/tester", ".strada", ".env"])
    );
}

const APP_DATA: &str = "C:\\Users\\tester\\AppData\\Local";

#[test]
fn uses_localappdata_strada_for_packaged_installs_on_windows() {
    let _here = here();
    let options = RuntimePathOptions {
        install_root: Some("C:\\Strada\\app".into()),
        cwd: Some("C:\\Users\\tester\\projects".into()),
        home_dir: Some("C:\\Users\\tester".into()),
        platform: Some(Platform::Win32),
        ..packaged(&[("LOCALAPPDATA", APP_DATA)])
    };
    let paths = resolve_runtime_paths(&options);
    assert_eq!(paths.config_root, path::join(&[APP_DATA, "Strada"]));
    assert_eq!(
        resolve_dotenv_path(&options),
        path::join(&[APP_DATA, "Strada", ".env"])
    );
}

#[test]
fn honors_strada_home_overrides_for_packaged_installs() {
    let _here = here();
    let paths = resolve_runtime_paths(&packaged(&[("STRADA_HOME", "portable-strada-home")]));
    assert_eq!(
        paths.config_root,
        path::resolve(&["/Users/tester/projects", "portable-strada-home"], current)
    );
}

#[test]
fn prefers_the_launcher_provided_launch_cwd_for_relative_strada_home_overrides() {
    let _here = here();
    let paths = resolve_runtime_paths(&RuntimePathOptions {
        cwd: None,
        ..packaged(&[
            ("STRADA_HOME", "portable-strada-home"),
            ("STRADA_LAUNCH_CWD", "/Users/tester/original-launch-dir"),
        ])
    });
    assert_eq!(
        paths.config_root,
        path::resolve(
            &["/Users/tester/original-launch-dir", "portable-strada-home"],
            current
        )
    );
}

/// The original makes `process.cwd()` throw; here the process stands in a folder that has been
/// removed. Where the system still answers for one, the answer is that folder, not the home.
#[cfg(unix)]
#[test]
fn resolves_relative_strada_home_against_the_launch_cwd_even_when_cwd_fallback_is_needed_elsewhere()
{
    let _here = here();
    let back = std::env::current_dir().unwrap();
    let gone = TempDir::new("gone");
    std::env::set_current_dir(gone.path()).unwrap();
    std::fs::remove_dir(gone.path()).unwrap();
    let unavailable = std::env::current_dir().is_err();
    let paths = resolve_runtime_paths(&RuntimePathOptions {
        cwd: None,
        ..packaged(&[("STRADA_HOME", "portable-strada-home")])
    });
    std::env::set_current_dir(back).unwrap();
    assert!(unavailable, "the system still names a removed folder");
    assert_eq!(paths.config_root, "/Users/tester/portable-strada-home");
}

#[test]
fn normalizes_source_checkout_cwd_back_to_the_install_root() {
    let _here = here();
    let back = std::env::current_dir().unwrap();
    let root = TempDir::new("runtime-paths");
    let repo = root.path().join("repo");
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::env::set_current_dir(&elsewhere).unwrap();
    let result = initialize_runtime_environment(&RuntimePathOptions {
        install_root: Some(repo.to_string_lossy().into_owned()),
        source_checkout: Some(true),
        ..RuntimePathOptions::default()
    });
    let now = std::env::current_dir().unwrap();
    std::env::set_current_dir(back).unwrap();
    result.unwrap();
    assert_eq!(now, repo);
}

/// The options of the three-state tests: this repository, which has a `.git`.
fn in_repo(entries: &[(&str, &str)]) -> RuntimePathOptions {
    RuntimePathOptions {
        install_root: Some(repo_root()),
        cwd: Some("/Users/tester/.strada".into()),
        home_dir: Some("/Users/tester".into()),
        platform: Some(Platform::Posix),
        env: env(entries),
        ..RuntimePathOptions::default()
    }
}

#[test]
fn false_moves_the_config_root_into_the_app_home_even_inside_a_checkout() {
    let _here = here();
    let options = in_repo(&[("STRADA_SOURCE_CHECKOUT", "false")]);
    let paths = resolve_runtime_paths(&options);
    assert!(!paths.source_checkout);
    assert_eq!(paths.config_root, path::join(&["/Users/tester", ".strada"]));
    assert_eq!(
        resolve_dotenv_path(&options),
        path::join(&["/Users/tester", ".strada", ".env"])
    );
}

#[test]
fn false_on_windows_moves_the_config_root_into_localappdata_strada_the_windows_app_home() {
    let _here = here();
    let options = RuntimePathOptions {
        home_dir: Some("C:\\Users\\tester".into()),
        platform: Some(Platform::Win32),
        ..in_repo(&[
            ("STRADA_SOURCE_CHECKOUT", "false"),
            ("LOCALAPPDATA", APP_DATA),
        ])
    };
    let paths = resolve_runtime_paths(&options);
    assert!(!paths.source_checkout);
    assert_eq!(paths.config_root, path::join(&[APP_DATA, "Strada"]));
    assert_eq!(
        resolve_dotenv_path(&options),
        path::join(&[APP_DATA, "Strada", ".env"])
    );
}

fn checkout_says(value: Option<&str>) -> bool {
    let entries: Vec<(&str, &str)> = value
        .map(|v| ("STRADA_SOURCE_CHECKOUT", v))
        .into_iter()
        .collect();
    resolve_runtime_paths(&in_repo(&entries)).source_checkout
}

#[test]
fn true_still_forces_a_source_checkout_and_0_1_yes_no_are_read_too() {
    let _here = here();
    for value in ["true", "1", "YES"] {
        assert!(checkout_says(Some(value)), "{value}");
    }
    for value in ["0", " No "] {
        assert!(!checkout_says(Some(value)), "{value}");
    }
}

#[test]
fn says_nothing_when_it_says_nothing_unset_empty_or_unreadable_still_probes_for_git() {
    let _here = here();
    for value in [None, Some(""), Some("   "), Some("maybe")] {
        assert!(checkout_says(value), "{value:?}");
    }
}

const CALLERS: [&str; 3] = ["src", "src/config", "src/core/bootstrap-stages"];

#[test]
fn resolves_the_same_package_root_from_every_depth() {
    let repo = repo_root();
    for dir in CALLERS {
        assert_eq!(
            resolve_install_root(&path::join(&[&repo, dir])),
            repo,
            "{dir}"
        );
    }
}

#[test]
fn gives_index_ts_config_ts_and_the_bootstrap_stages_one_runtime_root() {
    let _here = here();
    let repo = repo_root();
    let roots: Vec<_> = CALLERS
        .iter()
        .map(|dir| {
            resolve_runtime_paths(&RuntimePathOptions {
                module_dir: Some(path::join(&[&repo, dir])),
                env: env(&[]),
                home_dir: Some("/Users/tester".into()),
                cwd: Some("/Users/tester".into()),
                platform: Some(Platform::Posix),
                ..RuntimePathOptions::default()
            })
        })
        .collect();
    for paths in &roots {
        assert_eq!(paths.install_root, repo);
        assert_eq!(paths.config_root, roots[0].config_root);
    }
}

#[test]
fn finds_the_package_root_of_a_packaged_install_from_a_nested_dist_module() {
    let pkg = TempDir::new("installroot");
    std::fs::write(
        pkg.path().join("package.json"),
        r#"{"name":"strada-brain"}"#,
    )
    .unwrap();
    let nested = pkg.path().join("dist/core/bootstrap-stages");
    std::fs::create_dir_all(&nested).unwrap();
    let root = |dir: &Path| resolve_install_root(&dir.to_string_lossy());
    let expected = pkg.path().to_string_lossy().into_owned();
    assert_eq!(root(&nested), expected);
    assert_eq!(root(&pkg.path().join("dist")), expected);
}
