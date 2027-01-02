//! `scripts/ci/live-verify-providers.mjs`: three real calls to OpenCode through the project's
//! own provider class.

use std::cell::Cell;
use std::fs;
use std::io::{self, Write};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, ProviderResponse, StreamCallback,
    ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions, supports_streaming,
};
use sb_js::json::{Object, Value, stringify};
use sb_js::number::number_to_string;
use sb_js::whatwg_url::parse_url;
use sb_js::{JsString, Regex, len16, path};
use sb_log::runtime_paths::Env;
use sb_net::common::env_proxy::{EnvProxySetup, install_env_proxy};
use sb_providers::agents::providers::model_intelligence::hardcoded_models;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, create_provider, provider_preset,
};
use sb_rt::AbortSignal;

use crate::scripts::support::{exists, fs_error, make_temp, remove_all, uncaught};

const REQUIRED_DIST: [&str; 5] = [
    "agents/providers/provider-registry.js",
    "agents/providers/provider.interface.js",
    "agents/providers/model-intelligence.js",
    "utils/logger.js",
    "common/env-proxy.js",
];

const NAME: &str = "opencode";
const LABEL: &str = "OpenCode";
const KEY_ENV: &str = "OPENCODE_API_KEY";
const MODEL_ENV: &str = "OPENCODE_DEFAULT_MODEL";
const BASE_URL_ENV: &str = "OPENCODE_BASE_URL";

/// Output cap per call.
pub const MAX_TOKENS: f64 = 1024.0;
pub const CALL_TIMEOUT_MS: f64 = 120_000.0;

/// The `process.version` of the Node this was ported from.
const NODE_VERSION: &str = "v26.15.0";

pub const PROVIDER_CHECKS: [(&str, &str); 3] = [
    ("completion", "Completion (non-streaming)"),
    ("stream", "Streamed completion"),
    ("tool", "Tool-call round trip"),
];

const PROBE_TOOL_NAME: &str = "get_verification_code";

const SYSTEM_PROMPT: &str = "You are a connectivity probe for an automated test. Follow the instruction exactly and keep every reply minimal.";

fn probe_tool() -> ToolDefinition {
    let mut label = Object::new();
    label.insert("type", Value::from("string"));
    label.insert("description", Value::from("Which code to return."));
    let mut properties = Object::new();
    properties.insert("label", Value::Object(label));
    let mut schema = Object::new();
    schema.insert("type", Value::from("object"));
    schema.insert("properties", Value::Object(properties));
    schema.insert("required", Value::Array(vec![Value::from("label")]));
    ToolDefinition {
        name: PROBE_TOOL_NAME.to_owned(),
        description: "Returns the verification code for a label.".to_owned(),
        input_schema: schema,
    }
}

fn replaced(source: &str, flags: &str, text: &str, with: &str) -> String {
    Regex::new(source, flags)
        .and_then(|mut re| re.replace(text, with))
        // A text too large for the engine is left out rather than printed unredacted.
        .unwrap_or_default()
}

/// `text` with every secret value removed, raw or URL-encoded, and with the values of
/// authorization-style headers and `key=` query parameters removed whatever they hold.
#[must_use]
pub fn redact_text(text: &str, secrets: &[String]) -> String {
    let mut unique: Vec<&String> = Vec::new();
    for secret in secrets {
        if len16(secret) >= 6 && !unique.contains(&secret) {
            unique.push(secret);
        }
    }
    let mut values = Vec::new();
    for secret in unique {
        values.push(secret.clone());
        if let Ok(encoded) = sb_js::uri::encode_uri_component(&secret.as_str().into()) {
            values.push(encoded);
        }
    }
    values.sort_by_key(|value| std::cmp::Reverse(len16(value)));
    let mut out = text.to_owned();
    for value in &values {
        out = out.replace(value.as_str(), "[REDACTED]");
    }
    let out = replaced(
        r"\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]+",
        "giu",
        &out,
        "$1 [REDACTED]",
    );
    let out = replaced(
        r#"\b(authorization|proxy-authorization|x-api-key|api-key|x-goog-api-key)(["']?\s*[:=]\s*["']?)(?!Bearer\b|Basic\b)[^\s"',;}]+"#,
        "giu",
        &out,
        "$1$2[REDACTED]",
    );
    replaced(
        r#"([?&](?:api_?key|key|token)=)[^&\s"']+"#,
        "giu",
        &out,
        "$1[REDACTED]",
    )
}

