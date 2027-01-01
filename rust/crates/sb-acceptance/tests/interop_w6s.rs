//! `campaigns.db` between Node and the port, both ways
//! (`fixtures/sb-acceptance/W6-ACC4/driver-s.ts`). Needs `node` and the repository's
//! `node_modules`.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use sb_acceptance::campaign::campaign_storage::*;
use sb_js::json::{self, Value};
use sb_replay::TempDir;
use sb_sqlite::Db;

fn repository() -> PathBuf {
    sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

/// `node driver-s.ts <mode> <file>` with tsx, a throwaway home and no network.
fn node(home: &str, mode: &str, file: &str) -> Value {
    let repository = repository();
    let sandbox = repository.join("rust/crates/sb-replay/node/sandbox.mjs");
    let output = Command::new("node")
        .args(["--import", "tsx", "--import"])
        .arg(format!("file://{}", sandbox.to_str().unwrap()))
        .arg(repository.join("rust/fixtures/sb-acceptance/W6-ACC4/driver-s.ts"))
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

fn open(db: &Db, path: &str) -> CampaignStorage {
    CampaignStorage::new(db.clone(), path, CampaignStorageOptions::default()).unwrap()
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
fn campaigns_db_is_read_and_written_by_both() {
    let dir = TempDir::new().unwrap();
    let (theirs, ours) = (
        format!("{}/node/c.db", dir.path()),
        format!("{}/port/c.db", dir.path()),
    );
    let written = node(&dir.path(), "write", &theirs);
    let db = Db::spawn().unwrap();

    // The port reads Node's file and writes a file of its own from what it read.
    let from = open(&db, &theirs);
    let to = open(&db, &ours);
    let campaign = from.get("c1").unwrap().unwrap();
    assert_eq!(campaign.milestones.len(), 1);
    to.save(&campaign).unwrap();
    let files = from.list_acceptance("c1", None).unwrap();
    for file in &files {
        to.put_acceptance("c1", &file.file, file.written_at_ms)
            .unwrap();
    }
    let judged = from.list_judgements("c1", None).unwrap();
    assert_eq!(judged[0].unreadable, None);
    to.append_judgement(&JudgementEntry {
        campaign_id: "c1".into(),
        attempt_key: judged[0].attempt_key.clone(),
        at_ms: judged[0].at_ms,
        input: codec::decode_green_input(judged[0].input.as_ref().unwrap()),
        judgement: the_verdict(),
        unjudged: InputExtras::default(),
    })
    .unwrap();
    for a in from.list_assumptions("c1").unwrap() {
        to.record_assumption(&AssumptionEntry {
            campaign_id: "c1".into(),
            milestone_id: a.milestone_id,
            at_ms: a.at_ms,
            kind: a.kind,
            what: a.what,
            value: a.value,
            why: a.why,
            source: a.source,
        })
        .unwrap();
    }
    from.close().unwrap();
    to.close().unwrap();

    // The same rows, byte for byte, and Node reads the port's file as its own.
    let expected = written.get("dump").unwrap();
    let actual = dump(&db, &ours);
    let found = sb_replay::schema::differences(expected, &actual);
    assert!(found.is_empty(), "{found:?}");
    let read = node(&dir.path(), "read", &ours);
    assert_eq!(read.get("read"), written.get("read"));

    // And the port's save over Node's own row leaves it as it was.
    let again = open(&db, &theirs);
    let campaign = again.get("c1").unwrap().unwrap();
    again.save(&campaign).unwrap();
    again.close().unwrap();
    let read = node(&dir.path(), "read", &theirs);
    assert_eq!(read.get("read"), written.get("read"));
}

fn the_verdict() -> sb_acceptance::campaign::scope_types::Judgement {
    use sb_acceptance::campaign::scope_types::{GreenBasis, Judgement};
    Judgement::Green {
        basis: GreenBasis::Proven,
        caveats: vec!["c".into()],
    }
}
