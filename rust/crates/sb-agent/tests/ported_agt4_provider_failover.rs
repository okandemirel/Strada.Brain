//! `orchestrator-provider-failover.test.ts` (N-1). Everything above the HTTP boundary is real:
//! the provider manager, the fallback chain, the Kimi and Qwen adapters, the retries, the v2
//! worker run. Only `fetch` is faked.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, OrchestratorChannel, OrchestratorOptions,
};
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunMode, WorkerRunStatus};
use sb_engine::agent_core::runner::agent_runner::{IOStrategy, to_worker_run_result};
use sb_engine::agent_core::runner::runner_factory::select_agent_runner;
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_preferences::ProviderSelectionMode;
use sb_providers::agents::providers::provider_registry::{
    ChainOverrides, ProviderCredential, build_provider_chain,
};
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortReason, AbortSignal, Task, set_timeout};
use sb_security::security::browser_security::FetchBody;
use sb_sqlite::Db;

const ANSWER: &str = "provider fallback ok";
const KIMI_HOST: &str = "api.kimi.com";
const QWEN_HOST: &str = "dashscope-intl.aliyuncs.com";

#[derive(Default)]
struct Calls {
    kimi: Cell<u32>,
    qwen: Cell<u32>,
}

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        settled(Ok(self.0.borrow_mut().take()))
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.borrow_mut().take();
        settled(Ok(()))
    }
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

fn answer(status: f64, headers: &[(&str, &str)], body: String) -> Task<Result<Response, Thrown>> {
    let headers: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let stream = Rc::new(Once(RefCell::new(Some(body.into_bytes()))));
    settled(Ok(Response::new(
        status,
        Headers::from_init(&headers).unwrap(),
        Some(stream as Rc<dyn BodyStream>),
    )))
}

/// An SSE stream of one answer, as an OpenAI-compatible provider sends it.
fn sse() -> String {
    let chunk = |rest: &str| {
        format!(
            "data: {{\"id\":\"chatcmpl-test\",\"object\":\"chat.completion.chunk\",\
             \"created\":1,\"model\":\"qwen-max\",{rest}}}\n\n"
        )
    };
    let usage = r#""usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}"#;
    format!(
        "{}{}{}data: [DONE]\n\n",
        chunk(&format!(
            r#""choices":[{{"index":0,"delta":{{"role":"assistant","content":"{ANSWER}"}},"finish_reason":null}}]"#
        )),
        chunk(r#""choices":[{"index":0,"delta":{},"finish_reason":"stop"}]"#),
        chunk(&format!(r#""choices":[],{usage}"#)),
    )
}

/// Kimi answers every chat call with a sustained 503 (a near-zero Retry-After keeps its own
/// retries fast); Qwen answers. Calls are counted per host.
struct Providers(Rc<Calls>);

impl Fetch for Providers {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        assert!(
            url.contains("/chat/completions"),
            "unexpected request: {url}"
        );
        if url.contains(KIMI_HOST) {
            self.0.kimi.set(self.0.kimi.get() + 1);
            return answer(
                503.0,
                &[
                    ("content-type", "application/json"),
                    ("retry-after", "0.001"),
                ],
                r#"{"error":{"message":"primary provider unavailable","type":"server_error"}}"#
                    .to_owned(),
            );
        }
        assert!(url.contains(QWEN_HOST), "unexpected host: {url}");
        self.0.qwen.set(self.0.qwen.get() + 1);
        let streamed = match &init.body {
            Some(FetchBody::Text(body)) => {
                json::parse(body)
                    .unwrap()
                    .get("stream")
                    .and_then(Value::as_bool)
                    == Some(true)
            }
            _ => false,
        };
        if streamed {
            answer(200.0, &[("content-type", "text/event-stream")], sse())
        } else {
            answer(
                200.0,
                &[("content-type", "application/json")],
                format!(
                    r#"{{"id":"chatcmpl-test","object":"chat.completion","created":1,"model":"qwen-max","choices":[{{"index":0,"message":{{"role":"assistant","content":"{ANSWER}"}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}}}"#
                ),
            )
        }
    }
}

struct Harness {
    calls: Rc<Calls>,
    manager: Rc<ProviderManager>,
    orch: Rc<Orchestrator>,
    _dirs: (TempDir, TempDir),
}

fn harness() -> Harness {
    let prefs = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    std::fs::create_dir_all(format!("{}/Assets", project.path())).unwrap();
    let order: Vec<String> = ["kimi", "qwen"].map(str::to_owned).to_vec();
    let credentials: Vec<(String, ProviderCredential)> = order
        .iter()
        .map(|name| {
            let credential = ProviderCredential {
                api_key: Some(["test", name.as_str(), "key"].join("-")),
                ..ProviderCredential::default()
            };
            (name.clone(), credential)
        })
        .collect();
    let calls: Rc<Calls> = Rc::default();
    let deps = || ProviderDeps {
        http: Rc::new(Providers(calls.clone())),
        env: Default::default(),
        ..ProviderDeps::default()
    };
    let health = health();
    let chain = build_provider_chain(
        &order,
        &credentials,
        ChainOverrides::default(),
        &deps(),
        &health,
    )
    .unwrap();
    let manager = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: chain,
            credentials,
            model_overrides: None,
            preferences_db_path: Some(prefs.path()),
            default_provider_order: order,
            ollama_base_url: None,
            base_url_overrides: None,
            provider_response_timeout_ms: None,
            chain_is_exhaustive: false,
        },
        ProviderManagerDeps {
            db: Db::spawn().unwrap(),
            providers: deps(),
            health: health.clone(),
        },
    )
    .unwrap();
    let channel: Rc<dyn OrchestratorChannel> = Rc::<Chan>::default();
    let mut options =
        OrchestratorOptions::new(manager.clone(), Vec::new(), channel, project.path(), health);
    options.read_only = true;
    options.require_confirmation = false;
    options.env = Some(std::rc::Rc::new(sb_log::runtime_paths::Env::from(
        sb_replay::tool_failure_env(),
    )));
    let orch = Orchestrator::new(options).unwrap();
    Harness {
        calls,
        manager,
        orch,
        _dirs: (prefs, project),
    }
}

