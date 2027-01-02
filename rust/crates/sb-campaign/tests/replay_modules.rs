//! The recorded phone build, budget wait, failure kinds and docs path (`record-modules.ts`).

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use sb_acceptance::campaign::device_run::{
    DeviceInstaller, InstallAnswer, MobilePlatform, OnDecision, SimulatorExport, TicketValue,
};
use sb_acceptance::campaign::producer_evidence::{EvidenceDecision, EvidenceRefusal};
use sb_acceptance::campaign::types::{
    AttemptEvidence, BuildArtifact, CampaignMilestone, GateBudgets, MilestoneSpec, MilestoneStatus,
    PhoneBuildOutcome, PhoneBuildRecord, PhonePlatform, PlayerBuildEvidence,
};
use sb_campaign::campaign::campaign_budget_wait::{
    BudgetHold, BudgetTasks, hold_for_budget, worked_ms,
};
use sb_campaign::campaign::delivery_failure_kinds::{DeliveryFailureFlags, delivery_failure_kinds};
use sb_campaign::campaign::phone_build::{
    BuildRun, PhoneBuildContext, TicketedBuild, kept_project_target, phone_build_clause,
    phone_build_lines, phone_build_proofs, phone_candidates, ticketed_build, with_phone_build,
};
use sb_campaign::campaign::supplied_gdd_path::unused_docs_path;
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir, assert_replay, object, to_number};
use sb_rt::{Task as Running, start};

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Undefined | Value::Null))
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    get(value, key).and_then(Value::as_str).cloned()
}

fn plain(value: &Value, key: &str) -> Option<String> {
    text(value, key).map(|t| t.to_string_lossy())
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    get(value, key).and_then(Value::as_bool)
}

fn num(value: &Value, key: &str) -> Option<f64> {
    get(value, key).and_then(Value::as_number)
}

fn items<'a>(value: &'a Value, key: &str) -> Option<&'a [Value]> {
    get(value, key).and_then(Value::as_array)
}

fn strings(all: &[JsString]) -> Value {
    Value::Array(all.iter().cloned().map(Value::String).collect())
}

fn texts(value: &Value, key: &str) -> Option<Vec<JsString>> {
    items(value, key).map(|a| a.iter().filter_map(|v| v.as_str().cloned()).collect())
}

fn phone_record(v: &Value) -> PhoneBuildRecord {
    PhoneBuildRecord {
        platform: PhonePlatform::parse(&plain(v, "platform").unwrap()).unwrap(),
        outcome: PhoneBuildOutcome::parse(&plain(v, "outcome").unwrap()).unwrap(),
        missing: texts(v, "missing"),
        why: text(v, "why"),
        simulator_sdk: flag(v, "simulatorSdk"),
    }
}

fn build(v: &Value) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        receipt: text(v, "receipt"),
        artifacts: items(v, "artifacts").map(|a| {
            a.iter()
                .map(|a| BuildArtifact {
                    target: text(a, "target"),
                    artifact_path: text(a, "artifactPath").unwrap(),
                    ios_sdk: text(a, "iosSdk"),
                })
                .collect()
        }),
        ios_sdk: text(v, "iosSdk"),
        builder_exit_code: num(v, "builderExitCode"),
        phone_build: get(v, "phoneBuild").map(phone_record),
        ran: flag(v, "ran") == Some(true),
        ok: flag(v, "ok"),
        reasons: texts(v, "reasons"),
        target: text(v, "target"),
        artifact_path: text(v, "artifactPath"),
        detail: text(v, "detail"),
        ..PlayerBuildEvidence::default()
    }
}

fn put(out: &mut Object, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        out.insert(key, value);
    }
}

fn string(value: Option<&JsString>) -> Option<Value> {
    value.cloned().map(Value::String)
}

fn record_value(p: &PhoneBuildRecord) -> Value {
    let mut out = Object::new();
    put(&mut out, "platform", Some(p.platform.as_str().into()));
    put(&mut out, "outcome", Some(p.outcome.as_str().into()));
    put(&mut out, "why", string(p.why.as_ref()));
    put(&mut out, "simulatorSdk", p.simulator_sdk.map(Value::Bool));
    put(&mut out, "missing", p.missing.as_deref().map(strings));
    Value::Object(out)
}

