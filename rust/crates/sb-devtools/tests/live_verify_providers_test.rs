//! `src/tests/unit/live-verify-providers.test.ts`, case by case under the original names, and the
//! script's case of `src/tests/integration/entry-guard-symlink.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StreamCallback, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions, supports_streaming,
};
use sb_devtools::scripts::ci::live_verify_providers::{
    self as live, Check, PROVIDER_CHECKS, Redacting, Run, Verify,
};
use sb_js::JsString;
use sb_js::json::{Value, parse};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_registry::provider_preset;
use sb_replay::TempDir;
use sb_replay::sink::{Body, Reply, Request, Sink};

/// Not a real key: shaped like one so a pattern redactor alone would not be what saves it.
const KEY: &str = concat!("ocz-live-verify-", "TEST-4f9a1c2b7d3e8f60");
/// `encodeURIComponent(KEY)` is the key itself.
const ENCODED: &str = KEY;

fn configured(states: [&str; 3]) -> Run {
    Run {
        configured: true,
        model: Some("glm-5.1".to_owned()),
        model_source: Some("test".to_owned()),
        base_url: Some("https://opencode.example/v1".to_owned()),
        max_tokens: None,
        checks: PROVIDER_CHECKS
            .iter()
            .zip(states)
            .map(|((id, title), state)| Check {
                id: (*id).to_owned(),
                title: (*title).to_owned(),
                state: state.to_owned(),
                detail: Some(format!("{id} detail")),
            })
            .collect(),
    }
}

fn verdict(run: &Run) -> String {
    live::summarize_run(run).2
}

#[test]
fn without_opencode_api_key_reports_not_run_with_a_warning_exits_0_and_never_says_pass() {
    let run = live::not_configured_run();
    assert!(run.checks.iter().all(|c| c.state == "not-run"));
    let not_run = "NOT RUN: OPENCODE_API_KEY is not configured";
    assert_eq!(verdict(&run), not_run);
    assert_eq!(live::exit_code_for_run(&run), 0);
    assert_eq!(
        live::annotations_for(&run),
        [format!("::warning title=Live verify NOT RUN::{not_run}")]
    );
    for text in [
        live::format_report(&run, &[]),
        live::format_step_summary(&run, &[]),
    ] {
        assert!(text.contains(not_run));
        assert!(!sb_js::to_lower_case(&text).contains("pass"), "{text}");
    }
}

#[test]
fn passes_only_when_all_three_checks_passed() {
    let run = configured(["pass", "pass", "pass"]);
    assert_eq!(verdict(&run), "PASS: 3/3 checks");
    assert_eq!(live::exit_code_for_run(&run), 0);
    assert!(live::annotations_for(&run).is_empty());
    assert!(live::format_step_summary(&run, &[]).contains("| Tool-call round trip | PASS |"));
}

#[test]
fn fails_the_job_when_a_configured_check_failed_and_names_it() {
    let run = configured(["pass", "fail", "pass"]);
    assert_eq!(verdict(&run), "FAILED: stream");
    assert_eq!(live::exit_code_for_run(&run), 1);
    assert_eq!(
        live::annotations_for(&run),
        ["::error title=Live verify FAILED::FAILED: stream"]
    );
    assert!(live::format_report(&run, &[]).contains("Verdict: FAILED: stream"));
}

#[test]
fn never_exits_0_when_a_secret_was_set_and_a_check_did_not_run() {
    let run = configured(["pass", "pass", "not-run"]);
    assert_eq!(live::exit_code_for_run(&run), 1);
    assert_eq!(verdict(&run), "NOT RUN: tool");
}

