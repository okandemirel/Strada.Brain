//! `core/setup-doctor.ts`: what `strada doctor` checks and says.

use std::rc::Rc;

use sb_config::config::config::load_process_config;
use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_config::config::strada_deps::{
    DepsHost, MatrixRowStatus, ProjectMatrixRow, ProjectRequirement, ProjectSupportOptions,
    ProjectSupportVerdict, StradaDependencyOverrides, StradaDepsStatus, check_strada_deps,
    evaluate_project_support, format_project_matrix,
};
use sb_js::json::Value;
use sb_js::number::{number_to_string, parse_int};
use sb_js::{DepthGuard, JsString, path, template_string, trim};
use sb_log::runtime_paths::{self, Env, Platform, RuntimePathOptions};
use sb_net::net::Fetch;
use sb_proc::host::Host;
use sb_providers::common::claude_subscription_auth::{
    InspectClaudeSubscriptionAuthOptions, inspect_claude_subscription_auth,
};
use sb_providers::common::cli_process::SpawnSync;
use sb_providers::common::openai_subscription_auth::{
    InspectOpenAiSubscriptionAuthOptions, inspect_open_ai_subscription_auth,
};
use sb_retrieval::rag::embeddings::embedding_resolver::{
    describe_embedding_resolution_failure, resolve_embedding_provider,
};
use sb_rt::start;
use sb_values::common::launcher_guidance::{
    get_packaged_app_home_description, get_source_launcher_command, get_source_setup_command,
};

use super::auto_updater::{
    AutoUpdateConfig, AutoUpdater, AutoUpdaterOptions, BackgroundExecutorLike, InstallMethod,
    Machine,
};
use super::boot_report::{
    CapabilitySnapshotOptions, EmbeddingState, EmbeddingStatusLike, HealthStatus,
    StradaMcpRuntimeStatusLike, SupervisorWired, Surroundings, build_capability_snapshot,
    summarize_capability_health,
};
use super::chain_readiness::{
    ChainReadinessState, ChainReadinessVerdict, evaluate_chain_readiness,
};
use super::channel_activity_registry::ChannelActivityRegistry;
use super::provider_config::{
    collect_provider_credentials, detect_configured_response_providers,
    has_configured_anthropic_subscription, normalize_provider_names,
};
use super::response_provider_preflight::Preflight;

/// Nesting at which Node gives up on an array it joins into a text.
const JOIN_DEPTH: usize = 4_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoctorStatus {
    Pass,
    Warn,
    Fail,
}

impl DoctorStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub label: &'static str,
    pub status: DoctorStatus,
    pub detail: JsString,
    pub fix: Option<JsString>,
    /// The provider chain verdict shared with setup and boot.
    pub readiness: Option<ChainReadinessVerdict>,
    /// The supported project matrix, when this check evaluated it.
    pub matrix: Option<ProjectSupportVerdict>,
}

#[derive(Clone, Debug)]
pub struct DoctorReport {
    pub status: DoctorStatus,
    pub checks: Vec<DoctorCheck>,
}

/// What a check threw; the command ends with it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DoctorError {
    #[error("{0}")]
    Thrown(String),
}

fn failure(message: String) -> DoctorError {
    DoctorError::Thrown(message)
}

/// What the doctor takes from the process it runs in.
#[derive(Clone)]
pub struct DoctorDeps {
    /// `process.env`, the `.env` laid under it.
    pub env: Env,
    /// The folder the original's module is in, `dist/core` of the install.
    pub module_dir: String,
    /// `process.versions.node`: of the Node the launcher runs.
    pub node_version: String,
    /// Runs the commands of the install method check.
    pub host: Rc<dyn Host>,
    /// `process.pid`.
    pub pid: f64,
    pub preflight: Preflight,
    pub deps_host: Rc<DepsHost>,
    pub spawn_sync: Rc<dyn SpawnSync>,
    /// `fetch` of the embedding providers.
    pub fetch: Rc<dyn Fetch>,
    /// `console.log`.
    pub log: Rc<dyn Fn(&JsString)>,
}

#[derive(Clone, Default)]
pub struct DoctorOptions {
    pub install_root: Option<String>,
    pub config_root: Option<String>,
    pub node_version: Option<String>,
    pub platform: Option<String>,
    /// `loadConfigSafe()` when absent.
    pub config_result: Option<Result<Rc<Config>, String>>,
}

fn text(s: impl AsRef<str>) -> JsString {
    s.as_ref().into()
}

