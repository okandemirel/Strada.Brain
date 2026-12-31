//! The port's side of `checker.json`: what `record.ts` leaves out of W3-PRV4.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::selection::run_evidence::{RunChanged, RunEvidence};
use sb_contracts::learning::types::{
    RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactState, RuntimeArtifactStats,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_proc::host::SystemHost;
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry, SuccessKind,
};
use sb_providers::agents::providers::provider_manager::*;
use sb_providers::agents::providers::provider_outage::*;
use sb_providers::agents::providers::provider_preferences::*;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_providers::agents::providers::selection::conversation_hold::{
    SelectionRun, with_selection_conversation,
};
use sb_providers::agents::providers::selection::model_chooser::*;
use sb_providers::agents::providers::selection::model_roster::*;
use sb_providers::agents::providers::selection::model_selector::*;
use sb_providers::agents::providers::selection::model_unresponsive::UnresponsiveModels;
use sb_providers::agents::providers::selection::model_verdicts::*;
use sb_providers::agents::providers::selection::owner_limits::*;
use sb_providers::agents::providers::selection::probe_seats::ProbeSeats;
use sb_providers::agents::providers::selection::roster_view::*;
use sb_providers::agents::providers::selection::routing_info::*;
use sb_providers::agents::providers::selection::run_choice::choose_for_run;
use sb_providers::agents::providers::selection::task_aware_provider::*;
use sb_providers::agents::review::codex_second_opinion::*;
use sb_providers::common::cli_process::SystemSpawnSync;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::{Outcome, replay};
use sb_rt::Task;
use sb_sqlite::Db;

use super::runner::*;

/// Of the elements of an array.
fn at_of(v: &Value, i: usize) -> String {
    v.as_array()
        .and_then(|a| a.get(i)?.as_str().map(JsString::to_string_lossy))
        .unwrap_or_default()
}

fn text_or_null(value: Option<&str>) -> Value {
    or_null(value.map(s))
}

