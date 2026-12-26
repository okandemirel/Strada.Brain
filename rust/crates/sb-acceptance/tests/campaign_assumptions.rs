//! `campaign-assumptions.test.ts`: the assumption store. Its cases about what the identity
//! judge hands the store are with `project_identity`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::campaign_storage::{
    AssumptionEntry, CampaignStorage, CampaignStorageOptions,
};
use sb_replay::TempDir;
use sb_sqlite::Db;

fn storage() -> (TempDir, Db, CampaignStorage) {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = dir
        .path()
        .join("campaigns.db")
        .to_string_lossy()
        .into_owned();
    let store = CampaignStorage::new(db.clone(), &path, CampaignStorageOptions::default()).unwrap();
    (dir, db, store)
}

fn row() -> AssumptionEntry {
    AssumptionEntry {
        campaign_id: "c1".into(),
        milestone_id: None,
        at_ms: 1000.0,
        kind: "platform".into(),
        what: "screen orientation".into(),
        value: "portrait".into(),
        why: "the document states none".into(),
        source: "project-identity".into(),
    }
}

fn values(store: &CampaignStorage, campaign: &str) -> Vec<String> {
    store
        .list_assumptions(campaign)
        .unwrap()
        .iter()
        .map(|a| a.value.to_string_lossy())
        .collect()
}

#[test]
fn keeps_what_was_decided_why_and_what_measured_it() {
    let (_dir, _db, store) = storage();
    let mut entry = row();
    entry.milestone_id = Some("m1".into());
    store.record_assumption(&entry).unwrap();
    let listed = store.list_assumptions("c1").unwrap();
    assert_eq!(listed.len(), 1);
    let a = &listed[0];
    assert_eq!(a.milestone_id.as_deref(), Some("m1"));
    assert_eq!(a.at_ms, 1000.0);
    assert_eq!(a.kind, "platform");
    assert_eq!(a.what.to_string_lossy(), "screen orientation");
    assert_eq!(a.value.to_string_lossy(), "portrait");
    assert_eq!(a.why.to_string_lossy(), "the document states none");
    assert_eq!(a.source, "project-identity");
}

#[test]
fn records_the_same_assumption_once_however_many_rounds_re_measure_it() {
    let (_dir, _db, store) = storage();
    store.record_assumption(&row()).unwrap();
    let mut later = row();
    later.at_ms = 2000.0;
    store.record_assumption(&later).unwrap();
    let mut other = row();
    other.value = "landscape".into();
    store.record_assumption(&other).unwrap();
    assert_eq!(values(&store, "c1"), ["portrait", "landscape"]);
}

#[test]
fn is_append_only_like_the_judgements_beside_it() {
    let (dir, db, store) = storage();
    store.record_assumption(&row()).unwrap();
    let path = dir
        .path()
        .join("campaigns.db")
        .to_string_lossy()
        .into_owned();
    let raw = db.open(&path).unwrap();
    for sql in [
        "UPDATE campaign_assumptions SET value = 'x'",
        "DELETE FROM campaign_assumptions",
    ] {
        let error = db
            .with(&raw, move |c| sb_sqlite::run(c, sql, &[]))
            .unwrap_err();
        assert!(error.to_string().contains("append-only"), "{error}");
    }
}

#[test]
fn keeps_one_campaign_s_assumptions_out_of_another_s() {
    let (_dir, _db, store) = storage();
    store.record_assumption(&row()).unwrap();
    let mut other = row();
    other.campaign_id = "c2".into();
    other.value = "landscape".into();
    store.record_assumption(&other).unwrap();
    assert_eq!(values(&store, "c1"), ["portrait"]);
    assert_eq!(values(&store, "c2"), ["landscape"]);
}
