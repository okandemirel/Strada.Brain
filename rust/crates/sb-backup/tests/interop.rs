//! The original's command lines in Node processes and the port in this one, on the same files.
//! Needs `node` and the repository's `node_modules`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use common::{World, text};
use sb_backup::restore::{RestoreOptions, restore_runtime_data, run_restore_cli};
use sb_backup::run::run_backup_cli;
use sb_js::json::Value;
use sb_sqlite::{acquire_maintenance_exclusion, assert_no_maintenance_exclusion};

fn repository() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    sb_log::node_fs::canonicalize(manifest.join("../../..")).unwrap()
}

fn file_url(path: &Path) -> String {
    let path = path.to_str().unwrap().replace('\\', "/");
    format!("file:///{}", path.trim_start_matches('/'))
}

/// `node <script> <args>` with tsx, a throwaway home and no network.
fn node(world: &World, script: &str, args: &[String]) -> Command {
    let repository = repository();
    let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
    let home = world.at("node-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut command = Command::new("node");
    command
        .args(["--import", "tsx", "--import"])
        .arg(file_url(&sandbox))
        .arg(repository.join(script))
        .args(args)
        .current_dir(&repository)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", &home)
        .env("TMPDIR", &home)
        .env("TSX_DISABLE_CACHE", "1")
        .env("TZ", "UTC");
    if cfg!(windows) {
        // Node does not start without SystemRoot, and reads its home and temporary folder here.
        command
            .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
            .env("USERPROFILE", &home)
            .env("TEMP", &home)
            .env("TMP", &home);
    }
    command
}

fn run(world: &World, script: &str, args: &[String]) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = node(world, script, args)
        .output()
        .expect("node is needed to run the original beside the port");
    (
        status.code().unwrap(),
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

/// A Node process holding the exclusion or a connection until dropped.
struct Holder(Child);

impl Holder {
    fn start(world: &World, what: &str, path: &str) -> Holder {
        let args = [what.to_owned(), path.to_owned()];
        let mut child = node(world, "rust/fixtures/sb-backup/driver.ts", &args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("node is needed to run the original beside the port");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "held\n", "the driver did not get what it holds");
        Holder(child)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

const BACKUP: &str = "src/core/database-backup.ts";
const RESTORE: &str = "scripts/restore.mjs";

fn installation(world: &mut World) {
    let spool = "memory/web-attachment-blobs/web-attachments";
    let table = "CREATE TABLE web_attachments (token TEXT, path TEXT, retained INTEGER)";
    let row = format!("INSERT INTO web_attachments VALUES ('k', '$T/{spool}/k', 1)");
    let steps = [
        vec![
            "file".into(),
            format!("{spool}/k").into(),
            "kept bytes".into(),
        ],
        sql_step("memory/web-attachments.db", &[table, &row]),
        sql_step(
            "memory/agentdb/memory.db",
            &["CREATE TABLE t (v)", "INSERT INTO t VALUES ('agent')"],
        ),
        sql_step(
            "home/hub-owners.db",
            &["CREATE TABLE t (v)", "INSERT INTO t VALUES (1.5)"],
        ),
        vec![
            "link".into(),
            "home/trusted-skills.db".into(),
            "home/hub-owners.db".into(),
        ],
    ];
    for step in steps {
        world.step(&step);
    }
}

fn sql_step(file: &str, sql: &[&str]) -> Vec<Value> {
    let sql: Vec<Value> = sql.iter().map(|s| Value::from(*s)).collect();
    vec!["db".into(), file.into(), sql.into()]
}

fn backup_args(world: &World) -> Vec<String> {
    ["--source", "$T/memory", "--dest", "$T/out"]
        .into_iter()
        .chain(["--strada-home", "$T/home", "--user-home", "$T/user"])
        .map(|a| world.real(a))
        .collect()
}

fn restore_args(world: &World) -> Vec<String> {
    ["--backup-dir", "$T/out"]
        .into_iter()
        .chain([
            "--memory-root",
            "$T/new/memory",
            "--strada-home",
            "$T/new/home",
        ])
        .map(|a| world.real(a))
        .collect()
}

/// The restored tree, and the rows of the attachment table pointing into it.
fn restored(world: &World) -> String {
    sb_js::json::stringify(&world.tree("new")).unwrap()
}

fn check(tree: &str) {
    for expected in [
        "agent",
        "1.5",
        "kept bytes",
        "$T/new/memory/web-attachment-blobs/web-attachments/k",
        r#"["new/home/trusted-skills.db","link","$T/new/home/hub-owners.db"]"#,
    ] {
        assert!(tree.contains(expected), "{expected} is missing: {tree}");
    }
}

#[test]
fn the_port_restores_what_the_original_backed_up() {
    let mut world = World::new();
    installation(&mut world);
    let (code, _, err) = run(&world, BACKUP, &backup_args(&world));
    assert_eq!(code, 0, "{err}");
    let args = restore_args(&world);
    let outcome = world.command(|db, emit| run_restore_cli(db, &args, "the-port", emit));
    assert_eq!(
        outcome.get("code"),
        Some(&Value::Number(0.0)),
        "{}",
        text(outcome.get("err").unwrap())
    );
    check(&restored(&world));
}

#[test]
fn the_original_restores_what_the_port_backed_up() {
    let mut world = World::new();
    installation(&mut world);
    let args = backup_args(&world);
    let outcome = world.command(|db, emit| run_backup_cli(db, &args, emit));
    assert_eq!(
        outcome.get("code"),
        Some(&Value::Number(0.0)),
        "{}",
        text(outcome.get("err").unwrap())
    );
    // The sidecars `backup.sh` would leave, so the original verifies the port's digests.
    world.step(&["sidecars".into(), "out".into()]);
    let (code, out, err) = run(&world, RESTORE, &restore_args(&world));
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("copies checksum-verified; 0 had no sidecar to verify against"),
        "{out}"
    );
    check(&restored(&world));
}

#[test]
fn the_originals_exclusion_keeps_the_port_out() {
    let mut world = World::new();
    installation(&mut world);
    let args = backup_args(&world);
    world.command(|db, emit| run_backup_cli(db, &args, emit));
    let home = world.at("home");
    let held = Holder::start(&world, "exclusion", &home);
    let refused = restore_runtime_data(
        &world.db,
        RestoreOptions {
            backup_dir: world.at("out"),
            ..RestoreOptions::default()
        },
    )
    .unwrap_err();
    let pid = held.0.id();
    assert!(
        refused
            .message()
            .contains(&format!("is held by pid {pid} (restore")),
        "{refused}"
    );
    assert!(acquire_maintenance_exclusion(&home, "restore").is_err());
    assert!(assert_no_maintenance_exclusion(&home, "open it").is_err());
    drop(held);
    assert_no_maintenance_exclusion(&home, "open it").unwrap();
}

#[test]
fn the_ports_exclusion_keeps_the_original_out() {
    let mut world = World::new();
    installation(&mut world);
    let (code, _, err) = run(&world, BACKUP, &backup_args(&world));
    assert_eq!(code, 0, "{err}");
    let mut held = acquire_maintenance_exclusion(&world.at("new/home"), "restore").unwrap();
    let (code, _, err) = run(&world, RESTORE, &restore_args(&world));
    assert_eq!(code, 1);
    let pid = std::process::id();
    assert!(
        err.contains(&format!("is held by pid {pid} (restore")),
        "{err}"
    );
    assert!(!Path::new(&world.at("new/memory")).exists());
    held.release().unwrap();
    let (code, _, err) = run(&world, RESTORE, &restore_args(&world));
    assert_eq!(code, 0, "{err}");
}

#[test]
fn each_side_sees_a_database_the_other_has_open() {
    let mut world = World::new();
    installation(&mut world);
    let args = backup_args(&world);
    world.command(|db, emit| run_backup_cli(db, &args, emit));
    let target = world.at("home/hub-owners.db");
    let in_place = vec!["--backup-dir".to_owned(), world.at("out")];
    let held = Holder::start(&world, "connection", &target);
    let outcome = world.command(|db, emit| run_restore_cli(db, &in_place, "the-port", emit));
    assert!(text(outcome.get("err").unwrap()).contains("still in use by another connection"));
    drop(held);
    world.step(&["hold".into(), "home/hub-owners.db".into()]);
    let (code, _, err) = run(&world, RESTORE, &in_place);
    assert_eq!(code, 1);
    assert!(err.contains("still in use by another connection"), "{err}");
    world.step(&["release".into(), "home/hub-owners.db".into()]);
    let (code, _, err) = run(&world, RESTORE, &in_place);
    assert_eq!(code, 0, "{err}");
}
