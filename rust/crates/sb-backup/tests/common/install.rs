//! The fixture of the counterparts of `database-backup.test.ts`: a default installation in a
//! throwaway folder, and the rows its stores would keep.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use sb_backup::Error;
use sb_backup::fs_safety::file_sha256;
use sb_backup::inventory::{
    MEMORY_DATABASE_DIRECTORIES, MEMORY_DATABASE_FILES, PROJECT_DATABASE_FILES,
    RuntimeDatabaseOptions, STRADA_HOME_DATABASE_FILES, list_runtime_databases,
};
use sb_backup::manifest::{Manifest, read_backup_manifest};
use sb_backup::restore::{RestoreOptions, RestoreResult, restore_runtime_data};
use sb_backup::run::{BackupOptions, BackupRun, backup_runtime_data};
use sb_js::Regex;
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_sqlite::{
    Connection, Db, all, exec, get, open_database, open_existing_database, pragma, run,
};

pub const DEAD_PID: u32 = 999_999_999;

/// `.strada-memory`, `.strada` (its home) and `backup` under one folder.
pub struct Install {
    _dir: TempDir,
    pub root: String,
    pub memory: String,
    pub home: String,
    pub dest: String,
    pub db: Db,
}

pub fn join(parts: &[&str]) -> String {
    sb_js::path::join(parts)
}

pub fn make_dirs(dir: &str) {
    fs::create_dir_all(dir).unwrap();
}

pub fn private_dirs(dir: &str) {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)] // Windows takes no mode.
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir).unwrap();
}

/// A file of the mode the attachment store gives its copies.
pub fn private_file(file: &str, bytes: &[u8]) {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    sb_log::node_fs::create_mode(&mut options, 0o600);
    options.open(file).unwrap().write_all(bytes).unwrap();
}

pub fn exists(file: &str) -> bool {
    Path::new(file).exists()
}

pub fn is_link(file: &str) -> bool {
    fs::symlink_metadata(file).is_ok_and(|m| m.is_symlink())
}

pub fn link(target: &str, at: &str) {
    make_dirs(&sb_js::path::dirname(at));
    sb_log::node_fs::symlink(target, at).unwrap();
}

pub fn remove_dir(dir: &str) {
    fs::remove_dir_all(dir).unwrap();
}

pub fn remove_file(file: &str) {
    fs::remove_file(file).unwrap();
}

pub fn mode(file: &str) -> u32 {
    sb_log::node_fs::mode_of(&fs::metadata(file).unwrap()) & 0o777
}

pub fn size(file: &str) -> u64 {
    fs::metadata(file).unwrap().len()
}

/// The names in a directory, sorted.
pub fn names(dir: &str) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    out.sort();
    out
}

/// Every leftover of a restore.
pub fn residue(dir: &str) -> Vec<String> {
    let mut found = names(dir);
    found.retain(|n| n.contains(".restore-") || n.contains(".pre-restore-"));
    found
}

pub fn matches(text: &str, pattern: &str, flags: &str) -> bool {
    Regex::new(pattern, flags).unwrap().test(text).unwrap()
}

#[track_caller]
pub fn assert_match(text: &str, pattern: &str) {
    assert!(
        matches(text, pattern, ""),
        "{text:?} does not match {pattern}"
    );
}

/// A WAL database with `rows` more committed rows in table `t`, left open.
pub fn seed_open(file: &str, rows: usize) -> Connection {
    let connection = open_database(file).unwrap();
    pragma(&connection, "journal_mode = WAL").unwrap();
    exec(
        &connection,
        "CREATE TABLE IF NOT EXISTS t (id INTEGER PRIMARY KEY, payload TEXT)",
    )
    .unwrap();
    for i in 0..rows {
        insert(&connection, &format!("row-{i}"));
    }
    connection
}

pub fn insert(connection: &Connection, payload: &str) {
    run(
        connection,
        "INSERT INTO t (payload) VALUES (?)",
        &[payload.into()],
    )
    .unwrap();
}

pub fn seed(file: &str, rows: usize) {
    drop(seed_open(file, rows));
}

/// The first column of the first row, read through a read-only connection.
pub fn scalar(file: &str, sql: &str) -> Option<Value> {
    let connection = open_existing_database(file, true).unwrap();
    let row = get(&connection, sql, &[]).unwrap()?;
    row.iter().next().map(|(_, v)| v.clone())
}

pub fn scalar_text(file: &str, sql: &str) -> String {
    scalar(file, sql)
        .unwrap()
        .as_str()
        .unwrap()
        .to_string_lossy()
}

pub fn count_rows(file: &str) -> usize {
    let found = scalar(file, "SELECT COUNT(*) AS n FROM t").unwrap();
    found.as_number().unwrap() as usize
}

