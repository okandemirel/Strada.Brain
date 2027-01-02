//! Replays the cases recorded from the TypeScript original by
//! `rust/fixtures/sb-providers/W3-PRV1/record.ts`; the collaborators here are the script's. One
//! test, since the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::chat_scope::*;
use sb_providers::agents::providers::chatgpt_subscription_models::read_codex_cache_models;
use sb_providers::agents::providers::claude_model_catalog::*;
use sb_providers::agents::providers::codex_model_rejection::*;
use sb_providers::agents::providers::provider_error_status::*;
use sb_providers::agents::providers::reasoning_effort_rejection::*;
use sb_providers::agents::providers::selection::model_facts::*;
use sb_providers::agents::providers::selection::model_shape::*;
use sb_providers::agents::providers::selection::served_list::*;
use sb_providers::agents::providers::subscription_credential::*;
use sb_providers::agents::providers::tool_pairing::repair_conversation_tool_pairing;
use sb_providers::common::claude_cli_login::*;
use sb_providers::common::claude_subscription_auth::*;
use sb_providers::common::cli_process::*;
use sb_providers::common::openai_codex_login::*;
use sb_providers::common::openai_subscription_auth::*;
use sb_replay::{Case, Outcome, number, replay, to_number};
use sb_rt::{Task, run, sleep, start, use_virtual_time, yield_now};
use sb_sqlite::Db;

const T0: f64 = 1_800_000_000_000.0;

// ─── values ──────────────────────────────────────────────────────────────────

fn marker(v: &Value) -> Option<String> {
    let o = v.as_object()?;
    (o.len() == 1).then(|| o.get("$js")?.as_str().map(|s| s.to_string_lossy()))?
}

/// A fixture value as the original had it: `$js` objects back to what they stand for.
fn decode(v: &Value) -> Value {
    if let Some(kind) = marker(v) {
        return match kind.as_str() {
            "undefined" => Value::Undefined,
            _ => Value::Number(to_number(v)),
        };
    }
    match v {
        Value::Array(items) => Value::Array(items.iter().map(decode).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), decode(v)))
                .filter(|(_, v)| *v != Value::Undefined)
                .collect(),
        ),
        _ => v.clone(),
    }
}

/// Members that are `undefined` dropped and keys sorted, on both sides: which keys a result
/// has and what they hold is compared, not the order an object literal gave them.
fn normal(v: &Value) -> Value {
    match v {
        _ if marker(v).is_some() => v.clone(),
        Value::Number(n) => number(*n),
        Value::Array(items) => Value::Array(items.iter().map(normal).collect()),
        Value::Object(o) => {
            let mut kept: Vec<(JsString, Value)> = o
                .iter()
                .filter(|(_, v)| {
                    **v != Value::Undefined && marker(v).as_deref() != Some("undefined")
                })
                .map(|(k, v)| (k.clone(), normal(v)))
                .collect();
            kept.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            Value::Object(kept.into_iter().collect())
        }
        _ => v.clone(),
    }
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().collect())
}

fn arr(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn s(text: &str) -> Value {
    Value::from(text)
}

fn js(v: JsString) -> Value {
    Value::String(v)
}

fn opt<T>(v: Option<T>, f: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Undefined, f)
}

fn or_null<T>(v: Option<T>, f: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Null, f)
}

fn n(x: f64) -> Value {
    Value::Number(x)
}

fn b(x: bool) -> Value {
    Value::Bool(x)
}

fn text_at(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn js_at(v: &Value, key: &str) -> Option<JsString> {
    v.get(key).and_then(Value::as_str).cloned()
}

fn num_at(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_number)
}

