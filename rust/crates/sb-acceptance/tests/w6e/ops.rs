//! One arm per recorded operation.

use crate::slashed;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use sb_acceptance::campaign::batch_plan::*;
use sb_acceptance::campaign::build_status::*;
use sb_acceptance::campaign::campaign_status::*;
use sb_acceptance::campaign::campaign_storage::codec::{decode_milestone, encode_milestone};
use sb_acceptance::campaign::delivery_package::*;
use sb_acceptance::campaign::scene_hygiene::*;
use sb_acceptance::campaign::scope_types::ScopeGateMode;
use sb_contracts::daemon::real_tree_guardian::{
    PlayVerdict, RealTreeGuardianSnapshot, TreeVerdict,
};
use sb_contracts::tasks::types::{ProgressEntry, Task, TaskStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_js::{JsError, path::join};
use sb_replay::{Case, Outcome, TempDir, object};
use sb_sqlite::{Connection, Db, Handle, all, run};

use super::inputs::*;

fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}
fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}
fn strings(items: &[String]) -> Value {
    array(items.iter().map(|x| s(x.as_str())))
}
fn put(o: &mut Object, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        o.insert(key, value);
    }
}
fn of<const N: usize>(entries: [(&str, Option<Value>); N]) -> Value {
    let mut o = Object::new();
    for (key, value) in entries {
        put(&mut o, key, value);
    }
    Value::Object(o)
}
/// `JSON.stringify(value)`.
fn written(value: &Value) -> Value {
    s(stringify(value).expect("shallow"))
}

fn plan(input: &Value) -> Outcome {
    let plan = plan_session_batch(&BatchPlanInput {
        catalogue: opt_number(input, "catalogue"),
        played: list(at(input, "played")).iter().map(number).collect(),
        round_seconds: opt_number(input, "roundSeconds"),
        deadline_seconds: opt_number(input, "deadlineSeconds"),
        boot_seconds: opt_number(input, "bootSeconds"),
    });
    let kind = Some(s(plan.kind()));
    Outcome::Ok(match &plan {
        BatchPlan::Unfit { reason } => of([("kind", kind), ("reason", Some(s(reason.as_str())))]),
        other => {
            let r = other.request().expect("runnable");
            of([
                ("kind", kind),
                ("sessions", Some(s(r.sessions.as_str()))),
                (
                    "deadlineSeconds",
                    Some(sb_replay::number(r.deadline_seconds)),
                ),
                ("trimmed", r.trimmed.as_deref().map(s)),
            ])
        }
    })
}

struct MockIo<'a> {
    input: &'a Value,
    root: &'a str,
    calls: RefCell<Vec<String>>,
}

impl SceneHygieneIo for MockIo<'_> {
    fn exists(&self, path: &str) -> bool {
        self.calls
            .borrow_mut()
            .push(format!("exists {}", slashed::path(path)));
        !matches!(at(self.input, "settings"), Value::Null)
    }

    fn read_file(&self, path: &str) -> Result<String, String> {
        self.calls
            .borrow_mut()
            .push(format!("read {}", slashed::path(path)));
        if path.ends_with("EditorBuildSettings.asset") {
            if flag(at(self.input, "settingsUnreadable")) {
                return Err("EACCES: permission denied".to_owned());
            }
            return Ok(text(at(self.input, "settings")));
        }
        let files = at(self.input, "files").as_object().expect("files");
        files
            .iter()
            .find(|(k, _)| join(&[self.root, &k.to_string_lossy()]) == path)
            .and_then(|(_, v)| v.as_str())
            .map(JsString::to_string_lossy)
            .ok_or_else(|| "missing".to_owned())
    }
}

fn scene(path: &str, objects: Option<f64>) -> Value {
    object([
        ("path", s(path)),
        ("objects", objects.map_or(Value::Null, sb_replay::number)),
    ])
}