/// Runs statements on a database, creating it.
pub fn sql(file: &str, statements: &[&str]) {
    make_dirs(&sb_js::path::dirname(file));
    let connection = open_database(file).unwrap();
    pragma(&connection, "journal_mode = WAL").unwrap();
    for statement in statements {
        exec(&connection, statement).unwrap();
    }
}

pub fn rows(file: &str, sql: &str) -> Vec<Vec<Value>> {
    let connection = open_existing_database(file, true).unwrap();
    all(&connection, sql, &[])
        .unwrap()
        .iter()
        .map(|row| row.iter().map(|(_, v)| v.clone()).collect())
        .collect()
}

/// Every name a root's known table holds, as `RUNTIME_DATABASE_FILES`.
pub fn runtime_database_files() -> Vec<&'static str> {
    let mut all = [
        MEMORY_DATABASE_FILES,
        STRADA_HOME_DATABASE_FILES,
        PROJECT_DATABASE_FILES,
    ]
    .concat();
    all.sort_unstable();
    all
}

/// `listRuntimeDatabases(dir)` with its default arguments.
pub fn list(dir: &str) -> Vec<String> {
    list_runtime_databases(dir, &runtime_database_files(), MEMORY_DATABASE_DIRECTORIES).unwrap()
}

/// A retained attachment as `WebAttachmentStore.register` leaves one: the row names a private
/// copy inside the spool. Returns that copy's path.
pub fn register_retained(memory: &str, token: &str, payload: &[u8]) -> String {
    let store = join(&[memory, "web-attachment-blobs", "web-attachments"]);
    private_dirs(&store);
    let spool = join(&[&store, token]);
    private_file(&spool, payload);
    let digest = file_sha256(&spool).unwrap();
    let row = format!(
        "INSERT INTO web_attachments VALUES ('{token}', '{spool}', 1, {}, '{digest}')",
        payload.len()
    );
    sql(
        &join(&[memory, "web-attachments.db"]),
        &[
            "CREATE TABLE IF NOT EXISTS web_attachments (token TEXT PRIMARY KEY, path TEXT, \
             retained INTEGER, byte_size INTEGER, checksum TEXT)",
            &row,
        ],
    );
    spool
}

/// The path a row names and the bytes there, checked as the serve path checks them: the size
/// and digest the row recorded.
pub fn serve(database: &str, token: &str) -> Option<(String, Vec<u8>)> {
    let sql =
        format!("SELECT path, byte_size, checksum FROM web_attachments WHERE token = '{token}'");
    let row = rows(database, &sql).pop()?;
    let path = row[0].as_str().unwrap().to_string_lossy();
    let bytes = fs::read(&path).ok()?;
    let digest = row[2].as_str().unwrap().to_string_lossy();
    (row[1].as_number() == Some(bytes.len() as f64) && file_sha256(&path).unwrap() == digest)
        .then_some((path, bytes))
}

impl Install {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(dir.path()).unwrap();
        let root = root.to_str().unwrap().to_owned();
        let memory = join(&[&root, ".strada-memory"]);
        let home = join(&[&root, ".strada"]);
        make_dirs(&memory);
        make_dirs(&home);
        Install {
            _dir: dir,
            dest: join(&[&root, "backup"]),
            root,
            memory,
            home,
            db: Db::spawn().unwrap(),
        }
    }

    pub fn at(&self, relative: &str) -> String {
        join(&[&self.root, relative])
    }

    pub fn mem(&self, relative: &str) -> String {
        join(&[&self.memory, relative])
    }

    pub fn home(&self, relative: &str) -> String {
        join(&[&self.home, relative])
    }

    pub fn dst(&self, relative: &str) -> String {
        join(&[&self.dest, relative])
    }

    /// The default installation, with `~` pointed at the fixture.
    pub fn roots(&self) -> RuntimeDatabaseOptions {
        RuntimeDatabaseOptions {
            memory_root: self.memory.clone(),
            strada_home: Some(self.home.clone()),
            user_home: Some(self.root.clone()),
            project_root: None,
        }
    }

    pub fn options(&self) -> BackupOptions {
        BackupOptions {
            roots: self.roots(),
            dest_dir: self.dest.clone(),
            timestamp: Some("ts".to_owned()),
            allow_missing_blobs: false,
        }
    }

    pub fn backup_with(&self, options: &BackupOptions) -> BackupRun {
        backup_runtime_data(&self.db, options).unwrap()
    }

    pub fn backup(&self) -> BackupRun {
        self.backup_with(&self.options())
    }

    pub fn manifest(&self) -> Manifest {
        read_backup_manifest(&self.dest).unwrap()
    }

    /// `root:relative` of every database of the manifest.
    pub fn listed(&self) -> Vec<String> {
        let manifest = self.manifest();
        let databases = manifest.databases.iter();
        databases
            .map(|d| format!("{}:{}", d.root, d.relative))
            .collect()
    }

    pub fn relatives(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .manifest()
            .databases
            .iter()
            .map(|d| d.relative.clone())
            .collect();
        out.sort();
        out
    }

    pub fn restore_with(&self, options: RestoreOptions<'_>) -> Result<RestoreResult, Error> {
        restore_runtime_data(&self.db, options)
    }

    pub fn options_for_restore<'a>(&self) -> RestoreOptions<'a> {
        RestoreOptions {
            backup_dir: self.dest.clone(),
            ..RestoreOptions::default()
        }
    }

    pub fn restore(&self) -> Result<RestoreResult, Error> {
        self.restore_with(self.options_for_restore())
    }

    pub fn restore_into(&self, roots: &[(&str, &str)]) -> RestoreResult {
        let mut options = self.options_for_restore();
        options.roots = roots
            .iter()
            .map(|(n, d)| ((*n).to_owned(), (*d).to_owned()))
            .collect();
        self.restore_with(options).unwrap()
    }

    /// The message a restore is refused with.
    #[track_caller]
    pub fn refusal(&self) -> String {
        self.restore()
            .expect_err("the restore went through")
            .to_string()
    }

    /// Rewrites the manifest of the backup.
    pub fn tamper(&self, mutate: impl FnOnce(&mut serde::Manifest)) {
        let file = self.dst("databases.manifest.json");
        let mut manifest =
            serde::Manifest(json::parse(&fs::read_to_string(&file).unwrap()).unwrap());
        mutate(&mut manifest);
        let text = json::stringify_pretty(&manifest.0, "  ").unwrap();
        fs::write(&file, format!("{text}\n")).unwrap();
    }
}

