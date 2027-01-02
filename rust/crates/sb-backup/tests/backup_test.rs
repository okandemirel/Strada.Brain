//! Counterparts of the cases of `src/core/database-backup.test.ts` whose subject is the
//! inventory or a backup.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "common/install.rs"]
mod install;

use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use install::*;
use sb_backup::Stream;
use sb_backup::inventory::{
    MEMORY_DATABASE_FILES, PROJECT_DATA_DIR, PROJECT_DATABASE_FILES, PROJECT_ROOT_NAME,
    RuntimeDatabaseOptions, STRADA_HOME_DATABASE_FILES, inventory_runtime_databases,
    runtime_database_roots,
};
use sb_backup::manifest::BACKUP_MANIFEST_FILE;
use sb_backup::restore::RestoreOptions;
use sb_backup::run::{BackupOptions, backup_runtime_data, parse_backup_args, run_backup_cli};
use sb_backup::sqlite_copy::backup_sqlite_database;
use sb_values::spool::{PENDING_ATTACHMENT_DIR, RETAINED_ATTACHMENT_DIR};

fn basenames(files: &[String]) -> Vec<String> {
    let name = |f: &String| sb_js::path::basename(f).to_owned();
    files.iter().map(name).collect()
}

fn args(given: &[&str]) -> Vec<String> {
    given.iter().map(|a| (*a).to_owned()).collect()
}

/// The exit code and what stdout got.
fn cli(install: &Install, argv: &[&str]) -> (i32, String) {
    let mut out = String::new();
    let code = run_backup_cli(&install.db, &args(argv), &mut |stream, text: &str| {
        if stream == Stream::Out {
            out.push_str(text);
        }
    });
    (code, out)
}

