//! `dashboard/project-history-routes.test.ts`, over a real `DaemonStorage`. Where the original
//! watches or breaks a storage method, the storage is closed: a query would then answer 500.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web2_ws_support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::history::project_history::{ProjectHistoryEvent, ProjectHistoryStore};
use sb_replay::TempDir;
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_web::channels::web::transport::http::Server;
use sb_web::dashboard::project_history_routes::{
    PROJECT_HISTORY_ROUTE_PREFIX as PREFIX, handle_project_history_routes,
};
use sb_web::dashboard::server_types::RouteContext;

use common::web::Reply;
use w10_web2_ws_support::{DECLINED, parsed, request, route, route_context, text_of};

// ─── the doubles ─────────────────────────────────────────────────────────────

/// It verifies a pair. `alice` is the instance owner; the rest are guests.
struct Identities;

const ISSUED: [&str; 4] = ["alice", "bob", "profile-7", "profile-8"];

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, AppError> {
        Ok(ISSUED.contains(&profile_id) && profile_token == format!("token-{profile_id}"))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Ok(Some("alice".into()))
    }
    fn has(&self, profile_id: &str) -> Result<bool, AppError> {
        Ok(ISSUED.contains(&profile_id))
    }
    fn count(&self) -> Result<f64, AppError> {
        Ok(ISSUED.len() as f64)
    }
}

/// An identity store that cannot be read.
struct Broken;

impl Broken {
    fn boom<T>() -> Result<T, AppError> {
        Err(AppError::new(
            "SQLITE_CORRUPT: database disk image is malformed",
        ))
    }
}

impl InstanceIdentityStoreView for Broken {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        Self::boom()
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Self::boom()
    }
    fn has(&self, _: &str) -> Result<bool, AppError> {
        Self::boom()
    }
    fn count(&self) -> Result<f64, AppError> {
        Self::boom()
    }
}

// ─── the fixtures ────────────────────────────────────────────────────────────

struct Stored {
    storage: Rc<DaemonStorage>,
    temp: TempDir,
}

fn storage() -> Stored {
    let temp = TempDir::new().unwrap();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(DaemonStorage::new(db, temp.join("daemon.db")));
    storage.initialize().unwrap();
    Stored { storage, temp }
}

fn record(store: &ProjectHistoryStore, input: &str) -> ProjectHistoryEvent {
    store.record(&json::parse(input).unwrap()).unwrap()
}

/// One alice decision, one alice build and one bob milestone.
struct Fixture {
    storage: Rc<DaemonStorage>,
    _temp: TempDir,
    alice: ProjectHistoryEvent,
    build: ProjectHistoryEvent,
    bob: ProjectHistoryEvent,
}

fn fixture() -> Fixture {
    let Stored { storage, temp } = storage();
    let store = ProjectHistoryStore::new(storage.clone());
    let alice = record(
        &store,
        r#"{"kind":"decision","projectId":"WidgetShop","summary":"Approved build 41","owner":{"scope":"user","userId":"alice"},"version":{"campaignRevision":"rev-41","commitSha":"a1b2c3d4e5f6"},"payload":{"verdict":"ok"}}"#,
    );
    let build = record(
        &store,
        r#"{"kind":"delivery","projectId":"WidgetShop","summary":"Build 41 delivered","owner":{"scope":"user","userId":"alice"},"version":{"campaignRevision":"rev-41","commitSha":"a1b2c3d4e5f6"}}"#,
    );
    let bob = record(
        &store,
        r#"{"kind":"milestone","projectId":"WidgetShop","summary":"bob's milestone","owner":{"scope":"user","userId":"bob"}}"#,
    );
    Fixture {
        storage,
        _temp: temp,
        alice,
        build,
        bob,
    }
}

fn context(storage: Option<&Rc<DaemonStorage>>) -> RouteContext {
    let mut ctx = route_context();
    ctx.daemon_storage = storage.cloned();
    ctx
}

fn server(storage: Option<&Rc<DaemonStorage>>) -> Server {
    let ctx = context(storage);
    route(move |exchange| {
        handle_project_history_routes(&exchange.req.url, &exchange.req.method, exchange, &ctx)
    })
}

/// The headers a browser holding `profile` sends.
fn as_profile(profile: &str) -> Vec<(&'static str, String)> {
    vec![
        ("x-strada-profile-id", profile.to_owned()),
        ("x-strada-profile-token", format!("token-{profile}")),
    ]
}

