//! Campaigns the original's test file does not have, over the fakes of [`tests_camt1_support`],
//! compared whole with what the original did
//! (`rust/fixtures/sb-campaign/W9-CAMT1/record-held-out.ts`): every prompt, message and cancel,
//! and the stored row.
//!
//! [`tests_camt1_support`]: super::tests_camt1_support

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;

use sb_acceptance::campaign::model::CampaignState;
use sb_contracts::tasks::types::{TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
use sb_replay::{Case, Outcome, load_here, replay};
use sb_sqlite::Handle;
use sb_values::tasks::interruption::SYSTEM_INTERRUPTION_MARKER;

use super::scope_service::CompileVerdict;
use super::tasks::CampaignTasks;
use super::tests_camt1_support::{H, case, json, planned, wait_for};
use crate::campaign::campaign_planner::CoverageGaps;
use crate::re::{Rx, js_regex};

js_regex!(CAMPAIGN_ID, r"campaign_\d+_[0-9a-z]+", "g");
js_regex!(
    UUID,
    r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
    "g"
);
js_regex!(ISO, r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z", "g");
js_regex!(SHA256, r"\b[0-9a-f]{64}\b", "g");
js_regex!(SHA1, r"\b[0-9a-f]{40}\b", "g");
js_regex!(SHORT_SHA, r"as `[0-9a-f]{7,}`", "g");
js_regex!(CLOCK, r"\b\d{1,2}:\d\d:\d\d(?=\s[AP]M)", "g");
js_regex!(MS, r"\b[12]\d{12}(?:\.\d+)?\b", "g");

/// What a run decides by itself: its folders, ids, times and digests.
fn mask(roots: &[String], text: &JsString) -> JsString {
    let mut text = text.to_string_lossy();
    for root in roots {
        text = text.replace(root.as_str(), "<dir>");
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    for (key, with) in [
        (&CAMPAIGN_ID, "<campaign>"),
        (&UUID, "<uuid>"),
        (&ISO, "<iso>"),
        (&SHA256, "<sha256>"),
        (&SHA1, "<sha1>"),
        (&SHORT_SHA, "as `<sha>`"),
        (&CLOCK, "<clock>"),
        (&MS, "<ms>"),
    ] {
        units = key.sub(&units, with).unwrap();
    }
    JsString::from_units(units)
}

fn mask_all(roots: &[String], value: &Value) -> Value {
    match value {
        Value::String(text) => mask(roots, text).into(),
        Value::Number(n) if *n > 1e12 => "<ms>".into(),
        Value::Array(all) => Value::Array(all.iter().map(|v| mask_all(roots, v)).collect()),
        Value::Object(all) => Value::Object(
            all.iter()
                .map(|(key, v)| (key.clone(), mask_all(roots, v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

fn status_of(name: &str) -> TaskStatus {
    [
        TaskStatus::Pending,
        TaskStatus::Executing,
        TaskStatus::Paused,
        TaskStatus::Blocked,
        TaskStatus::Completed,
        TaskStatus::Failed,
        TaskStatus::Cancelled,
    ]
    .into_iter()
    .find(|status| status.as_str() == name)
    .unwrap()
}

fn strings(all: &[String]) -> Value {
    Value::Array(all.iter().map(|v| v.as_str().into()).collect())
}

static NOTHING: Value = Value::Undefined;

/// One step's arguments.
struct Args<'a>(&'a [Value]);

impl Args<'_> {
    fn at(&self, i: usize) -> &Value {
        self.0.get(i).unwrap_or(&NOTHING)
    }

    fn text(&self, i: usize) -> String {
        self.at(i).as_str().unwrap().to_string_lossy()
    }

    fn number(&self, i: usize) -> f64 {
        self.at(i).as_number().unwrap()
    }

    fn texts(&self, i: usize) -> Vec<String> {
        let all = self.at(i).as_array().unwrap();
        all.iter()
            .map(|v| v.as_str().unwrap().to_string_lossy())
            .collect()
    }
}

/// One campaign being driven, and how much of each record the last look took.
struct Play {
    id: String,
    rows: Handle,
    roots: [String; 2],
    closes: Rc<Cell<bool>>,
    seen: [usize; 8],
    log: Vec<Value>,
}

impl Play {
    fn new(h: &mut H) -> Self {
        *h.planner.ladder.borrow_mut() = planned(&[
            (
                "Sprint 1 — Ovens",
                "build the harbour ovens, verify compile",
            ),
            (
                "Sprint 2 — Ferries",
                "build the bread ferries, PlayMode green",
            ),
            (
                "Sprint 3 — Opening day",
                "integrate, full suite, DELIVERY REPORT",
            ),
        ]);
        let closes = Rc::new(Cell::new(false));
        let closing = closes.clone();
        *h.planner.resolve.borrow_mut() = Rc::new(move |names| {
            let (closed, open) = if closing.get() {
                (names.to_vec(), Vec::new())
            } else {
                (Vec::new(), names.to_vec())
            };
            Ok(CoverageGaps {
                closed,
                open,
                unasked: Vec::new(),
            })
        });
        h.ctl.build_verdict.borrow_mut().artifact_path = Some("/nowhere/Builds/Harbour.app".into());
        let real = std::fs::canonicalize(&h.dir).unwrap();
        Self {
            id: String::new(),
            rows: h.db.open(&format!("{}/campaigns.db", h.dir)).unwrap(),
            roots: [real.to_string_lossy().into_owned(), h.dir.clone()],
            closes,
            seen: [0; 8],
            log: Vec::new(),
        }
    }

    fn row(&self, h: &H) -> Value {
        let mut rows =
            h.db.with(&self.rows, |c| {
                sb_sqlite::all(c, "SELECT * FROM campaigns", &[])
            })
            .unwrap();
        Value::Object(rows.remove(0))
    }

    /// Every record of the fakes, whole.
    fn records(h: &H) -> [Vec<Value>; 8] {
        let tasks = h.tasks.state.borrow();
        let reason = |id: &String| {
            let reason = tasks.cancel_reasons.get(id).copied().flatten();
            Value::Array(vec![
                id.as_str().into(),
                reason.map_or(Value::Null, |r| r.as_str().into()),
            ])
        };
        let titles = |ladder: &Vec<crate::campaign::campaign_planner::CoverageMilestone>| {
            Value::Array(ladder.iter().map(|m| m.title.clone().into()).collect())
        };
        [
            tasks
                .submitted
                .iter()
                .map(|s| s.prompt.as_str().into())
                .collect(),
            h.ctl
                .messages
                .borrow()
                .iter()
                .map(|(_, text)| text.as_str().into())
                .collect(),
            tasks.cancelled.iter().map(reason).collect(),
            tasks.resumed.iter().map(|id| id.as_str().into()).collect(),
            h.ctl
                .build_targets_asked
                .borrow()
                .iter()
                .map(|t| t.as_deref().map_or(Value::Null, Value::from))
                .collect(),
            h.ctl
                .player_runs
                .borrow()
                .iter()
                .map(|at| at.as_str().into())
                .collect(),
            h.planner.audit_calls.borrow().iter().map(titles).collect(),
            h.planner
                .resolve_calls
                .borrow()
                .iter()
                .map(|names| strings(names))
                .collect(),
        ]
    }

    /// Everything since the last look, once nothing has moved for a while.
    async fn look(&mut self, h: &H) {
        let shape = |play: &Self| {
            let counts = Self::records(h).map(|all| all.len());
            (counts, sb_js::json::stringify(&play.row(h)).unwrap())
        };
        let (mut calm, mut last) = (0, shape(self));
        while calm < 8 {
            sb_rt::sleep(50.0).await;
            let now = shape(self);
            calm = if now == last { calm + 1 } else { 0 };
            last = now;
        }
        let names = [
            "submitted",
            "messages",
            "cancelled",
            "resumed",
            "built",
            "played",
            "audited",
            "resolved",
        ];
        let mut out = Object::default();
        for (i, all) in Self::records(h).into_iter().enumerate() {
            let taken = std::mem::replace(&mut self.seen[i], all.len());
            out.insert(names[i], Value::Array(all[taken..].to_vec()));
        }
        let statuses = h.tasks.state.borrow().statuses.clone();
        let statuses = statuses
            .iter()
            .map(|(id, s)| Value::Array(vec![id.as_str().into(), s.as_str().into()]));
        out.insert("statuses", Value::Array(statuses.collect()));
        out.insert("row", self.row(h));
        let out = mask_all(&self.roots, &Value::Object(out));
        self.log.push(Value::Array(vec!["look".into(), out]));
    }

    fn patch(&self, h: &H, change: &Value) {
        let mut stored = h.stored(&self.id);
        let number = |key: &str| change.get(key).and_then(Value::as_number);
        let text = |key: &str| {
            let text = change.get(key).and_then(Value::as_str);
            text.map(JsString::to_string_lossy)
        };
        if let Some(state) = text("state") {
            stored.state = CampaignState::parse(&state).unwrap();
        }
        if let Some(reported) = change.get("reported").and_then(Value::as_bool) {
            stored.delivery.delivery_reported = Some(reported);
        }
        let milestone = &mut stored.milestones[number("m").unwrap_or(0.0) as usize];
        if let Some(attempts) = number("attempts") {
            milestone.budgets.attempts = attempts;
        }
        if let Some(hours) = number("hoursAgo") {
            milestone.evidence.started_at_ms = Some(sb_rt::date_now() - hours * 3_600_000.0);
        }
        if let Some(task_id) = text("taskId") {
            milestone.evidence.task_id = Some(task_id);
        }
        if change.get("forget").is_some() {
            milestone.evidence.task_ids = None;
        }
        if let Some(prompt) = text("prompt") {
            milestone.spec.prompt = prompt.as_str().into();
        }
        if let Some(more) = text("append") {
            milestone.spec.prompt.push(&more.as_str().into());
        }
        h.save(&stored);
    }

    fn git(&mut self, h: &H, args: &[String], keep: bool) {
        let out = Command::new("git")
            .args(["-C", &h.project_root])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        if keep {
            let said = JsString::from(String::from_utf8(out.stdout).unwrap().as_str());
            self.log.push(Value::Array(vec![
                "git".into(),
                args[0].as_str().into(),
                mask(&self.roots, &said).into(),
            ]));
        }
    }

    fn answered(&mut self, step: &str, handled: bool) {
        self.log
            .push(Value::Array(vec![step.into(), handled.into()]));
    }

    async fn step(&mut self, h: &H, step: &str, args: Args<'_>) {
        match step {
            "start" => self.id = h.id(&h.start_gdd(&args.text(0))),
            "idea" => self.id = h.id(&h.start_idea(&args.text(0))),
            "submitted" => h.submitted(args.number(0) as usize).await,
            "state" => {
                let state = CampaignState::parse(&args.text(0)).unwrap();
                h.state(&self.id, state).await;
            }
            "reported" => {
                wait_for("the report", || {
                    h.stored(&self.id).delivery.delivery_reported == Some(true)
                })
                .await;
            }
            "generation" => {
                wait_for("the generation", || {
                    h.stored(&self.id).stop_generation == Some(args.number(0))
                })
                .await;
            }
            "settle" => match args.at(1).as_str() {
                Some(task) => h.settle_task(&args.text(0), &task.to_string_lossy()),
                None => h.settle(&args.text(0)),
            },
            "emit" => {
                let said = args.at(2).as_str().map(JsString::to_string_lossy);
                let said = said.map(|s| s.replacen("<marker>", SYSTEM_INTERRUPTION_MARKER, 1));
                let event = format!("task:{}", args.text(0));
                h.tasks.emit(&event, &args.text(1), said.as_deref());
            }
            "mark" => h
                .tasks
                .mark_terminal(&args.text(0), status_of(&args.text(1))),
            "retry" => {
                h.tasks.add_retry(&args.text(0), status_of(&args.text(1)));
            }
            "submit" => {
                let milestone = &h.stored(&self.id).milestones[args.number(1) as usize];
                let prompt = milestone.spec.prompt.to_string_lossy();
                let prompt = format!("{}{prompt}{}", args.text(0), args.text(2));
                h.tasks.submit_as_case("cli-local", &prompt);
            }
            "cancel" => {
                assert_eq!(args.text(1), "user");
                let reason = Some(TaskCancelReason::User);
                CampaignTasks::cancel(&*h.tasks, &args.text(0), reason).unwrap();
            }
            "updatedAgo" => {
                let at = sb_rt::date_now() - args.number(1) * 60_000.0;
                h.tasks.set_updated_at(&args.text(0), at);
            }
            "patch" => self.patch(h, args.at(0)),
            "resume" => h.manager.resume_active().await.unwrap(),
            "revive" => {
                let (chat, text) = (args.text(0), args.text(1).as_str().into());
                let revived = h.manager.try_handle_revive(&chat, &text, None, None);
                let revived = revived.await.unwrap();
                self.answered(step, revived);
            }
            "approve" => {
                let (chat, text) = (args.text(0), args.text(1).as_str().into());
                let handled = h.manager.try_handle_approval(&chat, &text, None);
                let handled = handled.await.unwrap();
                self.answered(step, handled);
            }
            "compile" => {
                let answer = args.at(0);
                *h.ctl.compile_verdict.borrow_mut() = CompileVerdict {
                    ok: answer.get("ok").and_then(Value::as_bool).unwrap(),
                    receipt: None,
                    ran: answer.get("ran").and_then(Value::as_bool).unwrap(),
                    errors: answer.get("errors").and_then(Value::as_number),
                    detail: answer.get("detail").and_then(Value::as_str).cloned(),
                    refused: None,
                };
            }
            "player" => {
                *h.ctl.player_verdict_on_run.borrow_mut() =
                    args.at(0).as_bool().map(|ok| (ok, json("{}")));
            }
            "runRecord" => *h.ctl.run_record.borrow_mut() = args.at(0).as_object().cloned(),
            "editorVerdict" => {
                h.ctl
                    .write_playthrough_verdict(args.at(0).as_bool().unwrap(), &Value::Null);
            }
            "quiet" => h.tasks.on_task_completed(|| {}),
            "audit" => {
                let gaps = args.texts(0).iter().map(|g| g.as_str().into()).collect();
                h.planner.audit_once.borrow_mut().push_back(Ok(gaps));
                self.closes.set(args.at(1).as_bool().unwrap());
            }
            "put" => h.write_project(&args.text(0), &args.text(1)),
            "remove" => {
                let path = PathBuf::from(h.path(&args.text(0)));
                if path.is_dir() {
                    std::fs::remove_dir_all(path).unwrap();
                } else {
                    std::fs::remove_file(path).unwrap();
                }
            }
            "read" => {
                let text = std::fs::read_to_string(h.path(&args.text(0))).unwrap();
                self.log.push(Value::Array(vec![
                    "read".into(),
                    args.at(0).clone(),
                    mask(&self.roots, &text.as_str().into()).into(),
                ]));
            }
            "git" => self.git(h, &args.texts(0), args.at(1).as_bool().unwrap()),
            "chain" => set_live_chain_member_names(&args.texts(0)),
            "overloaded" => {
                h.health.record_overloaded("oven-line", "quota wall");
            }
            "recovered" => h.health.clear_provider_state("oven-line"),
            "autoRevive" => {
                h.manager
                    .schedule_auto_revive(&self.id, args.number(0), None);
            }
            "newGenerationDuringPlay" => {
                let (storage, id, ctl) = (h.storage.clone(), self.id.clone(), h.ctl.clone());
                *h.ctl.after_player_run.borrow_mut() = Some(Rc::new(move || {
                    let mut live = storage.get(&id).unwrap().unwrap();
                    live.stop_generation = Some(live.stop_generation.unwrap_or(0.0) + 1.0);
                    live.state = CampaignState::Executing;
                    storage.save(&live).unwrap();
                    *ctl.after_player_run.borrow_mut() = None;
                }));
            }
            "sleep" => sb_rt::sleep(args.number(0)).await,
            "look" => self.look(h).await,
            other => panic!("no step {other}"),
        }
    }
}

fn play(input: &Value) -> Outcome {
    let steps = input.get("steps").unwrap().as_array().unwrap().to_vec();
    let said = Rc::new(RefCell::new(Value::Null));
    let out = said.clone();
    case(async move |h| {
        let mut play = Play::new(h);
        for step in &steps {
            let step = step.as_array().unwrap();
            let name = step[0].as_str().unwrap().to_string_lossy();
            play.step(h, &name, Args(&step[1..])).await;
        }
        h.db.close(&play.rows).unwrap();
        *out.borrow_mut() = Value::Array(play.log);
    });
    Outcome::Ok(said.take())
}

#[test]
fn campaigns_the_original_has_no_case_for_end_as_they_do_there() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAMT1/held-out.json");
    let cases: Vec<Case> = load_here(&path).unwrap();
    assert_eq!(cases.len(), 17);
    // Each on a thread of its own: most of a case is waiting.
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let running: Vec<_> = cases
            .iter()
            .map(|case| {
                scope.spawn(move || {
                    let report = replay(std::slice::from_ref(case), |case| play(&case.input));
                    (report.failed > 0).then(|| report.to_string())
                })
            })
            .collect();
        running
            .into_iter()
            .filter_map(|at| at.join().unwrap())
            .collect()
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