fn bool_at(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

fn str_of(v: &Value) -> String {
    v.as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn list(v: &Value, key: &str) -> Vec<Value> {
    v.get(key)
        .and_then(Value::as_array)
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn thrown(e: &AppError) -> Value {
    obj(vec![("err", arr(vec![s(&e.name), s(&e.message)]))])
}

fn attempt(r: Result<Value, AppError>) -> Value {
    match r {
        Ok(v) => obj(vec![("ok", v)]),
        Err(e) => thrown(&e),
    }
}

fn outcome(r: Result<Value, AppError>) -> Outcome {
    match r {
        Ok(v) => Outcome::Ok(v),
        Err(e) => Outcome::error(e.name, e.message),
    }
}

fn js_error(e: sb_js::JsError) -> AppError {
    AppError {
        name: format!("{:?}", e.kind),
        ..AppError::new(e.message)
    }
}

type Events = Rc<RefCell<Vec<Value>>>;

fn push(events: &Events, v: Vec<Value>) {
    events.borrow_mut().push(arr(v));
}

async fn settle() {
    for _ in 0..60 {
        yield_now().await;
    }
}

/// Moves what was logged since the last mark into the trace.
struct Logs {
    marks: Cell<u64>,
}

impl Logs {
    fn mark(&self) -> String {
        format!("--mark {}", self.marks.get())
    }

    fn skip(&self) {
        self.marks.set(self.marks.get() + 1);
        sb_log::get_logger_safe()
            .debug(self.mark().as_str(), None)
            .unwrap();
    }

    fn drain(&self, events: &Events) {
        let all = sb_log::logger::get_log_ring_buffer();
        let mark = self.mark();
        let from = all
            .iter()
            .rposition(|e| e.message.to_string_lossy() == mark)
            .map_or(0, |i| i + 1);
        for entry in &all[from..] {
            push(
                events,
                vec![
                    s("log"),
                    s(&format!("{:?}", entry.level).to_lowercase()),
                    js(entry.message.clone()),
                    entry.meta.clone().map_or(Value::Undefined, |mut m| {
                        m.remove("service");
                        Value::Object(m)
                    }),
                ],
            );
        }
        self.skip();
    }
}

// ─── pure leaves ─────────────────────────────────────────────────────────────

fn effort_of(name: &str) -> ReasoningEffort {
    [
        ReasoningEffort::Minimal,
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
    ]
    .into_iter()
    .find(|e| e.as_str() == name)
    .unwrap()
}

fn served_model(m: ServedModel) -> Value {
    obj(vec![
        ("id", s(&m.id)),
        ("type", opt(m.r#type, |t| s(&t))),
        ("createdAt", opt(m.created_at, n)),
        ("contextWindow", opt(m.context_window, n)),
        ("maxOutput", opt(m.max_output, n)),
        ("status", opt(m.status, |t| s(&t))),
    ])
}

fn credential(v: &Value) -> SubscriptionCredentialFields {
    SubscriptionCredentialFields {
        api_key: text_at(v, "apiKey"),
        anthropic_auth_mode: (text_at(v, "anthropicAuthMode").as_deref()
            == Some("claude-subscription"))
        .then_some(AnthropicAuthMode::ClaudeSubscription),
        anthropic_auth_token: text_at(v, "anthropicAuthToken"),
        openai_auth_mode: (text_at(v, "openaiAuthMode").as_deref() == Some("chatgpt-subscription"))
            .then_some(OpenAiAuthMode::ChatgptSubscription),
        openai_chatgpt_auth_file: text_at(v, "openaiChatgptAuthFile"),
        openai_subscription_access_token: text_at(v, "openaiSubscriptionAccessToken"),
        openai_subscription_account_id: text_at(v, "openaiSubscriptionAccountId"),
    }
}

fn pure(op: &str, args: &[Value]) -> Result<Value, AppError> {
    let a = |i: usize| args.get(i).cloned().unwrap_or(Value::Undefined);
    let t = |i: usize| str_of(&a(i));
    let j = |i: usize| a(i).as_str().cloned();
    let row = |row: &ClaudeModelRow| {
        obj(vec![
            ("id", s(row.id)),
            ("provider", s(row.provider)),
            ("contextWindow", n(row.context_window)),
            ("maxOutputTokens", n(row.max_output_tokens)),
            ("inputPricePerMillion", n(row.input_price_per_million)),
            ("outputPricePerMillion", n(row.output_price_per_million)),
            ("supportsVision", b(row.supports_vision)),
            ("supportsThinking", b(row.supports_thinking)),
            ("supportsToolCalling", b(row.supports_tool_calling)),
            ("supportsStreaming", b(row.supports_streaming)),
        ])
    };
    Ok(match op {
        "httpStatus" => opt(
            http_status_of(a(0).as_number(), &t(1)).map_err(js_error)?,
            n,
        ),
        "reports" => {
            let codes: Vec<f64> = a(2)
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_number().unwrap())
                .collect();
            // An error that is not an object states no status.
            b(reports_http_status(a(0).as_number(), &t(1), &codes).map_err(js_error)?)
        }
        "unsupported" => b(model_unsupported(&t(0)).map_err(js_error)?),
        "rejection" => s(&codex_model_rejection_message(
            &t(0),
            a(1).as_number(),
            j(2).map(|d| d.to_string_lossy()).as_deref(),
        )),
        "probeFailure" => s(&codex_subscription_probe_failure_message()),
        "codexUnsupported" => b(codex_model_unsupported(&t(0)).map_err(js_error)?),
        "rawCodex" => b(is_raw_codex_model_rejection(&t(0)).map_err(js_error)?),
        "isEffort" => b(is_reasoning_effort_rejection(&t(0)).map_err(js_error)?),
        "recover" => or_null(
            recover_reasoning_effort(&t(0), effort_of(&t(1))).map_err(js_error)?,
            |e| s(e.as_str()),
        ),
        "listed" => arr(vec![
            b(is_listed_claude_model(&t(0))),
            n(claude_max_output_tokens(&t(0))),
        ]),
        "constants" => arr(vec![
            n(CLAUDE_NONSTREAMING_MAX_TOKENS),
            arr(CLAUDE_MODEL_CATALOG.iter().map(row).collect()),
            s(CODEX_CLI_FALLBACK_VERSION),
            s(RECOMMENDED_CODEX_MODEL),
            s(OPENAI_CHATGPT_AUTH_DEFAULT_FILE),
            arr(LOCAL_PROVIDERS.iter().map(|p| s(p)).collect()),
        ]),
        "price" => opt(evidenced_price(a(0).as_number(), &t(1), &t(2)), n),
        "feedId" => s(feed_model_id(&t(0), &t(1))),
        "sessionId" => s(&chat_session_id(&t(0))),
        "modelList" => arr(parse_model_list(&a(0))?
            .into_iter()
            .map(served_model)
            .collect()),
        "claudeModel" => served_model(claude_served_model(&a(0))?),
        "hasOpenAi" => b(has_open_ai_subscription_credential(&credential(&a(0)))),
        "hasClaude" => b(has_anthropic_subscription_credential(&credential(&a(0)))),
        "claims" => decode_jwt_claims(j(0).as_ref()).unwrap_or(Value::Null),
        "expiry" => or_null(decode_jwt_expiry_ms(&j(0).unwrap()), n),
        "hints" => arr(vec![
            s(&get_claude_install_hint(&t(0))),
            s(&get_codex_install_hint(&t(0))),
        ]),
        "names" => arr(vec![
            opt(http_status_of(None, &t(0)).map_err(js_error)?, n),
            // A plain `{ status, message }` is no `Error`: it reads as "[object Object]".
            b(names_response_format(a(1).as_number(), "[object Object]")?),
            b(names_response_format(None, &t(0))?),
            b(is_response_format_rejection(None, &t(0))?),
        ]),
        other => panic!("unknown op {other}"),
    })
}

// ─── tool pairing ────────────────────────────────────────────────────────────

fn block_in(v: &Value) -> MessageContent {
    if text_at(v, "type").as_deref() == Some("tool_result") {
        MessageContent::ToolResult {
            tool_use_id: text_at(v, "tool_use_id").unwrap().into(),
            content: js_at(v, "content").unwrap(),
            is_error: bool_at(v, "is_error"),
        }
    } else {
        MessageContent::Text {
            text: js_at(v, "text").unwrap(),
        }
    }
}

fn block_out(block: &MessageContent) -> Value {
    match block {
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => obj(vec![
            ("type", s("tool_result")),
            ("tool_use_id", tool_use_id.clone()),
            ("content", js(content.clone())),
            ("is_error", opt(*is_error, b)),
        ]),
        MessageContent::Text { text } => obj(vec![("type", s("text")), ("text", js(text.clone()))]),
        other => panic!("not drawn: {other:?}"),
    }
}

fn message_in(v: &Value) -> ConversationMessage {
    if text_at(v, "role").as_deref() == Some("assistant") {
        ConversationMessage::Assistant(AssistantMessage {
            content: js_at(v, "content").unwrap(),
            tool_calls: v.get("tool_calls").map(|calls| {
                calls
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| ToolCall {
                        id: text_at(c, "id").unwrap().into(),
                        name: text_at(c, "name").unwrap().into(),
                        input: c.get("input").unwrap().as_object().unwrap().clone().into(),
                        provider_metadata: None,
                    })
                    .collect()
            }),
            stop_reason: None,
        })
    } else {
        let content = v.get("content").unwrap();
        ConversationMessage::User(UserMessage {
            content: match content.as_array() {
                Some(blocks) => UserContent::Blocks(blocks.iter().map(block_in).collect()),
                None => UserContent::Text(content.as_str().unwrap().clone()),
            },
        })
    }
}

fn message_out(message: &ConversationMessage) -> Value {
    match message {
        ConversationMessage::User(user) => obj(vec![
            ("role", s("user")),
            (
                "content",
                match &user.content {
                    UserContent::Text(text) => js(text.clone()),
                    UserContent::Blocks(blocks) => arr(blocks.iter().map(block_out).collect()),
                },
            ),
        ]),
        ConversationMessage::Assistant(assistant) => obj(vec![
            ("role", s("assistant")),
            ("content", js(assistant.content.clone())),
            (
                "tool_calls",
                opt(assistant.tool_calls.as_ref(), |calls| {
                    arr(calls
                        .iter()
                        .map(|c| {
                            obj(vec![
                                ("id", c.id.clone()),
                                ("name", s(&c.name)),
                                ("input", c.input.clone()),
                            ])
                        })
                        .collect())
                }),
            ),
        ]),
    }
}

// ─── spawnSync ───────────────────────────────────────────────────────────────

struct ScriptedSync {
    result: Value,
    calls: RefCell<Vec<Value>>,
}

impl ScriptedSync {
    fn new(result: Value) -> Self {
        Self {
            result,
            calls: RefCell::default(),
        }
    }
}

impl SpawnSync for ScriptedSync {
    fn spawn_sync(
        &self,
        command: &str,
        args: &[&str],
        options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        let stdio = match options.stdio {
            SyncStdio::Ignore => s("ignore"),
            SyncStdio::Output => arr(vec![s("ignore"), s("pipe"), s("pipe")]),
            SyncStdio::Pipe => Value::Undefined,
        };
        self.calls.borrow_mut().push(arr(vec![
            s(command),
            arr(args.iter().map(|a| s(a)).collect()),
            obj(vec![
                ("stdio", stdio),
                (
                    "encoding",
                    if options.utf8 {
                        s("utf8")
                    } else {
                        Value::Undefined
                    },
                ),
                ("shell", opt(options.shell, b)),
                ("timeout", n(options.timeout)),
            ]),
        ]));
        if self.result.as_str().is_some() {
            return Err(AppError::new("ENOENT"));
        }
        Ok(SyncResult {
            status: num_at(&self.result, "status").map(|x| x as i32),
            stdout: text_at(&self.result, "stdout"),
            error: self.result.get("error").map(|e| SyncError {
                code: text_at(e, "code"),
                message: text_at(e, "message").unwrap(),
            }),
        })
    }
}

fn claude_auth(input: &Value) -> Value {
    let spawn = ScriptedSync::new(input.get("spawn").unwrap().clone());
    let env: Env = input
        .get("env")
        .and_then(Value::as_object)
        .unwrap()
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), str_of(v)))
        .collect();
    let result = inspect_claude_subscription_auth(InspectClaudeSubscriptionAuthOptions {
        auth_token: text_at(input, "authToken"),
        env: Some(&env),
        platform: text_at(input, "platform"),
        spawn_sync: Some(&spawn),
    })
    .map(|i| {
        obj(vec![
            ("ok", b(i.ok)),
            ("issue", opt(i.issue, |x| s(x.as_str()))),
            ("detail", s(&i.detail)),
            ("authToken", opt(i.auth_token, |t| s(&t))),
            ("loggedIn", opt(i.logged_in, b)),
            ("authMethod", opt(i.auth_method, js)),
            ("subscriptionType", opt(i.subscription_type, js)),
        ])
    });
    obj(vec![
        ("result", attempt(result)),
        ("calls", arr(spawn.calls.take())),
    ])
}