fn hygiene_value(r: &SceneHygieneReport) -> Value {
    let counted = |c: &CountedScene| scene(&c.path, Some(c.objects));
    let many = |l: &[HygieneScene]| array(l.iter().map(|h| scene(&h.path, h.objects)));
    // Keys sorted, as the recorder writes them.
    sorted(of([
        ("measurable", Some(Value::Bool(r.measurable))),
        ("note", r.note.as_deref().map(s)),
        ("enabled", Some(many(&r.enabled))),
        ("entry", r.entry.as_ref().map(counted)),
        ("richest", r.richest.as_ref().map(counted)),
        (
            "buildOpensInstead",
            r.build_opens_instead.as_ref().map(counted),
        ),
        ("entryTied", Some(strings(&r.entry_tied))),
        (
            "otherEnabled",
            Some(sb_replay::number(r.other_enabled as f64)),
        ),
        ("scaffolding", Some(many(&r.scaffolding))),
        ("unclassified", Some(many(&r.unclassified))),
        ("unreadable", Some(strings(&r.unreadable))),
        (
            "refusal",
            r.refusal.as_ref().map(|x| {
                object([
                    ("kind", s(x.kind.as_str())),
                    ("detail", s(x.detail.as_str())),
                ])
            }),
        ),
    ]))
}

fn sorted(value: Value) -> Value {
    let Some(o) = value.as_object() else {
        return value;
    };
    let by_key: BTreeMap<String, Value> = o
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.clone()))
        .collect();
    Value::Object(
        by_key
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect(),
    )
}

fn hygiene(input: &Value) -> Outcome {
    let root = "/p/Game";
    let io = MockIo {
        input,
        root,
        calls: RefCell::new(Vec::new()),
    };
    match assess_scene_hygiene(root, &io) {
        Ok(report) => Outcome::Ok(object([
            ("report", hygiene_value(&report)),
            ("rendered", s(render_scene_hygiene(&report))),
            ("calls", strings(&io.calls.borrow())),
        ])),
        Err(e) => e.into(),
    }
}

