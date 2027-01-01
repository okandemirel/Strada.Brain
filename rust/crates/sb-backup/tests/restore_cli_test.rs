//! Counterparts of the cases of `src/tests/unit/restore-script.test.ts`, the command line run
//! in this process with both its streams taken together.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

#[path = "common/install.rs"]
mod install;
#[cfg(windows)]
#[path = "common/systems_tar.rs"]
mod systems_tar;

use std::fs;
use std::process::Command;

use install::matches;
use install::*;
use sb_backup::fs_safety::file_sha256;
use sb_backup::restore::{
    ChecksumState, find_manifest_dir, parse_restore_args, run_restore_cli, verify_backup_checksums,
};

/// The exit code and both streams.
fn restore(t: &Install, argv: &[&str]) -> (i32, String) {
    let argv: Vec<String> = argv.iter().map(|a| (*a).to_owned()).collect();
    // Not in the child that is to find a stand-in first on its `PATH`.
    #[cfg(windows)]
    if std::env::var_os("SB_BACKUP_TAR_OF_PATH").is_none() {
        systems_tar::the_systems_tar_first();
    }
    let mut output = String::new();
    let code = run_restore_cli(&t.db, &argv, "the-port", &mut |_, text: &str| {
        output.push_str(text);
    });
    (code, output)
}

fn seed_rows(file: &str, given: &[(u32, &str)]) {
    let statements: Vec<String> = given
        .iter()
        .map(|(id, payload)| {
            format!("INSERT INTO rows_under_test (id, payload) VALUES ({id}, '{payload}')")
        })
        .collect();
    let mut all =
        vec!["CREATE TABLE IF NOT EXISTS rows_under_test (id INTEGER PRIMARY KEY, payload TEXT)"];
    all.extend(statements.iter().map(String::as_str));
    make_dirs(&sb_js::path::dirname(file));
    let connection = sb_sqlite::open_database(file).unwrap();
    for statement in all {
        sb_sqlite::exec(&connection, statement).unwrap();
    }
}

fn read(file: &str) -> Vec<(u32, String)> {
    rows(file, "SELECT id, payload FROM rows_under_test ORDER BY id")
        .iter()
        .map(|row| {
            let id = row[0].as_number().unwrap() as u32;
            (id, row[1].as_str().unwrap().to_string_lossy())
        })
        .collect()
}

fn delete_rows(file: &str) {
    let connection = sb_sqlite::open_database(file).unwrap();
    sb_sqlite::exec(&connection, "DELETE FROM rows_under_test").unwrap();
}

/// A temporary installation plus a backup of it.
struct Fixture {
    t: Install,
    memory: String,
    backup: String,
    memory_db: String,
    campaigns_db: String,
    /// The copies of the databases, in the manifest's order.
    produced: Vec<String>,
}

fn write_sidecar(file: &str) {
    let digest = file_sha256(file).unwrap();
    let name = sb_js::path::basename(file);
    fs::write(format!("{file}.sha256"), format!("{digest}  {name}\n")).unwrap();
}

/// With sidecars like `backup.sh` writes them: every copy and the manifest.
fn installation_with_backup(sidecars: bool) -> Fixture {
    let t = Install::new();
    let memory = t.at("memory");
    let home = t.at("strada-home");
    let backup = t.dest.clone();
    let memory_db = join(&[&memory, "memory.db"]);
    let campaigns_db = join(&[&memory, "campaigns.db"]);
    seed_rows(&memory_db, &[(1, "campaign state"), (2, "learned lesson")]);
    seed_rows(&campaigns_db, &[(1, "sprint ladder")]);
    seed_rows(&join(&[&home, "hub-owners.db"]), &[(1, "chat binding")]);

    let mut options = t.options();
    options.roots.memory_root = memory.clone();
    options.roots.strada_home = Some(home);
    options.roots.user_home = Some(t.at("fake-home"));
    options.timestamp = None;
    let run = t.backup_with(&options);
    let produced: Vec<String> = run
        .manifest
        .databases
        .iter()
        .map(|d| join(&[&backup, &d.backup]))
        .collect();
    if sidecars {
        for copy in &produced {
            write_sidecar(copy);
        }
        write_sidecar(&join(&[&backup, "databases.manifest.json"]));
    }
    Fixture {
        t,
        memory,
        backup,
        memory_db,
        campaigns_db,
        produced,
    }
}