fn available(input: &Value) -> Value {
    let platform = text_at(input, "platform").unwrap();
    let spawn = ScriptedSync::new(input.get("result").unwrap().clone());
    let claude = is_claude_cli_available(&spawn, &platform);
    let codex = is_codex_cli_available(&spawn, &platform);
    arr(vec![b(claude), b(codex), arr(spawn.calls.take())])
}

// ─── files ───────────────────────────────────────────────────────────────────

struct Folder {
    root: sb_replay::TempDir,
}

impl Folder {
    fn new() -> Self {
        Self {
            root: sb_replay::TempDir::new().unwrap(),
        }
    }

    /// Canonical, as the recorder's is.
    fn path(&self) -> String {
        // Without the `\\?\` Windows answers with, as `realpathSync` has it.
        sb_log::node_fs::canonicalize(self.root.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }
}

fn replace_in(v: &Value, from: &str, to: &str) -> Value {
    let text = |t: &JsString| {
        let from: Vec<u16> = from.encode_utf16().collect();
        let mut out = Vec::new();
        let mut rest = t.units();
        while !rest.is_empty() {
            if rest.starts_with(&from) {
                out.extend(to.encode_utf16());
                rest = &rest[from.len()..];
            } else {
                out.push(rest[0]);
                rest = &rest[1..];
            }
        }
        JsString::from_units(out)
    };
    match v {
        Value::String(t) => Value::String(text(t)),
        Value::Array(items) => arr(items.iter().map(|i| replace_in(i, from, to)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), replace_in(v, from, to)))
                .collect(),
        ),
        _ => v.clone(),
    }
}

fn cli_version(input: &Value) -> Value {
    let folder = Folder::new();
    let dir = folder.path();
    let depth = num_at(input, "depth").unwrap() as usize;
    let nest: Vec<String> = (0..depth).map(|at| format!("n{at}")).collect();
    let under = |parts: &[String]| {
        parts
            .iter()
            .fold(PathBuf::from(&dir), |p, part| p.join(part))
    };
    fs::create_dir_all(under(&nest)).unwrap();
    let bin = under(&nest).join("codex");
    fs::write(&bin, "").unwrap();
    if bool_at(input, "link") == Some(true) {
        sb_log::node_fs::symlink(
            bin.to_str().unwrap(),
            Path::new(&dir).join("shim").to_str().unwrap(),
        )
        .unwrap();
    }
    for p in list(input, "packages") {
        let up = num_at(&p, "up").unwrap() as usize;
        fs::write(
            under(&nest[..depth - up.min(depth)]).join("package.json"),
            str_of(p.get("text").unwrap()),
        )
        .unwrap();
    }
    let spawn = ScriptedSync::new(replace_in(input.get("located").unwrap(), "<DIR>", &dir));
    let first = resolve_codex_cli_version(Some(&spawn), true);
    let second = if bool_at(input, "again") == Some(true) {
        let failing = ScriptedSync::new(obj(vec![("status", n(1.0))]));
        s(&resolve_codex_cli_version(
            Some(&failing),
            bool_at(input, "force").unwrap(),
        ))
    } else {
        Value::Null
    };
    // The original locates with `where` on Windows and `which` elsewhere, where these were
    // recorded: there, `where` is read as the recorded `which`.
    let calls = spawn.calls.take();
    let calls = if cfg!(windows) {
        calls
            .iter()
            .map(|call| replace_in(call, "where", "which"))
            .collect()
    } else {
        calls
    };
    replace_in(&arr(vec![s(&first), second, arr(calls)]), &dir, "<DIR>")
}

