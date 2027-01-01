//! `dashboard/mutation-coverage.test.ts`: every mutation of the dashboard port is written down
//! with a decision, and each decision is driven through a real server. The guard lines are
//! those of the Rust route modules; one line may serve several of the original's rows.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_server_support;

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_js::json;
use sb_rt::{BusListener, Handled};
use sb_security::channels::web::instance_access::owner_only_proxy_surface;
use sb_web::dashboard::canvas_storage::{CanvasSave, CanvasStorage};
use sb_web::dashboard::server::ExtendedServices;

use common::TempDir;
use w10_web3_server_support::fakes::{Tasks, task};
use w10_web3_server_support::*;

/// A guard line: its module, and the line as it is written.
type Line = (&'static str, &'static str);

fn case<F: std::future::Future<Output = ()> + 'static>(body: F) {
    sb_rt::run(async {
        shared_instance();
        body.await;
    })
    .unwrap();
}

/// A page's POST of `{}`, as `profile`.
async fn posted(port: u16, path: &str, profile: &str) -> Reply {
    post_as(port, path, Some(profile), "{}").await
}

/// The generic probe of a centrally gated route. No services are registered: a handler that
/// runs answers 501 or 503, so a 403 naming the guest is the gate's.
async fn probe_central(port: u16, sample: &str) {
    let guest = posted(port, sample, GUEST).await;
    assert_eq!(guest.status, 403, "{sample} as a guest");
    assert!(guest.text().contains(GUEST), "{sample}: {}", guest.text());
    let owner = posted(port, sample, OWNER).await;
    assert_ne!(
        owner.status, 403,
        "{sample} as the owner must pass the gate"
    );
}

fn central(sample: &'static str) {
    case(async move {
        let s = server();
        let port = s.listen().await;
        probe_central(port, sample).await;
        s.stop().await;
    });
}

macro_rules! central_rows {
    ($($name:ident: $surface:literal $sample:literal $lines:expr;)*) => {
        /// The rows refused in the server off `owner_only_proxy_surface`.
        const CENTRAL: &[(&str, &str, &[Line])] = &[$(($surface, $sample, &$lines)),*];
        $(
            #[test]
            fn $name() {
                central($sample);
            }
        )*
    };
}

macro_rules! probed_rows {
    ($($name:ident: $probe:ident($($argument:literal)?) $lines:expr;)*) => {
        /// The rows enforced by the handler, or that need no enforcement.
        const PROBED: &[&[Line]] = &[$(&$lines),*];
        $(
            #[test]
            fn $name() {
                $probe($($argument)?);
            }
        )*
    };
}