/// `cp -R`, which Windows does not have of its own.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    if from.is_dir() {
        fs::create_dir(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let name = entry.unwrap().file_name();
            copy_tree(&from.join(&name), &to.join(&name));
        }
    } else {
        fs::copy(from, to).unwrap();
    }
}

/// The archive `backup.sh` produces: a `backup_<timestamp>/` directory inside it.
fn make_archive(f: &Fixture) -> String {
    let dir = f.t.at("archive-src/backup_20260918_000000");
    make_dirs(&sb_js::path::dirname(&dir));
    copy_tree(std::path::Path::new(&f.backup), std::path::Path::new(&dir));
    let archive = f.t.at("backup_20260918_000000.tar.gz");
    Command::new("tar")
        .args(["-czf", &archive, "-C", &sb_js::path::dirname(&dir)])
        .arg(sb_js::path::basename(&dir))
        .status()
        .unwrap();
    assert!(exists(&archive));
    archive
}

#[test]
fn restores_deleted_rows_and_a_deleted_database_file_and_verifies_the_checksums() {
    let f = installation_with_backup(true);
    let before = read(&f.memory_db);
    delete_rows(&f.memory_db);
    remove_file(&f.campaigns_db);
    assert!(read(&f.memory_db).is_empty());
    assert!(!exists(&f.campaigns_db));

    let (code, output) = restore(&f.t, &["--backup-dir", &f.backup]);

    assert!(output.contains("copies checksum-verified"), "{output}");
    assert_eq!(code, 0);
    assert_eq!(read(&f.memory_db), before);
    assert!(exists(&f.campaigns_db));
    assert_eq!(read(&f.campaigns_db), [(1, "sprint ladder".to_owned())]);
    assert!(!exists(&format!("{}-wal", f.memory_db)));
}

#[test]
fn refuses_a_tampered_copy_instead_of_overwriting_a_live_database() {
    let f = installation_with_backup(true);
    fs::write(&f.produced[0], "corrupted bytes").unwrap();
    let before = read(&f.memory_db);

    let (code, output) = restore(&f.t, &["--backup-dir", &f.backup]);

    assert_eq!(code, 1);
    assert!(output.contains("refusing to overwrite live databases"));
    assert!(output.contains("MISMATCH"));
    assert_eq!(read(&f.memory_db), before);
}

#[test]
fn reports_a_copy_with_no_sidecar_as_not_verified_rather_than_verified() {
    let f = installation_with_backup(false);
    let (code, output) = restore(&f.t, &["--backup-dir", &f.backup]);

    assert_eq!(code, 0, "{output}");
    assert!(output.contains("NOT VERIFIED (no .sha256 sidecar)"));
    assert!(output.contains("had no sidecar to verify against"));
    assert!(!matches(
        &output,
        r"\d+\/\d+ copies checksum-verified; 0 had no sidecar",
        "u"
    ));
}

#[test]
fn restores_into_redirected_roots_when_asked_leaving_the_recorded_paths_alone() {
    let f = installation_with_backup(true);
    let elsewhere = f.t.at("elsewhere");
    remove_file(&f.memory_db);

    let (code, output) = restore(
        &f.t,
        &["--backup-dir", &f.backup, "--memory-root", &elsewhere],
    );

    assert_eq!(code, 0, "{output}");
    assert!(output.contains(&elsewhere));
    let restored = join(&[&elsewhere, "memory.db"]);
    assert!(exists(&restored));
    assert_eq!(read(&restored).len(), 2);
    assert!(!exists(&f.memory_db));
}

#[test]
fn puts_back_the_link_a_database_is_read_through_after_both_roots_are_wiped_and_says_so() {
    let t = Install::new();
    let memory = t.at("memory");
    let home = t.at("strada-home");
    let real = join(&[&memory, "hub-owners.db"]);
    let linked = join(&[&home, "hub-owners.db"]);
    seed_rows(&real, &[(1, "chat binding")]);
    make_dirs(&home);
    link(&real, &linked);
    let mut options = t.options();
    options.roots.memory_root = memory.clone();
    options.roots.strada_home = Some(home.clone());
    options.roots.user_home = Some(t.at("fake-home"));
    options.timestamp = None;
    t.backup_with(&options);
    remove_dir(&memory);
    remove_dir(&home);

    let (code, output) = restore(&t, &["--backup-dir", &t.dest, "--skip-checksums"]);

    assert_eq!(code, 0, "{output}");
    assert!(output.contains(&format!("linked from {linked}")));
    assert!(output.contains(&format!("recreated link {linked} -> {real}")));
    assert!(is_link(&linked));
    assert_eq!(read(&linked), [(1, "chat binding".to_owned())]);
}

