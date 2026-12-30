//! `channels/web/channel.test.ts`: the cases that drive the monitor, task and learning
//! workspace bridges into the channel.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]
#![allow(dead_code)]

mod common;

use std::rc::Rc;

use common::web::{Session, Setup, TestPortal, close_socket, connect_profile};
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_contracts::core::event_bus::{LearningEvent, typed_event_bus};
use sb_contracts::daemon::daemon_events::{DaemonEvent, GoalStartedEvent};
use sb_contracts::dashboard::task_feed::{TaskFeed, TaskManagerEvent};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{
    DagNodeShape, MonitorDag, MonitorSubstep, ProgressNarrative, Substep, SubstepStatus,
    WorkspaceEvent,
};
use sb_rt::{Bus, NodeEmitter, Thrown};
use sb_web::dashboard::learning_workspace_bridge::LearningWorkspaceBridge;
use sb_web::dashboard::monitor_bridge::MonitorBridge;
use sb_web::dashboard::task_workspace_bridge::TaskWorkspaceBridge;

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

/// A channel, a bus and the monitor bridge between them.
fn wired() -> (Rc<TestPortal>, WorkspaceBus, MonitorBridge) {
    let portal = Rc::new(TestPortal::new(Setup::default()));
    let bus: WorkspaceBus = typed_event_bus();
    let sink = portal.clone();
    let bridge = MonitorBridge::new(
        bus.clone(),
        Rc::new(move |message: String| {
            sink.channel.broadcast_raw(&message);
            Ok(())
        }),
    );
    bridge.start();
    (portal, bus, bridge)
}

/// Every frame a socket got, as one text.
fn all_of(session: &Session) -> String {
    serde_json::to_string(&session.ws.messages()).unwrap()
}

/// Bob reconnects, and the replay holds no secret.
async fn bob_reconnects_to_no_secret(portal: &TestPortal, bob: &Session) {
    close_socket(&portal.channel, &bob.ws, &bob.chat_id).await;
    let again = connect_profile(&portal.channel, portal.port, Some(B)).await;
    again.ws.sync().await;
    assert!(!all_of(&again).contains("secret"));
}

/// `leaks nothing of a 201-node DAG to another profile, live or on replay`
#[test]
fn leaks_nothing_of_a_201_node_dag() {
    sb_rt::run(async {
        let (portal, bus, bridge) = wired();
        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;

        bus.emit(&WorkspaceEvent::MonitorDagInit(MonitorDag {
            root_id: "ep-A".to_owned(),
            nodes: (0..201)
                .map(|i| DagNodeShape {
                    id: format!("n{i}"),
                    task: "step".into(),
                    status: "pending".to_owned(),
                    review_status: "none".to_owned(),
                    depth: 1.0,
                    depends_on: Vec::new(),
                })
                .collect(),
            edges: Vec::new(),
            conversation_id: Some(A.to_owned()),
        }));
        bus.emit(&WorkspaceEvent::ProgressNarrative(ProgressNarrative {
            node_id: Some("n0".to_owned()),
            conversation_id: None,
            narrative: "Alice: the secret request".into(),
            lang: "en".to_owned(),
            milestone: None,
        }));
        bus.emit(&WorkspaceEvent::MonitorSubstep(MonitorSubstep {
            root_id: "ep-A".to_owned(),
            node_id: "n0".to_owned(),
            substep: Substep {
                id: "s".to_owned(),
                label: "writing the secret".into(),
                status: SubstepStatus::Active,
                order: 1.0,
                files: None,
            },
        }));
        alice.ws.sync().await;
        bob.ws.sync().await;

        assert_eq!(alice.ws.of_type("progress:narrative").len(), 1);
        assert_eq!(alice.ws.of_type("monitor:substep").len(), 1);
        assert_eq!(bob.ws.of_type("progress:narrative").len(), 0);
        assert_eq!(bob.ws.of_type("monitor:substep").len(), 0);
        assert!(!all_of(&bob).contains("secret"));
        bob_reconnects_to_no_secret(&portal, &bob).await;

        bridge.stop();
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}

#[derive(Default)]
struct Feed(NodeEmitter<TaskManagerEvent, Thrown>);

impl TaskFeed for Feed {
    fn events(&self) -> &NodeEmitter<TaskManagerEvent, Thrown> {
        &self.0
    }
}

/// `keeps one profile's task activity and goal suggestion from another profile, live or on replay`
#[test]
fn keeps_task_activity_and_goal_suggestion_private() {
    sb_rt::run(async {
        let (portal, bus, monitor) = wired();
        let feed = Rc::new(Feed::default());
        let tasks = TaskWorkspaceBridge::new(feed.clone(), bus.clone());
        let learning: Bus<LearningEvent> = typed_event_bus();
        let daemon: Bus<DaemonEvent> = typed_event_bus();
        let goals = LearningWorkspaceBridge::new(learning, daemon.clone(), bus.clone());
        tasks.start();
        goals.start();

        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;

        feed.0
            .emit(&TaskManagerEvent::Created {
                id: "task_alice".to_owned(),
                chat_id: Some("chat-alice".to_owned()),
                user_id: Some(A.to_owned()),
                title: Some("Fix the secret payment exploit".into()),
                prompt: Some("Fix the secret payment exploit in StoreManager".into()),
            })
            .unwrap();
        feed.0
            .emit(&TaskManagerEvent::Failed {
                task_id: "task_alice".to_owned(),
                error: "secret key rejected".into(),
            })
            .unwrap();
        daemon.emit(&DaemonEvent::GoalStarted(GoalStartedEvent {
            root_id: "goal-alice".to_owned(),
            task_description: "the secret goal, in full".into(),
            conversation_id: Some(A.to_owned()),
            node_count: 3.0,
            estimated_minutes: None,
            timestamp: 1.0,
        }));
        alice.ws.sync().await;
        bob.ws.sync().await;

        let alice_sees = all_of(&alice);
        assert!(alice_sees.contains("Task started: Fix the secret payment exploit"));
        assert!(alice_sees.contains("Task failed: secret key rejected"));
        assert!(alice_sees.contains("Goal started: the secret goal, in full"));
        assert!(!all_of(&bob).contains("secret"));
        bob_reconnects_to_no_secret(&portal, &bob).await;

        goals.stop();
        tasks.stop();
        monitor.stop();
        portal.channel.disconnect().await.unwrap();
    })
    .unwrap();
}