/// The `TypeScript` source of the repository this crate stands in.
fn original(relative: &str) -> String {
    let file = format!("{}/../../../src/{relative}", env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(file).unwrap()
}

#[test]
fn covers_every_database_the_runtime_keeps_not_just_learning_db() {
    let t = Install::new();
    for name in [
        "learning.db",
        "campaigns.db",
        "goals.db",
        "memory.db",
        "tasks.db",
    ] {
        seed(&t.mem(name), 1);
    }
    let listed = basenames(&list(&t.memory));
    for name in [
        "learning.db",
        "campaigns.db",
        "goals.db",
        "memory.db",
        "tasks.db",
    ] {
        assert!(listed.iter().any(|l| l == name), "{name}");
    }
    assert_eq!(listed.len(), 5);
}

#[test]
fn includes_a_database_the_table_has_not_caught_up_with_yet() {
    let t = Install::new();
    seed(&t.mem("learning.db"), 1);
    seed(&t.mem("invented-tomorrow.db"), 1);
    assert!(!runtime_database_files().contains(&"invented-tomorrow.db"));
    assert!(basenames(&list(&t.memory)).contains(&"invented-tomorrow.db".to_owned()));
}

#[test]
fn never_lists_wal_shm_sidecars_or_a_missing_file() {
    let t = Install::new();
    let open = seed_open(&t.mem("learning.db"), 5);
    fs::write(t.mem("notes.txt"), "not a database").unwrap();
    let listed = basenames(&list(&t.memory));
    drop(open);
    assert_eq!(listed, ["learning.db"]);
}

#[test]
fn returns_nothing_for_a_memory_root_that_does_not_exist_yet() {
    let t = Install::new();
    assert!(list(&t.at("nope")).is_empty());
}

#[test]
fn restores_cleanly_from_a_backup_taken_while_a_write_was_in_flight() {
    let t = Install::new();
    let file = t.mem("learning.db");
    let db = seed_open(&file, 200);

    // Keeps committing on a second connection for as long as the backup runs.
    let writing = AtomicBool::new(true);
    let written = AtomicUsize::new(0);
    let dest = t.dst("learning_restored.db");
    let bytes = std::thread::scope(|scope| {
        scope.spawn(|| {
            let writer = seed_open(&file, 0);
            while writing.load(Ordering::SeqCst) {
                let n = written.load(Ordering::SeqCst);
                insert(&writer, &format!("concurrent-{n}"));
                written.fetch_add(1, Ordering::SeqCst);
                std::thread::yield_now();
            }
        });
        while written.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
        let bytes = backup_sqlite_database(&t.db, &file, &dest);
        writing.store(false, Ordering::SeqCst);
        bytes.unwrap()
    });
    let written = written.load(Ordering::SeqCst);

    // The produced file stands alone, checked before anything opens it.
    assert!(!exists(&format!("{dest}-wal")));
    assert!(!exists(&format!("{dest}-shm")));
    let restore_target = t.at("restored/learning.db");
    make_dirs(&t.at("restored"));
    fs::copy(&dest, &restore_target).unwrap();

    assert!(bytes > 0);
    let restored = count_rows(&dest);
    assert!(restored >= 200);
    assert!(restored <= 200 + written);
    // The source is untouched.
    assert_eq!(count_rows(&file), 200 + written);
    assert_eq!(count_rows(&restore_target), restored);
    insert(&db, "after");
}

#[test]
fn cp_of_a_live_wal_database_loses_committed_rows_the_reason_backup_exists() {
    let t = Install::new();
    let file = t.mem("cp-control.db");
    let db = seed_open(&file, 10);
    // These live in the -wal file only.
    for i in 0..2000 {
        insert(&db, &format!("wal-only-{i}"));
    }
    make_dirs(&t.dest);
    let cp_copy = t.dst("cp-copy.db");
    fs::copy(&file, &cp_copy).unwrap();
    let api_copy = t.dst("api-copy.db");
    backup_sqlite_database(&t.db, &file, &api_copy).unwrap();

    let committed = count_rows(&file);
    drop(db);

    assert_eq!(count_rows(&api_copy), committed);
    assert!(count_rows(&cp_copy) < committed);
}

#[test]
fn refuses_a_source_that_is_not_there() {
    let t = Install::new();
    assert!(backup_sqlite_database(&t.db, &t.mem("absent.db"), &t.dst("x.db")).is_err());
}

#[test]
fn backs_up_every_database_with_the_timestamp_in_the_name_filed_under_its_root() {
    let t = Install::new();
    for name in ["learning.db", "campaigns.db", "daemon.db"] {
        seed(&t.mem(name), 3);
    }
    let mut options = t.options();
    options.timestamp = Some("20260917_010203".to_owned());
    let run = t.backup_with(&options);

    let mut filed: Vec<&str> = run
        .manifest
        .databases
        .iter()
        .map(|d| d.backup.as_str())
        .collect();
    filed.sort_unstable();
    assert_eq!(
        filed,
        [
            join(&["memory/campaigns_20260917_010203.db"]),
            join(&["memory/daemon_20260917_010203.db"]),
            join(&["memory/learning_20260917_010203.db"]),
        ]
    );
    for entry in &run.manifest.databases {
        assert_eq!(count_rows(&t.dst(&entry.backup)), 3);
        assert!(run.files.contains(&t.dst(&entry.backup)));
        assert_eq!(entry.root, "memory");
        // Where a restore puts it back.
        let restore_path = join(&[run.manifest.root(&entry.root).unwrap(), &entry.relative]);
        assert_eq!(restore_path, t.mem(&entry.relative));
    }
}

#[test]
fn backs_up_the_strada_home_databases_not_only_the_memory_root() {
    let t = Install::new();
    seed(&t.mem("memory.db"), 3);
    seed(&t.home("hub-owners.db"), 1);
    seed(&t.home("trusted-skills.db"), 1);
    let run = t.backup();
    let sources: Vec<String> = run
        .manifest
        .databases
        .iter()
        .map(|d| d.source.clone())
        .collect();
    let mut found = basenames(&sources);
    found.sort_unstable();
    assert_eq!(found, ["hub-owners.db", "memory.db", "trusted-skills.db"]);
}

#[test]
fn no_longer_claims_hub_owners_db_lives_under_the_memory_root() {
    assert!(!MEMORY_DATABASE_FILES.contains(&"hub-owners.db"));
    assert!(STRADA_HOME_DATABASE_FILES.contains(&"hub-owners.db"));
    assert!(STRADA_HOME_DATABASE_FILES.contains(&"trusted-skills.db"));
    assert!(runtime_database_files().contains(&"hub-owners.db"));
    assert!(runtime_database_files().contains(&"memory.db"));
}

#[test]
fn keeps_each_databases_root_so_two_roots_cannot_collide_or_overwrite() {
    let t = Install::new();
    seed(&t.mem("identity.db"), 1);
    seed(&t.home("identity.db"), 2);
    let inventory = inventory_runtime_databases(&t.roots()).unwrap();
    let identities: Vec<_> = inventory
        .iter()
        .filter(|f| f.relative == "identity.db")
        .collect();
    assert_eq!(identities.len(), 2);
    let mut roots: Vec<&str> = identities.iter().map(|f| f.root).collect();
    roots.sort_unstable();
    assert_eq!(roots, ["memory", "strada-home"]);
    for entry in identities {
        assert_eq!(entry.source, join(&[&entry.root_path, &entry.relative]));
    }
}

#[test]
fn lists_one_root_once_when_the_memory_root_is_the_strada_home() {
    let t = Install::new();
    seed(&t.home("memory.db"), 1);
    let options = RuntimeDatabaseOptions {
        memory_root: t.home.clone(),
        ..t.roots()
    };
    let roots = runtime_database_roots(&options).unwrap();
    let paths: Vec<&str> = roots.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, [t.home.as_str()]);
    let inventory = inventory_runtime_databases(&options).unwrap();
    let sources: Vec<&str> = inventory.iter().map(|f| f.source.as_str()).collect();
    assert_eq!(sources, [t.home("memory.db")]);
}

