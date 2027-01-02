//! W12-APP1, W10-CLI1.8: what `strada daemon` puts on the wire and what it says of a connection
//! refused, cut in an answer or closed without one, against the recorded original
//! (`rust/fixtures/sb-app/W12-APP1/wire.ts`).
#![cfg(unix)]
// A test may unwrap.
#![allow(clippy::string_slice, clippy::unwrap_used)]

mod w10_swt1_world;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;

use sb_instance::core::operator_credential::operator_credential_path;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir};
use w10_swt1_world::Install;

/// Takes one connection, keeps the request it reads and answers as `mode` names it.
fn sink(listener: TcpListener, mode: String) -> mpsc::Receiver<String> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut heard = Vec::new();
            let mut part = [0; 4096];
            loop {
                let read = stream.read(&mut part).unwrap();
                if read == 0 {
                    break;
                }
                heard.extend_from_slice(&part[..read]);
                let text = String::from_utf8_lossy(&heard).into_owned();
                let Some(end) = text.find("\r\n\r\n") else {
                    continue;
                };
                let length = text
                    .to_ascii_lowercase()
                    .split("content-length: ")
                    .nth(1)
                    .and_then(|rest| rest.split("\r\n").next().and_then(|n| n.parse().ok()))
                    .unwrap_or(0);
                if heard.len() >= end + 4 + length {
                    send.send(text).unwrap();
                    break;
                }
            }
            let answer: &[u8] = match mode.as_str() {
                "closed" => b"",
                "cut" => b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}",
                _ => {
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                       Content-Length: 2\r\nConnection: close\r\n\r\n{}"
                }
            };
            let _ = stream.write_all(answer);
        }
    });
    receive
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

/// The name of the credential file is a hash of where the program is.
fn unhashed(said: &str) -> String {
    let Some(end) = said.find(".operator.json") else {
        return said.to_owned();
    };
    let start = said[..end].rfind('/').unwrap() + 1;
    format!("{}<key>{}", &said[..start], &said[end..])
}

#[test]
fn the_daemon_commands_write_and_report_what_the_original_did() {
    let cases = sb_replay::load(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W12-APP1/wire.json",
    )))
    .unwrap();
    for case in cases {
        let input = &case.input;
        let mode = text(input, "mode");
        let args: Vec<String> = input
            .get("args")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap().to_string_lossy())
            .collect();
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: recorded as a failure", case.name);
        };

        let install = Install::new();
        let folder = TempDir::new().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let home = home.to_str().unwrap();
        let root = fs::canonicalize(&install.root).unwrap();
        let root = root.to_str().unwrap();
        let npm = format!("{home}/npm");
        fs::write(&npm, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let heard = if mode == "refused" {
            drop(listener);
            None
        } else {
            Some(sink(listener, mode.clone()))
        };
        let config_root = format!("{home}/root");
        let credential = operator_credential_path(&config_root, root);
        fs::create_dir_all(std::path::Path::new(&credential).parent().unwrap()).unwrap();
        fs::write(
            &credential,
            format!(
                "{{\"baseUrl\":\"http://127.0.0.1:{port}\",\"pid\":1,\"token\":\"{}\"}}\n",
                "t".repeat(43)
            ),
        )
        .unwrap();
        fs::set_permissions(&credential, fs::Permissions::from_mode(0o600)).unwrap();

        let output = Command::new(format!("{root}/strada-program"))
            .args(&args)
            .current_dir(root)
            .env_clear()
            .env("PATH", format!("{home}:/usr/bin:/bin"))
            .env("HOME", home)
            .env("TZ", "UTC")
            .env("STRADA_HOME", &config_root)
            .env("STRADA_ENGINE", "rust")
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .env("ANTHROPIC_API_KEY", "invented")
            .env("PROVIDER_CHAIN", "claude")
            .env("UNITY_PROJECT_PATH", home)
            .env("DASHBOARD_ENABLED", "true")
            .env("DASHBOARD_PORT", port.to_string())
            .env("WEBSOCKET_DASHBOARD_AUTH_TOKEN", "bearer-of-a-test")
            .stdin(Stdio::null())
            .output()
            .unwrap();

        let mask = |said: &str| {
            unhashed(
                &said
                    .replace(&port.to_string(), "<port>")
                    .replace(home, "<home>"),
            )
        };
        assert_eq!(
            Some(&Value::from(f64::from(output.status.code().unwrap()))),
            expected.get("code"),
            "{}",
            case.name
        );
        assert_eq!(
            output.stdout,
            text(expected, "out").as_bytes(),
            "{}",
            case.name
        );
        // Node's own warning about the loader the recording runs through is no part of it.
        let recorded: String = text(expected, "err")
            .split_inclusive('\n')
            .filter(|line| !line.starts_with("(node:") && !line.starts_with("(Use `node"))
            .collect();
        assert_eq!(
            mask(&String::from_utf8_lossy(&output.stderr)),
            unhashed(&recorded),
            "{}",
            case.name
        );
        let requests: Vec<String> = heard
            .map(|heard| heard.try_iter().map(|request| mask(&request)).collect())
            .unwrap_or_default();
        let wanted: Vec<String> = expected
            .get("requests")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|request| request.as_str().unwrap().to_string_lossy())
            .collect();
        assert_eq!(requests, wanted, "{}", case.name);
    }
}