fn models(input: &Value) -> Value {
    let folder = Folder::new();
    let dir = folder.path();
    if let Some(content) = js_at(input, "content") {
        fs::write(
            format!("{dir}/models_cache.json"),
            content.to_string_lossy(),
        )
        .unwrap();
    }
    let found = read_codex_cache_models(Some(&format!("{dir}/auth.json")))
        .map(|slugs| arr(slugs.into_iter().map(js).collect()));
    as_recorded(replace_in(&attempt(found), &dir, "<DIR>"))
}

// ─── the CLI logins ──────────────────────────────────────────────────────────

struct FakeChild {
    n: usize,
    events: Events,
    listener: LoginListener,
    removed: RefCell<Vec<OutputStream>>,
}

fn stream_name(stream: OutputStream) -> &'static str {
    match stream {
        OutputStream::Stdout => "stdout",
        OutputStream::Stderr => "stderr",
    }
}

struct ChildHandle(Rc<FakeChild>);

impl LoginChild for ChildHandle {
    fn remove_data_listeners(&self, stream: OutputStream) {
        let child = &self.0;
        push(
            &child.events,
            vec![
                s("remove"),
                n(child.n as f64),
                s(stream_name(stream)),
                s("data"),
            ],
        );
        child.removed.borrow_mut().push(stream);
    }
    fn unref(&self) {
        push(&self.0.events, vec![s("unref"), n(self.0.n as f64)]);
    }
}

#[derive(Clone)]
struct FakeSpawn {
    events: Events,
    children: Rc<RefCell<Vec<Rc<FakeChild>>>>,
    throws: bool,
}

impl LoginSpawn for FakeSpawn {
    fn spawn(
        &self,
        command: &str,
        args: &[&str],
        options: LoginSpawnOptions,
        listener: LoginListener,
    ) -> Result<Rc<dyn LoginChild>, AppError> {
        push(
            &self.events,
            vec![
                s("spawn"),
                s(command),
                arr(args.iter().map(|a| s(a)).collect()),
                obj(vec![
                    ("detached", b(options.detached)),
                    ("stdio", arr(vec![s("ignore"), s("pipe"), s("pipe")])),
                    ("shell", b(options.shell)),
                ]),
            ],
        );
        if self.throws {
            return Err(AppError::new("spawn EACCES"));
        }
        let child = Rc::new(FakeChild {
            n: self.children.borrow().len(),
            events: self.events.clone(),
            listener,
            removed: RefCell::default(),
        });
        self.children.borrow_mut().push(child.clone());
        Ok(Rc::new(ChildHandle(child)))
    }
}

/// `"c*n"` is `c` repeated.
fn long(text: &str) -> String {
    match text.rsplit_once('*') {
        Some((c, count)) if !c.is_empty() && !c.contains('\n') => match count.parse::<usize>() {
            Ok(count) => c.repeat(count),
            Err(_) => text.to_owned(),
        },
        _ => text.to_owned(),
    }
}

async fn login_steps(which: String, steps: Vec<Value>) -> Value {
    use_virtual_time();
    let events: Events = Rc::default();
    let children: Rc<RefCell<Vec<Rc<FakeChild>>>> = Rc::default();
    let mut starts = 0;
    for step in steps {
        let child = num_at(&step, "child").map(|c| c as usize);
        let child = child.and_then(|c| children.borrow().get(c).cloned());
        match text_at(&step, "op").unwrap().as_str() {
            "start" => {
                let index = starts;
                starts += 1;
                let spawn: Rc<dyn LoginSpawn> = Rc::new(FakeSpawn {
                    events: events.clone(),
                    children: children.clone(),
                    throws: bool_at(&step, "throws").unwrap(),
                });
                let (seen, is_available) = (events.clone(), bool_at(&step, "available").unwrap());
                let is_available: Box<dyn FnOnce() -> bool> = Box::new(move || {
                    push(&seen, vec![s("available")]);
                    is_available
                });
                let (grace_ms, now_ms) = (num_at(&step, "graceMs"), num_at(&step, "nowMs"));
                let platform = text_at(&step, "platform");
                let into = events.clone();
                if which == "claude" {
                    let task = start_claude_login(StartClaudeLoginOptions {
                        spawn: Some(spawn),
                        is_available: Some(is_available),
                        grace_ms,
                        now_ms,
                        platform,
                    });
                    start(async move {
                        let r = task.await;
                        let value = obj(vec![
                            ("started", b(r.started)),
                            ("url", opt(r.url, |u| s(&u))),
                            ("error", opt(r.error, |u| s(&u))),
                        ]);
                        push(&into, vec![s("resolved"), n(f64::from(index)), value]);
                    });
                } else {
                    let task = start_codex_login(StartCodexLoginOptions {
                        spawn: Some(spawn),
                        is_available: Some(is_available),
                        grace_ms,
                        now_ms,
                        platform,
                    });
                    start(async move {
                        let r = task.await;
                        let value = obj(vec![
                            ("started", b(r.started)),
                            ("url", opt(r.url, js)),
                            ("error", opt(r.error, js)),
                        ]);
                        push(&into, vec![s("resolved"), n(f64::from(index)), value]);
                    });
                }
            }
            "data" => {
                if let Some(child) = child {
                    let stream = if text_at(&step, "stream").as_deref() == Some("stdout") {
                        OutputStream::Stdout
                    } else {
                        OutputStream::Stderr
                    };
                    let bytes = long(&text_at(&step, "text").unwrap()).into_bytes();
                    let from = num_at(&step, "from").unwrap() as usize;
                    let to = num_at(&step, "to").unwrap() as usize;
                    let gone = child.removed.borrow().contains(&stream);
                    if !gone {
                        (child.listener)(LoginEvent::Data(
                            stream,
                            bytes[from..to.max(from)].to_vec(),
                        ));
                    }
                }
            }
            "exit" => {
                if let Some(child) = child {
                    (child.listener)(LoginEvent::Exit(num_at(&step, "code").map(|c| c as i64)));
                }
            }
            "error" => {
                if let Some(child) = child {
                    (child.listener)(LoginEvent::Error(text_at(&step, "message").unwrap()));
                }
            }
            "advance" => sleep(num_at(&step, "ms").unwrap()).await,
            other => panic!("unknown step {other}"),
        }
        settle().await;
    }
    arr(events.take())
}

