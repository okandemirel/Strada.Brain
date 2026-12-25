//! `channels/hub/owner-store.test.ts`. The port has no `load()`: the map is built from
//! `load_entries()`. The original's spies on `load` change nothing `bind` reads.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use common::*;
use sb_channels::channels::hub::owner_store::{
    HUB_OWNERS_DB_FILE, HUB_OWNERS_LEGACY_FILE, HUB_OWNERS_MIGRATED_SUFFIX, HubOwnerStore,
};
use sb_replay::TempDir;

const SLACK_CHAT: &str = "C123:1700000000.000100";
const TELEGRAM_CHAT: &str = "222333";

struct Fixture {
    _turn: MutexGuard<'static, ()>,
    _dir: TempDir,
    db_path: PathBuf,
    legacy_path: PathBuf,
}

fn fixture() -> Fixture {
    let turn = serial();
    reset_events();
    let dir = TempDir::new().unwrap();
    let root = PathBuf::from(dir.path());
    Fixture {
        _turn: turn,
        _dir: dir,
        db_path: root.join(HUB_OWNERS_DB_FILE),
        legacy_path: root.join(HUB_OWNERS_LEGACY_FILE),
    }
}

impl Fixture {
    fn store(&self) -> HubOwnerStore {
        HubOwnerStore::new(self.db_path.to_string_lossy().into_owned())
    }

    fn migrated_path(&self) -> PathBuf {
        PathBuf::from(format!(
            "{}{HUB_OWNERS_MIGRATED_SUFFIX}",
            self.legacy_path.to_string_lossy()
        ))
    }
}

fn load(store: &HubOwnerStore) -> BTreeMap<String, String> {
    store
        .load_entries()
        .into_iter()
        .map(|e| (e.chat_id, e.channel_type))
        .collect()
}

fn warnings() -> Vec<String> {
    events_starting("log warn ")
}

fn warned(word: &str, path: &Path) {
    let path = quoted(&path.to_string_lossy());
    let found = warnings();
    assert!(
        found
            .iter()
            .any(|line| line.to_lowercase().contains(word)
                && line.contains(&format!("\"path\":{path}"))),
        "{found:?}"
    );
}

#[test]
fn never_rewrites_a_chat_it_was_not_asked_to_change_even_from_a_stale_view() {
    let f = fixture();
    let (a, b) = (f.store(), f.store());
    a.bind(SLACK_CHAT, "slack");
    assert_eq!(load(&a)[SLACK_CHAT], "slack");
    b.bind(SLACK_CHAT, "telegram");
    a.bind(TELEGRAM_CHAT, "telegram");
    let on_disk = load(&f.store());
    assert_eq!(on_disk[SLACK_CHAT], "telegram");
    assert_eq!(on_disk[TELEGRAM_CHAT], "telegram");
}

#[test]
fn keeps_both_bindings_when_two_stores_write_from_the_same_stale_view() {
    let f = fixture();
    let (a, b) = (f.store(), f.store());
    a.bind(SLACK_CHAT, "slack");
    b.bind(TELEGRAM_CHAT, "telegram");
    let on_disk = load(&f.store());
    assert_eq!(on_disk[SLACK_CHAT], "slack");
    assert_eq!(on_disk[TELEGRAM_CHAT], "telegram");
    assert_eq!(on_disk.len(), 2);
}

#[test]
fn round_trips_bindings_and_lets_a_rebind_replace_one_without_touching_the_others() {
    let f = fixture();
    let writer = f.store();
    writer.bind(SLACK_CHAT, "slack");
    writer.bind(TELEGRAM_CHAT, "telegram");
    writer.bind(SLACK_CHAT, "web");
    let on_disk = load(&f.store());
    assert_eq!(on_disk[SLACK_CHAT], "web");
    assert_eq!(on_disk[TELEGRAM_CHAT], "telegram");
    assert_eq!(on_disk.len(), 2);
    assert!(warnings().is_empty(), "{:?}", warnings());
}

#[test]
fn imports_an_existing_hub_owners_json_once_and_keeps_it_as_migrated() {
    let f = fixture();
    let legacy = obj([
        ("version", sb_replay::number(1.0)),
        (
            "owners",
            obj([
                (SLACK_CHAT, text("slack")),
                (TELEGRAM_CHAT, text("telegram")),
                ("", text("web")),
                ("bad", sb_replay::number(7.0)),
            ]),
        ),
    ]);
    std::fs::write(&f.legacy_path, js(&legacy)).unwrap();

    let migrated = load(&f.store());
    assert_eq!(migrated[SLACK_CHAT], "slack");
    assert_eq!(migrated[TELEGRAM_CHAT], "telegram");
    assert_eq!(migrated.len(), 2);
    assert!(!f.legacy_path.exists());
    assert!(f.migrated_path().exists());
    let kept = sb_js::json::parse(&std::fs::read_to_string(f.migrated_path()).unwrap()).unwrap();
    assert_eq!(
        str_of(kept.get("owners").unwrap(), SLACK_CHAT).as_deref(),
        Some("slack")
    );

    f.store().bind(SLACK_CHAT, "telegram");
    assert_eq!(load(&f.store())[SLACK_CHAT], "telegram");
}

#[test]
fn lets_a_database_row_win_over_the_legacy_file_for_the_same_chat() {
    let f = fixture();
    f.store().bind(SLACK_CHAT, "telegram");
    let legacy = obj([
        ("version", sb_replay::number(1.0)),
        ("owners", obj([(SLACK_CHAT, text("slack"))])),
    ]);
    std::fs::write(&f.legacy_path, js(&legacy)).unwrap();
    assert_eq!(load(&f.store())[SLACK_CHAT], "telegram");
}

#[test]
fn tolerates_a_corrupt_legacy_file_it_is_left_in_place_and_the_store_still_works() {
    let f = fixture();
    std::fs::write(&f.legacy_path, "{not json").unwrap();
    let store = f.store();
    assert!(load(&store).is_empty());
    warned("corrupt", &f.legacy_path);
    assert!(f.legacy_path.exists());
    store.bind(SLACK_CHAT, "slack");
    assert_eq!(load(&f.store())[SLACK_CHAT], "slack");
}

#[test]
fn degrades_to_a_no_op_instead_of_throwing_when_the_database_cannot_be_opened() {
    let f = fixture();
    std::fs::write(&f.db_path, "this is not a sqlite database").unwrap();
    let store = f.store();
    store.bind(SLACK_CHAT, "slack");
    assert!(load(&store).is_empty());
    warned("unavailable", &f.db_path);
    assert_eq!(open_descriptors_on(&f.db_path), 0);
}

#[test]
fn defaults_to_the_strada_home() {
    let home = TempDir::new().unwrap();
    let home = PathBuf::from(home.path());
    in_child(
        "defaults_to_the_strada_home",
        &[("STRADA_HOME", &home)],
        &[],
        || {
            let home = std::env::var("STRADA_HOME").unwrap();
            assert_eq!(
                HubOwnerStore::default_path(),
                Path::new(&home).join(HUB_OWNERS_DB_FILE).to_string_lossy()
            );
        },
    );
}
