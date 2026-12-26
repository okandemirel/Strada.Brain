//! `campaign-storage.test.ts`, with the same names, and `campaign-status-failed.test.ts`'s case
//! on the boot sweep's list.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use sb_acceptance::campaign::campaign_storage::{
    CampaignStorage, CampaignStorageOptions, InputExtras, JudgementEntry, StoredCampaign, codec,
};
use sb_acceptance::campaign::model::*;
use sb_acceptance::campaign::scope_types::*;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_replay::TempDir;
use sb_sqlite::{Db, Handle};
use sha2::{Digest, Sha256};

const NOW: f64 = 1_800_000_000_000.0;
const DEFAULT_PATH: &str = "Assets/StradaAcceptance/M1/Acceptance_M1.cs";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn v(text: &str) -> Value {
    json::parse(text).unwrap()
}

fn milestone(text: &str) -> CampaignMilestone {
    codec::decode_milestone(&v(text))
}

fn campaign(id: &str) -> Campaign {
    Campaign {
        id: id.into(),
        chat_id: "cli-local".into(),
        channel_type: "cli".into(),
        user_id: "u1".into(),
        conversation_id: None,
        project_root: "/tmp/project".into(),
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
            milestone(
                r#"{"id":"m1","title":"Sprint A","prompt":"build foundations","status":"running","attempts":1,"taskId":"task_1"}"#,
            ),
            milestone(
                r#"{"id":"m2","title":"Sprint B","prompt":"build mechanics","status":"pending","attempts":0}"#,
            ),
        ],
        current_milestone: 0.0,
        created_at: NOW,
        updated_at: NOW,
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: None,
        requirements_unreadable: None,
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState::default(),
    }
}

fn with(id: &str, change: impl FnOnce(&mut Campaign)) -> StoredCampaign {
    let mut c = campaign(id);
    change(&mut c);
    c.into()
}

struct World {
    dir: TempDir,
    db: Db,
    storage: CampaignStorage,
}

fn path_in(dir: &TempDir) -> String {
    format!("{}/campaigns.db", dir.path())
}

fn open(db: &Db, path: &str) -> CampaignStorage {
    CampaignStorage::new(db.clone(), path, CampaignStorageOptions::default()).unwrap()
}

fn world() -> World {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let storage = open(&db, &path_in(&dir));
    World { dir, db, storage }
}

impl World {
    fn reopen(&mut self) {
        self.storage.close().unwrap();
        self.storage = open(&self.db, &path_in(&self.dir));
    }

    fn raw(&self) -> Raw {
        Raw::new(&self.db, &path_in(&self.dir))
    }

    fn get(&self, id: &str) -> StoredCampaign {
        self.storage.get(id).unwrap().unwrap()
    }

    fn save(&self, c: impl Into<StoredCampaign>) {
        self.storage.save(&c.into()).unwrap();
    }
}

/// A second connection to the file, as a person with a shell has.
struct Raw {
    db: Db,
    handle: Handle,
}