#[test]
fn discovers_a_strada_home_database_the_table_has_not_caught_up_with_yet() {
    let t = Install::new();
    seed(&t.home("invented-tomorrow.db"), 1);
    let inventory = inventory_runtime_databases(&t.roots()).unwrap();
    assert!(
        inventory
            .iter()
            .any(|f| f.relative == "invented-tomorrow.db")
    );
}

#[test]
fn survives_a_strada_home_that_does_not_exist_yet() {
    let t = Install::new();
    seed(&t.mem("memory.db"), 1);
    let inventory = inventory_runtime_databases(&RuntimeDatabaseOptions {
        strada_home: Some(t.at("absent")),
        user_home: Some(t.at("absent-home")),
        ..t.roots()
    })
    .unwrap();
    let relatives: Vec<&str> = inventory.iter().map(|f| f.relative.as_str()).collect();
    assert_eq!(relatives, ["memory.db"]);
}

const AGENT: &str = "21f1ad50-f7a4-4bcc-a027-7106a44d7bc5";

/// `AgentDB`'s store, one agent's memory and a top-level database.
fn seed_agent_memory(t: &Install) -> (String, String) {
    let agent_db = t.mem("agentdb/memory.db");
    let agent_memory = t.mem(&format!("agents/{AGENT}/memory.db"));
    for file in [&agent_db, &agent_memory] {
        let dir = sb_js::path::dirname(file);
        make_dirs(&join(&[&dir, "hnsw"]));
        fs::write(join(&[&dir, "hnsw", "hnsw.index"]), "cache").unwrap();
    }
    seed(&agent_db, 6);
    seed(&agent_memory, 4);
    seed(&t.mem("campaigns.db"), 2);
    (agent_db, agent_memory)
}

#[test]
fn backs_up_the_agentdb_store_and_every_agents_memory_not_only_top_level_files() {
    let t = Install::new();
    seed_agent_memory(&t);
    t.backup();
    assert_eq!(
        t.relatives(),
        [
            join(&["agentdb/memory.db"]),
            join(&["agents", AGENT, "memory.db"]),
            "campaigns.db".to_owned(),
        ]
    );
    for entry in t.manifest().databases {
        assert_eq!(entry.source, t.mem(&entry.relative));
    }
    assert_eq!(count_rows(&t.dst("memory/agentdb/memory_ts.db")), 6);
    let agent = t.dst(&format!("memory/agents/{AGENT}/memory_ts.db"));
    assert_eq!(count_rows(&agent), 4);
}

