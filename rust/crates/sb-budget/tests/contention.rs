//! One wallet, two processes: the original's manager in Node and the port in this one, in both
//! orders. Needs `node` and the repository's `node_modules`. The storage on this side is the
//! test stand-in for `DaemonStorage`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;

use common::daemon_storage::DaemonStorage;
use sb_budget::budget::budget_config_store::BudgetConfigUpdate;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::unified_budget_manager::{
    BudgetEvent, BudgetEventBus, BudgetProcessOptions, UnifiedBudgetManager,
};
use sb_contracts::AppError;

struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

struct Node {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Node {
    fn start(home: &str, db: &str) -> Node {
        let repository: PathBuf =
            sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
                .unwrap();
        let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
        // A `file:` URL, which takes `/` and no drive letter as its host.
        let sandbox = sandbox.to_str().unwrap().replace('\\', "/");
        let sandbox = format!("file:///{}", sandbox.trim_start_matches('/'));
        let mut command = Command::new("node");
        command
            .args(["--import", "tsx", "--import"])
            .arg(sandbox)
            .arg(repository.join("rust/fixtures/sb-budget/driver.ts"))
            .arg(db)
            .current_dir(&repository)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", home)
            .env("STRADA_HOME", home)
            .env("TMPDIR", home)
            .env("TSX_DISABLE_CACHE", "1")
            .env("TZ", "UTC");
        if cfg!(windows) {
            // Node does not start without SystemRoot, and reads its home and temporary folder here.
            command
                .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
                .env("USERPROFILE", home)
                .env("TEMP", home)
                .env("TMP", home);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("node is needed to run the original beside the port");
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut node = Node {
            child,
            input,
            output,
        };
        assert_eq!(node.answer(), "\"ready\"");
        node
    }

    fn send(&mut self, line: &str) {
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
    }

    /// The next answer; the logger's console lines are passed over.
    fn answer(&mut self) -> String {
        loop {
            let mut line = String::new();
            assert!(self.output.read_line(&mut line).unwrap() > 0, "node ended");
            if line.starts_with(['"', '[', 'n']) || line.trim().parse::<u32>().is_ok() {
                return line.trim().to_owned();
            }
        }
    }

    fn ask(&mut self, line: &str) -> String {
        self.send(line);
        self.answer()
    }

    fn exit(mut self) {
        drop(self.input.take());
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn manager(db: &str) -> UnifiedBudgetManager {
    UnifiedBudgetManager::new(
        Rc::new(DaemonStorage::open(db)),
        Rc::new(Quiet),
        Some(Rc::new(|_| None)),
        BudgetProcessOptions::default(),
    )
}

fn limit(m: &UnifiedBudgetManager, usd: f64) {
    m.update_config(&BudgetConfigUpdate {
        daily_limit_usd: Some(usd),
        ..Default::default()
    })
    .unwrap();
}

fn admit(m: &UnifiedBudgetManager, usd: f64) -> Option<String> {
    m.reserve_if_affordable(usd, BudgetSource::Chat, None)
}

fn state(m: &UnifiedBudgetManager) -> (f64, f64, f64) {
    let s = m.get_snapshot().unwrap();
    let e = s.estimates.unwrap();
    (s.global.daily.used_usd, e.outstanding_usd, e.reconciled_usd)
}

#[test]
fn node_holds_first_then_rust() {
    let dir = sb_replay::TempDir::new().unwrap();
    let db = dir.join("daemon.db");
    // The original creates the database.
    let mut node = Node::start(&dir.path(), &db);
    assert_eq!(node.ask("limit 1"), "\"ok\"");
    let held = node.ask("admit 0.6");
    assert!(held.starts_with('"'), "{held}");
    let rust = manager(&db);
    assert_eq!(admit(&rust, 0.6), None);
    let small = admit(&rust, 0.3).unwrap();
    // Node sees what Rust holds.
    assert_eq!(node.ask("admit 0.2"), "null");
    rust.record_cost(
        0.25,
        BudgetSource::Chat,
        &CostMetadata {
            reservation_id: Some(small.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    rust.release(&small);
    assert_eq!(node.ask("state"), "[0.25,0.6,0]");
    // While Node lives its liability is not reclaimable.
    assert_eq!(rust.reconcile_orphaned_reservations().unwrap().orphans, 0);
    node.exit();
    // Gone without releasing, but its heartbeat is still fresh: that outranks the pid probe.
    assert_eq!(rust.reconcile_orphaned_reservations().unwrap().orphans, 0);
    // Past the heartbeat's five minutes the probe proves it, and the remainder stays as an
    // estimate.
    DaemonStorage::open(&db)
        .run(
            "UPDATE budget_owners SET heartbeat_at = heartbeat_at - 360000 WHERE owner_pid <> ?",
            vec![sb_js::json::Value::Number(f64::from(std::process::id()))],
        )
        .unwrap();
    let recovered = rust.reconcile_orphaned_reservations().unwrap();
    assert_eq!((recovered.orphans, recovered.estimated_usd), (1, Some(0.6)));
    assert_eq!(state(&rust), (0.25, 0.6, 0.6));
    assert_eq!(admit(&rust, 0.2), None);
    assert!(admit(&rust, 0.15).is_some());
}

#[test]
fn rust_holds_first_then_node() {
    let dir = sb_replay::TempDir::new().unwrap();
    let db = dir.join("daemon.db");
    // The port's stand-in creates the database, and the original opens it.
    let rust = manager(&db);
    limit(&rust, 1.0);
    let held = admit(&rust, 0.6).unwrap();
    let mut node = Node::start(&dir.path(), &db);
    assert_eq!(node.ask("admit 0.6"), "null");
    let small = node.ask("admit 0.3");
    let small = small.trim_matches('"').to_owned();
    assert_eq!(admit(&rust, 0.2), None);
    assert_eq!(node.ask(&format!("record 0.25 {small}")), "\"ok\"");
    assert_eq!(node.ask(&format!("release {small}")), "\"ok\"");
    assert_eq!(state(&rust), (0.25, 0.6, 0.0));
    rust.release(&held);
    assert!(node.ask("admit 0.7").starts_with('"'));
    assert_eq!(admit(&rust, 0.1), None);
    node.exit();
}

/// Both admit against the same dollar at once: the wallet never carries more than it holds.
#[test]
fn both_hammering_never_overcommit() {
    for node_creates in [true, false] {
        let dir = sb_replay::TempDir::new().unwrap();
        let db = dir.join("daemon.db");
        let first = (!node_creates).then(|| manager(&db));
        let mut node = Node::start(&dir.path(), &db);
        let rust = first.unwrap_or_else(|| manager(&db));
        // 64 slots of 1/64 dollar, so the sum is exact.
        limit(&rust, 1.0);
        node.send("hammer 0.015625 60");
        let mine = (0..60).filter(|_| admit(&rust, 0.015625).is_some()).count();
        let theirs: usize = node.answer().parse().unwrap();
        assert_eq!(mine + theirs, 64, "rust {mine}, node {theirs}");
        assert_eq!(state(&rust), (0.0, 1.0, 0.0));
        node.exit();
    }
}