fn build_value(b: &PlayerBuildEvidence) -> Value {
    let mut out = Object::new();
    put(&mut out, "ran", Some(Value::Bool(b.ran)));
    put(&mut out, "ok", b.ok.map(Value::Bool));
    put(&mut out, "target", string(b.target.as_ref()));
    put(&mut out, "artifactPath", string(b.artifact_path.as_ref()));
    put(&mut out, "reasons", b.reasons.as_deref().map(strings));
    put(&mut out, "detail", string(b.detail.as_ref()));
    put(&mut out, "iosSdk", string(b.ios_sdk.as_ref()));
    put(
        &mut out,
        "builderExitCode",
        b.builder_exit_code.map(Value::Number),
    );
    let artifacts = b.artifacts.as_ref().map(|all| {
        Value::Array(
            all.iter()
                .map(|a| {
                    let mut out = Object::new();
                    put(&mut out, "target", string(a.target.as_ref()));
                    put(
                        &mut out,
                        "artifactPath",
                        Some(Value::String(a.artifact_path.clone())),
                    );
                    put(&mut out, "iosSdk", string(a.ios_sdk.as_ref()));
                    Value::Object(out)
                })
                .collect(),
        )
    });
    put(&mut out, "artifacts", artifacts);
    put(&mut out, "receipt", string(b.receipt.as_ref()));
    put(
        &mut out,
        "phoneBuild",
        b.phone_build.as_ref().map(record_value),
    );
    Value::Object(out)
}

/// `actual` with its properties in the order `expected` has them: a build record is a typed
/// struct here, and the order it is stored in is its codec's.
fn in_order_of(actual: Value, expected: Option<&Value>) -> Value {
    match (&actual, expected) {
        (Value::Object(object), Some(Value::Object(expected))) => {
            let mut actual = object.clone();
            let mut out = Object::new();
            for (key, want) in expected.iter() {
                if let Some(value) = actual.remove(key.to_string_lossy().as_str()) {
                    out.insert(key.clone(), in_order_of(value, Some(want)));
                }
            }
            for (key, value) in actual.iter() {
                out.insert(key.clone(), value.clone());
            }
            Value::Object(out)
        }
        (Value::Array(all), Some(Value::Array(expected))) => Value::Array(
            all.iter()
                .cloned()
                .enumerate()
                .map(|(i, v)| in_order_of(v, expected.get(i)))
                .collect(),
        ),
        _ => actual,
    }
}

fn milestone() -> CampaignMilestone {
    CampaignMilestone {
        spec: MilestoneSpec::default(),
        status: MilestoneStatus::Pending,
        evidence: AttemptEvidence::default(),
        budgets: GateBudgets::default(),
        stored: Default::default(),
    }
}

struct Installer {
    names_a_device: bool,
    simulator: String,
    asked: Rc<RefCell<Vec<Value>>>,
}

fn scripted_build(detail: String) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: true,
        detail: Some(JsString::from(detail.as_str())),
        ..PlayerBuildEvidence::default()
    }
}

impl DeviceInstaller for Installer {
    fn names_a_device(&self) -> bool {
        self.names_a_device
    }

    fn install(
        &self,
        _: &str,
        _: &JsString,
        _: MobilePlatform,
        _: &str,
    ) -> Running<Result<InstallAnswer, AppError>> {
        start(async { Err(AppError::new("not installed here")) })
    }

    fn simulator_export(&self, project_root: &str) -> Option<SimulatorExport> {
        if self.simulator == "none" {
            return None;
        }
        self.asked.borrow_mut().push(Value::Array(vec![
            "simulatorExport".into(),
            project_root.into(),
        ]));
        Some(if self.simulator == "unavailable" {
            SimulatorExport::Unavailable("no simulator".into())
        } else {
            SimulatorExport::Build(Rc::new(|run_id: String| {
                start(async move { Ok(scripted_build(format!("sim {run_id}"))) })
            }))
        })
    }
}

async fn phone(input: Value) -> Value {
    let asked: Rc<RefCell<Vec<Value>>> = Rc::default();
    let installer = get(&input, "installer").map(|i| {
        Rc::new(Installer {
            names_a_device: flag(i, "namesADevice") == Some(true),
            simulator: plain(i, "simulator").unwrap(),
            asked: asked.clone(),
        }) as Rc<dyn DeviceInstaller>
    });
    let answers = items(&input, "answers").unwrap().to_vec();
    let at = Rc::new(Cell::new(0_usize));
    let context = PhoneBuildContext {
        gdd_text: text(&input, "gdd"),
        project_root: "/p".to_owned(),
        // The recorder pins `process.platform`.
        host: "linux",
        installer,
        build: Rc::new(|target: MobilePlatform, run_id: String| {
            start(async move { Ok(scripted_build(format!("{} {run_id}", target.as_str()))) })
        }),
        ticketed: {
            let asked = asked.clone();
            Rc::new(move |target: MobilePlatform, make: BuildRun| {
                let (asked, at, answers) = (asked.clone(), at.clone(), answers.clone());
                start(async move {
                    let made = make(format!("run{}", at.get())).await?;
                    asked.borrow_mut().push(Value::Array(vec![
                        "ticketed".into(),
                        target.as_str().into(),
                        Value::String(made.detail.unwrap()),
                    ]));
                    let answer = &answers[at.get().min(3)];
                    at.set(at.get() + 1);
                    if let Some(error) = plain(answer, "error") {
                        return Err(AppError::new(error));
                    }
                    Ok(TicketedBuild {
                        built: build(get(answer, "built").unwrap()),
                        said: build(get(answer, "said").unwrap()),
                    })
                })
            })
        },
    };
    // The recorder gave a milestone to nine cases in ten and says which.
    let mut kept = milestone();
    let out = with_phone_build(
        build(get(&input, "project").unwrap()),
        Some(&mut kept),
        context,
    )
    .await;
    let first = match out {
        Ok(out) => ("ok", build_value(&out)),
        Err(err) => ("error", err.to_string().as_str().into()),
    };
    let asked = Value::Array(asked.borrow().clone());
    object([
        first,
        ("asked", asked),
        (
            "kept",
            string(kept.evidence.project_build_target.as_ref()).unwrap_or(Value::Null),
        ),
    ])
}

