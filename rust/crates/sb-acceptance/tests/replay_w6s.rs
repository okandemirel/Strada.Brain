//! Cases recorded from `campaign-storage.ts` (`fixtures/sb-acceptance/W6-ACC4/record-s.ts`):
//! `cases-s.json`, and `heldout-s.json` of another seed, recorded after the port matched.
//! `check-s.json` is the checker's (`check-s.ts`). `SB_HELD_OUT_STORAGE` names one more.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use sb_acceptance::campaign::campaign_storage::*;
use sb_acceptance::campaign::model::{Campaign, MilestoneStatus, StartedFrom};
use sb_acceptance::campaign::requirement_ledger::*;
use sb_acceptance::campaign::requirement_rows::{ApprovedDocument, OwnerCandidate};
use sb_acceptance::campaign::scope_report::{WaiverRequest, apply_waiver};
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
        format!("{}/d{}/c.db", self.dir.path(), self.files)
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
        self.insert_into("campaigns", columns);
    }

    fn insert_into(&self, table: &str, columns: &Object) {
        let names: Vec<String> = columns.keys().map(|k| k.to_string_lossy()).collect();
        let marks = vec!["?"; names.len()].join(", ");
        let params = columns.iter().map(|(_, v)| v.clone()).collect();
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({marks})",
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
    for (n, change) in list(at(input, "moves")).iter().enumerate() {
        let [what, which, k] = list(change) else {
            panic!("a move is what, which and where")
        };
        let k = number(k) as usize;
        if text(which) == "rows" {
            move_in(
                &mut loaded.campaign.requirements.as_mut().unwrap().rows,
                &text(what),
                k,
                None,
            );
        } else {
            let new = codec::decode_milestone(&object([
                ("id", format!("new{n}").into()),
                ("title", "N".into()),
                ("prompt", "q".into()),
            ]));
            move_in(&mut loaded.campaign.milestones, &text(what), k, Some(new));
        }
    }
    storage.save(&loaded).unwrap();
    w.raw(&a).stored("c1")
}

/// One removal, exchange or insertion of the checker's `change` cases.
fn move_in<T>(items: &mut Vec<T>, what: &str, k: usize, new: Option<T>) {
    match (what, new) {
        ("drop", _) if k < items.len() => {
            items.remove(k);
        }
        ("swap", _) if k + 1 < items.len() => items.swap(k, k + 1),
        ("add", Some(new)) => items.insert(k.min(items.len()), new),
        _ => {}
    }
}

/// Stored verdicts as the file holds them, listed.
fn judgements_case(input: &Value) -> Value {
    let mut w = World::new();
    let a = w.path();
    let s = w.open(&a, false);
    for row in list(at(input, "rows")) {
        let columns = row.as_object().unwrap();
        w.raw(&a).insert_into("campaign_judgements", columns);
    }
    let milestone = input
        .get("milestone")
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy);
    let listed = s.list_judgements("c1", milestone.as_deref()).unwrap();
    Value::Array(
        listed
            .into_iter()
            .map(|j| {
                let mut o = Object::new();
                o.insert("campaignId", j.campaign_id.as_str());
                o.insert("milestoneId", j.milestone_id.as_str());
                o.insert("attemptKey", j.attempt_key.as_str());
                o.insert("atMs", j.at_ms);
                o.insert("mode", j.mode.as_str());
                o.insert("revision", j.revision.as_str());
                o.insert("judgement", j.judgement);
                if let Some(read) = j.input {
                    o.insert("input", read);
                }
                o.insert("inputSha256", j.input_sha256.as_str());
                if let Some(why) = j.unreadable {
                    o.insert("unreadable", why);
                }
                // What JSON loses, the recorder lost too.
                let written = sb_js::json::stringify(&Value::Object(o)).unwrap();
                sb_js::json::parse(&written).unwrap()
            })
            .collect(),
    )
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