impl Raw {
    fn new(db: &Db, path: &str) -> Raw {
        Raw {
            db: db.clone(),
            handle: db.open(path).unwrap(),
        }
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<usize, sb_sqlite::DbError> {
        self.db
            .with(&self.handle, move |c| sb_sqlite::run(c, sql, &params))
    }

    fn exec(&self, sql: &'static str) {
        self.db
            .with(&self.handle, move |c| sb_sqlite::exec(c, sql))
            .unwrap();
    }

    fn get(&self, sql: &'static str, params: Vec<Value>) -> Object {
        self.db
            .with(&self.handle, move |c| sb_sqlite::get(c, sql, &params))
            .unwrap()
            .unwrap()
    }
}

fn update(w: &World, sql: &'static str, value: &str, id: &str) {
    w.raw().run(sql, vec![value.into(), id.into()]).unwrap();
}

fn ids(campaigns: Vec<StoredCampaign>) -> Vec<String> {
    campaigns.iter().map(|c| c.id.clone()).collect()
}

fn found(c: Result<Option<StoredCampaign>, impl std::fmt::Debug>) -> Option<String> {
    c.unwrap().map(|c| c.id.clone())
}

// ---- CampaignStorage --------------------------------------------------------------------------

#[test]
fn round_trips_a_campaign_with_its_milestone_ladder() {
    let w = world();
    w.save(campaign("campaign_test_1"));
    let loaded = w.get("campaign_test_1");
    assert_eq!(loaded.state, CampaignState::Executing);
    assert_eq!(loaded.milestones.len(), 2);
    assert_eq!(
        loaded.milestones[0].evidence.task_id.as_deref(),
        Some("task_1")
    );
    assert_eq!(loaded.chat_id, "cli-local");
}

#[test]
fn round_trips_the_revive_counters_a_field_with_no_column_reads_back_undefined() {
    let w = world();
    w.save(with("a", |c| {
        c.delivery.unmeasurable_revives = Some(2.0);
        c.delivery.implementation_revives = Some(1.0);
    }));
    assert_eq!(w.get("a").delivery.unmeasurable_revives, Some(2.0));
    assert_eq!(w.get("a").delivery.implementation_revives, Some(1.0));
    w.save(campaign("fresh"));
    assert_eq!(w.get("fresh").delivery.implementation_revives, None);
}

#[test]
fn round_trips_the_session_coverage_accumulated_across_runs() {
    let w = world();
    let sessions = |artifact: char, indices: &[f64]| VerifiedSessions {
        artifact: artifact.to_string().repeat(64),
        indices: indices.to_vec(),
        ..VerifiedSessions::default()
    };
    w.save(with("a", |c| {
        c.delivery.verified_sessions = Some(sessions('a', &[1.0, 3.0, 6.0]));
    }));
    assert_eq!(
        w.get("a").delivery.verified_sessions,
        Some(sessions('a', &[1.0, 3.0, 6.0]))
    );
    w.save(campaign("c_none"));
    assert_eq!(w.get("c_none").delivery.verified_sessions, None);

    let sql = "UPDATE campaigns SET verified_sessions = ? WHERE id = ?";
    for bad in [
        "{not json",
        r#"{"indices":[1]}"#,
        r#"{"artifact":"a","indices":"1,2"}"#,
        r#"{"artifact":"a","indices":[0]}"#,
        r#"{"artifact":"a","indices":[1.5]}"#,
        r#"{"artifact":"a","indices":[]}"#,
    ] {
        update(&w, sql, bad, "a");
        assert_eq!(w.get("a").delivery.verified_sessions, None, "{bad}");
    }
    let repeated = format!(r#"{{"artifact":"{}","indices":[3,1,3]}}"#, "b".repeat(64));
    update(&w, sql, &repeated, "a");
    assert_eq!(
        w.get("a").delivery.verified_sessions,
        Some(sessions('b', &[1.0, 3.0]))
    );
}

#[test]
fn updates_state_on_re_save_upsert() {
    let w = world();
    let mut c: StoredCampaign = campaign("a").into();
    w.save(c.clone());
    c.state = CampaignState::AwaitingApproval;
    c.gdd_path = Some("docs/Game_GDD.md".into());
    w.save(c);
    let loaded = w.get("a");
    assert_eq!(loaded.state, CampaignState::AwaitingApproval);
    assert_eq!(loaded.gdd_path.as_deref(), Some("docs/Game_GDD.md"));
}

#[test]
fn list_active_returns_only_non_terminal_campaigns() {
    let w = world();
    for (id, state) in [
        ("c_active", CampaignState::Executing),
        ("c_waiting", CampaignState::AwaitingApproval),
        ("c_done", CampaignState::Done),
        ("c_failed", CampaignState::Failed),
    ] {
        w.save(with(id, |c| c.state = state));
    }
    let active = ids(w.storage.list_active().unwrap());
    assert!(active.contains(&"c_active".to_owned()) && active.contains(&"c_waiting".to_owned()));
    assert!(!active.contains(&"c_done".to_owned()) && !active.contains(&"c_failed".to_owned()));
}

#[test]
fn find_awaiting_approval_scopes_to_the_conversation() {
    let w = world();
    for (id, chat) in [("c1", "chat-a"), ("c2", "chat-b")] {
        w.save(with(id, |c| {
            c.chat_id = chat.into();
            c.state = CampaignState::AwaitingApproval;
        }));
    }
    let find = |chat| found(w.storage.find_awaiting_approval(chat, None));
    assert_eq!(find("chat-a").as_deref(), Some("c1"));
    assert_eq!(find("chat-b").as_deref(), Some("c2"));
    assert_eq!(find("chat-c"), None);
}

#[test]
fn survives_a_corrupt_milestones_column_instead_of_crashing_boot_resume() {
    let w = world();
    w.save(campaign("c_corrupt"));
    update(
        &w,
        "UPDATE campaigns SET milestones_json = ? WHERE id = ?",
        "{not json",
        "c_corrupt",
    );
    assert!(w.get("c_corrupt").milestones.is_empty());
}

// ---- findLatestRevivable ----------------------------------------------------------------------

fn done(id: &str, extra: &str) -> StoredCampaign {
    let text = format!(
        r#"{{"id":"m1","title":"Sprint","prompt":"p","status":"green","attempts":2{extra}}}"#
    );
    with(id, |c| {
        c.state = CampaignState::Done;
        c.milestones = vec![milestone(&text)];
    })
}

#[test]
fn revives_a_done_campaign_whose_final_sprint_still_carries_the_structural_refusal() {
    let w = world();
    w.save(done("c_done_refused", r#","structureRefused":true"#));
    assert_eq!(
        found(w.storage.find_latest_revivable("cli-local", None)).as_deref(),
        Some("c_done_refused")
    );
}

#[test]
fn leaves_a_plain_done_campaign_final() {
    let w = world();
    w.save(done("c_done_clean", ""));
    assert_eq!(
        found(w.storage.find_latest_revivable("cli-local", None)),
        None
    );
}

#[test]
fn still_finds_a_failed_campaign() {
    let w = world();
    w.save(with("c_failed", |c| c.state = CampaignState::Failed));
    assert_eq!(
        found(w.storage.find_latest_revivable("cli-local", None)).as_deref(),
        Some("c_failed")
    );
}

#[test]
fn comes_back_exactly_as_it_was_stored() {
    let w = world();
    let review = IndependentReview {
        ok: true,
        model: "fixture".into(),
        text: "Keep this exact opinion".into(),
        ms: 2.0,
        error: None,
        gate: None,
    };
    w.save(with("c_review", |c| {
        c.delivery.independent_review = Some(review.clone());
    }));
    assert_eq!(w.get("c_review").delivery.independent_review, Some(review));
    w.save(with("c_review_failed", |c| {
        c.delivery.independent_review = Some(IndependentReview {
            ok: false,
            model: "unknown".into(),
            text: JsString::default(),
            ms: 0.0,
            error: Some("no reviewer configured".into()),
            gate: None,
        });
    }));
    let failed = w
        .get("c_review_failed")
        .delivery
        .independent_review
        .clone()
        .unwrap();
    assert!(!failed.ok);
    assert_eq!(failed.error, Some("no reviewer configured".into()));
    w.save(campaign("c_no_review"));
    assert_eq!(w.get("c_no_review").delivery.independent_review, None);
}

// ---- the requirement queue --------------------------------------------------------------------

fn stored_queue(w: &World, raw: &str, id: &str) -> StoredCampaign {
    w.save(with(id, |c| {
        c.delivery.pending_coverage_gaps = Some(vec!["Save: absent".into()]);
    }));
    update(
        w,
        "UPDATE campaigns SET pending_coverage_gaps = ? WHERE id = ?",
        raw,
        id,
    );
    w.get(id)
}

#[test]
fn says_so_for_truncated_json_a_non_array_and_entries_it_cannot_use() {
    let w = world();
    let truncated = stored_queue(&w, r#"["Save: absent""#, "c_truncated");
    assert_eq!(truncated.delivery.coverage_queue_unreadable, Some(true));
    assert_eq!(truncated.delivery.pending_coverage_gaps, None);
    let object = stored_queue(&w, r#"{"Save": "absent"}"#, "c_object");
    assert_eq!(object.delivery.coverage_queue_unreadable, Some(true));
    let nulls = stored_queue(&w, "[null, null]", "c_nulls");
    assert_eq!(nulls.delivery.coverage_queue_unreadable, Some(true));
    let partial = stored_queue(&w, r#"["Save: absent", null, 7]"#, "c_partial");
    assert_eq!(
        partial.delivery.pending_coverage_gaps,
        Some(vec!["Save: absent".into()])
    );
    assert_eq!(partial.delivery.coverage_queue_unreadable, Some(true));
}

// The original holds this case twice under one name.
#[test]
fn keeps_the_flag_across_a_save() {
    let w = world();
    let mut loaded = stored_queue(&w, r#"["Save: absent""#, "c_survives");
    assert_eq!(loaded.delivery.coverage_queue_unreadable, Some(true));
    w.save(loaded.clone());
    assert_eq!(
        w.get("c_survives").delivery.coverage_queue_unreadable,
        Some(true)
    );
    loaded.delivery.coverage_queue_unreadable = None;
    loaded.delivery.pending_coverage_gaps = Some(vec!["Save: absent".into()]);
    w.save(loaded);
    let recovered = w.get("c_survives");
    assert_eq!(recovered.delivery.coverage_queue_unreadable, None);
    assert_eq!(
        recovered.delivery.pending_coverage_gaps,
        Some(vec!["Save: absent".into()])
    );
}

#[test]
fn says_nothing_of_the_kind_for_a_queue_that_is_genuinely_empty_or_readable() {
    let w = world();
    assert_eq!(
        stored_queue(&w, "[]", "c_empty")
            .delivery
            .coverage_queue_unreadable,
        None
    );
    assert_eq!(
        stored_queue(&w, "", "c_blank")
            .delivery
            .coverage_queue_unreadable,
        None
    );
    let good = stored_queue(&w, r#"["Save: absent", "Audio: absent"]"#, "c_good");
    assert_eq!(
        good.delivery.pending_coverage_gaps,
        Some(vec!["Save: absent".into(), "Audio: absent".into()])
    );
    assert_eq!(good.delivery.coverage_queue_unreadable, None);
    w.save(campaign("c_none"));
    assert_eq!(w.get("c_none").delivery.coverage_queue_unreadable, None);
}

#[test]
fn chat_lookups_skip_rows_another_project_owns_newest_first() {
    let w = world();
    let ours = |c: &StoredCampaign| c.project_root == "/tmp/game-b";
    let put = |id: &str, root: &str, state: CampaignState, updated: f64| {
        w.save(with(id, |c| {
            c.project_root = root.into();
            c.state = state;
            c.updated_at = updated;
        }));
    };
    put("b_old", "/tmp/game-b", CampaignState::Failed, NOW - 2000.0);
    put("a_new", "/tmp/game-a", CampaignState::Failed, NOW - 1000.0);
    put("a_live", "/tmp/game-a", CampaignState::Executing, NOW);
    let s = &w.storage;
    assert_eq!(
        found(s.find_latest_revivable("cli-local", None)).as_deref(),
        Some("a_new")
    );
    assert_eq!(
        found(s.find_latest_revivable("cli-local", Some(&ours))).as_deref(),
        Some("b_old")
    );
    assert!(s.has_active_for_chat("cli-local", None).unwrap());
    assert!(!s.has_active_for_chat("cli-local", Some(&ours)).unwrap());
    assert_eq!(
        found(s.find_active_for_chat("cli-local", Some(&ours))),
        None
    );
    put(
        "b_gate",
        "/tmp/game-b",
        CampaignState::AwaitingApproval,
        NOW,
    );
    w.save(with("a_gate", |c| {
        c.project_root = "/tmp/game-a".into();
        c.state = CampaignState::AwaitingApproval;
        c.created_at = NOW + 1.0;
    }));
    assert_eq!(
        found(s.find_awaiting_approval("cli-local", Some(&ours))).as_deref(),
        Some("b_gate")
    );
}

/// `campaign-status-failed.test.ts`.
#[test]
fn stays_out_of_the_list_the_boot_sweep_reads() {
    let w = world();
    w.save(with("stopped", |c| c.state = CampaignState::Failed));
    assert!(
        w.storage
            .list_recent_terminal(Some(50.0), false)
            .unwrap()
            .is_empty()
    );
}

// ---- schema migrations ------------------------------------------------------------------------

/// A database from before any added column, holding one delivered campaign.
fn legacy_database(db: &Db, path: &str) -> Raw {
    let raw = Raw::new(db, path);
    raw.exec(
        "CREATE TABLE campaigns (
      id TEXT PRIMARY KEY, chat_id TEXT NOT NULL, channel_type TEXT NOT NULL, user_id TEXT NOT NULL,
      conversation_id TEXT, project_root TEXT NOT NULL, state TEXT NOT NULL, idea_text TEXT, gdd_path TEXT,
      gdd_text TEXT, draft_task_id TEXT, draft_attempts INTEGER NOT NULL DEFAULT 0,
      milestones_json TEXT NOT NULL DEFAULT '[]', current_milestone INTEGER NOT NULL DEFAULT 0,
      created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_error TEXT);
    INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, created_at, updated_at)
      VALUES ('c_old', 'chat', 'cli', 'u', '/p', 'done', 1, 1);",
    );
    raw
}

#[test]
fn a_migration_that_fails_is_not_read_as_already_there_and_its_backfill_lands_with_its_column() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = path_in(&dir);
    let raw = legacy_database(&db, &path);
    // The backfill fails as a full disk would have it fail.
    raw.exec("CREATE TRIGGER boom BEFORE UPDATE ON campaigns BEGIN SELECT RAISE(ABORT, 'disk I/O error'); END");
    let failed = CampaignStorage::new(db.clone(), &path, CampaignStorageOptions::default());
    assert_eq!(
        failed.err().map(|e| e.to_string()).as_deref(),
        Some("disk I/O error")
    );
    raw.exec("DROP TRIGGER boom");
    let storage = open(&db, &path);
    let old = storage.get("c_old").unwrap().unwrap();
    assert_eq!(old.delivery.delivery_reported, Some(true));
    assert_eq!(old.state, CampaignState::Done);
}

static STATEMENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[test]
fn an_up_to_date_database_opens_again_without_altering_anything() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = path_in(&dir);
    open(&db, &path).close().unwrap();
    sb_sqlite::on_statement(|_, sql| {
        if sql.contains("ALTER TABLE") {
            STATEMENTS.lock().unwrap().push(sql.to_owned());
        }
    });
    let raw = Raw::new(&db, &path);
    let schema = |raw: &Raw| raw.get("SELECT group_concat(sql) AS s FROM sqlite_master", vec![]);
    let first = schema(&raw);
    open(&db, &path).close().unwrap();
    assert_eq!(schema(&raw), first);
    let altered = STATEMENTS.lock().unwrap();
    // Other tests of this binary alter their own old databases; none of them is this one.
    assert!(
        altered
            .iter()
            .all(|sql| sql.contains("ALTER TABLE campaigns"))
    );
}

// ---- the requirement ledger -------------------------------------------------------------------

fn row_json(rid: &str, status: &str, extra: &str) -> String {
    let outcome = if status == "passing" { "pass" } else { "fail" };
    format!(
        r#"{{"rid":"{rid}","encoded":"A graft never takes on a dead branch. [{rid}]","label":"G-04","text":"A graft never takes on a dead branch.","section":"7.4 Grafting","sectionPath":["7 Season Play","7.4 Grafting"],"sectionNumber":"7.4","line":120,"span":{{"start":4000,"end":4037}},"kind":"rule","source":"extracted","owner":"m1","ownership":[{{"milestoneId":"m1","reason":"covered-section","detail":"7.4 Grafting","atMs":1}}],"status":"{status}","checks":[{{"kind":"test","testName":"Strada.Acceptance.M1.Acceptance_M1.R1_{rid}","path":"{DEFAULT_PATH}","bodySha":"{sha}"}}],"last":{{"revision":"abc12345","runId":"run-1","atMs":2,"outcome":"{outcome}","detail":"observed 3"}},"gddSha256":"{gdd}","gddRevision":1{extra}}}"#,
        sha = "b".repeat(64),
        gdd = "a".repeat(64),
    )
}

fn ledger_json(rows: &[String]) -> String {
    format!(
        r#"{{"version":1,"gddSha256":"{gdd}","gddRevision":1,"extractedAtMs":1700000000000,"rows":[{rows}],"overflow":{{"count":2,"sections":["9 Appendix"]}},"numberingGaps":[{{"series":"G-","missing":["G-07"],"detail":"G-07 is never defined"}}],"llmAdded":1}}"#,
        gdd = "a".repeat(64),
        rows = rows.join(",")
    )
}

fn ledger(rows: &[(&str, &str)]) -> RequirementLedger {
    let rows: Vec<String> = rows.iter().map(|(rid, s)| row_json(rid, s, "")).collect();
    codec::decode_ledger(&v(&ledger_json(&rows)))
}

#[test]
fn round_trips_the_ledger_and_when_the_scope_gate_first_ran() {
    let mut w = world();
    let written = codec::decode_ledger(&v(&ledger_json(&[
        row_json("r1", "passing", ""),
        row_json(
            "r2",
            "open",
            r#","bounds":{"kind":"range","lo":0.17,"hi":0.29,"unit":"s"}"#,
        ),
    ])));
    w.save(with("c_ledger", |c| {
        c.requirements = Some(written.clone());
        c.scope_gate_since = Some(1_700_000_123_456.0);
    }));
    w.reopen();
    let loaded = w.get("c_ledger");
    assert_eq!(loaded.requirements, Some(written));
    assert_eq!(loaded.scope_gate_since, Some(1_700_000_123_456.0));
    assert_eq!(loaded.requirements_unreadable, None);
    w.save(campaign("c_none"));
    let none = w.get("c_none");
    assert_eq!(none.requirements, None);
    assert_eq!(none.requirements_unreadable, None);
    assert_eq!(none.scope_gate_since, None);
    assert_eq!(none.check_faults, None);
}

#[test]
fn derives_check_faults_from_the_rows_status_so_the_list_and_the_rows_cannot_disagree() {
    let w = world();
    w.save(with("c_faults", |c| {
        c.requirements = Some(ledger(&[
            ("r1", "check-fault"),
            ("r2", "passing"),
            ("r3", "check-fault"),
        ]));
        c.check_faults = Some(vec!["stale-rid".into()]);
    }));
    assert_eq!(
        w.get("c_faults").check_faults,
        Some(vec!["r1".into(), "r3".into()])
    );
    w.save(with("c_faults", |c| {
        c.requirements = Some(ledger(&[("r1", "passing"), ("r3", "waived")]));
    }));
    assert_eq!(w.get("c_faults").check_faults, None);
}

#[test]
fn flags_an_unreadable_ledger_instead_of_reading_it_as_no_ledger_and_a_save_keeps_its_bytes() {
    let w = world();
    let valid = ledger(&[("r1", "passing")]);
    let row = row_json("r1", "passing", "");
    let text = ledger_json(std::slice::from_ref(&row));
    let with_row = |from: &str, to: &str| ledger_json(&[row.replace(from, to)]);
    let damaged = [
        r#"{"version":1,"rows":["#.to_owned(),
        "[]".to_owned(),
        "null".to_owned(),
        text.replace(r#""version":1"#, r#""version":2"#),
        text.replace(&format!(r#""rows":[{row}]"#), r#""rows":"r1""#),
        text.replacen(
            &format!(r#""gddSha256":"{}""#, "a".repeat(64)),
            r#""gddSha256":7"#,
            1,
        ),
        text.replace(
            r#""overflow":{"count":2,"sections":["9 Appendix"]}"#,
            r#""overflow":null"#,
        ),
        with_row(r#""status":"passing""#, r#""status":"closed""#),
        with_row(r#""kind":"rule""#, r#""kind":"vibe""#),
        with_row(r#""rid":"r1""#, r#""rid":"""#),
        with_row(r#""checks":["#, r#""x":["#),
        with_row(r#""ownership":["#, r#""ownership":{},"x":["#),
        ledger_json(&[row.clone(), row_json("r1", "failing", "")]),
        ledger_json(&[row.clone(), "null".to_owned()]),
    ];
    let flagged = |id: &str| w.get(id).requirements_unreadable;
    for (i, raw) in damaged.iter().enumerate() {
        let id = format!("c_bad_{i}");
        w.save(with(&id, |c| c.requirements = Some(valid.clone())));
        update(
            &w,
            "UPDATE campaigns SET requirements_json = ? WHERE id = ?",
            raw,
            &id,
        );
        let mut loaded = w.get(&id);
        assert_eq!(flagged(&id), Some(true), "{raw}");
        assert_eq!(loaded.requirements, None);
        loaded.state = CampaignState::Failed;
        w.save(loaded);
        let stored = w.raw().get(
            "SELECT requirements_json AS r FROM campaigns WHERE id = ?",
            vec![id.as_str().into()],
        );
        assert_eq!(stored.get("r"), Some(&Value::from(raw.as_str())));
        assert_eq!(flagged(&id), Some(true));
        assert_eq!(w.get(&id).state, CampaignState::Failed);
    }
    let mut loaded = w.get("c_bad_0");
    loaded.requirements = Some(valid.clone());
    w.save(loaded);
    let recovered = w.get("c_bad_0");
    assert_eq!(recovered.requirements, Some(valid));
    assert_eq!(recovered.requirements_unreadable, None);
}

// ---- acceptance files -------------------------------------------------------------------------

/// A BOM, CRLF, a NUL, Turkish, an emoji, tabs and trailing spaces.
const TRICKY_SOURCE: &str = "\u{feff}using NUnit.Framework;\r\nnamespace Strada.Acceptance.M1 {\r\n\t// REQ r1 — ölü dala aşı tutmaz 🎮\u{0}\r\n}\n  ";

fn acceptance(milestone: &str, path: &str, source: &str, revisions: f64) -> AcceptanceSource {
    AcceptanceSource {
        milestone_id: milestone.into(),
        path: path.into(),
        sha256: sha(source.as_bytes()),
        source: source.into(),
        writer: AcceptanceWriter {
            provider: "opencode".into(),
            model: "cheap-model".into(),
            independence: WriterIndependence::DifferentModel,
        },
        revisions,
        tests: vec![AcceptanceTestRef {
            rid: "r1".into(),
            test_name: "Strada.Acceptance.M1.Acceptance_M1.R1_r1".into(),
            body_sha: "c".repeat(64),
            constructs: None,
            writer: None,
            check: None,
        }],
    }
}

fn tricky() -> AcceptanceSource {
    acceptance("m1", DEFAULT_PATH, TRICKY_SOURCE, 1.0)
}

#[test]
fn list_acceptance_returns_exactly_the_bytes_that_were_put() {
    let mut w = world();
    let file = tricky();
    w.storage.put_acceptance("c1", &file, 1000.0).unwrap();
    w.reopen();
    let listed = w.storage.list_acceptance("c1", None).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file, file);
    assert_eq!(listed[0].written_at_ms, 1000.0);
    let stored_bytes = TRICKY_SOURCE.as_bytes();
    let stored = w.raw().get(
        "SELECT typeof(source) AS t, length(source) AS n FROM campaign_acceptance",
        vec![],
    );
    assert_eq!(stored.get("t"), Some(&Value::from("blob")));
    assert_eq!(
        stored.get("n"),
        Some(&Value::from(stored_bytes.len() as f64))
    );
}

#[test]
fn keys_files_by_campaign_and_path_a_rewrite_replaces_other_campaigns_and_milestones_are_untouched()
{
    let w = world();
    let second = "Assets/StradaAcceptance/M2/Acceptance_M2.cs";
    let put = |campaign: &str, file: &AcceptanceSource, at: f64| {
        w.storage.put_acceptance(campaign, file, at).unwrap();
    };
    put("c1", &tricky(), 1000.0);
    put("c1", &acceptance("m2", second, TRICKY_SOURCE, 1.0), 1001.0);
    put("c2", &tricky(), 1002.0);
    let rewritten = "namespace Strada.Acceptance.M1 { }\n";
    put(
        "c1",
        &acceptance("m1", DEFAULT_PATH, rewritten, 2.0),
        2000.0,
    );
    let c1 = w.storage.list_acceptance("c1", None).unwrap();
    let summary: Vec<(&str, f64, f64)> = c1
        .iter()
        .map(|f| (f.file.path.as_str(), f.file.revisions, f.written_at_ms))
        .collect();
    assert_eq!(
        summary,
        [(DEFAULT_PATH, 2.0, 2000.0), (second, 1.0, 1001.0)]
    );
    assert_eq!(c1[0].file.source, JsString::from(rewritten));
    let m2 = w.storage.list_acceptance("c1", Some("m2")).unwrap();
    assert_eq!(m2.len(), 1);
    assert_eq!(m2[0].file.milestone_id, "m2");
    let c2 = w.storage.list_acceptance("c2", None).unwrap();
    assert_eq!(c2.len(), 1);
    assert_eq!(c2[0].file.source, JsString::from(TRICKY_SOURCE));
}

#[test]
fn refuses_to_store_a_file_it_could_not_give_back_identically_or_one_outside_the_acceptance_folder()
{
    let w = world();
    let refusal = |file: &AcceptanceSource| {
        w.storage
            .put_acceptance("c1", file, 1.0)
            .unwrap_err()
            .to_string()
    };
    let mut wrong = tricky();
    wrong.sha256 = "0".repeat(64);
    assert!(refusal(&wrong).contains("sha256"));
    let mut lone = tricky();
    let mut units: Vec<u16> = "class A { /* ".encode_utf16().collect();
    units.push(0xd800);
    units.extend(" */ }".encode_utf16());
    lone.source = JsString::from_units(units);
    lone.sha256 = sha(lone.source.to_string_lossy().as_bytes());
    assert!(refusal(&lone).contains("UTF-8"));
    for path in [
        "Assets/Scripts/Player.cs",
        "Assets/StradaAcceptance",
        "Assets/StradaAcceptance/../Scripts/Player.cs",
        "Assets/StradaAcceptance/M1/./x.cs",
        "Assets/StradaAcceptance//x.cs",
        "/Assets/StradaAcceptance/M1/x.cs",
        "Assets\\StradaAcceptance\\M1\\x.cs",
        "Assets/StradaAcceptanceX/x.cs",
    ] {
        let mut outside = tricky();
        outside.path = path.into();
        assert!(
            refusal(&outside).contains("Assets/StradaAcceptance"),
            "{path}"
        );
    }
    assert!(w.storage.list_acceptance("c1", None).unwrap().is_empty());
}

#[test]
fn fails_loudly_when_a_stored_file_no_longer_hashes_to_its_sha256() {
    let w = world();
    w.storage.put_acceptance("c1", &tricky(), 1.0).unwrap();
    w.raw()
        .run(
            "UPDATE campaign_acceptance SET source = CAST(? AS BLOB)",
            vec!["tampered".into()],
        )
        .unwrap();
    let error = w
        .storage
        .list_acceptance("c1", None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("Acceptance_M1.cs") && error.contains("sha256"),
        "{error}"
    );
}

#[test]
fn fails_loudly_when_a_stored_file_s_writer_and_tests_cannot_be_read() {
    let w = world();
    w.storage.put_acceptance("c1", &tricky(), 1.0).unwrap();
    w.raw()
        .run(
            "UPDATE campaign_acceptance SET meta_json = ?",
            vec![r#"{"writer":"#.into()],
        )
        .unwrap();
    let error = w
        .storage
        .list_acceptance("c1", None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Acceptance_M1.cs"), "{error}");
}

// ---- the judge's verdicts ---------------------------------------------------------------------

fn input(milestone_id: &str) -> GreenInput {
    let own = row_json("r1", "failing", "");
    let text = format!(
        r#"{{"milestoneId":"{milestone_id}","mode":"shadow","revision":"abc12345","compile":{{"ran":true,"ok":true}},"tamper":[],"own":[{own}],"regression":[],"results":{{"r1":{{"revision":"abc12345","runId":"run-1","atMs":5,"outcome":"fail","detail":"Expected 3 but was 4 — ünlü"}}}},"sources":[],"integrity":{{"terminalKeys":["task_stuck"],"worst":"task_stuck","source":"spine","workerModels":["worker-model"]}},"gates":{{"visualEvidence":"pass","noWork":"pass","art":"not-armed","prosOnly":"pass"}},"proseFailure":false}}"#
    );
    let mut decoded = codec::decode_green_input(&v(&text));
    decoded.sources = vec![tricky()];
    decoded
}

fn red() -> Judgement {
    Judgement::NotGreen {
        state: ReasonClass::Red,
        reasons: vec![GreenReason {
            reason_class: ReasonClass::Red,
            code: GreenReasonCode::RowFailing,
            detail: "G-04 failed".into(),
            rid: Some("r1".into()),
            test_name: Some("Strada.Acceptance.M1.Acceptance_M1.R1_r1".into()),
            terminal: None,
        }],
    }
}

fn green() -> Judgement {
    Judgement::Green {
        basis: GreenBasis::Proven,
        caveats: vec!["terminal key task_stuck overridden: scope proven".into()],
    }
}

fn append(s: &CampaignStorage, campaign: &str, key: &str, at: f64, milestone: &str, j: Judgement) {
    s.append_judgement(&JudgementEntry {
        campaign_id: campaign.into(),
        attempt_key: key.into(),
        at_ms: at,
        input: input(milestone),
        judgement: j,
        unjudged: InputExtras::default(),
    })
    .unwrap();
}

#[test]
fn keeps_every_verdict_with_the_whole_input_that_reached_it() {
    let mut w = world();
    let first = w
        .storage
        .append_judgement(&JudgementEntry {
            campaign_id: "c1".into(),
            attempt_key: "m1#2".into(),
            at_ms: 10.0,
            input: input("m1"),
            judgement: red(),
            unjudged: InputExtras::default(),
        })
        .unwrap();
    append(&w.storage, "c1", "m1#2", 10.0, "m1", green());
    append(&w.storage, "c1", "m2#1", 5.0, "m2", green());
    append(&w.storage, "c2", "m1#1", 1.0, "m1", red());
    w.reopen();
    let m1 = w.storage.list_judgements("c1", Some("m1")).unwrap();
    let verdicts: Vec<&Value> = m1.iter().map(|j| &j.judgement).collect();
    assert_eq!(
        verdicts,
        [
            &codec::encode_judgement(&red()),
            &codec::encode_judgement(&green())
        ]
    );
    assert_eq!(m1[0], first);
    assert_eq!(
        codec::decode_green_input(m1[0].input.as_ref().unwrap()),
        input("m1")
    );
    let text = json::stringify(&codec::encode_green_input(&input("m1"))).unwrap();
    assert_eq!(first.input_sha256, sha(text.as_bytes()));
    let all: Vec<(String, f64)> = w
        .storage
        .list_judgements("c1", None)
        .unwrap()
        .iter()
        .map(|j| (j.milestone_id.clone(), j.at_ms))
        .collect();
    assert_eq!(
        all,
        [
            ("m2".to_owned(), 5.0),
            ("m1".to_owned(), 10.0),
            ("m1".to_owned(), 10.0)
        ]
    );
    assert_eq!(w.storage.list_judgements("c2", None).unwrap().len(), 1);
    assert!(w.storage.list_judgements("c3", None).unwrap().is_empty());
}

#[test]
fn refuses_to_change_or_remove_a_verdict_once_it_is_written() {
    let w = world();
    append(&w.storage, "c1", "m1#1", 1.0, "m1", red());
    let raw = w.raw();
    for sql in [
        "UPDATE campaign_judgements SET green = 1",
        "DELETE FROM campaign_judgements",
    ] {
        let error = raw.run(sql, vec![]).unwrap_err();
        assert!(error.to_string().contains("append-only"), "{error}");
    }
    let listed = w.storage.list_judgements("c1", None).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].judgement, codec::encode_judgement(&red()));
}

#[test]
fn lists_a_verdict_whose_stored_input_no_longer_replays_and_says_why() {
    let w = world();
    append(&w.storage, "c1", "m1#1", 1.0, "m1", red());
    let raw = w.raw();
    raw.exec("DROP TRIGGER campaign_judgements_no_update");
    raw.run(
        "UPDATE campaign_judgements SET input_json = ?",
        vec![r#"{"revision":"forged"}"#.into()],
    )
    .unwrap();
    let listed = w.storage.list_judgements("c1", None).unwrap();
    assert_eq!(listed[0].judgement, codec::encode_judgement(&red()));
    assert_eq!(listed[0].input, None);
    assert!(
        listed[0]
            .unreadable
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("sha256")
    );
}

// ---- an older database ------------------------------------------------------------------------

/// `campaigns.db` as every release before the scope gate left it.
fn pre_scope_database(db: &Db, path: &str) -> Raw {
    open(db, path).close().unwrap();
    let raw = Raw::new(db, path);
    raw.exec(
        "DROP TABLE IF EXISTS campaign_acceptance; DROP TABLE IF EXISTS campaign_judgements;
         ALTER TABLE campaigns DROP COLUMN requirements_json;
         ALTER TABLE campaigns DROP COLUMN scope_gate_since;
         INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, created_at, updated_at)
         VALUES ('c_old', 'chat', 'cli', 'u', '/p', 'executing', 1, 1);",
    );
    raw
}

#[test]
fn opens_gains_the_columns_and_tables_and_reads_null_as_no_ledger() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = path_in(&dir);
    let raw = pre_scope_database(&db, &path);
    let storage = open(&db, &path);
    for (name, sql) in [
        (
            "requirements_json",
            "SELECT count(*) AS n FROM pragma_table_info('campaigns') WHERE name = ?",
        ),
        (
            "scope_gate_since",
            "SELECT count(*) AS n FROM pragma_table_info('campaigns') WHERE name = ?",
        ),
        (
            "started_from",
            "SELECT count(*) AS n FROM pragma_table_info('campaigns') WHERE name = ?",
        ),
        (
            "campaign_acceptance",
            "SELECT count(*) AS n FROM sqlite_master WHERE type = 'table' AND name = ?",
        ),
        (
            "campaign_judgements",
            "SELECT count(*) AS n FROM sqlite_master WHERE type = 'table' AND name = ?",
        ),
    ] {
        let found = raw.get(sql, vec![name.into()]);
        assert_eq!(found.get("n"), Some(&Value::from(1.0)), "{name}");
    }
    let old = storage.get("c_old").unwrap().unwrap();
    assert_eq!(old.started_from, None);
    assert_eq!(old.requirements, None);
    assert_eq!(old.requirements_unreadable, None);
    assert_eq!(old.check_faults, None);
    assert_eq!(old.scope_gate_since, None);
    assert!(storage.list_acceptance("c_old", None).unwrap().is_empty());
    assert!(storage.list_judgements("c_old", None).unwrap().is_empty());

    // The migrated database takes everything the scope gate stores.
    let mut now = old;
    now.campaign.requirements = Some(ledger(&[("r1", "open")]));
    now.campaign.scope_gate_since = Some(7.0);
    now.campaign.started_from = Some(StartedFrom::NamedDesign);
    storage.save(&now).unwrap();
    let door = || storage.get("c_old").unwrap().unwrap().started_from;
    assert_eq!(door(), Some(StartedFrom::NamedDesign));
    // A later save that does not carry the door keeps what was recorded.
    let mut later = storage.get("c_old").unwrap().unwrap();
    later.campaign.started_from = None;
    storage.save(&later).unwrap();
    assert_eq!(door(), Some(StartedFrom::NamedDesign));
    storage.put_acceptance("c_old", &tricky(), 8.0).unwrap();
    append(&storage, "c_old", "m1#1", 9.0, "m1", red());
    let read = storage.get("c_old").unwrap().unwrap();
    assert_eq!(read.scope_gate_since, Some(7.0));
    assert_eq!(storage.list_acceptance("c_old", None).unwrap().len(), 1);
    assert_eq!(storage.list_judgements("c_old", None).unwrap().len(), 1);
}

#[test]
fn a_read_only_open_of_an_older_database_reads_no_checks_and_no_verdicts_instead_of_throwing() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = path_in(&dir);
    pre_scope_database(&db, &path);
    let options = CampaignStorageOptions { read_only: true };
    let storage = CampaignStorage::new(db.clone(), &path, options).unwrap();
    assert!(storage.list_acceptance("c_old", None).unwrap().is_empty());
    assert!(storage.list_judgements("c_old", None).unwrap().is_empty());
    assert_eq!(storage.get("c_old").unwrap().unwrap().requirements, None);
}

/// Not in the original's tests: what the judge does not read is stored where the original's
/// objects hold it.
#[test]
fn a_verdict_s_input_keeps_the_write_times_and_node_counts_the_judge_does_not_read() {
    let w = world();
    let mut given = input("m1");
    if let Some(integrity) = given.integrity.as_mut() {
        integrity.infrastructure_errors = Some(0.0);
    }
    w.storage
        .append_judgement(&JudgementEntry {
            campaign_id: "c1".into(),
            attempt_key: "m1#1".into(),
            at_ms: 1.0,
            input: given,
            judgement: red(),
            unjudged: InputExtras {
                source_written_at_ms: vec![7.0],
                nodes: Some(3.0),
                unverified_nodes: Some(1.0),
            },
        })
        .unwrap();
    let listed = w.storage.list_judgements("c1", None).unwrap();
    let text = json::stringify(listed[0].input.as_ref().unwrap()).unwrap();
    assert!(text.contains(r#""writtenAtMs":7}]"#), "{text}");
    assert!(
        text.contains(r#""workerModels":["worker-model"],"nodes":3,"unverifiedNodes":1,"infrastructureErrors":0}"#),
        "{text}"
    );
    assert_eq!(listed[0].unreadable, None);
}

#[test]
fn text_a_number_column_holds_is_written_back_by_a_save() {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = format!("{}/campaigns.db", dir.path());
    let store = CampaignStorage::new(db.clone(), &path, CampaignStorageOptions::default()).unwrap();
    let raw = db.open(&path).unwrap();
    db.with(&raw, |c| {
        sb_sqlite::exec(
            c,
            "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, \
             draft_attempts, milestones_json, current_milestone, created_at, updated_at, \
             stop_generation) VALUES ('c1', 'chat', 'web', 'u', '/p', 'executing', 'abc', '[]', \
             0, 1, 2, 'later')",
        )
    })
    .unwrap();
    let stored = || {
        db.with(&raw, |c| {
            let sql = "SELECT draft_attempts AS a, stop_generation AS g FROM campaigns";
            sb_sqlite::all(c, sql, &[])
        })
        .unwrap()
    };
    let campaign = store.get("c1").unwrap().unwrap();
    store.save(&campaign).unwrap();
    assert_eq!(
        sb_js::json::stringify(&sb_js::json::Value::Object(stored()[0].clone())).unwrap(),
        r#"{"a":"abc","g":"later"}"#
    );
}