struct Io(AbortSignal);

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Worker
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _: &JsString, _: &AgentState) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.0.clone()
    }
}

/// One background task run on the v2 route, as the BackgroundExecutor starts it, aborted after
/// `limit_ms`. The result, and the time it took.
async fn run_task(h: &Harness, chat: &str, limit_ms: f64) -> (WorkerRunStatus, String, f64) {
    let controller = Rc::new(AbortController::new());
    let timer = controller.clone();
    let limit = set_timeout(limit_ms, move || timer.abort(AbortReason::TimedOut));
    let started = sb_rt::date_now();
    let runner = select_agent_runner(&EngineShell(h.orch.clone()), RunnerMode::Worker).unwrap();
    let mut request = request("Run the provider fallback check and reply.", chat);
    request.worker_mode = Some(WorkerRunMode::Background);
    let result = runner
        .run(request, Rc::new(Io(controller.signal().clone())))
        .await
        .unwrap();
    let result = to_worker_run_result(&result);
    limit.clear();
    (
        result.status,
        result.visible_response.to_string_lossy(),
        sb_rt::date_now() - started,
    )
}

fn virtual_run(test: impl Future<Output = ()> + 'static) {
    run(async move {
        sb_rt::use_virtual_time();
        test.await;
    });
}

#[test]
fn a_soft_preference_for_a_provider_answering_503_is_served_by_the_healthy_sibling() {
    virtual_run(async {
        let h = harness();
        let chat = "cli-soft-preference";
        h.manager.set_preference(chat, "kimi", None, None).unwrap();
        assert_eq!(
            h.manager.get_active_info(chat).unwrap().selection_mode,
            ProviderSelectionMode::StradaPreferenceBias
        );
        let (status, text, took) = run_task(&h, chat, 8_000.0).await;
        assert_eq!(status, WorkerRunStatus::Completed);
        assert!(text.contains(ANSWER), "{text}");
        assert!(h.calls.kimi.get() > 0);
        assert!(h.calls.qwen.get() > 0);
        assert!(took < 8_000.0);
        h.orch.dispose().await;
        h.manager.shutdown();
    });
}

#[test]
fn a_hard_pin_still_stays_on_its_provider_the_sibling_is_never_called() {
    virtual_run(async {
        let h = harness();
        let chat = "cli-hard-pin";
        h.manager
            .set_preference(
                chat,
                "kimi",
                None,
                Some(ProviderSelectionMode::StradaHardPin),
            )
            .unwrap();
        let (_, text, _) = run_task(&h, chat, 3_000.0).await;
        assert!(h.calls.kimi.get() > 0);
        assert_eq!(h.calls.qwen.get(), 0);
        assert!(!text.contains(ANSWER), "{text}");
        h.orch.dispose().await;
        h.manager.shutdown();
    });
}