fn js_strings(v: &Value, key: &str) -> Vec<JsString> {
    list(v, key)
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

fn task_of(v: &Value) -> TaskClassification {
    TaskClassification {
        r#type: TaskType::parse(&text(v, "type")).unwrap(),
        complexity: TaskComplexity::Simple,
        criticality: TaskCriticality::Low,
    }
}

fn kind_named(text: &str) -> WorkloadType {
    WorkloadType::parse(text).unwrap()
}

// ── What the runs showed ───────────────────────────────────────────────────

fn evidence(v: &Value) -> RunEvidence {
    RunEvidence {
        admits: flag(v, "admits"),
        undone: flag(v, "undone"),
        changed: RunChanged::parse(&text(v, "changed")).unwrap(),
        claims: flag(v, "claims"),
    }
}

fn trace_of(v: &Value) -> ExecutionTrace {
    ExecutionTrace {
        provider: text(v, "provider"),
        model: opt_text(v, "model"),
        model_unconfirmed: opt(v, "modelUnconfirmed").and_then(Value::as_bool),
        role: ExecutionRole::parse(&text(v, "role")).unwrap(),
        phase: ExecutionPhase::parse(&text(v, "phase")).unwrap(),
        source: ExecutionTraceSource::parse(&text(v, "source")).unwrap(),
        reason: "why".to_owned(),
        task: task_of(v.get("task").unwrap()),
        timestamp: 1.0,
        identity_key: None,
        chat_id: None,
        task_run_id: opt_text(v, "taskRunId"),
    }
}

fn outcome_of(v: &Value) -> PhaseOutcome {
    let t = trace_of(v);
    PhaseOutcome {
        provider: t.provider,
        model: t.model,
        model_unconfirmed: t.model_unconfirmed,
        role: t.role,
        phase: t.phase,
        source: t.source,
        status: PhaseOutcomeStatus::parse(&text(v, "status")).unwrap(),
        reason: "why".into(),
        task: t.task,
        timestamp: 1.0,
        identity_key: None,
        chat_id: None,
        task_run_id: t.task_run_id,
        telemetry: opt(v, "telemetry").map(|t| PhaseOutcomeTelemetry {
            output_tokens: opt_num(t, "outputTokens"),
            ..PhaseOutcomeTelemetry::default()
        }),
        awaits_owner: opt(v, "awaitsOwner").and_then(Value::as_bool),
    }
}

fn verdict_row(row: &VerdictRow) -> Value {
    object(vec![
        ("seat", Some(s(&row.seat))),
        ("model", Some(s(&row.model))),
        ("kind", Some(s(&row.kind))),
        ("run", Some(s(&row.run))),
        ("success", Some(b(row.success))),
        ("at", Some(n(row.at))),
    ])
}

fn kinds_of(kinds: &[(String, VerdictRecord)]) -> Value {
    arr(kinds.iter().map(|(k, r)| arr([s(k), record_members(r)])))
}

fn roster() -> Rc<ModelRosterStore> {
    Rc::new(ModelRosterStore::new(Db::spawn().unwrap(), ":memory:").unwrap())
}

fn verdicts(input: &Value) -> Value {
    at(START);
    let seats = strings(input, "seats");
    let roster = roster();
    let uninstall = install_model_verdicts(Rc::new(ModelVerdicts::new(
        roster.clone(),
        Box::new(move |seat| seats.iter().any(|s| s == seat)),
        Rc::new(sb_rt::date_now),
    )));
    let mark = mark();
    let mut results = Vec::new();
    for step in list(input, "steps") {
        at(num(step, "now"));
        let run = text(step, "run");
        let mut result = Value::Null;
        match text(step, "op").as_str() {
            "trace" => note_model_trace(&trace_of(step.get("trace").unwrap())),
            "outcome" => note_model_outcome(&outcome_of(step.get("outcome").unwrap())),
            "result" => note_run_result(&run, evidence(step.get("evidence").unwrap())),
            "verify" => note_node_verification(&run, flag(step, "success")),
            "kind" => note_run_kind(&run, kind_named(&text(step, "kind"))),
            "worker" => {
                result = or_null(worker_of_run(&run).map(|w| arr([s(w.seat), s(w.model)])));
            }
            _ => {}
        }
        results.push(result);
    }
    let all = ModelVerdicts::new(roster.clone(), Box::new(|_| true), Rc::new(sb_rt::date_now));
    let records = all.records().unwrap();
    let rows = roster.verdicts(0.0, None).unwrap();
    roster.close();
    note_run_result(
        "r1",
        RunEvidence {
            admits: false,
            undone: false,
            changed: RunChanged::No,
            claims: false,
        },
    );
    uninstall();
    note_run_kind("r1", WorkloadType::Review);
    let records = records.iter().map(|r| {
        object(vec![
            ("seat", Some(s(&r.seat))),
            ("model", Some(s(&r.model))),
            ("kinds", Some(kinds_of(&r.kinds))),
            ("pooled", Some(record_members(&r.pooled))),
        ])
    });
    object(vec![
        ("results", Some(arr(results))),
        ("records", Some(arr(records))),
        ("rows", Some(arr(rows.iter().map(verdict_row)))),
        ("after", Some(or_null(worker_of_run("r1").map(|_| b(true))))),
        ("logs", Some(since(&mark))),
    ])
}

fn remembered(input: &Value) -> Value {
    at(START);
    let roster = roster();
    let v = ModelVerdicts::new(roster.clone(), Box::new(|_| true), Rc::new(sb_rt::date_now));
    let trace = |run: &str| ExecutionTrace {
        provider: "openai".to_owned(),
        model: Some("m".to_owned()),
        model_unconfirmed: None,
        role: ExecutionRole::Executor,
        phase: ExecutionPhase::Executing,
        source: ExecutionTraceSource::ToolTurnAffinity,
        reason: String::new(),
        task: TaskClassification {
            r#type: TaskType::Planning,
            complexity: TaskComplexity::Simple,
            criticality: TaskCriticality::Low,
        },
        timestamp: 1.0,
        identity_key: None,
        chat_id: None,
        task_run_id: Some(run.to_owned()),
    };
    let shown = |admits, changed| RunEvidence {
        admits,
        undone: false,
        changed,
        claims: false,
    };
    v.note_run_kind("first", WorkloadType::Review);
    v.note_run_result("first", shown(true, RunChanged::No))
        .unwrap();
    v.note_trace(&trace("first"));
    for i in 0..num(input, "count") as usize {
        let run = format!("r{i}");
        v.note_run_kind(&run, WorkloadType::Planning);
        v.note_trace(&trace(&run));
        v.note_run_result(&run, shown(false, RunChanged::Yes))
            .unwrap();
    }
    v.note_outcome(&approved(trace("first"))).unwrap();
    object(vec![
        ("worker", Some(b(v.worker_of("first").is_some()))),
        (
            "rows",
            Some(arr(roster
                .verdicts(0.0, None)
                .unwrap()
                .iter()
                .map(verdict_row))),
        ),
    ])
}

fn approved(t: ExecutionTrace) -> PhaseOutcome {
    PhaseOutcome {
        provider: t.provider,
        model: t.model,
        model_unconfirmed: None,
        role: t.role,
        phase: t.phase,
        source: t.source,
        status: PhaseOutcomeStatus::Approved,
        reason: JsString::default(),
        task: t.task,
        timestamp: 1.0,
        identity_key: None,
        chat_id: None,
        task_run_id: t.task_run_id,
        telemetry: None,
        awaits_owner: None,
    }
}

// ── The whole chain down ───────────────────────────────────────────────────

/// `String(number)`, read back.
fn number_of(text: &str) -> f64 {
    text.parse().unwrap_or(f64::NAN)
}

fn outage(input: &Value) -> Value {
    at(num(input, "start"));
    set_live_chain_member_names(&[]);
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let mut results = Vec::new();
    for step in list(input, "steps") {
        sb_rt::pass_virtual_time(num(step, "by") as u64);
        let name = text(step, "name");
        match text(step, "op").as_str() {
            "fail" => health.record_failure(&name, "down \u{1F600}"),
            "down" => {
                for name in strings(step, "downs") {
                    health.record_quota_exhausted_short(&name, "429");
                }
            }
            "quota" => health.record_quota_exhausted(&name, "quota"),
            "stop" => health.record_quota_hard_stop(&name, num(step, "ms"), "quota"),
            "overload" => health.record_overloaded(&name, "529"),
            "ok" => health.record_success(&name, SuccessKind::Real),
            "probe" => health.record_success(&name, SuccessKind::Probe),
            "live" => set_live_chain_member_names(&strings(step, "live")),
            _ => {}
        }
        let at = opt_text(step, "at").map(|at| number_of(&at));
        let failures = provider_failures_since(sb_rt::date_now() - num(step, "since"));
        let newest = ms_since_newest_provider_failure(&health, at);
        results.push(object(vec![
            ("cooling", Some(n(all_providers_cooling_down_ms(&health)))),
            ("failures", Some(n(failures as f64))),
            ("newest", Some(s(sb_js::number::number_to_string(newest)))),
            ("described", Some(s(describe_provider_outage(&health, at)))),
            ("member", Some(b(is_current_chain_member_name(&name)))),
        ]));
    }
    set_live_chain_member_names(&[]);
    arr(results)
}

// ── A model that answers nothing ───────────────────────────────────────────

fn chat_name(found: Option<ChatProviderPreference>) -> Option<Value> {
    Some(or_null(found.map(|p| s(p.provider_name))))
}

fn mode(v: &Value) -> ProviderSelectionMode {
    match opt(v, "mode") {
        Some(_) => ProviderSelectionMode::StradaHardPin,
        None => ProviderSelectionMode::StradaPreferenceBias,
    }
}

fn unresponsive(input: &Value) -> Value {
    at(START);
    let store = Rc::new(ProviderPreferenceStore::new(
        Db::spawn().unwrap(),
        ":memory:",
    ));
    let before = [
        tried(store.get("a").map(chat_name)),
        tried(
            store
                .set("a", "x", None, ProviderSelectionMode::StradaPreferenceBias)
                .map(|()| None),
        ),
        tried(store.delete("a").map(|()| None)),
        tried(store.get_most_recent("").map(chat_name)),
        tried(store.claim_once("m").map(|c| Some(b(c)))),
    ];
    store.initialize().unwrap();
    let models = UnresponsiveModels::new(store.clone(), "global");
    let mark = mark();
    let results: Vec<Value> = list(input, "steps")
        .iter()
        .map(|step| {
            let (provider, model) = (text(step, "provider"), text(step, "model"));
            tried(match text(step, "op").as_str() {
                "set" => store
                    .set("global", &provider, Some(&model), mode(step))
                    .map(|()| None),
                "silent" => models.unresponsive(&provider, &model).map(|()| None),
                "answers" => {
                    models.responsive(&provider, &model);
                    Ok(None)
                }
                _ => store.get("global").map(chat_name),
            })
        })
        .collect();
    store.close();
    let closed = [
        tried(models.unresponsive("z", "z").map(|()| None)),
        tried(models.unresponsive("z", "z").map(|()| None)),
        tried(store.get("a").map(chat_name)),
    ];
    object(vec![
        ("before", Some(arr(before))),
        ("results", Some(arr(results))),
        ("closed", Some(arr(closed))),
        ("logs", Some(since(&mark))),
    ])
}

// ── The provider of a worker turn, and a run's own choice ──────────────────

type Calls = Rc<RefCell<Vec<Value>>>;
type Built = Result<Option<Rc<dyn IAIProvider>>, AppError>;

/// A provider that is only a name.
struct Called(&'static str);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Called {
    fn name(&self) -> String {
        self.0.to_owned()
    }
    fn capabilities(
        &self,
    ) -> sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities {
        Default::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<sb_contracts::agents::providers::provider_core_interface::ToolDefinition>,
        _: Option<sb_contracts::agents::providers::provider_interface::ProviderCallOptions>,
    ) -> Result<sb_contracts::agents::providers::provider_core_interface::ProviderResponse, AppError>
    {
        Err(AppError::new("unused"))
    }
}

fn full_pick(p: &ModelPick) -> Value {
    pick_of(p.clone())
}

fn seat_model(m: &SeatModel) -> Value {
    object(vec![
        ("seat", Some(s(&m.seat))),
        ("model", Some(s(&m.model))),
    ])
}

struct TurnSeats {
    answers: Value,
    calls: Calls,
}

impl TurnSeats {
    fn answer(&self, member: &str, name: &'static str, args: Vec<Value>) -> Option<Built> {
        let how = text(&self.answers, member);
        if how == "none" {
            return None;
        }
        let call = std::iter::once(s(name)).chain(args);
        self.calls.borrow_mut().push(arr(call));
        Some(match how.as_str() {
            "throw" => Err(AppError::new(format!("{name} failed"))),
            "null" => Ok(None),
            _ => Ok(Some(Rc::new(Called(name)))),
        })
    }
}

impl TaskAwareSeats for TurnSeats {
    fn get_provider_by_name(&self, name: &str, model: Option<&str>) -> Option<Built> {
        self.answer(
            "byName",
            "getProviderByName",
            vec![s(name), text_or_null(model)],
        )
    }
    fn get_primary_provider_by_name(&self, name: &str, model: Option<&str>) -> Option<Built> {
        self.answer(
            "primary",
            "getPrimaryProviderByName",
            vec![s(name), text_or_null(model)],
        )
    }
    fn build_resilient_provider_with_order(
        &self,
        order: &[String],
        model: Option<&str>,
    ) -> Option<Built> {
        self.answer(
            "ordered",
            "buildResilientProviderWithOrder",
            vec![words(order), text_or_null(model)],
        )
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Option<Built> {
        self.answer(
            "picked",
            "buildPickedProvider",
            vec![
                full_pick(pick),
                seat_model(baseline),
                or_null(order.map(words)),
            ],
        )
    }
}

struct TurnRouter {
    ranked: Value,
    calls: Calls,
}

impl TaskAwareRouter for TurnRouter {
    fn resolve_ranked(
        &self,
        _: &TaskClassification,
        phase: Option<&str>,
        identity_key: Option<&str>,
    ) -> Result<Vec<String>, AppError> {
        self.calls.borrow_mut().push(arr([
            s("ranked"),
            text_or_null(phase),
            text_or_null(identity_key),
        ]));
        match &self.ranked {
            Value::Array(names) => Ok(names
                .iter()
                .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
                .collect()),
            _ => Err(AppError::new("no rank")),
        }
    }
}

fn pick_from(v: &Value) -> ModelPick {
    ModelPick {
        seat: text(v, "seat"),
        model: text(v, "model"),
        newcomer: flag(v, "newcomer"),
        account_listed_model: flag(v, "accountListedModel"),
        why: text(v, "why"),
        ..ModelPick::default()
    }
}

fn seat_from(v: &Value) -> SeatModel {
    SeatModel {
        seat: text(v, "seat"),
        model: text(v, "model"),
    }
}

/// A chooser that answers one pick and tells what it was asked.
struct OneChoice {
    chosen: Option<ModelPick>,
    breaks: bool,
    calls: Calls,
}

impl ModelChooser for OneChoice {
    fn choose(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        self.calls.borrow_mut().push(arr([
            s("choose"),
            s(r.kind.as_str()),
            s(match r.role {
                ChoiceRole::Worker => "worker",
                ChoiceRole::Unmeasured => "unmeasured",
            }),
            s(&r.baseline.seat),
            s(&r.baseline.model),
            or_null(r.tier.map(|_| s("cheap"))),
            or_null(r.vision.map(b)),
        ]));
        if self.breaks {
            return Err(AppError::new("no choice"));
        }
        Ok(self.chosen.clone())
    }
    fn trial(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        self.calls
            .borrow_mut()
            .push(arr([s("trial"), s(r.kind.as_str())]));
        Ok(None)
    }
    fn standing(
        &self,
        _: WorkloadType,
        _: ChoiceRole,
        _: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "unproven".to_owned(),
            n: 0.0,
            price: None,
        })
    }
    fn stands(&self, _: Option<&ModelPick>, _: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

fn turn(input: &Value) -> Value {
    let calls = Calls::default();
    let seats = TurnSeats {
        answers: input.get("answers").unwrap().clone(),
        calls: calls.clone(),
    };
    let router = TurnRouter {
        ranked: input.get("ranked").unwrap().clone(),
        calls: calls.clone(),
    };
    let router = flag(input, "router").then_some(&router as &dyn TaskAwareRouter);
    let task = opt(input, "task").map(task_of);
    let options = opt(input, "options").map(|o| TaskAwareOptions {
        model_id: opt_text(o, "modelId"),
        identity_key: opt_text(o, "identityKey"),
        pinned: opt(o, "pinned").and_then(Value::as_bool),
        substitution: opt(o, "substitution").map(|sub| Substitution {
            pick: pick_from(sub.get("pick").unwrap()),
            baseline: seat_from(sub.get("baseline").unwrap()),
            assigned: flag(sub, "assigned"),
        }),
    });
    let chooser = OneChoice {
        chosen: None,
        breaks: false,
        calls: Calls::default(),
    };
    let uninstall = install_model_selector(Rc::new(ModelSelector::new(
        Rc::new(chooser),
        Box::new(|_| Ok(())),
        Rc::new(sb_rt::date_now),
    )));
    let run = SelectionRun {
        chat_id: "chat".to_owned(),
        conversation_id: None,
        task_run_id: None,
        delegated: None,
    };
    let result = with_selection_conversation(run, || {
        if let Some(failed) = opt(input, "failed") {
            note_member_failed(&at_of(failed, 0), &at_of(failed, 1));
        }
        task_aware_provider(
            &seats,
            router,
            &text(input, "primary"),
            task.as_ref(),
            opt_text(input, "phase").as_deref(),
            options.as_ref(),
        )
    });
    uninstall();
    let calls = calls.borrow().clone();
    object(vec![
        (
            "result",
            Some(tried(result.map(|p| p.map(|p| s(p.name()))))),
        ),
        ("calls", Some(arr(calls))),
    ])
}

struct RunManager {
    how: String,
    active: Option<ActiveInfo>,
    chooses: Option<bool>,
    calls: Calls,
}

impl PickedProviders for RunManager {
    fn chooses_models(&self) -> Option<bool> {
        self.chooses
    }
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.calls.borrow_mut().push(arr([s("active"), s(key)]));
        Ok(self.active.clone())
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.calls.borrow_mut().push(arr([s("available")]));
        Ok(vec![AvailableProvider {
            name: "openai".to_owned(),
            default_model: Some("own".to_owned()),
        }])
    }
    fn can_build_picked(&self) -> bool {
        self.how != "none"
    }
    fn build_picked_provider(
        &self,
        p: &ModelPick,
        base: &SeatModel,
        order: Option<&[String]>,
    ) -> Built {
        self.calls.borrow_mut().push(arr([
            s("build"),
            s(&p.seat),
            s(&p.model),
            s(&base.seat),
            s(&base.model),
            or_null(order.map(words)),
        ]));
        match self.how.as_str() {
            "throw" => Err(AppError::new("no build")),
            "p" => Ok(Some(Rc::new(Called("p")))),
            _ => Ok(None),
        }
    }
}

fn substitution_of(sub: Substitution, shown: bool) -> Value {
    object(vec![
        ("pick", Some(full_pick(&sub.pick))),
        ("baseline", Some(seat_model(&sub.baseline))),
        ("assigned", (shown && sub.assigned).then(|| b(true))),
    ])
}

fn run(input: &Value) -> Value {
    at(START);
    let calls = Calls::default();
    let chooser = OneChoice {
        chosen: opt(input, "chosen").map(pick_from),
        breaks: flag(input, "breaks"),
        calls: calls.clone(),
    };
    let decisions = Calls::default();
    let kept = decisions.clone();
    let uninstall = flag(input, "installed").then(|| {
        install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(chooser),
            Box::new(move |d| {
                kept.borrow_mut().push(object(vec![
                    ("provider", Some(s(d.provider))),
                    ("model", d.model.map(s)),
                    ("reason", Some(s(d.reason))),
                    (
                        "task",
                        Some(object(vec![
                            ("type", Some(s(d.task.r#type.as_str()))),
                            ("complexity", Some(s(d.task.complexity.as_str()))),
                            ("criticality", Some(s(d.task.criticality.as_str()))),
                        ])),
                    ),
                    ("timestamp", Some(n(d.timestamp))),
                    ("identityKey", d.identity_key.map(s)),
                    ("shared", d.shared.map(b)),
                ]));
                Ok(())
            }),
            Rc::new(sb_rt::date_now),
        )))
    });
    let roster = roster();
    let v = Rc::new(ModelVerdicts::new(
        roster.clone(),
        Box::new(|_| true),
        Rc::new(sb_rt::date_now),
    ));
    let off = install_model_verdicts(v.clone());
    let manager = RunManager {
        how: text(input, "how"),
        active: opt(input, "active").map(|a| ActiveInfo {
            provider_name: opt_text(a, "providerName"),
            model: opt_text(a, "model"),
            selection_mode: opt_text(a, "selectionMode"),
        }),
        chooses: opt(input, "choosesModels").and_then(Value::as_bool),
        calls: calls.clone(),
    };
    let r = input.get("request").unwrap();
    let request = SubstitutionRequest {
        role: opt_text(r, "role").map(|role| match role.as_str() {
            "worker" => ChoiceRole::Worker,
            _ => ChoiceRole::Unmeasured,
        }),
        model: opt_text(r, "model"),
        identity_key: opt_text(r, "identityKey"),
        tier: opt(r, "tier").map(|_| Tier::Cheap),
        vision: opt(r, "vision").and_then(Value::as_bool),
        trial: opt(r, "trial").and_then(Value::as_bool),
        ..SubstitutionRequest::new(kind_named(&text(r, "kind")), text(r, "seat"))
    };
    let mark = mark();
    let results: Vec<Value> = (0..6)
        .map(|_| {
            tried(
                choose_for_run(&manager, "run-1", &request)
                    .map(|sub| sub.map(|sub| substitution_of(sub, true))),
            )
        })
        .collect();
    v.note_outcome(&outcome_of(
        &json::parse(
            r#"{"provider":"openai","model":"m","role":"executor","phase":"executing","source":"tool-turn-affinity","task":{"type":"conversational"},"taskRunId":"run-1","status":"approved"}"#,
        )
        .unwrap(),
    ))
    .unwrap();
    let assigned = or_null(assignment_of("run-1").map(|sub| substitution_of(sub, true)));
    off();
    if let Some(uninstall) = uninstall {
        uninstall();
    }
    let kind = roster.verdicts(0.0, None).unwrap()[0].kind.clone();
    let (calls, decisions) = (calls.borrow().clone(), decisions.borrow().clone());
    object(vec![
        ("results", Some(arr(results))),
        ("assigned", Some(assigned)),
        ("kind", Some(s(kind))),
        ("calls", Some(arr(calls))),
        ("decisions", Some(arr(decisions))),
        ("logs", Some(since(&mark))),
    ])
}

// ── More of the chooser ────────────────────────────────────────────────────

fn choice(input: &Value) -> Value {
    at(START);
    let seats: Rc<dyn ProbeSeats> = Rc::new(Seats(seats_of(input)));
    let price = price_of(input);
    let store = roster();
    for row in list(input, "rows") {
        let (seat, model) = (text(row, "seat"), text(row, "model"));
        store.start_attempt(&seat, &model, START).unwrap();
        let verdict = match text(row, "state").as_str() {
            "passed" => ProbeVerdict::Passed {
                response_format: None,
            },
            "rejected" => ProbeVerdict::Rejected {
                failed_check: ProbeCheck::Tool,
                reason: "r".into(),
                response_format: None,
            },
            _ => continue,
        };
        store.record(&seat, &model, &verdict, START).unwrap();
    }
    for entry in list(input, "synced") {
        let ids: Vec<String> = entry
            .as_array()
            .and_then(|e| e.get(1)?.as_array())
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
            .collect();
        store.sync(&at_of(entry, 0), &ids, START + 1.0).unwrap();
    }
    for entry in list(input, "benched") {
        store
            .bench(&at_of(entry, 0), &at_of(entry, 1), DAY_MS, "why", START)
            .unwrap();
    }
    let lists = served_lists(input);
    let records: Vec<ModelRecord> = list(input, "records").iter().map(model_record).collect();
    let weights = input.get("weights").unwrap();
    let (capability, cost) = (num(weights, "capabilityWeight"), num(weights, "costWeight"));
    let chooser = RosterChooser::new(ChooserDeps {
        limits: Rc::new(OwnerLimits::new(OwnerLimitsDeps {
            settings: settings(input.get("settings").unwrap()),
            seats: seats.clone(),
            configured_specs: strings(input, "specs"),
            price: price.clone(),
        })),
        seats,
        served: Box::new(move |seat| lists.get(seat).cloned().unwrap_or_default()),
        roster: store,
        records: Box::new(move || Ok(records.clone())),
        price,
        facts: Box::new(|_, _| None),
        available: Box::new(|_| true),
        weights: Box::new(move || RoutingWeights {
            cost_weight: cost,
            capability_weight: capability,
            speed_weight: 0.0,
            diversity_weight: 0.0,
        }),
        now: Box::new(|| START + 2.0),
    });
    let mark = mark();
    let answers: Vec<Value> = list(input, "asks")
        .iter()
        .map(|ask| {
            let baseline = seat_from(ask.get("baseline").unwrap());
            let request = ChoiceRequest {
                kind: kind_named(&text(ask, "kind")),
                role: match text(ask, "role").as_str() {
                    "worker" => ChoiceRole::Worker,
                    _ => ChoiceRole::Unmeasured,
                },
                baseline: baseline.clone(),
                failed: Some(Default::default()),
                allows: None,
                tier: opt_text(ask, "tier").map(|t| match t.as_str() {
                    "local" => Tier::Local,
                    "cheap" => Tier::Cheap,
                    "premium" => Tier::Premium,
                    _ => Tier::Standard,
                }),
                vision: None,
            };
            match text(ask, "op").as_str() {
                "choose" => or_null(chooser.choose(&request).unwrap().map(pick_of)),
                "trial" => or_null(chooser.trial(&request).unwrap().map(pick_of)),
                "stands" => {
                    let chosen = chooser.choose(&request).unwrap();
                    b(chooser.stands(chosen.as_ref(), &baseline).unwrap())
                }
                "nothing" => b(chooser.stands(None, &baseline).unwrap()),
                _ => {
                    let standing = chooser
                        .standing(request.kind, request.role, &baseline)
                        .unwrap();
                    object(vec![
                        ("label", Some(s(standing.label))),
                        ("n", Some(n(standing.n))),
                        (
                            "price",
                            Some(standing.price.map_or_else(|| s("unknown"), n)),
                        ),
                    ])
                }
            }
        })
        .collect();
    object(vec![
        ("answers", Some(arr(answers))),
        ("logs", Some(since(&mark))),
    ])
}

fn empty_view() -> RosterView {
    RosterView {
        mode: ModelSelectionMode::Auto,
        price_ceiling: 1.0,
        ceiling_from: CeilingFrom::ModelPriceCeiling,
        probes_per_day: 1.0,
        probes_last_day: 0.0,
        pins: Vec::new(),
        seats: Vec::new(),
        candidates: Vec::new(),
        records: None,
    }
}

fn records(input: &Value) -> Value {
    let view = RosterView {
        candidates: list(input, "candidates")
            .iter()
            .map(|c| RosterCandidate {
                seat: text(c, "seat"),
                model: text(c, "model"),
                state: "passed".to_owned(),
                price: Some(1.0),
                ..RosterCandidate::default()
            })
            .collect(),
        ..empty_view()
    };
    let records = list(input, "records").iter().map(model_record).collect();
    arr(with_records(view, records).candidates.iter().map(|c| {
        arr([
            s(&c.seat),
            s(&c.model),
            or_null(c.kinds.as_deref().map(kinds_of)),
            or_null(c.pooled.as_ref().map(record_members)),
        ])
    }))
}

fn reader() -> Value {
    at(START);
    let store = roster();
    let v = ModelVerdicts::new(store.clone(), Box::new(|_| true), Rc::new(sb_rt::date_now));
    let view = empty_view();
    let read =
        || tried(read_roster_view().map(|seen| seen.map(|v| n(v.records.unwrap().len() as f64))));
    let mut results = vec![read()];
    let first = view.clone();
    let old = install_roster_view(Rc::new(move || Ok(first.clone())));
    let uninstall = install_roster_view(Rc::new(move || {
        Ok(with_records(view.clone(), v.records()?))
    }));
    old();
    results.push(read());
    store.close();
    results.push(read());
    uninstall();
    results.push(read());
    arr(results)
}

fn artifacts(input: &Value) -> Value {
    let artifacts: Vec<RuntimeArtifact> = list(input, "list")
        .iter()
        .map(|a| {
            let stats = a.get("stats").unwrap();
            RuntimeArtifact {
                id: String::new(),
                kind: RuntimeArtifactKind::from(text(a, "kind").as_str()),
                state: RuntimeArtifactState::from(text(a, "state").as_str()),
                name: JsString::default(),
                description: js(a, "description").unwrap(),
                guidance: JsString::default(),
                task_types: Vec::new(),
                task_patterns: Vec::new(),
                project_world_fingerprint: opt_text(a, "projectWorldFingerprint"),
                required_tool_names: Vec::new(),
                required_capabilities: Vec::new(),
                source_instinct_ids: Vec::new(),
                source_trajectory_ids: Vec::new(),
                stats: RuntimeArtifactStats {
                    shadow_sample_count: num(stats, "shadowSampleCount"),
                    exposure_count: None,
                    exposed_clean_count: None,
                    active_use_count: num(stats, "activeUseCount"),
                    clean_count: num(stats, "cleanCount"),
                    retry_count: num(stats, "retryCount"),
                    failure_count: num(stats, "failureCount"),
                    blocker_count: num(stats, "blockerCount"),
                    harmful_count: 0.0,
                    last_verdict: None,
                    last_evaluated_at: None,
                    last_failure_fingerprint: None,
                    recent_evaluations: Vec::new(),
                    regression_fingerprints: Default::default(),
                    read_from: Default::default(),
                },
                shadow_activated_at: None,
                promoted_at: None,
                rejected_at: None,
                retired_at: None,
                last_state_reason: js(a, "lastStateReason"),
                owner_scope: None,
                owner_user_id: None,
                source_evidence_at_close: None,
                created_at: 1.0,
                updated_at: 1.0,
            }
        })
        .collect();
    let out = routing_info_text(&RoutingInfo {
        identity_key: "u1",
        seats: None,
        decisions: &[],
        execution_traces: &[],
        phase_outcomes: &[],
        phase_scores: &[],
        artifacts: &artifacts,
        roster: None,
    })
    .unwrap();
    or_null(out.as_ref().map(j))
}

// ── The second opinion ─────────────────────────────────────────────────────

/// A machine that is only asked about itself.
struct Machine {
    platform: &'static str,
    env: Vec<(String, String)>,
}

impl Host for Machine {
    fn platform(&self) -> String {
        self.platform.to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn exec_path(&self) -> String {
        "node.exe".to_owned()
    }
    fn exists(&self, _: &str) -> bool {
        true
    }
    fn now(&self) -> f64 {
        0.0
    }
    fn spawn(&self, _: SpawnSpec, _: Listener) -> Result<Rc<dyn Child>, ProcError> {
        panic!("no process is started here")
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

async fn review(input: &Value) -> Value {
    at(START);
    let temp = sb_replay::TempDir::new().unwrap();
    let env = input.get("env").unwrap();
    // Windows asks `TEMP` for the temporary folder; `TMPDIR` answers elsewhere.
    let env = ["TMPDIR", "TEMP"]
        .into_iter()
        .map(|name| (name.to_owned(), temp.path()))
        .chain(
            ["STRADA_CODEX_MODEL", "STRADA_CODEX_EFFORT"]
                .into_iter()
                .filter_map(|k| Some((k.to_owned(), opt_text(env, k)?))),
        )
        .collect();
    let o = input.get("options").unwrap();
    let options = CodexRunOptions {
        project_root: text(o, "projectRoot"),
        prompt: js(o, "prompt").unwrap(),
        timeout_ms: opt_num(o, "timeoutMs"),
        model: opt_text(o, "model"),
        effort: opt_text(o, "effort"),
    };
    let ran = input.get("run").unwrap().clone();
    type Seen = Rc<RefCell<Option<(Value, Value, PathBuf)>>>;
    let seen = Seen::default();
    let keep = seen.clone();
    let spawn: CodexSpawn = Rc::new(move |args, given| {
        let at = args
            .iter()
            .position(|a| a.to_string_lossy() == "-o")
            .unwrap()
            + 1;
        let scratch = PathBuf::from(args[at].to_string_lossy());
        let shown = arr(args
            .iter()
            .enumerate()
            .map(|(i, a)| if i == at { s("<scratch>") } else { j(a) }));
        if let Some(message) = opt_text(&ran, "message") {
            std::fs::write(&scratch, message).unwrap();
        }
        let given = object(vec![
            ("cwd", Some(s(given.cwd))),
            ("timeoutMs", Some(n(given.timeout_ms))),
        ]);
        *keep.borrow_mut() = Some((shown, given, scratch));
        sb_rt::pass_virtual_time(num(&ran, "ms") as u64);
        let task = Task::pending();
        task.settle(if flag(&ran, "refuses") {
            Err(AppError::new("spawn EPERM"))
        } else {
            Ok(CodexRun {
                code: opt_num(&ran, "code").map(|c| c as i32),
                stdout: text(&ran, "stdout"),
                stderr: text(&ran, "stderr"),
                timed_out: flag(&ran, "timedOut"),
            })
        });
        task
    });
    let host = Rc::new(Machine {
        platform: "linux",
        env,
    });
    let opinion = run_codex_second_opinion(options, spawn, host).await;
    let (args, given, scratch) = seen.take().unwrap();
    object(vec![
        (
            "opinion",
            Some(object(vec![
                ("ok", Some(b(opinion.ok))),
                ("model", Some(s(opinion.model))),
                ("text", Some(j(&opinion.text))),
                ("ms", Some(n(opinion.ms))),
                ("error", opinion.error.as_ref().map(j)),
            ])),
        ),
        ("args", Some(args)),
        ("given", Some(given)),
        ("left", Some(b(scratch.parent().unwrap().exists()))),
    ])
}

async fn process(input: &Value, dir: &Path) -> Value {
    let dir = dir.join("run");
    if !dir.exists() {
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("plain"), "text").unwrap();
    }
    let dir = dir.to_str().unwrap().to_owned();
    let into = |key: &str| text(input, key).replace("<dir>", &dir);
    let spawn = make_codex_spawn(
        Some(&into("command")),
        Rc::new(SystemHost::default()),
        Rc::new(SystemSpawnSync),
    );
    let options = CodexSpawnOptions {
        cwd: into("cwd"),
        timeout_ms: num(input, "timeoutMs"),
    };
    let shown = |text: String| Some(s(text.replace(&dir, "<dir>")));
    match spawn(js_strings(input, "args"), options).await {
        Ok(run) => object(vec![(
            "run",
            Some(object(vec![
                ("code", Some(or_null(run.code.map(|c| n(f64::from(c)))))),
                ("stdout", shown(run.stdout)),
                ("stderr", shown(run.stderr)),
                ("timedOut", Some(b(run.timed_out))),
            ])),
        )]),
        Err(error) => object(vec![("refused", shown(error.message))]),
    }
}

/// `where` knows the npm shim and no executable.
struct Where;

impl SpawnSync for Where {
    fn spawn_sync(&self, _: &str, args: &[&str], _: SyncOptions) -> Result<SyncResult, AppError> {
        Ok(SyncResult {
            status: Some(if args == ["codex.cmd"] { 0 } else { 1 }),
            stdout: Some("C:\\npm\\codex.cmd\r\n".to_owned()),
            ..SyncResult::default()
        })
    }
}

async fn shim(input: &Value) -> Value {
    let host = Rc::new(Machine {
        platform: "win32",
        env: Vec::new(),
    });
    let options = CodexSpawnOptions {
        cwd: "C:\\p".to_owned(),
        timeout_ms: 5000.0,
    };
    let ran = make_codex_spawn(None, host, Rc::new(Where))(js_strings(input, "args"), options);
    s(ran.await.unwrap_err().message)
}

// ── Managers whose chains are used ─────────────────────────────────────────

struct Net {
    replies: RefCell<Value>,
    sent: RefCell<Vec<Value>>,
}

struct Once(RefCell<Option<Vec<u8>>>);

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        settled(Ok(self.0.borrow_mut().take()))
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.borrow_mut().take();
        settled(Ok(()))
    }
}

impl Fetch for Net {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(sb_security::security::browser_security::FetchBody::Text(body)) => {
                json::parse(body).ok()
            }
            _ => None,
        };
        let host = url.split_once("://").unwrap().1.to_owned();
        let model = body.as_ref().and_then(|b| opt_text(b, "model"));
        self.sent
            .borrow_mut()
            .push(arr([s(&host), text_or_null(model.as_deref())]));
        let how = opt_text(&self.replies.borrow(), model.as_deref().unwrap_or(&host));
        let how = how.as_deref();
        let local = host.contains("/api/");
        let answer = |status: f64, body: String| {
            let stream = Rc::new(Once(RefCell::new(Some(body.into_bytes()))));
            settled(Ok(Response::new(
                status,
                Headers::new(),
                Some(stream as Rc<dyn BodyStream>),
            )))
        };
        match how {
            Some("silent") => {
                let task: Task<Result<Response, Thrown>> = Task::pending();
                if let Some(signal) = init.signal {
                    let late = task.clone();
                    signal.add_listener(move |reason| {
                        late.settle(Err(Thrown::from_reason(reason)));
                        Ok(())
                    });
                }
                task
            }
            Some(status) => answer(
                status.parse().unwrap(),
                format!(r#"{{"error":{{"message":"no {status}"}}}}"#),
            ),
            None => answer(
                200.0,
                match model {
                    Some(model) if local => format!(
                        r#"{{"message":{{"role":"assistant","content":"local {model}"}},"done":true,"prompt_eval_count":1,"eval_count":1}}"#
                    ),
                    None if local => r#"{"models":[{"name":"l-2"},{"name":"l-1"}]}"#.to_owned(),
                    Some(model) => format!(
                        r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"from {model}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}}}"#
                    ),
                    None => r#"{"data":[{"id":"z-1"},{"id":"a-1"}]}"#.to_owned(),
                },
            ),
        }
    }
}

