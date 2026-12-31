//! One recorded case, run on the port.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::future::ready;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance_author::*;
use sb_acceptance::campaign::acceptance_checkout::{
    StoredAcceptance, restore_committed_acceptance,
};
use sb_acceptance::campaign::acceptance_files::{AcceptanceMaterializeMode, AcceptanceSyncResult};
use sb_acceptance::campaign::acceptance_gate::*;
use sb_acceptance::campaign::playmode_run::PlaymodeRunEvidence;
use sb_acceptance::campaign::scope_types::*;
use sb_acceptance::campaign::scope_verdict::ExpectedAcceptanceTest;
use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, ServedUsage, install_provider_usage_ledger,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::*;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::logger::get_log_ring_buffer;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, ModelSelector, PickedProviders, install_model_selector,
};
use sb_replay::{Case, Outcome, TempDir};
use sb_rt::{detach, start, yield_now};
use sb_workspace::agents::multi::lease_code_index::{
    PublishedCodeIndex, register_checkout_code_index,
};

use super::slashed;
use super::values::*;

/// The microtasks that pass while a call runs, and the calls made in them.
#[derive(Clone, Default)]
struct Journal {
    at: Rc<Cell<u32>>,
    running: Rc<Cell<bool>>,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl Journal {
    fn start_clock(&self) {
        self.running.set(true);
        let (at, running) = (self.at.clone(), self.running.clone());
        detach("clock", async move {
            while at.get() < 10_000 {
                yield_now().await;
                if !running.get() {
                    break;
                }
                at.set(at.get() + 1);
            }
            Ok(())
        });
    }

    fn note(&self, what: impl IntoIterator<Item = Value>) {
        let mut call = vec![n(f64::from(self.at.get()))];
        call.extend(what);
        self.calls.borrow_mut().push(Value::Array(call));
    }

    fn plain(&self, what: impl IntoIterator<Item = Value>) {
        self.calls.borrow_mut().push(arr(what));
    }

    fn calls(&self) -> Value {
        arr(self.calls.borrow().clone())
    }
}

/// Marks the ring, so what is logged from here can be read back.
struct LogMark(String);

impl LogMark {
    fn new() -> Self {
        thread_local! { static NEXT: Cell<u64> = const { Cell::new(0) }; }
        let mark = format!("mark {:?} {}", std::thread::current().id(), NEXT.get());
        NEXT.set(NEXT.get() + 1);
        let _ = sb_log::get_logger_safe().debug(mark.as_str(), None);
        Self(mark)
    }