fn sorted(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        Value::Object(o) => {
            let mut keys: Vec<&JsString> = o.keys().collect();
            keys.sort_by(|a, b| a.units().cmp(b.units()));
            Value::Object(
                keys.into_iter()
                    .map(|k| (k.clone(), sorted(at(v, &k.to_string_lossy()))))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// A ledger over its life, through a save and a load at each step.
fn life_case(input: &Value) -> Value {
    let mut w = World::new();
    let a = w.path();
    let s = w.open(&a, false);
    w.raw(&a).insert(at(input, "columns").as_object().unwrap());
    let words = |v: &Value| -> Vec<JsString> {
        list(v).iter().filter_map(|x| x.as_str().cloned()).collect()
    };
    let owners = |v: &Value| -> Vec<OwnerCandidate> {
        list(at(v, "milestones"))
            .iter()
            .map(|m| OwnerCandidate {
                id: text(at(m, "id")),
                covered_sections: m.get("coveredSections").map(words),
                prompt: at(m, "prompt").as_str().cloned(),
            })
            .collect()
    };
    let options = |v: &Value, at_ms: f64| LedgerReadOptions {
        at_ms,
        max_rows: None,
        excluded: words(at(v, "excluded")),
    };
    let mut texts = Vec::new();
    let mut keep = |change: &dyn Fn(&mut Campaign)| {
        let mut c = s.get("c1").unwrap().unwrap();
        change(&mut c.campaign);
        s.save(&c).unwrap();
        let stored = at(&w.raw(&a).stored("c1"), "requirements_json").clone();
        texts.push(if texts.is_empty() {
            stored
        } else {
            sorted(&sb_js::json::parse(&text(&stored)).unwrap())
        });
    };
    keep(&|c| {
        let document = ApprovedDocument {
            gdd_text: at(input, "gddText").as_str(),
            gdd_sha256: Some("a"),
            gdd_revision: Some(1.0),
        };
        let built = build_ledger(document, &owners(input), &options(input, 1.0), &[]).unwrap();
        c.requirements = built.map(|b| b.ledger);
    });
    for (n, step) in list(at(input, "steps")).iter().enumerate() {
        keep(&|c| {
            let at_ms = n as f64;
            let options = options(step, 10.0 + at_ms);
            let ledger = c.requirements.clone().unwrap();
            match text(at(step, "what")).as_str() {
                "amend" => {
                    let gdd = GddRef {
                        gdd_sha256: format!("s{n}"),
                        gdd_revision: at_ms + 2.0,
                    };
                    let document = at(step, "gddText").as_str().unwrap();
                    let read = reread_ledger(&ledger, document, &gdd, &owners(step), &options);
                    c.requirements = Some(read.unwrap().ledger);
                }
                "own" => {
                    c.requirements = Some(reown_ledger(&ledger, &owners(step), &options).unwrap());
                }
                "waive" => {
                    let request = WaiverRequest {
                        target: at(step, "target").as_str().unwrap().clone(),
                        reason: "cut".into(),
                        user_id: "u".into(),
                        at_ms: 5.0,
                    };
                    apply_waiver(c, &request).unwrap();
                }
                _ => {
                    let rows = &mut c.requirements.as_mut().unwrap().rows;
                    let k = n % rows.len();
                    rows[k].status = RequirementStatus::Passing;
                    rows[k].last = Some(RowResult {
                        revision: "r".into(),
                        run_id: None,
                        at_ms,
                        outcome: RowOutcome::Pass,
                        detail: "d".into(),
                        compiled_before: None,
                        check_sha: None,
                        passed_with: None,
                    });
                }
            }
        });
    }
    Value::Array(texts)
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
        "life" => life_case(input),
        "judgements" => judgements_case(input),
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
fn checker_storage_cases() {
    check(&fixture("check-s.json"));
}

#[test]
fn held_out_storage_cases() {
    let path = fixture("heldout-s.json");
    if sb_replay::exists(&path) {
        check(&path);
    }
    if let Some(extra) = std::env::var_os("SB_HELD_OUT_STORAGE") {
        check(Path::new(&extra));
    }
}