#[test]
fn restores_both_to_where_agentdb_opens_them() {
    let t = Install::new();
    let (agent_db, agent_memory) = seed_agent_memory(&t);
    t.backup();
    remove_dir(&t.mem("agentdb"));
    remove_dir(&t.mem("agents"));

    t.restore().unwrap();
    assert_eq!(count_rows(&agent_db), 6);
    assert_eq!(count_rows(&agent_memory), 4);
}

#[test]
fn parses_its_arguments_in_both_forms() {
    let parsed = |given: &[&str]| -> BackupOptions { parse_backup_args(&args(given)).unwrap() };
    let fields = |o: BackupOptions| {
        (
            o.roots.memory_root,
            o.dest_dir,
            o.timestamp,
            o.roots.strada_home,
            o.roots.user_home,
            o.roots.project_root,
            o.allow_missing_blobs,
        )
    };
    let expected = |timestamp: Option<&str>, home: Option<&str>, user: Option<&str>| {
        (
            "/m".to_owned(),
            "/b".to_owned(),
            timestamp.map(str::to_owned),
            home.map(str::to_owned),
            user.map(str::to_owned),
            None,
            false,
        )
    };
    assert_eq!(
        fields(parsed(&["--source", "/m", "--dest", "/b"])),
        expected(None, None, None)
    );
    assert_eq!(
        fields(parsed(&["--source=/m", "--dest=/b", "--timestamp=t1"])),
        expected(Some("t1"), None, None)
    );
    let homes = [
        "--source",
        "/m",
        "--dest",
        "/b",
        "--strada-home",
        "/h",
        "--user-home",
        "/u",
    ];
    assert_eq!(
        fields(parsed(&homes)),
        expected(None, Some("/h"), Some("/u"))
    );
    let refused = |given: &[&str]| parse_backup_args(&args(given)).unwrap_err().to_string();
    assert_match(&refused(&["--source", "/m"]), "usage");
    assert_match(&refused(&["--source"]), "Missing value");
}

#[test]
fn exits_0_and_names_the_files_it_wrote_the_manifest_included() {
    let t = Install::new();
    seed(&t.mem("learning.db"), 2);
    seed(&t.home("hub-owners.db"), 1);
    let (code, out) = cli(
        &t,
        &[
            "--source",
            &t.memory,
            "--dest",
            &t.dest,
            "--timestamp",
            "ts",
            "--strada-home",
            &t.home,
            "--user-home",
            &t.root,
        ],
    );
    assert_eq!(code, 0);
    assert!(out.contains(&t.dst("memory/learning_ts.db")));
    assert!(out.contains(&t.dst("strada-home/hub-owners_ts.db")));
    assert!(out.contains(&t.dst(BACKUP_MANIFEST_FILE)));
}

#[test]
fn exits_non_zero_when_the_arguments_are_wrong() {
    let t = Install::new();
    assert_eq!(cli(&t, &["--dest", &t.dest]).0, 2);
}

#[test]
fn prints_the_manifest_as_its_receipt_even_when_it_found_nothing() {
    let t = Install::new();
    let (code, out) = cli(
        &t,
        &[
            "--source",
            &t.memory,
            "--dest",
            &t.dest,
            "--strada-home",
            &t.home,
            "--user-home",
            &t.root,
        ],
    );
    assert_eq!(code, 0);
    let lines: Vec<&str> = out.split('\n').filter(|l| !l.is_empty()).collect();
    assert_eq!(lines, [t.dst(BACKUP_MANIFEST_FILE)]);
    assert!(t.manifest().databases.is_empty());
}

fn seed_project(t: &Install, rows: usize) -> String {
    let project = t.at("project");
    make_dirs(&join(&[&project, PROJECT_DATA_DIR]));
    seed(
        &join(&[&project, PROJECT_DATA_DIR, "delivery-packages.db"]),
        rows,
    );
    project
}

