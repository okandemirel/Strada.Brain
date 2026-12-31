//! Cases recorded from the original (`fixtures/sb-acceptance/W6-ACC2/record-view.ts`):
//! `cases-view.json`, and `heldout-view.json` of another seed, recorded after the port matched.
//! `SB_HELD_OUT_VIEW` names one more. `events` are the provider calls, ledger records, warnings,
//! tickets and installs in the order they were made.

#![allow(clippy::unwrap_used)]

mod check_acc2;
mod slashed;

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use sb_acceptance::campaign::device_run::*;
use sb_acceptance::campaign::producer_evidence::{
    EvidenceDecision, EvidenceKind, EvidenceMedium, EvidenceRefusal, ExecutionObservation,
    ProducerEvidence,
};
use sb_acceptance::campaign::types::{
    BuildArtifact, PhoneBuildOutcome, PhoneBuildRecord, PhonePlatform, PlayerBuildEvidence,
};
use sb_acceptance::campaign::visual_conformance::*;
use sb_budget::agents::providers::billed_call::{
    ProviderCallBilling, ProviderUsageLedger, ServedUsage, install_provider_usage_ledger,
};
use sb_budget::campaign::campaign_billing::for_campaign;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    TokenUsage, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_replay::{Case, Outcome, to_number};
use sb_rt::{Task, start};

static NULL: Value = Value::Null;