/// A stream whose every write passes through [`redact_text`].
pub struct Redacting<W> {
    inner: W,
    secrets: Vec<String>,
}

impl<W: Write> Redacting<W> {
    pub fn new(inner: W, secrets: Vec<String>) -> Self {
        Self { inner, secrets }
    }
}

impl<W: Write> Write for Redacting<W> {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        let redacted = redact_text(&String::from_utf8_lossy(chunk), &self.secrets);
        self.inner.write_all(redacted.as_bytes())?;
        Ok(chunk.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// `env[name]`, trimmed, when it holds more than white space.
fn env_value<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name)
        .map(|value| sb_js::trim(value))
        .filter(|value| !value.is_empty())
}

/// What [`choose_model`] reads of a catalog entry.
#[derive(Clone, Debug, Default)]
pub struct CatalogEntry {
    pub id: String,
    pub provider: String,
    pub supports_tool_calling: bool,
    pub supports_streaming: bool,
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
}

/// The model the checks run on and why: the operator's override, else the cheapest OpenCode
/// model the catalog prices, else the preset default.
///
/// # Errors
///
/// When there is none of the three.
pub fn choose_model(
    env: &Env,
    catalog: &[CatalogEntry],
    default_model: Option<&str>,
) -> Result<(String, String), String> {
    if let Some(model) = env_value(env, MODEL_ENV) {
        return Ok((model.to_owned(), format!("{MODEL_ENV} override")));
    }
    let mut priced: Vec<(f64, &CatalogEntry, f64, f64)> = catalog
        .iter()
        .filter(|e| e.provider == NAME && e.supports_tool_calling && e.supports_streaming)
        .filter_map(|e| {
            let (input, output) = (e.input_price_per_million?, e.output_price_per_million?);
            Some((input + output, e, input, output))
        })
        .collect();
    // Stable: a tie stays in catalog order.
    priced.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    if let Some((_, cheapest, input, output)) = priced.first() {
        let bare = cheapest
            .id
            .strip_prefix("opencode/")
            .unwrap_or(&cheapest.id);
        return Ok((
            bare.to_owned(),
            format!(
                "cheapest OpenCode model in the project's catalog (${}/${} per 1M in/out)",
                number_to_string(*input),
                number_to_string(*output)
            ),
        ));
    }
    match default_model.filter(|m| !m.is_empty()) {
        Some(model) => Ok((model.to_owned(), "the registry preset's default".to_owned())),
        None => Err(
            "no OpenCode model: the catalog prices none and the registry has no preset".to_owned(),
        ),
    }
}

/// The endpoint and where it came from: `OPENCODE_BASE_URL` when set (https, or http on
/// loopback for a local stub), else the preset.
///
/// # Errors
///
/// A missing preset, or an override that is no URL or would send the key in clear text.
pub fn resolve_base_url(env: &Env, preset: Option<&str>) -> Result<(String, String), String> {
    let Some(given) = env_value(env, BASE_URL_ENV) else {
        return match preset.filter(|p| !p.is_empty()) {
            Some(base) => Ok((base.to_owned(), "the registry preset".to_owned())),
            None => Err("the registry has no OpenCode preset base URL".to_owned()),
        };
    };
    let url = parse_url(given, None).ok_or_else(|| format!("{BASE_URL_ENV} is not a URL"))?;
    let loopback = ["127.0.0.1", "localhost", "[::1]"].contains(&url.hostname.as_str());
    if url.protocol != "https:" && !(url.protocol == "http:" && loopback) {
        return Err(format!(
            "{BASE_URL_ENV} must be an https URL (http is accepted on loopback only)"
        ));
    }
    Ok((
        given.trim_end_matches('/').to_owned(),
        BASE_URL_ENV.to_owned(),
    ))
}

/// One check and what became of it.
#[derive(Clone, Debug)]
pub struct Check {
    pub id: String,
    pub title: String,
    /// `pass`, `fail` or `not-run`.
    pub state: String,
    pub detail: Option<String>,
}

fn checks_in(state: &str, detail: Option<&str>) -> Vec<Check> {
    PROVIDER_CHECKS
        .iter()
        .map(|(id, title)| Check {
            id: (*id).to_owned(),
            title: (*title).to_owned(),
            state: state.to_owned(),
            detail: detail.map(str::to_owned),
        })
        .collect()
}