fn task(v: &Value) -> Task {
    Task {
        estimated_cost_usd: None,
        id: text(at(v, "id")),
        chat_id: text(at(v, "chatId")),
        channel_type: "telegram".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: js(at(v, "title")),
        status: TaskStatus::parse(&text(at(v, "status"))).expect("a status"),
        prompt: JsString::from(""),
        result: None,
        verification: None,
        error: None,
        progress: list(at(v, "progress"))
            .iter()
            .map(|p| ProgressEntry {
                timestamp: number(at(p, "timestamp")),
                message: js(at(p, "message")),
            })
            .collect(),
        created_at: number(at(v, "createdAt")),
        updated_at: number(at(v, "updatedAt")),
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

fn status(input: &Value) -> Outcome {
    let stored = campaign(at(input, "campaign"));
    let tasks: Vec<Task> = list(at(input, "tasks")).iter().map(task).collect();
    let calls = RefCell::new(Vec::new());
    let known = flag(at(input, "known"));
    let get_task = |id: &str| {
        calls.borrow_mut().push(format!("get {id}"));
        tasks.iter().find(|t| known && t.id == id).cloned()
    };
    let list_tasks = |chat: &str| {
        calls.borrow_mut().push(format!("list {chat}"));
        tasks.clone()
    };
    let scope_gate = input.get("scopeGate").map(|g| ScopeGateWiring {
        mode: match text(at(g, "mode")).as_str() {
            "off" => ScopeGateMode::Off,
            "shadow" => ScopeGateMode::Shadow,
            _ => ScopeGateMode::On,
        },
        writer: opt_text(g, "writer"),
        runner: flag(at(g, "runner")),
    });
    let snapshot = build_campaign_status(
        &stored,
        &BuildCampaignStatusOptions {
            max_milestone_attempts: number(at(input, "attempts")),
            milestone_time_box_ms: number(at(input, "box")),
            get_task: &get_task,
            list_tasks: &list_tasks,
            scope_gate,
        },
    );
    let calls = calls.borrow();
    Outcome::Ok(object([
        ("snapshot", written(&snapshot.to_value())),
        (
            "rendered",
            s(format_campaign_status(&snapshot, opt_number(input, "now"))),
        ),
        ("calls", strings(&calls)),
        (
            "revivable",
            Value::Bool(is_revivable(
                stored.campaign.state,
                &stored.campaign.milestones,
            )),
        ),
    ]))
}

fn guardian_snapshot(g: &Value) -> RealTreeGuardianSnapshot {
    RealTreeGuardianSnapshot {
        project_root: text(at(g, "projectRoot")),
        last_verdict: TreeVerdict::parse(&text(at(g, "lastVerdict"))).expect("a verdict"),
        last_checked_at: number(at(g, "lastCheckedAt")),
        last_error_count: opt_number(g, "lastErrorCount"),
        last_detail: js(at(g, "lastDetail")),
        fix_task_id: opt_text(g, "fixTaskId"),
        fix_task_started_at: number(at(g, "fixTaskStartedAt")),
        fix_attempts: number(at(g, "fixAttempts")),
        max_fix_attempts: number(at(g, "maxFixAttempts")),
        best_error_count: opt_number(g, "bestErrorCount"),
        attempts_without_progress: number(at(g, "attemptsWithoutProgress")),
        escalated: flag(at(g, "escalated")),
        blind_streak: number(at(g, "blindStreak")),
        next_verify_at: number(at(g, "nextVerifyAt")),
        last_play_verdict: PlayVerdict::parse(&text(at(g, "lastPlayVerdict"))).expect("a verdict"),
        last_play_detail: js(at(g, "lastPlayDetail")),
        last_played_at: number(at(g, "lastPlayedAt")),
        play_fix_attempts: number(at(g, "playFixAttempts")),
    }
}

/// The guardian the recorder's `build` cases pass.
const GUARDIAN: &str = r#"{"lastPlayVerdict":"ok","lastPlayDetail":"","lastPlayedAt":1,"playFixAttempts":0,"projectRoot":"/p","lastVerdict":"red","lastCheckedAt":2,"lastErrorCount":3,"lastDetail":"d","fixTaskStartedAt":0,"fixAttempts":1,"maxFixAttempts":3,"attemptsWithoutProgress":0,"escalated":false,"blindStreak":0,"nextVerifyAt":5}"#;

fn build(input: &Value) -> Outcome {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&calls);
    let mode = text(at(input, "measurer"));
    let measured = report(at(input, "report"));
    let measurer: Measurer = Rc::new(move |root: &str| {
        seen.borrow_mut().push(format!("measure {root}"));
        match mode.as_str() {
            "throws" => Err("EACCES Assets/".to_owned()),
            "throwsString" => Err("plain".to_owned()),
            "rejects" => Ok(sb_rt::start(async { Err("walk failed".to_owned()) })),
            _ => {
                let report = measured.clone();
                Ok(sb_rt::start(async { Ok(report) }))
            }
        }
    });
    let campaign = flag(at(input, "withCampaign")).then(|| {
        let v = parse(
            r#"{"id":"c","chatId":"h","channelType":"web","userId":"u","projectRoot":"/p","state":"done","draftAttempts":0,"milestones":[],"currentMilestone":0,"createdAt":1,"updatedAt":2}"#,
        )
        .expect("json");
        build_campaign_status(
            &campaign(&v),
            &BuildCampaignStatusOptions {
                max_milestone_attempts: 2.0,
                milestone_time_box_ms: 5.0,
                get_task: &|_| None,
                list_tasks: &|_| Vec::new(),
                scope_gate: None,
            },
        )
    });
    let wiring = BuildStatusInput {
        campaign,
        guardian: input
            .get("guardian")
            .map(|_| guardian_snapshot(&parse(GUARDIAN).expect("json"))),
        project_root: opt_text(input, "projectRoot"),
        measure: flag(at(input, "measure")),
        delivery_packages: input.get("deliveryPackages").map(|_| DeliveryPackageView {
            latest: None,
            latest_revision: None,
            latest_stored_at: None,
            index: Vec::new(),
            note: Some("no delivery has been packaged on this machine yet".to_owned()),
        }),
        measurer: Some(measurer),
        now: opt_number(input, "now"),
    };
    match sb_rt::run(build_build_status(wiring)).expect("runtime") {
        Ok(status) => Outcome::Ok(object([
            ("status", written(&status.to_value())),
            ("calls", strings(&calls.borrow())),
        ])),
        Err(e) => e.into(),
    }
}

fn claims_value(c: &ClaimSummary) -> Value {
    #[allow(clippy::cast_precision_loss)] // counts of lines
    let n = |x: usize| Some(sb_replay::number(x as f64));
    of([
        ("met", n(c.met)),
        ("notMet", n(c.not_met)),
        ("unmeasured", n(c.unmeasured)),
        ("firstNotMet", c.first_not_met.clone().map(s)),
    ])
}

fn greens(facts: &DeliveryPackageFacts) -> Value {
    array(collect_false_greens(facts).into_iter().map(|g| {
        object([
            ("claim", s(g.claim)),
            ("rootCause", s(g.root_cause)),
            ("source", s(g.source)),
        ])
    }))
}

fn delivery_error(e: DeliveryError) -> Outcome {
    match e {
        DeliveryError::Js(e) => e.into(),
        other => Outcome::error("Error", other.to_string()),
    }
}

fn assemble(input: &Value) -> Outcome {
    let facts = facts(input);
    let package = match assemble_delivery_package(&facts) {
        Ok(p) => p,
        Err(e) => return delivery_error(e),
    };
    match render_delivery_package(&package) {
        Ok(rendered) => Outcome::Ok(object([
            ("document", written(&package.to_value())),
            ("rendered", s(rendered)),
            ("greens", greens(&facts)),
        ])),
        Err(e) => e.into(),
    }
}

fn sorted_deep(value: &Value) -> Value {
    if let Some(items) = value.as_array() {
        return array(items.iter().map(sorted_deep));
    }
    let Some(o) = value.as_object() else {
        return value.clone();
    };
    let by_key: BTreeMap<String, Value> = o
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), sorted_deep(v)))
        .collect();
    Value::Object(
        by_key
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect(),
    )
}

