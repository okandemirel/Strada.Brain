//! `memory/unified/agentdb-maintenance-exclusion.test.ts`.
//!
//! The Strada home is read from the process's environment, so each case runs in a process of
//! its own started with `STRADA_HOME` set.

#![allow(clippy::unwrap_used)]

mod agentdb_memory_common;

use std::path::Path;

use agentdb_memory_common::*;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_sqlite::{
    Db, acquire_maintenance_exclusion, exec, open_database, open_existing_database, pragma,
};

const CHILD: &str = "SB_MEMORY_EXCLUSION_HOME";

/// Runs `body(dir, home)` in a child of this test binary whose Strada home is `home`.
fn in_a_home_of_its_own(name: &str, body: impl FnOnce(&TempDir, &str)) {
    if let Ok(home) = std::env::var(CHILD) {
        let dir = TempDir::new();
        body(&dir, &home);
        return;
    }
    let dir = TempDir::new();
    let home = dir.join("strada-home");
    std::fs::create_dir_all(&home).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, &home)
        .env("STRADA_HOME", &home)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn memory_at(db_path: &str) -> AgentDbMemory {
    let mut config = config(db_path, 8.0, [5.0, 5.0, 5.0], false, 60_000.0);
    config.cache_size = 10.0;
    AgentDbMemory::new(config, Db::spawn().unwrap())
}

#[test]
fn does_not_open_memory_db_while_a_restore_holds_the_exclusion() {
    in_a_home_of_its_own(
        "does_not_open_memory_db_while_a_restore_holds_the_exclusion",
        |dir, home| {
            let db_path = dir.join("agentdb");
            let mut held = acquire_maintenance_exclusion(home, "restore").unwrap();
            run(async move {
                let memory = memory_at(&db_path);
                assert!(memory.initialize().await.is_err());
                assert!(!Path::new(&db_path).join("memory.db").exists());
                memory.shutdown().await.unwrap();
            });
            held.release().unwrap();
        },
    );
}

/// `attachedDatabaseUser(file)`: an exclusive lock needs every other connection gone.
fn locked_by_another(file: &str) -> bool {
    let connection = open_existing_database(file, false).unwrap();
    pragma(&connection, "locking_mode = EXCLUSIVE")
        .map(drop)
        .and_then(|()| exec(&connection, "BEGIN EXCLUSIVE"))
        .and_then(|()| exec(&connection, "COMMIT"))
        .is_err()
}

#[test]
fn closes_the_file_handle_before_falling_back_to_an_in_memory_database() {
    in_a_home_of_its_own(
        "closes_the_file_handle_before_falling_back_to_an_in_memory_database",
        |dir, _home| {
            let db_path = dir.join("agentdb");
            std::fs::create_dir_all(&db_path).unwrap();
            let file = dir.join("agentdb/memory.db");
            // A schema step that fails after the open: no index on a view.
            let seed = open_database(&file).unwrap();
            exec(&seed, "CREATE VIEW memories AS SELECT 1 AS id").unwrap();
            drop(seed);

            run(async move {
                let memory = memory_at(&db_path);
                let _ = memory.initialize().await;
                assert!(!locked_by_another(&file));
                memory.shutdown().await.unwrap();
            });
        },
    );
}