/// The answer without the `<reasoning>` block the OpenAI-compatible base embeds before it.
fn visible_text(text: &JsString) -> JsString {
    let re = Regex::new(r"^\s*<reasoning>[\s\S]*?</reasoning>\s*", "u");
    let found = re.ok().and_then(|mut re| re.exec_js(text).ok().flatten());
    match found {
        Some(m) => {
            let matched = m.groups.first().cloned().flatten().map_or(0, |m| len16(&m));
            text.slice(i64::try_from(matched).unwrap_or(i64::MAX), None)
        }
        None => text.clone(),
    }
}

/// `text.replace(/\s+/gu, " ").trim()`.
fn normalize(text: &JsString) -> JsString {
    let mut out: Vec<u16> = Vec::new();
    let mut pending = false;
    for &unit in text.units() {
        if char::from_u32(u32::from(unit)).is_some_and(sb_js::is_js_space) {
            pending = true;
        } else {
            if pending && !out.is_empty() {
                out.push(u16::from(b' '));
            }
            pending = false;
            out.push(unit);
        }
    }
    JsString::from_units(out)
}

/// `JSON.stringify` of the text on one line, cut at 80 units.
fn snippet(text: &JsString) -> String {
    let mut flat = normalize(text);
    if flat.len() > 80 {
        flat = flat.slice(0, Some(80));
        flat.push_str("…");
    }
    stringify(&Value::String(flat)).unwrap_or_default()
}

fn must(condition: bool, message: impl FnOnce() -> String) -> Result<(), AppError> {
    if condition {
        Ok(())
    } else {
        Err(AppError::new(message()))
    }
}

fn usage(response: &ProviderResponse) -> String {
    match &response.usage {
        Some(u) => format!(
            "{} in / {} out tokens",
            number_to_string(u.input_tokens),
            number_to_string(u.output_tokens)
        ),
        None => "? in / ? out tokens".to_owned(),
    }
}

fn user(content: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(content.into()),
    })
}

/// `createProvider`.
pub type CreateProvider<'a> = dyn Fn(&ProviderConfig) -> Result<Rc<dyn IAIProvider>, AppError> + 'a;

/// What [`verify_provider`] takes.
pub struct Verify<'a> {
    pub create_provider: &'a CreateProvider<'a>,
    pub supports_streaming: &'a dyn Fn(Rc<dyn IAIProvider>) -> Option<Rc<dyn IStreamingProvider>>,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
    pub secrets: Vec<String>,
    pub max_tokens: f64,
    pub timeout_ms: f64,
    pub code: String,
}

impl Verify<'_> {
    fn options(&self) -> Result<Option<ProviderCallOptions>, AppError> {
        Ok(Some(ProviderCallOptions {
            max_tokens: Some(self.max_tokens),
            signal: Some(
                AbortSignal::timeout(self.timeout_ms)
                    .map_err(|e| AppError::new(e.message.to_string()))?,
            ),
            ..ProviderCallOptions::default()
        }))
    }
}

async fn check_completion(
    provider: &Rc<dyn IAIProvider>,
    verify: &Verify<'_>,
) -> Result<String, AppError> {
    let response = provider
        .chat(
            &SYSTEM_PROMPT.into(),
            vec![user("Reply with exactly one word: pong")],
            Vec::new(),
            verify.options()?,
        )
        .await?;
    let text = visible_text(&response.text);
    let says_pong = Regex::new(r"\bpong\b", "iu")
        .and_then(|mut re| re.test_js(&text))
        .map_err(|e| AppError::new(e.message.to_string()))?;
    let stop = response.stop_reason.as_str();
    must(says_pong, || {
        format!(
            "the reply does not say pong: {} (stop {stop})",
            snippet(&text)
        )
    })?;
    Ok(format!(
        "replied {} (stop {stop}; {})",
        snippet(&text),
        usage(&response)
    ))
}

