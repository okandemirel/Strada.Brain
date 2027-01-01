//! `src/dashboard/change-review-routes.test.ts`. The reviews are recorded by a real lease
//! commit, and what matters is looked for in the files on disk.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;

use std::io::{Read, Write};
use std::rc::Rc;
use std::time::Duration;

use common::TempDir;
use sb_contracts::AppError;
use sb_records::tasks::chat_work_store::{Outcome, chat_work_store};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_verify::agents::write_judge::TrustKind;
use sb_web::channels::web::transport::http::Exchange;
use sb_web::dashboard::change_review_routes::handle_change_review_route;
use sb_web::dashboard::server_types::RouteContext;
use sb_workspace::agents::multi::workspace_change_review::{
    ChangeReviewStatus, read_change_review,
};
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceLeaseManager, WorkspaceLeaseManagerOptions, WorkspaceLeaseRequest,
};
use serde_json::{Value, json};
use w10_web3_routes_support::*;

const EXISTING: &str = "Assets/Scripts/Existing.cs";
const NEW: &str = "Assets/Scripts/New.cs";
const BASE: &str = "/api/workspace/change-review";

fn change_review(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    Ok(handle_change_review_route(url, method, ex, ctx))
}

struct Project {
    routes: Routes,
    source: String,
    lease_root: String,
    db: sb_sqlite::Db,
    _dirs: [TempDir; 3],
}

/// A project the route is configured with, on an instance nobody has an identity on.
fn project() -> Project {
    let dirs = [
        TempDir::new("review-route-src"),
        TempDir::new("review-route-lease"),
        TempDir::new("review-route-home"),
    ];
    let source = dirs[0].path();
    let lease_root = dirs[1].path();
    let machine = machine(&dirs[2].path());
    let db = machine.world.db.clone();
    let mut ctx = context();
    ctx.project_root = Some(source.clone());
    ctx.machine = Some(machine);
    Project {
        routes: Routes::new(change_review, ctx),
        source,
        lease_root,
        db,
        _dirs: dirs,
    }
}

fn put(root: &str, rel: &str, body: &str) {
    let file = std::path::PathBuf::from(format!("{root}/{rel}"));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, body).unwrap();
}

impl Project {
    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(format!("{}/{rel}", self.source)).unwrap()
    }

    fn exists(&self, rel: &str) -> bool {
        std::path::Path::new(&format!("{}/{rel}", self.source)).exists()
    }

    fn status(&self, review_id: &str) -> ChangeReviewStatus {
        read_change_review(&self.source, review_id).unwrap().status
    }

    /// A lease of the project, `write` done in it, committed back: the review's id.
    async fn commit(&self, write: impl FnOnce(&str)) -> String {
        let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_root: self.source.clone(),
            lease_root: Some(self.lease_root.clone()),
            prefer_git_worktree: Some(false),
            additional_excludes: Some(
                ["Library", "Temp", "Logs", "Builds", "obj"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
            ..Default::default()
        })
        .unwrap();
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                label: Some("t".to_owned()),
                force_temp_copy: true,
                ..Default::default()
            })
            .await
            .unwrap();
        write(&lease.path());
        let result = lease.commit().await.unwrap();
        lease.release().await.unwrap();
        result.change_review.unwrap().id
    }

    /// A run that overwrote one file and created another.
    async fn publish_run(&self) -> String {
        put(&self.source, EXISTING, "the user's version");
        let id = self
            .commit(|lease| {
                put(lease, EXISTING, "the run's version");
                put(lease, NEW, "brand new");
            })
            .await;
        self.assert_published();
        id
    }

    /// The run's bytes are what the project holds.
    fn assert_published(&self) {
        assert_eq!(self.read(EXISTING), "the run's version");
        assert_eq!(self.read(NEW), "brand new");
    }

    fn assert_undone(&self) {
        assert_eq!(self.read(EXISTING), "the user's version");
        assert!(!self.exists(NEW));
    }

    async fn call(&self, method: &str, url: &str, body: Option<Value>) -> (u16, Value) {
        self.call_as(method, url, &[], body).await
    }

    async fn call_as(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (u16, Value) {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let answer = self.routes.send(method, url, headers, &body).await;
        assert!(answer.handled, "{method} {url}");
        (answer.status, answer.json())
    }

    async fn newest(&self) -> (u16, Value) {
        self.call("GET", BASE, None).await
    }

    async fn decide(&self, review_id: &str, decisions: &[(&str, &str)]) -> (u16, Value) {
        let url = format!("{BASE}/{review_id}/decisions");
        self.call("POST", &url, Some(body(decisions))).await
    }

    async fn decide_as(
        &self,
        review_id: &str,
        headers: &[(&str, &str)],
        decisions: &[(&str, &str)],
    ) -> (u16, Value) {
        let url = format!("{BASE}/{review_id}/decisions");
        self.call_as("POST", &url, headers, Some(body(decisions)))
            .await
    }
}

