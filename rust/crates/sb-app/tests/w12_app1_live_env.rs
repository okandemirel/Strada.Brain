//! What reads `process.env` after the skills were loaded sees what a skill set: each case builds
//! the product's host, sets the variable as the skill loader does, and then uses the host.

#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::string_slice,
    dead_code
)]

#[path = "../../sb-web/tests/common/mod.rs"]
mod common;
mod w10_boot1_support;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use common::web::{Ws, http, until};
use sb_app::core::bootstrap::compose::host::BootHost;
use sb_app::core::bootstrap::compose::product::{HostOptions, product_host};
use sb_app::core::bootstrap_channels::initialize_dashboard;
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_channels::channels::slack::app::{SlackChannel, SlackConfig, SlackDeps};
use sb_channels::channels::slack::bolt::{AppOptions, SlackError};
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_contracts::channels::channel_core_interface::IChannelCore as _;
use sb_contracts::channels::channel_interface::IChannelAdapter as _;
use sb_contracts::{AppError, LocalFuture};
use sb_extensions::env::ProcessEnv;
use sb_log::logger::create_logger;
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, Headers, RequestInit, Response, Thrown};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_providers::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, create_provider,
};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::security::browser_security::FetchBody;
use sb_web::channels::web::channel::{WebChannel, WebChannelOptions};
use serde_json::json;
use w10_boot1_support::{Log, base_config};

/// Refuses every request, and keeps its address and body.
#[derive(Default)]
struct Refusing(RefCell<Vec<(String, String)>>);

impl Fetch for Refusing {
    fn fetch(&self, url: &str, init: RequestInit) -> sb_rt::Task<Result<Response, Thrown>> {
        let body = match init.body {
            Some(FetchBody::Text(text)) => text,
            _ => String::new(),
        };
        self.0.borrow_mut().push((url.to_owned(), body));
        sb_rt::start(async { Ok(Response::new(400.0, Headers::new(), None)) })
    }
}

struct World {
    folder: TempDir,
    /// The `process.env` a skill writes to.
    skills: Rc<ProcessEnv>,
    http: Rc<Refusing>,
    host: BootHost,
}

/// The host of a start whose environment holds `HOME` alone.
fn world() -> World {
    // The providers and Slack ask for the process's logger.
    static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let logs = LOGS.get_or_init(|| TempDir::new("strada-live-logs"));
    create_logger("error", &logs.join("log.txt")).unwrap();
    let folder = TempDir::new("strada-live-env");
    let home = folder.path();
    let env = Env::from([("HOME".to_owned(), home.clone())]);
    let skills = ProcessEnv::from_entries(env.clone().into_iter().collect());
    let http = Rc::new(Refusing::default());
    let host = product_host(HostOptions {
        skill_env: skills.clone(),
        process: Rc::new(SystemProcess::new(env.clone())),
        env,
        install_root: home.clone(),
        module_dir: format!("{home}/dist/core"),
        nodehost_script: format!("{home}/host.mjs"),
        cwd: home,
        http: http.clone(),
    })
    .unwrap();
    World {
        folder,
        skills,
        http,
        host,
    }
}

#[test]
fn the_portal_trusts_the_origins_a_skill_names() {
    sb_rt::run(async {
        let world = world();
        let deps = world.host.channel_host.web.clone();
        let channel = WebChannel::new(3000.0, 3100.0, WebChannelOptions::default(), deps).unwrap();
        world
            .skills
            .set("WEB_TRUSTED_ORIGINS", "https://portal.example");
        let listener = channel.test_listener();
        let origin = [("Origin", "https://portal.example")];
        assert!(Ws::connect(listener.port(), "/", &origin).await.is_ok());
    })
    .unwrap();
}

/// Records the environment of each spawn; the child closes at once. Nothing runs.
#[derive(Default)]
struct FakeNpm(RefCell<Vec<SpawnSpec>>);

struct Gone;

impl Child for Gone {
    fn pid(&self) -> Option<i32> {
        None
    }
    fn kill(&self, _signal: &str) -> bool {
        false
    }
}

impl Host for FakeNpm {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        "/usr/bin/node".to_owned()
    }
    fn exists(&self, _path: &str) -> bool {
        true
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        self.0.borrow_mut().push(spec);
        sb_rt::set_timeout(0.0, move || {
            listener(ChildEvent::Close(ExitStatus {
                code: Some(0),
                signal: None,
            }));
        });
        Ok(Rc::new(Gone))
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }
}