async fn check_stream(
    provider: &Rc<dyn IAIProvider>,
    verify: &Verify<'_>,
) -> Result<String, AppError> {
    let Some(streaming) = (verify.supports_streaming)(Rc::clone(provider)) else {
        return Err(AppError::new(format!(
            "{} does not declare streaming",
            provider.name()
        )));
    };
    let chunks: Rc<std::cell::RefCell<Vec<JsString>>> = Rc::default();
    let activity: Rc<Cell<usize>> = Rc::default();
    let on_chunk: StreamCallback = {
        let (chunks, activity) = (Rc::clone(&chunks), Rc::clone(&activity));
        // An empty chunk is reasoning activity, not text.
        Rc::new(move |chunk: JsString| {
            if chunk.is_empty() {
                activity.set(activity.get() + 1);
            } else {
                chunks.borrow_mut().push(chunk);
            }
        })
    };
    let response = streaming
        .chat_stream(
            &SYSTEM_PROMPT.into(),
            vec![user(
                "Count from 1 to 5: the digits only, separated by single spaces.",
            )],
            Vec::new(),
            on_chunk,
            verify.options()?,
        )
        .await?;
    let chunks = chunks.borrow();
    let activity = activity.get();
    must(!chunks.is_empty(), || {
        format!(
            "no text chunk arrived (stop {}; {activity} reasoning chunks)",
            response.stop_reason.as_str()
        )
    })?;
    let mut assembled = JsString::new();
    for chunk in chunks.iter() {
        assembled.push(chunk);
    }
    let counts = Regex::new(r"1\D+2\D+3\D+4\D+5", "u")
        .and_then(|mut re| re.test_js(&assembled))
        .map_err(|e| AppError::new(e.message.to_string()))?;
    must(counts, || {
        format!(
            "the assembled chunks do not count 1 to 5: {}",
            snippet(&assembled)
        )
    })?;
    must(
        normalize(&response.text)
            .units()
            .ends_with(normalize(&assembled).units()),
        || {
            format!(
                "the returned text {} is not the assembled chunks {}",
                snippet(&visible_text(&response.text)),
                snippet(&assembled)
            )
        },
    )?;
    let reasoning = if activity > 0 {
        format!(" and {activity} reasoning")
    } else {
        String::new()
    };
    Ok(format!(
        "{} text chunk(s){reasoning} assembled into {} ({})",
        chunks.len(),
        snippet(&assembled),
        usage(&response)
    ))
}

async fn check_tool(
    provider: &Rc<dyn IAIProvider>,
    verify: &Verify<'_>,
) -> Result<String, AppError> {
    let ask = user(&format!(
        "Call the {PROBE_TOOL_NAME} tool with label \"live-verify\". Once you have its result, reply with the code only."
    ));
    let first = provider
        .chat(
            &SYSTEM_PROMPT.into(),
            vec![ask.clone()],
            vec![probe_tool()],
            verify.options()?,
        )
        .await?;
    let Some(call) = first.tool_calls.iter().find(|c| c.name == PROBE_TOOL_NAME) else {
        return Err(AppError::new(format!(
            "no {PROBE_TOOL_NAME} call (stop {}; text {})",
            first.stop_reason.as_str(),
            snippet(&visible_text(&first.text))
        )));
    };
    let results = first
        .tool_calls
        .iter()
        .map(|c| MessageContent::ToolResult {
            tool_use_id: c.id.clone(),
            content: if c.id == call.id {
                verify.code.as_str().into()
            } else {
                "not needed".into()
            },
            is_error: None,
        })
        .collect();
    let second = provider
        .chat(
            &SYSTEM_PROMPT.into(),
            vec![
                ask,
                ConversationMessage::Assistant(AssistantMessage {
                    content: first.text.clone(),
                    tool_calls: Some(first.tool_calls.clone()),
                    stop_reason: None,
                }),
                ConversationMessage::User(UserMessage {
                    content: UserContent::Blocks(results),
                }),
            ],
            vec![probe_tool()],
            verify.options()?,
        )
        .await?;
    let answer = visible_text(&second.text);
    let code = &verify.code;
    must(
        answer.index_of(&JsString::from(code.as_str()), 0).is_some(),
        || {
            format!(
                "the answer after the tool result does not carry its value {code}: {} (stop {})",
                snippet(&answer),
                second.stop_reason.as_str()
            )
        },
    )?;
    let input = match &call.input {
        Value::Undefined => "undefined".to_owned(),
        input => stringify(input).map_err(|e| AppError::new(e.message.to_string()))?,
    };
    Ok(format!(
        "called {PROBE_TOOL_NAME}({input}), answered {} with the tool's per-run value",
        snippet(&answer)
    ))
}