    fn since(&self) -> Value {
        let entries = get_log_ring_buffer();
        let from = entries
            .iter()
            .rposition(|e| e.message == *self.0.as_str())
            .unwrap();
        arr(entries[from + 1..].iter().map(|e| {
            arr([
                s(e.level.name()),
                s(e.message.clone()),
                e.meta.clone().map_or(Value::Null, Value::Object),
            ])
        }))
    }
}

/// Every string of `value` with `roots` written `<root>`.
fn mask(value: &Value, roots: &[String]) -> Value {
    let one = |text: &JsString| {
        let mut out = text.to_string_lossy();
        if !roots.iter().any(|r| out.contains(r.as_str())) {
            return text.clone();
        }
        for root in roots {
            out = out.replace(root.as_str(), "<root>");
        }
        JsString::from(slashed::path(&out).as_str())
    };
    match value {
        Value::String(text) => Value::String(one(text)),
        Value::Array(items) => arr(items.iter().map(|v| mask(v, roots))),
        Value::Object(object) => {
            let mut out = Object::new();
            for (key, item) in object.iter() {
                out.insert(key.clone(), mask(item, roots));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// The spellings of a temp folder, the resolved one first.
fn roots(dir: &TempDir) -> Vec<String> {
    let given = dir.path();
    let real = sb_log::node_fs::canonicalize(&given)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let mut out = vec![real, given];
    out.sort_by_key(|r| std::cmp::Reverse(r.chars().count()));
    out
}

fn put(root: &str, rel: &str, text: &[u8]) {
    let path = Path::new(root).join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn put_pairs(root: &str, files: &[Value]) {
    for file in files {
        let file = file.as_array().unwrap();
        let text = |i: usize| file[i].as_str().unwrap().to_string_lossy();
        put(root, &text(0), text(1).as_bytes());
    }
}

// ---- providers ----------------------------------------------------------------------------------

/// Answers a chat call: provider, model, system, user, streamed, max tokens.
type Reply = Rc<
    dyn Fn(
        &str,
        &str,
        &JsString,
        JsString,
        bool,
        Option<f64>,
    ) -> Result<ProviderResponse, AppError>,
>;

struct Fake {
    name: String,
    model: String,
    streams: bool,
    reply: Reply,
}

impl Fake {
    fn answer(
        &self,
        system: &JsString,
        messages: &[ConversationMessage],
        streamed: bool,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let user = match messages.last() {
            Some(ConversationMessage::User(m)) => match &m.content {
                UserContent::Text(text) => text.clone(),
                UserContent::Blocks(_) => panic!("a text message"),
            },
            _ => panic!("a user message"),
        };
        let max = options.and_then(|o| o.max_tokens);
        (self.reply)(&self.name, &self.model, system, user, streamed, max)
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Fake {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 8192.0,
            streaming: self.streams,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer(system_prompt, &messages, false, options)
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        if self.streams { Some(self) } else { None }
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Fake {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.answer(system_prompt, &messages, true, options)
    }
}

struct Manager {
    spec: Value,
    journal: Journal,
    /// The pick cases record no microtask.
    timed: bool,
    reply: Reply,
}

impl Manager {
    fn note(&self, what: impl IntoIterator<Item = Value>) {
        if self.timed {
            self.journal.note(what);
        } else {
            self.journal.plain(what);
        }
    }

    fn make(&self, name: &str, model: &str) -> Rc<dyn IAIProvider> {
        Rc::new(Fake {
            name: name.to_owned(),
            model: model.to_owned(),
            streams: flag(&self.spec, "streamingProvider").unwrap(),
            reply: self.reply.clone(),
        })
    }

    fn unbuildable(&self, name: &str) -> bool {
        strings(&self.spec, "unbuildable").iter().any(|u| u == name)
    }

    fn entries(&self, key: &str) -> Vec<AvailableProvider> {
        list(&self.spec, key)
            .iter()
            .map(|e| AvailableProvider {
                name: string(e, "name"),
                default_model: text_of(e, "defaultModel").map(|m| m.to_string_lossy()),
            })
            .collect()
    }
}

impl PickedProviders for Manager {
    fn chooses_models(&self) -> Option<bool> {
        let selector = self.spec.get("selector")?;
        (!flag(selector, "chooses").unwrap()).then_some(false)
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        if self.spec.get("available").is_some() {
            self.note([s("available")]);
        }
        Ok(self.entries("available"))
    }

    fn can_build_picked(&self) -> bool {
        self.spec.get("selector").is_some()
    }

    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.note([
            s("picked"),
            s(pick.seat.as_str()),
            s(pick.model.as_str()),
            s(baseline.seat.as_str()),
            s(baseline.model.as_str()),
            order.map_or(Value::Null, |o| arr(o.iter().map(|x| s(x.as_str())))),
        ]);
        let selector = self.spec.get("selector").unwrap();
        if flag(selector, "throws").unwrap() {
            return Err(AppError::new("cannot build the pick"));
        }
        Ok(flag(selector, "builds")
            .unwrap()
            .then(|| self.make(&pick.seat, &pick.model)))
    }
}

impl WriterProviderSource for Manager {
    fn list_execution_candidates(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.note([s("candidates")]);
        Ok(self.entries("candidates"))
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        self.note([s("chain"), s(name), s(model)]);
        Ok((!self.unbuildable(name)).then(|| self.make(name, model)))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        let primary = string(&self.spec, "primary");
        if primary == "absent" {
            return Ok(None);
        }
        self.note([s("bare"), s(name), s(model)]);
        if primary == "throws" {
            return Err(AppError::new("no bare provider"));
        }
        if primary == "null" || self.unbuildable(name) {
            return Ok(None);
        }
        Ok(Some(self.make(name, model)))
    }

    fn allows_provider(&self, name: &str) -> Result<bool, AppError> {
        if self.spec.get("disallowed").is_none() {
            return Ok(true);
        }
        self.note([s("allows"), s(name)]);
        Ok(!strings(&self.spec, "disallowed").iter().any(|d| d == name))
    }
}

struct Chooser {
    seat: String,
    model: String,
    journal: Journal,
    timed: bool,
}

impl ModelChooser for Chooser {
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        let chosen = SeatModel {
            seat: self.seat.clone(),
            model: self.model.clone(),
        };
        let allowed = request.allows.as_ref().is_none_or(|allows| allows(&chosen));
        let what = [
            s("choose"),
            s(match request.kind {
                WorkloadType::Review => "review",
                _ => "other",
            }),
            s(match request.role {
                ChoiceRole::Unmeasured => "unmeasured",
                ChoiceRole::Worker => "worker",
            }),
            s(request.baseline.seat.as_str()),
            s(request.baseline.model.as_str()),
            Value::Bool(allowed),
        ];
        if self.timed {
            self.journal.note(what);
        } else {
            self.journal.plain(what);
        }
        Ok(allowed.then(|| ModelPick {
            seat: chosen.seat,
            model: chosen.model,
            account_listed_model: true,
            why: "record".to_owned(),
            ..ModelPick::default()
        }))
    }

    fn trial(&self, _request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(None)
    }

    fn standing(
        &self,
        _kind: WorkloadType,
        _role: ChoiceRole,
        _model: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: String::new(),
            n: 0.0,
            price: None,
        })
    }

    fn stands(&self, _pick: Option<&ModelPick>, _baseline: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

/// The spend ledger: what each reply was billed as goes into the calls.
struct Ledger(Journal);

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let ProviderCallBilling::Ownerless(owner) = billing else {
            panic!("the writer's calls belong to no run");
        };
        let usage = obj([
            ("inputTokens", Some(n(served.usage.input_tokens))),
            ("outputTokens", Some(n(served.usage.output_tokens))),
            ("totalTokens", Some(n(served.usage.total_tokens))),
        ]);
        self.0.note([
            s("billed"),
            sorted(&obj([
                ("provider", Some(s(served.provider.as_str()))),
                ("model", served.model.as_deref().map(s)),
                ("usage", Some(usage)),
            ])),
            sorted(&obj([
                ("purpose", Some(s(owner.purpose.as_str()))),
                (
                    "ownerless",
                    Some(s(match owner.ownerless {
                        BudgetSource::Chat => "chat",
                        _ => "other",
                    })),
                ),
                ("campaignId", owner.campaign_id.as_deref().map(s)),
            ])),
        ]);
        Ok(())
    }
}

/// The writer over a recorded world, and what undoes the installed selector.
fn writer_for(
    world: &Value,
    journal: &Journal,
    timed: bool,
    reply: Reply,
    streaming: Option<bool>,
) -> (AcceptanceAuthor, Option<Box<dyn Fn()>>) {
    let uninstall = world.get("selector").map(|selector| {
        install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(Chooser {
                seat: string(selector, "seat"),
                model: string(selector, "model"),
                journal: journal.clone(),
                timed,
            }),
            Box::new(|_| Ok(())),
            Rc::new(|| 0.0),
        )))
    });
    let healthy = {
        let journal = journal.clone();
        let unhealthy = strings(world, "unhealthy");
        move |name: &str| {
            let what = [s("healthy"), s(name)];
            if timed {
                journal.note(what);
            } else {
                journal.plain(what);
            }
            !unhealthy.iter().any(|u| u == name)
        }
    };
    let author = AcceptanceAuthor::new(AcceptanceAuthorOptions {
        providers: Rc::new(Manager {
            spec: world.clone(),
            journal: journal.clone(),
            timed,
            reply,
        }),
        configured: world.get("configured").map(|c| ConfiguredWriter {
            provider: string(c, "provider"),
            model: text_of(c, "model").map(|m| m.to_string_lossy()),
        }),
        is_healthy: Rc::new(healthy),
        streaming,
    });
    (author, uninstall)
}

fn pick(input: &Value) -> Value {
    let journal = Journal::default();
    let reply: Reply = Rc::new(|_, _, _, _, _, _| Err(AppError::new("never asked")));
    let (author, uninstall) = writer_for(
        input.get("world").unwrap(),
        &journal,
        false,
        reply,
        Some(false),
    );
    let mark = LogMark::new();
    let out = match author.pick_writer(&strings(input, "workers")) {
        Ok(picked) => obj([
            (
                "picked",
                picked.map(|p| {
                    obj([
                        ("writer", Some(writer_value(&p.writer))),
                        ("disclosure", p.disclosure.map(|d| s(d.as_str()))),
                        ("name", Some(s(p.provider.name().as_str()))),
                    ])
                }),
            ),
            ("describe", Some(s(author.describe().as_str()))),
            ("calls", Some(journal.calls())),
            ("log", Some(mark.since())),
        ]),
        Err(error) => obj([
            ("err", Some(s(error.message.as_str()))),
            ("calls", Some(journal.calls())),
            ("log", Some(mark.since())),
        ]),
    };
    if let Some(uninstall) = uninstall {
        uninstall();
    }
    out
}

fn reply_of(spec: &Value) -> Result<ProviderResponse, AppError> {
    if let Some(error) = text_of(spec, "err") {
        return Err(AppError::new(error.to_string_lossy()));
    }
    Ok(ProviderResponse {
        text: text_of(spec, "text").unwrap(),
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: Some(TokenUsage {
            input_tokens: 1.0,
            output_tokens: 1.0,
            total_tokens: 2.0,
            ..TokenUsage::default()
        }),
        served_by: spec.get("servedBy").map(|by| ProviderServedBy {
            provider: string(by, "provider"),
            model: text_of(by, "model").map(|m| m.to_string_lossy()),
        }),
        meta: None,
        auxiliary_usage: None,
    })
}

fn request(input: &Value) -> Value {
    let input = input.clone();
    sb_rt::run(async move {
        let journal = Journal::default();
        journal.start_clock();
        let reply: Reply = {
            let journal = journal.clone();
            let replies = list(&input, "replies").to_vec();
            let at = Cell::new(0);
            Rc::new(move |provider, model, system, user, streamed, max| {
                journal.note([
                    s("chat"),
                    s(provider),
                    s(model),
                    s(system.clone()),
                    s(user),
                    Value::Bool(streamed),
                    max.map_or(Value::Null, n),
                ]);
                let spec = &replies[at.replace(at.get() + 1)];
                reply_of(spec)
            })
        };
        let (author, uninstall) = writer_for(
            input.get("world").unwrap(),
            &journal,
            true,
            reply,
            flag(&input, "streaming"),
        );
        install_provider_usage_ledger(Some(Rc::new(Ledger(journal.clone()))));
        let mark = LogMark::new();
        let ctx = AcceptanceWriteContext {
            milestone_id: "m2".to_owned(),
            worker_models: strings(&input, "workers"),
            harness_doc: text_of(&input, "harnessDoc").unwrap(),
            surface_digest: text_of(&input, "surface").unwrap(),
            max_calls: input.get("maxCalls").map(|m| match m.as_str() {
                Some(_) => f64::NAN,
                None => sb_replay::to_number(m),
            }),
            rows: input
                .get("ctxRows")
                .and_then(Value::as_array)
                .map(|rows| rows.iter().map(row_of).collect()),
        };
        let method = string(&input, "method");
        let args = input.get("args").unwrap().clone();
        let call = async move {
            let row = || row_of(args.get("row").unwrap());
            let word = |key: &str| text_of(&args, key).unwrap();
            match method.as_str() {
                "write" => {
                    let rows: Vec<_> = list(&args, "rows").iter().map(row_of).collect();
                    author.write(&rows, &ctx).await
                }
                "regenerate" => {
                    author
                        .regenerate(&row(), &texts(&args, "problems"), &ctx)
                        .await
                }
                "rebind" => {
                    author
                        .rebind(&row(), &word("body"), &word("surface"), &ctx)
                        .await
                }
                "revise" => {
                    author
                        .revise(
                            &row(),
                            &word("body"),
                            &word("reason"),
                            &word("failure"),
                            &ctx,
                        )
                        .await
                }
                _ => {
                    let errors: Vec<_> = list(&args, "errors")
                        .iter()
                        .map(|e| AcceptanceCompileError {
                            path: text_of(e, "path").unwrap(),
                            line: number(e, "line"),
                            code: text_of(e, "code"),
                            message: text_of(e, "message").unwrap(),
                        })
                        .collect();
                    let file = source_of(args.get("file").unwrap());
                    author.repair_compile(&file, &errors, &ctx).await
                }
            }
        };
        let result = match text_of(&input, "campaign") {
            Some(campaign) => for_campaign(campaign.to_string_lossy(), || start(call)),
            None => start(call),
        }
        .await;
        journal.note([s("done")]);
        journal.running.set(false);
        install_provider_usage_ledger(None);
        let out = match result {
            Ok(result) => ("result", sorted(&result_value(&result))),
            Err(error) => ("err", s(error.message.as_str())),
        };
        if let Some(uninstall) = uninstall {
            uninstall();
        }
        obj([
            (out.0, Some(out.1)),
            ("calls", Some(journal.calls())),
            ("log", Some(mark.since())),
        ])
    })
    .unwrap()
}

// ---- the gate ------------------------------------------------------------------------------------

fn record_of(v: &Value) -> PlaymodeRunEvidence {
    PlaymodeRunEvidence {
        found: flag(v, "found").unwrap(),
        stale: flag(v, "stale"),
        malformed: flag(v, "malformed"),
        run_id: text_of(v, "runId"),
        total: number(v, "total").filter(|_| v.get("total") != Some(&Value::Null)),
        passed: number(v, "passed"),
        failed: number(v, "failed"),
        skipped: number(v, "skipped"),
        failed_names: v.get("failedNames").map(|_| texts(v, "failedNames")),
        filter: text_of(v, "filter"),
        ..PlaymodeRunEvidence::default()
    }
}

fn refusal_of(v: &Value) -> AcceptanceRefusal {
    AcceptanceRefusal {
        kind: match string(v, "kind").as_str() {
            "no-assembly" => AcceptanceRefusalKind::NoAssembly,
            "foreign-record" => AcceptanceRefusalKind::ForeignRecord,
            other => panic!("unknown refusal {other}"),
        },
        detail: text_of(v, "detail").unwrap(),
    }
}

fn settled<T: 'static>(value: Result<T, AppError>) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(ready(value))
}

