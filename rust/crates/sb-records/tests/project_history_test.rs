//! The cases of `src/history/project-history.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

mod common;
#[path = "rec1_common/history.rs"]
mod history;
mod rec1_common;
#[path = "rec1_common/storage.rs"]
mod storage;

use std::rc::Rc;

use history::*;
use sb_js::JsString;
use sb_records::history::project_history::{
    ProjectHistoryError, ProjectHistoryEvent, ProjectHistoryOwner, ProjectHistoryStore,
    ReadProjectHistoryQuery, get_project_history_store, is_project_history_event_id,
    new_project_history_event_id, normalize_project_history_owner,
};
use storage::*;

fn store(t: &Fresh) -> ProjectHistoryStore {
    ProjectHistoryStore::new(Rc::clone(&t.storage))
}

fn record(store: &ProjectHistoryStore, text: &str) -> ProjectHistoryEvent {
    store.record(&input(text)).unwrap()
}

fn refusal(store: &ProjectHistoryStore, text: &str) -> String {
    store.record(&input(text)).unwrap_err().to_string()
}

fn get(store: &ProjectHistoryStore, id: &str, viewer: Option<&str>) -> Option<ProjectHistoryEvent> {
    store.get(id, viewer).unwrap()
}

fn text(value: &str) -> Option<JsString> {
    Some(value.into())
}

#[test]
fn survives_a_restart_and_a_second_identity_sees_neither_event() {
    let t = fresh();
    let writer = store(&t);
    let decision = record(
        &writer,
        r#"{"kind":"decision","projectId":"WidgetShop","summary":"Approved the shadow promotion of the jump-tuning artifact",
            "owner":{"scope":"user","userId":"alice","profileId":"profile-alice"},
            "version":{"campaignRevision":"rev-41","commitSha":"a1b2c3d4e5f6a7b8"},
            "payload":{"verdict":"ok","gate":"unity_playthrough","decidedBy":"alice"}}"#,
    );
    let delivery = record(
        &writer,
        r#"{"kind":"delivery","projectId":"WidgetShop","summary":"Build 41 delivered",
            "owner":{"scope":"user","userId":"alice"},
            "version":{"campaignRevision":"rev-41","commitSha":"A1B2C3D4E5F6A7B8"},
            "payload":{"verdict":"ok","placeholders":3}}"#,
    );
    assert!(is_project_history_event_id(&decision.id));
    t.storage.close().unwrap();

    let second = storage_at(&t.dir, &t.file);
    second.initialize().unwrap();
    let reader = ProjectHistoryStore::new(Rc::clone(&second));
    let mine = reader.list(&ask(Some("alice"), Some(10.0))).unwrap();
    assert_eq!(ids(&mine), [delivery.id.clone(), decision.id.clone()]);

    let recalled = get(&reader, &decision.id, Some("alice")).unwrap();
    assert_eq!(recalled.kind, JsString::from("decision"));
    assert!(
        recalled
            .summary
            .to_string_lossy()
            .contains("shadow promotion")
    );
    assert_eq!(recalled.version.campaign_revision, text("rev-41"));
    assert_eq!(recalled.version.commit_sha, text("a1b2c3d4e5f6a7b8"));
    assert_eq!(
        recalled.owner,
        ProjectHistoryOwner {
            scope: "user".into(),
            user_id: text("alice"),
            profile_id: text("profile-alice"),
            shared_with: None,
        }
    );
    let payload = input(r#"{"verdict":"ok","gate":"unity_playthrough","decidedBy":"alice"}"#);
    assert_eq!(Some(&recalled.payload), payload.as_object());
    assert!(recalled.recorded_at > 0.0);
    let build = get(&reader, &delivery.id, Some("alice")).unwrap();
    assert_eq!(build.version.commit_sha, text("a1b2c3d4e5f6a7b8"));
    assert_eq!(build.version.campaign_revision, text("rev-41"));

    assert!(
        reader
            .list(&ask(Some("bob"), Some(10.0)))
            .unwrap()
            .is_empty()
    );
    assert_eq!(get(&reader, &decision.id, Some("bob")), None);
    assert_eq!(get(&reader, &delivery.id, Some("bob")), None);
    assert!(reader.list(&ask(None, Some(10.0))).unwrap().is_empty());
    second.close().unwrap();
}

