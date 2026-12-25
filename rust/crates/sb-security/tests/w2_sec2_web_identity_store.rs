//! `channels/web/web-identity-store.test.ts`. The runbook cases read `docs/RUNBOOK.md`.

use std::fs;
use std::path::Path;
use std::sync::Once;

use sb_js::json::Value;
use sb_replay::TempDir;
use sb_security::channels::web::web_identity_store::{WebIdentity, WebIdentityStore};
use sb_sqlite::{Db, DbError, Param};

const DAY: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// The store logs refusals and prunes; a logger takes the lines.
fn logger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = TempDir::new().expect("a temporary folder");
        sb_log::create_logger("error", &dir.join("store.log")).expect("a logger");
    });
}

struct Fixture {
    db: Db,
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        logger();
        Self {
            db: Db::spawn().expect("a database thread"),
            dir: TempDir::new().expect("a temporary folder"),
        }
    }

    fn path(&self) -> String {
        self.dir.join("web-identities.db")
    }

    fn open(&self, path: &str) -> WebIdentityStore {
        WebIdentityStore::new(self.db.clone(), Some(path), None).expect("a store")
    }

    /// `new Database(dbPath)`, a job, `close()`.
    fn raw<R: Send + 'static>(
        &self,
        path: &str,
        job: impl FnOnce(&sb_sqlite::Connection) -> Result<R, DbError> + Send + 'static,
    ) -> R {
        let handle = self.db.open(path).expect("a database");
        let out = self.db.with(&handle, job).expect("a query");
        self.db.close(&handle).expect("closed");
        out
    }
}

fn close(store: &WebIdentityStore) {
    store.close().expect("closed");
}

fn issue(store: &WebIdentityStore, preferred: Option<&str>) -> WebIdentity {
    store.issue(preferred).expect("an identity")
}

fn verify(store: &WebIdentityStore, identity: &WebIdentity) -> bool {
    store
        .verify(&identity.profile_id, &identity.profile_token)
        .expect("an answer")
}

fn owner(store: &WebIdentityStore) -> Option<String> {
    store.owner_profile_id().expect("an answer")
}

fn is_owner(store: &WebIdentityStore, id: &str) -> bool {
    store.is_owner(Some(id)).expect("an answer")
}

fn reassign(store: &WebIdentityStore, id: &str) -> Option<String> {
    store.reassign_owner(id).expect("an answer")
}

/// How many descriptors this process holds open on `file`. Linux only, through
/// `/proc/self/fd`; elsewhere 0, as in the original's helper.
fn open_descriptors_on(file: &str) -> usize {
    #[cfg(target_os = "linux")]
    {
        let file = Path::new(file);
        let target = match (file.parent().map(fs::canonicalize), file.file_name()) {
            (Some(Ok(dir)), Some(name)) => dir.join(name),
            _ => file.to_path_buf(),
        };
        let deleted = format!("{} (deleted)", target.display());
        fs::read_dir("/proc/self/fd")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|fd| fs::read_link(fd.path()).ok())
            .filter(|link| *link == target || link.to_string_lossy() == deleted)
            .count()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        0
    }
}

#[test]
fn verifies_issued_tokens_for_the_same_profile() {
    let f = Fixture::new();
    let store = f.open(":memory:");
    let identity = issue(&store, Some("stable-profile"));

    assert!(verify(&store, &identity));
    assert!(
        !store
            .verify(&identity.profile_id, "wrong-token")
            .expect("an answer")
    );

    close(&store);
}

#[test]
fn persists_identities_across_store_restarts() {
    let f = Fixture::new();
    let db_path = f.path();

    let first_store = f.open(&db_path);
    let identity = issue(&first_store, Some("stable-profile"));
    close(&first_store);

    let second_store = f.open(&db_path);
    assert!(verify(&second_store, &identity));
    close(&second_store);
}

#[test]
fn releases_the_file_when_the_database_cannot_be_opened() {
    let f = Fixture::new();
    let db_path = f.path();
    fs::write(&db_path, "this is not a sqlite database").expect("a file");

    assert!(WebIdentityStore::new(f.db.clone(), Some(&db_path), None).is_err());
    assert_eq!(open_descriptors_on(&db_path), 0);
    fs::remove_file(&db_path).expect("unlinked");
}

// ── Ownership on an upgraded database ──

/// An instance that has served two browsers, and whose owner table does not exist yet.
fn upgraded_database(f: &Fixture) -> (String, String, String) {
    let db_path = f.path();
    let before = f.open(&db_path);
    let first = issue(&before, Some("established-owner")).profile_id;
    let second = issue(&before, Some("established-guest")).profile_id;
    close(&before);

    f.raw(&db_path, |c| {
        sb_sqlite::exec(c, "DROP TABLE IF EXISTS web_instance_meta")
    });

    (db_path, first, second)
}