const CHILD: &str = "STRADA_TEST_LIVE_ENV_CHILD";

#[test]
fn a_check_of_the_portal_runs_with_what_a_skill_set() {
    if std::env::var_os(CHILD).is_some() {
        sb_rt::run(check()).unwrap();
        return;
    }
    // The project directory comes from the process environment, which only a child of this
    // test binary can be given.
    let project = TempDir::new("strada-live-project");
    std::fs::write(project.join("package.json"), "{}").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "a_check_of_the_portal_runs_with_what_a_skill_set",
        ])
        .env(CHILD, "1")
        .env("UNITY_PROJECT_PATH", project.path())
        .env("GEMINI_API_KEY", "placeholder")
        .status()
        .unwrap();
    assert!(status.success());
}

async fn check() {
    let world = world();
    let npm = Rc::new(FakeNpm::default());
    let mut deps = world.host.channel_host.web.clone();
    deps.host = npm.clone();
    let channel = WebChannel::new(3000.0, 3100.0, WebChannelOptions::default(), deps).unwrap();
    world.skills.set("npm_config_invented", "of-a-skill");
    let listener = channel.test_listener();
    let ws = Ws::open(listener.port()).await;
    ws.send(&json!({ "type": "session_init" }));
    ws.wait_messages(2).await;
    let chat_id = ws.of_type("connected").last().unwrap()["chatId"]
        .as_str()
        .unwrap()
        .to_owned();
    channel.set_task_owner_resolver(Rc::new(move |_task| {
        let owner = chat_id.clone();
        let answer: LocalFuture<'static, Result<Option<String>, AppError>> =
            Box::pin(async move { Ok(Some(owner)) });
        answer
    }));
    ws.send(&json!({
        "type": "verify:check_criterion",
        "taskId": "task-1",
        "criterionId": "c1",
        "checkType": "build",
    }));
    until("the spawn", || !npm.0.borrow().is_empty()).await;
    let spawned = npm.0.borrow()[0].env.clone().unwrap();
    let passed = ("npm_config_invented".to_owned(), "of-a-skill".to_owned());
    assert!(spawned.contains(&passed), "{spawned:?}");
}

/// What `connect` hands Bolt, whose app is then refused.
async fn slack_options(world: &World) -> AppOptions {
    let asked: Rc<RefCell<Option<AppOptions>>> = Rc::default();
    let seen = asked.clone();
    let deps = SlackDeps {
        app: Rc::new(move |options| {
            *seen.borrow_mut() = Some(options);
            Err(SlackError::new("the test starts no app"))
        }),
        ..(world.host.channel_host.slack)()
    };
    let config = SlackConfig {
        bot_token: "invented".to_owned(),
        signing_secret: "invented".to_owned(),
        app_token: Some("invented".to_owned()),
        socket_mode: Some(true),
        ..SlackConfig::default()
    };
    let slack = SlackChannel::new(config, deps).unwrap();
    world.skills.set("HTTPS_PROXY", "http://127.0.0.1:9");
    world.skills.set("NO_PROXY", "direct.example");
    assert!(slack.connect().await.is_err());
    asked.take().unwrap()
}

#[test]
fn slack_goes_through_the_proxy_a_skill_names() {
    sb_rt::run(async {
        let agent = slack_options(&world()).await.agent.unwrap();
        assert_eq!(agent.proxy_href(), "http://127.0.0.1:9/");
        assert!(agent.bypasses("direct.example", 443));
    })
    .unwrap();
}

#[test]
fn the_dashboard_names_the_agent_as_a_skill_does() {
    let log = Log::new();
    let logger = log.logger;
    sb_rt::run(async move {
        let world = world();
        let mut config = base_config(&world.folder.path());
        config.dashboard.enabled = true;
        config.dashboard.port = 0.0;
        config.bind_host = "127.0.0.1".to_owned();
        config.websocket_dashboard.auth_token = None;
        let metrics = Rc::new(MetricsCollector::new());
        let host = world.host.dashboard_host.clone();
        let server = initialize_dashboard(&config, metrics, None, &host, logger)
            .await
            .unwrap()
            .unwrap();
        world.skills.set("STRADA_AGENT_NAME", "Invented Name");
        let reply = http(server.port(), "GET", "/api/identity", &[], b"").await;
        let body = String::from_utf8_lossy(&reply.body).into_owned();
        assert!(body.contains("\"agentName\":\"Invented Name\""), "{body}");
        server.stop().await;
    })
    .unwrap();
}

