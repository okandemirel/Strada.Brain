//! The calls only `heldout.ts` records.

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::device_run::MobilePlatform;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::DaemonTriggerStageDeps;
use sb_app::core::bootstrap_stages::device_installer::{
    DeviceSettings, HoldTarget, hold_to_owner_limits, make_device_installer,
};
use sb_app::core::bootstrap_stages::stage_daemon::{
    DaemonTriggersParams, load_daemon_triggers_stage,
};
use sb_app::core::bootstrap_stages::stage_runtime::campaign_wiring::make_campaign_messenger;
use sb_app::core::bootstrap_stages::stage_runtime::guardian_wiring::{
    make_guardian_play, make_guardian_verify,
};
use sb_app::core::bootstrap_stages::stage_runtime::tools::StageTools;
use sb_app::core::file_watch_backend::NativeFileWatchBackend;
use sb_channels::channels::hub::hub_channel::{HubMember, Optional};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::daemon::daemon_types::TriggerType;
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::real_tree_guardian::RealTreeVerifier;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Level;
use sb_log::logger::{Logger, LoggerConfig};
use sb_log::runtime_paths::Env;
use sb_replay::{Case, Outcome};

use super::{flag, object, said, taken, text, tools};

const LIST: &str = "unity_list_install_targets";

pub fn run(case: &Case, root: &str) -> Outcome {
    match case.op.as_str() {
        "guardianVerify" => guardian(case, "unity_verify_change", make_guardian_verify),
        "guardianPlay" => guardian(case, "unity_playthrough", make_guardian_play),
        "install" => install(case),
        "limits" => limits(case),
        "messenger" => messenger(case),
        "loadTriggers" => load_triggers(case, root),
        other => panic!("unknown op {other}"),
    }
}

fn drive<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(future).unwrap()
}

fn guardian(
    case: &Case,
    tool: &'static str,
    make: fn(Rc<dyn StageTools>) -> RealTreeVerifier,
) -> Outcome {
    let (tools, calls) = tools(case, tool);
    let answer = drive(async move { make(tools)("/invented/project".to_owned()).await }).unwrap();
    Outcome::ok(object(vec![
        (
            "answer",
            Some(object(vec![
                ("ok", Some(Value::Bool(answer.ok))),
                ("ran", answer.ran.map(Value::Bool)),
                ("detail", Some(Value::String(answer.detail))),
            ])),
        ),
        ("calls", Some(taken(&calls))),
    ]))
}

fn settings(case: &Case) -> DeviceSettings {
    let settings = case.input.get("settings").unwrap();
    DeviceSettings {
        device_id: text(settings, "deviceId"),
        allow_provisioning_updates: flag(settings, "allowProvisioningUpdates"),
    }
}

/// The two device tools, each answering its text, or failing where the case has none.
struct Devices {
    offered: Vec<String>,
    listed: Option<JsString>,
    answer: Option<JsString>,
    calls: Rc<RefCell<Vec<Value>>>,
}

impl StageTools for Devices {
    fn available_tool_names(&self) -> Vec<String> {
        self.offered.clone()
    }

    fn run(
        &self,
        name: &str,
        input: Object,
        context: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        self.calls.borrow_mut().push(object(vec![
            ("name", Some(name.into())),
            ("input", Some(Value::Object(input))),
            (
                "context",
                Some(object(vec![
                    ("projectPath", Some(context.project_path.as_str().into())),
                    (
                        "workingDirectory",
                        Some(context.working_directory.as_str().into()),
                    ),
                    ("readOnly", Some(Value::Bool(context.read_only))),
                ])),
            ),
        ]));
        let said = if name == LIST {
            &self.listed
        } else {
            &self.answer
        };
        let answer = match said {
            Some(content) => Ok(ToolExecutionResult {
                content: content.clone(),
                is_error: Some(true),
                metadata: None,
            }),
            None => Err(AppError::new(format!("{name} broke"))),
        };
        Box::pin(std::future::ready(answer))
    }

    fn input_schema_of(&self, _: &str) -> Option<Object> {
        None
    }
}

/// Where one tool is held; no tool, as the registry without `get`.
#[derive(Default)]
struct Kept(RefCell<Option<Rc<dyn ITool>>>);

impl HoldTarget for Kept {
    fn tool(&self, _: &str) -> Option<Rc<dyn ITool>> {
        self.0.borrow().clone()
    }

    fn replace_tool(&self, _: &Rc<dyn ITool>, held: Rc<dyn ITool>) {
        *self.0.borrow_mut() = Some(held);
    }
}

fn string(case: &Case, key: &str) -> Option<JsString> {
    case.input.get(key).and_then(Value::as_str).cloned()
}

