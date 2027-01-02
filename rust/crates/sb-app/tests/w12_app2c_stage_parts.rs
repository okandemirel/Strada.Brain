//! What the bootstrap stages do with their own parts, where the cases of
//! `w10_itg1_bootstrap_stages_*.rs` hand them invented ones: the goal store beside the memory,
//! the streaming decomposer, the delegation tools of the root agent, and the dashboard's router
//! and tools (unit W12-APP2, F445.1).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "w10_boot3_support/agents.rs"]
mod agents;
#[path = "w10_itg1_bootstrap_stages_support/dashboard.rs"]
mod dashboard;
#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::time::Duration;

use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorChannel, OrchestratorOptions};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, DashboardPostBootStageDeps, EmbeddingState, GoalContextStageDeps,
    MultiAgentDelegationStageDeps,
};
use sb_app::core::bootstrap_stages::stage_agents::initialize_multi_agent_delegation_stage;
use sb_app::core::bootstrap_stages::stage_finalization::{
    DashboardPostBootParams, register_dashboard_post_boot_stage,
};
use sb_app::core::bootstrap_stages::stage_goals::{
    GoalContextParams, initialize_goal_context_stage,
};
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_values::common::capability_contract::{BootReport, GoldenPath};
use w10_boot3_support::{Channel_, Recorder, TempDir, resolved, run, tool_registry};

#[test]
fn the_goal_store_lies_beside_the_memory_and_the_decomposer_streams_when_streaming_is_on() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let mut config = stage::config(&root, &[]);
        config.streaming_enabled = true;
        let db_path = config.memory.db_path.clone();
        std::fs::create_dir_all(&db_path).unwrap();
        let result = initialize_goal_context_stage(
            GoalContextParams {
                config: Rc::new(config),
                logger: stage::logger(&root),
                providers: providers.manager.clone(),
                identity_manager: None,
                db: sb_sqlite::Db::spawn().unwrap(),
                health: providers.health.clone(),
                env: Default::default(),
            },
            &GoalContextStageDeps::default(),
        )
        .unwrap();
        assert!(std::path::Path::new(&format!("{db_path}/goals.db")).exists());
        // The invented reply is no plan; what matters is how it was asked for.
        let _ = result
            .goal_decomposer
            .unwrap()
            .decompose_proactive(
                "s".to_owned(),
                "Build the thing in one well-defined step, please".into(),
                Default::default(),
            )
            .await;
        let bodies = providers.wire.bodies.borrow().clone();
        assert!(
            bodies.iter().any(|body| body.contains("\"stream\":true")),
            "{bodies:?}"
        );
        providers.manager.shutdown();
    });
}

#[test]
fn the_root_agent_is_given_each_delegation_tool_and_the_fan_out() {
    run(async {
        let (agents, params) = agents::params(|config, _| agents::with_delegation(config));
        let result = initialize_multi_agent_delegation_stage(
            params,
            &MultiAgentDelegationStageDeps::default(),
        )
        .await
        .unwrap();
        let added: Vec<String> = agents
            .orchestrator
            .added
            .borrow()
            .iter()
            .map(|tool| tool.name().to_owned())
            .collect();
        assert_eq!(added, ["delegate_code_review", "swarm_tasks"]);
        agents::close(&result, agents).await;
    });
}

/// The reply to `request`, sent from another thread while the server answers on this one.
async fn ask(port: u16, request: String) -> String {
    let asking = std::thread::spawn(move || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let limit = Some(Duration::from_secs(60));
        socket.set_read_timeout(limit).unwrap();
        socket.write_all(request.as_bytes()).unwrap();
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).unwrap();
        String::from_utf8_lossy(&reply).into_owned()
    });
    while !asking.is_finished() {
        sb_rt::sleep(10.0).await;
    }
    asking.join().unwrap()
}

#[test]
fn the_dashboard_works_on_the_router_and_the_tools_it_is_given_after_the_boot() {
    run(async {
        let (agents, _) = agents::params(|_, _| {});
        let dashboard = dashboard::dashboard(&agents.root);
        dashboard.start().await.unwrap();
        let port = dashboard.port();
        let router = Rc::new(ProviderRouter::new(
            agents.providers.manager.clone(),
            RoutingPreset::Balanced,
            Default::default(),
        ));
        let tools = tool_registry();
        Recorder::register(&tools, "tool-a", "ok");
        let channel: Rc<dyn OrchestratorChannel> = Rc::new(Channel_::named("invented"));
        let options = OrchestratorOptions::new(
            agents.providers.manager.clone(),
            Vec::new(),
            channel,
            format!("{}/project", agents.root),
            agents.providers.health.clone(),
        );
        register_dashboard_post_boot_stage(
            DashboardPostBootParams {
                dashboard: Some(dashboard.clone()),
                agent_manager: None,
                agent_budget_tracker: None,
                daemon_context: Some(agents.daemon_context.clone()),
                tool_registry: tools,
                task_manager: agents.task_manager.clone(),
                orchestrator: Orchestrator::new(options).unwrap(),
                soul_loader: SoulLoader::new(&agents.root, Default::default()),
                config: Rc::new(stage::config(&agents.root, &[])),
                provider_manager: agents.providers.manager.clone(),
                user_profile_store: None,
                embedding_status: Rc::new(RefCell::new(BootstrapEmbeddingStatus {
                    state: EmbeddingState::Disabled,
                    rag_enabled: false,
                    configured_provider: "auto".to_owned(),
                    configured_model: None,
                    configured_dimensions: None,
                    resolved_provider_name: None,
                    resolution_source: None,
                    active_dimensions: None,
                    verified: false,
                    using_hash_fallback: false,
                    notice: None,
                })),
                strada_deps: Default::default(),
                boot_report: BootReport {
                    generated_at: String::new(),
                    channel_type: "web".to_owned(),
                    stages: Vec::new(),
                    capabilities: Vec::new(),
                    golden_path: GoldenPath {
                        channels: Vec::new(),
                        recommended_preset: "balanced",
                        protected_workflows: Vec::new(),
                    },
                    startup_notices: Vec::new(),
                },
                provider_router: Some(router.clone()),
            },
            &DashboardPostBootStageDeps::default(),
        )
        .unwrap();

        let head = format!("Host: 127.0.0.1:{port}\r\nConnection: close\r\n");
        let shown = ask(port, format!("GET /api/tools HTTP/1.1\r\n{head}\r\n")).await;
        assert!(shown.contains("tool-a"), "{shown}");
        let body = r#"{"preset":"budget"}"#;
        let changed = ask(
            port,
            format!(
                "POST /api/routing/preset HTTP/1.1\r\n{head}Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(changed.contains("\"success\":true"), "{changed}");
        assert_eq!(router.get_preset(), "budget");
        dashboard.stop().await;
        agents.providers.manager.shutdown();
    });
}
