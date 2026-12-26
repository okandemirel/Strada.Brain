//! Cases recorded from `campaign-storage.ts` (`fixtures/sb-acceptance/W6-ACC4/record-s.ts`):
//! `cases-s.json`, and `heldout-s.json` of another seed, recorded after the port matched.
//! `SB_HELD_OUT_STORAGE` names one more.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use sb_acceptance::campaign::campaign_storage::*;
use sb_acceptance::campaign::model::{MilestoneStatus, StartedFrom};
use sb_acceptance::campaign::scope_types::*;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir};
use sb_sqlite::{Db, Handle};

static NULL: Value = Value::Null;

fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or(&[])
}
fn text(v: &Value) -> String {
    v.as_str().map_or_else(String::new, |s| s.to_string_lossy())
}
fn number(v: &Value) -> f64 {
    v.as_number().unwrap_or(0.0)
}
fn flag(v: &Value) -> bool {
    v.as_bool() == Some(true)
}
fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().collect())
}
fn array<T>(items: impl IntoIterator<Item = T>) -> Value
where
    Value: From<T>,
{
    Value::Array(items.into_iter().map(Value::from).collect())
}

struct World {
    dir: TempDir,
    db: Db,
    files: u32,
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new().unwrap(),
            db: Db::spawn().unwrap(),
            files: 0,
        }
    }

    fn path(&mut self) -> String {
        self.files += 1;
        let dir = self.dir.path().join(format!("d{}", self.files));
        dir.join("c.db").to_string_lossy().into_owned()
    }

    fn open(&self, path: &str, read_only: bool) -> CampaignStorage {
        let options = CampaignStorageOptions { read_only };
        CampaignStorage::new(self.db.clone(), path, options).unwrap()
    }

    fn raw(&self, path: &str) -> Raw {
        Raw {
            db: self.db.clone(),
            handle: self.db.open(path).unwrap(),
        }
    }
}

struct Raw {
    db: Db,
    handle: Handle,
}

impl Raw {
    fn run(&self, sql: String, params: Vec<Value>) {
        self.db
            .with(&self.handle, move |c| sb_sqlite::run(c, &sql, &params))
            .unwrap();
    }

