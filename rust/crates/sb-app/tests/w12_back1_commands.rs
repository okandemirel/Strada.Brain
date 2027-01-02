//! W12-BACK1: the native program as `node dist/core/database-backup.js`, `node
//! scripts/restore.mjs` and `node dist/core/backup-roots.js`: arguments, output, exit codes and
//! the files left, against processes of the original (rust/fixtures/sb-app/W12-BACK1/record.ts).

#![cfg(unix)]
// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};

use sb_js::Regex;
use sb_js::json::{self, Value};
use sb_replay::Outcome;
use sb_sqlite::{Connection, all, open_existing_database};
use sha2::{Digest, Sha256};

const PROGRAM: &str = env!("CARGO_BIN_EXE_strada");

struct World {
    // Removed with the value.
    _temp: tempfile::TempDir,
    root: String,
}

impl World {
    fn new() -> World {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let world = World {
            root: root.to_string_lossy().into_owned(),
            _temp: temp,
        };
        for dir in ["cwd", "user", "tmp"] {
            std::fs::create_dir_all(world.real(&format!("$T/{dir}"))).unwrap();
        }
        world
    }

    fn real(&self, given: &str) -> String {
        given.replace("$T", &self.root)
    }

    fn clean(&self, given: &str) -> String {
        let mut out = given.replace(&self.root, "$T");
        for (pattern, with) in [
            (r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", "$$ISO"),
            (
                r"(\.pre-restore-|\.restore-)[0-9a-z]+-[0-9a-f]{8}",
                "$1$$STAMP",
            ),
            (r"\S*strada-restore-[A-Za-z0-9]{6}", "$$WORK"),
            (r"restore: using \S+", "restore: using $$SOURCE"),
            (
                r"hashes [0-9a-f]{64}, its \.sha256 says [0-9a-f]{64}",
                "hashes $$DIGEST, its .sha256 says $$DIGEST",
            ),
        ] {
            out = Regex::new(pattern, "g")
                .unwrap()
                .replace(&out, with)
                .unwrap();
        }
        out
    }

    /// The program, with the environment the recording gave the original's.
    fn run(&self, program: &str, line: &Value) -> Output {
        let command = match line.get("program").and_then(text).as_deref() {
            Some("backup") => "__database-backup",
            Some("restore") => "__restore",
            Some("roots") => "__backup-roots",
            other => panic!("no program {other:?}"),
        };
        let argv = strings(line.get("argv").unwrap());
        let cwd = line.get("cwd").and_then(text);
        let mut child = Command::new(program);
        child
            .arg(command)
            .args(argv.iter().map(|a| self.real(a)))
            .current_dir(self.real(cwd.as_deref().unwrap_or("$T/cwd")))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.real("$T/user"))
            .env("TMPDIR", self.real("$T/tmp"))
            .env("TZ", "UTC");
        if let Some(env) = line.get("env").and_then(Value::as_object) {
            for (name, value) in env.iter() {
                child.env(name.to_string_lossy(), self.real(&text(value).unwrap()));
            }
        }
        child.output().unwrap()
    }

    fn step(&self, step: &Value) {
        let step = step.as_array().unwrap();
        let word = |at: usize| text(&step[at]).unwrap();
        if word(0) == "run" {
            let argv = step[2].clone();
            let line = json::parse(&format!(
                "{{\"program\":\"{}\",\"argv\":{}}}",
                word(1),
                json::stringify(&argv).unwrap()
            ))
            .unwrap();
            let made = self.run(PROGRAM, &line);
            assert!(made.status.success(), "{made:?}");
            return;
        }
        let target = self.real(&word(1));
        if word(0) == "sidecars" {
            sidecars(Path::new(&target));
            return;
        }
        if word(0) == "tar" {
            let archive = self.real(&word(2));
            let made = Command::new("tar")
                .args(["-czf", &archive, "-C", &sb_js::path::dirname(&target)])
                .arg(sb_js::path::basename(&target))
                .status()
                .unwrap();
            assert!(made.success());
            sidecar(Path::new(&archive));
            return;
        }
        std::fs::create_dir_all(sb_js::path::dirname(&target)).unwrap();
        match word(0).as_str() {
            "dir" => std::fs::create_dir_all(&target).unwrap(),
            "file" => std::fs::write(&target, self.real(&word(2))).unwrap(),
            "link" => symlink(self.real(&word(2)), &target).unwrap(),
            "db" => {
                let db = Connection::open(&target).unwrap();
                for sql in strings(&step[2]) {
                    db.execute_batch(&self.real(&sql)).unwrap();
                }
            }
            other => panic!("no step {other}"),
        }
    }