fn line(parts: &[&JsString]) -> JsString {
    JsString::from_units(
        parts
            .iter()
            .flat_map(|p| p.units().iter().copied())
            .collect(),
    )
}

/// `parts.join(" ")`.
fn joined(parts: &[JsString]) -> JsString {
    let space = [u16::from(b' ')];
    JsString::from_units(
        parts
            .iter()
            .map(JsString::units)
            .collect::<Vec<_>>()
            .join(&space[..]),
    )
}

fn check(
    id: &'static str,
    label: &'static str,
    status: DoctorStatus,
    detail: JsString,
) -> DoctorCheck {
    DoctorCheck {
        id,
        label,
        status,
        detail,
        fix: None,
        readiness: None,
        matrix: None,
    }
}

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

fn format_status(status: DoctorStatus) -> &'static str {
    match status {
        DoctorStatus::Pass => "PASS",
        DoctorStatus::Warn => "WARN",
        DoctorStatus::Fail => "FAIL",
    }
}

fn overall(checks: &[DoctorCheck]) -> DoctorStatus {
    if checks.iter().any(|c| c.status == DoctorStatus::Fail) {
        DoctorStatus::Fail
    } else if checks.iter().any(|c| c.status == DoctorStatus::Warn) {
        DoctorStatus::Warn
    } else {
        DoctorStatus::Pass
    }
}

/// The names of the chain as the doctor reads them: trimmed, in their own case.
fn chain_entries(config: &Config) -> Vec<String> {
    config
        .provider_chain
        .as_deref()
        .map_or_else(Vec::new, |chain| {
            chain
                .split(',')
                .map(|entry| trim(entry).to_owned())
                .filter(|entry| !entry.is_empty())
                .collect()
        })
}

fn summarize_response_worker(config: &Config) -> String {
    let chain = chain_entries(config).join(", ");
    let claude = if has_configured_anthropic_subscription(config) {
        "Claude can use the configured subscription auth token."
    } else {
        "Claude uses API billing when selected."
    };
    let openai = if config.openai_auth_mode == OpenAiAuthMode::ChatgptSubscription {
        "OpenAI conversation turns can reuse the local ChatGPT/Codex subscription session."
    } else {
        "OpenAI uses API billing when selected."
    };
    if chain.is_empty() {
        format!("Strada control plane ready. {claude} {openai}")
    } else {
        format!(
            "Strada control plane ready. Primary orchestration pool: {chain}. {claude} {openai}"
        )
    }
}

/// The supported project matrix as one check: a `required` row that is missing or unsupported
/// fails, an undetermined row or a `recommended` gap warns, a row not measured moves nothing.
fn project_matrix_check(matrix: ProjectSupportVerdict) -> DoctorCheck {
    let gap = |row: &&ProjectMatrixRow, requirement: ProjectRequirement| {
        row.requirement == requirement
            && matches!(
                row.status,
                MatrixRowStatus::Missing | MatrixRowStatus::Unsupported
            )
    };
    let blocking: Vec<_> = matrix
        .rows
        .iter()
        .filter(|r| gap(r, ProjectRequirement::Required))
        .collect();
    let recommended: Vec<_> = matrix
        .rows
        .iter()
        .filter(|r| gap(r, ProjectRequirement::Recommended))
        .collect();
    let undetermined: Vec<_> = matrix
        .rows
        .iter()
        .filter(|r| r.status == MatrixRowStatus::Unknown)
        .collect();

    let status = if !blocking.is_empty() {
        DoctorStatus::Fail
    } else if !undetermined.is_empty() || !recommended.is_empty() {
        DoctorStatus::Warn
    } else {
        DoctorStatus::Pass
    };

    let named_rows: Vec<_> = blocking
        .iter()
        .chain(&recommended)
        .chain(&undetermined)
        .collect();
    let named = joined(
        &named_rows
            .iter()
            .map(|r| line(&[&text(format!("{} — ", r.label)), &r.detail]))
            .collect::<Vec<_>>(),
    );
    let unmeasured = joined(
        &matrix
            .rows
            .iter()
            .filter(|r| r.status == MatrixRowStatus::NotMeasured)
            .map(|r| line(&[&text(format!("NOT MEASURED — {}: ", r.label)), &r.detail]))
            .collect::<Vec<_>>(),
    );
    let fixes: Vec<&str> = named_rows
        .iter()
        .filter_map(|r| r.fix.as_deref())
        .filter(|f| !f.is_empty())
        .collect();
    let parts: Vec<JsString> = [text(&matrix.summary), named, unmeasured]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect();
    let fix = (!fixes.is_empty()).then(|| text(fixes.join(" ")));

    DoctorCheck {
        fix,
        matrix: Some(matrix),
        ..check(
            "project-matrix",
            "Supported project matrix",
            status,
            joined(&parts),
        )
    }
}