async fn get(server: &Server, url: &str, headers: &[(&'static str, String)]) -> Reply {
    let headers: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
    request(server, "GET", url, &headers).await
}

fn run(test: impl Future<Output = ()> + 'static) {
    set_instance_identity_store(Some(Rc::new(Identities)));
    sb_rt::run(test).unwrap();
    set_instance_identity_store(None);
}

fn events(reply: &Reply) -> Vec<Value> {
    match parsed(reply).get("events") {
        Some(Value::Array(events)) => events.clone(),
        _ => panic!("{}", reply.text()),
    }
}

fn ids(reply: &Reply) -> Vec<String> {
    events(reply).iter().map(|e| text_of(e, "id")).collect()
}

fn body_has(reply: &Reply, json_text: &str, path: &[&str]) {
    let mut value = parsed(reply);
    for key in path {
        value = value.get(key).unwrap().clone();
    }
    assert_eq!(value, json::parse(json_text).unwrap());
}

// ─── routing ─────────────────────────────────────────────────────────────────

#[test]
fn declines_urls_that_are_not_the_history_surface() {
    run(async {
        let server = server(None);
        for url in [
            "/api/workspace/tree",
            "/api/workspace/historyx",
            "/api/canvas",
            "/api/workspace",
        ] {
            assert_eq!(get(&server, url, &[]).await.status, DECLINED, "{url}");
        }
    });
}

#[test]
fn is_read_only_any_other_method_is_405() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        for method in ["POST", "DELETE", "PUT"] {
            let reply = request(&server, method, PREFIX, &[]).await;
            assert_eq!(reply.status, 405, "{method}");
        }
    });
}

#[test]
fn a_deeper_path_under_the_prefix_is_404() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        let url = format!("{PREFIX}/{}/payload", f.alice.id);
        assert_eq!(get(&server, &url, &[]).await.status, 404);
    });
}

#[test]
fn answers_503_when_the_daemon_storage_is_not_there() {
    run(async {
        let reply = get(&server(None), PREFIX, &[]).await;
        assert_eq!(reply.status, 503);
        assert!(text_of(&parsed(&reply), "error").contains("unavailable"));
    });
}

// ─── the newest events for the caller ────────────────────────────────────────

#[test]
fn returns_the_callers_own_events_newest_first_and_nobody_elses() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        let reply = get(&server, &format!("{PREFIX}?limit=10"), &as_profile("alice")).await;
        assert_eq!(reply.status, 200);
        assert_eq!(text_of(&parsed(&reply), "viewer"), "alice");
        assert_eq!(ids(&reply), [f.build.id.clone(), f.alice.id.clone()]);
        body_has(&reply, "2", &["count"]);
        let older = events(&reply)[1].clone();
        assert_eq!(
            older.get("version").unwrap(),
            &json::parse(r#"{"campaignRevision":"rev-41","commitSha":"a1b2c3d4e5f6"}"#).unwrap()
        );
        assert_eq!(
            older.get("owner").unwrap(),
            &json::parse(r#"{"scope":"user","userId":"alice"}"#).unwrap()
        );
        assert!(reply.header("Cache-Control").unwrap().contains("no-store"));

        let as_bob = get(&server, PREFIX, &as_profile("bob")).await;
        assert_eq!(ids(&as_bob), std::slice::from_ref(&f.bob.id));
    });
}

#[test]
fn accepts_the_portals_profile_id_as_the_viewer_alias() {
    run(async {
        let stored = storage();
        let event = record(
            &ProjectHistoryStore::new(stored.storage.clone()),
            r#"{"kind":"decision","projectId":"P","summary":"decided in the portal","owner":{"scope":"user","profileId":"profile-7"}}"#,
        );
        let server = server(Some(&stored.storage));
        let mine = get(&server, PREFIX, &as_profile("profile-7")).await;
        assert_eq!(ids(&mine), [event.id]);
        let other = get(&server, PREFIX, &as_profile("profile-8")).await;
        assert!(events(&other).is_empty());
        drop(stored.temp);
    });
}

#[test]
fn filters_by_kind_and_project_and_refuses_an_unknown_kind() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        let alice = as_profile("alice");
        let ok = get(
            &server,
            &format!("{PREFIX}?kind=delivery&project=WidgetShop"),
            &alice,
        )
        .await;
        assert_eq!(ids(&ok), std::slice::from_ref(&f.build.id));

        let other = get(&server, &format!("{PREFIX}?project=SomethingElse"), &alice).await;
        assert!(events(&other).is_empty());

        let bad = get(&server, &format!("{PREFIX}?kind=gossip"), &alice).await;
        assert_eq!(bad.status, 400);
        assert!(text_of(&parsed(&bad), "error").contains("Unknown history kind"));
    });
}

#[test]
fn clamps_the_limit_instead_of_trusting_it() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        for (query, limit) in [
            ("", "50"),
            ("?limit=1000000", "500"),
            ("?limit=-3", "50"),
            ("?limit=nonsense", "50"),
        ] {
            let reply = get(&server, &format!("{PREFIX}{query}"), &as_profile("alice")).await;
            body_has(&reply, limit, &["limit"]);
        }
    });
}

#[test]
fn refuses_a_viewer_named_in_the_query_string_and_leaks_nothing() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        for url in [
            format!("{PREFIX}?viewer=alice"),
            format!("{PREFIX}?profileId=alice"),
            format!("{PREFIX}?userId=alice"),
            format!("{PREFIX}/{}?viewer=alice", f.alice.id),
        ] {
            let reply = get(&server, &url, &[]).await;
            assert_eq!(reply.status, 403, "{url}");
            assert!(!reply.text().contains("Approved build 41"), "{url}");
        }
    });
}

