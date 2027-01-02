//! What the boot smoke says when it cannot remove its own folder: `rmSync` throws there.

#![cfg(unix)]
// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Answers /health once the daemon says it is up; before that the port must be silent.
fn health_after(marker: PathBuf, port: u16) {
    std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(60);
        while !marker.exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let server = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let body = r#"{"status":"ok","uptime":1.25,"clients":0}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                sb_js::len16(body)
            );
        }
    });
}

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_folder_that_cannot_be_removed_fails_the_run() {
    let world = sb_replay::TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(PathBuf::from(world.path())).unwrap();
    let marker = root.join("up");
    std::fs::write(root.join("package.json"), "{}").unwrap();
    std::fs::create_dir(root.join("tmp")).unwrap();
    // A daemon that leaves its folder one nobody but root can empty.
    let daemon = root.join("daemon");
    std::fs::write(
        &daemon,
        format!(
            "#!/bin/sh\n\
             mkdir -p \"$MEMORY_DB_PATH/locked\"\n\
             : > \"$MEMORY_DB_PATH/locked/file\"\n\
             chmod 500 \"$MEMORY_DB_PATH/locked\"\n\
             trap 'exit 0' TERM\n\
             : > '{}'\n\
             while :; do sleep 1 & wait $!; done\n",
            marker.display()
        ),
    )
    .unwrap();
    mode(&daemon, 0o755);

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    health_after(marker, port);

    let mut command = Command::new(env!("CARGO_BIN_EXE_strada-dev"));
    command
        .arg("boot-smoke")
        .current_dir(&root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", root.join("tmp"))
        .env("STRADA_DEV_REPO_ROOT", &root)
        .env("BOOT_SMOKE_ENTRY", &daemon)
        .env("BOOT_SMOKE_PORT", port.to_string())
        .env("BOOT_SMOKE_TIMEOUT_S", "60");
    // Root may remove anything: the run is then made as `nobody`.
    if std::fs::metadata(&root).unwrap().uid() == 0 {
        mode(&root, 0o777);
        mode(&root.join("tmp"), 0o777);
        command.uid(65534).gid(65534);
    }
    let out = command.output().unwrap();

    let err = String::from_utf8_lossy(&out.stderr);
    let left: Vec<PathBuf> = std::fs::read_dir(root.join("tmp"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    // So that the world can be removed again.
    for folder in &left {
        let locked = folder.join("home/.strada/memory/locked");
        if locked.exists() {
            mode(&locked, 0o755);
        }
    }
    assert_eq!(left.len(), 1, "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("boot-smoke: clean shutdown (code 0"),
        "{out:?}"
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        err.lines().last(),
        Some(format!("Error: EACCES, Permission denied: '{}'", left[0].display()).as_str()),
        "{out:?}"
    );
}