#[test]
fn dry_run_prints_the_plan_and_writes_nothing() {
    let f = installation_with_backup(true);
    remove_file(&f.campaigns_db);

    let (code, output) = restore(&f.t, &["--backup-dir", &f.backup, "--dry-run"]);

    assert_eq!(code, 0, "{output}");
    assert!(output.contains("nothing was written"));
    assert!(!exists(&f.campaigns_db));
}

#[test]
fn restores_from_the_tar_gz_archive_backup_sh_produces_manifest_one_level_down() {
    let f = installation_with_backup(true);
    let archive = make_archive(&f);
    delete_rows(&f.memory_db);

    let (code, output) = restore(&f.t, &["--archive", &archive]);

    assert_eq!(code, 0, "{output}");
    assert!(output.contains("extracted"));
    assert_eq!(read(&f.memory_db).len(), 2);
}

#[test]
fn exits_2_on_arguments_that_name_nothing_to_restore_from() {
    let t = Install::new();
    assert_eq!(restore(&t, &[]).0, 2);
    assert_eq!(restore(&t, &["--archive", "/nope/missing.tar.gz"]).0, 2);
    // A directory of this test's own: the shared temporary one may hold other backups.
    assert_eq!(restore(&t, &["--backup-dir", &t.home]).0, 2);
}