/// Runs the three checks against one provider instance, each on its own.
pub async fn verify_provider(verify: Verify<'_>) -> Vec<Check> {
    let mut results = checks_in("not-run", None);
    let built = (verify.create_provider)(&ProviderConfig {
        name: NAME.to_owned(),
        credential: ProviderCredential {
            api_key: Some(verify.api_key.clone()),
            ..ProviderCredential::default()
        },
        model: Some(verify.model.clone()),
        base_url: Some(verify.base_url.clone()),
        account_listed_model: None,
    });
    let provider = match built {
        Ok(provider) => provider,
        Err(e) => {
            let detail = redact_text(
                &format!("could not build the provider: {}", e.message),
                &verify.secrets,
            );
            return checks_in("fail", Some(&detail));
        }
    };
    for check in &mut results {
        let ran = match check.id.as_str() {
            "completion" => check_completion(&provider, &verify).await,
            "stream" => check_stream(&provider, &verify).await,
            _ => check_tool(&provider, &verify).await,
        };
        let (state, detail) = match ran {
            Ok(detail) => ("pass", detail),
            Err(e) => ("fail", e.message),
        };
        check.detail = Some(redact_text(&detail, &verify.secrets));
        state.clone_into(&mut check.state);
    }
    results
}

/// A run: whether a key was set, what it targeted and its checks.
#[derive(Clone, Debug, Default)]
pub struct Run {
    pub configured: bool,
    pub model: Option<String>,
    pub model_source: Option<String>,
    pub base_url: Option<String>,
    pub max_tokens: Option<f64>,
    pub checks: Vec<Check>,
}

#[must_use]
pub fn not_configured_run() -> Run {
    Run {
        checks: checks_in("not-run", Some(&format!("{KEY_ENV} is not configured"))),
        ..Run::default()
    }
}

fn ids(run: &Run, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    run.checks
        .iter()
        .filter(|c| wanted(&c.state))
        .map(|c| c.id.clone())
        .collect()
}

/// The passed ids, the failed ids and the one-line verdict.
#[must_use]
pub fn summarize_run(run: &Run) -> (Vec<String>, Vec<String>, String) {
    let failed = ids(run, |s| s == "fail");
    let passed = ids(run, |s| s == "pass");
    let verdict = if !run.configured {
        format!("NOT RUN: {KEY_ENV} is not configured")
    } else if !failed.is_empty() {
        format!("FAILED: {}", failed.join(", "))
    } else if passed.len() == run.checks.len() {
        format!("PASS: {}/{} checks", passed.len(), run.checks.len())
    } else {
        format!("NOT RUN: {}", ids(run, |s| s != "pass").join(", "))
    };
    (passed, failed, verdict)
}

/// 1 when a configured check failed or did not run; 0 when all passed or nothing was set.
#[must_use]
pub fn exit_code_for_run(run: &Run) -> u8 {
    u8::from(run.configured && run.checks.iter().any(|c| c.state != "pass"))
}

/// GitHub workflow commands.
#[must_use]
pub fn annotations_for(run: &Run) -> Vec<String> {
    let (_, failed, verdict) = summarize_run(run);
    if !run.configured {
        return vec![format!("::warning title=Live verify NOT RUN::{verdict}")];
    }
    if !failed.is_empty() {
        return vec![format!("::error title=Live verify FAILED::{verdict}")];
    }
    Vec::new()
}

fn state_label(state: &str) -> &str {
    match state {
        "pass" => "PASS",
        "fail" => "FAIL",
        "not-run" => "NOT RUN",
        other => other,
    }
}

fn describe_target(run: &Run) -> Vec<String> {
    if !run.configured {
        return Vec::new();
    }
    let shown = |value: &Option<String>| value.clone().unwrap_or_else(|| "undefined".to_owned());
    vec![
        format!("endpoint: {}", shown(&run.base_url)),
        format!(
            "model: {} ({})",
            shown(&run.model),
            shown(&run.model_source)
        ),
        format!(
            "max tokens per call: {}",
            number_to_string(run.max_tokens.unwrap_or(MAX_TOKENS))
        ),
    ]
}

const SCOPE: &str = "Scope: OpenCode only; the other providers are out of scope for this workflow.";