#[test]
fn inventories_projectroot_strada_and_only_when_a_project_root_is_given() {
    let t = Install::new();
    let project = seed_project(&t, 2);
    let with = RuntimeDatabaseOptions {
        project_root: Some(project.clone()),
        ..t.roots()
    };
    let inventory = inventory_runtime_databases(&with).unwrap();
    let entry = inventory
        .iter()
        .find(|f| f.relative == "delivery-packages.db")
        .unwrap();
    assert_eq!(entry.root, PROJECT_ROOT_NAME);
    assert_eq!(entry.root_path, join(&[&project, PROJECT_DATA_DIR]));
    let without = inventory_runtime_databases(&t.roots()).unwrap();
    assert!(!without.iter().any(|f| f.relative == "delivery-packages.db"));
}

#[test]
fn keeps_the_projects_known_names_when_its_strada_is_the_strada_home() {
    let t = Install::new();
    let roots = runtime_database_roots(&RuntimeDatabaseOptions {
        project_root: Some(t.root.clone()),
        ..t.roots()
    })
    .unwrap();
    let paths: Vec<&str> = roots.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, [t.memory.as_str(), t.home.as_str()]);
    let home = roots.iter().find(|r| r.path == t.home).unwrap();
    for name in ["hub-owners.db", "trusted-skills.db", "delivery-packages.db"] {
        assert!(home.known.contains(&name), "{name}");
    }
}

#[test]
fn backs_the_projects_databases_up_under_their_own_root() {
    let t = Install::new();
    let project = seed_project(&t, 2);
    let mut options = t.options();
    options.roots.project_root = Some(project.clone());
    let run = t.backup_with(&options);
    let filed: Vec<&str> = run
        .manifest
        .databases
        .iter()
        .map(|d| d.backup.as_str())
        .collect();
    assert!(filed.contains(&join(&[PROJECT_ROOT_NAME, "delivery-packages_ts.db"]).as_str()));
    assert_eq!(
        run.manifest.root(PROJECT_ROOT_NAME),
        Some(join(&[&project, PROJECT_DATA_DIR]).as_str())
    );
}

#[test]
fn records_every_retained_blob_in_the_manifest_with_its_digest() {
    let t = Install::new();
    let payload = vec![0x7a; 4096];
    let spool = register_retained(&t.memory, "token-1", &payload);
    let digest = sb_backup::fs_safety::file_sha256(&spool).unwrap();
    let run = t.backup();

    let relative = sb_backup::fs_safety::relative(&t.memory, &spool);
    let relatives: Vec<&str> = run
        .manifest
        .blobs
        .iter()
        .flatten()
        .map(|b| b.relative.as_str())
        .collect();
    assert_eq!(relatives, [relative]);
    let blob = t.manifest().blobs.unwrap().remove(0);
    assert_eq!(blob.root, "memory");
    assert_eq!(blob.bytes, payload.len() as f64);
    assert_eq!(blob.sha256, Some(digest));
    // Node reports every writable file on Windows as 0666.
    let kept = if cfg!(windows) { 0o666 } else { 0o600 };
    assert_eq!(mode(&t.dst(&blob.backup)), kept);
}

#[test]
fn recovers_a_delivery_package_revision_and_an_attachments_bytes_on_a_fresh_root() {
    let t = Install::new();
    let project = t.at("project");
    let packages = join(&[&project, PROJECT_DATA_DIR, "delivery-packages.db"]);
    sql(
        &packages,
        &[
            "CREATE TABLE packages (campaign TEXT, revision INTEGER, sha256 TEXT)",
            "INSERT INTO packages VALUES ('campaign_11', 1, 'feed')",
        ],
    );
    let payload = vec![0x2b; 9000];
    let spool = register_retained(&t.memory, "token-1", &payload);
    let mut options = t.options();
    options.roots.project_root = Some(project.clone());
    t.backup_with(&options);

    // A clean machine: the installation the backup came from is gone.
    remove_dir(&t.memory);
    remove_dir(&project);

    let fresh_memory = t.at("fresh/.strada-memory");
    let fresh_project = t.at(&format!("fresh/project/{PROJECT_DATA_DIR}"));
    let restored = t.restore_into(&[
        ("memory", &fresh_memory),
        (PROJECT_ROOT_NAME, &fresh_project),
    ]);
    let destinations: Vec<&str> = restored
        .blobs
        .iter()
        .map(|b| b.destination.as_str())
        .collect();
    let same_place = join(&[
        &fresh_memory,
        &sb_backup::fs_safety::relative(&t.memory, &spool),
    ]);
    assert_eq!(destinations, [same_place]);

    let restored_packages = join(&[&fresh_project, "delivery-packages.db"]);
    let found = rows(
        &restored_packages,
        "SELECT revision, sha256 FROM packages WHERE campaign = 'campaign_11'",
    );
    assert_eq!(found[0][0].as_number(), Some(1.0));
    assert_eq!(found[0][1].as_str().unwrap().to_string_lossy(), "feed");

    // The row names the new spool, and the bytes are served from it.
    let fresh_db = join(&[&fresh_memory, "web-attachments.db"]);
    let (rebased, served) = serve(&fresh_db, "token-1").unwrap();
    assert!(rebased.starts_with(&format!(
        "{}{}",
        join(&[&fresh_memory, RETAINED_ATTACHMENT_DIR]),
        std::path::MAIN_SEPARATOR
    )));
    assert_ne!(rebased, spool);
    assert!(!exists(&spool));
    assert_eq!(served, payload);
}