#[test]
fn adopts_the_first_established_identity_as_owner() {
    let f = Fixture::new();
    let (db_path, first, second) = upgraded_database(&f);

    let store = f.open(&db_path);
    assert_eq!(owner(&store), Some(first.clone()));
    assert!(is_owner(&store, &first));
    assert!(!is_owner(&store, &second));
    close(&store);
}

#[test]
fn does_not_let_the_next_newly_issued_identity_claim_the_upgraded_instance() {
    let f = Fixture::new();
    let (db_path, first, _) = upgraded_database(&f);

    let store = f.open(&db_path);
    let newcomer = issue(&store, None);
    assert_ne!(newcomer.profile_id, first);
    assert_eq!(owner(&store), Some(first));
    assert!(!is_owner(&store, &newcomer.profile_id));
    close(&store);
}

#[test]
fn still_leaves_a_never_used_instance_to_its_first_identity() {
    let f = Fixture::new();
    let store = f.open(&f.path());
    assert_eq!(owner(&store), None);
    let first_ever = issue(&store, None);
    assert_eq!(owner(&store), Some(first_ever.profile_id));
    close(&store);
}

// ── Owner reassignment ──

/// The owner's browser lost its storage; the operator's new tab is a guest.
fn instance_with_lost_owner(f: &Fixture) -> (String, String, String) {
    let db_path = f.path();
    let store = f.open(&db_path);
    let lost = issue(&store, Some("the-lost-browser")).profile_id;
    let replacement = issue(&store, Some("the-new-browser")).profile_id;
    assert_eq!(owner(&store), Some(lost.clone()));
    close(&store);
    (db_path, lost, replacement)
}

#[test]
fn the_old_advice_to_delete_the_owner_row_no_longer_recovers_anything() {
    let f = Fixture::new();
    let (db_path, lost, replacement) = instance_with_lost_owner(&f);
    f.raw(&db_path, |c| {
        sb_sqlite::run(
            c,
            "DELETE FROM web_instance_meta WHERE key = 'owner_profile_id'",
            &[],
        )
    });

    // The boot-time adoption puts the unreachable identity straight back.
    let restarted = f.open(&db_path);
    assert_eq!(owner(&restarted), Some(lost));
    assert!(!is_owner(&restarted, &replacement));
    close(&restarted);
}

#[test]
fn reassign_owner_hands_the_instance_to_the_replacement_identity_and_a_restart_keeps_it() {
    let f = Fixture::new();
    let (db_path, lost, replacement) = instance_with_lost_owner(&f);

    let offline = f.open(&db_path);
    assert_eq!(reassign(&offline, &replacement), Some(replacement.clone()));
    assert!(is_owner(&offline, &replacement));
    assert!(!is_owner(&offline, &lost));
    close(&offline);

    // The daemon comes back up: adoption must not undo a deliberate handover.
    let restarted = f.open(&db_path);
    assert_eq!(owner(&restarted), Some(replacement));
    close(&restarted);
}

#[test]
fn refuses_to_hand_the_instance_to_an_identity_it_never_issued() {
    let f = Fixture::new();
    let (db_path, lost, _) = instance_with_lost_owner(&f);
    let store = f.open(&db_path);

    // A typo in the recovery procedure must not brick every owner-only power.
    assert_eq!(
        reassign(&store, "a-profile-that-does-not-exist"),
        Some(lost.clone())
    );
    assert_eq!(reassign(&store, ""), Some(lost.clone()));
    assert_eq!(owner(&store), Some(lost));
    close(&store);
}

fn runbook() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/RUNBOOK.md");
    fs::read_to_string(path).expect("docs/RUNBOOK.md")
}

/// The handover SQL the runbook prints, read out of the runbook itself:
/// `/UPDATE web_instance_meta[\s\S]*?;/`.
fn runbook_handover_sql() -> String {
    let runbook = runbook();
    let printed = runbook
        .find("UPDATE web_instance_meta")
        .and_then(|start| runbook.get(start..))
        .and_then(|rest| rest.split_once(';'))
        .map(|(statement, _)| format!("{statement};"));
    printed.expect("docs/RUNBOOK.md must print the owner handover SQL")
}

/// Runs the printed statement for this id: the number of rows it changed.
fn hand_over(f: &Fixture, db_path: &str, id: &str) -> usize {
    let statement = runbook_handover_sql().replace("<the new profile id>", id);
    f.raw(db_path, move |c| sb_sqlite::run(c, &statement, &[]))
}

#[test]
fn the_sql_the_runbook_prints_has_the_same_effect_as_the_method() {
    let f = Fixture::new();
    let (db_path, _, replacement) = instance_with_lost_owner(&f);
    assert_eq!(hand_over(&f, &db_path, &replacement), 1);

    let restarted = f.open(&db_path);
    assert!(is_owner(&restarted, &replacement));
    close(&restarted);
}