#[must_use]
pub fn format_report(run: &Run, secrets: &[String]) -> String {
    let width = run.checks.iter().map(|c| len16(&c.id)).max().unwrap_or(0);
    let title = format!("Live verify: {LABEL} provider");
    let mut lines = vec![String::new(), title.clone(), "=".repeat(len16(&title))];
    lines.extend(describe_target(run));
    lines.push(String::new());
    let indent = " ".repeat(width);
    for check in &run.checks {
        lines.push(format!(
            "{:<width$}  {:<7}  {}",
            check.id,
            state_label(&check.state),
            check.title
        ));
        if let Some(detail) = check.detail.as_deref().filter(|d| !d.is_empty()) {
            let rows: Vec<&str> = sb_js::trim(detail).split('\n').collect();
            lines.push(format!("{indent}  {}", rows.join(&format!("\n{indent}  "))));
        }
    }
    lines.push(String::new());
    lines.push(format!("Verdict: {}", summarize_run(run).2));
    if !run.configured {
        lines.push(format!(
            "Nothing was sent to any provider. Set the repository secret {KEY_ENV} to run the checks."
        ));
    }
    lines.push(SCOPE.to_owned());
    redact_text(&lines.join("\n"), secrets)
}

/// A table cell of the job summary.
#[must_use]
pub fn cell(text: &str) -> String {
    replaced(r"\s*\n\s*", "g", &text.replace('|', "\\|"), " ")
}

#[must_use]
pub fn format_step_summary(run: &Run, secrets: &[String]) -> String {
    let mut lines = vec![
        format!(
            "### Live verify: {LABEL} provider — {}",
            summarize_run(run).2
        ),
        String::new(),
    ];
    if run.configured {
        lines.extend(
            describe_target(run)
                .iter()
                .map(|line| format!("- {}", cell(line))),
        );
    } else {
        lines.push(format!(
            "Nothing was sent to any provider. Set the repository secret `{KEY_ENV}` to run the checks."
        ));
    }
    lines.push(String::new());
    lines.push("| Check | Result | Detail |".to_owned());
    lines.push("|---|---|---|".to_owned());
    for check in &run.checks {
        lines.push(format!(
            "| {} | {} | {} |",
            cell(&check.title),
            state_label(&check.state),
            cell(check.detail.as_deref().unwrap_or(""))
        ));
    }
    lines.push(String::new());
    lines.push(SCOPE.to_owned());
    format!("{}\n", redact_text(&lines.join("\n"), secrets))
}

fn emit(env: &Env, run: &Run, secrets: &[String], out: &mut dyn FnMut(&str)) -> Result<u8, String> {
    out(&format_report(run, secrets));
    if env.get("GITHUB_ACTIONS").is_some_and(|v| v == "true") {
        for line in annotations_for(run) {
            out(&redact_text(&line, secrets));
        }
    }
    if let Some(file) = env.get("GITHUB_STEP_SUMMARY").filter(|f| !f.is_empty()) {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .and_then(|mut f| f.write_all(format_step_summary(run, secrets).as_bytes()))
            .map_err(|e| fs_error(&e, "open", file))?;
    }
    Ok(exit_code_for_run(run))
}

/// `[...HARDCODED_MODELS.values()]`, as far as [`choose_model`] reads it.
#[must_use]
pub fn catalog() -> Vec<CatalogEntry> {
    hardcoded_models()
        .values()
        .map(|m| CatalogEntry {
            id: m.id.clone(),
            provider: m.provider.clone(),
            supports_tool_calling: m.supports_tool_calling,
            supports_streaming: m.supports_streaming,
            input_price_per_million: m.input_price_per_million,
            output_price_per_million: m.output_price_per_million,
        })
        .collect()
}