fn facts_value(f: &DeliveryPackageFacts) -> Value {
    let js = |x: &Option<JsString>| x.clone().map(s);
    let n = |x: Option<f64>| x.map(sb_replay::number);
    let b = |x: Option<bool>| x.map(Value::Bool);
    let diff = f.diff.as_ref().map(|d| {
        of([
            ("unreadable", b(d.unreadable)),
            ("range", js(&d.range)),
            (
                "attribution",
                d.attribution.map(|a| match a {
                    DeliveryDiffAttribution::Campaign => s("campaign"),
                    DeliveryDiffAttribution::TimeWindow => s("time-window"),
                }),
            ),
            (
                "commits",
                Some(array(d.commits.iter().map(|c| {
                    object([("sha", s(c.sha.clone())), ("subject", s(c.subject.clone()))])
                }))),
            ),
            ("filesChanged", n(d.files_changed)),
            ("insertions", n(d.insertions)),
            ("deletions", n(d.deletions)),
            ("command", js(&d.command)),
            ("note", js(&d.note)),
        ])
    });
    let artifact = f.artifact.as_ref().map(|a| {
        // The verdict as a stored milestone writes it.
        let verdict = a.verdict.clone().map(|v| {
            let mut m = decode_milestone(&Value::Object(Object::new()));
            m.evidence.build_verdict = Some(v);
            encode_milestone(&m)
                .get("buildVerdict")
                .cloned()
                .expect("a verdict")
        });
        of([
            ("verdict", verdict),
            ("onDisk", b(a.on_disk)),
            ("sha256", js(&a.sha256)),
            ("runCommand", js(&a.run_command)),
            ("note", js(&a.note)),
        ])
    });
    let how_to_run = f.how_to_run.as_ref().map(|h| {
        of([
            ("path", js(&h.path)),
            ("writtenAt", n(h.written_at)),
            ("suiteCommand", js(&h.suite_command)),
            ("note", js(&h.note)),
        ])
    });
    let recording = f.recording.as_ref().map(|r| {
        of([
            ("path", js(&r.path)),
            ("sizeBytes", n(r.size_bytes)),
            ("kind", js(&r.kind)),
            ("href", js(&r.href)),
            ("note", js(&r.note)),
        ])
    });
    let spend = f.spend.as_ref().map(|x| {
        of([
            ("usd", n(x.usd)),
            ("usdNote", js(&x.usd_note)),
            ("durationMs", n(x.duration_ms)),
            ("durationNote", js(&x.duration_note)),
            ("source", js(&x.source)),
        ])
    });
    let text = |x: &str| Some(s(x));
    let receipts = f.receipts.as_ref().map(|rows| {
        array(rows.iter().map(|r| {
            of([
                ("runId", text(&r.run_id)),
                ("campaignId", text(&r.campaign_id)),
                ("generation", n(Some(r.generation))),
                ("milestoneId", text(&r.milestone_id)),
                ("attemptId", text(&r.attempt_id)),
                ("kind", text(&r.kind)),
                ("medium", text(&r.medium)),
                ("target", r.target.as_deref().map(s)),
                ("issuedAt", n(Some(r.issued_at))),
                ("state", text(&r.state)),
                ("receivedAt", n(r.received_at)),
                ("refusal", r.refusal.as_deref().map(s)),
                ("detail", r.detail.as_deref().map(s)),
                ("recordSha256", r.record_sha256.as_deref().map(s)),
            ])
        }))
    });
    // Key order of the facts object is not behaviour; both sides compare sorted.
    sorted_deep(&of([
        ("now", n(f.now)),
        ("diff", diff),
        ("artifact", artifact),
        ("howToRun", how_to_run),
        ("recording", recording),
        ("spend", spend),
        ("receipts", receipts),
        ("receiptsNote", js(&f.receipts_note)),
    ]))
}