#[test]
fn refuses_a_guest_naming_the_owner_even_though_the_guest_is_verified() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        let reply = get(
            &server,
            &format!("{PREFIX}?viewer=alice"),
            &as_profile("bob"),
        )
        .await;
        assert_eq!(reply.status, 403);
        assert_eq!(text_of(&parsed(&reply), "code"), "deny:claimed-viewer");
        assert!(!reply.text().contains("Approved build 41"));
    });
}

#[test]
fn allows_a_viewer_parameter_that_names_the_callers_own_verified_identity() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        let reply = get(
            &server,
            &format!("{PREFIX}?viewer=alice"),
            &as_profile("alice"),
        )
        .await;
        assert_eq!(reply.status, 200);
        assert_eq!(ids(&reply), [f.build.id.clone(), f.alice.id.clone()]);
    });
}

#[test]
fn gives_a_caller_that_proves_no_identity_the_shared_rows_only() {
    run(async {
        let f = fixture();
        let reply = get(&server(Some(&f.storage)), PREFIX, &[]).await;
        assert_eq!(reply.status, 200);
        body_has(&reply, "null", &["viewer"]);
        assert!(events(&reply).is_empty());
    });
}

#[test]
fn a_claimed_id_whose_token_does_not_verify_is_nobody() {
    run(async {
        let f = fixture();
        let headers = vec![
            ("x-strada-profile-id", "alice".to_owned()),
            ("x-strada-profile-token", "guessed".to_owned()),
        ];
        let reply = get(&server(Some(&f.storage)), PREFIX, &headers).await;
        assert_eq!(reply.status, 200);
        assert!(events(&reply).is_empty());
    });
}

#[test]
fn answers_503_when_the_identity_state_cannot_be_read_at_all() {
    run(async {
        let f = fixture();
        set_instance_identity_store(Some(Rc::new(Broken)));
        let reply = get(&server(Some(&f.storage)), PREFIX, &as_profile("alice")).await;
        assert_eq!(reply.status, 503);
        assert!(!reply.text().contains("Approved build 41"));
    });
}

// ─── lookup by event id ──────────────────────────────────────────────────────

#[test]
fn returns_the_decision_and_the_build_by_id_for_their_owner() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        let alice = as_profile("alice");
        let decision = get(&server, &format!("{PREFIX}/{}", f.alice.id), &alice).await;
        assert_eq!(decision.status, 200);
        let event = parsed(&decision).get("event").unwrap().clone();
        assert_eq!(text_of(&event, "id"), f.alice.id);
        assert_eq!(text_of(&event, "summary"), "Approved build 41");
        assert_eq!(
            text_of(event.get("version").unwrap(), "commitSha"),
            "a1b2c3d4e5f6"
        );

        let build = get(&server, &format!("{PREFIX}/{}", f.build.id), &alice).await;
        body_has(&build, "\"delivery\"", &["event", "kind"]);
    });
}

#[test]
fn another_identitys_event_is_404_with_the_same_answer_as_a_missing_one() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        let not_mine = get(
            &server,
            &format!("{PREFIX}/{}", f.alice.id),
            &as_profile("bob"),
        )
        .await;
        assert_eq!(not_mine.status, 404);
        let missing = get(
            &server,
            &format!("{PREFIX}/hist_decision_zzzzzz_00000000"),
            &as_profile("alice"),
        )
        .await;
        assert_eq!(missing.status, 404);
        assert_eq!(
            text_of(&parsed(&not_mine), "error"),
            format!("No project history event {} for this caller", f.alice.id)
        );
        assert_eq!(
            text_of(&parsed(&missing), "error"),
            "No project history event hist_decision_zzzzzz_00000000 for this caller"
        );
    });
}

#[test]
fn refuses_a_malformed_id_before_touching_storage() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        // Any query on a closed storage answers 500.
        f.storage.close().unwrap();
        for id in [
            "nope",
            "hist_decision_x_1",
            "..%2F..%2Fetc%2Fpasswd",
            "hist_gossip_kfz1a2_deadbeef",
            "%E0%A4%A",
        ] {
            let reply = get(&server, &format!("{PREFIX}/{id}"), &as_profile("alice")).await;
            assert_eq!(reply.status, 400, "{id}");
            assert_eq!(
                text_of(&parsed(&reply), "error"),
                "Not a project history event id"
            );
        }
    });
}

#[test]
fn reports_a_storage_failure_as_a_500_instead_of_an_empty_answer() {
    run(async {
        let f = fixture();
        let server = server(Some(&f.storage));
        f.storage.close().unwrap();
        let reply = get(&server, PREFIX, &as_profile("alice")).await;
        assert_eq!(reply.status, 500, "{}", reply.text());
    });
}