fn install(case: &Case) -> Outcome {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let offered = case.input.get("offered").and_then(Value::as_array).unwrap();
    let devices = Devices {
        offered: offered
            .iter()
            .map(|n| n.as_str().unwrap().to_string_lossy())
            .collect(),
        listed: string(case, "listed"),
        answer: string(case, "answer"),
        calls: calls.clone(),
    };
    let installer = make_device_installer(Rc::new(devices), &Kept::default(), settings(case), None);
    let platform = if text(&case.input, "platform").as_deref() == Some("ios") {
        MobilePlatform::Ios
    } else {
        MobilePlatform::Android
    };
    let named = installer.names_a_device();
    let exports = installer.simulator_export("/p").is_some();
    let answered = drive(async move {
        installer
            .install("/p", &"/p/Game.apk".into(), platform, "run-9")
            .await
    });
    let answer = match answered {
        Ok(answer) => object(vec![
            ("content", Some(Value::String(answer.content))),
            ("receipt", said(&answer.receipt)),
            ("unavailable", answer.unavailable.map(Value::Bool)),
            ("note", said(&answer.note)),
        ]),
        Err(error) => object(vec![("thrown", Some(error.message.as_str().into()))]),
    };
    Outcome::ok(object(vec![
        ("named", Some(Value::Bool(named))),
        ("exports", Some(Value::Bool(exports))),
        ("answer", Some(answer)),
        ("calls", Some(taken(&calls))),
    ]))
}