fn gather(input: &Value) -> Outcome {
    let stored = campaign(at(input, "campaign"));
    let src = at(input, "sources");
    let calls = RefCell::new(Vec::new());
    let next = RefCell::new(0_usize);
    let replies = list(at(src, "git"));
    let git = |args: &[String]| {
        calls.borrow_mut().push(format!("git {}", args.join(" ")));
        let index = *next.borrow();
        *next.borrow_mut() += 1;
        match replies.get(index) {
            None => Err("no more replies".to_owned()),
            Some(r) => match r.get("err") {
                Some(e) => Err(text(e)),
                None => Ok(text(at(r, "ok"))),
            },
        }
    };
    let stat = |path: &str| -> Result<Option<f64>, JsError> {
        calls.borrow_mut().push(format!("stat {path}"));
        Ok(at(src, "sizes").get(path).map(number))
    };
    let frame = |root: &str, since: f64| -> Result<SelectedFrame, JsError> {
        calls.borrow_mut().push(format!(
            "frame {root} {}",
            sb_js::number::number_to_string(since)
        ));
        let f = at(src, "frame");
        Ok(SelectedFrame {
            path: opt_text(f, "path"),
            captured_at_ms: opt_number(f, "capturedAtMs"),
            reason: opt_text(f, "reason"),
        })
    };
    let has = |key: &str| src.get(key).is_some();
    let sources = DeliveryFactSources {
        project_root: text(at(src, "projectRoot")),
        git: if has("git") { Some(&git) } else { None },
        stat_size: if has("sizes") { Some(&stat) } else { None },
        select_frame: if has("frame") { Some(&frame) } else { None },
        artifact_sha256: opt_text(src, "artifactSha256"),
        how_to_run_path: opt_text(src, "howToRunPath"),
        how_to_run_note: opt_text(src, "howToRunNote"),
        ledger_rows: src
            .get("ledgerRows")
            .map(|r| list(r).iter().map(ledger_row).collect()),
        ledger_note: opt_text(src, "ledgerNote"),
        spend: src.get("spend").map(|x| DeliverySpendReading {
            total_usd: number(at(x, "totalUsd")),
            entries: number(at(x, "entries")),
        }),
        owned_commits: src
            .get("ownedCommits")
            .map(|c| list(c).iter().map(text).collect()),
        now: opt_number(src, "now"),
    };
    let facts = match gather_delivery_package_facts((&stored.campaign).into(), &sources) {
        Ok(f) => f,
        Err(e) => return delivery_error(e),
    };
    let package = match assemble_delivery_package(&facts) {
        Ok(p) => p,
        Err(e) => return delivery_error(e),
    };
    Outcome::Ok(object([
        ("facts", facts_value(&facts)),
        ("document", written(&package.to_value())),
        ("calls", strings(&calls.borrow())),
    ]))
}

/// What the recorder's `JSON.stringify(stored)` writes.
fn stored(x: &StoredDeliveryPackage) -> Value {
    object([
        ("revision", sb_replay::number(x.revision)),
        ("storedAt", sb_replay::number(x.stored_at)),
        ("documentSha256", s(x.document_sha256.as_str())),
        ("package", x.package.to_value()),
    ])
}

fn rows(c: &Connection, sql: &str) -> Result<Value, sb_sqlite::DbError> {
    Ok(array(all(c, sql, &[])?.into_iter().map(Value::Object)))
}

pub struct World {
    dir: TempDir,
    db: Db,
    files: u32,
}

impl World {
    pub fn new() -> World {
        World {
            dir: TempDir::new().expect("temp"),
            db: Db::spawn().expect("database thread"),
            files: 0,
        }
    }

    fn other(&self, path: &str) -> Handle {
        self.db.open(path).expect("a second connection")
    }