/// The record a batch answers for `filter`.
fn batch_of(spec: &Value, filter: &JsString) -> AcceptanceBatch {
    let names: Vec<String> = filter
        .to_string_lossy()
        .split(';')
        .map(str::to_owned)
        .collect();
    let failing = strings(spec, "failing");
    let failed: Vec<&String> = names.iter().filter(|x| failing.contains(x)).collect();
    let cap = number(spec, "cap").map_or(50, |c| c as usize);
    let mut record = Object::new();
    record.insert("found", Value::Bool(true));
    record.insert("total", n(names.len() as f64));
    record.insert("passed", n((names.len() - failed.len()) as f64));
    record.insert("failed", n(failed.len() as f64));
    record.insert("skipped", n(0.0));
    record.insert(
        "failedNames",
        arr(failed.iter().take(cap).map(|x| s(x.as_str()))),
    );
    record.insert("filter", s(filter.clone()));
    record.insert("runId", s("run-1"));
    if let Some(over) = spec.get("over").and_then(Value::as_object) {
        for (key, value) in over.iter() {
            if *value == Value::Null {
                record.remove(key.clone());
            } else {
                record.insert(key.clone(), value.clone());
            }
        }
    }
    AcceptanceBatch {
        run_id: text_of(spec, "runId").map(|r| r.to_string_lossy()),
        record: record_of(&Value::Object(record)),
        content: text_of(spec, "content"),
        refused: spec.get("refused").map(refusal_of),
    }
}