fn text_pairs(v: &Value) -> Vec<(String, String)> {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy(),
                v.as_str().map(JsString::to_string_lossy).unwrap(),
            )
        })
        .collect()
}

async fn used(input: &Value, dir: &Path, index: usize) -> Value {
    at(num(input, "start"));
    let key = ["sk", "replay000000000000000000"].join("-");
    let net = Rc::new(Net {
        replies: RefCell::new(Value::Null),
        sent: RefCell::default(),
    });
    let place = dir
        .join(format!("used-{index}"))
        .to_str()
        .unwrap()
        .to_owned();
    let built = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: Rc::new(NoProvider),
            credentials: strings(input, "keyed")
                .into_iter()
                .map(|name| {
                    (
                        name,
                        ProviderCredential {
                            api_key: Some(key.clone()),
                            ..ProviderCredential::default()
                        },
                    )
                })
                .collect(),
            model_overrides: input.get("overrides").map(text_pairs),
            preferences_db_path: Some(place.clone()),
            default_provider_order: strings(input, "chain"),
            ollama_base_url: opt_text(input, "ollamaUrl"),
            base_url_overrides: opt(input, "baseUrls").map(text_pairs),
            provider_response_timeout_ms: opt_num(input, "timeoutMs"),
            chain_is_exhaustive: flag(input, "strict"),
        },
        ProviderManagerDeps {
            db: Db::spawn().unwrap(),
            providers: ProviderDeps {
                http: net.clone(),
                env: Default::default(),
                ..ProviderDeps::default()
            },
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        },
    )
    .unwrap();
    built.set_ollama_verified(flag(input, "ollama"));
    let global = ProviderPreferenceStore::new(
        Db::spawn().unwrap(),
        format!("{place}/provider-preferences.db"),
    );
    global.initialize().unwrap();

    let mark = mark();
    let held: RefCell<Option<Rc<dyn IAIProvider>>> = RefCell::default();
    let closed = Cell::new(false);
    let mut results = Vec::new();
    for step in list(input, "steps") {
        if flag(step, "close") {
            built.shutdown();
            closed.set(true);
        }
        net.sent.borrow_mut().clear();
        *net.replies.borrow_mut() = step.get("replies").unwrap().clone();
        let from = sb_rt::date_now();
        let (chat, name) = (text(step, "chat"), text(step, "name"));
        let model = opt_text(step, "model");
        let order = strings(step, "order");
        let ask = async |made: Built| match made {
            Err(error) => object(vec![("err", Some(s(error.message)))]),
            Ok(made) => {
                if made.is_some() {
                    *held.borrow_mut() = made;
                }
                let provider = held.borrow().clone();
                let Some(provider) = provider else {
                    return object(vec![("none", Some(b(true)))]);
                };
                let hi = ConversationMessage::User(UserMessage {
                    content: UserContent::Text("hi".into()),
                });
                match provider.chat(&"s".into(), vec![hi], Vec::new(), None).await {
                    Ok(response) => object(vec![("ok", Some(j(&response.text)))]),
                    Err(error) => object(vec![("err", Some(s(error.message)))]),
                }
            }
        };
        let result = match text(step, "op").as_str() {
            "set" => tried(
                built
                    .set_preference(&chat, &name, model.as_deref(), None)
                    .map(|()| None),
            ),
            "chat" => ask(built.get_provider(&chat).map(Some)).await,
            "byName" => ask(Ok(built.get_provider_by_name(&name, model.as_deref()))).await,
            "ordered" => {
                ask(Ok(built.build_resilient_provider_with_order(
                    &order,
                    model.as_deref(),
                )))
                .await
            }
            "picked" => {
                let pick = ModelPick {
                    seat: name,
                    model: model.unwrap_or_else(|| "m1".to_owned()),
                    newcomer: true,
                    why: "w".to_owned(),
                    ..ModelPick::default()
                };
                let baseline = SeatModel {
                    seat: order.first().cloned().unwrap_or_else(|| "groq".to_owned()),
                    model: "base".to_owned(),
                };
                let order = (order.len() > 1).then_some(order.as_slice());
                ask(Ok(built.build_picked_provider(&pick, &baseline, order))).await
            }
            "again" => ask(Ok(None)).await,
            "models" => {
                let found = built.list_available_with_models().await.unwrap();
                arr(found.iter().map(|p| {
                    arr([
                        s(&p.entry.name),
                        s(&p.entry.default_model),
                        words(&p.models),
                    ])
                }))
            }
            "refresh" => {
                assert!(built.refresh_model_catalog().await.unwrap().is_none());
                Value::Null
            }
            _ => {
                sb_rt::pass_virtual_time(num(step, "wait") as u64);
                Value::Null
            }
        };
        let global = if closed.get() {
            Err(AppError::new("The database connection is not open"))
        } else {
            global
                .get("__strada_global_default__")
                .map(|p| p.and_then(|p| p.model).map(s))
        };
        let sent = net.sent.borrow().clone();
        results.push(object(vec![
            ("result", Some(result)),
            ("sent", Some(arr(sent))),
            ("took", Some(n(sb_rt::date_now() - from))),
            ("global", Some(tried(global))),
        ]));
    }
    built.shutdown();
    global.close();
    object(vec![
        ("results", Some(arr(results))),
        ("logs", Some(since(&mark))),
    ])
}

