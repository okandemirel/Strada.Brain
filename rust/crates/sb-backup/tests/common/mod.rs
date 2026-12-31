//! The port's copy of `rust/fixtures/sb-backup/world.ts`: a throwaway installation and the
//! steps a scenario takes in it.

// Helpers of a test file are test code, which may unwrap; each test binary uses its own part.
#![allow(clippy::unwrap_used, dead_code)]

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;

use sb_backup::fs_safety::file_sha256;
use sb_backup::inventory::list_runtime_databases;
use sb_backup::manifest::read_backup_manifest;
use sb_backup::restore::run_restore_cli;
use sb_backup::run::run_backup_cli;
use sb_backup::{Emit, Stream};
use sb_js::Regex;
use sb_js::json::{self, Object, Value};
use sb_log::node_fs;
use sb_replay::{TempDir, object};
use sb_sqlite::{Connection, Db, all, exec, open_database, open_existing_database, pragma};

pub struct World {
    _dir: TempDir,
    pub root: String,
    pub db: Db,
    held: HashMap<String, Connection>,
}

pub fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(text).collect()
}

fn number(value: &Value) -> u64 {
    value.as_number().unwrap() as u64
}

impl World {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(dir.path()).unwrap();
        let root = root.to_str().unwrap().to_owned();
        fs::create_dir(format!("{root}/tmp")).unwrap();
        World {
            _dir: dir,
            root,
            db: Db::spawn().unwrap(),
            held: HashMap::new(),
        }
    }

    pub fn at(&self, relative: &str) -> String {
        sb_js::path::resolve(&[&self.root, relative], || self.root.clone())
    }

    pub fn real(&self, given: &str) -> String {
        given
            .replace("$T", &self.root)
            .replace("$PID", &std::process::id().to_string())
    }

    pub fn clean(&self, given: &str) -> String {
        // Windows writes `\\`, doubled inside JSON: one spelling is compared.
        let slashes = |s: &str| {
            if cfg!(windows) {
                // `\x00` is how Node words a NUL, not a separator.
                s.replace("\\\\", "/")
                    .replace('\\', "/")
                    .replace("/x00", "\\x00")
            } else {
                s.to_owned()
            }
        };
        let mut out = slashes(given)
            .replace(&slashes(&self.root), "$T")
            .replace(&format!("pid {}", std::process::id()), "pid $PID");
        for (pattern, with) in [
            (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "$$ISO"),
            (
                r"(\.pre-restore-|\.restore-)[0-9a-z]+-[0-9a-f]{8}",
                "$1$$STAMP",
            ),
            (r"\S*strada-restore-[A-Za-z0-9]{6}", "$$WORK"),
            (r"strada-case-probe-[0-9a-f]{12}", "strada-case-probe-$$HEX"),
            (
                r"its \.sha256 says [0-9a-f]{64}",
                "its .sha256 says $$DIGEST",
            ),
            (r"restore: using \S+", "restore: using $$SOURCE"),
            (
                r"(\.json|\.tar\.gz) hashes [0-9a-f]{64}",
                "$1 hashes $$DIGEST",
            ),
        ] {
            out = Regex::new(pattern, "g")
                .unwrap()
                .replace(&out, with)
                .unwrap();
        }
        out
    }

    fn make_parent(&self, relative: &str) {
        fs::create_dir_all(sb_js::path::dirname(&self.at(relative))).unwrap();
    }

    fn rows(&self, connection: &Connection) -> Value {
        let objects = all(
            connection,
            "SELECT type, name, sql FROM sqlite_master ORDER BY name",
            &[],
        )
        .unwrap();
        let found = objects.iter().map(|o| {
            let field = |name: &str| o.get(name).cloned().unwrap();
            let mut row = vec![field("name"), field("sql")];
            if text(&field("type")) == "table" {
                let sql = format!("SELECT * FROM \"{}\" ORDER BY rowid", text(&field("name")));
                let rows: Vec<Value> = all(connection, &sql, &[])
                    .unwrap()
                    .iter()
                    .map(|r| Value::from(r.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>()))
                    .collect();
                row.push(Value::from(rows));
            }
            Value::from(row)
        });
        Value::from(found.collect::<Vec<_>>())
    }

    /// What a path holds. A database is read from a copy, so that reading makes no sidecar.
    fn content(&self, file: &str) -> Value {
        let bytes = fs::read(file).unwrap();
        if bytes.starts_with(b"SQLite format 3") {
            let copy = format!("{}/tmp/peek.db", self.root);
            for suffix in ["", "-wal", "-shm"] {
                let _ = fs::remove_file(format!("{copy}{suffix}"));
            }
            for suffix in ["", "-wal"] {
                if let Ok(part) = fs::read(format!("{file}{suffix}")) {
                    fs::write(format!("{copy}{suffix}"), part).unwrap();
                }
            }
            let connection = open_database(&copy).unwrap();
            let rows = json::stringify(&self.rows(&connection)).unwrap();
            return object([("db", json::parse(&self.clean(&rows)).unwrap())]);
        }
        if file.ends_with(".sha256") {
            return object([("sidecar", Value::Bool(true))]);
        }
        if bytes.len() > 4000 && !file.ends_with(".json") {
            return object([("sha256", file_sha256(file).unwrap().into())]);
        }
        object([("text", self.clean(&String::from_utf8_lossy(&bytes)).into())])
    }

    fn walk(&self, dir: &str, out: &mut Vec<Value>) {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_by(|a, b| sb_js::cmp16(a, b));
        for name in names {
            if name.ends_with("-shm") {
                continue;
            }
            let full = format!("{dir}/{name}");
            let found = fs::symlink_metadata(&full).unwrap();
            let below = full
                .strip_prefix(&self.root)
                .and_then(|rest| rest.strip_prefix(['/', std::path::MAIN_SEPARATOR]))
                .unwrap();
            let shown = Value::from(self.clean(below));
            let mode = Value::from(format!("{:o}", node_fs::mode_of(&found) & 0o777));
            if found.is_symlink() {
                let to = fs::read_link(&full).unwrap();
                let to = self.clean(to.to_str().unwrap());
                out.push(Value::from(vec![shown, "link".into(), to.into()]));
            } else if found.is_dir() {
                out.push(Value::from(vec![shown, "dir".into(), mode]));
                self.walk(&full, out);
            } else {
                out.push(Value::from(vec![shown, mode, self.content(&full)]));
            }
        }
    }

    pub fn tree(&self, relative: &str) -> Value {
        let mut out = Vec::new();
        let dir = self.at(relative);
        if Path::new(&dir).exists() {
            self.walk(&dir, &mut out);
        }
        Value::from(out)
    }

    fn sidecar(&self, file: &str) {
        if Path::new(file).exists() {
            let digest = file_sha256(file).unwrap();
            fs::write(format!("{file}.sha256"), format!("{digest}  {file}\n")).unwrap();
        }
    }

    fn edit(&self, relative: &str, path: &[Value], value: Option<&Value>) {
        let file = format!("{}/databases.manifest.json", self.at(relative));
        let mut manifest = json::parse(&fs::read_to_string(&file).unwrap()).unwrap();
        // Inside JSON the backslashes of a Windows root are written twice.
        let quoted = json::stringify(&self.root.as_str().into()).unwrap();
        let value = value.map(|v| {
            let text = json::stringify(v)
                .unwrap()
                .replace("$T", quoted.trim_matches('"'));
            json::parse(&self.real(&text)).unwrap()
        });
        set(&mut manifest, path, value);
        fs::write(&file, json::stringify(&manifest).unwrap()).unwrap();
    }

    /// Runs a command line and gives its exit code and streams, cleaned.
    pub fn command(&self, run: impl FnOnce(&Db, &mut Emit<'_>) -> i32) -> Value {
        let (mut out, mut err) = (String::new(), String::new());
        let code = run(&self.db, &mut |stream, text: &str| match stream {
            Stream::Out => out.push_str(text),
            Stream::Err => err.push_str(text),
        });
        object([
            ("code", Value::Number(f64::from(code))),
            ("out", self.clean(&out).into()),
            ("err", self.clean(&err).into()),
        ])
    }

    pub fn step(&mut self, step: &[Value]) -> Option<Value> {
        let name = text(&step[0]);
        let arg = |i: usize| text(&step[i]);
        match name.as_str() {
            "umask" => {
                // SAFETY: `umask` cannot fail; the tests that use it run one at a time.
                #[cfg(unix)] // Windows has no umask.
                #[allow(unsafe_code)]
                unsafe {
                    libc::umask(number(&step[1]) as libc::mode_t);
                }
            }
            "dir" => fs::create_dir_all(self.at(&arg(1))).unwrap(),
            "file" => {
                self.make_parent(&arg(1));
                fs::write(self.at(&arg(1)), self.real(&arg(2))).unwrap();
            }
            "big" | "truncate" => {
                self.make_parent(&arg(1));
                let file = OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(name == "big")
                    .open(self.at(&arg(1)))
                    .unwrap();
                file.set_len(number(&step[2])).unwrap();
            }
            "db" => {
                self.make_parent(&arg(1));
                let connection = open_database(&self.at(&arg(1))).unwrap();
                let mode = step.get(3).map_or_else(|| "wal".to_owned(), text);
                pragma(&connection, &format!("journal_mode = {mode}")).unwrap();
                for sql in strings(&step[2]) {
                    exec(&connection, &self.real(&sql)).unwrap();
                }
            }
            "link" => {
                self.make_parent(&arg(1));
                node_fs::symlink(&self.at(&arg(2)), &self.at(&arg(1))).unwrap();
            }
            "rm" => {
                let file = self.at(&arg(1));
                if fs::symlink_metadata(&file).is_ok_and(|m| m.is_dir()) {
                    fs::remove_dir_all(&file).unwrap();
                } else {
                    let _ = fs::remove_file(&file);
                }
            }
            "chmod" => {
                node_fs::set_mode(self.at(&arg(1)), number(&step[2]) as u32).unwrap();
            }
            "edit" => self.edit(&arg(1), step[2].as_array().unwrap(), step.get(3)),
            "sidecars" => {
                let dir = self.at(&arg(1));
                let manifest = read_backup_manifest(&dir).unwrap();
                let blobs = manifest.blobs.iter().flatten();
                for entry in manifest.databases.iter().chain(blobs) {
                    self.sidecar(&format!("{dir}/{}", entry.backup));
                }
                self.sidecar(&format!("{dir}/databases.manifest.json"));
            }
            "sidecar" => self.sidecar(&self.at(&arg(1))),
            "tar" => {
                self.make_parent(&arg(2));
                let source = self.at(&arg(1));
                let status = Command::new("tar")
                    .args(["-czf", &self.at(&arg(2)), "-C"])
                    .arg(sb_js::path::dirname(&source))
                    .arg(sb_js::path::basename(&source))
                    .status()
                    .unwrap();
                assert!(status.success());
            }
            "hold" => {
                let connection = open_existing_database(&self.at(&arg(1)), false).unwrap();
                all(&connection, "SELECT COUNT(*) FROM sqlite_master", &[]).unwrap();
                self.held.insert(arg(1), connection);
            }
            "release" => {
                self.held.remove(&arg(1));
            }
            "list" => {
                let (known, directories) = (strings(&step[2]), strings(&step[3]));
                let known: Vec<&str> = known.iter().map(String::as_str).collect();
                let directories: Vec<&str> = directories.iter().map(String::as_str).collect();
                let found =
                    list_runtime_databases(&self.at(&arg(1)), &known, &directories).unwrap();
                let found: Vec<Value> = found.iter().map(|f| self.clean(f).into()).collect();
                return Some(found.into());
            }
            "backup" | "restore" => {
                let argv: Vec<String> = strings(&step[1]).iter().map(|a| self.real(a)).collect();
                return Some(self.command(|db, emit| match name.as_str() {
                    "backup" => run_backup_cli(db, &argv, emit),
                    _ => run_restore_cli(db, &argv, "the-port", emit),
                }));
            }
            "tree" => return Some(self.tree(&arg(1))),
            other => panic!("unknown step {other}"),
        }
        None
    }
}

fn set(node: &mut Value, path: &[Value], value: Option<Value>) {
    let (key, rest) = path.split_first().unwrap();
    match node {
        Value::Array(items) => {
            let index = number(key) as usize;
            if !rest.is_empty() {
                set(&mut items[index], rest, value);
            } else if let Some(value) = value {
                if index == items.len() {
                    items.push(value);
                } else {
                    items[index] = value;
                }
            }
        }
        Value::Object(old) => {
            // Rebuilt, so that a removed key leaves the others in their order.
            let key = text(key);
            let mut new = Object::new();
            let mut seen = false;
            for (name, child) in old.iter() {
                if name.to_string_lossy() != key {
                    new.insert(name.clone(), child.clone());
                    continue;
                }
                seen = true;
                if !rest.is_empty() {
                    let mut child = child.clone();
                    set(&mut child, rest, value.clone());
                    new.insert(name.clone(), child);
                } else if let Some(value) = &value {
                    new.insert(name.clone(), value.clone());
                }
            }
            if !seen && let Some(value) = value {
                new.insert(key.as_str(), value);
            }
            *old = new;
        }
        _ => panic!("nothing to edit"),
    }
}