fn login(input: &Value) -> Value {
    let which = text_at(input, "which").unwrap();
    let steps = list(input, "steps");
    // The login in flight is the thread's: each case has its own.
    std::thread::spawn(move || run(login_steps(which, steps)).unwrap())
        .join()
        .unwrap()
}

// ─── the ChatGPT auth file ───────────────────────────────────────────────────

struct Answer {
    reply: Value,
    events: Events,
}

impl FetchResponse for Answer {
    fn ok(&self) -> bool {
        bool_at(&self.reply, "ok").unwrap()
    }
    fn status(&self) -> f64 {
        num_at(&self.reply, "status").unwrap()
    }
    fn json(&self) -> Task<Result<Value, AppError>> {
        push(&self.events, vec![s("json")]);
        let task = Task::pending();
        task.settle(match text_at(&self.reply, "jsonThrows") {
            Some(message) => Err(AppError::new(message)),
            None => Ok(self.reply.get("json").cloned().unwrap_or(Value::Undefined)),
        });
        task
    }
}

type Response = Task<Result<Rc<dyn FetchResponse>, AppError>>;

struct FakeFetch {
    events: Events,
    replies: RefCell<VecDeque<Value>>,
    waiting: RefCell<VecDeque<(Response, Value)>>,
}

impl FakeFetch {
    fn answer(&self) -> bool {
        let Some((task, reply)) = self.waiting.borrow_mut().pop_front() else {
            return false;
        };
        task.settle(match text_at(&reply, "throws") {
            Some(message) => Err(AppError::new(message)),
            None => Ok(Rc::new(Answer {
                reply,
                events: self.events.clone(),
            }) as Rc<dyn FetchResponse>),
        });
        true
    }
}

impl Fetch for FakeFetch {
    fn fetch(&self, request: FetchRequest) -> Response {
        push(
            &self.events,
            vec![
                s("fetch"),
                s(&request.url),
                s(request.method),
                arr(request
                    .headers
                    .iter()
                    .map(|(k, v)| arr(vec![s(k), s(v)]))
                    .collect()),
                s(&request.body),
            ],
        );
        let mut replies = self.replies.borrow_mut();
        let reply = if replies.len() > 1 {
            replies.pop_front().unwrap()
        } else {
            replies[0].clone()
        };
        let task = Task::pending();
        self.waiting.borrow_mut().push_back((task.clone(), reply));
        task
    }
}

fn folder_state(dir: &str) -> Value {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    arr(names
        .into_iter()
        .map(|name| {
            let path = format!("{dir}/{name}");
            let info = fs::metadata(&path).unwrap();
            if info.is_dir() {
                return arr(vec![s(&name), s("dir")]);
            }
            let bytes = fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            arr(vec![
                s(&name),
                s(&format!("{:o}", sb_log::node_fs::mode_of(&info) & 0o777)),
                n(bytes.len() as f64),
                s(&text),
            ])
        })
        .collect())
}

fn inspect_options(v: &Value) -> InspectOpenAiSubscriptionAuthOptions {
    InspectOpenAiSubscriptionAuthOptions {
        auth_file: text_at(v, "authFile"),
        access_token: js_at(v, "accessToken"),
        account_id: js_at(v, "accountId"),
        env: v.get("env").and_then(Value::as_object).map(|env| {
            env.iter()
                .map(|(k, v)| (k.to_string_lossy(), str_of(v)))
                .collect()
        }),
        // The original's `Date.now()` is pinned.
        now_ms: Some(num_at(v, "nowMs").unwrap_or(T0)),
        grace_ms: num_at(v, "graceMs"),
    }
}

fn inspection(i: OpenAiSubscriptionAuthInspection) -> Value {
    obj(vec![
        ("ok", b(i.ok)),
        ("authFile", s(&i.auth_file)),
        ("accessToken", opt(i.access_token, js)),
        ("accountId", i.account_id.unwrap_or(Value::Undefined)),
        ("expiresAt", opt(i.expires_at, |t| s(&t))),
        ("issue", opt(i.issue, |x| s(x.as_str()))),
        ("detail", s(&i.detail)),
    ])
}

fn refresh_result(r: OpenAiSubscriptionRefreshResult) -> Value {
    obj(vec![
        ("ok", b(r.ok)),
        ("rotatedRefreshToken", opt(r.rotated_refresh_token, b)),
        ("error", opt(r.error, |e| s(&e))),
    ])
}

/// `path.join` writes the system's separator; the cases were recorded with `/`.
fn as_recorded(shown: Value) -> Value {
    if cfg!(windows) {
        replace_in(&shown, "<DIR>\\", "<DIR>/")
    } else {
        shown
    }
}