fn body(decisions: &[(&str, &str)]) -> Value {
    let decisions: Vec<Value> = decisions
        .iter()
        .map(|(path, decision)| json!({"path": path, "decision": decision}))
        .collect();
    json!({ "decisions": decisions })
}

const UNDO_BOTH: [(&str, &str); 2] = [(EXISTING, "undo"), (NEW, "undo")];
const KEEP_BOTH: [(&str, &str); 2] = [(EXISTING, "keep"), (NEW, "keep")];

fn sorted(list: &Value) -> Vec<String> {
    let mut out: Vec<String> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    out.sort();
    out
}

fn text<'a>(body: &'a Value, member: &str) -> &'a str {
    body[member].as_str().unwrap()
}

// ─── the review reaches the portal ───────────────────────────────────────────

#[test]
fn hands_out_the_published_review() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.newest().await;
        assert_eq!(status, 200);
        let review = &json["review"];
        assert_eq!(review["reviewId"], id.as_str());
        assert_eq!(review["complete"], true);
        let entries = review["entries"].as_array().unwrap();
        let mut paths: Vec<&str> = entries
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, [EXISTING, NEW]);
        assert!(entries.iter().all(|e| e["state"] == "ready"));
    });
}

#[test]
fn says_there_is_nothing_to_review() {
    run(async {
        let p = project();
        let (status, json) = p.newest().await;
        assert_eq!(status, 200);
        assert_eq!(json["review"], Value::Null);
    });
}

#[test]
fn previews_one_review_and_404s_an_unknown_id() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.call("GET", &format!("{BASE}/{id}"), None).await;
        assert_eq!(status, 200);
        assert_eq!(json["review"]["reviewId"], id.as_str());
        let missing = format!("{BASE}/not-a-real-review");
        assert_eq!(p.call("GET", &missing, None).await.0, 404);
    });
}

#[test]
fn stops_offering_a_resolved_review() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        p.decide(&id, &KEEP_BOTH).await;
        assert_eq!(p.newest().await.1["review"], Value::Null);
    });
}

// ─── a rejection reverts the project ─────────────────────────────────────────

#[test]
fn puts_the_previous_bytes_back_and_removes_the_created_file() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.decide(&id, &UNDO_BOTH).await;
        assert_eq!(status, 200);
        assert_eq!(json["outcome"], "undone");
        assert_eq!(sorted(&json["applied"]), [EXISTING, NEW]);
        assert_eq!(json["leftOver"], json!([]));
        p.assert_undone();
        assert_eq!(p.status(&id), ChangeReviewStatus::Undone);
    });
}

#[test]
fn takes_back_the_trust_of_an_undone_change() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let real = sb_log::node_fs::canonicalize(&p.source)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let store = chat_work_store(&p.db).unwrap();
        let kind = TrustKind::UnkeptOverwrite;
        store
            .r#use(
                Some("t1"),
                &real,
                "sender",
                kind,
                true,
                &[EXISTING.to_owned()],
            )
            .unwrap();
        store.settle("t1", Outcome::Completed).unwrap();
        assert_eq!(store.streak(&real, "sender", kind).unwrap(), 1.0);
        p.decide(&id, &UNDO_BOTH).await;
        assert_eq!(store.streak(&real, "sender", kind).unwrap(), 0.0);
    });
}

#[test]
fn only_applied_names_a_reverted_path() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (_, json) = p.decide(&id, &UNDO_BOTH).await;
        for path in sorted(&json["applied"]) {
            assert!(!p.exists(&path) || p.read(&path) == "the user's version");
        }
        assert_eq!(json["kept"], json!([]));
        assert_eq!(json["failed"], json!([]));
    });
}

#[test]
fn refuses_when_a_path_moved_since_the_publish() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        put(&p.source, EXISTING, "a person edited this afterwards");
        let (status, json) = p.decide(&id, &UNDO_BOTH).await;
        assert_eq!(status, 409);
        assert!(text(&json, "reason").contains("nothing was undone"));
        assert_eq!(p.read(EXISTING), "a person edited this afterwards");
        assert_eq!(p.read(NEW), "brand new");
        assert_eq!(p.status(&id), ChangeReviewStatus::Open);
    });
}

