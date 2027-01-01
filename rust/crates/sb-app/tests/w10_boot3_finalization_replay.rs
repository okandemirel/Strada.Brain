//! The channel's start against what the original did, logged and reported
//! (`fixtures/sb-app/W10-BOOT3/record-finalization.ts`).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod boot_drive;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use boot_drive::{flag, get, list, object, report_value, snapshot_options, string, text};
use sb_app::core::boot_report::Surroundings;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, EmbeddingState,
};
use sb_app::core::bootstrap_stages::stage_finalization::{
    BeforeConnect, ChannelStartupParams, finalize_channel_startup_stage,
};
use sb_config::config::config::{load_config, reset_config_cache};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::Level;
use sb_log::logger::{Logger, LoggerConfig};
use sb_log::runtime_paths::Env;
use sb_replay::{Case, Outcome, TempDir};
use sb_toolset::core::tool_registry::StradaMcpLoadFailure;

/// What happened outside the log, each with the count of lines logged before it.
struct Seen {
    logger: &'static Logger,
    steps: RefCell<Vec<(usize, String)>>,
}

impl Seen {
    fn keep(&self, step: &str) {
        let logged = self.logger.ring_buffer().len();
        self.steps.borrow_mut().push((logged, step.to_owned()));
    }

    async fn step(&self, name: &str, how: &str) -> Result<(), AppError> {
        self.keep(&format!("{name} starts"));
        sb_rt::yield_now().await;
        if how == "fails" {
            return Err(AppError::new(format!("{name} failed")));
        }
        self.keep(&format!("{name} done"));
        Ok(())
    }

    /// The steps and the log lines in the order they came.
    fn all(&self) -> Value {
        let mut out = Vec::new();
        let steps = self.steps.borrow();
        let mut steps = steps.iter().peekable();
        let lines = self.logger.ring_buffer();
        for at in 0..=lines.len() {
            while let Some((_, step)) = steps.next_if(|(logged, _)| *logged == at) {
                out.push(string(step));
            }
            if let Some(line) = lines.get(at) {
                let level = match line.level {
                    Level::Error => "error",
                    Level::Warn => "warn",
                    Level::Info => "info",
                    _ => "debug",
                };
                out.push(list(vec![
                    string(level),
                    Value::String(line.message.clone()),
                    line.meta.clone().map_or(Value::Null, Value::Object),
                ]));
            }
        }
        list(out)
    }
}