#[cfg(unix)] // the assertions are Unix mode bits
#[test]
fn restores_the_spool_as_0700_directories_of_0600_files() {
    let t = Install::new();
    let spool = register_retained(&t.memory, "token-1", &[0x31; 4096]);
    t.backup();
    let fresh = t.at("fresh/.strada-memory");
    t.restore_into(&[("memory", &fresh)]);

    let restored = join(&[&fresh, &sb_backup::fs_safety::relative(&t.memory, &spool)]);
    assert_eq!(mode(&restored), 0o600);
    assert_eq!(mode(&sb_js::path::dirname(&restored)), 0o700);
    assert_eq!(mode(&join(&[&fresh, RETAINED_ATTACHMENT_DIR])), 0o700);
}

#[test]
fn leaves_the_staging_directory_out_nothing_names_those_bytes_yet() {
    let t = Install::new();
    let spool = register_retained(&t.memory, "token-1", &[0x44; 2048]);
    let pending = join(&[&sb_js::path::dirname(&spool), PENDING_ATTACHMENT_DIR]);
    private_dirs(&pending);
    fs::write(join(&[&pending, "half-written-token"]), [0x45; 16]).unwrap();

    let run = t.backup();
    let relatives: Vec<&str> = run
        .manifest
        .blobs
        .iter()
        .flatten()
        .map(|b| b.relative.as_str())
        .collect();
    assert_eq!(
        relatives,
        [sb_backup::fs_safety::relative(&t.memory, &spool)]
    );
}

#[test]
fn refuses_a_restore_whose_blob_bytes_are_not_the_ones_recorded_keeping_the_live_spool() {
    let t = Install::new();
    let payload = vec![0x5f; 4096];
    let spool = register_retained(&t.memory, "token-1", &payload);
    t.backup();
    let blob = t.manifest().blobs.unwrap().remove(0);
    fs::write(t.dst(&blob.backup), vec![0x60; payload.len()]).unwrap();

    assert_match(
        &t.refusal(),
        "hashes [0-9a-f]{64} where the manifest recorded",
    );
    assert_eq!(fs::read(&spool).unwrap(), payload);
    let (_, served) = serve(&t.mem("web-attachments.db"), "token-1").unwrap();
    assert_eq!(served, payload);
}

#[test]
fn backs_up_the_path_campaignmanager_opens_not_a_path_retyped_here() {
    let manager = original("campaign/campaign-manager.ts");
    let file = PROJECT_DATABASE_FILES[0];
    assert!(manager.contains(&format!(
        "join(this.projectRoot, \"{PROJECT_DATA_DIR}\", \"{file}\")"
    )));
}

#[test]
fn backs_up_the_directory_the_store_calls_the_one_to_back_up() {
    let store = original("channels/web/web-attachment-store.ts");
    assert!(store.contains(&format!(
        "RETAINED_ATTACHMENT_DIR = \"{RETAINED_ATTACHMENT_DIR}\""
    )));
    // `attachmentSpoolRoot` is that directory beside the database.
    assert!(store.contains("join(dirname(dbPath), RETAINED_ATTACHMENT_DIR)"));
}