struct Idle;

impl BackgroundExecutorLike for Idle {
    fn has_running_tasks(&self) -> bool {
        false
    }
}

fn exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

fn install_method_of(deps: &DoctorDeps, install_root: &str) -> InstallMethod {
    AutoUpdater::new(
        AutoUpdateConfig {
            enabled: true,
            interval_hours: 6.0,
            idle_timeout_min: 5.0,
            channel: sb_config::config::config_types::UpdateChannel::Latest,
            notify: false,
            auto_restart: false,
            auto_restart_delay_ms: None,
            build_timeout_min: None,
        },
        Rc::new(ChannelActivityRegistry::new(None, None, None)),
        Rc::new(Idle),
        Machine {
            env: deps.env.clone(),
            host: deps.host.clone(),
            pid: deps.pid,
            module_dir: deps.module_dir.clone(),
            terminate_self: Rc::new(|| {}),
        },
        AutoUpdaterOptions {
            install_root: Some(install_root.to_owned()),
            ..AutoUpdaterOptions::default()
        },
    )
    .detect_install_method()
}

pub async fn collect_doctor_report(
    options: DoctorOptions,
    deps: &DoctorDeps,
) -> Result<DoctorReport, DoctorError> {
    let platform = options
        .platform
        .unwrap_or_else(|| sb_values::common::launcher_guidance::process_platform().to_owned());
    let platform = platform.as_str();
    let runtime = runtime_paths::resolve_runtime_paths(&RuntimePathOptions {
        env: Some(deps.env.clone()),
        module_dir: Some(deps.module_dir.clone()),
        platform: Some(if platform == "win32" {
            Platform::Win32
        } else {
            Platform::Posix
        }),
        ..RuntimePathOptions::default()
    });
    let install_root = options.install_root.unwrap_or(runtime.install_root);
    let config_root = options.config_root.unwrap_or(runtime.config_root);
    let config_result = options
        .config_result
        .unwrap_or_else(|| load_process_config(&deps.env).map_err(|e| e.to_string()));
    let node_version = options
        .node_version
        .unwrap_or_else(|| deps.node_version.clone());
    let mut checks = Vec::new();

    let major = parse_int(node_version.split('.').next().unwrap_or("0"), 10);
    let supported = major >= 20.0;
    let mut node = check(
        "node",
        "Node.js",
        if supported {
            DoctorStatus::Pass
        } else {
            DoctorStatus::Fail
        },
        text(format!("Detected Node.js {node_version}.")),
    );
    node.fix = (!supported).then(|| text("Install Node.js 20 or newer before running Strada."));
    checks.push(node);

    let method = install_method_of(deps, &install_root);
    checks.push(check(
        "install-method",
        "Install method",
        DoctorStatus::Pass,
        text(format!(
            "Detected {} install rooted at {install_root}.",
            method.as_str()
        )),
    ));

    let inside = |parts: &[&str]| {
        let mut all = vec![install_root.as_str()];
        all.extend_from_slice(parts);
        exists(&path::join(&all))
    };
    let build_ready = inside(&["dist", "index.js"])
        && inside(&["dist", "channels", "web", "static", "index.html"]);
    let source_ready =
        inside(&["package.json"]) && inside(&["src", "index.ts"]) && inside(&["node_modules"]);
    let from_source = method == InstallMethod::Git && source_ready;
    let mut build = check(
        "build",
        "Build artifacts",
        if build_ready {
            DoctorStatus::Pass
        } else if from_source {
            DoctorStatus::Warn
        } else {
            DoctorStatus::Fail
        },
        text(if build_ready {
            "CLI and embedded web dashboard assets are built.".to_owned()
        } else if from_source {
            format!(
                "Built dist/ artifacts are missing, but this source checkout can still run through `{}` or the installed bare `strada` command.",
                get_source_launcher_command(platform)
            )
        } else {
            "Built CLI/web assets are missing from dist/.".to_owned()
        }),
    );
    build.fix = (!build_ready).then(|| {
        text(if from_source {
            format!(
                "Optional: run `cd \"{install_root}\" && npm run bootstrap` if you want dist/ artifacts for this source checkout."
            )
        } else {
            format!("Run `cd \"{install_root}\" && npm run bootstrap` from the source checkout.")
        })
    });
    checks.push(build);

    let setup = |mode: Option<&str>| get_source_setup_command(platform, mode);
    match &config_result {
        _ if !exists(&path::join(&[&config_root, ".env"])) => {
            let mut missing = check(
                "config",
                "Configuration",
                DoctorStatus::Fail,
                text(format!("No .env file was found in {config_root}.")),
            );
            missing.fix = Some(text(format!(
                "Run `{}`, `{}`, or `npm run setup:web`.",
                setup(Some("web")),
                setup(Some("terminal"))
            )));
            checks.push(missing);
        }
        Err(error) => {
            let mut invalid = check(
                "config",
                "Configuration",
                DoctorStatus::Fail,
                text(format!("Config validation failed: {error}")),
            );
            invalid.fix = Some(text(format!(
                "Re-run `{}` or `{}` and save a valid configuration.",
                setup(Some("web")),
                setup(Some("terminal"))
            )));
            checks.push(invalid);
        }
        Ok(config) => configured_checks(config, platform, &install_root, deps, &mut checks).await?,
    }

    Ok(DoctorReport {
        status: overall(&checks),
        checks,
    })
}

