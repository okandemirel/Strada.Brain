//! The delivery-package database between Node and the port, both ways
//! (`fixtures/sb-acceptance/W6-ACC5/driver.ts`). Needs `node` and the repository's
//! `node_modules`.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use sb_acceptance::campaign::delivery_package::*;
use sb_js::json::{self, Value, stringify};
use sb_replay::TempDir;
use sb_sqlite::Db;

fn repository() -> PathBuf {
    sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

/// `node driver.ts <mode> <file>` with tsx, a throwaway home and no network.
fn node(home: &str, mode: &str, file: &str) -> Value {
    let repository = repository();
    let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
    let output = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(format!("file://{}", sandbox.to_str().unwrap()))
        .arg(repository.join("rust/fixtures/sb-acceptance/W6-ACC5/driver.ts"))
        .args([mode, file])
        .current_dir(&repository)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        // Node does not start without SystemRoot on Windows.
        .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("TSX_DISABLE_CACHE", "1")
        .env("TZ", "UTC")
        .output()
        .expect("node is needed to run the original beside the port");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    json::parse(&String::from_utf8(output.stdout).unwrap()).unwrap()
}

/// The text `driver.ts` prints for `read`.
fn read(store: &DeliveryPackageStore) -> String {
    let ids = ["c_a", "c_b"];
    let stored = |x: &StoredDeliveryPackage| {
        Value::Object(
            [
                ("revision", Value::Number(x.revision)),
                ("storedAt", Value::Number(x.stored_at)),
                (
                    "documentSha256",
                    Value::String(x.document_sha256.as_str().into()),
                ),
                ("package", x.package.to_value()),
            ]
            .into_iter()
            .collect(),
        )
    };
    let latest: Vec<StoredDeliveryPackage> = ids
        .iter()
        .map(|id| store.latest(id).unwrap().unwrap())
        .collect();
    let summaries = |l: Vec<DeliveryPackageSummary>| {
        Value::Array(l.iter().map(DeliveryPackageSummary::to_value).collect())
    };
    let all = Value::Object(
        [
            ("latest", Value::Array(latest.iter().map(stored).collect())),
            (
                "history",
                Value::Array(
                    ids.iter()
                        .map(|id| summaries(store.history(id, None).unwrap()))
                        .collect(),
                ),
            ),
            ("index", summaries(store.index(None).unwrap())),
            (
                "text",
                Value::Array(
                    latest
                        .iter()
                        .map(|x| Value::String(render_delivery_package(&x.package).unwrap()))
                        .collect(),
                ),
            ),
        ]
        .into_iter()
        .collect(),
    );
    stringify(&all).unwrap()
}

fn dump(db: &Db, path: &str) -> Value {
    let handle = db.open(path).unwrap();
    db.with(&handle, |c| {
        sb_replay::schema::dump(|sql| {
            sb_sqlite::all(c, sql, &[]).map(|rows| rows.into_iter().map(Value::Object).collect())
        })
    })
    .unwrap()
}

#[test]
fn delivery_packages_db_is_read_and_written_by_both() {
    let dir = TempDir::new().unwrap();
    let (theirs, ours) = (dir.join("node/p.db"), dir.join("port/p.db"));
    let written = node(&dir.path(), "write", &theirs);
    let expected_read = written.get("read").unwrap().as_str().unwrap().clone();
    let db = Db::spawn().unwrap();

    // The port reads Node's file as Node does.
    let from = DeliveryPackageStore::new(&db, &theirs).unwrap();
    assert_eq!(read(&from), expected_read.to_string_lossy());

    // It writes a file of its own from what it read: the same rows, byte for byte.
    let to = DeliveryPackageStore::new(&db, &ours).unwrap();
    for (id, revision) in [("c_a", 1.0), ("c_b", 1.0), ("c_a", 2.0)] {
        let stored = from.get(id, revision).unwrap().unwrap();
        to.put(&stored.package, Some(stored.stored_at)).unwrap();
    }
    // The same report again over Node's own row is not a new revision.
    let latest = from.latest("c_a").unwrap().unwrap();
    assert_eq!(from.put(&latest.package, Some(9.0)).unwrap().revision, 2.0);
    from.close().unwrap();
    to.close().unwrap();
    let found = sb_replay::schema::differences(written.get("dump").unwrap(), &dump(&db, &ours));
    assert!(found.is_empty(), "{found:?}");

    // And Node reads the port's file, and its own after the port had it, as its own.
    for file in [&ours, &theirs] {
        let back = node(&dir.path(), "read", file);
        assert_eq!(back.get("read"), written.get("read"));
    }
}