async fn openai_steps(input: Value, dir: String) -> Value {
    // The cases name the file both as `~/auth.json` and as `<DIR>/auth.json`, and refreshes are
    // shared by the path's text: on Windows the second is written as `path.join` writes the
    // first.
    let input = if cfg!(windows) {
        replace_in(&input, "<DIR>/", "<DIR>\\")
    } else {
        input
    };
    let concrete = replace_in(&input, "<DIR>", &dir);
    let file = format!("{dir}/auth.json");
    let events: Events = Rc::default();
    if let Some(content) = js_at(&concrete, "file") {
        fs::write(&file, content.to_string_lossy()).unwrap();
        sb_log::node_fs::set_mode(&file, 0o644).unwrap();
    }
    if bool_at(&concrete, "tmpIsDir") == Some(true) {
        fs::create_dir(format!("{file}.strada-refresh-tmp")).unwrap();
    }
    if bool_at(&concrete, "fileIsDir") == Some(true) {
        fs::create_dir(&file).unwrap();
    }
    let fetch = Rc::new(FakeFetch {
        events: events.clone(),
        replies: RefCell::new(list(&concrete, "replies").into()),
        waiting: RefCell::default(),
    });
    let mut written = None;
    let mut files = |events: &Events| {
        let held = folder_state(&dir);
        if written.as_ref() != Some(&held) {
            push(events, vec![s("files"), held.clone()]);
        }
        written = Some(held);
    };
    for (call, step) in list(&concrete, "steps").into_iter().enumerate() {
        let op = text_at(&step, "op").unwrap();
        // `answer` takes a number in the recorder's count too.
        let tag = format!("{op}{call}");
        let options = step.get("options").cloned().unwrap_or(Value::Undefined);
        match op.as_str() {
            "inspect" => {
                let found =
                    inspect_open_ai_subscription_auth(&inspect_options(&options)).map(inspection);
                push(&events, vec![s(&tag), attempt(found)]);
            }
            "ensure" => {
                let task = start(ensure_open_ai_subscription_auth(
                    inspect_options(&options),
                    fetch.clone(),
                ));
                let into = events.clone();
                start(async move {
                    match task.await {
                        Ok(v) => push(&into, vec![s(&tag), s("ok"), inspection(v)]),
                        Err(e) => push(&into, vec![s(&tag), s("err"), s(&e.name), s(&e.message)]),
                    }
                });
            }
            "refresh" => {
                let given = inspect_options(&options);
                let task = refresh_open_ai_subscription_token(RefreshOptions {
                    auth_file: given.auth_file,
                    env: given.env,
                    fetch: fetch.clone(),
                    now_ms: given.now_ms,
                });
                let into = events.clone();
                start(async move {
                    match task.await {
                        Ok(v) => push(&into, vec![s(&tag), s("ok"), refresh_result(v)]),
                        Err(e) => push(&into, vec![s(&tag), s("err"), s(&e.name), s(&e.message)]),
                    }
                });
            }
            "answer" => {
                fetch.answer();
            }
            "secret" => {
                let fields = step.get("credential").map(credential);
                let secret = seat_credential_secret(
                    &text_at(&step, "name").unwrap(),
                    fields.as_ref(),
                    text_at(&step, "apiKey").as_deref(),
                )
                .map(|secret| opt(secret, js));
                push(&events, vec![s(&tag), attempt(secret)]);
            }
            other => panic!("unknown step {other}"),
        }
        settle().await;
        files(&events);
    }
    while fetch.answer() {
        settle().await;
    }
    files(&events);
    let events = replace_in(&arr(events.take()), &dir, "<DIR>");
    as_recorded(events)
}

fn openai(input: &Value) -> Value {
    let folder = Folder::new();
    run(openai_steps(input.clone(), folder.path())).unwrap()
}

// ─── model facts ─────────────────────────────────────────────────────────────

fn facts_in(row: &Value) -> ModelFacts {
    ModelFacts {
        context_window: num_at(row, "contextWindow"),
        max_output_tokens: num_at(row, "maxOutputTokens"),
        input_price_per_million: num_at(row, "inputPricePerMillion"),
        output_price_per_million: num_at(row, "outputPricePerMillion"),
        supports_vision: bool_at(row, "supportsVision"),
        supports_tool_calling: bool_at(row, "supportsToolCalling"),
        supports_thinking: bool_at(row, "supportsThinking"),
        reasoning_efforts: row.get("reasoningEfforts").cloned(),
        release_date: text_at(row, "releaseDate"),
        status: text_at(row, "status"),
    }
}

fn facts_out(f: ModelFacts) -> Value {
    obj(vec![
        ("contextWindow", opt(f.context_window, n)),
        ("maxOutputTokens", opt(f.max_output_tokens, n)),
        ("inputPricePerMillion", opt(f.input_price_per_million, n)),
        ("outputPricePerMillion", opt(f.output_price_per_million, n)),
        ("supportsVision", opt(f.supports_vision, b)),
        ("supportsToolCalling", opt(f.supports_tool_calling, b)),
        ("supportsThinking", opt(f.supports_thinking, b)),
        (
            "reasoningEfforts",
            f.reasoning_efforts.unwrap_or(Value::Undefined),
        ),
        ("releaseDate", opt(f.release_date, |t| s(&t))),
        ("status", opt(f.status, |t| s(&t))),
    ])
}

fn facts(steps: &Value, db: &Db, logs: &Logs) -> Value {
    let folder = Folder::new();
    let handle = db.open(&format!("{}/f.db", folder.path())).unwrap();
    let mut store = ModelFactsStore::new();
    let events: Events = Rc::default();
    let database = |e: sb_sqlite::DbError| AppError {
        name: e.name().to_owned(),
        ..AppError::new(e.message())
    };
    logs.skip();
    for step in steps.as_array().unwrap() {
        match text_at(step, "op").unwrap().as_str() {
            "attach" => {
                let done = store.attach(db.clone(), handle.clone());
                logs.drain(&events);
                events
                    .borrow_mut()
                    .push(attempt(done.map(|()| Value::Undefined).map_err(database)));
            }
            "replace" => {
                let source = match text_at(step, "source").unwrap().as_str() {
                    "models.dev" => FeedSource::ModelsDev,
                    _ => FeedSource::Litellm,
                };
                let rows: Vec<ModelFactRow> = list(step, "rows")
                    .iter()
                    .map(|row| ModelFactRow {
                        feed_provider: text_at(row, "feedProvider").unwrap(),
                        model: text_at(row, "model").unwrap(),
                        facts: facts_in(row),
                    })
                    .collect();
                store.replace(source, &rows);
                logs.drain(&events);
                events
                    .borrow_mut()
                    .push(obj(vec![("ok", Value::Undefined)]));
            }
            "get" => {
                let found = store.get(
                    &text_at(step, "provider").unwrap(),
                    &text_at(step, "model").unwrap(),
                );
                push(&events, vec![s("get"), or_null(found, facts_out)]);
            }
            "sql" => {
                let sql = text_at(step, "sql").unwrap();
                let done = db.with(&handle, move |c| sb_sqlite::exec(c, &sql));
                events
                    .borrow_mut()
                    .push(attempt(done.map(|()| Value::Undefined).map_err(database)));
            }
            "detach" => store.detach(),
            "reopen" => store = ModelFactsStore::new(),
            other => panic!("unknown step {other}"),
        }
        let rows = db
            .with(&handle, |c| {
                sb_sqlite::all(c, "SELECT * FROM model_facts", &[])
            })
            .map(|rows| arr(rows.into_iter().map(Value::Object).collect()))
            .map_err(database);
        push(
            &events,
            vec![s("state"), b(store.is_empty()), attempt(rows)],
        );
    }
    db.close(&handle).unwrap();
    arr(events.take())
}

// ─── model shape ─────────────────────────────────────────────────────────────