/// The checks of a configuration that loads.
async fn configured_checks(
    config: &Config,
    platform: &str,
    install_root: &str,
    deps: &DoctorDeps,
    checks: &mut Vec<DoctorCheck>,
) -> Result<(), DoctorError> {
    let setup = || get_source_setup_command(platform, None);
    checks.push(check(
        "config",
        "Configuration",
        DoctorStatus::Pass,
        text(format!(
            "Loaded .env successfully. Language={}, web port={}.",
            config.language.as_str(),
            number_to_string(config.web.port)
        )),
    ));

    // One dependency scan feeds both the matrix and the capability snapshot.
    let overrides = StradaDependencyOverrides::from(&config.strada);
    let strada_deps = check_strada_deps(
        &deps.deps_host,
        &config.unity_project_path,
        Some(&overrides),
        None,
    );
    checks.push(project_matrix_check(
        evaluate_project_support(
            &deps.deps_host,
            &ProjectSupportOptions {
                unity_project_path: Some(config.unity_project_path.clone()),
                config: Some(overrides),
                deps: Some(strada_deps.clone()),
                unity_editor_path: config
                    .strada
                    .unity_editor_path
                    .clone()
                    .or_else(|| deps.env.get("STRADA_UNITY_BIN").cloned()),
            },
        )
        .map_err(|e| failure(e.message))?,
    ));

    checks.push(provider_check(config, platform, deps).await?);

    let chain = chain_entries(config);
    let in_chain = |name: &str| chain.iter().any(|c| c == name);
    let claude_in_pool = if chain.is_empty() {
        set(&config.anthropic_api_key) || has_configured_anthropic_subscription(config)
    } else {
        in_chain("claude") || in_chain("anthropic")
    };
    let only_worker = chain.len() <= 1;
    let worker_status = |ok: bool| {
        if ok {
            DoctorStatus::Pass
        } else if only_worker {
            DoctorStatus::Fail
        } else {
            DoctorStatus::Warn
        }
    };
    if claude_in_pool && config.anthropic_auth_mode == Some(AnthropicAuthMode::ClaudeSubscription) {
        let inspection = inspect_claude_subscription_auth(InspectClaudeSubscriptionAuthOptions {
            auth_token: config.anthropic_auth_token.clone(),
            env: Some(&deps.env),
            platform: None,
            spawn_sync: Some(deps.spawn_sync.as_ref()),
        })
        .map_err(|e| failure(e.message))?;
        let mut session = check(
            "claude-subscription",
            "Claude subscription token",
            worker_status(inspection.ok),
            text(if inspection.ok {
                inspection.detail.clone()
            } else {
                format!(
                    "{} Claude conversation turns will fail until you add a token or switch Claude to API-key mode.",
                    inspection.detail
                )
            }),
        );
        session.fix = (!inspection.ok).then(|| {
            text(format!(
                "Run `claude auth login --claudeai`, then `claude setup-token`, paste the generated token into setup, or re-run `{}` and switch Claude to API-key mode.",
                setup()
            ))
        });
        checks.push(session);
    }

    let subscription = config.openai_auth_mode == OpenAiAuthMode::ChatgptSubscription;
    let openai_in_pool = if chain.is_empty() {
        subscription
    } else {
        in_chain("openai")
    };
    if openai_in_pool && subscription {
        let owned = |t: &Option<String>| t.as_deref().map(JsString::from);
        let inspection = inspect_open_ai_subscription_auth(&InspectOpenAiSubscriptionAuthOptions {
            auth_file: config.openai_chatgpt_auth_file.clone(),
            access_token: owned(&config.openai_subscription_access_token),
            account_id: owned(&config.openai_subscription_account_id),
            env: Some(deps.env.clone()),
            now_ms: None,
            grace_ms: None,
        })
        .map_err(|e| failure(e.message))?;
        let mut session = check(
            "openai-subscription",
            "OpenAI subscription session",
            worker_status(inspection.ok),
            text(if inspection.ok {
                inspection.detail.clone()
            } else {
                format!(
                    "{} OpenAI conversation turns will fail until you sign in again or switch auth mode.",
                    inspection.detail
                )
            }),
        );
        session.fix = (!inspection.ok).then(|| {
            text(format!(
                "Sign in again with Codex/ChatGPT on this machine, or re-run `{}` and switch OpenAI to API-key mode.",
                setup()
            ))
        });
        checks.push(session);
    }

    let embeds = |deps: &DoctorDeps| resolve_embedding_provider(config, deps.fetch.clone());
    if !config.rag.enabled {
        let mut embeddings = check(
            "embeddings",
            "Embeddings / RAG",
            DoctorStatus::Warn,
            text("RAG is disabled in the current config."),
        );
        embeddings.fix = Some(text(
            "Enable RAG in setup or set `RAG_ENABLED=true` with an embedding-capable provider.",
        ));
        checks.push(embeddings);
    } else {
        let resolution = embeds(deps);
        let mut embeddings = check(
            "embeddings",
            "Embeddings / RAG",
            if resolution.is_some() {
                DoctorStatus::Pass
            } else {
                DoctorStatus::Fail
            },
            text(match &resolution {
                Some(found) => format!(
                    "Resolved {} via {}.",
                    found.provider.clone().into_provider().name(),
                    found.source
                ),
                None => describe_embedding_resolution_failure(config, "doctor"),
            }),
        );
        embeddings.fix = resolution.is_none().then(|| {
            text("Add a usable embedding credential or switch `EMBEDDING_PROVIDER` to a supported local/remote provider.")
        });
        checks.push(embeddings);
    }

    // The original resolves once for the state and once more for the fallback.
    let active = config.rag.enabled && embeds(deps).is_some();
    let fallback = embeds(deps).is_none();
    checks.push(capability_check(
        config,
        install_root,
        &strada_deps,
        deps,
        (active, fallback),
    ));
    Ok(())
}