#[test]
fn parses_project_root() {
    let parsed = parse_backup_args(&args(&[
        "--source",
        "/m",
        "--dest",
        "/b",
        "--project-root",
        "/p",
    ]))
    .unwrap();
    assert_eq!(parsed.roots.memory_root, "/m");
    assert_eq!(parsed.dest_dir, "/b");
    assert_eq!(parsed.roots.project_root.as_deref(), Some("/p"));
    assert_eq!(parsed.timestamp, None);
    assert_eq!(parsed.roots.strada_home, None);
    assert_eq!(parsed.roots.user_home, None);
    assert!(!parsed.allow_missing_blobs);
}

#[test]
fn prints_the_blob_files_it_wrote_so_the_caller_checksums_them_too() {
    let t = Install::new();
    let spool = register_retained(&t.memory, "token-1", &[0x11; 2048]);
    let project = seed_project(&t, 1);
    let (code, out) = cli(
        &t,
        &[
            "--source",
            &t.memory,
            "--dest",
            &t.dest,
            "--timestamp",
            "ts",
            "--strada-home",
            &t.home,
            "--user-home",
            &t.root,
            "--project-root",
            &project,
        ],
    );
    assert_eq!(code, 0);
    assert!(out.contains(&t.dst(&format!("{PROJECT_ROOT_NAME}/delivery-packages_ts.db"))));
    let relative = sb_backup::fs_safety::relative(&t.memory, &spool);
    assert!(out.contains(&t.dst(&format!("memory/{relative}"))));
}

/// The window `register()` leaves open: the row committed, the bytes still staged.
fn rewind_to_pre_rename(row_path: &str, token: &str) -> String {
    let dir = sb_js::path::dirname(row_path);
    let staged = join(&[&dir, PENDING_ATTACHMENT_DIR, token]);
    private_dirs(&sb_js::path::dirname(&staged));
    fs::rename(row_path, &staged).unwrap();
    assert!(!exists(row_path));
    staged
}

#[test]
fn captures_the_bytes_a_committed_row_promises_staged_or_not() {
    let t = Install::new();
    let payload = vec![0x5b; 4096];
    let row_path = register_retained(&t.memory, "token-1", &payload);
    let staged = rewind_to_pre_rename(&row_path, "token-1");
    assert!(exists(&staged));
    t.backup();

    let fresh = t.at("restored/.strada-memory");
    let mut options: RestoreOptions<'_> = t.options_for_restore();
    options.roots = vec![("memory".to_owned(), fresh.clone())];
    t.restore_with(options).unwrap();
    let served = serve(&join(&[&fresh, "web-attachments.db"]), "token-1").unwrap();
    assert_eq!(served.1, payload);
}

#[test]
fn fails_instead_of_reporting_a_backup_whose_row_has_no_bytes_anywhere() {
    let t = Install::new();
    let row_path = register_retained(&t.memory, "token-nowhere", &[0x5c; 4096]);
    remove_file(&row_path);
    let refused = backup_runtime_data(&t.db, &t.options()).unwrap_err();
    assert_match(&refused.to_string(), "token-nowhere");
}

#[test]
fn records_the_gap_in_the_manifest_when_the_operator_backs_up_anyway() {
    let t = Install::new();
    let row_path = register_retained(&t.memory, "token-1", &[0x5d; 4096]);
    remove_file(&row_path);
    let mut options = t.options();
    options.allow_missing_blobs = true;
    let run = t.backup_with(&options);

    let text = |gap: &sb_js::json::Value, key: &str| {
        gap.get(key).unwrap().as_str().unwrap().to_string_lossy()
    };
    let tokens: Vec<String> = run
        .manifest
        .missing_blobs
        .iter()
        .flatten()
        .map(|m| text(m, "token"))
        .collect();
    assert_eq!(tokens, ["token-1"]);
    let gap = t.manifest().missing_blobs.unwrap().remove(0);
    assert_eq!(text(&gap, "source"), row_path);
}