/// The registered install tool.
struct Installs {
    says: JsString,
    passed: Rc<RefCell<Vec<Object>>>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Installs {
    fn name(&self) -> String {
        "unity_install_player".to_owned()
    }
    fn description(&self) -> String {
        String::new()
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(
        &self,
        input: Object,
        _: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.passed.borrow_mut().push(input);
        Ok(ToolExecutionResult {
            content: self.says.clone(),
            is_error: Some(true),
            metadata: None,
        })
    }
}

impl ITool for Installs {}

fn limits(case: &Case) -> Outcome {
    let passed: Rc<RefCell<Vec<Object>>> = Rc::default();
    let kept = Kept(RefCell::new(Some(Rc::new(Installs {
        says: string(case, "said").unwrap(),
        passed: passed.clone(),
    }))));
    hold_to_owner_limits(&kept, &settings(case));
    // A second holder with other settings adds nothing.
    hold_to_owner_limits(
        &kept,
        &DeviceSettings {
            device_id: Some("PHONE-1".to_owned()),
            allow_provisioning_updates: Some(true),
        },
    );
    let tool = kept.tool("").unwrap();
    let worker = case.input.get("worker").and_then(Value::as_object).unwrap();
    let worker = worker.clone();
    let result = drive(async move { tool.execute(worker, ToolContext::default()).await }).unwrap();
    let mut passed = passed.take();
    assert_eq!(passed.len(), 1);
    Outcome::ok(object(vec![
        ("passed", passed.pop().map(Value::Object)),
        (
            "result",
            Some(object(vec![
                ("content", Some(Value::String(result.content))),
                ("isError", result.is_error.map(Value::Bool)),
            ])),
        ),
    ]))
}

/// A channel that keeps what it was sent; `told` is what it can say of a delivery.
struct Line {
    told: Option<bool>,
    fails: bool,
    events: Rc<RefCell<Vec<String>>>,
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Line {
    fn name(&self) -> String {
        "invented".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Line {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Line {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        unreachable!("the messenger sends markdown")
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.events
            .borrow_mut()
            .push(format!("{chat_id}: {markdown}"));
        if self.fails {
            return Err(AppError::new("gone"));
        }
        Ok(())
    }
}

impl Channel for Line {}
impl IChannelAdapter for Line {}

impl HubMember for Line {
    fn markdown_delivered<'a>(
        &'a self,
        chat_id: &'a str,
        markdown: &'a JsString,
    ) -> Optional<'a, bool> {
        let told = self.told?;
        Some(Box::pin(async move {
            self.send_markdown(chat_id, markdown, None).await?;
            Ok(told)
        }))
    }
}

fn messenger(case: &Case) -> Outcome {
    let events: Rc<RefCell<Vec<String>>> = Rc::default();
    let line = Line {
        told: flag(&case.input, "told"),
        fails: text(&case.input, "told").is_some(),
        events: events.clone(),
    };
    let after = events.clone();
    let send = make_campaign_messenger(
        Rc::new(line),
        Rc::new(move || after.borrow_mut().push("after".to_owned())),
    );
    let sent = drive(async move {
        send(
            "chat".to_owned(),
            "text api_key=abcdefghijklmnopqrstuvwxyz123456 end".into(),
        )
        .await
    });
    events.borrow_mut().push(match sent {
        Ok(()) => "resolved".to_owned(),
        Err(error) => format!("threw {}", error.message),
    });
    let events = events.take();
    Outcome::ok(Value::Array(
        events.iter().map(|e| e.as_str().into()).collect(),
    ))
}

fn load_triggers(case: &Case, root: &str) -> Outcome {
    std::fs::create_dir_all(format!("{root}/Assets")).unwrap();
    let file = format!("{root}/HEARTBEAT.md");
    match text(&case.input, "prepare").as_deref() {
        Some("directory") => std::fs::create_dir(&file).unwrap(),
        Some("bytes") => std::fs::write(&file, super::bytes("fffe23c3280a")).unwrap(),
        _ => {
            if let Some(content) = text(&case.input, "content") {
                std::fs::write(&file, content.replace("$ROOT", root)).unwrap();
            }
        }
    }
    let mut log = LoggerConfig::new("debug", format!("{root}/test.log").into());
    log.console = Box::new(std::io::sink());
    let logger: &'static Logger = Box::leak(Box::new(Logger::new(log).unwrap()));
    let mut config =
        (*sb_config::config::config::load_config(Some(&environment(root))).unwrap()).clone();
    config.daemon.timezone = text(&case.input, "timezone").unwrap_or_default();
    config.daemon.heartbeat.heartbeat_file =
        text(&case.input, "file").unwrap().replace("$ROOT", root);
    config.daemon.triggers.checklist_morning_hour = 9.0;
    config.daemon.triggers.checklist_afternoon_hour = 14.0;
    config.daemon.triggers.checklist_evening_hour = 18.0;
    config.daemon.triggers.default_debounce_ms = 250.0;
    let suffix = text(&case.input, "suffix").unwrap_or_default();
    let project = format!("{root}{suffix}");
    let seen = drive(async move {
        let registry = Rc::new(TriggerRegistry::new());
        let loaded = load_daemon_triggers_stage(
            DaemonTriggersParams {
                config: &config,
                logger,
                trigger_registry: registry.clone(),
                project_root: Some(project),
                file_watch: Rc::new(NativeFileWatchBackend),
                env: &Env::default(),
                module_dir: "/invented/dist/core",
            },
            &DaemonTriggerStageDeps::default(),
        );
        let (thrown, path, webhooks) = match &loaded {
            Ok(result) => (
                Value::Null,
                result.heartbeat_path.as_str().into(),
                Value::Array(
                    result
                        .webhook_triggers
                        .keys()
                        .map(|name| name.as_str().into())
                        .collect(),
                ),
            ),
            Err(error) => (
                object(vec![
                    ("name", Some(error.name.as_str().into())),
                    ("message", Some(error.message.as_str().into())),
                    (
                        "code",
                        Some(error.code.as_deref().map_or(Value::Null, Into::into)),
                    ),
                ]),
                Value::Null,
                Value::Null,
            ),
        };
        let all = registry.get_all();
        let triggers = all.iter().map(|trigger| {
            let meta = trigger.metadata();
            object(vec![
                ("name", Some(meta.name.as_str().into())),
                ("description", Some(Value::String(meta.description))),
                (
                    "type",
                    Some(
                        match meta.r#type {
                            TriggerType::Cron => "cron",
                            TriggerType::FileWatch => "file-watch",
                            TriggerType::Checklist => "checklist",
                            TriggerType::Webhook => "webhook",
                            _ => "another",
                        }
                        .into(),
                    ),
                ),
                (
                    "cooldown",
                    Some(match meta.cooldown_seconds {
                        None => Value::Null,
                        Some(n) if n.is_nan() => "NaN".into(),
                        Some(n) => Value::Number(n),
                    }),
                ),
            ])
        });
        let triggers = Value::Array(triggers.collect());
        for trigger in &all {
            if let Some(disposed) = trigger.dispose() {
                disposed.await.unwrap();
            }
        }
        object(vec![
            ("thrown", Some(thrown)),
            ("path", Some(path)),
            ("webhooks", Some(webhooks)),
            ("triggers", Some(triggers)),
        ])
    });
    let logged = logger.ring_buffer().into_iter().map(|entry| {
        Value::Array(vec![
            match entry.level {
                Level::Error => "error",
                Level::Warn => "warn",
                Level::Info => "info",
                _ => "debug",
            }
            .into(),
            Value::String(entry.message),
            entry.meta.map_or(Value::Null, Value::Object),
        ])
    });
    let mut seen = seen.as_object().unwrap().clone();
    seen.insert("logged", Value::Array(logged.collect()));
    let json = sb_js::json::stringify(&Value::Object(seen)).unwrap();
    // The folder in JSON text, and in a string that is itself JSON text.
    let once = root.replace('\\', r"\\");
    let masked = json
        .replace(&once.replace('\\', r"\\"), "$ROOT")
        .replace(&once, "$ROOT");
    Outcome::ok(sb_js::json::parse(&masked).unwrap())
}

/// A configuration of nothing but what loading one asks for.
fn environment(root: &str) -> Env {
    let key = ["invented", "-anthropic"].concat();
    [
        ("ANTHROPIC_API_KEY", key.as_str()),
        ("UNITY_PROJECT_PATH", root),
        ("HOME", root),
        ("STRADA_HOME", root),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect()
}