async fn provider_check(
    config: &Config,
    platform: &str,
    deps: &DoctorDeps,
) -> Result<DoctorCheck, DoctorError> {
    let mut providers = check(
        "providers",
        "Response workers",
        DoctorStatus::Pass,
        text(summarize_response_worker(config)),
    );
    let configured = normalize_provider_names(config.provider_chain.as_deref());
    let requested = if configured.is_empty() {
        detect_configured_response_providers(config)
    } else {
        configured
    };
    let preflight = start((deps.preflight)(
        requested.clone(),
        collect_provider_credentials(config),
        config.provider_models.clone().unwrap_or_default(),
        config.provider_base_urls.clone().unwrap_or_default(),
    ))
    .await
    .map_err(|e| failure(e.message))?;
    // The one readiness policy: a degraded chain warns, as boot does.
    let readiness = evaluate_chain_readiness(&preflight, &requested);
    let setup = get_source_setup_command(platform, None);
    let added = |detail: &JsString, more: Option<&String>| {
        line(&[
            detail,
            &text(" "),
            &text(more.map_or("null", String::as_str)),
        ])
    };
    match readiness.state {
        ChainReadinessState::Unavailable => {
            providers.status = DoctorStatus::Fail;
            providers.detail = added(&providers.detail, readiness.error.as_ref());
            providers.fix = Some(text(format!(
                "Re-run `{setup}` and fix the failing response-worker credentials before starting Strada."
            )));
        }
        ChainReadinessState::Degraded => {
            providers.status = DoctorStatus::Warn;
            providers.detail = added(&providers.detail, readiness.warning.as_ref());
            providers.fix = Some(text(format!(
                "Re-run `{setup}` to fix the failing response-worker credentials; Strada runs on the healthy ones meanwhile."
            )));
        }
        ChainReadinessState::Ready => {}
    }
    providers.readiness = Some(readiness);
    Ok(providers)
}

