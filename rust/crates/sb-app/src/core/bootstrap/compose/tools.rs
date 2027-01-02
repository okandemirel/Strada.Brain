//! `bootstrap.ts` 1195-1560: the tool registry, skills, MCP servers, the Agent Core flags and
//! the dependencies every orchestrator is given.

use std::rc::Rc;

use sb_agent::agents::orchestrator::{SkillLoadVerdict, SkillLoader};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::flags::{
    FlagSet, PRODUCTION_DEFAULT_FLAG_SET_ID, resolve_flag_set_by_id,
};
use sb_extensions::skills::skill_manager::SkillManager;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::control::SystemClock;
use sb_kernel::agent_core::control::capability_bindings::{
    CAPABILITY_MCP_STRADA, CapabilitySeedSignals, seed_capabilities,
};
use sb_kernel::agent_core::control::capability_guard::CapabilityAdapter;
use sb_kernel::agent_core::control::capability_registry::{
    CapabilityRegistry, DEFAULT_CAPABILITY_CONFIG,
};
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_nodehost::mcp::mcp_client::{McpConnection, McpServerConfig, connect_mcp_servers};
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_rt::{Task, start, yield_now};
use sb_toolset::core::tool_registry::{
    DaemonStatusSource, PartialToolMetadata, ToolCategory, ToolRegistry,
    classify_runtime_tool_metadata,
};

use super::host::BootHost;
use super::providers::ProvidersPhase;
use super::vaults::VaultsPhase;
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    GoalContextStageResult, ToolRegistryStageDeps,
};
use crate::core::bootstrap_stages::stage_goals::{
    GoalContextParams, ToolRegistryParams, initialize_goal_context_stage,
    initialize_tool_registry_stage,
};
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::promise::started;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

fn text(value: &str) -> Value {
    Value::from(value)
}

pub struct ToolsPhase {
    pub skill_manager: SkillManager,
    /// The connected MCP servers, closed at shutdown.
    pub mcp_connections: Vec<McpConnection>,
    pub goals: GoalContextStageResult,
}

/// `toolRegistry.register` of every skill tool; answers the ones the registry now resolves to.
fn register_skill_tools(
    registry: &ToolRegistry,
    tools: &[Rc<dyn ITool>],
    logger: &'static Logger,
) -> Vec<Rc<dyn ITool>> {
    let mut registered = Vec::new();
    for tool in tools {
        let outcome = classify_runtime_tool_metadata(&**tool, ToolCategory::Custom)
            .map_err(|e| e.message)
            .and_then(|metadata| {
                registry
                    .register(tool.clone(), Some(metadata))
                    .map_err(|e| e.to_string())
            });
        match outcome {
            // Read-only mode withholds a tool without an error.
            Ok(()) => {
                if registry
                    .get(&tool.name())
                    .is_some_and(|held| std::ptr::addr_eq(Rc::as_ptr(&held), Rc::as_ptr(tool)))
                {
                    registered.push(tool.clone());
                }
            }
            Err(message) if message.contains("is already registered") => {}
            Err(message) => {
                let _ = logger.warn(
                    "Skill tool registration failed",
                    meta([("tool", text(&tool.name())), ("error", text(&message))]),
                );
            }
        }
    }
    registered
}

fn server_config(
    entry: &sb_config::config::config_types::types::integrations::McpServerConfigEntry,
) -> McpServerConfig {
    let string = |value: &JsString| value.to_string_lossy();
    McpServerConfig {
        name: string(&entry.name),
        command: string(&entry.command),
        args: entry.args.iter().map(string).collect(),
        env: entry
            .env
            .iter()
            .map(|(key, value)| (string(key), string(value)))
            .collect(),
        startup_timeout_ms: Some(entry.startup_timeout_ms),
    }
}

/// `{ category: "custom", dangerous: true, readOnly: false }`.
fn third_party() -> PartialToolMetadata {
    PartialToolMetadata {
        name: None,
        description: None,
        category: Some(ToolCategory::Custom),
        dangerous: Some(true),
        requires_confirmation: None,
        read_only: Some(false),
        read_only_inferred: None,
        dependencies: None,
        control_plane_only: None,
        requires_bridge: None,
        installed: None,
        available: None,
        availability_reason: None,
    }
}