// ---- reading ----------------------------------------------------------------------------------------
fn at<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or(&[])
}
fn js(v: &Value) -> JsString {
    v.as_str().cloned().unwrap_or_default()
}
fn text(v: &Value) -> String {
    js(v).to_string_lossy()
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
/// The property, when it is there.
fn opt<T>(v: &Value, key: &str, read: impl FnOnce(&Value) -> T) -> Option<T> {
    v.get(key).map(read)
}
fn whole(v: &Value) -> usize {
    to_number(v) as usize
}

// ---- writing ----------------------------------------------------------------------------------------
/// An object without the properties that are not there.
fn obj(fields: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .collect::<Object>(),
    )
}
fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}
fn some(text: impl Into<JsString>) -> Option<Value> {
    Some(s(text))
}
fn num(n: f64) -> Value {
    if n.is_finite() {
        Value::Number(n)
    } else {
        Value::Null
    }
}
fn arr(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

/// `<root>` in a case's input is the folder made for it; the folder is `<root>` in what comes back.
fn replaced(value: &Value, from: &str, to: &str) -> Value {
    let quoted = |t: &str| {
        let json = sb_js::json::stringify(&Value::from(t)).unwrap();
        json.trim_start_matches('"')
            .trim_end_matches('"')
            .to_owned()
    };
    let json = sb_js::json::stringify(value).unwrap();
    sb_js::json::parse(&json.replace(&quoted(from), &quoted(to))).unwrap()
}

/// `<root>` in a stage's input. A string that holds JSON takes the folder as JSON writes it: the
/// `\` of Windows would be no escape there.
fn rooted(value: &Value, dir: &str) -> Value {
    match value {
        Value::String(text) if text.to_string_lossy().contains('{') => {
            replaced(value, "<root>", &dir.replace('\\', "\\\\"))
        }
        Value::String(_) => replaced(value, "<root>", dir),
        Value::Array(items) => arr(items.iter().map(|v| rooted(v, dir))),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), rooted(v, dir)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// What came back with the case's folder written `<root>`.
fn unrooted(got: &Value, dir: &str) -> Value {
    let mut out = replaced(got, dir, "<root>");
    if cfg!(windows) {
        // As JSON writes it, and as `util.inspect` does in a refusal.
        out = replaced(&out, &dir.replace('\\', "\\\\"), "<root>");
    }
    slashed::under(&out, "<root>")
}

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "sb-view-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(sb_log::node_fs::canonicalize(&path).unwrap())
    }

    fn text(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    fn build(&self, spec: &Value) {
        let made = |path: &str| {
            let full = self.0.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            full
        };
        for d in list(at(spec, "dirs")) {
            std::fs::create_dir_all(self.0.join(text(d))).unwrap();
        }
        for f in list(at(spec, "files")) {
            let path = made(&text(at(f, "path")));
            let bytes: Vec<u8> = match f.get("bytes") {
                Some(bytes) => list(bytes).iter().map(|b| whole(b) as u8).collect(),
                None => vec![1],
            };
            std::fs::write(&path, bytes).unwrap();
            set_mtime(&path, to_number(at(f, "at")));
        }
        for l in list(at(spec, "links")) {
            let path = made(&text(at(l, "path")));
            sb_log::node_fs::symlink(&text(at(l, "to")), path.to_str().unwrap()).unwrap();
        }
        if let Some(bulk) = spec.get("bulk") {
            let dir = text(at(bulk, "dir"));
            for i in 0..whole(at(bulk, "count")) {
                std::fs::write(made(&format!("{dir}/n{i}.txt")), "").unwrap();
            }
        }
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn set_mtime(path: &Path, ms: f64) {
    let at = UNIX_EPOCH + Duration::from_micros((ms * 1000.0) as u64);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

/// Object keys in one order on both sides: the structs do not keep the order the original's
/// spreads leave (the recording sorts them the same way).
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(o) => {
            let mut keys: Vec<(&JsString, &Value)> = o.iter().collect();
            keys.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            Value::Object(
                keys.into_iter()
                    .map(|(k, v)| (k.clone(), sorted(v)))
                    .collect(),
            )
        }
        Value::Array(items) => arr(items.iter().map(sorted)),
        other => other.clone(),
    }
}

// ---- events -----------------------------------------------------------------------------------------
type Events = Rc<RefCell<Vec<Value>>>;
/// Where a run on the runtime leaves its answer.
type Slot<T> = Rc<RefCell<Option<Result<T, sb_js::JsError>>>>;

thread_local! { static MARK: Cell<usize> = const { Cell::new(0) }; }

/// A line in the log after which the next warnings are read.
fn mark() {
    let n = MARK.with(|m| {
        m.set(m.get() + 1);
        m.get()
    });
    let _ = sb_log::logger::get_logger_safe().warn(format!("replay mark {n}"), None);
}

/// Moves the warnings logged since the last mark into the events.
fn drain(events: &Events) {
    let name = format!("replay mark {}", MARK.with(Cell::get));
    let entries = get_log_ring_buffer();
    let from = entries
        .iter()
        .rposition(|e| e.message.to_string_lossy() == name)
        .map_or(entries.len(), |i| i + 1);
    for e in &entries[from..] {
        events.borrow_mut().push(arr([
            s("warn"),
            s(e.message.clone()),
            e.meta.clone().map_or(Value::Null, Value::Object),
        ]));
    }
    mark();
}

fn push(events: &Events, event: Value) {
    drain(events);
    events.borrow_mut().push(event);
}

fn usage_value(u: &TokenUsage) -> Value {
    obj(vec![
        ("inputTokens", Some(num(u.input_tokens))),
        ("outputTokens", Some(num(u.output_tokens))),
        ("totalTokens", Some(num(u.total_tokens))),
    ])
}

struct Ledger(Events);

impl ProviderUsageLedger for Ledger {
    fn record(&self, served: ServedUsage, billing: &ProviderCallBilling) -> Result<(), AppError> {
        let ProviderCallBilling::Ownerless(owner) = billing else {
            return Err(AppError::new("a run's billing"));
        };
        let served = obj(vec![
            ("provider", some(served.provider.as_str())),
            ("model", served.model.as_deref().map(s)),
            ("usage", Some(usage_value(&served.usage))),
        ]);
        let billing = obj(vec![
            ("purpose", some(owner.purpose.as_str())),
            ("ownerless", some(owner.ownerless.as_str())),
            ("campaignId", owner.campaign_id.as_deref().map(s)),
        ]);
        push(&self.0, arr([s("record"), served, billing]));
        Ok(())
    }
}

// ---- look and frame ---------------------------------------------------------------------------------
fn look_of(v: &Value) -> LookDescription {
    LookDescription {
        found: flag(at(v, "found")),
        heading: opt(v, "heading", text),
        line: opt(v, "line", to_number),
        text: opt(v, "text", js),
        reason: opt(v, "reason", text),
    }
}
fn look_value(l: &LookDescription) -> Value {
    obj(vec![
        ("found", Some(Value::Bool(l.found))),
        ("heading", l.heading.as_deref().map(s)),
        ("line", l.line.map(num)),
        ("text", l.text.clone().map(Value::String)),
        ("reason", l.reason.as_deref().map(s)),
    ])
}
fn selection_of(v: &Value) -> FrameSelection {
    FrameSelection {
        path: opt(v, "path", text),
        captured_at_ms: opt(v, "capturedAtMs", to_number),
        reason: opt(v, "reason", text),
        truncated: opt(v, "truncated", flag),
    }
}
fn selection_value(f: &FrameSelection) -> Value {
    obj(vec![
        ("path", f.path.as_deref().map(s)),
        ("capturedAtMs", f.captured_at_ms.map(num)),
        ("reason", f.reason.as_deref().map(s)),
        ("truncated", f.truncated.map(Value::Bool)),
    ])
}

// ---- the judgement ----------------------------------------------------------------------------------
struct Chat {
    name: String,
    text: Option<JsString>,
    fails: Option<String>,
    usage: Option<TokenUsage>,
    events: Events,
}

fn message_value(m: &ConversationMessage) -> Value {
    let ConversationMessage::User(message) = m else {
        return s("not a user message");
    };
    let UserContent::Blocks(blocks) = &message.content else {
        return s("not blocks");
    };
    let blocks = arr(blocks.iter().map(|b| match b {
        MessageContent::Text { text } => obj(vec![
            ("type", some("text")),
            ("text", Some(s(text.clone()))),
        ]),
        MessageContent::Image {
            source: ImageSource::Base64 { media_type, data },
        } => obj(vec![
            ("type", some("image")),
            (
                "source",
                Some(obj(vec![
                    ("type", some("base64")),
                    ("media_type", some(media_type.as_str())),
                    ("data", some(data.as_str())),
                ])),
            ),
        ]),
        _ => s("another block"),
    }));
    obj(vec![("role", some("user")), ("content", Some(blocks))])
}

#[async_trait(?Send)]
impl IAIProvider for Chat {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        push(
            &self.events,
            arr([
                s("chat"),
                s(system.clone()),
                arr(messages.iter().map(message_value)),
                arr(tools.iter().map(|_| Value::Null)),
            ]),
        );
        if let Some(message) = &self.fails {
            return Err(AppError::new(message.clone()));
        }
        Ok(ProviderResponse {
            text: self.text.clone().unwrap_or_default(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: self.usage.clone(),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn conformance_value(c: &VisualConformance) -> Value {
    obj(vec![
        (
            "status",
            some(match c.status {
                VisualCheckStatus::Checked => "checked",
                VisualCheckStatus::NotChecked => "not-checked",
            }),
        ),
        ("detail", Some(s(c.detail.clone()))),
        ("matches", c.matches.map(Value::Bool)),
        ("framePath", c.frame_path.as_deref().map(s)),
        ("provider", c.provider.as_deref().map(s)),
        ("reason", c.reason.map(|r| s(r.as_str()))),
    ])
}

fn judge(input: &Value) -> Outcome {
    let root = Root::new();
    if let Value::Object(_) = at(input, "file") {
        let file = at(input, "file");
        let path = root.0.join(text(at(file, "name")));
        if flag(at(file, "dir")) {
            std::fs::create_dir(&path).unwrap();
        } else {
            let mut bytes = vec![0_u8; whole(at(file, "size"))];
            for (slot, b) in bytes.iter_mut().zip(list(at(file, "head"))) {
                *slot = whole(b) as u8;
            }
            std::fs::write(&path, bytes).unwrap();
        }
    }
    let events: Events = Rc::default();
    mark();
    install_provider_usage_ledger(Some(Rc::new(Ledger(events.clone()))));
    let look = look_of(at(input, "look"));
    let frame = selection_of(&replaced(at(input, "frame"), "<root>", &root.text()));
    let provider = at(input, "provider");
    let provider = matches!(provider, Value::Object(_)).then(|| {
        let chat = Chat {
            name: text(at(provider, "name")),
            text: opt(provider, "text", js),
            fails: opt(provider, "fails", text),
            usage: provider.get("usage").map(|u| TokenUsage {
                input_tokens: to_number(at(u, "inputTokens")),
                output_tokens: to_number(at(u, "outputTokens")),
                total_tokens: to_number(at(u, "totalTokens")),
                ..TokenUsage::default()
            }),
            events: events.clone(),
        };
        (
            Rc::new(chat) as Rc<dyn IAIProvider>,
            text(at(provider, "name")),
        )
    });
    let campaign = at(input, "campaign")
        .as_str()
        .map(JsString::to_string_lossy);
    let out: Slot<VisualConformance> = Rc::default();
    let slot = out.clone();
    sb_rt::run(async move {
        let call = move || start(judge_visual_conformance(look, frame, provider));
        let task = match campaign {
            Some(id) => for_campaign(&id, call),
            None => call(),
        };
        *slot.borrow_mut() = Some(task.await);
    })
    .unwrap();
    drain(&events);
    install_provider_usage_ledger(None);
    match out.take().unwrap() {
        Err(e) => e.into(),
        Ok(result) => {
            let events = arr(events.borrow().iter().cloned());
            let got = obj(vec![
                ("result", Some(conformance_value(&result))),
                ("events", Some(events)),
            ]);
            Outcome::Ok(unrooted(&got, &root.text()))
        }
    }
}

// ---- the verdict ------------------------------------------------------------------------------------
fn reason_of(v: &Value) -> Option<VisualNotMeasuredReason> {
    use VisualNotMeasuredReason as R;
    let name = v.as_str()?.to_string_lossy();
    [
        R::NoLookDescription,
        R::NoFrame,
        R::NoVisionProvider,
        R::FrameUnreadable,
        R::FrameTooLarge,
        R::ProviderFailed,
        R::NoAnswer,
        R::NoVerdictLine,
        R::CheckThrew,
        R::NeverRan,
    ]
    .into_iter()
    .find(|r| r.as_str() == name)
}
fn conformance_of(v: &Value) -> VisualConformance {
    VisualConformance {
        status: if text(at(v, "status")) == "checked" {
            VisualCheckStatus::Checked
        } else {
            VisualCheckStatus::NotChecked
        },
        detail: js(at(v, "detail")),
        matches: opt(v, "matches", flag),
        frame_path: opt(v, "framePath", text),
        provider: opt(v, "provider", text),
        reason: reason_of(at(v, "reason")),
    }
}
fn acceptance_of(v: &Value) -> VisualAcceptance {
    VisualAcceptance {
        status: match text(at(v, "status")).as_str() {
            "accepted" => VisualAcceptanceStatus::Accepted,
            "refused" => VisualAcceptanceStatus::Refused,
            _ => VisualAcceptanceStatus::NotMeasured,
        },
        detail: js(at(v, "detail")),
        reason: reason_of(at(v, "reason")),
        frame_path: opt(v, "framePath", text),
        provider: opt(v, "provider", text),
        unresolved: opt(v, "unresolved", flag),
        bounces: opt(v, "bounces", to_number),
        frame_scan_truncated: opt(v, "frameScanTruncated", flag),
    }
}
fn acceptance_value(a: &VisualAcceptance) -> Value {
    obj(vec![
        (
            "status",
            some(match a.status {
                VisualAcceptanceStatus::Accepted => "accepted",
                VisualAcceptanceStatus::Refused => "refused",
                VisualAcceptanceStatus::NotMeasured => "not-measured",
            }),
        ),
        ("detail", Some(s(a.detail.clone()))),
        ("reason", a.reason.map(|r| s(r.as_str()))),
        ("framePath", a.frame_path.as_deref().map(s)),
        ("provider", a.provider.as_deref().map(s)),
        ("unresolved", a.unresolved.map(Value::Bool)),
        ("bounces", a.bounces.map(num)),
        (
            "frameScanTruncated",
            a.frame_scan_truncated.map(Value::Bool),
        ),
    ])
}

// ---- the device stage -------------------------------------------------------------------------------
fn platform_of(v: &Value) -> PhonePlatform {
    if text(v) == "ios" {
        PhonePlatform::Ios
    } else {
        PhonePlatform::Android
    }
}
fn build_of(v: &Value) -> PlayerBuildEvidence {
    let strings = |v: &Value| list(v).iter().map(js).collect::<Vec<_>>();
    PlayerBuildEvidence {
        ran: flag(at(v, "ran")),
        ok: opt(v, "ok", flag),
        target: opt(v, "target", js),
        artifact_path: opt(v, "artifactPath", js),
        ios_sdk: opt(v, "iosSdk", js),
        receipt: opt(v, "receipt", js),
        reasons: opt(v, "reasons", strings),
        detail: opt(v, "detail", js),
        artifacts: opt(v, "artifacts", |a| {
            list(a)
                .iter()
                .map(|a| BuildArtifact {
                    target: opt(a, "target", js),
                    artifact_path: js(at(a, "artifactPath")),
                    ios_sdk: opt(a, "iosSdk", js),
                })
                .collect()
        }),
        phone_build: v.get("phoneBuild").map(|p| PhoneBuildRecord {
            platform: platform_of(at(p, "platform")),
            outcome: match text(at(p, "outcome")).as_str() {
                "built" => PhoneBuildOutcome::Built,
                "project" => PhoneBuildOutcome::Project,
                "failed" => PhoneBuildOutcome::Failed,
                _ => PhoneBuildOutcome::NotBuilt,
            },
            missing: None,
            why: None,
            simulator_sdk: None,
        }),
        ..PlayerBuildEvidence::default()
    }
}
fn artifact_of(v: &Value) -> MobileArtifact {
    MobileArtifact {
        platform: platform_of(at(v, "platform")),
        artifact_path: js(at(v, "artifactPath")),
        simulator_sdk: flag(at(v, "simulatorSdk")),
        chosen_platform: flag(at(v, "chosenPlatform")),
    }
}
fn artifact_value(a: &MobileArtifact) -> Value {
    obj(vec![
        ("platform", some(a.platform.as_str())),
        ("artifactPath", Some(s(a.artifact_path.clone()))),
        ("simulatorSdk", a.simulator_sdk.then_some(Value::Bool(true))),
        (
            "chosenPlatform",
            a.chosen_platform.then_some(Value::Bool(true)),
        ),
    ])
}
fn medium_name(m: &EvidenceMedium) -> Value {
    s(m.as_str())
}
fn binding_value(b: &InstallBinding) -> Value {
    obj(vec![
        ("kind", some(b.kind.as_str())),
        ("medium", Some(arr(b.medium.iter().map(medium_name)))),
        ("target", some(b.target.as_str())),
        ("artifactPath", Some(s(b.artifact_path.clone()))),
        ("processOwned", Some(Value::Bool(b.process_owned))),
        (
            "artifactBuiltInPlace",
            Some(Value::Bool(b.artifact_built_in_place)),
        ),
    ])
}
fn run_of(v: &Value) -> DeviceRunEvidence {
    DeviceRunEvidence {
        platform: platform_of(at(v, "platform")),
        artifact_path: js(at(v, "artifactPath")),
        status: match text(at(v, "status")).as_str() {
            "ran" => DeviceRunStatus::Ran,
            "defect" => DeviceRunStatus::Defect,
            "unverified" => DeviceRunStatus::Unverified,
            _ => DeviceRunStatus::NotTried,
        },
        detail: js(at(v, "detail")),
        target: opt(v, "target", js),
        target_kind: opt(v, "targetKind", js),
        on_simulator_export: opt(v, "onSimulatorExport", flag),
        chosen_platform: opt(v, "chosenPlatform", flag),
        simulator_sdk: opt(v, "simulatorSdk", flag),
        watched_seconds: opt(v, "watchedSeconds", to_number),
        screenshot: opt(v, "screenshot", js),
        lines: opt(v, "lines", |l| list(l).iter().map(js).collect()),
        note: opt(v, "note", js),
    }
}
fn run_value(r: &DeviceRunEvidence) -> Value {
    let strings = |l: &Vec<JsString>| arr(l.iter().cloned().map(Value::String));
    obj(vec![
        ("platform", some(r.platform.as_str())),
        ("artifactPath", Some(s(r.artifact_path.clone()))),
        ("status", some(r.status.as_str())),
        ("detail", Some(s(r.detail.clone()))),
        ("target", r.target.clone().map(Value::String)),
        ("targetKind", r.target_kind.clone().map(Value::String)),
        ("onSimulatorExport", r.on_simulator_export.map(Value::Bool)),
        ("chosenPlatform", r.chosen_platform.map(Value::Bool)),
        ("simulatorSdk", r.simulator_sdk.map(Value::Bool)),
        ("watchedSeconds", r.watched_seconds.map(num)),
        ("screenshot", r.screenshot.clone().map(Value::String)),
        ("lines", r.lines.as_ref().map(strings)),
        ("note", r.note.clone().map(Value::String)),
    ])
}

struct Installer {
    named: bool,
    answers: Vec<Value>,
    installs: Cell<usize>,
    source: Value,
    events: Events,
}

impl DeviceInstaller for Installer {
    fn names_a_device(&self) -> bool {
        self.named
    }
    fn install(
        &self,
        project_root: &str,
        artifact_path: &JsString,
        platform: MobilePlatform,
        run_id: &str,
    ) -> Task<Result<InstallAnswer, AppError>> {
        push(
            &self.events,
            arr([
                s("install"),
                s(project_root),
                s(artifact_path.clone()),
                s(platform.as_str()),
                s(run_id),
            ]),
        );
        let a = self.answers[self.installs.get()].clone();
        self.installs.set(self.installs.get() + 1);
        start(async move {
            if let Some(message) = a.get("throws") {
                return Err(AppError::new(text(message)));
            }
            Ok(InstallAnswer {
                content: js(at(&a, "content")),
                receipt: opt(&a, "receipt", js),
                unavailable: opt(&a, "unavailable", flag),
                note: opt(&a, "note", js),
            })
        })
    }
    fn simulator_export(&self, project_root: &str) -> Option<SimulatorExport> {
        if !matches!(self.source, Value::Object(_)) {
            return None;
        }
        push(&self.events, arr([s("export"), s(project_root)]));
        if let Some(reason) = self.source.get("unavailable") {
            return Some(SimulatorExport::Unavailable(js(reason)));
        }
        let source = self.source.clone();
        let events = self.events.clone();
        Some(SimulatorExport::Build(Rc::new(move |run_id: String| {
            push(&events, arr([s("build"), s(run_id.as_str())]));
            let source = source.clone();
            start(async move {
                match source.get("fails") {
                    Some(message) => Err(AppError::new(text(message))),
                    None => Ok(build_of(at(&source, "build"))),
                }
            })
        })))
    }
}

fn decision_of(v: &Value) -> Option<EvidenceDecision> {
    if !matches!(v, Value::Object(_)) {
        return None;
    }
    if !flag(at(v, "admitted")) {
        let refusal = match text(at(v, "refusal")).as_str() {
            "EVIDENCE_MISSING" => EvidenceRefusal::EvidenceMissing,
            "SOURCE_DIRTY" => EvidenceRefusal::SourceDirty,
            "ARTIFACT_MISMATCH" => EvidenceRefusal::ArtifactMismatch,
            _ => EvidenceRefusal::RunUnknown,
        };
        return Some(EvidenceDecision::Refused {
            refusal,
            detail: js(at(v, "detail")),
        });
    }
    Some(EvidenceDecision::Admitted {
        record_sha256: "a".repeat(64),
        record: Box::new(ProducerEvidence {
            run_id: "run".into(),
            kind: EvidenceKind::PlayerInstall,
            medium: EvidenceMedium::Simulator,
            revision: None,
            target: None,
            artifact_sha256: None,
            execution: ExecutionObservation {
                completed: true,
                exit_code: Some(0.0),
                timed_out: false,
            },
            sessions: None,
            session_count: None,
            payload: v.get("payload").and_then(Value::as_object).cloned(),
        }),
    })
}

fn stage(input: &Value) -> Outcome {
    let root = Root::new();
    std::fs::create_dir_all(root.0.join("project/Recordings")).unwrap();
    root.build(at(input, "files"));
    let dir = root.text();
    let input = rooted(input, &dir);
    let events: Events = Rc::default();
    mark();
    let installer = Rc::new(Installer {
        named: flag(at(&input, "namesADevice")),
        answers: list(at(&input, "answers")).to_vec(),
        installs: Cell::new(0),
        source: at(&input, "source").clone(),
        events: events.clone(),
    });
    let ticketed: Ticketed = {
        let events = events.clone();
        let decisions = list(at(&input, "decisions")).to_vec();
        let fails = at(&input, "ticketFails").clone();
        let tickets = Rc::new(Cell::new(0_usize));
        Rc::new(move |binding, work, on_decision| {
            let n = tickets.get();
            tickets.set(n + 1);
            let binding = match &binding {
                TicketRequest::Install(b) => binding_value(b),
                TicketRequest::SimulatorBuild => obj(vec![
                    ("kind", some("player-build")),
                    ("medium", some("builder")),
                    ("target", some("ios")),
                ]),
            };
            push(&events, arr([s("ticket"), binding]));
            let events = events.clone();
            let decision = decisions.get(n).and_then(decision_of);
            let failure = fails
                .get("at")
                .filter(|a| whole(a) == n)
                .map(|_| text(at(&fails, "message")));
            start(async move {
                if let Some(message) = failure {
                    return Err(AppError::new(message));
                }
                let got = work(format!("run-{n}")).await?;
                let receipt = got.receipt.map_or(Value::Null, Value::String);
                push(&events, arr([s("ran"), receipt]));
                if let Some(decision) = decision {
                    on_decision(decision);
                }
                Ok(got.value)
            })
        })
    };
    let params = DeviceStage {
        project_root: root.0.join("project").to_string_lossy().into_owned(),
        installer,
        artifacts: list(at(&input, "artifacts"))
            .iter()
            .map(artifact_of)
            .collect(),
        ticketed,
    };
    let out: Slot<Vec<DeviceRunEvidence>> = Rc::default();
    let slot = out.clone();
    sb_rt::run(async move {
        *slot.borrow_mut() = Some(start(run_device_stage(params)).await);
    })
    .unwrap();
    drain(&events);
    match out.take().unwrap() {
        Err(e) => e.into(),
        Ok(runs) => {
            let events = arr(events.borrow().iter().cloned());
            let got = obj(vec![
                ("runs", Some(arr(runs.iter().map(run_value)))),
                ("events", Some(events)),
            ]);
            Outcome::Ok(unrooted(&got, &dir))
        }
    }
}

// ---- one case ---------------------------------------------------------------------------------------
fn outcome<T>(result: Result<T, sb_js::JsError>, value: impl FnOnce(T) -> Value) -> Outcome {
    match result {
        Ok(v) => Outcome::Ok(value(v)),
        Err(e) => e.into(),
    }
}

fn run(case: &Case) -> Outcome {
    match dispatch(case) {
        Outcome::Ok(value) => Outcome::Ok(sorted(&value)),
        thrown => thrown,
    }
}

fn dispatch(case: &Case) -> Outcome {
    let input = list(&case.input);
    let arg = |i: usize| input.get(i).unwrap_or(&NULL);
    let text_arg = |i: usize| arg(i).as_str().cloned();
    let object_arg = |i: usize| matches!(arg(i), Value::Object(_)).then(|| arg(i));
    let runs_arg = |i: usize| {
        arg(i)
            .as_array()
            .map(|r| r.iter().map(run_of).collect::<Vec<_>>())
    };
    let words = |w: Option<JsString>| w.map_or(Value::Null, Value::String);
    match case.op.as_str() {
        "look" => outcome(extract_look_description(js(arg(0))), |l| look_value(&l)),
        "art" => outcome(
            art_direction_text(object_arg(0).map(look_of).as_ref(), text_arg(1).as_ref()),
            words,
        ),
        "media" => {
            let bytes: Option<Vec<u8>> = arg(1)
                .as_array()
                .map(|b| b.iter().map(|b| whole(b) as u8).collect());
            outcome(frame_media_type(&text(arg(0)), bytes.as_deref()), s)
        }
        "match" => outcome(parse_match_line(js(arg(0))), |m| {
            m.map_or(Value::Null, Value::Bool)
        }),
        "frame" => {
            let root = Root::new();
            root.build(arg(0));
            outcome(
                select_gameplay_frame(&root.text(), to_number(arg(1))),
                |f| unrooted(&selection_value(&f), &root.text()),
            )
        }
        "judge" => judge(arg(0)),
        "acceptance" => {
            let options =
                object_arg(2).map_or_else(AcceptanceOptions::default, |o| AcceptanceOptions {
                    unresolved: flag(at(o, "unresolved")),
                    bounces: opt(o, "bounces", to_number),
                });
            Outcome::Ok(acceptance_value(&visual_acceptance(
                &conformance_of(arg(0)),
                &selection_of(arg(1)),
                options,
            )))
        }
        "not-run" => Outcome::Ok(acceptance_value(&visual_acceptance_not_run(
            js(arg(0)),
            reason_of(arg(1)),
        ))),
        "words" => {
            let a = object_arg(0).map(acceptance_of);
            Outcome::Ok(arr([
                s(describe_visual_acceptance(a.as_ref())),
                s(render_visual_acceptance(a.as_ref())),
                words(visual_acceptance_caveat(a.as_ref())),
            ]))
        }
        "delivery" => {
            let verdicts: Vec<(Option<VisualAcceptance>, Option<JsString>)> = list(arg(0))
                .iter()
                .map(|m| {
                    (
                        opt(m, "visualVerdict", acceptance_of),
                        opt(m, "visualConformance", js),
                    )
                })
                .collect();
            let records: Vec<LookRecord> = verdicts
                .iter()
                .map(|(verdict, conformance)| LookRecord {
                    visual_verdict: verdict.as_ref(),
                    visual_conformance: conformance.as_ref(),
                })
                .collect();
            Outcome::Ok(s(delivery_visual_block(&records)))
        }
        "artifacts" => {
            let build = object_arg(1).map(build_of);
            outcome(
                device_artifacts_of(text_arg(0).as_ref(), build.as_ref()),
                |a| arr(a.iter().map(artifact_value)),
            )
        }
        "binding" => {
            let root = Root::new();
            root.build(arg(0));
            let named = flag(arg(1));
            let installer = Installer {
                named,
                answers: Vec::new(),
                installs: Cell::new(0),
                source: Value::Null,
                events: Rc::default(),
            };
            let path = js(&replaced(arg(3), "<root>", &root.text()));
            outcome(
                install_binding(&installer, platform_of(arg(2)), &path),
                |b| unrooted(&binding_value(&b), &root.text()),
            )
        }
        "report" => {
            let gdd = text_arg(0);
            let runs = runs_arg(1);
            let asked = text_arg(2).map(|t| t.to_string_lossy());
            let lines = device_report_lines(gdd.as_ref(), runs.as_deref());
            let answers = device_stage_answers(runs.as_deref(), asked.as_deref());
            match (lines, answers) {
                (Ok(lines), Ok(answers)) => Outcome::Ok(obj(vec![
                    ("lines", Some(arr(lines.into_iter().map(Value::String)))),
                    (
                        "proofs",
                        Some(arr(device_proofs(runs.as_deref())
                            .into_iter()
                            .map(Value::String))),
                    ),
                    ("clause", Some(s(device_defect_clause(runs.as_deref())))),
                    ("answers", Some(Value::Bool(answers))),
                ])),
                (Err(e), _) | (_, Err(e)) => e.into(),
            }
        }
        "one-line" => {
            let max = arg(1).as_number().map(|n| n as usize);
            outcome(one_line(&js(arg(0)), max), Value::String)
        }
        "stage" => stage(arg(0)),
        other => Outcome::error("unknown op", other),
    }
}

/// One replay at a time: the log ring is the process's.
fn alone(replay: impl FnOnce()) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    static LOGGER: OnceLock<()> = OnceLock::new();
    LOGGER.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("sb-view-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        create_logger("info", &dir.join("test.log").to_string_lossy()).unwrap();
    });
    replay();
}

fn check(path: &Path) {
    alone(|| {
        let mut cases = sb_replay::load_here(path).unwrap();
        // NTFS lists names without regard to their case, and the newest of several frames of one
        // time is the one listed first: what was recorded on Linux is not Windows' answer.
        if cfg!(windows) {
            cases.retain(|case| !(case.op == "frame" && listing_decides(case)));
        }
        assert!(!cases.is_empty());
        let report = sb_replay::replay(&cases, run);
        assert_eq!(report.failed, 0, "{}: {report}", path.display());
    });
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC2")
        .join(name)
}

/// Several frames carry the newest time, and their names sort differently without their case.
fn listing_decides(case: &Case) -> bool {
    let Outcome::Ok(expected) = &case.expect else {
        return false;
    };
    let Some(newest) = expected.get("capturedAtMs") else {
        return false;
    };
    let files = list(at(&list(&case.input)[0], "files"));
    let tied: Vec<String> = files
        .iter()
        .filter(|f| to_number(at(f, "at")) == to_number(newest))
        .map(|f| text(at(f, "path")))
        .filter(|p| {
            let low = p.to_lowercase();
            [".png", ".jpg", ".jpeg"].iter().any(|e| low.ends_with(e))
                && !p.split('/').any(|part| part == "device-install")
        })
        .collect();
    let (mut bytes, mut folded) = (tied.clone(), tied);
    bytes.sort_by_key(|p| p.split('/').map(str::to_owned).collect::<Vec<_>>());
    folded.sort_by_key(|p| p.split('/').map(str::to_uppercase).collect::<Vec<_>>());
    bytes != folded
}

#[test]
fn the_recorded_cases_match() {
    check(&fixture("cases-view.json"));
}

#[test]
fn the_held_out_cases_match() {
    let held = fixture("heldout-view.json");
    if held.exists() {
        check(&held);
    }
    if let Ok(more) = std::env::var("SB_HELD_OUT_VIEW") {
        check(Path::new(&more));
    }
}

#[test]
fn the_independent_checks_view_cases_match() {
    alone(|| check_acc2::replay("view ", run));
}