/// Edits of a parsed manifest, by the path of the place.
pub mod serde {
    use super::{BTreeMap, Value};
    use sb_js::json::{Object, parse};

    pub struct Manifest(pub Value);

    fn rebuild(object: &Object, key: &str, value: Value) -> Object {
        let mut out = Object::new();
        for (name, child) in object.iter() {
            out.insert(name.clone(), child.clone());
        }
        out.insert(key, value);
        out
    }

    fn set(node: &Value, path: &[&str], value: Value) -> Value {
        let Some((key, rest)) = path.split_first() else {
            return value;
        };
        match node {
            Value::Array(items) => {
                let mut items = items.clone();
                let index: usize = key.parse().unwrap();
                items[index] = set(&items[index], rest, value);
                Value::from(items)
            }
            Value::Object(object) => {
                let child = object.get(*key).cloned().unwrap_or(Value::Null);
                Value::Object(rebuild(object, key, set(&child, rest, value)))
            }
            other => panic!("nothing to edit in {other:?}"),
        }
    }

    impl Manifest {
        /// Sets the place at `path` (dot separated) to the JSON `value`.
        pub fn set(&mut self, path: &str, value: &str) {
            let path: Vec<&str> = path.split('.').collect();
            self.0 = set(&self.0, &path, parse(value).unwrap());
        }

        pub fn get(&self, path: &str) -> Value {
            let mut node = self.0.clone();
            for key in path.split('.') {
                node = match &node {
                    Value::Array(items) => items[key.parse::<usize>().unwrap()].clone(),
                    Value::Object(object) => object.get(key).cloned().unwrap(),
                    other => panic!("nothing at {key} in {other:?}"),
                };
            }
            node
        }

        /// Appends a copy of a list's first element, with `changes` to it.
        pub fn push_copy(&mut self, list: &str, changes: &BTreeMap<&str, String>) {
            let mut items = self.get(list).as_array().unwrap().to_vec();
            let mut copy = Manifest(items[0].clone());
            for (key, value) in changes {
                copy.set(key, value);
            }
            items.push(copy.0);
            let path: Vec<&str> = list.split('.').collect();
            self.0 = set(&self.0, &path, Value::from(items));
        }
    }
}

/// A directory this process cannot write into, until the value is dropped: `chmod` where the
/// kernel enforces it, the immutable flag where it does not (root).
#[cfg(unix)]
pub struct ReadOnly(String, bool);

#[cfg(unix)] // Windows' read-only attribute does not stop writes into a directory
pub fn read_only(dir: &str) -> ReadOnly {
    sb_log::node_fs::set_mode(dir, 0o500).unwrap();
    let probe = join(&[dir, ".probe"]);
    let ignored = fs::write(&probe, "").is_ok();
    if ignored {
        remove_file(&probe);
        let status = std::process::Command::new("chattr")
            .args(["+i", dir])
            .status()
            .unwrap();
        assert!(status.success(), "nothing makes {dir} read-only here");
    }
    ReadOnly(dir.to_owned(), ignored)
}

#[cfg(unix)]
impl Drop for ReadOnly {
    fn drop(&mut self) {
        if self.1 {
            let _ = std::process::Command::new("chattr")
                .args(["-i", &self.0])
                .status();
        }
        let _ = sb_log::node_fs::set_mode(&self.0, 0o700);
    }
}
