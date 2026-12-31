//! `src/core/bootstrap-stages.test.ts`: `finalizeChannelStartupStage` and its boot report.

#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::string_slice,
    clippy::type_complexity
)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
#[path = "w10_itg1_bootstrap_stages_support/mod.rs"]
mod support;
#[path = "w10_boot3_support/mod.rs"]
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, EmbeddingState,
};
use sb_app::core::bootstrap_stages::stage_finalization::{
    BeforeConnect, ChannelStartupParams, finalize_channel_startup_stage,
};
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Level;
use sb_log::logger::Logger;
use sb_log::runtime_paths::Env;
use sb_toolset::core::tool_registry::StradaMcpLoadFailure;
use sb_values::common::capability_contract::{BootReport, CapabilityDescriptor, CapabilityStatus};
use support::{logged, messages};
use w10_boot3_support::{TempDir, resolved, run};

/// A healthy channel that keeps the order of what it was part of.
struct Line(Rc<RefCell<Vec<&'static str>>>);

#[async_trait::async_trait(?Send)]
impl IChannelCore for Line {
    fn name(&self) -> String {
        "web".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        self.0.borrow_mut().push("connect");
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
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Channel for Line {}
impl IChannelAdapter for Line {}

/// What a case changes of the original's arguments.
#[derive(Default)]
struct Case {
    configure: Option<fn(&mut Config)>,
    provider_healthy: Option<bool>,
    before_connect: bool,
    daemon_mode: bool,
    strada_mcp_load_failure: Option<StradaMcpLoadFailure>,
    strada_deps: Option<StradaDepsStatus>,
    startup_notices: Vec<String>,
}

struct Finalized {
    report: BootReport,
    logger: &'static Logger,
    order: Vec<&'static str>,
}

fn finalize(case: Case) -> Finalized {
    run(async move {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        for folder in ["install/dist/core", "tmp", "home"] {
            std::fs::create_dir_all(format!("{root}/{folder}")).unwrap();
        }
        std::fs::write(format!("{root}/install/package.json"), "{}").unwrap();
        let mut config = stage::config(&root, &[]);
        if let Some(configure) = case.configure {
            configure(&mut config);
        }
        let logger = stage::logger(&root);
        let order: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let before = case.before_connect.then(|| {
            let order = order.clone();
            Box::new(move || {
                Box::pin(async move {
                    order.borrow_mut().push("handoff");
                    Ok(())
                }) as sb_contracts::LocalFuture<'static, Result<(), AppError>>
            }) as BeforeConnect
        });
        let env: Env = [
            ("STRADA_HOME", format!("{root}/home")),
            ("HOME", root.clone()),
            ("TMPDIR", format!("{root}/tmp")),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        let report = finalize_channel_startup_stage(ChannelStartupParams {
            before_channel_connect: before,
            channel: Rc::new(Line(order.clone())),
            logger,
            config: Rc::new(config),
            channel_type: "web".to_owned(),
            daemon_mode: case.daemon_mode,
            provider_healthy: case.provider_healthy,
            embedding_status: BootstrapEmbeddingStatus {
                state: EmbeddingState::Active,
                rag_enabled: true,
                configured_provider: "auto".to_owned(),
                configured_model: None,
                configured_dimensions: None,
                resolved_provider_name: None,
                resolution_source: None,
                active_dimensions: None,
                verified: true,
                using_hash_fallback: false,
                notice: None,
            },
            deployment_wired: false,
            alerting_wired: false,
            backup_wired: false,
            strada_mcp_runtime: None,
            strada_mcp_load_failure: case.strada_mcp_load_failure,
            strada_deps: case.strada_deps,
            primary_provider_supports_streaming: None,
            supervisor_wired: None,
            multi_agent_wired: false,
            delegation_wired: false,
            vault_retrieval: None,
            startup_notices: Rc::new(RefCell::new(case.startup_notices)),
            env,
            module_dir: format!("{root}/install/dist/core"),
        })
        .await
        .unwrap();
        let order = order.borrow().clone();
        Finalized {
            report,
            logger,
            order,
        }
    })
}

fn capability<'a>(report: &'a BootReport, id: &str) -> &'a CapabilityDescriptor {
    report.capabilities.iter().find(|c| c.id == id).unwrap()
}

#[test]
fn runs_channel_handoff_before_connect_and_emits_a_boot_report() {
    let done = finalize(Case {
        provider_healthy: Some(true),
        before_connect: true,
        startup_notices: vec!["provider warning".to_owned()],
        ..Case::default()
    });
    assert_eq!(done.order, ["handoff", "connect"]);
    assert_eq!(done.report.channel_type, "web");
    let reports: Vec<String> = logged(done.logger, Level::Info)
        .into_iter()
        .filter(|(message, _)| message == "Boot report")
        .map(|(_, meta)| meta)
        .collect();
    assert_eq!(reports.len(), 1);
    let meta = sb_js::json::parse(&reports[0]).unwrap();
    assert!(
        meta.as_object()
            .unwrap()
            .get("summary")
            .and_then(Value::as_str)
            .is_some()
    );
    assert!(
        messages(done.logger, Level::Warn).contains(&"Startup notice: provider warning".to_owned())
    );
}

#[test]
fn puts_a_refused_strada_mcp_and_the_strada_modules_state_into_the_boot_report() {
    let done = finalize(Case {
        provider_healthy: Some(true),
        strada_mcp_load_failure: Some(StradaMcpLoadFailure {
            refused: true,
            detail: "inside the Unity project; set STRADA_MCP_ALLOW_PROJECT_LOCAL=true".into(),
        }),
        strada_deps: Some(StradaDepsStatus {
            core_installed: true,
            core_path: Some("/games/test/Packages/Submodules/Strada.Core".into()),
            modules_installed: false,
            modules_path: None,
            modules_checkout: Some(StradaFrameworkCheckout {
                path: "/work/Strada.Modules".to_owned(),
                source: StradaDepInstallSource::SiblingCheckout,
                version: "1.0.0".into(),
                commit: Some("abc1234".to_owned()),
            }),
            mcp_installed: true,
            mcp_path: Some("/games/test/Packages/Submodules/Strada.MCP".to_owned()),
            mcp_version: "1.0.0".into(),
            warnings: Vec::new(),
            ..StradaDepsStatus::default()
        }),
        ..Case::default()
    });
    let mcp = capability(&done.report, "strada-mcp-runtime");
    assert!(mcp.status == CapabilityStatus::Degraded);
    assert!(
        mcp.detail.to_lowercase().contains("refused"),
        "{}",
        mcp.detail
    );
    let modules = &capability(&done.report, "strada-modules").detail;
    assert!(
        modules.contains("available (sibling abc1234), not installed in the project"),
        "{modules}"
    );
}

/// The original reads `bootstrap.ts`; here the composition file that finalizes the boot report,
/// sliced to the call, so that a mention elsewhere does not pass.
#[test]
fn is_handed_the_strada_mcp_load_failure_and_the_dependency_scan_by_bootstrap() {
    let source = include_str!("../src/core/bootstrap/compose/runtime.rs");
    let at = source.find("let params = ChannelStartupParams {");
    let at = at.expect("bootstrap never finalizes the boot report");
    let call = &source[at..];
    let call = &call[..call.find("finalize_channel_startup_stage(params)").unwrap()];
    assert!(
        call.contains(
            "strada_mcp_load_failure: phase.tool_registry.get_strada_mcp_load_failure(),"
        )
    );
    assert!(call.contains("strada_deps: Some("));
}

#[test]
fn says_multi_agent_was_skipped_when_the_daemon_off_boot_never_built_it() {
    let done = finalize(Case {
        configure: Some(|config| config.agent.enabled = true),
        ..Case::default()
    });
    assert!(capability(&done.report, "multi-agent").status == CapabilityStatus::Inactive);
    let warned = messages(done.logger, Level::Warn);
    assert!(
        warned.iter().any(|m| m
            .strip_prefix("Startup notice: Multi-agent ")
            .is_some_and(|rest| rest.contains("STRADA_DAEMON_ENABLED=false"))),
        "{warned:?}"
    );
}

#[test]
fn names_each_retired_setting_the_environment_still_sets() {
    let done = finalize(Case {
        configure: Some(|config| {
            config.retired_settings = Some(vec!["GOAL_MAX_PARALLEL".to_owned()]);
        }),
        daemon_mode: true,
        ..Case::default()
    });
    let named = "GOAL_MAX_PARALLEL is set but no longer read";
    let warned = messages(done.logger, Level::Warn);
    assert!(
        warned.iter().any(|m| m
            .strip_prefix("Startup notice: ")
            .and_then(|m| m.strip_prefix(named))
            .and_then(|m| m.strip_prefix(": "))
            .is_some_and(|rest| rest.contains("SUPERVISOR_MAX_PARALLEL_NODES"))),
        "{warned:?}"
    );
    assert!(
        done.report
            .startup_notices
            .iter()
            .any(|n| n.starts_with(named))
    );
}