/// A provider whose every call fails with one message.
struct Leaky(String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Leaky {
    fn name(&self) -> String {
        "OpenCode (Zen/Go)".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new(self.0.clone()))
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for Leaky {
    async fn chat_stream(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: StreamCallback,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new(self.0.clone()))
    }
}

/// The three checks over `create`, with `KEY` as the key and as the secret, the original's default.
fn verified(create: Box<dyn Fn() -> Result<Rc<dyn IAIProvider>, AppError>>) -> Vec<Check> {
    sb_rt::run(async move {
        let create_provider = move |_: &_| create();
        live::verify_provider(Verify {
            create_provider: &create_provider,
            supports_streaming: &supports_streaming,
            api_key: KEY.to_owned(),
            model: "glm-5.1".to_owned(),
            base_url: "https://x.example/v1".to_owned(),
            secrets: vec![KEY.to_owned()],
            max_tokens: live::MAX_TOKENS,
            timeout_ms: live::CALL_TIMEOUT_MS,
            code: "123456".to_owned(),
        })
        .await
    })
    .unwrap()
}

#[test]
fn redacts_a_thrown_provider_error_that_contains_the_key_before_it_is_stored_or_printed() {
    let message = format!(
        "OpenCode (Zen/Go) API error 401: {{\"error\":\"invalid key {KEY}\"}} (sent Authorization: Bearer {KEY}, url https://x.example/v1?key={ENCODED})"
    );
    let checks = verified(Box::new(move || Ok(Rc::new(Leaky(message.clone())))));
    assert!(checks.iter().all(|c| c.state == "fail"));
    let run = Run {
        checks,
        base_url: Some("https://x.example/v1".to_owned()),
        ..configured(["pass", "pass", "pass"])
    };
    let secrets = [KEY.to_owned()];
    let mut printed: Vec<String> = run.checks.iter().filter_map(|c| c.detail.clone()).collect();
    printed.push(live::format_report(&run, &secrets));
    printed.push(live::format_step_summary(&run, &secrets));
    printed.extend(live::annotations_for(&run));
    let printed = printed.join("\n");
    assert!(!printed.contains(KEY), "{printed}");
    assert!(printed.contains("[REDACTED]"));
    // The error itself is still reported.
    assert!(
        run.checks[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("API error 401")
    );
}

#[test]
fn redacts_a_key_that_surfaces_while_the_provider_is_being_built() {
    let checks = verified(Box::new(|| Err(AppError::new(format!("bad key {KEY}")))));
    assert_eq!(checks.len(), 3);
    for check in checks {
        assert_eq!(check.state, "fail");
        assert!(!check.detail.unwrap().contains(KEY));
    }
}

#[test]
fn removes_the_value_raw_and_url_encoded_and_any_authorization_header_or_key_parameter() {
    let redact = |text: &str| live::redact_text(text, &[KEY.to_owned()]);
    assert_eq!(redact(&format!("key {KEY} here")), "key [REDACTED] here");
    assert_eq!(redact(&format!("q={ENCODED}")), "q=[REDACTED]");
    // Headers are redacted whatever they hold, known secret or not.
    assert_eq!(
        redact("Authorization: Bearer abc.def-123"),
        "Authorization: Bearer [REDACTED]"
    );
    assert_eq!(redact("x-api-key: someothervalue"), "x-api-key: [REDACTED]");
    assert_eq!(
        redact("{\"authorization\":\"tok_123456\"}"),
        "{\"authorization\":\"[REDACTED]\"}"
    );
    assert_eq!(
        redact("GET /v1/models?key=AIzaSomething&x=1"),
        "GET /v1/models?key=[REDACTED]&x=1"
    );
    // Ordinary output is left alone, and a too-short "secret" is not a pattern.
    assert_eq!(
        live::redact_text("counted 1 2 3 4 5", &["a".to_owned()]),
        "counted 1 2 3 4 5"
    );
}

#[test]
fn filters_every_write_to_the_process_streams_strings_and_buffers_alike() {
    let mut captured = Vec::new();
    {
        let mut stream = Redacting::new(&mut captured, vec![KEY.to_owned()]);
        stream
            .write_all(format!("logger line with {KEY}\n").as_bytes())
            .unwrap();
        stream
            .write_all(format!("buffer with {KEY}").as_bytes())
            .unwrap();
        stream.flush().unwrap();
    }
    assert_eq!(
        String::from_utf8(captured).unwrap(),
        "logger line with [REDACTED]\nbuffer with [REDACTED]"
    );
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

#[test]
fn covers_opencode_only_with_the_variable_names_env_example_documents_and_never_an_anthropic_key() {
    let source = include_str!("../src/scripts/ci/live_verify_providers.rs");
    assert!(source.contains("const NAME: &str = \"opencode\";"));
    let example = fs::read_to_string(repo().join(".env.example")).unwrap();
    for name in [
        "OPENCODE_API_KEY",
        "OPENCODE_DEFAULT_MODEL",
        "OPENCODE_BASE_URL",
    ] {
        assert!(source.contains(&format!("= \"{name}\";")), "{name}");
        let documented = example.split('\n').any(|line| {
            let line = sb_js::trim(line.strip_prefix('#').unwrap_or(line));
            line.starts_with(&format!("{name}="))
        });
        assert!(documented, "{name}");
    }
    assert!(!sb_js::to_lower_case(source).contains("anthropic"));
}

fn preset_model() -> &'static str {
    provider_preset("opencode").unwrap().default_model
}

#[test]
fn runs_on_the_cheapest_opencode_model_the_project_s_catalog_prices_sent_bare() {
    let catalog = live::catalog();
    let priced: Vec<_> = catalog
        .iter()
        .filter(|m| {
            m.provider == "opencode"
                && m.supports_tool_calling
                && m.supports_streaming
                && m.input_price_per_million.is_some()
        })
        .collect();
    assert!(!priced.is_empty(), "the catalog prices no OpenCode model");
    let cost = |m: &live::CatalogEntry| {
        m.input_price_per_million.unwrap_or(0.0) + m.output_price_per_million.unwrap_or(0.0)
    };
    let cheapest = priced.iter().map(|m| cost(m)).fold(f64::INFINITY, f64::min);
    let (model, _) = live::choose_model(&Env::new(), &catalog, Some(preset_model())).unwrap();
    let entry = priced
        .iter()
        .find(|m| m.id.strip_prefix("opencode/").unwrap_or(&m.id) == model)
        .unwrap_or_else(|| panic!("{model} is not an OpenCode catalog model"));
    assert!((cost(entry) - cheapest).abs() < f64::EPSILON);
    assert!(!model.starts_with("opencode/"));
}

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn honours_opencode_default_model_and_falls_back_to_the_preset_default_without_a_priced_model() {
    let own = env(&[("OPENCODE_DEFAULT_MODEL", " qwen3.5-plus ")]);
    assert_eq!(
        live::choose_model(&own, &[], None).unwrap().0,
        "qwen3.5-plus"
    );
    assert_eq!(
        live::choose_model(&Env::new(), &[], Some(preset_model())).unwrap(),
        (
            preset_model().to_owned(),
            "the registry preset's default".to_owned()
        )
    );
}

#[test]
fn targets_opencode_zen_by_default_and_refuses_to_send_the_key_over_plain_http_to_a_remote_host() {
    let preset = provider_preset("opencode").unwrap().base_url;
    let base = |url: &str| live::resolve_base_url(&env(&[("OPENCODE_BASE_URL", url)]), None);
    assert_eq!(
        live::resolve_base_url(&Env::new(), Some(preset)).unwrap().0,
        "https://opencode.ai/zen/v1"
    );
    assert_eq!(
        base("https://opencode.ai/zen/go/v1/").unwrap().0,
        "https://opencode.ai/zen/go/v1"
    );
    assert_eq!(
        base("http://127.0.0.1:4010/v1").unwrap().0,
        "http://127.0.0.1:4010/v1"
    );
    assert!(
        base("http://opencode.example/v1")
            .unwrap_err()
            .contains("https")
    );
    assert!(base("not a url").unwrap_err().contains("not a URL"));
}

/* The whole script, against a local stub of the OpenAI-compatible API. */

/// Answers as the real endpoint would for the three checks; `reject` answers 401 and echoes the
/// key.
fn stub(reject: bool) -> (Sink, Arc<Mutex<Vec<Value>>>) {
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen = Arc::clone(&bodies);
    let sink = Sink::start(Box::new(move |request: &Request| {
        let body = parse(&String::from_utf8_lossy(&request.body)).ok()?;
        seen.lock().unwrap().push(body.clone());
        let reply = |status, kind: &str, content: String| {
            Some(Reply {
                status,
                headers: vec![("content-type".to_owned(), kind.to_owned())],
                body: Body::Whole(content.into_bytes()),
            })
        };
        if reject || request.target != "/v1/chat/completions" {
            let key = request
                .header("authorization")
                .unwrap_or("")
                .replace("Bearer ", "");
            return reply(
                401,
                "application/json",
                format!("{{\"error\":{{\"message\":\"Invalid API key: {key}\"}}}}"),
            );
        }
        let usage = "\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3}";
        if body.get("stream") == Some(&Value::Bool(true)) {
            let mut events: String = ["1", " 2", " 3", " 4", " 5"]
                .iter()
                .map(|piece| {
                    format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{piece}\"}}}}]}}\n\n")
                })
                .collect();
            events.push_str(&format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}],{usage}}}\n\ndata: [DONE]\n\n"));
            return reply(200, "text/event-stream", events);
        }
        let (message, finish) = match tool_result(&body) {
            Some(code) => (
                format!("{{\"role\":\"assistant\",\"content\":\"The code is {code}.\"}}"),
                "stop",
            ),
            None if tools(&body) > 0 => (
                "{\"role\":\"assistant\",\"content\":null,\"tool_calls\":[{\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_verification_code\",\"arguments\":\"{\\\"label\\\":\\\"live-verify\\\"}\"}}]}".to_owned(),
                "tool_calls",
            ),
            None => (
                "{\"role\":\"assistant\",\"content\":\"pong\"}".to_owned(),
                "stop",
            ),
        };
        reply(
            200,
            "application/json",
            format!("{{\"id\":\"stub\",\"choices\":[{{\"index\":0,\"message\":{message},\"finish_reason\":\"{finish}\"}}],{usage}}}"),
        )
    }))
    .unwrap();
    (sink, bodies)
}

