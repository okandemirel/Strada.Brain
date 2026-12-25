//! A runtime in a process of its own: this test binary run again as the holder of a lock.

#![allow(dead_code, clippy::unwrap_used)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use sb_instance::core::runtime_lock::{AcquireOptions, AcquireResult, acquire_runtime_lock};

const INSTALL: &str = "SB_HOLDER_INSTALL";
const CONFIG: &str = "SB_HOLDER_CONFIG";

/// What the test `child_holder` of a test binary does: nothing, unless this process was started
/// to hold a lock; then it takes it and waits to be killed.
pub fn hold_if_asked() {
    let (Ok(install_root), Ok(config_root)) = (std::env::var(INSTALL), std::env::var(CONFIG))
    else {
        return;
    };
    sb_rt::run(async move {
        let options = AcquireOptions {
            install_root,
            config_root,
            channel_type: "web".to_owned(),
            ..AcquireOptions::default()
        };
        let got = acquire_runtime_lock(options).await.unwrap();
        let said = match got {
            AcquireResult::Acquired(_) => "acquired",
            AcquireResult::Refused { .. } => "refused",
        };
        println!("\nholder:{said}");
        loop {
            sb_rt::sleep(1_000_000.0).await;
        }
    })
    .unwrap()
}

/// Starts the holder with its working directory at the config root, and waits for it to say
/// what it got.
pub fn spawn_holder(install_root: &str, config_root: &str) -> (Child, String) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["child_holder", "--exact", "--nocapture"])
        .env(INSTALL, install_root)
        .env(CONFIG, config_root)
        .current_dir(config_root)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let said = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(Result::unwrap)
        .find_map(|line| line.strip_prefix("holder:").map(str::to_owned))
        .unwrap();
    (child, said)
}