#[test]
fn applies_the_owner_gate_before_the_limit() {
    let t = fresh();
    let store = store(&t);
    let mine = record(
        &store,
        r#"{"kind":"milestone","projectId":"P","summary":"alice milestone","owner":{"scope":"user","userId":"alice"}}"#,
    );
    for i in 0..5 {
        record(
            &store,
            &format!(
                r#"{{"kind":"milestone","projectId":"P","summary":"bob milestone {i}","owner":{{"scope":"user","userId":"bob"}}}}"#
            ),
        );
    }
    let page = store.list(&ask(Some("alice"), Some(3.0))).unwrap();
    assert_eq!(ids(&page), [mine.id]);
}

#[test]
fn shows_shared_to_everyone_and_shared_with_only_to_the_named_identity() {
    let t = fresh();
    let store = store(&t);
    let shared = record(
        &store,
        r#"{"kind":"milestone","projectId":"P","summary":"campaign shipped","owner":{"scope":"shared"}}"#,
    );
    let with_bob = record(
        &store,
        r#"{"kind":"decision","projectId":"P","summary":"alice let bob see this","owner":{"scope":"user","userId":"alice","sharedWith":["bob"]}}"#,
    );
    assert_eq!(
        ids(&list(&store, Some("carol"))),
        std::slice::from_ref(&shared.id)
    );
    assert_eq!(
        ids(&list(&store, Some("bob"))),
        [with_bob.id.clone(), shared.id]
    );
    assert!(get(&store, &with_bob.id, Some("bob")).is_some());
    assert_eq!(get(&store, &with_bob.id, Some("carol")), None);
    assert_eq!(get(&store, &with_bob.id, Some("bo")), None);
}

#[test]
fn matches_the_portals_profile_id_as_well_as_the_user_id() {
    let t = fresh();
    let store = store(&t);
    let event = record(
        &store,
        r#"{"kind":"decision","projectId":"P","summary":"decided in the portal","owner":{"scope":"user","profileId":"profile-7"}}"#,
    );
    assert!(get(&store, &event.id, Some("profile-7")).is_some());
    assert_eq!(get(&store, &event.id, Some("profile-8")), None);
}

#[test]
fn stores_an_unattributable_event_but_shows_it_to_nobody() {
    let t = fresh();
    let store = store(&t);
    let orphan = record(
        &store,
        r#"{"kind":"decision","projectId":"P","summary":"somebody approved something","owner":{"scope":"user","sharedWith":["bob"]}}"#,
    );
    assert_eq!(
        orphan.owner,
        ProjectHistoryOwner {
            scope: "unknown".into(),
            ..Default::default()
        }
    );
    let scope = column(
        &t.file,
        &format!(
            "SELECT owner_scope FROM project_history WHERE id = '{}'",
            orphan.id
        ),
        "owner_scope",
    );
    assert_eq!(scope, ["unknown"]);
    for viewer in [Some("alice"), Some("bob"), None] {
        assert_eq!(get(&store, &orphan.id, viewer), None);
    }
    assert!(list(&store, Some("alice")).is_empty());
    assert!(list(&store, None).is_empty());
}

#[test]
fn filters_by_project_and_kind_alongside_the_owner_gate() {
    let t = fresh();
    let store = store(&t);
    let of = |kind: &str, project: &str, sha: &str| {
        record(
            &store,
            &format!(
                r#"{{"kind":"{kind}","projectId":"{project}","summary":"{project} {kind}","owner":{{"scope":"user","userId":"alice"}}{sha}}}"#
            ),
        )
    };
    let sha = r#","version":{"commitSha":"abcdef1234567"}"#;
    let build = of("delivery", "alpha", sha);
    of("delivery", "beta", sha);
    of("milestone", "alpha", "");
    let page = store
        .list(&ReadProjectHistoryQuery {
            project_id: Some("alpha".into()),
            kinds: Some(vec!["delivery".into()]),
            ..ask(Some("alice"), None)
        })
        .unwrap();
    assert_eq!(ids(&page), [build.id]);
}

