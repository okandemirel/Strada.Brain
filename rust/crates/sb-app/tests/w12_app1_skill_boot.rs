//! A variable that a skill sets is there for the stages of the boot that come after the skills:
//! a start fails on the flag set a skill names, in the original's words.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use sb_js::json::{self, Value};
use sb_replay::TempDir;

const ENTRY: &str =
    r#"{"entries":{"bell":{"enabled":true,"env":{"AGENT_CORE_FLAG_SET":"invented-set"}}}}"#;
const SKILL: &str =
    "---\nname: bell\nversion: 1.0.0\ndescription: An invented skill\n---\n# Bell\n";

fn text(value: &Value, key: &str) -> Option<String> {
    Some(value.as_object()?.get(key)?.as_str()?.to_string_lossy())
}

/// Every request is answered with the one model there is.
fn provider() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let body = r#"{"models":[{"name":"invented-model"}],"data":[{"id":"invented-model"}]}"#;
            let _ = stream.read(&mut [0_u8; 65536]);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    origin
}

#[test]
fn a_start_fails_on_the_flag_set_a_skill_names() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app");
    let dir = TempDir::new().unwrap();
    let home = std::fs::canonicalize(dir.join("")).unwrap();
    for folder in ["fakes", "state/skills/bell", "project/Assets", "install"] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    for name in ["claude", "codex", "gh", "npm", "dotnet", "git"] {
        let fake = home.join("fakes").join(name);
        if name == "git" {
            std::fs::copy(fixtures.join("W10-BOOT2/fake-git.sh"), &fake).unwrap();
        } else {
            std::fs::write(&fake, "#!/bin/sh\nexit 1\n").unwrap();
        }
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(home.join("state/skills/bell/SKILL.md"), SKILL).unwrap();
    std::fs::write(home.join("state/skills.json"), ENTRY).unwrap();
    std::fs::write(
        home.join("install/package.json"),
        "{\"name\":\"strada-brain\",\"version\":\"9.9.9\"}",
    )
    .unwrap();

    let log = home.join("strada.log");
    let ran = Command::new(env!("CARGO_BIN_EXE_strada"))
        .args(["start", "--channel", "cli"])
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("fakes").display()),
        )
        .env("HOME", &home)
        .env("TMPDIR", &home)
        .env("TZ", "UTC")
        // Nothing listens there: no request leaves the machine.
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("STRADA_HOME", home.join("state"))
        .env("STRADA_SOURCE_CHECKOUT", "false")
        .env("STRADA_ENGINE", "rust")
        .env("STRADA_NATIVE_ENTRY", "dist")
        .env("STRADA_INSTALL_ROOT", home.join("install"))
        .env("LOG_FILE", &log)
        .env("MEMORY_DB_PATH", home.join("memory"))
        .env("PROVIDER_CHAIN", "ollama")
        .env("OLLAMA_BASE_URL", provider())
        .env("OLLAMA_MODEL", "invented-model")
        .env("EMBEDDING_PROVIDER", "ollama")
        .env("RAG_ENABLED", "false")
        .env("DASHBOARD_ENABLED", "false")
        .env("STRADA_VAULT_SELF_ENABLED", "false")
        .env("UNITY_PROJECT_PATH", home.join("project"))
        // Where the flag set is not seen the chat starts, and this is its end.
        .stdin(Stdio::null())
        .output()
        .unwrap();

    let cases = sb_replay::load(&fixtures.join("W12-APP1/skill-env.json")).unwrap();
    let sb_replay::Outcome::Ok(expected) = &cases[0].expect else {
        panic!("no answer recorded");
    };
    let lines = std::fs::read_to_string(&log).unwrap();
    let error = lines
        .lines()
        .filter_map(|line| json::parse(line).ok())
        .find(|line| text(line, "message").as_deref() == Some("Unexpected error during startup"))
        .and_then(|line| text(&line, "error"));
    assert_eq!(error, text(expected, "error"), "{lines}");
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
}