const CONTROL: &str = "server_daemon_control_routes.rs";
const POST_ONLY: Line = (CONTROL, r#"if method != "POST" {"#);
const AGENT_LINE: Line = (
    CONTROL,
    r#"let Some((id, action)) = agent_action(url).filter(|_| method == "POST") else {"#,
);
const TASK_LINES: [Line; 2] = [
    (CONTROL, r#"if method != "POST""#),
    (
        CONTROL,
        r#""/api/delegations/tier" | "/api/consolidation/run" | "/api/consolidation/undo""#,
    ),
];
const PERSONALITY: &str = "server_personality_routes.rs";
const PROVIDER: &str = "server_provider_routes.rs";
const SETTINGS: &str = "server_settings_routes.rs";
const DAEMON: &str = "server_daemon_routes.rs";
const SKILLS: &str = "server_skills_routes.rs";
const SKILL_VERBS: Line = (
    SKILLS,
    r#"let Some(segment) = named(verb).filter(|_| post) else {"#,
);
const VAULTS: &str = "server_vault_routes/mod.rs";

central_rows! {
    daemon_approval_decisions: "instance:control" "/api/daemon/approvals/a1/approve"
        [(DAEMON, r#"if url.starts_with("/api/daemon/approvals/") && post {"#)];
    daemon_stop: "instance:control" "/api/daemon/stop"
        [(DAEMON, r#"if (url == "/api/daemon/start" || url == "/api/daemon/stop") && post {"#)];
    daemon_update: "instance:control" "/api/update"
        [(DAEMON, r#"if post && url == "/api/update" {"#)];
    control_trigger: "instance:control" "/api/daemon/trigger"
        [POST_ONLY, (CONTROL, r#""/api/daemon/trigger" => {"#)];
    control_circuit_reset: "instance:control" "/api/daemon/circuit/reset"
        [(CONTROL, r#""/api/daemon/circuit/reset" => {"#)];
    control_budget_reset: "instance:control" "/api/daemon/budget/reset"
        [(CONTROL, r#""/api/daemon/budget/reset" => {"#)];
    control_digest_send: "instance:control" "/api/daemon/digest/send"
        [(CONTROL, r#""/api/daemon/digest/send" => {"#)];
    control_notify: "instance:control" "/api/daemon/notify"
        [(CONTROL, r#""/api/daemon/notify" => {"#)];
    control_agent_stop: "instance:control" "/api/agents/123e4567-e89b-42d3-a456-426614174000/stop"
        [AGENT_LINE];
    control_agent_start: "instance:control" "/api/agents/123e4567-e89b-42d3-a456-426614174000/start"
        [AGENT_LINE];
    control_agent_budget: "instance:control" "/api/agents/123e4567-e89b-42d3-a456-426614174000/budget"
        [AGENT_LINE];
    control_delegation_tier: "instance:control" "/api/delegations/tier" TASK_LINES;
    control_consolidation_run: "instance:control" "/api/consolidation/run" TASK_LINES;
    control_consolidation_undo: "instance:control" "/api/consolidation/undo" TASK_LINES;
    mcp_reconnect: "instance:control" "/api/mcp/reconnect"
        [("server_mcp_routes.rs", r#"if method != "POST" {"#)];
    personality_profiles: "setup:write" "/api/personality/profiles"
        [(PERSONALITY, r#"} else if post && url == "/api/personality/profiles" {"#)];
    personality_profile_delete: "setup:write" "/api/personality/profiles/mentor"
        [(PERSONALITY,
          r#"} else if method == "DELETE" && url.starts_with("/api/personality/profiles/") {"#)];
    personality_switch: "setup:write" "/api/personality/switch"
        [(PERSONALITY, r#"} else if post && url == "/api/personality/switch" {"#)];
    user_autonomous: "instance:control" "/api/user/autonomous"
        [(PERSONALITY, r#"} else if (get || post) && canonical_path(url) == AUTONOMOUS_PATH {"#),
         (PERSONALITY, r#"if post {"#)];
    provider_switch: "setup:write" "/api/providers/switch"
        [(PROVIDER, r#"} else if post && url == "/api/providers/switch" {"#)];
    provider_models_refresh: "setup:write" "/api/providers/models/refresh"
        [(PROVIDER,
          r#"} else if post && (url == "/api/models/refresh" || url == "/api/providers/models/refresh") {"#)];
    routing_preset: "setup:write" "/api/routing/preset"
        [(PROVIDER, r#"} else if post && url == "/api/routing/preset" {"#)];
    budget_config: "setup:write" "/api/budget/config"
        [(SETTINGS, r#"} else if url == "/api/budget/config" && post {"#)];
    settings_rate_limits: "setup:write" "/api/settings/rate-limits"
        [(SETTINGS, r#"} else if url == "/api/settings/rate-limits" && post {"#)];
    settings_voice: "setup:write" "/api/settings/voice"
        [(SETTINGS, r#"} else if method == "POST" {"#)];
    skills_install: "setup:write" "/api/skills/install"
        [(SKILLS, r#"if url == "/api/skills/install" && post {"#)];
    skills_enable: "setup:write" "/api/skills/some-skill/enable" [SKILL_VERBS];
    skills_disable: "setup:write" "/api/skills/some-skill/disable" [SKILL_VERBS];
    deployment_check: "instance:control" "/api/deployment/check"
        [("server_system_routes.rs",
          r#""/api/deployment/check" if method == "POST" => deployment_check(ex, ctx),"#)];
    vault_register: "setup:write" "/api/vaults"
        [(VAULTS, r#"if path_only == "/api/vaults" && method == "POST" {"#)];
    vault_delete: "setup:write" "/api/vaults/v1" [(VAULTS, r#"if method == "DELETE""#)];
    vault_regenerate_canvas: "setup:write" "/api/vaults/v1/canvas"
        [(VAULTS, r#"([id, "regenerate-canvas"], "POST") => {"#)];
    vault_summarize: "setup:write" "/api/vaults/v1/summarize"
        [(VAULTS, r#"if method == "POST""#)];
    vault_search: "setup:write" "/api/vaults/v1/search" [(VAULTS, r#"("search", "POST") => {"#)];
    vault_sync: "setup:write" "/api/vaults/v1/sync" [(VAULTS, r#"("sync", "POST") => {"#)];
}

probed_rows! {
    canvas_export_is_the_owning_identitys: probe_canvas_export()
        [("canvas_routes/listing.rs", r#"if method == "POST""#)];
    canvas_put_is_the_owning_identitys: probe_canvas_put()
        [("canvas_routes/mod.rs", r#"if method == "PUT" {"#)];
    canvas_delete_is_the_owning_identitys: probe_canvas_delete()
        [("canvas_routes/listing.rs",
          r#"let (true, Some(segment)) = (method == "DELETE", segment) else {"#)];
    change_review_decisions_are_the_owners: probe_change_review()
        [("change_review_routes.rs", r#"if method != "POST" {"#)];
    monitor_approve_is_the_tasks_identitys: probe_monitor_gate("approve")
        [("monitor_routes/mod.rs", r#"if method == "POST" {"#)];
    monitor_skip_is_the_tasks_identitys: probe_monitor_gate("skip")
        [("monitor_routes/mod.rs", r#"if method == "POST" {"#)];
    monitor_export_changes_nothing: probe_monitor_export()
        [("monitor_routes/reads.rs",
          r#"if method == "POST" && is_route(url, "/api/monitor/export") {"#)];
    project_history_is_read_only: probe_history_read_only()
        [("project_history_routes.rs", r#"if method != "GET" {"#)];
    webhook_authenticates_itself: probe_webhook()
        [(DAEMON,
          r#"if post && (url == "/api/webhook" || url.starts_with("/api/webhook?")) {"#)];
    the_central_gate_is_wired: probe_central_gate_wired()
        [("server/router.rs",
          r#"let is_mutable = is_api && !matches!(method, "GET" | "HEAD" | "OPTIONS") && !is_webhook;"#)];
    the_webhook_exemption_names_one_route: probe_webhook()
        [("server/router.rs",
          r#"method == "POST" && (url == "/api/webhook" || url.starts_with("/api/webhook?"));"#)];
}

/// Lines of the same shape that admit no mutation: the control routes' reads, and the
/// operator credential's own allowlist.
const NOT_MUTATIONS: &[Line] = &[
    (CONTROL, r#"if method != "GET" {"#),
    (CONTROL, r#""/api/consolidation/preview" => {"#),
    (CONTROL, r#""/api/daemon/audit" => {"#),
    (CONTROL, r#""/api/daemon/digest/preview" => {"#),
    (CONTROL, r#""/api/daemon/notifications" => {"#),
    (CONTROL, r#"method == "POST""#),
    (CONTROL, r#""/api/daemon/trigger""#),
];

// ─── Probes of the handler-enforced rows ─────────────────────────────────────

const SHAPES: &str = r#"[{"id":"s1","type":"note","text":"the owner's plan"}]"#;

/// A canvas storage holding one canvas of the owner's.
fn canvas(dir: &TempDir) -> Rc<CanvasStorage> {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(&dir.join("canvas.db")).unwrap();
    let storage = CanvasStorage::new(db, handle).unwrap();
    storage
        .save(CanvasSave {
            id: OWNER.into(),
            session_id: OWNER.into(),
            user_id: Some(OWNER.into()),
            project_fingerprint: None,
            shapes: SHAPES.into(),
            connections: "[]".into(),
            viewport: None,
            version: None,
            created_at: json::Value::from(1.0),
            updated_at: 1.0,
        })
        .unwrap();
    Rc::new(storage)
}

/// Guest refused, owner served, and the owner's shapes untouched by the refusal.
fn probe_canvas(method: &'static str, path: String, body: &'static str) {
    case(async move {
        let dir = TempDir::new("web3-canvas-");
        let storage = canvas(&dir);
        let s = server();
        s.server.set_canvas_storage(storage.clone());
        let port = s.listen().await;
        let ask = async |profile: &str| {
            let mut all = as_profile(profile);
            all.extend(headers(&[
                ("Origin", &format!("http://localhost:{port}")),
                ("Content-Type", "application/json"),
            ]));
            send(port, method, &path, &all, body).await
        };
        let guest = ask(GUEST).await;
        assert_eq!(guest.status, 403, "{method} {path} as a guest");
        let reason = guest.json()["reason"].as_str().unwrap().to_owned();
        assert!(reason.contains(GUEST), "{reason}");
        let after = storage.get_by_session(OWNER).unwrap();
        let after = after.expect("the owner's canvas must not be deleted");
        let shapes = json::stringify(&after.shapes).unwrap();
        assert!(shapes.contains("the owner's plan"), "{shapes}");
        assert_eq!(after.user_id, Some(json::Value::from(OWNER)));
        let owner = ask(OWNER).await;
        assert_eq!(
            owner.status,
            200,
            "{method} {path} as the owner: {}",
            owner.text()
        );
        s.stop().await;
    });
}

fn probe_canvas_export() {
    probe_canvas("POST", format!("/api/canvas/{OWNER}/export"), "");
}

fn probe_canvas_put() {
    probe_canvas(
        "PUT",
        format!("/api/canvas/{OWNER}"),
        r#"{"shapes":[{"id":"x","type":"note"}]}"#,
    );
}

fn probe_canvas_delete() {
    probe_canvas("DELETE", format!("/api/canvas/{OWNER}"), "");
}

/// Authorization runs before the review is loaded: on a project with none, the owner's answer
/// only has to be other than the refusal.
fn probe_change_review() {
    case(async {
        let root = TempDir::new("web3-review-");
        let s = server();
        s.server.set_project_root(root.path());
        let port = s.listen().await;
        let path = "/api/workspace/change-review/review-1/decisions";
        let body = r#"{"decisions":[{"path":"a","decision":"undo"}]}"#;
        let guest = post_as(port, path, Some(GUEST), body).await;
        assert_eq!(guest.status, 403, "change-review decisions as a guest");
        let reason = guest.json()["reason"].as_str().unwrap().to_owned();
        assert!(reason.contains(GUEST), "{reason}");
        let owner = post_as(port, path, Some(OWNER), body).await;
        assert_ne!(owner.status, 403, "{}", owner.text());
        s.stop().await;
    });
}

/// A server with one task of the owner's, and the names of what reaches the bus.
async fn monitored() -> (Server, u16, Rc<std::cell::RefCell<Vec<String>>>) {
    let s = server();
    let bus: WorkspaceBus = typed_event_bus();
    let seen: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
    let kept = seen.clone();
    let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
        use sb_rt::Event;
        kept.borrow_mut().push(event.name().to_owned());
        Handled::Done(Ok(()))
    });
    for name in ["monitor:gate_response", "monitor:pause", "monitor:resume"] {
        bus.on(name, &listener);
    }
    s.server.set_workspace_bus(bus);
    let mut run = task("task-owner", "chat-owner", "web", "the owner's run");
    run.user_id = Some(OWNER.to_owned());
    s.server.register_extended_services(ExtendedServices {
        task_manager: Some(Rc::new(Tasks {
            tasks: vec![run],
            foreground: 0.0,
        })),
        ..Default::default()
    });
    let port = s.listen().await;
    (s, port, seen)
}

fn probe_monitor_gate(action: &'static str) {
    case(async move {
        let (s, port, seen) = monitored().await;
        let path = format!("/api/monitor/task/task-owner/{action}");
        let body = r#"{"rootId":"root-1"}"#;
        let guest = post_as(port, &path, Some(GUEST), body).await;
        assert_eq!(guest.status, 403, "{path} as a guest");
        assert!(
            seen.borrow().is_empty(),
            "{path} must emit nothing for a guest"
        );
        let owner = post_as(port, &path, Some(OWNER), body).await;
        assert_eq!(owner.status, 200, "{path} as the owner: {}", owner.text());
        assert_eq!(*seen.borrow(), ["monitor:gate_response"]);
        s.stop().await;
    });
}

/// A read expressed as POST: it drives nothing.
fn probe_monitor_export() {
    case(async {
        let (s, port, seen) = monitored().await;
        let reply = post_as(port, "/api/monitor/export", Some(GUEST), "").await;
        assert!(
            seen.borrow().is_empty(),
            "the export must not drive the run"
        );
        assert!(reply.status < 500, "{}", reply.status);
        s.stop().await;
    });
}

fn probe_history_read_only() {
    case(async {
        let s = server();
        let port = s.listen().await;
        let mut all = as_profile(GUEST);
        all.extend(headers(&[("Origin", &format!("http://localhost:{port}"))]));
        for method in ["POST", "PUT", "DELETE"] {
            let reply = send(port, method, "/api/workspace/history", &all, "").await;
            assert_eq!(reply.status, 405, "history {method}: {}", reply.text());
        }
        s.stop().await;
    });
}

/// With no secret configured the webhook refuses.
fn probe_webhook() {
    case(async {
        let s = server();
        let port = s.listen().await;
        let reply = posted(port, "/api/webhook", GUEST).await;
        assert_ne!(reply.status, 200, "webhook with no secret configured");
        s.stop().await;
    });
}

fn probe_central_gate_wired() {
    central("/api/daemon/stop");
}

// ─── Every guard is written down ─────────────────────────────────────────────

fn modules(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            modules(&path, root, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            out.push((
                name.replace('\\', "/"),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

/// Whether a line of `module` admits a mutating method.
fn is_guard(module: &str, line: &str) -> bool {
    if ["//", "let post =", "let get ="]
        .iter()
        .any(|start| line.starts_with(start))
    {
        return false;
    }
    let compared = ["POST", "PUT", "DELETE", "PATCH"].iter().any(|method| {
        [
            format!("method == \"{method}\""),
            format!("method != \"{method}\""),
            format!("\"{method}\") =>"),
        ]
        .iter()
        .any(|shape| line.contains(shape.as_str()))
    });
    let named = [
        "method != \"GET\"",
        "post &&",
        "&& post",
        "if post {",
        "|_| post)",
        "|| post)",
        "matches!(method,",
    ]
    .iter()
    .any(|shape| line.contains(shape));
    // The control routes name their paths in the arms under one method guard.
    compared || named || (module == CONTROL && line.starts_with("\"/api/"))
}

/// Every guard line of the dashboard's modules, and how often it stands there.
fn guards() -> BTreeMap<(String, String), usize> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/dashboard");
    let mut files = Vec::new();
    modules(&root, &root, &mut files);
    let mut found = BTreeMap::new();
    for (module, source) in files {
        for line in source.lines().map(str::trim) {
            if is_guard(&module, line) {
                *found.entry((module.clone(), line.to_owned())).or_insert(0) += 1;
            }
        }
    }
    found
}

#[test]
fn has_a_written_decision_for_every_mutating_route_guard_in_every_module() {
    let documented: BTreeSet<(String, String)> = CENTRAL
        .iter()
        .map(|row| row.2)
        .chain(PROBED.iter().copied())
        .flatten()
        .chain(NOT_MUTATIONS)
        .map(|(module, line)| ((*module).to_owned(), (*line).to_owned()))
        .collect();
    let found = guards();
    let unclassified: Vec<_> = found
        .keys()
        .filter(|key| !documented.contains(*key))
        .collect();
    assert!(
        unclassified.is_empty(),
        "a mutating route with no decision written down: {unclassified:#?}"
    );
    let stale: Vec<_> = documented
        .iter()
        .filter(|key| !found.contains_key(*key))
        .collect();
    assert!(
        stale.is_empty(),
        "a guard that no longer exists: {stale:#?}"
    );
    // A second route under the same text of a guard is a route too.
    let repeated: Vec<_> = found.iter().filter(|(_, n)| **n > 1).collect();
    assert!(repeated.is_empty(), "guards written twice: {repeated:#?}");
}

#[test]
fn classifies_each_centrally_gated_sample_exactly_as_the_live_table_does() {
    for (surface, sample, _) in CENTRAL {
        assert_eq!(
            owner_only_proxy_surface(sample).map(|s| s.as_str()),
            Some(*surface),
            "{sample}"
        );
    }
}

#[test]
fn classifies_aliases_of_the_same_power_identically() {
    let of = |path: &str| owner_only_proxy_surface(path).map(|s| s.as_str());
    let left = of("/api/models/refresh");
    assert_eq!(left, of("/api/providers/models/refresh"));
    assert!(left.is_some());
}

#[test]
fn uses_no_unanchored_path_prefix_in_any_mutating_route_guard() {
    let offenders: Vec<_> = guards()
        .into_keys()
        .filter(|(_, line)| {
            line.split("starts_with(\"").skip(1).any(|rest| {
                let prefix = rest.split('"').next().unwrap_or_default();
                !prefix.ends_with('/') && !prefix.ends_with('?')
            })
        })
        .collect();
    assert!(offenders.is_empty(), "{offenders:#?}");
}

#[test]
fn refuses_the_suffix_variant_of_a_centrally_gated_path_and_does_not_act_on_it() {
    case(async {
        let s = server();
        let port = s.listen().await;
        for (_, sample, _) in CENTRAL {
            let reply = posted(port, &format!("{sample}XYZ"), GUEST).await;
            assert!(reply.status >= 400, "{sample}XYZ answered {}", reply.status);
        }
        s.stop().await;
    });
}