fn tool_result(body: &Value) -> Option<String> {
    body.get("messages")?
        .as_array()?
        .iter()
        .find(|m| {
            m.get("role")
                .and_then(Value::as_str)
                .is_some_and(|r| r.to_string_lossy() == "tool")
        })?
        .get("content")?
        .as_str()
        .map(JsString::to_string_lossy)
}

fn tools(body: &Value) -> usize {
    body.get("tools")
        .and_then(Value::as_array)
        .map_or(0, <[Value]>::len)
}

struct Ran {
    code: Option<i32>,
    output: String,
    summary: String,
    _temp: TempDir,
}

/// The command, with a checkout whose `dist/` is stubbed and nothing of the caller's environment.
fn run_script(program: Option<&Path>, args: &[&str], extra: &[(&str, &str)]) -> Ran {
    let temp = TempDir::new().unwrap();
    let root = PathBuf::from(temp.path());
    for rel in [
        "agents/providers/provider-registry.js",
        "agents/providers/provider.interface.js",
        "agents/providers/model-intelligence.js",
        "utils/logger.js",
        "common/env-proxy.js",
    ] {
        let file = root.join("dist").join(rel);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    let summary = root.join("summary.md");
    let ran = Command::new(program.unwrap_or(Path::new(env!("CARGO_BIN_EXE_strada-dev"))))
        .arg("live-verify-providers")
        .args(args)
        .current_dir(&root)
        .env_clear()
        // Without it Windows opens no socket; libuv hands it on. Unset elsewhere.
        .envs(std::env::var_os("SystemRoot").map(|v| ("SystemRoot", v)))
        .env("TMPDIR", &root)
        // Node asks `TEMP` for the temporary folder on Windows.
        .envs(cfg!(windows).then(|| ("TEMP", &root)))
        .env("STRADA_DEV_REPO_ROOT", &root)
        .env("GITHUB_ACTIONS", "true")
        .env("GITHUB_STEP_SUMMARY", &summary)
        .envs(extra.iter().copied())
        .output()
        .unwrap();
    Ran {
        code: ran.status.code(),
        output: format!(
            "{}{}",
            String::from_utf8_lossy(&ran.stdout),
            String::from_utf8_lossy(&ran.stderr)
        ),
        summary: fs::read_to_string(summary).unwrap_or_default(),
        _temp: temp,
    }
}

#[test]
fn passes_all_three_checks_through_the_compiled_opencode_provider_with_the_cap_and_the_key_it_was_given()
 {
    let (sink, bodies) = stub(false);
    let url = format!("{}/v1", sink.origin());
    let ran = run_script(
        None,
        &[],
        &[("OPENCODE_API_KEY", KEY), ("OPENCODE_BASE_URL", &url)],
    );
    assert!(
        ran.output.contains("Verdict: PASS: 3/3 checks"),
        "{}",
        ran.output
    );
    assert_eq!(ran.code, Some(0));
    assert!(
        ran.output
            .contains("(cheapest OpenCode model in the project's catalog")
    );
    assert!(ran.summary.contains("PASS: 3/3 checks"));
    let (expected, _) =
        live::choose_model(&Env::new(), &live::catalog(), Some(preset_model())).unwrap();
    let sent = sink.take();
    let bodies = bodies.lock().unwrap();
    assert_eq!((sent.len(), bodies.len()), (4, 4));
    for request in &sent {
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {KEY}").as_str())
        );
        assert!(
            request
                .header("x-opencode-session")
                .is_some_and(|s| !s.is_empty())
        );
    }
    for body in bodies.iter() {
        let model = body.get("model").and_then(Value::as_str).unwrap();
        assert_eq!(model.to_string_lossy(), expected);
        let cap = body.get("max_tokens").and_then(Value::as_number);
        assert_eq!(cap, Some(live::MAX_TOKENS));
    }
    let streamed = bodies
        .iter()
        .filter(|b| b.get("stream") == Some(&Value::Bool(true)));
    assert_eq!(streamed.count(), 1);
    assert_eq!(bodies.iter().filter(|b| tools(b) > 0).count(), 2);
    let code = bodies.iter().find_map(tool_result).unwrap();
    assert_eq!(sb_js::len16(&code), 6);
    assert!(code.bytes().all(|b| b.is_ascii_digit()));
    assert!(!ran.output.contains(KEY) && !ran.summary.contains(KEY));
}