async fn ticket(input: Value) -> Value {
    let said = build(get(&input, "said").unwrap());
    let refused = text(&input, "refused");
    let decision = plain(&input, "decision").unwrap();
    let throws = flag(&input, "throws") == Some(true);
    let out = ticketed_build(
        move |run, on_decision: OnDecision| {
            start(async move {
                let answered = run("id1".to_owned()).await?;
                if throws {
                    return Err(AppError::new("coordinator down"));
                }
                if decision != "none" {
                    // `refusal_of` reads only whether there was a decision.
                    on_decision(EvidenceDecision::Refused {
                        refusal: EvidenceRefusal::EvidenceMissing,
                        detail: JsString::new(),
                    });
                }
                let TicketValue::Build(built) = answered.value else {
                    panic!("not a build");
                };
                Ok(*built)
            })
        },
        move |decided| match (decided, refused) {
            (Some(_), refused) => refused,
            (None, Some(refused)) => {
                let mut out = refused;
                out.push_str(" (no decision)");
                Some(out)
            }
            (None, None) => None,
        },
        Rc::new(move |_| {
            let said = said.clone();
            start(async move { Ok(said) })
        }),
    )
    .await;
    object([
        ("said", build_value(&out.said)),
        ("built", build_value(&out.built)),
    ])
}

struct Parked(RefCell<Option<(String, f64)>>);

