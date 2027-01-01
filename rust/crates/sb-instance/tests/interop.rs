//! The lock files and the operator credential between the original under Node and this port,
//! in both orders, on the same files.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "common/child.rs"]
mod child;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

use sb_instance::core::operator_credential::{
    OperatorCredential, OperatorCredentialRead, operator_credential_path,
    publish_operator_credential, read_operator_credential, withdraw_operator_credential,
};
use sb_instance::core::runtime_lock::{
    AcquireOptions, AcquireResult, RuntimeLockHolder, acquire_runtime_lock, install_lock_path,
    legacy_runtime_lock_path, read_runtime_lock_holder,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_rt::start;

struct Node {
    child: Child,
    said: BufReader<ChildStdout>,
}

impl Node {
    fn start() -> Self {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut child = Command::new("node")
            .args(["--import", "tsx", "rust/fixtures/sb-instance/peer.ts"])
            .current_dir(repository)
            .env("NODE_OPTIONS", "--no-deprecation")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let said = BufReader::new(child.stdout.take().unwrap());
        let mut node = Node { child, said };
        assert_eq!(node.line(), "ready");
        node
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.said.read_line(&mut line).unwrap();
        line.trim_end_matches('\n').to_owned()
    }

    fn ask(&mut self, command: &[&str]) -> Value {
        let command = Value::Array(command.iter().map(|&part| part.into()).collect());
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", json::stringify(&command).unwrap()).unwrap();
        json::parse(&self.line()).unwrap()
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn block<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}

fn options(install: &str, config: &str) -> AcquireOptions {
    AcquireOptions {
        install_root: install.to_owned(),
        config_root: config.to_owned(),
        channel_type: "rust".to_owned(),
        ..AcquireOptions::default()
    }
}

/// Who refuses this process: the holder's pid and channel.
fn refused_by(install: &str, config: &str) -> Option<(f64, String, bool)> {
    let options = options(install, config);
    block(async move {
        match start(acquire_runtime_lock(options)).await.unwrap() {
            AcquireResult::Refused { holder, local, .. } => {
                Some((holder.pid, holder.channel.to_string_lossy(), local))
            }
            AcquireResult::Acquired(release) => {
                release.release().await.unwrap();
                None
            }
        }
    })
}

fn holder(install: &str, config: &str) -> Option<RuntimeLockHolder> {
    let (install, config) = (install.to_owned(), config.to_owned());
    block(start_holder(install, config))
}

async fn start_holder(install: String, config: String) -> Option<RuntimeLockHolder> {
    start(read_runtime_lock_holder(install, config)).await
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    value.get(key).and_then(Value::as_bool)
}

fn pid_of(value: &Value) -> Option<f64> {
    value.get("pid").and_then(Value::as_number)
}

#[test]
fn child_holder() {
    child::hold_if_asked();
}

#[test]
fn a_lock_node_holds_refuses_rust_at_either_path_and_is_identified_there() {
    let (config, install) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (c, i) = (config.path(), install.path());
    let mut node = Node::start();
    let got = node.ask(&["acquire", &i, &c]);
    assert_eq!(flag(&got, "acquired"), Some(true));
    let pid = pid_of(&got).unwrap();

    let primary = install_lock_path(&c, &i, "runtime");
    let legacy = legacy_runtime_lock_path(&i);
    let body = fs::read_to_string(&primary).unwrap();
    assert_eq!(fs::read_to_string(&legacy).unwrap(), body);
    assert_eq!(refused_by(&i, &c), Some((pid, "node".to_owned(), true)));
    // What Node recorded of its own start is what Rust reads of that process. On Windows it
    // records none (`runtime-lock.ts`), so nothing identifies the holder.
    let held = holder(&i, &c).unwrap();
    assert_eq!(
        held.identified,
        !cfg!(windows),
        "{:?}",
        held.unidentified_because
    );
    for gone in [&primary, &legacy] {
        fs::remove_file(gone).unwrap();
        assert_eq!(refused_by(&i, &c).map(|r| r.0), Some(pid));
        fs::write(gone, &body).unwrap();
    }

    node.ask(&["release"]);
    assert!(fs::metadata(&primary).is_err() && fs::metadata(&legacy).is_err());
    assert_eq!(refused_by(&i, &c), None);
}

#[test]
fn a_lock_rust_holds_refuses_node_and_is_identified_there() {
    let (config, install) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (c, i) = (config.path(), install.path());
    let (mut rust, said) = child::spawn_holder(&i, &c);
    assert_eq!(said, "acquired");
    let pid = f64::from(rust.id());
    let mut node = Node::start();
    let got = node.ask(&["acquire", &i, &c]);
    let held = node.ask(&["holder", &i, &c]);
    rust.kill().unwrap();
    rust.wait().unwrap();

    assert_eq!(flag(&got, "acquired"), Some(false));
    assert_eq!(flag(&got, "local"), Some(true));
    assert_eq!(got.get("holder").and_then(pid_of), Some(pid));
    // On Windows a lock records no start time, so it identifies nothing.
    assert_eq!(flag(&held, "identified"), Some(!cfg!(windows)), "{held:?}");
    // The holder was killed: Node takes its stale locks over.
    let after = node.ask(&["acquire", &i, &c]);
    assert_eq!(flag(&after, "acquired"), Some(true));
    node.ask(&["release"]);
}

#[test]
fn rust_takes_over_what_a_killed_node_left_and_node_what_rust_released() {
    let (config, install) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (c, i) = (config.path(), install.path());
    {
        let mut node = Node::start();
        assert_eq!(
            flag(&node.ask(&["acquire", &i, &c]), "acquired"),
            Some(true)
        );
    }
    assert!(fs::metadata(install_lock_path(&c, &i, "runtime")).is_ok());
    assert_eq!(refused_by(&i, &c), None);
    let mut node = Node::start();
    assert_eq!(
        flag(&node.ask(&["acquire", &i, &c]), "acquired"),
        Some(true)
    );
    node.ask(&["release"]);
}

#[test]
fn a_credential_one_side_publishes_the_other_reads_and_only_its_own_bytes_withdraw() {
    let dir = TempDir::new().unwrap();
    let file = operator_credential_path(&dir.path(), "/opt/strada");
    let mut node = Node::start();

    let written = node.ask(&["publish", &file]);
    let written = written.as_str().map(JsString::to_string_lossy).unwrap();
    let path = file.clone();
    let read = block(async move { read_operator_credential(&path).await });
    let OperatorCredentialRead::Ok(credential) = read else {
        panic!("{read:?}");
    };
    assert_eq!(credential.token.to_string_lossy(), "n".repeat(43));
    let path = file.clone();
    assert!(block(async move {
        withdraw_operator_credential(&path, &written).await.unwrap()
    }));
    assert!(fs::metadata(&file).is_err());

    let ours = OperatorCredential {
        base_url: JsString::from("http://[::1]:3100"),
        pid: 77.0,
        token: JsString::from("r".repeat(43).as_str()),
    };
    let path = file.clone();
    let bytes = block(async move { publish_operator_credential(&path, &ours).await.unwrap() });
    let got = node.ask(&["read", &file]);
    assert_eq!(
        json::stringify(&got).unwrap(),
        format!(
            r#"{{"kind":"ok","credential":{}}}"#,
            bytes.trim_end_matches('\n')
        )
    );
    assert_eq!(
        node.ask(&["withdraw", &file, "other"]).as_bool(),
        Some(false)
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), bytes);
    assert_eq!(node.ask(&["withdraw", &file, &bytes]).as_bool(), Some(true));
    assert!(fs::metadata(&file).is_err());
}
