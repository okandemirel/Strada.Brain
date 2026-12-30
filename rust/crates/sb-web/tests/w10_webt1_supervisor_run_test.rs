//! `channels/web/channel.test.ts`: the case that drives a `SupervisorBrain` run through the
//! monitor bridge into the channel.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_webt1_support/recorded.rs"]
mod recorded;

use std::rc::Rc;

use common::web::{Session, Setup, TestPortal, close_socket, connect_profile};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::supervisor::supervisor_types::CapabilityTag as Tag;
use sb_js::JsString;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{
    ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_orchestrate::supervisor::supervisor_brain::{
    ExecuteNodeFn, SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_rt::{Task, date_now, start};
use sb_web::dashboard::monitor_bridge::MonitorBridge;

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

struct Planned(GoalTree);

impl SupervisorDecomposer for Planned {
    fn should_decompose(&self, _: &JsString) -> bool {
        true
    }
    fn decompose_proactive(
        self: Rc<Self>,
        _: String,
        _: JsString,
        _: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        let tree = self.0.clone();
        start(async move { Ok(tree) })
    }
}

fn node(id: &str, parent: Option<&str>, depth: f64, task: &str, deps: &[&str]) -> GoalNode {
    let now = date_now();
    GoalNode {
        id: id.into(),
        parent_id: parent.map(Into::into),
        task: task.into(),
        depends_on: deps.iter().map(|d| (*d).into()).collect(),
        depth,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

fn tree() -> GoalTree {
    let mut nodes = GoalNodes::new();
    for n in [
        node("sup-root", None, 0.0, "Fix the secret payment exploit", &[]),
        node(
            "rotate",
            Some("sup-root"),
            1.0,
            "Rotate the secret payment key",
            &[],
        ),
        node(
            "patch",
            Some("sup-root"),
            1.0,
            "Patch the secret exploit in StoreManager",
            &["rotate"],
        ),
    ] {
        nodes.set(n.id.clone(), n);
    }
    GoalTree {
        root_id: "sup-root".into(),
        session_id: A.to_owned(),
        task_description: "Fix the secret payment exploit".into(),
        nodes,
        created_at: date_now(),
        plan_summary: None,
    }
}

fn brain(bus: &WorkspaceBus) -> SupervisorBrain {
    let scores = vec![
        (Tag::Reasoning, 0.9),
        (Tag::Vision, 0.9),
        (Tag::CodeGen, 0.9),
        (Tag::ToolUse, 0.9),
        (Tag::LongContext, 0.9),
        (Tag::Speed, 0.5),
        (Tag::Cost, 0.4),
        (Tag::Quality, 0.9),
        (Tag::Creative, 0.8),
    ];
    let brain = SupervisorBrain::new(SupervisorBrainOptions {
        config: SupervisorConfig {
            enabled: true,
            complexity_threshold: ComplexityThreshold::Complex,
            max_parallel_nodes: 2.0,
            node_timeout_ms: 5000.0,
            verification_mode: VerificationMode::Disabled,
            verification_budget_pct: 15.0,
            triage_provider: "groq".to_owned(),
            max_failure_budget: 3.0,
            diversity_cap: 0.6,
        },
        decomposer: Rc::new(Planned(tree())),
        capability_matcher: Rc::new(CapabilityMatcher::new(None)),
        provider_assigner: Rc::new(ProviderAssigner::new(
            vec![ProviderDescriptor {
                name: "claude".to_owned(),
                model: "sonnet".to_owned(),
                scores,
            }],
            registry_liveness(None),
            None,
        )),
        event_emitter: Some(Rc::new(bus.clone())),
        verify_node: None,
        goal_storage: None,
    });
    let execute: ExecuteNodeFn = Rc::new(|node, _, _| {
        let failed = node.id == "patch";
        let result = NodeResult {
            node_id: node.id.clone(),
            status: if failed {
                NodeStatus::Failed
            } else {
                NodeStatus::Ok
            },
            output: if failed {
                "the secret vault refused the patch".into()
            } else {
                "done".into()
            },
            blocked_reason: None,
            artifacts: Vec::new(),
            tool_results: Vec::new(),
            provider: "claude".to_owned(),
            model: "sonnet".to_owned(),
            cost: 0.0,
            duration: 1.0,
            terminal_key: None,
            infrastructure_fault: None,
        };
        start(async move { Ok(result) })
    });
    brain.set_execute_node(execute);
    brain
}

/// Every frame a socket got of one type, or all of them, as one text.
fn text(session: &Session, kind: Option<&str>) -> String {
    let frames = match kind {
        Some(kind) => session.ws.of_type(kind),
        None => session.ws.messages(),
    };
    serde_json::to_string(&frames).unwrap()
}

#[test]
fn keeps_one_profiles_supervisor_run_from_another_profile_live_or_on_replay() {
    sb_rt::run(async {
        let portal = Rc::new(TestPortal::new(Setup::default()));
        let bus: WorkspaceBus = typed_event_bus();
        let sink = portal.clone();
        let monitor = MonitorBridge::new(
            bus.clone(),
            Rc::new(move |message: String| {
                sink.channel.broadcast_raw(&message);
                Ok(())
            }),
        );
        monitor.start();

        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;
        alice.ws.sync().await;
        bob.ws.sync().await;
        let from = (alice.ws.messages().len(), bob.ws.messages().len());

        let mut context = SupervisorContext::default();
        context.envelope.chat_id = "chat-alice".to_owned();
        context.envelope.conversation_id = Some(A.to_owned());
        brain(&bus)
            .execute("Fix the secret payment exploit".to_owned(), context)
            .await
            .unwrap();
        alice.ws.sync().await;
        bob.ws.sync().await;

        // Frame for frame what the original sends each of the two.
        let original = recorded::recorded("supervisor");
        for (name, session, from) in [("alice", &alice, from.0), ("bob", &bob, from.1)] {
            let sent = serde_json::Value::Array(session.ws.messages().split_off(from));
            assert_eq!(recorded::mask(&sent), original[name], "{name}");
        }

        let activity = text(&alice, Some("monitor:agent_activity"));
        assert!(
            activity.contains("Rotate the secret payment key"),
            "{activity}"
        );
        assert!(activity.contains("the secret vault refused the patch"));
        assert!(text(&alice, Some("progress:narrative")).contains("Rotate the secret payment key"));
        assert!(text(&alice, Some("canvas:agent_draw")).contains("Patch the secret exploit"));
        assert!(!text(&bob, None).contains("secret"));

        close_socket(&portal.channel, &bob.ws, &bob.chat_id).await;
        let again = connect_profile(&portal.channel, portal.port, Some(B)).await;
        again.ws.sync().await;
        assert!(!text(&again, None).contains("secret"));

        monitor.stop();
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}