impl BudgetTasks for Parked {
    fn find_latest_lineage_task(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(self.0.borrow().as_ref().map(|(id, updated_at)| Task {
            estimated_cost_usd: None,
            id: id.clone(),
            chat_id: String::new(),
            channel_type: String::new(),
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: JsString::new(),
            status: TaskStatus::Blocked,
            prompt: JsString::new(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: 0.0,
            updated_at: *updated_at,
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
        }))
    }
}

fn status(name: &str) -> TaskStatus {
    match name {
        "blocked" => TaskStatus::Blocked,
        "failed" => TaskStatus::Failed,
        "completed" => TaskStatus::Completed,
        "executing" => TaskStatus::Executing,
        other => panic!("status {other}"),
    }
}

fn budget(input: &Value) -> Value {
    let parked = Rc::new(Parked(RefCell::new(None)));
    let mut kept = milestone();
    let steps = items(input, "steps").unwrap();
    let out = steps.iter().map(|step| {
        *parked.0.borrow_mut() = get(step, "parked").map(|p| {
            (
                plain(p, "id").unwrap(),
                to_number(get(p, "updatedAt").unwrap()),
            )
        });
        kept.evidence.started_at_ms = num(step, "startedAtMs");
        let now = num(step, "now").unwrap();
        let did: RefCell<Vec<Value>> = RefCell::default();
        let task_id = plain(step, "taskId");
        let output = text(step, "output").unwrap();
        let held = hold_for_budget(
            BudgetHold {
                tasks: parked.clone(),
                task_id: task_id.as_deref(),
                milestone: (flag(step, "withMilestone") == Some(true)).then_some(&mut kept),
                status: status(&plain(step, "status").unwrap()),
                output: &output,
                recheck: &mut |ms| {
                    did.borrow_mut()
                        .push(Value::Array(vec!["recheck".into(), Value::Number(ms)]));
                },
                resubmit: &mut |task| {
                    did.borrow_mut().push(Value::Array(vec![
                        "resubmit".into(),
                        task.id.as_str().into(),
                    ]));
                },
            },
            now,
        )
        .unwrap();
        let wait = kept.budgets.budget_wait.as_ref().map_or(Value::Null, |w| {
            object([
                ("clock", Value::Number(w.clock)),
                ("taskId", w.task_id.as_str().into()),
                ("seenAt", Value::Number(w.seen_at)),
                ("waitedMs", Value::Number(w.waited_ms)),
            ])
        });
        object([
            ("held", Value::Bool(held)),
            ("did", Value::Array(did.into_inner())),
            ("wait", wait),
            ("worked", Value::Number(worked_ms(&kept, now + 5000.0))),
        ])
    });
    Value::Array(out.collect())
}

fn kinds(input: &Value) -> Value {
    let f = get(input, "flags").unwrap();
    let on = |key| flag(f, key) == Some(true);
    let kinds = delivery_failure_kinds(DeliveryFailureFlags {
        tests_not_run: on("testsNotRun"),
        tests_filtered: on("testsFiltered"),
        compile_broken: on("compileBroken"),
        compile_not_run: on("compileNotRun"),
        playthrough_missing: on("playthroughMissing"),
        playthrough_refused: on("playthroughRefused"),
        playthrough_undriveable: on("playthroughUndriveable"),
        playthrough_no_actions: on("playthroughNoActions"),
        playthrough_no_frames: on("playthroughNoFrames"),
        build_broken: on("buildBroken"),
        build_not_run: on("buildNotRun"),
        player_missing: on("playerMissing"),
        player_broken: on("playerBroken"),
        claims_broken: on("claimsBroken"),
        structure_refused: on("structureRefused"),
        queued_gaps: on("queuedGaps"),
        device_broken: on("deviceBroken"),
        target_unbuilt: on("targetUnbuilt"),
        scope_rows_failing: on("scopeRowsFailing"),
        scope_checks_faulted: on("scopeChecksFaulted"),
        scope_unmeasured: on("scopeUnmeasured"),
    });
    Value::Array(kinds.into_iter().map(Value::from).collect())
}

fn docs_path(input: &Value) -> Value {
    let base = plain(input, "base").unwrap();
    let root = TempDir::new().unwrap();
    let docs = PathBuf::from(root.join("docs"));
    std::fs::create_dir(&docs).unwrap();
    for file in items(input, "taken").unwrap() {
        let path = docs.join(plain(file, "name").unwrap());
        // The name may already be there.
        let _ = if flag(file, "dir") == Some(true) {
            std::fs::create_dir(path)
        } else if path.exists() {
            Ok(())
        } else {
            std::fs::write(path, plain(file, "text").unwrap())
        };
    }
    let out = unused_docs_path(&root.path(), &base, &text(input, "text").unwrap());
    out.as_str().into()
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    let value = match case.op.as_str() {
        "report" => {
            let b = get(input, "build").map(build);
            object([
                ("proofs", strings(&phone_build_proofs(b.as_ref()))),
                ("clause", Value::String(phone_build_clause(b.as_ref()))),
                ("lines", strings(&phone_build_lines(b.as_ref()))),
            ])
        }
        "candidates" => {
            let out = phone_candidates(text(input, "gdd").as_ref(), &plain(input, "host").unwrap())
                .unwrap();
            Value::Array(out.iter().map(|p| p.as_str().into()).collect())
        }
        "kept" => {
            let milestones = items(input, "milestones").map(|all| {
                all.iter()
                    .map(|m| {
                        let mut out = milestone();
                        out.evidence.project_build_target = text(m, "projectBuildTarget");
                        out
                    })
                    .collect::<Vec<_>>()
            });
            kept_project_target(milestones.as_deref())
                .unwrap()
                .map_or(Value::Null, |t| t.as_str().into())
        }
        "phone" => {
            let input = input.clone();
            sb_rt::run(phone(input)).unwrap()
        }
        "ticket" => {
            let input = input.clone();
            sb_rt::run(ticket(input)).unwrap()
        }
        "budget" => budget(input),
        "kinds" => kinds(input),
        "path" => docs_path(input),
        other => panic!("op {other}"),
    };
    let expected = match &case.expect {
        Outcome::Ok(v) => Some(v),
        Outcome::Err { .. } => None,
    };
    match case.op.as_str() {
        "phone" => {
            // `milestone` says whether the recorder passed one.
            let value = with_recorded_milestone(value, expected);
            Outcome::ok(in_order_of(value, expected))
        }
        "ticket" => Outcome::ok(in_order_of(value, expected)),
        _ => Outcome::ok(value),
    }
}

/// Where the recorder passed no milestone, nothing was kept.
fn with_recorded_milestone(value: Value, expected: Option<&Value>) -> Value {
    let Some(mut out) = value.as_object().cloned() else {
        return value;
    };
    let passed = expected.and_then(|e| e.get("milestone")) == Some(&Value::Bool(true));
    if !passed {
        out.insert("kept", Value::Null);
    }
    out.insert("milestone", Value::Bool(passed));
    Value::Object(out)
}

#[test]
fn replays_the_recorded_modules() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM1/modules.json");
    assert_replay(&path, run);
}