    /// Every file below `$T`, by name; a database with its rows.
    fn files(&self, dir: &str, found: &mut Vec<Value>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let file = format!("{dir}/{name}");
            let kind = entry.file_type().unwrap();
            let unused_home = name == "user" && !Path::new(&format!("{file}/.strada")).exists();
            if dir == self.root && (name == "tmp" || unused_home) {
                continue;
            }
            if name.ends_with("-wal") || name.ends_with("-shm") {
                continue;
            }
            let shown = Value::from(self.clean(&file));
            if kind.is_symlink() {
                found.push(Value::from(vec![shown, Value::from("link")]));
            } else if kind.is_dir() {
                self.files(&file, found);
            } else {
                let bytes = std::fs::read(&file).unwrap();
                let content = if bytes.starts_with(b"SQLite format 3") {
                    rows(&file).unwrap_or_else(|| Value::from("unreadable"))
                } else if [".sha256", ".json", ".gz"]
                    .iter()
                    .any(|e| name.ends_with(e))
                {
                    Value::from("")
                } else {
                    Value::from(self.clean(&String::from_utf8_lossy(&bytes)))
                };
                found.push(Value::from(vec![shown, content]));
            }
        }
    }
}

fn rows(file: &str) -> Option<Value> {
    let db = open_existing_database(file, true).ok()?;
    let sql = "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name";
    let mut tables = Vec::new();
    for table in all(&db, sql, &[]).ok()? {
        let name = table.get("name").cloned()?;
        let select = format!("SELECT * FROM \"{}\"", text(&name)?);
        let rows: Vec<Value> = all(&db, &select, &[])
            .ok()?
            .iter()
            .map(|r| Value::from(r.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>()))
            .collect();
        tables.push(Value::from(vec![name, Value::from(rows)]));
    }
    Some(Value::from(tables))
}

fn sidecar(file: &Path) {
    let digest = Sha256::digest(std::fs::read(file).unwrap());
    let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let name = file.file_name().unwrap().to_string_lossy();
    let line = format!("{digest}  {name}\n");
    std::fs::write(format!("{}.sha256", file.display()), line).unwrap();
}

fn sidecars(dir: &Path) {
    let entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            sidecars(&path);
        } else if !path.to_string_lossy().ends_with(".sha256") {
            sidecar(&path);
        }
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(|s| s.to_string_lossy())
}

fn strings(value: &Value) -> Vec<String> {
    let items = value.as_array().unwrap();
    items.iter().map(|v| text(v).unwrap()).collect()
}

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W12-BACK1/commands.json")
}

#[test]
fn the_program_answers_as_the_originals_three_programs() {
    let cases = sb_replay::load_here(&fixture()).unwrap();
    assert!(cases.len() > 20);
    let mut wrong = Vec::new();
    for case in &cases {
        let input = case.input.clone();
        let Outcome::Ok(expected) = case.expect.clone() else {
            panic!("{}: recorded as thrown", case.name);
        };
        let world = World::new();
        for step in input.get("steps").and_then(Value::as_array).unwrap() {
            world.step(step);
        }
        let results: Vec<Value> = input
            .get("lines")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|line| {
                let ran = world.run(PROGRAM, line);
                let clean = |b: &[u8]| world.clean(&String::from_utf8_lossy(b));
                Value::from(vec![
                    Value::Number(f64::from(ran.status.code().unwrap())),
                    Value::from(clean(&ran.stdout)),
                    Value::from(clean(&ran.stderr)),
                ])
            })
            .collect();
        let recorded: Vec<Value> = expected
            .get("results")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|r| {
                let field = |name: &str| r.get(name).cloned().unwrap();
                Value::from(vec![field("code"), field("out"), field("err")])
            })
            .collect();
        let mut files = Vec::new();
        world.files(&world.root, &mut files);
        let got = [Value::from(results), Value::from(files)];
        let want = [
            Value::from(recorded),
            expected.get("files").cloned().unwrap(),
        ];
        for (what, (got, want)) in ["output", "files"].iter().zip(got.iter().zip(&want)) {
            let (got, want) = (json::stringify(got), json::stringify(want));
            if got != want {
                wrong.push(format!(
                    "{} {what}:\n got {got:?}\nwant {want:?}",
                    case.name
                ));
            }
        }
        let left = std::fs::read_dir(world.real("$T/tmp")).unwrap();
        let left = left
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("strada-restore-")
            })
            .count();
        assert_eq!(left, 0, "{}: an unpack folder was left", case.name);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `entry-guard-symlink.test.ts`: the program runs when it is started through a link, and it