struct Line {
    seen: Rc<Seen>,
    connect: String,
    healthy: bool,
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Line {
    fn name(&self) -> String {
        "invented".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        self.seen.step("connect", &self.connect).await
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        self.seen.keep("asked");
        self.healthy
    }
}

impl IChannelReceiver for Line {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Line {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        unreachable!("nothing is sent at the start")
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        unreachable!("nothing is sent at the start")
    }
}

impl Channel for Line {}
impl IChannelAdapter for Line {}

fn scanned() -> StradaDepsStatus {
    StradaDepsStatus {
        modules_unreferenced: Some("/m/Strada.Modules".to_owned()),
        ..StradaDepsStatus::default()
    }
}

fn start(case: &Case) -> Outcome {
    let temp = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let root = root.to_str().unwrap().to_owned();
    for made in ["unity/Assets", "home", "install/dist/core", "tmp"] {
        std::fs::create_dir_all(format!("{root}/{made}")).unwrap();
    }
    std::fs::write(format!("{root}/install/package.json"), "{}").unwrap();
    let input = &case.input;
    let no_folder = flag(get(input, "noFolder")) == Some(true);
    let folder = if no_folder { "none" } else { "tmp" };
    let mut env: Env = [
        ("STRADA_HOME", format!("{root}/home")),
        ("ANTHROPIC_API_KEY", ["invented", "-anthropic"].concat()),
        ("UNITY_PROJECT_PATH", format!("{root}/unity")),
        ("TMPDIR", format!("{root}/{folder}")),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    // `os.tmpdir()` reads these there.
    if cfg!(windows) {
        for name in ["TEMP", "TMP"] {
            env.insert(name.to_owned(), format!("{root}/{folder}"));
        }
    }
    for (name, value) in get(input, "envs").as_object().unwrap().iter() {
        env.insert(name.to_string_lossy(), text(value));
    }
    reset_config_cache();
    let config = load_config(Some(&env)).unwrap();
    let mut log = LoggerConfig::new("debug", format!("{root}/test.log").into());
    log.console = Box::new(std::io::sink());
    let logger: &'static Logger = Box::leak(Box::new(Logger::new(log).unwrap()));
    let seen = Rc::new(Seen {
        logger,
        steps: RefCell::default(),
    });

    let options = get(input, "options");
    let module_dir = format!("{root}/install/dist/core");
    let surroundings = Surroundings {
        env: env.clone(),
        module_dir: module_dir.clone(),
    };
    let given = snapshot_options(&config, surroundings, String::new(), options, None);
    let embedding = given.embedding_status.clone().unwrap();
    let before = get(input, "before").as_str().map(|how| {
        let (seen, how) = (seen.clone(), how.to_string_lossy());
        Box::new(move || {
            Box::pin(async move { seen.step("before", &how).await })
                as sb_contracts::LocalFuture<'static, Result<(), AppError>>
        }) as BeforeConnect
    });
    let notices = get(options, "startupNotices").as_array().unwrap();
    let params = ChannelStartupParams {
        before_channel_connect: before,
        channel: Rc::new(Line {
            seen: seen.clone(),
            connect: text(get(input, "connect")),
            healthy: given.channel_healthy == Some(true),
        }),
        logger,
        config: Rc::new((*config).clone()),
        channel_type: given.channel_type.clone(),
        daemon_mode: given.daemon_mode,
        provider_healthy: given.provider_healthy,
        embedding_status: BootstrapEmbeddingStatus {
            state: match text(get(get(options, "embeddingStatus"), "state")).as_str() {
                "active" => EmbeddingState::Active,
                "degraded" => EmbeddingState::Degraded,
                _ => EmbeddingState::Disabled,
            },
            rag_enabled: true,
            configured_provider: "auto".to_owned(),
            configured_model: None,
            configured_dimensions: None,
            resolved_provider_name: None,
            resolution_source: None,
            active_dimensions: None,
            verified: embedding.verified,
            using_hash_fallback: embedding.using_hash_fallback,
            notice: embedding.notice,
        },
        deployment_wired: given.deployment_wired,
        alerting_wired: given.alerting_wired,
        backup_wired: given.backup_wired,
        strada_mcp_runtime: given.strada_mcp_runtime.clone(),
        strada_mcp_load_failure: given.strada_mcp_load_failure.as_ref().map(|failure| {
            StradaMcpLoadFailure {
                refused: failure.refused,
                detail: failure.detail.as_str().into(),
            }
        }),
        strada_deps: (flag(get(input, "scan")) == Some(true)).then(scanned),
        primary_provider_supports_streaming: given.primary_provider_supports_streaming,
        supervisor_wired: flag(get(options, "supervisorWired")),
        multi_agent_wired: given.multi_agent_wired == Some(true),
        delegation_wired: given.delegation_wired == Some(true),
        vault_retrieval: given.vault_retrieval,
        startup_notices: Rc::new(RefCell::new(notices.iter().map(text).collect())),
        env,
        module_dir,
    };
    let done: Rc<RefCell<Option<Result<Value, AppError>>>> = Rc::default();
    let kept = done.clone();
    sb_rt::run(async move {
        let made = finalize_channel_startup_stage(params).await;
        *kept.borrow_mut() = Some(made.map(|report| report_value(&report)));
    })
    .unwrap();
    let (thrown, report) = match done.take().unwrap() {
        Ok(report) => (Value::Null, report),
        Err(error) => (string(&error.message), Value::Null),
    };
    let out = object(vec![
        ("seen", seen.all()),
        ("thrown", thrown),
        ("report", report),
    ]);
    let written = json::stringify(&out)
        .unwrap()
        .replace(&root.replace('\\', r"\\"), "$ROOT");
    Outcome::ok(json::parse(&written).unwrap())
}

#[test]
fn the_channel_s_start_matches_the_original() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-BOOT3/finalization.json");
    sb_replay::assert_replay(&fixture, start);
}