fn caps_in(v: &Value) -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens: num_at(v, "maxTokens").unwrap(),
        streaming: bool_at(v, "streaming").unwrap(),
        structured_streaming: bool_at(v, "structuredStreaming").unwrap(),
        tool_calling: bool_at(v, "toolCalling").unwrap(),
        vision: bool_at(v, "vision").unwrap(),
        system_prompt: bool_at(v, "systemPrompt").unwrap(),
        context_window: num_at(v, "contextWindow"),
        thinking_supported: bool_at(v, "thinkingSupported"),
        structured_output: bool_at(v, "structuredOutput"),
        reasoning_effort: text_at(v, "reasoningEffort").map(|e| effort_of(&e)),
        first_response_timeout_ms: None,
        special_features: v
            .get("specialFeatures")
            .and_then(Value::as_array)
            .map(|f| f.iter().map(str_of).collect()),
    }
}

fn caps_out(c: ProviderCapabilities) -> Value {
    obj(vec![
        ("maxTokens", n(c.max_tokens)),
        ("streaming", b(c.streaming)),
        ("structuredStreaming", b(c.structured_streaming)),
        ("toolCalling", b(c.tool_calling)),
        ("vision", b(c.vision)),
        ("systemPrompt", b(c.system_prompt)),
        ("contextWindow", opt(c.context_window, n)),
        ("thinkingSupported", opt(c.thinking_supported, b)),
        ("structuredOutput", opt(c.structured_output, b)),
        (
            "reasoningEffort",
            opt(c.reasoning_effort, |e| s(e.as_str())),
        ),
        (
            "specialFeatures",
            opt(c.special_features, |f| {
                arr(f.iter().map(|x| s(x)).collect())
            }),
        ),
    ])
}

fn shape_in(v: &Value) -> ModelShapeFacts {
    ModelShapeFacts {
        context_window: num_at(v, "contextWindow"),
        max_output_tokens: num_at(v, "maxOutputTokens"),
        supports_vision: bool_at(v, "supportsVision"),
        reasoning_efforts: v.get("reasoningEfforts").cloned(),
        release_date: text_at(v, "releaseDate"),
        structured_output: bool_at(v, "structuredOutput"),
    }
}

fn table_lookup(events: &Events, name: &'static str, table: Value) -> ModelShapeLookup {
    let events = events.clone();
    Rc::new(move |seat, model| {
        push(&events, vec![s(name), s(seat), s(model)]);
        table.get(seat).map(shape_in)
    })
}

fn shape(steps: &Value) -> Value {
    let events: Events = Rc::default();
    let mut providers: Vec<Rc<CapabilityCell>> = Vec::new();
    let mut removers: Vec<Remove> = Vec::new();
    for step in steps.as_array().unwrap() {
        let op = text_at(step, "op").unwrap();
        let index = num_at(step, "provider")
            .map(|i| i as usize)
            .filter(|_| op != "provider");
        let provider = index.and_then(|i| providers.get(i).cloned());
        let result: Result<Value, AppError> = (|| {
            Ok(match op.as_str() {
                "lookup" => {
                    let table = step.get("table").unwrap().clone();
                    removers.push(install_model_shape_lookup(table_lookup(
                        &events, "lookup", table,
                    )));
                    Value::Undefined
                }
                "limits" => {
                    let table = step.get("table").unwrap().clone();
                    removers.push(install_served_limits(table_lookup(
                        &events, "limits", table,
                    )));
                    Value::Undefined
                }
                "probed" => {
                    let table = step.get("table").unwrap().clone();
                    let (asked, refused) = (events.clone(), events.clone());
                    removers.push(install_probed_shape(
                        Rc::new(move |seat, model| {
                            push(&asked, vec![s("probed"), s(seat), s(model)]);
                            bool_at(&table, seat)
                        }),
                        Rc::new(move |seat, model| {
                            push(&refused, vec![s("onRefused"), s(seat), s(model)]);
                            Ok(())
                        }),
                    ));
                    Value::Undefined
                }
                "remove" => {
                    if let Some(remove) = removers.get(num_at(step, "which").unwrap() as usize) {
                        remove();
                    }
                    Value::Undefined
                }
                "provider" => {
                    providers.push(Rc::new(CapabilityCell::new(caps_in(
                        step.get("declared").unwrap(),
                    ))));
                    Value::Undefined
                }
                "overlay" => {
                    if let Some(p) = &provider {
                        let seat = text_at(step, "seat").unwrap();
                        overlay_model_shape(
                            p,
                            &seat,
                            &format!("{seat}-model"),
                            bool_at(step, "capFromFacts").unwrap(),
                        )?;
                    }
                    Value::Undefined
                }
                "assign" => {
                    if let Some(p) = &provider {
                        p.assign(caps_in(step.get("declared").unwrap()));
                    }
                    Value::Undefined
                }
                "force" => {
                    if let Some(p) = &provider {
                        force_response_format(p)?;
                    }
                    Value::Undefined
                }
                "refused" => {
                    if let Some(p) = &provider {
                        push(&events, vec![s("was"), b(was_response_format_refused(p))]);
                        note_response_format_refused(p)?;
                        push(&events, vec![s("was"), b(was_response_format_refused(p))]);
                    }
                    Value::Undefined
                }
                "chain" => {
                    if let Some(p) = &provider {
                        let chain = Rc::new(CapabilityCell::new(p.read()?));
                        let members = list(step, "members")
                            .iter()
                            .map(|m| providers[m.as_number().unwrap() as usize].clone())
                            .collect();
                        chain_capabilities(&chain, members)?;
                        providers[index.unwrap()] = chain;
                    }
                    Value::Undefined
                }
                "read" => match &provider {
                    Some(p) => caps_out(p.read()?),
                    None => Value::Undefined,
                },
                "shape" => {
                    let facts = step
                        .get("facts")
                        .filter(|f| **f != Value::Null)
                        .map(shape_in);
                    caps_out(shape_capabilities(
                        &caps_in(step.get("declared").unwrap()),
                        facts.as_ref(),
                        bool_at(step, "capFromFacts").unwrap(),
                        bool_at(step, "probed"),
                    )?)
                }
                other => panic!("unknown step {other}"),
            })
        })();
        events.borrow_mut().push(attempt(result));
    }
    for remove in removers {
        remove();
    }
    arr(events.take())
}

// ─── served lists ────────────────────────────────────────────────────────────