fn deps_for(input: &Value, root: &str, journal: &Journal) -> AcceptanceGateDeps {
    let record = format!("{root}/Recordings/tests/playmode-last.json");
    let disk = string(input, "recordDisk");
    let revisions = list(input, "revisions").to_vec();
    let asked = Cell::new(0);
    let tamper = strings(input, "tamper");
    let restore_throws = text_of(input, "restoreThrows").map(|t| t.to_string_lossy());
    let remove_throws = flag(input, "removeThrows").unwrap();
    let j = || journal.clone();
    let run_batch = flag(input, "runner").unwrap().then(|| {
        let journal = j();
        let batches = list(input, "batches").to_vec();
        let runs = Cell::new(0);
        let run: RunBatch = Rc::new(move |filter: JsString| {
            journal.note([
                s("runBatch"),
                s(filter.clone()),
                Value::Bool(Path::new(&record).exists()),
            ]);
            let at: usize = runs.replace(runs.get() + 1);
            let spec = &batches[at.min(batches.len() - 1)];
            if let Some(thrown) = text_of(spec, "throws") {
                return settled(Err(AppError::new(thrown.to_string_lossy())));
            }
            if disk != "parentFile" && disk != "dir" {
                fs::create_dir_all(Path::new(&record).parent().unwrap()).unwrap();
                fs::write(&record, "run").unwrap();
            }
            settled(Ok(batch_of(spec, &filter)))
        });
        run
    });
    let revision = {
        let journal = j();
        Rc::new(move || {
            let at: usize = asked.replace(asked.get() + 1);
            let value = &revisions[at.min(revisions.len() - 1)];
            journal.note([s("revision")]);
            settled(match value.as_str() {
                Some(revision) => Ok(revision.to_string_lossy()),
                None => Err(AppError::new("git is gone")),
            })
        })
    };
    let restore = {
        let journal = j();
        Rc::new(
            move |sources: &[AcceptanceSource], mode: AcceptanceMaterializeMode| {
                let mode = match mode {
                    AcceptanceMaterializeMode::Committed => "committed",
                    AcceptanceMaterializeMode::Ephemeral => "ephemeral",
                };
                journal.note([s("restore"), n(sources.len() as f64), s(mode)]);
                match &restore_throws {
                    Some(thrown) => Err(AppError::new(thrown.as_str())),
                    None => Ok(AcceptanceSyncResult {
                        tamper: tamper.clone(),
                        ..AcceptanceSyncResult::default()
                    }),
                }
            },
        )
    };
    let remove_ephemeral = {
        let journal = j();
        Rc::new(move || {
            journal.note([s("removeEphemeral")]);
            if remove_throws {
                return Err(AppError::new("cannot remove"));
            }
            Ok(())
        })
    };
    let assembly_refusal = input.get("assembly").map(|spec| {
        let (journal, spec) = (j(), spec.clone());
        let refusal: AssemblyRefusal = Rc::new(move || {
            journal.note([s("assembly")]);
            if spec.as_str().is_some() {
                return Err(AppError::new("no packages"));
            }
            Ok((spec != Value::Null).then(|| refusal_of(&spec)))
        });
        refusal
    });
    let lock = input.get("lock").map(|spec| {
        let (journal, kind) = (j(), spec.as_str().unwrap().to_string_lossy());
        let lock: Rc<dyn Fn() -> Pending<AcceptanceLock>> = Rc::new(move || {
            journal.note([s("lock")]);
            if kind == "throws" {
                return settled(Err(AppError::new("lock failed")));
            }
            let (journal, fails) = (journal.clone(), kind == "releaseThrows");
            settled(Ok(AcceptanceLock {
                acquired: kind != "busy",
                release: Rc::new(move || {
                    journal.note([s("release")]);
                    if fails {
                        return Err(AppError::new("release failed"));
                    }
                    Ok(())
                }),
            }))
        });
        lock
    });
    let after_release = input.get("after").map(|spec| {
        let (journal, fails) = (j(), spec.as_str().is_some_and(|a| *a == *"throws"));
        let after: Rc<dyn Fn() -> Pending<()>> = Rc::new(move || {
            journal.note([s("afterRelease")]);
            settled(if fails {
                Err(AppError::new("index failed"))
            } else {
                Ok(())
            })
        });
        after
    });
    AcceptanceGateDeps {
        project_root: root.to_owned(),
        run_batch,
        revision,
        restore,
        remove_ephemeral,
        assembly_refusal,
        lock,
        after_release,
    }
}