/// still finds the install it belongs to, whose `.env` rule the roots follow.
#[test]
fn the_programs_run_when_started_through_a_link() {
    let world = World::new();
    let link = world.real("$T/linked-strada");
    symlink(PROGRAM, &link).unwrap();
    let line = json::parse(r#"{"program":"roots","argv":["--help"]}"#).unwrap();
    let ran = world.run(&link, &line);
    assert_eq!(ran.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&ran.stderr),
        "usage: backup-roots (takes no arguments; reads the runtime's environment)\n"
    );
    for program in ["backup", "restore"] {
        let line = json::parse(&format!(r#"{{"program":"{program}","argv":["--help"]}}"#)).unwrap();
        let through = world.run(&link, &line);
        let direct = world.run(PROGRAM, &line);
        assert!(!direct.stdout.is_empty() || !direct.stderr.is_empty());
        assert_eq!(
            (through.status.code(), through.stdout, through.stderr),
            (direct.status.code(), direct.stdout, direct.stderr),
            "{program}"
        );
    }
}

/// Where the working directory is gone, a relative path has nothing to start from: nothing is
/// written below `/`. The words and the exit codes are those of the original's three programs,
/// but for the stack Node prints with the last one.
#[test]
fn a_relative_path_is_refused_where_the_working_directory_is_gone() {
    let world = World::new();
    let gone = "ENOENT: process.cwd failed with error no such file or directory, the current \
                working directory was likely removed without changing the working directory, \
                uv_cwd\n";
    world.step(&json::parse(r#"["db","$T/home/.strada-memory/memory.db",[]]"#).unwrap());
    let out = world.real("$T/out");
    for (args, code, said) in [
        (
            &["__database-backup", "--source", "memory", "--dest", &out][..],
            1,
            format!("database backup failed: {gone}"),
        ),
        (
            &["__restore", "--backup-dir", &out, "--memory-root", "new"],
            2,
            gone.to_owned(),
        ),
        (&["__backup-roots"], 1, gone.to_owned()),
        (&["__backup-roots", "--help"], 1, gone.to_owned()),
    ] {
        let ran = Command::new("sh")
            .args(["-c", r#"mkdir "$0" && cd "$0" && rmdir "$0" && exec "$@""#])
            .args([&world.real("$T/gone"), PROGRAM])
            .args(args)
            .env("HOME", world.real("$T/user"))
            .env("STRADA_HOME", world.real("$T/home"))
            .env("STRADA_SOURCE_CHECKOUT", "false")
            .output()
            .unwrap();
        assert_eq!(ran.status.code(), Some(code), "{args:?}");
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "", "{args:?}");
        assert_eq!(String::from_utf8_lossy(&ran.stderr), said, "{args:?}");
    }
    assert!(!Path::new(&out).exists());
}

/// The commands are the program's own, whichever engine is asked for.
#[test]
fn the_engine_variable_does_not_send_them_to_node() {
    let world = World::new();
    for engine in ["node", "rust"] {
        let line = json::parse(&format!(
            r#"{{"program":"backup","argv":[],"env":{{"STRADA_ENGINE":"{engine}"}}}}"#
        ))
        .unwrap();
        let ran = world.run(PROGRAM, &line);
        assert_eq!(ran.status.code(), Some(2), "{engine}: {ran:?}");
    }
}