fn capability_check(
    config: &Config,
    install_root: &str,
    strada_deps: &StradaDepsStatus,
    deps: &DoctorDeps,
    (active, fallback): (bool, bool),
) -> DoctorCheck {
    let installed = strada_deps.mcp_installed;
    let version = match &strada_deps.mcp_version {
        Value::Null | Value::Undefined => None,
        other => template_string(other, &mut DepthGuard::new(JOIN_DEPTH)).ok(),
    };
    let mut options = CapabilitySnapshotOptions::new(
        config,
        Surroundings {
            env: deps.env.clone(),
            module_dir: deps.module_dir.clone(),
        },
        "doctor",
    );
    options.install_root = Some(install_root.to_owned());
    options.strada_deps = Some(strada_deps);
    options.strada_mcp_runtime = Some(StradaMcpRuntimeStatusLike {
        installed,
        source_path: strada_deps.mcp_path.clone(),
        version,
        tool_count: Some(0.0),
        resource_count: Some(0.0),
        prompt_count: Some(0.0),
        bridge_configured: installed && config.strada.unity_bridge_auto_connect,
        bridge_connected: false,
        bridge_state: if installed {
            "disconnected"
        } else {
            "inactive"
        }
        .to_owned(),
        available_tool_count: 0.0,
        unavailable_tool_count: 0.0,
        bridge_unavailable_reason: Some(
            if installed {
                "Doctor cannot confirm a live Unity bridge connection from static config alone."
            } else {
                "Strada.MCP is not installed."
            }
            .to_owned(),
        ),
        ..StradaMcpRuntimeStatusLike::default()
    });
    options.embedding_status = Some(EmbeddingStatusLike {
        state: if !config.rag.enabled {
            EmbeddingState::Disabled
        } else if active {
            EmbeddingState::Active
        } else {
            EmbeddingState::Degraded
        },
        verified: false,
        using_hash_fallback: fallback,
        notice: None,
    });
    // The doctor never boots, so it never constructs a supervisor.
    options.supervisor_wired = Some(SupervisorWired::NotMeasured);
    let health = summarize_capability_health(&build_capability_snapshot(&options));
    let mut capability = check(
        "capability-truth",
        "Capability truth",
        match health.status {
            HealthStatus::Pass => DoctorStatus::Pass,
            HealthStatus::Warn => DoctorStatus::Warn,
            HealthStatus::Fail => DoctorStatus::Fail,
        },
        text(health.detail),
    );
    capability.fix = health.fix.filter(|f| !f.is_empty()).map(text);
    capability
}

/// `runDoctorCommand`: prints the report and gives the exit code.
pub async fn run_doctor_command(deps: &DoctorDeps) -> Result<i32, DoctorError> {
    let owned = deps.clone();
    let report =
        start(async move { collect_doctor_report(DoctorOptions::default(), &owned).await }).await?;
    let say = |s: JsString| (deps.log)(&s);

    say(text("\nStrada Doctor"));
    say(text("============="));
    say(text(format!(
        "Runtime app home default: {}\n",
        get_packaged_app_home_description(sb_values::common::launcher_guidance::process_platform())
    )));
    for c in &report.checks {
        say(text(format!("[{}] {}", format_status(c.status), c.label)));
        say(line(&[&text("  "), &c.detail]));
        // Which of the things this project needs is missing is what is read row by row.
        if let Some(matrix) = &c.matrix {
            for row in format_project_matrix(matrix) {
                say(line(&[&text("  "), &row]));
            }
        }
        if let Some(fix) = c.fix.as_ref().filter(|f| !f.is_empty()) {
            say(line(&[&text("  Fix: "), fix]));
        }
        say(text(""));
    }

    Ok(match report.status {
        DoctorStatus::Fail => {
            say(text("Doctor finished with blocking issues."));
            1
        }
        DoctorStatus::Warn => {
            say(text("Doctor finished with warnings."));
            0
        }
        DoctorStatus::Pass => {
            say(text("Doctor finished successfully."));
            0
        }
    })
}