#[test]
fn refuses_a_partial_rejection_and_names_the_other_paths() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.decide(&id, &[(EXISTING, "undo")]).await;
        assert_eq!(status, 409);
        assert_eq!(json["paths"], json!([NEW]));
        assert!(text(&json, "reason").contains(NEW));
        p.assert_published();
    });
}

#[test]
fn refuses_a_mixed_keep_and_undo_set() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.decide(&id, &[(EXISTING, "undo"), (NEW, "keep")]).await;
        assert_eq!(status, 409);
        assert!(text(&json, "error").contains("as a whole"));
        assert_eq!(p.read(EXISTING), "the run's version");
    });
}

#[test]
fn keeping_resolves_the_review_and_leaves_the_bytes() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.decide(&id, &KEEP_BOTH).await;
        assert_eq!(status, 200);
        assert_eq!(json["outcome"], "kept");
        assert_eq!(p.read(EXISTING), "the run's version");
        assert_eq!(p.status(&id), ChangeReviewStatus::Kept);
    });
}

// ─── what they refuse ────────────────────────────────────────────────────────

#[test]
fn a_decision_for_a_path_the_review_never_touched_is_409() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let elsewhere = "Assets/Scripts/Elsewhere.cs";
        let (status, json) = p.decide(&id, &[(elsewhere, "undo")]).await;
        assert_eq!(status, 409);
        assert_eq!(json["paths"], json!([elsewhere]));
    });
}

#[test]
fn an_id_that_is_not_a_review_id_is_400() {
    run(async {
        let p = project();
        let (status, json) = p.decide("..%2F..%2Fetc", &[("x", "undo")]).await;
        assert_eq!(status, 400);
        assert!(text(&json, "error").contains("review id"));
        let url = format!("{BASE}/..%2F..%2Fetc");
        assert_eq!(p.call("GET", &url, None).await.0, 400);
    });
}

#[test]
fn no_decisions_an_unknown_one_and_a_duplicated_path_are_400() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let url = format!("{BASE}/{id}/decisions");
        for bad in [
            body(&[]),
            json!({}),
            body(&[("a", "maybe")]),
            body(&[("a", "undo"), ("a", "keep")]),
        ] {
            let (status, _) = p.call("POST", &url, Some(bad.clone())).await;
            assert_eq!(status, 400, "{bad}");
        }
    });
}

#[test]
fn a_path_with_a_lone_surrogate_is_named_as_it_was_asked() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let decisions = format!("{BASE}/{id}/decisions");
        let ask = async |list: &str| {
            let body = format!("{{\"decisions\":[{list}]}}");
            p.routes.send("POST", &decisions, &[], &body).await.text
        };
        let keep = |path: &str| format!("{{\"path\":\"{path}\",\"decision\":\"keep\"}}");
        let unknown = ask("{\"path\":\"\\ud800\",\"decision\":\"maybe\"}").await;
        assert_eq!(unknown, "{\"error\":\"Unknown decision for \\ud800\"}");
        let twice = ask(&[keep(".\\\\\\udc00"), keep("\\udc00")].join(",")).await;
        assert_eq!(twice, "{\"error\":\"Two decisions for \\udc00\"}");
        // Two different ones are two paths, neither of them in the review.
        let absent = ask(&[keep("\\ud800"), keep("\\ud801")].join(",")).await;
        assert!(
            absent.contains("\"paths\":[\"\\ud800\",\"\\ud801\"]"),
            "{absent}"
        );
    });
}

#[test]
fn a_method_that_is_not_post_on_the_decisions_path_is_405() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let url = format!("{BASE}/{id}/decisions");
        assert_eq!(p.call("GET", &url, None).await.0, 405);
    });
}

#[test]
fn an_unconfigured_project_root_is_400() {
    run(async {
        let routes = Routes::new(change_review, context());
        let answer = routes.get(BASE).await;
        assert!(answer.handled);
        assert_eq!(answer.status, 400);
        assert!(text(&answer.json(), "error").contains("Project path"));
    });
}

#[test]
fn the_file_explorers_urls_are_left_alone() {
    run(async {
        let p = project();
        for url in ["/api/workspace/files?path=.", "/api/monitor/tasks"] {
            let answer = p.routes.get(url).await;
            assert!(!answer.handled, "{url}");
            assert_eq!(answer.text, "", "{url}");
        }
    });
}

