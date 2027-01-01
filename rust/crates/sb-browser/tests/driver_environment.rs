//! The driver is a process of its own, where the original has Playwright in its process: it has
//! to see the `.env` values too (`HOME`, `PLAYWRIGHT_BROWSERS_PATH`, what the browser is given).
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use sb_browser::agents::tools::browser_automation::BrowserType;
use sb_browser::playwright::PlaywrightChromium;
use sb_log::runtime_paths;
use sb_replay::TempDir;

const CHILD: &str = "SB_BROWSER_DRIVER_OUT";

/// The process: a `.env` was laid, and the driver is a stand-in that writes down what it is given.
#[test]
fn child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let mut env = runtime_paths::process_env();
    env.insert(
        "PLAYWRIGHT_BROWSERS_PATH".to_owned(),
        "/invented/d".to_owned(),
    );
    env.insert("HOME".to_owned(), "/invented/home".to_owned());
    env.remove("ZZ_GONE");
    runtime_paths::lay_env(&env, &["ZZ_GONE".to_owned()]);
    let answer = sb_rt::run(async { PlaywrightChromium::new().launch(true).await.err() }).unwrap();
    // The script is no driver: it ends, and the launch fails.
    assert!(answer.is_some());
}

#[test]
fn the_driver_is_given_what_the_dotenv_set() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    let dir = TempDir::new().unwrap();
    let root = Path::new(&dir.path()).to_owned();
    std::fs::create_dir(root.join("package")).unwrap();
    std::fs::write(root.join("package/cli.js"), "").unwrap();
    node_stand_in(&root);
    let out = root.join("out");
    let run = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env("PLAYWRIGHT_DRIVER_PATH", &root)
        .env_remove("PLAYWRIGHT_NODE_EXE")
        .env_remove("PLAYWRIGHT_CLI_JS")
        .env("PLAYWRIGHT_BROWSERS_PATH", "/invented/p")
        .env("ZZ_GONE", "p")
        .env(CHILD, &out)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(out).unwrap(),
        "run-driver|/invented/d|/invented/home|unset"
    );
}

/// In place of node: writes down what it is given.
#[cfg(unix)]
fn node_stand_in(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let node = root.join("node");
    let script = format!(
        "#!/bin/sh\nprintf '%s|%s|%s|%s' \"$2\" \"$PLAYWRIGHT_BROWSERS_PATH\" \"$HOME\" \"${{ZZ_GONE-unset}}\" > \"${CHILD}\"\n"
    );
    std::fs::write(&node, script).unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The same as an `.exe`, which is what the driver's `node` is on Windows.
#[cfg(windows)]
fn node_stand_in(root: &Path) {
    let source = root.join("node.rs");
    let text = format!(
        r#"fn main() {{
    let var = |name: &str, unset: &str| std::env::var(name).unwrap_or_else(|_| unset.into());
    let said = format!(
        "{{}}|{{}}|{{}}|{{}}",
        std::env::args().nth(2).unwrap_or_default(),
        var("PLAYWRIGHT_BROWSERS_PATH", ""),
        var("HOME", ""),
        var("ZZ_GONE", "unset")
    );
    let _ = std::fs::write(var("{CHILD}", ""), said);
}}
"#
    );
    std::fs::write(&source, text).unwrap();
    let built = Command::new("rustc")
        .args(["--edition", "2021", "-o"])
        .arg(root.join("node.exe"))
        .arg(&source)
        .status()
        .unwrap();
    assert!(built.success());
}