/// The manager's default: it answers nobody.
struct NoProvider;

#[async_trait::async_trait(?Send)]
impl IAIProvider for NoProvider {
    fn name(&self) -> String {
        "chain(default)".to_owned()
    }
    fn capabilities(
        &self,
    ) -> sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities {
        Default::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<sb_contracts::agents::providers::provider_core_interface::ToolDefinition>,
        _: Option<sb_contracts::agents::providers::provider_interface::ProviderCallOptions>,
    ) -> Result<sb_contracts::agents::providers::provider_core_interface::ProviderResponse, AppError>
    {
        Err(AppError::new("no provider"))
    }
}

pub fn run_checker(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/W3-PRV4")
        .join(name);
    logger();
    std::thread::spawn(move || {
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut cases = sb_replay::load(&path).unwrap();
        // Most `process` cases run a `bash` script (signals, traps), and two word what Unix
        // says of a file that is no program or no directory. Those that start nothing stay.
        #[cfg(windows)]
        cases.retain(|case| {
            case.op != "process"
                || case.name == "process: not there"
                || case.name == "process: no such directory"
                || case.name.starts_with("process: a zero ")
        });
        assert!(!cases.is_empty());
        let temp = sb_replay::TempDir::new().unwrap();
        let dir = PathBuf::from(temp.path());
        let mut index = 0;
        let report = replay(&cases, |case| {
            index += 1;
            let (input, op, dir) = (case.input.clone(), case.op.clone(), dir.clone());
            let answer = sb_rt::run(async move {
                if op == "process" {
                    return process(&input, &dir).await;
                }
                sb_rt::use_virtual_time();
                match op.as_str() {
                    "verdicts" => verdicts(&input),
                    "remembered" => remembered(&input),
                    "outage" => outage(&input),
                    "unresponsive" => unresponsive(&input),
                    "turn" => turn(&input),
                    "run" => run(&input),
                    "choice" => choice(&input),
                    "records" => records(&input),
                    "reader" => reader(),
                    "artifacts" => artifacts(&input),
                    "review" => review(&input).await,
                    "shim" => shim(&input).await,
                    "used" => used(&input, &dir, index).await,
                    other => panic!("unknown op {other}"),
                }
            })
            .unwrap();
            Outcome::Ok(answer)
        });
        assert!(report.failed == 0, "{report}");
    })
    .join()
    .unwrap();
}
