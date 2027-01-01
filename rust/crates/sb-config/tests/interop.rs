//! The `.env` save lock between the original under Node and this port, in both orders
//! (design/ARCHITECTURE.md section 5.3). A `.env` that is a FIFO holds a save inside its
//! lock: the read of the old file waits until the test writes it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
#[cfg(unix)]
use std::time::{Duration, Instant};

use sb_config::env_file::{
    EnvFileError, LockTimings, PersistSetupOptions, PersistSetupResult, persist_setup,
};
#[cfg(unix)]
use sb_js::json::{self, Value};
#[cfg(unix)]
use sb_log::node_process::host_name;
use sb_replay::TempDir;

struct Node {
    child: Child,
    said: BufReader<ChildStdout>,
}

impl Node {
    fn start(dir: &TempDir, env_path: &str, prefix: &str, count: usize, timeout_ms: u64) -> Self {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut child = Command::new("node")
            .args(["--import", "tsx", "rust/fixtures/sb-config/save.ts"])
            .args([
                env_path,
                prefix,
                &count.to_string(),
                &timeout_ms.to_string(),
            ])
            .current_dir(repository)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", dir.path())
            // Windows: Node aborts without `SystemRoot`, and `tsx` writes under `TEMP`.
            .envs(["SystemRoot", "TEMP"].into_iter().filter_map(|name| {
                let kept = cfg!(windows).then(|| std::env::var_os(name))?;
                kept.map(|value| (name, value))
            }))
            .env("NODE_OPTIONS", "--no-deprecation")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(child.stdout.take().unwrap());
        let mut ready = String::new();
        said.read_line(&mut ready).unwrap();
        assert_eq!(ready, "ready\n");
        Node { child, said }
    }

    fn go(&mut self) {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin.write_all(b"go\n").unwrap();
    }

    /// What every save did, once the process has left.
    fn finish(mut self) -> Vec<String> {
        let lines = (&mut self.said).lines().map(Result::unwrap).collect();
        assert!(self.child.wait().unwrap().success());
        lines
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn save(env_path: &str, line: &str, timeout_ms: f64) -> Result<PersistSetupResult, EnvFileError> {
    let options = PersistSetupOptions {
        lock: LockTimings {
            timeout_ms,
            ..LockTimings::default()
        },
        ..PersistSetupOptions::default()
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(persist_setup(env_path, &[line.to_owned()], &options))
}

#[cfg(unix)] // the save is held on a FIFO
fn fifo(path: &str) {
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

#[cfg(unix)] // the save is held on a FIFO
/// Lets the save that is reading the FIFO go on.
fn release(path: &str) {
    fs::write(path, "HELD=1\n").unwrap();
}

fn keys(env_path: &str) -> Vec<String> {
    let saved = sb_config::dotenv::parse(&fs::read_to_string(env_path).unwrap()).unwrap();
    saved.iter().map(|(k, _)| k.to_string_lossy()).collect()
}

#[cfg(unix)] // the save is held on a FIFO
/// The lock of a save, as soon as its body is there: who holds it.
fn holder(env_path: &str) -> (f64, String) {
    let lock = format!("{env_path}.lock");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(body) = fs::read_to_string(&lock)
            && let Ok(body) = json::parse(&body)
        {
            let pid = body.get("pid").and_then(Value::as_number).unwrap();
            let host = body.get("host").and_then(Value::as_str).unwrap();
            return (pid, host.to_string_lossy());
        }
        assert!(Instant::now() < deadline, "no lock appeared");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)] // the save is held on a FIFO
#[test]
fn a_save_of_the_original_holds_off_this_one() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fifo(&env_path);
    let mut node = Node::start(&dir, &env_path, "NODE_", 1, 15_000);
    node.go();
    let pid = node.child.id();
    assert_eq!(holder(&env_path), (f64::from(pid), host_name()));

    let refused = save(&env_path, "RUST=1", 200.0).unwrap_err().to_string();
    assert!(
        refused.contains(&format!("held by pid {pid} on {}", host_name())),
        "{refused}"
    );

    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| save(&env_path, "RUST=2", 30_000.0).unwrap());
        std::thread::sleep(Duration::from_millis(100));
        assert!(!waiting.is_finished());
        release(&env_path);
        waiting.join().unwrap();
    });
    assert_eq!(node.finish(), ["saved"]);
    assert_eq!(keys(&env_path), ["HELD", "NODE_0", "RUST"]);
}