    fn exec(&self, sql: String) {
        self.db
            .with(&self.handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }

    fn all(&self, sql: &'static str, params: Vec<Value>) -> Vec<Object> {
        self.db
            .with(&self.handle, move |c| sb_sqlite::all(c, sql, &params))
            .unwrap()
    }

    fn insert(&self, columns: &Object) {
        let names: Vec<String> = columns.keys().map(|k| k.to_string_lossy()).collect();
        let marks = vec!["?"; names.len()].join(", ");
        let params = columns.iter().map(|(_, v)| v.clone()).collect();
        let sql = format!(
            "INSERT INTO campaigns ({}) VALUES ({marks})",
            names.join(", ")
        );
        self.run(sql, params);
    }

    fn stored(&self, id: &str) -> Value {
        self.all("SELECT * FROM campaigns WHERE id = ?", vec![id.into()])
            .pop()
            .map_or(Value::Undefined, Value::Object)
    }
}

fn flags(c: &StoredCampaign) -> Value {
    object([
        (
            "checkFaults",
            c.check_faults
                .as_ref()
                .map_or(Value::Null, |f| array(f.iter().map(String::as_str))),
        ),
        (
            "requirementsUnreadable",
            (c.requirements_unreadable == Some(true)).into(),
        ),
        (
            "coverageQueueUnreadable",
            (c.delivery.coverage_queue_unreadable == Some(true)).into(),
        ),
        (
            "deliveryReported",
            (c.delivery.delivery_reported == Some(true)).into(),
        ),
        (
            "startedFrom",
            c.started_from
                .map(StartedFrom::as_str)
                .map_or(Value::Null, Value::from),
        ),
    ])
}

fn row_case(input: &Value) -> Value {
    let mut w = World::new();
    let (a, b) = (w.path(), w.path());
    let (first, second) = (w.open(&a, false), w.open(&b, false));
    w.raw(&a).insert(input.as_object().unwrap());
    let loaded = first.get("c1").unwrap().unwrap();
    second.save(&loaded).unwrap();
    first.save(&loaded).unwrap();
    object([
        ("flags", flags(&loaded)),
        ("fresh", w.raw(&b).stored("c1")),
        ("over", w.raw(&a).stored("c1")),
    ])
}

fn change_case(input: &Value) -> Value {
    let mut w = World::new();
    let a = w.path();
    let storage = w.open(&a, false);
    w.raw(&a).insert(at(input, "columns").as_object().unwrap());
    let mut loaded = storage.get("c1").unwrap().unwrap();
    let m = &mut loaded.campaign.milestones[0];
    m.status = MilestoneStatus::parse(&text(at(input, "status"))).unwrap();
    m.evidence.task_id = Some(text(at(input, "taskId")));
    if flag(at(input, "drop")) {
        m.evidence.compile_verdict = None;
    }
    let row_status = RequirementStatus::parse(&text(at(input, "rowStatus"))).unwrap();
    loaded.campaign.requirements.as_mut().unwrap().rows[1].status = row_status;
    storage.save(&loaded).unwrap();
    w.raw(&a).stored("c1")
}

fn ids(list: &[StoredCampaign]) -> Value {
    array(list.iter().map(|c| c.id.as_str()))
}

fn query_case(input: &Value) -> Value {
    let mut w = World::new();
    let a = w.path();
    let s = w.open(&a, false);
    let raw = w.raw(&a);
    for (i, row) in list(at(input, "rows")).iter().enumerate() {
        let mut columns: Object = [("id", Value::from(format!("c{i}")))].into_iter().collect();
        for (k, v) in row.as_object().unwrap().iter() {
            columns.insert(k.clone(), v.clone());
        }
        raw.insert(&columns);
    }
    let chat = text(at(input, "chat"));
    let root = text(at(input, "root"));
    let belongs = |c: &StoredCampaign| c.project_root == root;
    let one = |c: Option<StoredCampaign>| c.map_or(Value::Null, |c| c.id.as_str().into());
    let active = ids(&s.list_active().unwrap());
    let terminal = ids(&s
        .list_recent_terminal(Some(number(at(input, "limit"))), flag(at(input, "failed")))
        .unwrap());
    let unreported = ids(&s.list_unreported_deliveries().unwrap());
    let revive = ids(&s.list_awaiting_auto_revive().unwrap());
    let finds: Vec<Value> = [None, Some(&belongs as &dyn Fn(&StoredCampaign) -> bool)]
        .into_iter()
        .map(|b| {
            Value::Array(vec![
                one(s.find_latest_revivable(&chat, b).unwrap()),
                one(s.find_parked_for_chat(&chat, b).unwrap()),
                one(s.find_awaiting_approval(&chat, b).unwrap()),
                one(s.find_active_for_chat(&chat, b).unwrap()),
                s.has_active_for_chat(&chat, b).unwrap().into(),
            ])
        })
        .collect();
    let from = at(input, "from");
    let conversation = from.get("conversationId").map(text);
    let (chat_id, channel, user) = (
        text(at(from, "chatId")),
        text(at(from, "channelType")),
        text(at(from, "userId")),
    );
    let moved = s
        .follow_requester(Requester {
            chat_id: &chat_id,
            channel_type: &channel,
            user_id: &user,
            conversation_id: conversation.as_deref(),
        })
        .unwrap();
    let after = raw.all("SELECT id, chat_id FROM campaigns ORDER BY id", vec![]);
    object([
        ("active", active),
        ("terminal", terminal),
        ("unreported", unreported),
        ("revive", revive),
        ("finds", Value::Array(finds)),
        ("moved", (moved as f64).into()),
        (
            "after",
            Value::Array(after.into_iter().map(Value::Object).collect()),
        ),
    ])
}

fn writer(v: &Value) -> AcceptanceWriter {
    codec::decode_writer(v)
}

fn source(v: &Value) -> AcceptanceSource {
    AcceptanceSource {
        milestone_id: text(at(v, "milestoneId")),
        path: text(at(v, "path")),
        sha256: text(at(v, "sha256")),
        source: v
            .get("source")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default(),
        writer: writer(at(v, "writer")),
        revisions: number(at(v, "revisions")),
        tests: list(at(v, "tests"))
            .iter()
            .map(codec::decode_test_ref)
            .collect(),
    }
}

fn attempt(outcome: Result<Value, StorageError>) -> Value {
    match outcome {
        Ok(v) => object([("ok", v)]),
        Err(e) => object([("err", e.to_string().into())]),
    }
}

fn listed(files: Vec<StoredAcceptance>) -> Value {
    Value::Array(
        files
            .into_iter()
            .map(|f| {
                object([
                    ("milestoneId", f.file.milestone_id.as_str().into()),
                    ("path", f.file.path.as_str().into()),
                    ("sha256", f.file.sha256.as_str().into()),
                    ("source", f.file.source.clone().into()),
                    ("writer", codec::encode_writer(&f.file.writer)),
                    ("revisions", f.file.revisions.into()),
                    (
                        "tests",
                        Value::Array(f.file.tests.iter().map(codec::encode_test_ref).collect()),
                    ),
                    ("writtenAtMs", f.written_at_ms.into()),
                ])
            })
            .collect(),
    )
}

fn acceptance_case(input: &Value) -> Value {
    let mut w = World::new();
    let a = w.path();
    let s = w.open(&a, false);
    let puts: Vec<Value> = list(at(input, "files"))
        .iter()
        .enumerate()
        .map(|(i, pair)| {
            let campaign = text(&list(pair)[0]);
            let file = source(&list(pair)[1]);
            attempt(
                s.put_acceptance(&campaign, &file, 100.0 + i as f64)
                    .map(|()| Value::Null),
            )
        })
        .collect();
    if let Some(tamper) = input.get("tamper").and_then(Value::as_str) {
        w.raw(&a).exec(tamper.to_string_lossy());
    }
    let milestone = input
        .get("milestone")
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy);
    let out = attempt(s.list_acceptance("c1", milestone.as_deref()).map(listed));
    object([("puts", Value::Array(puts)), ("listed", out)])
}