#[test]
fn never_overwrites_a_recorded_event() {
    let t = fresh();
    let store = store(&t);
    let first = record(
        &store,
        r#"{"kind":"decision","projectId":"P","summary":"the original","owner":{"scope":"user","userId":"alice"},"payload":{"verdict":"ok"}}"#,
    );
    let again = refusal(
        &store,
        &format!(
            r#"{{"kind":"decision","projectId":"P","summary":"a rewrite","owner":{{"scope":"user","userId":"alice"}},"payload":{{"verdict":"fail"}},"id":"{}"}}"#,
            first.id
        ),
    );
    assert!(again.contains("append-only"), "{again}");
    let kept = get(&store, &first.id, Some("alice")).unwrap();
    assert_eq!(kept.summary, JsString::from("the original"));
    assert_eq!(
        Some(&kept.payload),
        input(r#"{"verdict":"ok"}"#).as_object()
    );
}

fn milestone(summary: &str, recorded_at: u64) -> String {
    format!(
        r#"{{"kind":"milestone","projectId":"P","summary":"{summary}","owner":{{"scope":"shared"}},"recordedAt":{recorded_at}}}"#
    )
}

#[test]
fn keeps_time_moving_forward_when_the_wall_clock_goes_backwards_across_a_restart_too() {
    let t = fresh();
    let writer = store(&t);
    let anchor = record(&writer, &milestone("anchor", 2_000_000));
    let after_step = record(&writer, &milestone("clock stepped back", 1_000));
    assert!(after_step.recorded_at > anchor.recorded_at);
    t.storage.close().unwrap();
    let second = storage_at(&t.dir, &t.file);
    second.initialize().unwrap();
    let reopened = ProjectHistoryStore::new(Rc::clone(&second));
    let after = record(
        &reopened,
        &milestone("recorded after the restart with a stale clock", 5),
    );
    assert!(after.recorded_at > after_step.recorded_at);
    assert_eq!(list(&reopened, Some("anyone"))[0].id, after.id);
    second.close().unwrap();
}

#[test]
fn refuses_a_delivery_that_names_no_version() {
    let t = fresh();
    let store = store(&t);
    let error = refusal(
        &store,
        r#"{"kind":"delivery","projectId":"P","summary":"a build with no build","owner":{"scope":"shared"}}"#,
    );
    assert!(error.contains("must name the version"), "{error}");
    record(
        &store,
        r#"{"kind":"decision","projectId":"P","summary":"ok","owner":{"scope":"shared"}}"#,
    );
}

#[test]
fn refuses_junk() {
    let t = fresh();
    let store = store(&t);
    let junk = |fields: &str, expected: &str| {
        let base = r#""projectId":"P","summary":"s","owner":{"scope":"shared"}"#;
        // A later key of the same name replaces the earlier, as the spread does.
        let error = refusal(&store, &format!("{{{base},{fields}}}"));
        assert!(error.contains(expected), "{error}");
    };
    junk(r#""kind":"gossip""#, "Unknown project history kind");
    junk(
        r#""kind":"decision","projectId":"  ""#,
        "projectId is required",
    );
    junk(r#""kind":"decision","summary":" ""#, "summary is required");
    junk(
        r#""kind":"decision","version":{"commitSha":"not-a-sha"}"#,
        "is not a commit sha",
    );
    junk(
        r#""kind":"decision","owner":{"scope":"user","userId":"a,b"}"#,
        "must not contain a comma",
    );
    junk(
        r#""kind":"decision","id":"nope""#,
        "not a project history event id",
    );
}

#[test]
fn validates_an_event_id_without_touching_storage() {
    let id = new_project_history_event_id("delivery", None).unwrap();
    assert!(is_project_history_event_id(&id));
    assert!(!is_project_history_event_id("hist_delivery_abc_1234"));
    assert!(!is_project_history_event_id("../../etc/passwd"));
    // The original also passes a number; the port's argument is text.
}

#[test]
fn normalizes_ownership_an_identity_less_user_owner_becomes_unknown() {
    let of = |text: &str| normalize_project_history_owner(&input(text));
    assert_eq!(
        of(r#"{"scope":"user","userId":"  "}"#).unwrap(),
        ProjectHistoryOwner {
            scope: "unknown".into(),
            ..Default::default()
        }
    );
    assert_eq!(
        of(r#"{"scope":"user","userId":" alice "}"#).unwrap(),
        ProjectHistoryOwner {
            scope: "user".into(),
            user_id: text("alice"),
            ..Default::default()
        }
    );
    let error: ProjectHistoryError = of(r#"{"scope":"nobody"}"#).unwrap_err();
    assert!(error.to_string().contains("owner.scope"));
}

/// The original compares the two stores for identity. The port's store holds nothing but
/// the storage and its clock, so what is checked is that two of them share that clock.
#[test]
fn shares_one_store_and_one_monotonic_clock_per_storage_connection() {
    let t = fresh();
    let one = get_project_history_store(&t.storage);
    let two = get_project_history_store(&t.storage);
    let first = record(&one, &milestone("one", 100));
    let second = record(&two, &milestone("two", 1));
    let third = record(&one, &milestone("one again", 1));
    assert!(second.recorded_at > first.recorded_at);
    assert!(third.recorded_at > second.recorded_at);
}

#[test]
fn adds_the_history_columns_to_a_database_with_an_older_table() {
    let t = unopened();
    exec(
        &t.file,
        "CREATE TABLE project_history (id TEXT PRIMARY KEY, kind TEXT NOT NULL, project_id TEXT NOT NULL,
         summary TEXT NOT NULL, payload TEXT NOT NULL, recorded_at INTEGER NOT NULL);
         INSERT INTO project_history (id, kind, project_id, summary, payload, recorded_at)
         VALUES ('hist_decision_kfz1a2_deadbeef', 'decision', 'P', 'an old row', '{}', 1234)",
    );
    t.storage.initialize().unwrap();
    let columns = column(&t.file, "PRAGMA table_info(project_history)", "name");
    for name in [
        "owner_scope",
        "owner_user_id",
        "owner_profile_id",
        "shared_with",
        "campaign_revision",
        "commit_sha",
    ] {
        assert!(columns.iter().any(|c| c == name), "{name}");
    }
    let store = store(&t);
    let event = record(
        &store,
        r#"{"kind":"delivery","projectId":"P","summary":"post-migration build","owner":{"scope":"user","userId":"alice"},"version":{"commitSha":"0123456789abc"}}"#,
    );
    let read = get(&store, &event.id, Some("alice")).unwrap();
    assert_eq!(read.version.commit_sha, text("0123456789abc"));
    assert_eq!(
        get(&store, "hist_decision_kfz1a2_deadbeef", Some("alice")),
        None
    );
    assert!(event.recorded_at > 1234.0);
}

const MAGNITUDES: [f64; 6] = [
    1.0,
    2_000_000.0,
    60_466_175.0,
    60_466_176.0,
    1_700_000_000_000.0,
    4_000_000_000_000_000.0,
];

#[test]
fn mints_ids_the_validator_accepts_at_every_magnitude() {
    for recorded_at in MAGNITUDES {
        for kind in ["decision", "delivery", "milestone"] {
            let id = new_project_history_event_id(kind, Some(recorded_at)).unwrap();
            assert!(
                is_project_history_event_id(&id),
                "{kind} @ {recorded_at} -> {id}"
            );
        }
    }
}

#[test]
fn stores_and_reads_back_an_event_at_any_of_those_clocks() {
    for recorded_at in MAGNITUDES {
        let t = fresh();
        let store = store(&t);
        let event = record(
            &store,
            &format!(
                r#"{{"kind":"decision","projectId":"WidgetShop","summary":"recorded at {recorded_at}","owner":{{"scope":"user","userId":"alice"}},"payload":{{}},"recordedAt":{recorded_at}}}"#
            ),
        );
        assert!(is_project_history_event_id(&event.id), "{}", event.id);
        assert!(ids(&list(&store, Some("alice"))).contains(&event.id));
        let read = get(&store, &event.id, Some("alice")).unwrap();
        assert_eq!(
            read.summary,
            JsString::from(format!("recorded at {recorded_at}").as_str())
        );
    }
}

#[test]
fn ids_stay_sortable_by_their_timestamp_component() {
    let stamp = |at| {
        let id = new_project_history_event_id("decision", Some(at)).unwrap();
        id.split('_').nth(2).unwrap().to_owned()
    };
    let earlier = stamp(2_000_000.0);
    let later = stamp(1_700_000_000_000.0);
    assert_eq!(sb_js::len16(&earlier), sb_js::len16(&later));
    assert!(earlier < later);
}