#[test]
fn an_unknown_change_review_url_is_404() {
    run(async {
        let p = project();
        let url = format!("{BASE}/a/b/c");
        assert_eq!(p.call("GET", &url, None).await.0, 404);
    });
}

// ─── who is allowed to decide ────────────────────────────────────────────────

const OWNER: [(&str, &str); 2] = [
    ("x-strada-profile-id", "owner-profile"),
    ("x-strada-profile-token", "token-owner-profile"),
];
const GUEST: [(&str, &str); 2] = [
    ("x-strada-profile-id", "guest-profile"),
    ("x-strada-profile-token", "token-guest-profile"),
];
const SHARED: [&str; 2] = ["owner-profile", "guest-profile"];

#[test]
fn a_guest_may_not_revert_the_owners_run() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_identities(&SHARED);
        let (status, json) = p.decide_as(&id, &GUEST, &UNDO_BOTH).await;
        assert_eq!(status, 403);
        assert!(text(&json, "reason").contains("guest-profile"));
        p.assert_published();
        assert_eq!(p.status(&id), ChangeReviewStatus::Open);
    });
}

#[test]
fn a_guest_may_not_list_or_preview_either() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_identities(&SHARED);
        for url in [BASE.to_owned(), format!("{BASE}/{id}")] {
            assert_eq!(p.call_as("GET", &url, &GUEST, None).await.0, 403, "{url}");
        }
    });
}

#[test]
fn the_owner_may_and_the_bytes_move() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_identities(&SHARED);
        let (status, json) = p.decide_as(&id, &OWNER, &UNDO_BOTH).await;
        assert_eq!(status, 200);
        assert_eq!(json["outcome"], "undone");
        p.assert_undone();
    });
}

#[test]
fn the_owners_id_with_a_bad_token_is_not_the_owner() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_identities(&SHARED);
        let guessed = [OWNER[0], ("x-strada-profile-token", "guessed")];
        let (status, _) = p.decide_as(&id, &guessed, &[(EXISTING, "undo")]).await;
        assert_eq!(status, 403);
        assert_eq!(p.read(EXISTING), "the run's version");
    });
}

#[test]
fn an_unattributed_request_is_refused_on_a_shared_instance() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_identities(&SHARED);
        let (status, json) = p.decide(&id, &[(EXISTING, "undo")]).await;
        assert_eq!(status, 403);
        assert!(text(&json, "reason").contains("shared"));
        assert_eq!(p.read(EXISTING), "the run's version");
    });
}

#[test]
fn an_unattributed_decision_is_refused_once_there_is_an_owner() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_identities(&["owner-profile"]);
        let (status, json) = p.decide(&id, &UNDO_BOTH).await;
        assert_eq!(status, 403);
        assert!(text(&json, "reason").contains("owner"));
        assert_eq!(p.read(EXISTING), "the run's version");
    });
}

#[test]
fn an_instance_with_no_identities_decides_without_one() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_identities(&[]);
        assert_eq!(p.decide(&id, &UNDO_BOTH).await.0, 200);
        assert_eq!(p.read(EXISTING), "the user's version");
    });
}

// ─── an unreadable identity store denies ─────────────────────────────────────

struct Unreadable;

fn boom<T>() -> Result<T, AppError> {
    Err(AppError::new(
        "SQLITE_CORRUPT: database disk image is malformed",
    ))
}

impl InstanceIdentityStoreView for Unreadable {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        boom()
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        boom()
    }
    fn has(&self, _: &str) -> Result<bool, AppError> {
        boom()
    }
    fn count(&self) -> Result<f64, AppError> {
        boom()
    }
}

fn pin_unreadable() {
    set_instance_identity_store(Some(Rc::new(Unreadable)));
}

#[test]
fn an_unreadable_store_is_503_and_touches_nothing() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_unreadable();
        let (status, json) = p.decide(&id, &UNDO_BOTH).await;
        assert_eq!(status, 503);
        assert!(text(&json, "code").contains("unavailable"));
        assert_eq!(p.read(EXISTING), "the run's version");
        assert_eq!(p.status(&id), ChangeReviewStatus::Open);
    });
}

#[test]
fn an_unreadable_store_refuses_the_reads_too() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_unreadable();
        for url in [BASE.to_owned(), format!("{BASE}/{id}")] {
            assert_eq!(p.call("GET", &url, None).await.0, 503, "{url}");
        }
    });
}