fn run_value(run: &AcceptanceRunResult) -> Value {
    let words = |list: &[JsString]| arr(list.iter().cloned().map(s));
    obj([
        ("admitted", Some(Value::Bool(run.admitted))),
        (
            "refusal",
            run.refusal.as_ref().map(|r| {
                obj([
                    ("kind", Some(s(r.kind.as_str()))),
                    ("detail", Some(s(r.detail.clone()))),
                ])
            }),
        ),
        ("runId", run.run_id.as_ref().map(|r| s(r.as_str()))),
        ("revision", Some(s(run.revision.as_str()))),
        ("expected", Some(words(&run.expected))),
        ("total", run.total.map(n)),
        ("failedNames", Some(words(&run.failed_names))),
        ("unattributed", Some(n(run.unattributed))),
        ("flaky", Some(words(&run.flaky))),
        (
            "acceptanceCompileErrors",
            Some(arr(run.acceptance_compile_errors.iter().map(error_value))),
        ),
        (
            "tamper",
            Some(arr(run.tamper.iter().map(|t| s(t.as_str())))),
        ),
        (
            "failures",
            Some(arr(run.failures.iter().map(failure_value))),
        ),
    ])
}

fn error_value(e: &AcceptanceCompileError) -> Value {
    obj([
        ("path", Some(s(e.path.clone()))),
        ("line", e.line.map(n)),
        ("code", e.code.clone().map(Value::String)),
        ("message", Some(s(e.message.clone()))),
    ])
}