#[test]
fn the_sql_the_runbook_prints_refuses_an_id_this_instance_never_issued() {
    let f = Fixture::new();
    let (db_path, lost, _) = instance_with_lost_owner(&f);

    // Nothing was written, and the operator can SEE that nothing was written.
    assert_eq!(hand_over(&f, &db_path, "typo-not-an-identity"), 0);

    let restarted = f.open(&db_path);
    assert_eq!(owner(&restarted), Some(lost));
    close(&restarted);
}

#[test]
fn the_runbook_tells_the_operator_to_check_that_the_handover_applied() {
    // A refusal the operator cannot see is a refusal that will be missed.
    assert!(runbook().contains("changes()"));
}

#[test]
fn the_runbook_tells_the_operator_not_to_delete_the_owner_row() {
    let runbook = runbook();
    assert!(runbook.contains("NOT deleting the owner row"));
    assert!(runbook.contains("reassignOwner"));
}

// ── Abandoned identities ──

#[test]
fn prunes_an_abandoned_guest_at_boot_keeping_it_issued_but_unusable() {
    let f = Fixture::new();
    let db_path = f.path();
    let first = f.open(&db_path);
    let instance_owner = issue(&first, None);
    let abandoned = issue(&first, None);
    let active = issue(&first, None);
    let presented = issue(&first, None);
    first.mark_messaged(&active.profile_id).expect("marked");
    close(&first);
    let now = sb_rt::date_now();
    let seen = presented.profile_id.clone();
    f.raw(&db_path, move |c| {
        sb_sqlite::run(
            c,
            "UPDATE web_identities SET updated_at = ?",
            &[Value::Number(now - 60.0 * DAY)],
        )?;
        sb_sqlite::run(
            c,
            "UPDATE web_identities SET last_seen_at = ? WHERE profile_id = ?",
            &[Value::Number(now - DAY), Value::from(seen.as_str())],
        )
    });

    let store = f.open(&db_path);
    // Only the guest that never sent a message and was not presented lately.
    assert!(!verify(&store, &abandoned));
    for kept in [&instance_owner, &active, &presented] {
        assert!(verify(&store, kept));
    }
    // Still issued: whatever it owned stays private, and the instance stays shared.
    assert!(store.has(&abandoned.profile_id).expect("an answer"));
    assert_eq!(store.count().expect("a count"), 4.0);
    // Never registered again, by the legacy path or as the owner.
    assert_ne!(
        issue(&store, Some(&abandoned.profile_id)).profile_id,
        abandoned.profile_id
    );
    assert_eq!(
        reassign(&store, &abandoned.profile_id),
        Some(instance_owner.profile_id)
    );
    close(&store);
}

#[test]
fn never_prunes_the_owner_or_an_identity_that_predates_activity_tracking() {
    let f = Fixture::new();
    let db_path = f.path();
    // An instance from before activity tracking: nobody can say what these identities did.
    f.raw(&db_path, |c| {
        sb_sqlite::exec(
            c,
            "CREATE TABLE web_identities (
      profile_id TEXT PRIMARY KEY, token_hash BLOB NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL)",
        )?;
        for (id, at) in [("legacy-owner", 1.0), ("legacy-guest", 2.0)] {
            sb_sqlite::run_bound(
                c,
                "INSERT INTO web_identities (profile_id, token_hash, created_at, updated_at) VALUES (?, ?, ?, ?)",
                &[
                    Param::Value(&Value::from(id)),
                    Param::Blob(&[0; 32]),
                    Param::Value(&Value::Number(at)),
                    Param::Value(&Value::Number(at)),
                ],
            )?;
        }
        Ok(())
    });

    let store = WebIdentityStore::new(f.db.clone(), Some(&db_path), Some(0.0)).expect("a store");
    assert_eq!(owner(&store).as_deref(), Some("legacy-owner"));
    let fresh = issue(&store, None);
    // Only the identity issued (and abandoned) since tracking began.
    let pruned = store
        .prune_abandoned(Some(sb_rt::date_now() + DAY))
        .expect("pruned");
    assert_eq!(pruned, 1.0);
    assert!(!verify(&store, &fresh));
    let live: Vec<String> = f.raw(&db_path, |c| {
        let rows = sb_sqlite::all(
            c,
            "SELECT profile_id FROM web_identities ORDER BY profile_id",
            &[],
        )?;
        Ok(rows
            .iter()
            .filter_map(|row| row.get("profile_id"))
            .filter_map(Value::as_str)
            .map(|id| id.to_string_lossy())
            .collect())
    });
    assert_eq!(live, ["legacy-guest", "legacy-owner"]);
    close(&store);
}