#[test]
fn recovers_as_soon_as_the_store_is_readable() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        pin_unreadable();
        assert_eq!(p.newest().await.0, 503);
        pin_identities(&SHARED);
        assert_eq!(p.decide_as(&id, &OWNER, &UNDO_BOTH).await.0, 200);
        assert_eq!(p.read(EXISTING), "the user's version");
    });
}

// ─── a malformed id ──────────────────────────────────────────────────────────

#[test]
fn a_bare_percent_id_is_400() {
    run(async {
        let p = project();
        assert_eq!(p.call("GET", &format!("{BASE}/%"), None).await.0, 400);
    });
}

#[test]
fn a_truncated_escape_in_a_decision_url_is_400() {
    run(async {
        let p = project();
        assert_eq!(p.decide("%E0%A4%A", &[("a", "undo")]).await.0, 400);
    });
}

// ─── a repeated decision ─────────────────────────────────────────────────────

#[test]
fn replays_the_acknowledgement_of_an_undo() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let first = p.decide(&id, &UNDO_BOTH).await.1;
        assert_eq!(sorted(&first["applied"]), [EXISTING, NEW]);
        let (status, retry) = p.decide(&id, &UNDO_BOTH).await;
        assert_eq!(status, 200);
        assert_eq!(retry["outcome"], "undone");
        assert_eq!(sorted(&retry["applied"]), [EXISTING, NEW]);
        assert_eq!(retry["replayed"], true);
        p.assert_undone();
    });
}

#[test]
fn replays_a_keep() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        p.decide(&id, &KEEP_BOTH).await;
        let (status, retry) = p.decide(&id, &KEEP_BOTH).await;
        assert_eq!(status, 200);
        assert_eq!(retry["outcome"], "kept");
        assert_eq!(sorted(&retry["applied"]), [EXISTING, NEW]);
        assert_eq!(retry["replayed"], true);
    });
}

#[test]
fn a_different_decision_is_not_a_replay() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        p.decide(&id, &KEEP_BOTH).await;
        let changed = p.decide(&id, &UNDO_BOTH).await.1;
        assert_eq!(changed.get("replayed"), None);
        assert_eq!(sorted(&changed["applied"]), [EXISTING, NEW]);
        assert_eq!(p.read(EXISTING), "the user's version");
    });
}

// ─── keeping is review-wide too ──────────────────────────────────────────────

#[test]
fn keeping_one_path_of_two_is_refused() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.decide(&id, &[(EXISTING, "keep")]).await;
        assert_eq!(status, 409);
        assert_eq!(json["paths"], json!([NEW]));
        assert_eq!(p.status(&id), ChangeReviewStatus::Open);
        assert_eq!(p.newest().await.1["review"]["reviewId"], id.as_str());
    });
}

#[test]
fn keeping_every_path_resolves_it() {
    run(async {
        let p = project();
        let id = p.publish_run().await;
        let (status, json) = p.decide(&id, &KEEP_BOTH).await;
        assert_eq!(status, 200);
        assert_eq!(json["outcome"], "kept");
        assert_eq!(p.status(&id), ChangeReviewStatus::Kept);
    });
}

// ─── a body cut inside a character ───────────────────────────────────────────

/// A POST whose body the socket delivers in two writes, the cut at `at`.
async fn post_cut(port: u16, url: String, body: Vec<u8>, at: usize) -> String {
    let client = std::thread::spawn(move || {
        let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket.set_nodelay(true).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let head = format!(
            "POST {url} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all(head.as_bytes()).unwrap();
        socket.write_all(&body[..at]).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        socket.write_all(&body[at..]).unwrap();
        let mut answer = Vec::new();
        socket.read_to_end(&mut answer).unwrap();
        String::from_utf8(answer).unwrap()
    });
    while !client.is_finished() {
        sb_rt::sleep(10.0).await;
    }
    client.join().unwrap()
}

#[test]
fn reverts_a_file_whose_name_the_socket_cut_inside_a_character() {
    run(async {
        let p = project();
        let created = "Assets/Kayıtlar/Kayıt.cs";
        let id = p.commit(|lease| put(lease, created, "brand new")).await;
        assert_eq!(p.read(created), "brand new");
        let request = body(&[(created, "undo")]).to_string();
        // Between the two bytes of the first `ı`.
        let at = request.find('ı').unwrap() + 1;
        assert!(!request.is_char_boundary(at));
        let url = format!("{BASE}/{id}/decisions");
        let answer = post_cut(p.routes.port, url, request.into_bytes(), at).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(
            answer.contains(&format!("\"applied\":[\"{created}\"]")),
            "{answer}"
        );
        assert!(!p.exists(created));
    });
}