fn failure_value(f: &AcceptanceFailure) -> Value {
    obj([
        ("name", Some(s(f.name.clone()))),
        ("message", Some(s(f.message.clone()))),
    ])
}

fn measure(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let record = format!("{root}/Recordings/tests/playmode-last.json");
    match string(input, "recordDisk").as_str() {
        "file" => put(&root, "Recordings/tests/playmode-last.json", b"old"),
        "dir" => fs::create_dir_all(&record).unwrap(),
        "parentFile" => put(&root, "Recordings", b"x"),
        _ => {}
    }
    let spellings = roots(&dir);
    let input = input.clone();
    let out = sb_rt::run(async move {
        let journal = Journal::default();
        journal.start_clock();
        let deps = deps_for(&input, &root, &journal);
        let expected: Vec<ExpectedAcceptanceTest> = texts(&input, "expected")
            .into_iter()
            .map(|test_name| ExpectedAcceptanceTest {
                test_name,
                path: "Assets/StradaAcceptance/Acceptance_M1.cs".into(),
            })
            .collect();
        let compiled_before: HashSet<JsString> =
            texts(&input, "compiledBefore").into_iter().collect();
        let mode = if string(&input, "mode") == "ephemeral" {
            AcceptanceMaterializeMode::Ephemeral
        } else {
            AcceptanceMaterializeMode::Committed
        };
        let measured = start(async move {
            let request = AcceptanceMeasureRequest {
                sources: &[],
                expected: &expected,
                mode,
                compiled_before: &compiled_before,
            };
            measure_acceptance(deps, &request).await
        })
        .await;
        journal.note([s("done")]);
        journal.running.set(false);
        match measured {
            Ok(m) => obj([
                ("run", Some(sorted(&run_value(&m.run)))),
                (
                    "tests",
                    Some(sorted(&arr(m.tests.iter().map(|(name, t)| {
                        arr([
                            s(name.clone()),
                            obj([
                                ("outcome", Some(s(t.outcome.as_str()))),
                                ("detail", Some(s(t.detail.clone()))),
                                ("compiledBefore", t.compiled_before.map(Value::Bool)),
                            ]),
                        ])
                    })))),
                ),
                ("log", Some(journal.calls())),
            ]),
            Err(error) => obj([
                ("err", Some(s(error.message.as_str()))),
                ("log", Some(journal.calls())),
            ]),
        }
    })
    .unwrap();
    mask(&out, &spellings)
}