fn seat(name: &str, credential: ProviderCredential) -> ProviderConfig {
    ProviderConfig {
        name: name.to_owned(),
        credential,
        ..ProviderConfig::default()
    }
}

fn key() -> ProviderCredential {
    ProviderCredential {
        api_key: Some("invented".to_owned()),
        anthropic_auth_mode: Some(AnthropicAuthMode::ApiKey),
        ..ProviderCredential::default()
    }
}

/// The error of one call to a provider made now.
async fn call(world: &World, config: &ProviderConfig) -> AppError {
    let deps = &world.host.provider_deps.providers;
    let provider = create_provider(config, deps).unwrap();
    provider
        .chat(&"system".into(), Vec::new(), Vec::new(), None)
        .await
        .unwrap_err()
}

#[test]
fn an_opencode_provider_takes_the_effort_and_the_patience_a_skill_sets() {
    sb_rt::run(async {
        let world = world();
        world.skills.set("OPENCODE_REASONING_EFFORT", "high");
        world
            .skills
            .set("OPENCODE_FIRST_RESPONSE_TIMEOUT_MS", "1234");
        let deps = &world.host.provider_deps.providers;
        let made = create_provider(&seat("opencode", key()), deps).unwrap();
        let made = made.capabilities();
        assert_eq!(made.first_response_timeout_ms, Some(1234.0));
        assert_eq!(format!("{:?}", made.reasoning_effort), "Some(High)");
    })
    .unwrap();
}

#[test]
fn a_claude_provider_asks_the_address_a_skill_names() {
    sb_rt::run(async {
        let world = world();
        world
            .skills
            .set("ANTHROPIC_BASE_URL", "http://claude.example");
        call(&world, &seat("claude", key())).await;
        let asked = world.http.0.borrow()[0].0.clone();
        assert!(asked.starts_with("http://claude.example/"), "{asked}");
    })
    .unwrap();
}

#[test]
fn a_subscription_asks_for_the_model_a_skill_names() {
    sb_rt::run(async {
        let world = world();
        world.skills.set("OPENAI_MODEL", "invented-model");
        let credential = ProviderCredential {
            openai_auth_mode: Some(OpenAiAuthMode::ChatgptSubscription),
            openai_subscription_access_token: Some("invented".to_owned()),
            openai_subscription_account_id: Some("invented".to_owned()),
            ..ProviderCredential::default()
        };
        call(&world, &seat("openai", credential)).await;
        let asked = world.http.0.borrow()[0].1.clone();
        assert!(asked.contains("\"model\":\"invented-model\""), "{asked}");
    })
    .unwrap();
}

#[test]
fn a_subscription_signs_in_from_the_codex_folder_a_skill_names() {
    sb_rt::run(async {
        let world = world();
        let credential = ProviderCredential {
            openai_auth_mode: Some(OpenAiAuthMode::ChatgptSubscription),
            ..ProviderCredential::default()
        };
        let config = seat("openai", credential);
        let deps = &world.host.provider_deps.providers;
        // Made before the skill, asked after it: the folder is looked up at each call.
        let provider = create_provider(&config, deps).unwrap();
        let codex = world.folder.join("codex-of-a-skill");
        world.skills.set("CODEX_HOME", &codex);
        let error = provider
            .chat(&"system".into(), Vec::new(), Vec::new(), None)
            .await
            .unwrap_err();
        assert!(error.message.contains(&codex), "{}", error.message);
    })
    .unwrap();
}

#[test]
fn a_cooldown_is_capped_and_waited_for_as_a_skill_says() {
    sb_rt::run(async {
        let world = world();
        let health = &world.host.provider_health;
        world
            .skills
            .set("PROVIDER_HEALTH_MAX_QUOTA_COOLDOWN_MS", "600000");
        health.record_quota_hard_stop("groq", 3_600_000.0, "invented");
        let now = sb_rt::date_now();
        // Ten minutes, and the longest wait is one.
        assert_eq!(health.suggest_recovery_wait_ms(now, None), None);
        world
            .skills
            .set("PROVIDER_HEALTH_RECOVERY_WAIT_MS", "700000");
        // An hour, uncapped, would still be too long.
        assert!(health.suggest_recovery_wait_ms(now, None).is_some());
    })
    .unwrap();
}