fn assumption(a: &Assumption) -> Value {
    let mut o = Object::new();
    if let Some(m) = &a.milestone_id {
        o.insert("milestoneId", m.as_str());
    }
    o.insert("atMs", a.at_ms);
    o.insert("kind", a.kind.as_str());
    o.insert("what", a.what.clone());
    o.insert("value", a.value.clone());
    o.insert("why", a.why.clone());
    o.insert("source", a.source.as_str());
    Value::Object(o)
}

fn assumption_case(input: &Value) -> Value {
    let mut w = World::new();
    let a = w.path();
    let s = w.open(&a, false);
    for e in list(at(input, "entries")) {
        let words = |key: &str| {
            e.get(key)
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_default()
        };
        s.record_assumption(&AssumptionEntry {
            campaign_id: text(at(e, "campaignId")),
            milestone_id: e.get("milestoneId").map(text),
            at_ms: number(at(e, "atMs")),
            kind: text(at(e, "kind")),
            what: words("what"),
            value: words("value"),
            why: words("why"),
            source: text(at(e, "source")),
        })
        .unwrap();
    }
    Value::Array(
        s.list_assumptions("c1")
            .unwrap()
            .iter()
            .map(assumption)
            .collect(),
    )
}

const BASE: &str = "id TEXT PRIMARY KEY, chat_id TEXT NOT NULL, channel_type TEXT NOT NULL, user_id TEXT NOT NULL, conversation_id TEXT, project_root TEXT NOT NULL, state TEXT NOT NULL, idea_text TEXT, gdd_path TEXT, gdd_text TEXT, draft_task_id TEXT, draft_attempts INTEGER NOT NULL DEFAULT 0, milestones_json TEXT NOT NULL DEFAULT '[]', current_milestone INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, last_error TEXT";