// ---- the checkout ---------------------------------------------------------------------------------

struct Index {
    calls: RefCell<Vec<Value>>,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Index {
    async fn index_file(&self, file_path: &str, _content: &str) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(arr([s("index"), s(file_path)]));
        Ok(())
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(arr([s("remove"), s(file_path)]));
        Ok(())
    }
}

fn git(root: &str, args: &[&str]) {
    let done = Command::new("git")
        .args(["-C", root, "-c", "user.name=a", "-c"])
        .args(["user.email=a@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}");
}

/// Every file under `rel`, by name as the recording lists them.
fn tree(root: &str, rel: &str, out: &mut Vec<Value>) {
    let path = Path::new(root).join(rel);
    if path.is_dir() {
        let mut names: Vec<String> = fs::read_dir(&path)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_by(|a, b| sb_js::cmp16(a, b));
        for name in names {
            tree(root, &format!("{rel}/{name}"), out);
        }
    } else if path.exists() {
        let text = fs::read_to_string(&path).unwrap();
        out.push(arr([s(rel), s(text.as_str())]));
    }
}

fn checkout(input: &Value) -> Value {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let repo = flag(input, "repo").unwrap();
    if repo {
        git(&root, &["init", "-q"]);
    }
    put_pairs(&root, list(input, "committed"));
    if repo {
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "x"]);
    }
    for rel in strings(input, "removed") {
        let path = Path::new(&root).join(rel);
        if path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        } else if path.exists() {
            fs::remove_file(path).unwrap();
        }
    }
    put_pairs(&root, list(input, "after"));
    let spellings = roots(&dir);
    let stored = input.get("stored").unwrap().clone();
    let at = root.clone();
    let out = sb_rt::run(async move {
        let index = Rc::new(Index {
            calls: RefCell::default(),
        });
        let unregister = register_checkout_code_index(&at, index.clone());
        let mark = LogMark::new();
        let sources: Vec<_> = list(&stored, "sources").iter().map(source_of).collect();
        let error = text_of(&stored, "error").map(|e| e.to_string_lossy());
        let tamper = restore_committed_acceptance(
            &at,
            "cmp_glow",
            StoredAcceptance {
                sources: &sources,
                error: error.as_deref(),
            },
        )
        .await;
        let log = mark.since();
        unregister();
        let mut files = Vec::new();
        tree(&at, "Assets", &mut files);
        obj([
            ("tamper", Some(arr(tamper.iter().map(|t| s(t.as_str()))))),
            ("calls", Some(arr(index.calls.borrow().clone()))),
            ("log", Some(log)),
            ("tree", Some(arr(files))),
        ])
    })
    .unwrap();
    mask(&out, &spellings)
}