#[test]
fn fails_with_exit_1_when_the_endpoint_rejects_the_key_and_never_prints_the_key_it_echoed() {
    let (sink, _) = stub(true);
    let url = format!("{}/v1", sink.origin());
    let ran = run_script(
        None,
        &[],
        &[("OPENCODE_API_KEY", KEY), ("OPENCODE_BASE_URL", &url)],
    );
    assert_eq!(ran.code, Some(1), "{}", ran.output);
    assert!(
        ran.output
            .contains("Verdict: FAILED: completion, stream, tool")
    );
    assert!(ran.output.contains("::error title=Live verify FAILED::"));
    assert!(ran.output.contains("401"));
    assert!(!ran.output.contains(KEY) && !ran.summary.contains(KEY));
}

#[test]
fn without_the_secret_sends_nothing_warns_not_run_and_exits_0() {
    let (sink, _) = stub(false);
    let url = format!("{}/v1", sink.origin());
    let ran = run_script(None, &[], &[("OPENCODE_BASE_URL", &url)]);
    assert_eq!(ran.code, Some(0));
    assert!(ran.output.contains(
        "::warning title=Live verify NOT RUN::NOT RUN: OPENCODE_API_KEY is not configured"
    ));
    assert!(
        ran.summary
            .contains("NOT RUN: OPENCODE_API_KEY is not configured")
    );
    assert!(!sb_js::to_lower_case(&ran.summary).contains("pass"));
    assert!(sink.take().is_empty());
}

#[cfg(unix)]
#[test]
fn scripts_ci_live_verify_providers_mjs_runs_when_started_by_a_symlinked_path() {
    let temp = TempDir::new().unwrap();
    let link = Path::new(&temp.path()).join("linked-strada-dev");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_strada-dev"), &link).unwrap();
    let ran = run_script(Some(&link), &["--not-a-flag"], &[]);
    assert!(
        ran.output.contains("unexpected argument --not-a-flag"),
        "{}",
        ran.output
    );
}
