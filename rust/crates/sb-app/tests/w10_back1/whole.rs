//! The other scripts of the shadow run over the change of engine, and everything they leave: the
//! stores of the project and of the delegates beside those of the memory folder. Each database is
//! then asked whether it is sound, its full-text indexes against the text they index among it: an
//! index that was not kept shows in no row.

use std::collections::BTreeMap;
use std::path::Path;

use sb_js::json::Value;

use super::common::Engine;
use super::compare::{self, Stores};
use super::scripts::{Kind, World};

fn databases(folder: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let kind = std::fs::symlink_metadata(&path).unwrap();
        if kind.is_dir() {
            databases(&path, out);
        } else if kind.is_file()
            && std::fs::read(&path).is_ok_and(|bytes| bytes.starts_with(b"SQLite format 3"))
        {
            out.push(path);
        }
    }
}

fn answers(database: &sb_sqlite::Connection, sql: &str) -> Vec<String> {
    match sb_sqlite::all(database, sql, &[]) {
        Ok(rows) => rows
            .into_iter()
            .map(|row| sb_js::json::stringify(&Value::Object(row)).unwrap())
            .collect(),
        Err(e) => vec![format!("{sql}: {e}")],
    }
}

/// A row written past its full-text index is found, which no row of the tables shows.
pub fn an_index_that_was_not_kept_is_found() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("t.db").display().to_string();
    let database = sb_sqlite::open_database(&file).unwrap();
    sb_sqlite::exec(
        &database,
        "CREATE TABLE t (words TEXT);
         CREATE VIRTUAL TABLE t_fts USING fts5(words, content='t', content_rowid='rowid');",
    )
    .unwrap();
    let root = folder.path().display().to_string();
    assert!(unsound(&root).is_empty());
    sb_sqlite::exec(&database, "INSERT INTO t VALUES ('a lantern')").unwrap();
    let found = unsound(&root);
    assert!(found["t.db"][0].starts_with("t_fts: "), "{found:?}");
}

/// What is wrong with the databases under `root`, by file. A copy is asked, since the question
/// to a full-text index is written as an insert.
pub fn unsound(root: &str) -> BTreeMap<String, Vec<String>> {
    let (mut files, mut out) = (Vec::new(), BTreeMap::new());
    databases(Path::new(root), &mut files);
    assert!(!files.is_empty(), "no database under {root}");
    for file in files {
        let folder = tempfile::tempdir().unwrap();
        let copy = folder.path().join("copy.db");
        std::fs::copy(&file, &copy).unwrap();
        let log = format!("{}-wal", file.display());
        if Path::new(&log).exists() {
            std::fs::copy(log, folder.path().join("copy.db-wal")).unwrap();
        }
        let database = sb_sqlite::open_database(&copy.to_string_lossy()).unwrap();
        let mut found = answers(&database, "PRAGMA integrity_check");
        found.retain(|line| line != r#"{"integrity_check":"ok"}"#);
        found.extend(answers(&database, "PRAGMA foreign_key_check"));
        for row in sb_sqlite::all(
            &database,
            "SELECT name FROM sqlite_master WHERE sql LIKE 'CREATE VIRTUAL TABLE%fts5%'",
            &[],
        )
        .unwrap()
        {
            let Some(Value::String(table)) = row.get("name") else {
                continue;
            };
            let table = table.to_string_lossy();
            let check = format!("INSERT INTO {table}({table}, rank) VALUES ('integrity-check', 1)");
            if let Err(e) = sb_sqlite::run(&database, &check, &[]) {
                found.push(format!("{table}: {e}"));
            }
        }
        if !found.is_empty() {
            let name = file.strip_prefix(root).unwrap_or(&file);
            out.insert(name.display().to_string(), found);
        }
    }
    out
}

/// One chain of a script's turns, a turn a step.
fn chain(kind: Kind, engines: &[Engine]) -> Vec<(Stores, BTreeMap<String, Vec<String>>)> {
    let world = World::new(kind);
    engines
        .iter()
        .enumerate()
        .map(|(step, engine)| {
            let act =
                |running: &mut sb_replay::shadow::Running<'_>| world.act(running, step).map(drop);
            let side = engine.side();
            let effects = if step == 0 {
                world.bench.drive(&side, &world.input, act)
            } else {
                world.bench.drive_here(&side, &world.input, None, act)
            }
            .unwrap_or_else(|e| panic!("{kind:?} step {step} ({}): {e}", engine.name()));
            (
                compare::everything(&effects, &world.bench, world.web),
                unsound(&world.bench.root()),
            )
        })
        .collect()
}

pub fn all() {
    use Engine::{Node, Rust};
    let chains = [[Node, Node, Node], [Node, Rust, Node], [Rust, Node, Rust]];
    let mut wrong = Vec::new();
    for kind in super::kill::asked_kinds() {
        let results: Vec<_> = std::thread::scope(|scope| {
            let runs: Vec<_> = chains
                .iter()
                .map(|engines| scope.spawn(move || chain(kind, engines)))
                .collect();
            runs.into_iter().map(|run| run.join().unwrap()).collect()
        });
        for (engines, found) in chains.iter().zip(&results).skip(1) {
            for (step, (reference, other)) in results[0].iter().zip(found).enumerate() {
                let mut differences = compare::differences(&reference.0, &other.0);
                differences.retain(|d| {
                    // A delegate's memory is made for one task: no other engine opens it again.
                    let delegate = d.contains("[home/memory/agents/");
                    let only_rust = !engines[..=step].contains(&Node) || delegate;
                    let last_rust = engines[step] == Rust || delegate;
                    !(only_rust && compare::of_a_left_out_table(d)
                        || last_rust && compare::of_the_vector_index(d))
                });
                if reference.1 != other.1 {
                    differences.push(format!(
                        "unsound: {:?}, the original: {:?}",
                        other.1, reference.1
                    ));
                }
                println!(
                    "{kind:?} {engines:?} step {step}: {} differences",
                    differences.len()
                );
                wrong.extend(differences.into_iter().map(|d| {
                    format!(
                        "{kind:?} {engines:?} step {step}: {}",
                        d.chars().take(600).collect::<String>()
                    )
                }));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
