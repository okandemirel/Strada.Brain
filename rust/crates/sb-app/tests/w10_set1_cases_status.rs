//! `status-report.test.ts`: the status read-out and the update records behind it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::Instant;

use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, StoredCampaign, codec,
};
use sb_acceptance::campaign::model::{Campaign, CampaignState, DeliveryState};
use sb_app::core::status_report::{
    CampaignLists, CampaignsRead, GatherOptions, HealthProbe, ProviderBenches, StatusReport,
    UpdateRead, gather_status_report, read_provider_benches, render_status_report, snapshot_of,
};
use sb_app::core::update_history::{
    HISTORY_LIMIT, describe_update_event, read_update_history, record_update_event, update_event,
};
use sb_js::json::{Object, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::Task;
use sb_sqlite::Db;
use w10_set1_world::{Once, parsed, settled, write};

const NOW: f64 = 1_800_000_000_000.0;
const HEALTH_URL: &str = "http://127.0.0.1:1/health";

fn folder() -> (TempDir, String) {
    let temp = TempDir::new().unwrap();
    let path = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let path = path.to_str().unwrap().to_owned();
    (temp, path)
}

fn campaign(id: &str, change: impl FnOnce(&mut Campaign)) -> Campaign {
    let milestone = |text: &str| codec::decode_milestone(&parsed(text));
    let mut campaign = Campaign {
        id: id.into(),
        chat_id: "chat".into(),
        channel_type: "cli".into(),
        user_id: "u".into(),
        conversation_id: None,
        project_root: "/proj".into(),
        state: CampaignState::Executing,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: None,
        gdd_sha256: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones: vec![
            milestone(r#"{"id":"m1","title":"Weather cycle","prompt":"p","status":"green"}"#),
            milestone(r#"{"id":"m2","title":"Trade caravans","prompt":"p","status":"running"}"#),
        ],
        current_milestone: 1.0,
        created_at: NOW - 3_600_000.0,
        updated_at: NOW - 120_000.0,
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: None,
        requirements_unreadable: None,
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState::default(),
    };
    change(&mut campaign);
    campaign
}

/// A campaigns database in `dir` holding these.
fn store(dir: &str, campaigns: Vec<Campaign>) -> String {
    let path = format!("{dir}/campaigns.db");
    let storage = CampaignStorage::new(
        Db::spawn().unwrap(),
        &path,
        CampaignStorageOptions::default(),
    )
    .unwrap();
    for campaign in campaigns {
        storage.save(&StoredCampaign::from(campaign)).unwrap();
    }
    storage.close().unwrap();
    path
}

struct Health(&'static str);

impl Fetch for Health {
    fn fetch(&self, _url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body: Rc<dyn BodyStream> = Once::of(self.0);
        settled(Ok(Response::new(200.0, Headers::new(), Some(body))))
    }
}

/// Headers, then a body that ends only when the request is aborted.
struct Trickle;

struct Stuck(Task<Result<Option<Vec<u8>>, Thrown>>);

impl BodyStream for Stuck {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        self.0.clone()
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        settled(Ok(()))
    }
}

impl Fetch for Trickle {
    fn fetch(&self, _url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let read = Task::pending();
        let aborted = read.clone();
        init.signal
            .expect("the probe gives a signal")
            .add_listener(move |_| {
                aborted.settle(Err(Thrown::type_error("aborted: body never finished")));
                Ok(())
            });
        let body: Rc<dyn BodyStream> = Rc::new(Stuck(read));
        settled(Ok(Response::new(200.0, Headers::new(), Some(body))))
    }
}

fn gather(dir: &str, url: Option<&str>, fetch: Option<Rc<dyn Fetch>>) -> StatusReport {
    let options = GatherOptions {
        memory_db_path: dir.to_owned(),
        install_root: dir.to_owned(),
        health_url: url.map(str::to_owned),
        now: Some(NOW),
        fetch,
        ..GatherOptions::default()
    };
    let out = Rc::new(RefCell::new(None));
    let slot = out.clone();
    sb_rt::run(async move {
        *slot.borrow_mut() = Some(gather_status_report(&options).await);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

fn lines(report: &StatusReport) -> Vec<String> {
    render_status_report(report)
        .unwrap()
        .iter()
        .map(|line| line.to_string_lossy())
        .collect()
}

fn ids(campaigns: &[sb_app::core::status_report::CampaignSnapshot]) -> Vec<&str> {
    campaigns.iter().map(|c| c.id.as_str()).collect()
}

#[test]
fn lists_only_providers_whose_cooldown_is_still_ahead_newest_bench_first() {
    let (_temp, d) = folder();
    let file = format!("{d}/provider-health.json");
    let (ahead, past) = (NOW + 3_600_000.0, NOW - 1000.0);
    write(
        &file,
        &format!(
            r#"{{"entries":[
["openai",{{"status":"down","consecutiveFailures":1,"cooldownUntil":{ahead},"lastError":"quota exhausted"}}],
["kimi",{{"status":"down","consecutiveFailures":40,"cooldownUntil":{past},"lastError":"401"}}],
["opencode",{{"status":"healthy","consecutiveFailures":0,"cooldownUntil":0,"lastError":""}}]]}}"#
        ),
    );
    let r = read_provider_benches(&file, NOW);
    assert!(r.readable);
    assert_eq!(r.total, 3);
    let names: Vec<String> = r
        .benched
        .iter()
        .map(|b| b.name.as_str().unwrap().to_string_lossy())
        .collect();
    assert_eq!(names, ["openai"]);

    let ceiling = format!(
        r#"{{"ceiling":45600,"observedTokens":57000,"learnedAt":{}}}"#,
        NOW - 600_000.0
    );
    let mut ceilings = Object::new();
    ceilings.insert("opencode", parsed(&ceiling));
    let lines = lines(&StatusReport {
        now: NOW,
        health: HealthProbe {
            reachable: false,
            detail: Some("ECONNREFUSED".into()),
            ..HealthProbe::default()
        },
        providers: r,
        ceilings,
        campaigns: CampaignsRead {
            readable: false,
            path: "/x/campaigns.db".to_owned(),
            lists: CampaignLists::default(),
        },
        update: UpdateRead {
            path: d.clone(),
            ..UpdateRead::default()
        },
    });
    let has = |line: &str| lines.iter().any(|l| l == line);
    assert!(has("Health: unreachable — ECONNREFUSED"), "{lines:?}");
    let openai = lines.iter().find(|l| l.starts_with("- openai")).unwrap();
    assert!(
        openai.contains("down, 1 failure, retry in 1 h — quota exhausted"),
        "{openai}"
    );
    assert!(has("Campaign: /x/campaigns.db not readable"), "{lines:?}");
    assert!(
        has(
            "Context ceiling learned: opencode answers below 57000 tokens — planning at 45600 (10 min ago)"
        ),
        "{lines:?}"
    );
    assert!(has("Last auto-update: none recorded"), "{lines:?}");
}

#[test]
fn says_when_the_health_file_is_missing_instead_of_pretending_all_is_healthy() {
    let (_temp, d) = folder();
    let r = read_provider_benches(&format!("{d}/provider-health.json"), NOW);
    assert!(!r.readable);
    let lines = lines(&StatusReport {
        now: NOW,
        health: HealthProbe {
            reachable: true,
            status: Some(Value::from("ok")),
            uptime_seconds: Some(5400.0),
            detail: None,
        },
        providers: r,
        ceilings: Object::new(),
        campaigns: CampaignsRead {
            readable: true,
            path: "p".to_owned(),
            lists: CampaignLists::default(),
        },
        update: UpdateRead {
            path: "/none".to_owned(),
            ..UpdateRead::default()
        },
    });
    assert_eq!(lines[0], "Health: ok (up 1 h 30 min)");
    assert!(
        lines[1].contains("not readable — no bench record"),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l == "Campaign: none active"));
}

#[test]
fn reads_the_live_campaign_the_revive_appointment_and_the_last_terminal_one_from_the_database() {
    let (_temp, d) = folder();
    store(
        &d,
        vec![
            campaign("cmp_active", |_| {}),
            campaign("cmp_failed", |c| {
                c.state = CampaignState::Failed;
                c.last_error = Some("NOT DELIVERED — proofs missing".into());
                c.auto_revive_at = Some(NOW + 900_000.0);
                c.updated_at = NOW - 60_000.0;
            }),
            campaign("cmp_done", |c| {
                c.state = CampaignState::Done;
                c.updated_at = NOW - 7_200_000.0;
            }),
        ],
    );
    let report = gather(
        &d,
        Some(HEALTH_URL),
        Some(Rc::new(Health(r#"{"status":"ok","uptime":42}"#))),
    );
    assert!(report.campaigns.readable);
    assert_eq!(ids(&report.campaigns.lists.active), ["cmp_active"]);
    assert_eq!(ids(&report.campaigns.lists.awaiting_revive), ["cmp_failed"]);
    let last = report.campaigns.lists.last_terminal.as_ref().unwrap();
    assert_eq!(last.id, "cmp_done");
    let lines = lines(&report);
    assert_eq!(lines[0], "Health: ok (up 42 s)");
    let has = |line: &str| lines.iter().any(|l| l == line);
    assert!(
        has(
            r#"Campaign cmp_active: executing, milestone 2/2 "Trade caravans" (running), updated 2 min ago"#
        ),
        "{lines:?}"
    );
    assert!(
        has("Campaign cmp_failed: failed, auto-revive in 15 min — NOT DELIVERED — proofs missing"),
        "{lines:?}"
    );
    // An active campaign exists, so the terminal one is not repeated as "last".
    assert!(!lines.iter().any(|l| l.starts_with("Last campaign")));
}

#[test]
fn reads_the_campaign_database_without_migrating_it() {
    let (_temp, d) = folder();
    let path = store(&d, vec![campaign("cmp_active", |_| {})]);
    // An older daemon's database: one migration not applied yet.
    let older = sb_sqlite::open_existing_database(&path, false).unwrap();
    sb_sqlite::exec(
        &older,
        "ALTER TABLE campaigns DROP COLUMN verified_sessions",
    )
    .unwrap();
    drop(older);

    let report = gather(
        &d,
        Some(HEALTH_URL),
        Some(Rc::new(Health(r#"{"status":"ok","uptime":1}"#))),
    );
    assert!(report.campaigns.readable);
    assert_eq!(ids(&report.campaigns.lists.active), ["cmp_active"]);
    let check = sb_sqlite::open_existing_database(&path, true).unwrap();
    let columns: Vec<String> = sb_sqlite::all(&check, "PRAGMA table_info(campaigns)", &[])
        .unwrap()
        .iter()
        .map(|row| row.get("name").and_then(Value::as_str).unwrap())
        .map(|name| name.to_string_lossy())
        .collect();
    assert!(columns.iter().any(|c| c == "id"));
    assert!(!columns.iter().any(|c| c == "verified_sessions"));
}

#[test]
fn falls_back_to_the_last_terminal_campaign_when_nothing_is_active() {
    let done = campaign("cmp_done", |c| {
        c.state = CampaignState::Done;
        c.updated_at = NOW - 7_200_000.0;
    });
    let lines = lines(&StatusReport {
        now: NOW,
        health: HealthProbe::default(),
        providers: ProviderBenches {
            readable: true,
            path: "p".to_owned(),
            benched: Vec::new(),
            total: 2,
        },
        ceilings: Object::new(),
        campaigns: CampaignsRead {
            readable: true,
            path: "p".to_owned(),
            lists: CampaignLists {
                last_terminal: Some(snapshot_of(&done)),
                ..CampaignLists::default()
            },
        },
        update: UpdateRead {
            path: "/none".to_owned(),
            ..UpdateRead::default()
        },
    });
    let has = |line: &str| lines.iter().any(|l| l == line);
    assert!(
        has("Providers: no bench in effect (2 tracked)"),
        "{lines:?}"
    );
    assert!(has("Last campaign cmp_done: done 2 h ago"), "{lines:?}");
}

#[test]
fn a_health_endpoint_that_sends_headers_and_then_never_finishes_its_body_does_not_hang_status_codex_2026_09_11_13()
 {
    let (_temp, d) = folder();
    let started = Instant::now();
    let report = gather(&d, Some(HEALTH_URL), Some(Rc::new(Trickle)));
    assert!(started.elapsed().as_millis() < 5_000);
    assert!(!report.health.reachable);
    let detail = report.health.detail.unwrap().to_string_lossy();
    assert!(detail.contains("aborted"), "{detail}");
}

fn event(at: f64, kind: &str, from: &str, to: &str, reason: Option<&str>) -> Object {
    update_event(
        at,
        kind,
        Some(Value::from(from)),
        Some(Value::from(to)),
        reason.map(Into::into),
    )
}

fn kind(event: &Value) -> String {
    let kind = event.as_object().and_then(|e| e.get("kind"));
    kind.and_then(Value::as_str).unwrap().to_string_lossy()
}

#[test]
fn update_history_appends_caps_at_the_limit_and_the_last_event_is_what_status_prints() {
    let (_temp, d) = folder();
    fs::create_dir_all(format!("{d}/.strada")).unwrap();
    for i in 0..HISTORY_LIMIT + 5 {
        let at = NOW + i as f64;
        record_update_event(&d, event(at, "pulled", "aaaaaaaa1", "bbbbbbbb2", None));
    }
    let failed = Some("npm run build failed");
    record_update_event(
        &d,
        event(NOW + 100.0, "rolled-back", "bbbbbbbb2", "aaaaaaaa1", failed),
    );
    let history = read_update_history(&d);
    assert_eq!(history.len(), HISTORY_LIMIT);
    assert_eq!(kind(history.last().unwrap()), "rolled-back");
    let line = describe_update_event(history.last(), NOW + 100.0 + 30_000.0).unwrap();
    assert_eq!(
        line.to_string_lossy(),
        "Last auto-update: rolled-back bbbbbbbb → aaaaaaaa 30 s ago (npm run build failed)"
    );
}

#[test]
fn says_when_the_auto_updater_is_holding_back_after_a_failed_update_and_why() {
    let (_temp, d) = folder();
    write(
        format!("{d}/.strada/auto-update-hold.json"),
        &format!(
            r#"{{"target":"5836de7887cdc16efe33b5ad5b4b5ba75f553ab5","step":"npm run build",
"cause":"Command timed out after 900 s: npm run build\nlast output: transforming (1200) src/App.tsx",
"at":{},"failures":2,"retryAfter":{}}}"#,
            NOW - 3_600_000.0,
            NOW + 11.0 * 3_600_000.0
        ),
    );
    let report = gather(&d, None, None);
    let lines = lines(&report);
    let line = lines
        .iter()
        .find(|l| l.starts_with("Auto-update held back"))
        .unwrap();
    for part in [
        "5836de78 failed at npm run build 1 h ago",
        "Command timed out after 900 s",
        "2 failures in a row",
        "in 11 h",
    ] {
        assert!(line.contains(part), "{line}");
    }
}

#[test]
fn update_history_a_corrupt_file_reads_as_empty_and_is_overwritten_never_thrown() {
    let (_temp, d) = folder();
    write(format!("{d}/.strada/auto-update.json"), "{not json");
    assert!(read_update_history(&d).is_empty());
    let deferred = update_event(NOW, "deferred", None, None, Some("local changes".into()));
    record_update_event(&d, deferred);
    let kinds: Vec<String> = read_update_history(&d).iter().map(kind).collect();
    assert_eq!(kinds, ["deferred"]);
}
