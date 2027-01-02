//! The driver's Node reads `NODE_OPTIONS` and `NODE_EXTRA_CA_CERTS` as the program was started
//! with them, not as a `.env` sets them: the original is one Node, which had started before.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use sb_browser::agents::tools::browser_automation::BrowserType;
use sb_browser::playwright::PlaywrightChromium;
use sb_log::runtime_paths;
use sb_replay::TempDir;

const CHILD: &str = "SB_BROWSER_OPTIONS_OUT";

/// The process: a `.env` was laid whose `NODE_OPTIONS` would stop Node.
#[test]
fn child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let mut env = runtime_paths::process_env();
    env.insert(
        "NODE_OPTIONS".to_owned(),
        "--require=/invented/missing.js".to_owned(),
    );
    env.insert(
        "NODE_EXTRA_CA_CERTS".to_owned(),
        "/invented/b.pem".to_owned(),
    );
    runtime_paths::lay_env(&env, &[]);
    let answer = sb_rt::run(async { PlaywrightChromium::new().launch(true).await.err() }).unwrap();
    // The script is no driver: it ends, and the launch fails.
    assert!(answer.is_some());
}

/// What the driver's Node is given when the program was started with `options`.
fn seen(options: Option<&str>) -> String {
    let dir = TempDir::new().unwrap();
    let root = Path::new(&dir.path()).to_owned();
    std::fs::create_dir(root.join("package")).unwrap();
    std::fs::write(root.join("package/cli.js"), "").unwrap();
    let node = root.join("node");
    // The real Node has to start with what the script was given.
    let script = format!(
        "#!/bin/sh\nnode -e '' && printf '%s|%s' \"${{NODE_OPTIONS-unset}}\" \"${{NODE_EXTRA_CA_CERTS-unset}}\" > \"${CHILD}\"\n"
    );
    std::fs::write(&node, script).unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = root.join("out");
    let mut run = Command::new(std::env::current_exe().unwrap());
    run.args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env("PLAYWRIGHT_DRIVER_PATH", &root)
        .env_remove("PLAYWRIGHT_NODE_EXE")
        .env_remove("PLAYWRIGHT_CLI_JS")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_EXTRA_CA_CERTS")
        .env(CHILD, &out);
    if let Some(options) = options {
        run.env("NODE_OPTIONS", options);
    }
    let run = run.output().unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    std::fs::read_to_string(out).unwrap_or_default()
}

#[test]
fn the_driver_starts_with_what_the_program_was_started_with() {
    if std::env::var_os(CHILD).is_some() {
        return;
    }
    assert_eq!(seen(None), "unset|unset");
    assert_eq!(
        seen(Some("--max-old-space-size=200")),
        "--max-old-space-size=200|unset"
    );
}