/// `randomInt(100_000, 1_000_000)`.
fn random_code() -> Result<String, String> {
    let mut bytes = [0_u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok((100_000 + u64::from_le_bytes(bytes) % 900_000).to_string())
}

/// The command line. `root` is the checkout; `out` and `err` are redacted here.
pub fn main(
    argv: &[String],
    env: &Env,
    root: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    if let Some(first) = argv.first() {
        err(&format!(
            "live-verify-providers: unexpected argument {first} (configuration comes from {KEY_ENV}, {MODEL_ENV}, {BASE_URL_ENV})"
        ));
        return 2;
    }
    let api_key = env_value(env, KEY_ENV).map(str::to_owned);
    let secrets: Vec<String> = api_key.iter().cloned().collect();
    let mut out = |line: &str| out(&redact_text(line, &secrets));
    let mut err = |line: &str| err(&redact_text(line, &secrets));
    match run(env, root, api_key, &secrets, &mut out, &mut err) {
        Ok(code) => code,
        Err(message) => {
            err(&uncaught(&message));
            1
        }
    }
}

fn run(
    env: &Env,
    root: &str,
    api_key: Option<String>,
    secrets: &[String],
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> Result<u8, String> {
    for rel in REQUIRED_DIST {
        if !exists(&path::join(&[root, "dist", rel])) {
            err(&format!(
                "live-verify-providers: dist/{rel} is missing; run `npm run build` first"
            ));
            return Ok(2);
        }
    }
    let Some(api_key) = api_key else {
        return emit(env, &not_configured_run(), secrets, out);
    };

    let refused = match install_env_proxy(&|name| env.get(name).cloned()) {
        EnvProxySetup::Unrouted { refused, .. } => {
            err(&format!(
                "live-verify-providers: a proxy is set, but Node {NODE_VERSION}'s fetch does not read the dispatcher; the checks connect directly"
            ));
            refused
        }
        EnvProxySetup::Invalid { reason, .. } => {
            err(&format!(
                "live-verify-providers: the proxy the environment names cannot be used ({reason}); the checks connect directly"
            ));
            None
        }
        EnvProxySetup::Installed { refused, .. } => refused,
        EnvProxySetup::None | EnvProxySetup::Node => None,
    };
    if let Some(refused) = refused {
        err(&format!(
            "live-verify-providers: {} cannot be used ({}) and was set aside; the other proxy variable carries the checks",
            refused.variable, refused.reason
        ));
    }

    let preset = provider_preset(NAME);
    let target = resolve_base_url(env, preset.map(|p| p.base_url)).and_then(|(base_url, _)| {
        let (model, source) = choose_model(env, &catalog(), preset.map(|p| p.default_model))?;
        Ok((base_url, model, source))
    });
    let (base_url, model, model_source) = match target {
        Ok(target) => target,
        Err(message) => {
            err(&format!("live-verify-providers: {message}"));
            return Ok(2);
        }
    };

    let log_dir = make_temp(env, "strada-live-providers-")?;
    let level = env
        .get("LIVE_VERIFY_LOG_LEVEL")
        .map_or("warn", String::as_str);
    sb_log::logger::create_logger_with_console(
        level,
        &path::join(&[&log_dir, "live-verify.log"]),
        Box::new(Redacting::new(io::stdout(), secrets.to_vec())),
    )
    .map_err(|e| e.to_string())?;
    out(&format!(
        "live-verify-providers: {LABEL} at {base_url}, model {model} ({model_source}), max tokens {}",
        number_to_string(MAX_TOKENS)
    ));
    let checks = if level.is_empty() {
        // Without a level the logger throws at every line, and each call logs before it sends.
        Ok(checks_in(
            "fail",
            Some("colors[Colorizer.allColors[lookup]] is not a function"),
        ))
    } else {
        let (env, api_key, model, base_url) = (
            env.clone(),
            api_key.clone(),
            model.clone(),
            base_url.clone(),
        );
        let secrets = secrets.to_vec();
        let code = random_code()?;
        sb_rt::run(async move {
            let deps = ProviderDeps {
                env: env.into(),
                ..ProviderDeps::default()
            };
            verify_provider(Verify {
                create_provider: &|config| create_provider(config, &deps),
                supports_streaming: &supports_streaming,
                api_key,
                model,
                base_url,
                secrets,
                max_tokens: MAX_TOKENS,
                timeout_ms: CALL_TIMEOUT_MS,
                code,
            })
            .await
        })
        .map_err(|e| e.to_string())
    };
    let emitted = checks.and_then(|checks| {
        let run = Run {
            configured: true,
            base_url: Some(base_url),
            model: Some(model),
            model_source: Some(model_source),
            max_tokens: Some(MAX_TOKENS),
            checks,
        };
        emit(env, &run, secrets, out)
    });
    remove_all(&log_dir);
    emitted
}