// -------------------------------------------------------------------------------------------------

fn outcome(result: Result<Value, sb_js::JsError>) -> Outcome {
    match result {
        Ok(value) => Outcome::ok(value),
        Err(error) => Outcome::error(format!("{:?}", error.kind), error.message),
    }
}

pub fn run(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "output" => {
            let content = text_of(input, "content");
            let read = failure_messages_in(content.as_ref()).and_then(|failures| {
                Ok(obj([
                    ("failures", Some(arr(failures.iter().map(failure_value)))),
                    (
                        "errors",
                        Some(arr(acceptance_compile_errors_in(content.as_ref())?
                            .iter()
                            .map(error_value))),
                    ),
                ]))
            });
            outcome(read.map(|v| sorted(&v)))
        }
        "receipt" => Outcome::ok(
            acceptance_disagrees_with_receipt(
                input.get("payload").and_then(Value::as_object),
                &record_of(input.get("record").unwrap()),
                &text_of(input, "filter").unwrap(),
            )
            .map_or(Value::Null, |why| s(why.as_str())),
        ),
        "reply" => outcome(
            parse_writer_reply(&text_of(input, "text").unwrap(), &strings(input, "asked")).map(
                |reply| {
                    sorted(&match reply {
                        WriterReply::Read { checks, unbound } => obj([
                            ("checks", Some(arr(checks.iter().map(check_value)))),
                            ("unbound", Some(arr(unbound.iter().map(unbound_value)))),
                        ]),
                        WriterReply::Refused(why) => obj([("error", Some(s(why)))]),
                    })
                },
            ),
        ),
        "context" => {
            let dir = TempDir::new().unwrap();
            put_pairs(&dir.path(), list(input, "files"));
            let rows: Vec<_> = list(input, "rows").iter().map(row_of).collect();
            match acceptance_write_context(&dir.path(), "m2", &rows, &strings(input, "workers")) {
                Ok(ctx) => Outcome::ok(obj([
                    ("milestoneId", Some(s(ctx.milestone_id.as_str()))),
                    (
                        "workerModels",
                        Some(arr(ctx.worker_models.iter().map(|m| s(m.as_str())))),
                    ),
                    ("harnessDoc", Some(s(ctx.harness_doc))),
                    ("surfaceDigest", Some(s(ctx.surface_digest))),
                ])),
                Err(error) => Outcome::error("Error", error.to_string()),
            }
        }
        "pick" => Outcome::ok(pick(input)),
        "request" => Outcome::ok(request(input)),
        "measure" => Outcome::ok(measure(input)),
        "checkout" => Outcome::ok(checkout(input)),
        other => panic!("unknown op {other}"),
    }
}