/// External servers, registered after the skills: registration order decides who wins a name.
async fn connect_external_servers(
    phase: &ProvidersPhase,
    disposables: &Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> Vec<McpConnection> {
    let servers: Vec<McpServerConfig> = phase
        .config
        .mcp_servers
        .iter()
        .filter(|server| server.enabled)
        .map(server_config)
        .collect();
    if servers.is_empty() {
        return Vec::new();
    }
    // `await import("../mcp/mcp-client.js")`
    yield_now().await;
    let connections = started(connect_mcp_servers(servers, None)).await;
    for connection in &connections {
        for tool in &connection.tools {
            // A third-party program's effects cannot be seen from here.
            let registered = phase
                .tool_registry
                .register(tool.clone(), Some(third_party()));
            if let Err(error) = registered {
                let _ = logger.warn(
                    "MCP tool registration failed",
                    meta([
                        ("tool", text(&tool.name())),
                        ("error", text(&error.to_string())),
                    ]),
                );
            }
        }
    }
    let held = connections.clone();
    // Without this the server processes outlive the agent and hold their pipes open.
    disposables.push(
        "mcpConnections",
        Box::new(move || {
            start(async move {
                for connection in held {
                    // The result of closing one connection is not read.
                    let _ = start(async move { connection.close().await }).await;
                }
                Ok(())
            })
        }),
    );
    connections
}

/// The skill ecosystem of `bootstrap.ts`, over the registry the tool stage filled. A function of
/// its own so that its awaits can be counted.
pub async fn load_skills(
    phase: &ProvidersPhase,
    host: &Rc<BootHost>,
    logger: &'static Logger,
) -> SkillManager {
    let config = &phase.config;
    yield_now().await;
    let skill_manager = (host.create_skill_manager)();
    let registry = (*phase.tool_registry).clone();
    let removing = registry.clone();
    skill_manager.set_tool_registrar(
        Rc::new(move |tools| Ok(Some(register_skill_tools(&registry, tools, logger)))),
        Rc::new(move |names| {
            for name in names {
                removing.unregister(name);
            }
            Ok(())
        }),
    );
    if let Some(members) = config.to_value().as_object() {
        skill_manager.set_app_config(Some(members.clone()));
    }
    // `load_all` is already under way when it answers: awaited itself, it costs the one turn
    // of the original's `await`.
    let root = config.unity_project_path.clone();
    if let Err(error) = skill_manager.load_all(Some(root), None).await {
        let _ = logger.warn(
            "Skill loading failed (non-fatal)",
            meta([("error", text(&error.to_string()))]),
        );
    }
    skill_manager
}

/// Runs from the tool registry to the goal context.
pub async fn compose_tools(
    phase: &ProvidersPhase,
    vaults: &VaultsPhase,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    get_daemon_status: DaemonStatusSource,
    logger: &'static Logger,
) -> Result<ToolsPhase, AppError> {
    let config = &phase.config;
    let degraded = phase.startup_notices.clone();
    let identity = phase.runtime_state.identity_manager.clone();
    started(initialize_tool_registry_stage(
        ToolRegistryParams {
            tool_registry: (*phase.tool_registry).clone(),
            config: config.clone(),
            memory_manager: phase.memory.as_ref().map(|memory| memory.manager.clone()),
            rag_pipeline: phase.rag_pipeline.clone(),
            metrics: phase.metrics.clone(),
            learning_storage: phase.learning.storage.clone(),
            metrics_storage: phase.metrics_storage.clone(),
            vault_registry: Some(vaults.vault_registry.clone()),
            get_identity_state: identity
                .map(|identity| Rc::new(move || Ok(Some(identity.borrow().get_state()))) as _),
            on_degraded: Some(Rc::new(move |notice: &JsString| {
                degraded.borrow_mut().push(notice.to_string_lossy());
                Ok(())
            })),
        },
        ToolRegistryStageDeps {
            get_daemon_status: Some(get_daemon_status),
        },
    ))
    .await?;

    let skill_manager = load_skills(phase, host, logger).await;

    let mcp_connections = connect_external_servers(phase, disposables, logger).await;

    let goals = initialize_goal_context_stage(
        GoalContextParams {
            config: config.clone(),
            logger,
            providers: phase.provider_init.manager.clone(),
            identity_manager: phase.runtime_state.identity_manager.clone(),
            db: host.db.clone(),
            health: host.provider_health.clone(),
            env: host.env.clone(),
        },
        &Default::default(),
    )?;
    if let Some(storage) = goals.goal_storage.clone() {
        disposables.push(
            "goalStorage",
            Box::new(move || {
                crate::core::promise::resolved(storage.close_shared().map_err(|e| e.to_string()))
            }),
        );
    }

    Ok(ToolsPhase {
        skill_manager,
        mcp_connections,
        goals,
    })
}

/// The flag set of this process and what goes with it.
pub struct AgentCoreSetup {
    pub flag_set: FlagSet,
    pub capability_registry: Option<Rc<CapabilityRegistry>>,
    pub capability_adapters: Option<hashlink::LinkedHashMap<String, Rc<dyn CapabilityAdapter>>>,
}

/// The one reconnect a `down` Strada.MCP capability is given before a call is blocked.
struct McpRevive(ToolRegistry);

impl CapabilityAdapter for McpRevive {
    fn capability_id(&self) -> &str {
        CAPABILITY_MCP_STRADA
    }
    fn revive(&self) -> Task<Result<bool, AppError>> {
        let registry = self.0.clone();
        start(async move {
            registry
                .try_strada_mcp_reconnect(false)
                .await
                .map_err(|e| AppError::new(e.to_string()))
        })
    }
}

/// `AGENT_CORE_FLAG_SET`, read from the launcher map. An unknown id fails the boot.
pub fn resolve_agent_core(
    env: &sb_log::runtime_paths::Env,
    tool_registry: &ToolRegistry,
    logger: &'static Logger,
) -> Result<AgentCoreSetup, AppError> {
    let raw = env
        .get("AGENT_CORE_FLAG_SET")
        .map(|value| sb_js::trim(value).to_owned());
    let named = raw.as_deref().filter(|value| !value.is_empty());
    let requested = named.unwrap_or(PRODUCTION_DEFAULT_FLAG_SET_ID);
    let flag_set =
        resolve_flag_set_by_id(Some(requested)).map_err(|e| AppError::new(e.to_string()))?;
    if let Some(named) = named
        && flag_set.id != named
    {
        let _ = logger.warn(
            "AGENT_CORE_FLAG_SET names a deprecated v1-era flag set (the v1 engine was deleted in cutover Step 5); running the production default instead",
            meta([
                ("requested", text(named)),
                ("resolved", text(flag_set.id)),
            ]),
        );
    }
    let _ = logger.info(
        "Agent Core flag set resolved",
        meta([
            ("flagSet", text(flag_set.id)),
            ("requested", text(requested)),
            (
                "source",
                text(if named.is_some() {
                    "AGENT_CORE_FLAG_SET"
                } else {
                    "production-default"
                }),
            ),
        ]),
    );

    let status = if flag_set.capability_registry {
        tool_registry
            .get_strada_mcp_runtime_status()
            .map_err(|e| AppError::new(e.to_string()))?
    } else {
        None
    };
    let capability_registry = flag_set.capability_registry.then(|| {
        let registry =
            CapabilityRegistry::new(Rc::new(SystemClock::new()), DEFAULT_CAPABILITY_CONFIG);
        let connected = status.is_some_and(|status| status.bridge_connected);
        seed_capabilities(
            &registry,
            CapabilitySeedSignals {
                mcp_connected: Some(connected),
            },
        );
        Rc::new(registry)
    });
    let capability_adapters = capability_registry.as_ref().map(|_| {
        let adapter: Rc<dyn CapabilityAdapter> = Rc::new(McpRevive(tool_registry.clone()));
        [(CAPABILITY_MCP_STRADA.to_owned(), adapter)]
            .into_iter()
            .collect()
    });
    Ok(AgentCoreSetup {
        flag_set,
        capability_registry,
        capability_adapters,
    })
}

/// `onSkillCreated`.
fn skill_loader(manager: SkillManager) -> SkillLoader {
    Rc::new(move |path| {
        let loading = manager.load_single(path);
        Box::pin(async move {
            let loaded = loading.await.map_err(|e| AppError::new(e.to_string()))?;
            Ok(loaded.map(|loaded| SkillLoadVerdict {
                status: loaded.entry.status,
                path: loaded.entry.path.clone(),
                gate_reason: loaded
                    .entry
                    .gate_reason
                    .as_ref()
                    .map(JsString::to_string_lossy),
                tools: loaded.tools,
            }))
        }) as LocalFuture<'static, _>
    })
}

/// The skill half of the shared dependencies; the caller fills in the rest.
pub fn with_skills(
    mut deps: SharedOrchestratorDeps,
    manager: &SkillManager,
) -> SharedOrchestratorDeps {
    deps.on_skill_created = Some(skill_loader(manager.clone()));
    let entries = manager.clone();
    deps.get_skill_entries = Some(Rc::new(move || (*entries.get_entries()).clone()));
    deps
}