struct Listing {
    seat: String,
    plan: Value,
    events: Events,
    logs: Rc<Logs>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Listing {
    fn name(&self) -> String {
        self.seat.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        unreachable!("a list is all that is asked")
    }
    fn list_served_models(
        &self,
    ) -> Option<sb_contracts::LocalFuture<'_, Result<Vec<ServedModel>, AppError>>> {
        if text_at(&self.plan, "provider").as_deref() == Some("noList") {
            return None;
        }
        Some(Box::pin(async move {
            self.logs.drain(&self.events);
            push(&self.events, vec![s("list"), s(&self.seat)]);
            for _ in 0..num_at(&self.plan, "ticks").unwrap() as usize {
                yield_now().await;
            }
            self.logs.drain(&self.events);
            push(&self.events, vec![s("listed"), s(&self.seat)]);
            let result = self.plan.get("result").unwrap();
            if let Some(message) = text_at(result, "fail") {
                return Err(AppError::new(message));
            }
            Ok(list(result, "models")
                .iter()
                .map(|id| ServedModel {
                    id: str_of(id),
                    r#type: None,
                    created_at: None,
                    context_window: None,
                    max_output: None,
                    status: None,
                })
                .collect())
        }))
    }
}

fn served(input: &Value, logs: Rc<Logs>) -> Value {
    let seats: Vec<String> = list(input, "seats").iter().map(str_of).collect();
    let plan = input.get("plan").unwrap().clone();
    logs.skip();
    run(async move {
        let events: Events = Rc::default();
        let (seen, log, plans) = (events.clone(), logs.clone(), plan.clone());
        let provider_for: ProviderFor = Rc::new(move |seat| {
            log.drain(&seen);
            push(&seen, vec![s("providerFor"), s(seat)]);
            let p = plans.get(seat).unwrap().clone();
            Ok(match text_at(&p, "provider").unwrap().as_str() {
                "throws" => return Err(AppError::new(format!("no seat {seat}"))),
                "none" => None,
                _ => Some(Rc::new(Listing {
                    seat: seat.to_owned(),
                    plan: p,
                    events: seen.clone(),
                    logs: log.clone(),
                }) as Rc<dyn IAIProvider>),
            })
        });
        let due = events.clone();
        let loaded = start(async move {
            load_served_lists(&seats, provider_for, |seat| {
                push(&due, vec![s("isDue"), s(seat)]);
                bool_at(plan.get(seat).unwrap(), "due").unwrap()
            })
            .await
        })
        .await;
        logs.drain(&events);
        let result = arr(loaded
            .into_iter()
            .map(|p| {
                obj(vec![
                    ("name", s(&p.name)),
                    (
                        "models",
                        arr(p
                            .models
                            .into_iter()
                            .map(|m| match m {
                                sb_providers::agents::providers::provider_model_catalog::LoadedModel::Served(m) => served_model(m),
                                other => panic!("a seat lists models: {other:?}"),
                            })
                            .collect()),
                    ),
                ])
            })
            .collect());
        arr(vec![arr(events.take()), result])
    })
    .unwrap()
}

// ─── chat scope ──────────────────────────────────────────────────────────────

struct Ctx(String);

impl ChatContext for Ctx {
    fn chat_id(&self) -> &str {
        &self.0
    }
}

fn walk(node: &Value, storages: &[ChatScopedStorage<Ctx>; 2], events: &Events) {
    let look = || {
        let store = |i: usize| or_null(storages[i].get_store(), |c| s(&c.0));
        push(
            events,
            vec![or_null(current_chat_id(), |c| s(&c)), store(0), store(1)],
        );
    };
    let inside = || {
        look();
        for child in list(node, "inner") {
            walk(&child, storages, events);
        }
        look();
    };
    let chat = text_at(node, "chat").unwrap();
    match text_at(node, "kind").unwrap().as_str() {
        "scope" => with_chat_scope(&chat, inside),
        "store0" => storages[0].run(Ctx(chat), inside),
        _ => storages[1].run(Ctx(chat), inside),
    }
}

fn chat_scope(tree: &Value) -> Value {
    let storages = [ChatScopedStorage::new(), ChatScopedStorage::new()];
    let events: Events = Rc::default();
    for node in tree.as_array().unwrap() {
        walk(node, &storages, &events);
    }
    push(
        &events,
        vec![
            or_null(current_chat_id(), |c| s(&c)),
            Value::Null,
            Value::Null,
        ],
    );
    arr(events.take())
}

// ─── the replay ──────────────────────────────────────────────────────────────

/// The recorded file modes as Node reads them back on Windows.
fn windows_modes(v: &Value) -> Value {
    match v {
        Value::String(t) if matches!(t.to_string_lossy().as_str(), "600" | "644") => s("666"),
        Value::Array(items) => arr(items.iter().map(windows_modes).collect()),
        Value::Object(o) => {
            let mut out = o.clone();
            for (key, x) in o.iter() {
                out.insert(key.clone(), windows_modes(x));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn replay_file(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/W3-PRV1")
        .join(name);
    let mut cases = sb_replay::load(&path).unwrap();
    for case in &mut cases {
        if let Outcome::Ok(value) = &case.expect {
            let value = normal(value);
            // Windows knows no mode bits: Node says 666 of every file that can be written.
            let value = if cfg!(windows) && case.op == "openai" {
                windows_modes(&value)
            } else {
                value
            };
            case.expect = Outcome::Ok(value);
        }
    }
    let db = Db::spawn().unwrap();
    let logs = Rc::new(Logs {
        marks: Cell::new(0),
    });
    let run_case = |case: &Case| {
        let input = decode(&case.input);
        let result = match case.op.as_str() {
            "pairing" => {
                let history: Vec<ConversationMessage> =
                    input.as_array().unwrap().iter().map(message_in).collect();
                Ok(arr(repair_conversation_tool_pairing(&history)
                    .iter()
                    .map(message_out)
                    .collect()))
            }
            "claudeAuth" => Ok(claude_auth(&input)),
            "available" => Ok(available(&input)),
            "cliVersion" => Ok(cli_version(&input)),
            "login" => Ok(login(&input)),
            "openai" => Ok(openai(&input)),
            "models" => Ok(models(&input)),
            "facts" => Ok(facts(&input, &db, &logs)),
            "shape" => Ok(shape(&input)),
            "served" => Ok(served(&input, logs.clone())),
            "chatScope" => Ok(chat_scope(&input)),
            op => {
                // The arguments as given: an `undefined` among them keeps its place.
                pure(op, input.as_array().unwrap())
            }
        };
        match outcome(result) {
            Outcome::Ok(value) => Outcome::Ok(normal(&value)),
            thrown => thrown,
        }
    };
    let report = replay(&cases, run_case);
    assert!(!cases.is_empty() && report.failed == 0, "{name}: {report}");
}

#[test]
fn the_recorded_cases_replay() {
    let home = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &home.join("replay.log")).unwrap();
    replay_file("cases.json");
    replay_file("heldout.json");
}