    fn store(&mut self, input: &Value) -> Outcome {
        self.files += 1;
        let path = self.dir.join(&format!("d{}/deep/p.db", self.files));
        let store = match DeliveryPackageStore::new(&self.db, &path) {
            Ok(s) => s,
            Err(e) => return delivery_error(e),
        };
        let made: Vec<DeliveryPackageFacts> = list(at(input, "made")).iter().map(facts).collect();
        let assembled = |f: &DeliveryPackageFacts| assemble_delivery_package(f).expect("assembles");
        let packages: Vec<DeliveryPackage> = made.iter().map(assembled).collect();
        let mut results = Vec::new();
        for op in list(at(input, "ops")) {
            let id = text(at(op, "id"));
            let limit = opt_number(op, "limit");
            let outcome: Result<Value, DeliveryError> = match text(at(op, "op")).as_str() {
                "put" => {
                    let which = count(at(op, "pkg"));
                    let package = match opt_number(op, "restamp") {
                        None => packages[which].clone(),
                        Some(now) => {
                            let mut f = made[which].clone();
                            f.now = Some(now);
                            assembled(&f)
                        }
                    };
                    store
                        .put(&package, opt_number(op, "now"))
                        .map(|x| written(&stored(&x)))
                }
                "latest" => store
                    .latest(&id)
                    .map(|x| written(&x.as_ref().map_or(Value::Null, stored))),
                "get" => store
                    .get(&id, number(at(op, "revision")))
                    .map(|x| written(&x.as_ref().map_or(Value::Null, stored))),
                "history" => store
                    .history(&id, limit)
                    .map(|l| written(&array(l.iter().map(DeliveryPackageSummary::to_value)))),
                "index" => store
                    .index(limit)
                    .map(|l| written(&array(l.iter().map(DeliveryPackageSummary::to_value)))),
                "damage" => {
                    let handle = self.other(&path);
                    let json = text(at(op, "json"));
                    let id = id.clone();
                    self.db
                        .with(&handle, move |c| {
                            run(
                                c,
                                "UPDATE delivery_packages SET document_json = ? WHERE campaign_id = ?",
                                &[s(json), s(id)],
                            )
                        })
                        .expect("damage");
                    self.db.close(&handle).expect("close");
                    Ok(s("damaged"))
                }
                _ => store.close().map(|()| s("closed")),
            };
            results.push(outcome.unwrap_or_else(|e| s(format!("threw {e}"))));
        }
        store.close().expect("close");
        let handle = self.other(&path);
        let (schema, table) = self
            .db
            .with(&handle, |c| {
                Ok::<_, sb_sqlite::DbError>((
                    rows(
                        c,
                        "SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name",
                    )?,
                    rows(
                        c,
                        "SELECT *, typeof(stored_at) AS at_type, typeof(revision) AS rev_type FROM delivery_packages ORDER BY campaign_id, revision",
                    )?,
                ))
            })
            .expect("dump");
        self.db.close(&handle).expect("close");
        Outcome::Ok(object([
            ("results", array(results)),
            ("schema", schema),
            ("rows", table),
        ]))
    }

    pub fn run(&mut self, case: &Case) -> Outcome {
        let input = &case.input;
        match case.op.as_str() {
            "plan" => plan(input),
            "largest" => Outcome::Ok(sb_replay::number(largest_deadline_that_fits(
                number(at(input, "boot")),
                opt_number(input, "budget"),
            ))),
            "hygiene" => hygiene(input),
            "status" => status(input),
            "describeBuild" => Outcome::Ok(s(describe_build(&verdict(at(input, "b"))))),
            "claims" => {
                let c =
                    summarize_claims(&list(at(input, "lines")).iter().map(js).collect::<Vec<_>>());
                Outcome::Ok(claims_value(&c))
            }
            "duration" => Outcome::Ok(s(format_duration(number(at(input, "ms"))))),
            "guardian" => Outcome::Ok(s(format_guardian_status(
                &guardian_snapshot(at(input, "g")),
                opt_number(input, "now"),
            ))),
            "measure" => match format_measurement(
                &report(at(input, "report")),
                &text(at(input, "root")),
                opt_number(input, "now"),
            ) {
                Ok(text) => Outcome::Ok(s(text)),
                Err(e) => e.into(),
            },
            "build" => build(input),
            "assemble" => assemble(input),
            "gather" => gather(input),
            "store" => self.store(input),
            other => panic!("unknown op {other}"),
        }
    }
}