#[cfg(unix)] // the save is held on a FIFO
#[test]
fn a_save_of_this_port_holds_off_the_original() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fifo(&env_path);
    std::thread::scope(|scope| {
        let holding = scope.spawn(|| save(&env_path, "RUST=1", 30_000.0).unwrap());
        let me = std::process::id();
        assert_eq!(holder(&env_path), (f64::from(me), host_name()));

        let mut impatient = Node::start(&dir, &env_path, "NO_", 1, 200);
        impatient.go();
        let said = impatient.finish();
        assert!(
            said[0].starts_with("refused Another process is still saving")
                && said[0].contains(&format!("held by pid {me} on {}", host_name())),
            "{said:?}"
        );

        let mut patient = Node::start(&dir, &env_path, "NODE_", 1, 30_000);
        patient.go();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!holding.is_finished());
        release(&env_path);
        holding.join().unwrap();
        assert_eq!(patient.finish(), ["saved"]);
    });
    assert_eq!(keys(&env_path), ["HELD", "RUST", "NODE_0"]);
}

#[cfg(unix)] // the save is held on a FIFO
#[test]
fn a_lock_left_by_a_killed_save_of_the_original_is_broken() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fifo(&env_path);
    let mut node = Node::start(&dir, &env_path, "NODE_", 1, 15_000);
    node.go();
    holder(&env_path);
    drop(node);
    fs::remove_file(&env_path).unwrap();
    let saved = save(&env_path, "RUST=1", 15_000.0).unwrap();
    assert_eq!(saved.merge.content, "RUST=1\n");
    assert!(!Path::new(&format!("{env_path}.lock")).exists());
}

#[test]
fn saves_of_both_at_once_lose_nothing() {
    const EACH: usize = 60;
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, "HAND=1\n").unwrap();
    let mut node = Node::start(&dir, &env_path, "NODE_", EACH, 30_000);
    node.go();
    // On Windows a rename over a `.env` somebody has open for a moment is refused (`EPERM`),
    // and neither side tries again: that save writes nothing and says so. The same goes for the
    // lock while the other side's removal of it is pending: the open is refused with `EPERM`,
    // which is not `EEXIST`, so it is not waited for. Whatever was said to be saved must still
    // be there.
    let busy = |said: &str| {
        cfg!(windows)
            && (said.contains("EPERM: operation not permitted, rename")
                || (said.contains("EPERM: operation not permitted, open")
                    && said.contains(".env.lock")))
    };
    let mut ours = 0;
    for i in 0..EACH {
        match save(&env_path, &format!("RUST_{i}={i}"), 30_000.0) {
            Ok(_) => ours += 1,
            Err(error) => assert!(busy(&error.to_string()), "{error}"),
        }
    }
    let theirs = node.finish();
    assert!(
        theirs.iter().all(|said| said == "saved" || busy(said)),
        "{theirs:?}"
    );
    assert_eq!(theirs.len(), EACH);
    let theirs = theirs.iter().filter(|said| *said == "saved").count();
    assert!(ours > EACH / 2 && theirs > EACH / 2, "{ours} {theirs}");
    let saved = keys(&env_path);
    let count = |prefix: &str| saved.iter().filter(|k| k.starts_with(prefix)).count();
    assert_eq!(
        (count("HAND"), count("NODE_"), count("RUST_")),
        (1, theirs, ours)
    );
}