#[test]
fn parses_flags_refuses_both_sources_at_once_and_finds_the_manifest_either_way() {
    let args = |given: &[&str]| given.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let parsed = parse_restore_args(&args(&[
        "--backup-dir",
        "/tmp/b",
        "--memory-root",
        "/tmp/m",
        "--dry-run",
        "--skip-checksums",
    ]))
    .unwrap();
    assert_eq!(parsed.backup_dir.as_deref(), Some("/tmp/b"));
    assert!(parsed.roots.contains(&(
        "memory".to_owned(),
        // The flag is resolved: on Windows it lands on the current drive.
        sb_js::path::resolve(&["/tmp/m"], || {
            std::env::current_dir()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
    )));
    assert!(parsed.dry_run);
    assert!(parsed.skip_checksums);
    let refused = |given: &[&str]| parse_restore_args(&args(given)).unwrap_err().to_string();
    assert_match(
        &refused(&["--archive", "a", "--backup-dir", "b"]),
        "not both",
    );
    assert_match(&refused(&[]), "usage");

    let f = installation_with_backup(true);
    let found = |dir: &str| find_manifest_dir(dir).unwrap();
    assert_eq!(found(&f.backup), Some(f.backup.clone()));
    assert_eq!(
        found(&sb_js::path::dirname(&f.backup)),
        Some(f.backup.clone())
    );
    assert_eq!(found(&f.memory), None);
}

#[test]
fn refuses_a_manifest_whose_own_sidecar_disagrees_before_touching_a_database() {
    let f = installation_with_backup(true);
    let victim_root = f.t.at("somewhere-else");
    let victim = join(&[&victim_root, "memory.db"]);
    make_dirs(&victim_root);
    fs::write(
        &victim,
        "a file of the operator's that is not a backup destination\n",
    )
    .unwrap();
    let victim_bytes = fs::read(&victim).unwrap();
    let quoted = sb_js::json::stringify(&victim_root.as_str().into()).unwrap();
    f.t.tamper(|m| m.set("roots.memory", &quoted));
    let before = read(&f.memory_db);

    let (code, output) = restore(&f.t, &["--backup-dir", &f.backup]);

    assert_eq!(fs::read(&victim).unwrap(), victim_bytes);
    assert_eq!(read(&f.memory_db), before);
    assert_eq!(code, 1);
    assert!(output.contains("databases.manifest.json: MISMATCH"));
    assert!(output.contains("refusing to overwrite live databases"));
}

#[test]
fn refuses_an_archive_whose_own_sidecar_disagrees_before_unpacking_it() {
    let f = installation_with_backup(true);
    let archive = make_archive(&f);
    let name = sb_js::path::basename(&archive);
    let other = "0".repeat(64);
    fs::write(format!("{archive}.sha256"), format!("{other}  {name}\n")).unwrap();
    delete_rows(&f.memory_db);

    let (code, output) = restore(&f.t, &["--archive", &archive]);

    assert_eq!(code, 1);
    assert_match(&output, "refusing to restore");
    assert!(!output.contains("extracted"));
    assert!(read(&f.memory_db).is_empty());
}

#[test]
fn reports_an_archive_with_no_sidecar_as_not_verified_rather_than_verified() {
    let f = installation_with_backup(true);
    let archive = make_archive(&f);

    let (code, output) = restore(&f.t, &["--archive", &archive]);

    assert_eq!(code, 0, "{output}");
    assert!(output.contains("NOT VERIFIED (no .sha256 sidecar)"));
}

#[test]
fn refuses_while_a_database_still_has_a_user_attached_and_says_how_to_proceed() {
    let f = installation_with_backup(true);
    let live = sb_sqlite::open_database(&f.memory_db).unwrap();
    sb_sqlite::pragma(&live, "journal_mode = WAL").unwrap();
    sb_sqlite::exec(&live, "DELETE FROM rows_under_test").unwrap();
    sb_sqlite::exec(
        &live,
        "INSERT INTO rows_under_test (id, payload) VALUES (7, 'written while open')",
    )
    .unwrap();
    let written = [(7, "written while open".to_owned())];

    let (code, output) = restore(&f.t, &["--backup-dir", &f.backup]);
    assert_eq!(read(&f.memory_db), written);
    assert_eq!(code, 1);
    assert_match(&output, "still have a user attached");
    assert_match(&output, "strada kill");

    let (code, output) = restore(&f.t, &["--backup-dir", &f.backup, "--allow-attached-users"]);
    assert_match(&output, "--allow-attached-users");
    if cfg!(windows) {
        // Windows renames no file that a connection holds open: the swap is refused and undone.
        assert_eq!(code, 1, "{output}");
        assert_match(&output, "EBUSY");
        assert_match(&output, "rolled back");
    } else {
        assert_eq!(code, 0, "{output}");
        assert_eq!(read(&f.memory_db).len(), 2);
    }
    drop(live);
}

#[test]
fn redirects_the_project_root_so_a_project_database_lands_on_this_machine() {
    let t = Install::new();
    let memory = t.at("memory");
    let project = t.at("original-project");
    let packages = join(&[&project, ".strada", "delivery-packages.db"]);
    seed_rows(&join(&[&memory, "memory.db"]), &[(1, "campaign state")]);
    seed_rows(&packages, &[(1, "delivery revision")]);
    let mut options = t.options();
    options.roots.memory_root = memory;
    options.roots.strada_home = Some(t.at("strada-home"));
    options.roots.user_home = Some(t.at("fake-home"));
    options.roots.project_root = Some(project.clone());
    options.timestamp = None;
    let run = t.backup_with(&options);
    for file in &run.files {
        write_sidecar(file);
    }
    write_sidecar(&t.dst("databases.manifest.json"));
    remove_dir(&project);
    let new_project = t.at("this-machine-project");
    let new_memory = t.at("this-machine-memory");

    let (code, output) = restore(
        &t,
        &[
            "--backup-dir",
            &t.dest,
            "--memory-root",
            &new_memory,
            "--project-root",
            &new_project,
        ],
    );

    assert_eq!(code, 0, "{output}");
    assert!(output.contains(&new_project));
    let restored = join(&[&new_project, ".strada", "delivery-packages.db"]);
    assert!(exists(&restored));
    assert_eq!(read(&restored), [(1, "delivery revision".to_owned())]);
    assert!(!exists(&packages));
}

#[test]
fn classifies_each_copy_as_verified_mismatch_no_sidecar() {
    let f = installation_with_backup(true);
    let manifest = f.t.manifest();
    remove_file(&format!("{}.sha256", f.produced[1]));
    fs::write(&f.produced[0], "corrupted").unwrap();
    let rows = verify_backup_checksums(&f.backup, &manifest).unwrap();

    let state = |member: &str| {
        let row = rows.iter().find(|r| r.backup == member);
        row.map(|r| r.state.clone())
    };
    assert!(matches!(
        state(&manifest.databases[0].backup),
        Some(ChecksumState::Mismatch { .. })
    ));
    assert_eq!(
        state(&manifest.databases[1].backup),
        Some(ChecksumState::NoSidecar)
    );
    let verified = rows.iter().filter(|r| r.state == ChecksumState::Verified);
    assert_eq!(verified.count(), rows.len() - 2);
}

/// Runs itself again, because the environment is the process's.
#[test]
fn unpacks_where_node_keeps_temporary_files() {
    const NAME: &str = "unpacks_where_node_keeps_temporary_files";
    if std::env::var_os("SB_BACKUP_CHILD").is_some() {
        let t = Install::new();
        let archive = join(&[&t.dest, "any.tar.gz"]);
        make_dirs(&t.dest);
        fs::write(&archive, "").unwrap();
        let (code, output) = restore(&t, &["--archive", &archive]);
        println!("{code} {output}");
        return;
    }
    // As the original's message has it: the name before the random part is drawn.
    #[cfg(not(windows))]
    for name in ["TMP", "TEMP"] {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env("SB_BACKUP_CHILD", "1")
            .env_remove("TMPDIR")
            .env_remove("TMP")
            .env(name, "/proc/no-such")
            .output()
            .unwrap();
        let output = String::from_utf8(child.stdout).unwrap();
        let failure =
            "ENOENT: no such file or directory, mkdtemp '/proc/no-such/strada-restore-XXXXXX'";
        assert!(output.contains(failure), "{output}");
    }
    // Windows reads TEMP before TMP. The child's own fixture follows TMP, so the folder that
    // cannot be made (one below a file) is named in TEMP, and TMP alone by where it unpacks.
    #[cfg(windows)]
    {
        let dir = sb_replay::TempDir::new().unwrap();
        let held = dir.path().to_owned();
        fs::write(join(&[&held, "file"]), "").unwrap();
        let bad = join(&[&held, "file", "no-such"]);
        let child = |temp: &str, tmp: &str| {
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture"])
                .env("SB_BACKUP_CHILD", "1")
                .env("TEMP", temp)
                .env("TMP", tmp)
                .output()
                .unwrap();
            String::from_utf8(child.stdout).unwrap()
        };
        let output = child(&bad, &held);
        let prefix = join(&[&bad, "strada-restore-"]);
        let failure = format!("ENOENT: no such file or directory, mkdtemp '{prefix}XXXXXX'");
        assert!(output.contains(&failure), "{output}");
        let output = child("", &held);
        let unpacked = format!("to {}", join(&[&held, "strada-restore-"]));
        assert!(output.contains(&unpacked), "{output}");
    }
}

/// Windows has a `tar` of its own, which `CreateProcess` would take before that of the `PATH`;
/// Node takes the one of the `PATH`. Runs itself again, because the environment is the process's.
#[cfg(windows)]
#[test]
fn unpacks_with_the_tar_of_the_path() {
    const NAME: &str = "unpacks_with_the_tar_of_the_path";
    if std::env::var_os("SB_BACKUP_CHILD").is_some() {
        let t = Install::new();
        let archive = join(&[&t.dest, "any.tar.gz"]);
        make_dirs(&t.dest);
        fs::write(&archive, "no archive").unwrap();
        let (code, output) = restore(&t, &["--archive", &archive]);
        println!("{code} {output}");
        return;
    }
    let dir = sb_replay::TempDir::new().unwrap();
    let system = std::env::var("SystemRoot").unwrap();
    // A program that takes any words and leaves with 0.
    let program = format!("{system}\\System32\\cmd.exe");
    fs::copy(program, dir.join("tar.exe")).unwrap();
    let path = format!("{};{}", dir.path(), std::env::var("PATH").unwrap());
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"])
        .env("SB_BACKUP_CHILD", "1")
        .env("SB_BACKUP_TAR_OF_PATH", "1")
        .env("PATH", path)
        .output()
        .unwrap();
    let output = String::from_utf8(child.stdout).unwrap();
    assert!(output.contains("restore: extracted "), "{output}");
}

/// Node asks Windows for `toNamespacedPath(p)`, in which `a.` is a file beside `a`.
#[cfg(windows)]
#[test]
fn a_name_that_ends_in_a_dot_is_a_file_of_its_own_on_windows() {
    let t = Install::new();
    let (plain, dotted) = (format!("{}\\a", t.root), format!("{}\\a.", t.root));
    fs::write(&plain, "a").unwrap();
    assert!(sb_backup::fs_safety::exists(&plain));
    assert!(!sb_backup::fs_safety::exists(&dotted));
    assert!(file_sha256(&dotted).is_err());
}