fn open_case(input: &Value) -> Value {
    let mut w = World::new();
    let a = w.path();
    w.open(&a, false).close().unwrap();
    let raw = w.raw(&a);
    raw.exec("DROP TABLE campaigns; DROP TABLE campaign_acceptance; DROP TABLE campaign_judgements; DROP TABLE campaign_assumptions;".into());
    let mut definition = vec![BASE.to_owned()];
    definition.extend(list(at(input, "added")).iter().map(text));
    raw.exec(format!(
        "CREATE TABLE campaigns ({})",
        definition.join(", ")
    ));
    let states = list(at(input, "states"));
    for (i, state) in states.iter().enumerate() {
        raw.run(
            "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, created_at, updated_at) VALUES (?, 'c', 'web', 'u', '/p', ?, 1, ?)".into(),
            vec![format!("c{i}").into(), state.clone(), (i as f64).into()],
        );
    }
    let s = w.open(&a, flag(at(input, "readOnly")));
    let columns = raw.all("PRAGMA table_info(campaigns)", vec![]);
    let reported = attempt(s.list_unreported_deliveries().map(|found| {
        Value::Array(
            found
                .iter()
                .map(|c| {
                    Value::Array(vec![
                        c.id.as_str().into(),
                        (c.delivery.delivery_reported == Some(true)).into(),
                    ])
                })
                .collect(),
        )
    }));
    let got: Vec<Value> = (0..states.len())
        .map(|i| flags(&s.get(&format!("c{i}")).unwrap().unwrap()))
        .collect();
    let empty = |n: usize| {
        assert_eq!(n, 0);
        Value::Array(Vec::new())
    };
    let acceptance = attempt(s.list_acceptance("c0", None).map(|l| empty(l.len())));
    let judgements = attempt(s.list_judgements("c0", None).map(|l| empty(l.len())));
    let assumptions = attempt(s.list_assumptions("c0").map(|l| empty(l.len())));
    let campaign = s.get("c0").unwrap().unwrap_or_else(new_campaign);
    let save = attempt(s.save(&campaign).map(|()| Value::Null));
    object([
        (
            "columns",
            Value::Array(
                columns
                    .iter()
                    .map(|c| c.get("name").cloned().unwrap_or(Value::Null))
                    .collect(),
            ),
        ),
        ("reported", reported),
        ("got", Value::Array(got)),
        ("acceptance", acceptance),
        ("judgements", judgements),
        ("assumptions", assumptions),
        ("save", save),
    ])
}

fn new_campaign() -> StoredCampaign {
    use sb_acceptance::campaign::model::*;
    StoredCampaign::from(Campaign {
        id: "n".into(),
        chat_id: "c".into(),
        channel_type: "web".into(),
        user_id: "u".into(),
        conversation_id: None,
        project_root: "/p".into(),
        state: CampaignState::Planning,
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
        milestones: Vec::new(),
        current_milestone: 0.0,
        created_at: 1.0,
        updated_at: 1.0,
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: None,
        requirements_unreadable: None,
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState::default(),
    })
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    Outcome::Ok(match case.op.as_str() {
        "row" => row_case(input),
        "change" => change_case(input),
        "query" => query_case(input),
        "acceptance" => acceptance_case(input),
        "assumption" => assumption_case(input),
        "open" => open_case(input),
        other => panic!("unknown op {other}"),
    })
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC4")
        .join(name)
}

fn check(path: &Path) {
    let cases = sb_replay::load(path).unwrap();
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, run);
    assert_eq!(report.failed, 0, "{report}");
}

#[test]
fn recorded_storage_cases() {
    check(&fixture("cases-s.json"));
}

#[test]
fn held_out_storage_cases() {
    let path = fixture("heldout-s.json");
    if path.exists() {
        check(&path);
    }
    if let Some(extra) = std::env::var_os("SB_HELD_OUT_STORAGE") {
        check(Path::new(&extra));
    }
}
