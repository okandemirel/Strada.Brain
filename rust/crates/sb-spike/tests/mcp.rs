//! rmcp on the spine, with its `local` feature: the client handler holds `Rc` state, and the
//! service task is spawned on the kernel's task set.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::{State, lines, note, spine, state};
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation, ProtocolVersion,
};
use rmcp::service::{NotificationContext, RequestContext};
use rmcp::transport::TokioChildProcess;
use rmcp::{ClientHandler, ErrorData, RoleClient, ServiceExt};
use sb_rt::{Task, start};

struct Handler {
    state: State,
    changed: Task<()>,
    /// Makes the handler neither `Send` nor `Sync`, as spine state is.
    _local: Rc<()>,
}

impl ClientHandler for Handler {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("strada-brain", "1.0.0"),
        )
        .with_protocol_version(ProtocolVersion::V_2025_11_25)
    }

    async fn ping(&self, _context: RequestContext<RoleClient>) -> Result<(), ErrorData> {
        note(&self.state, "ping");
        Ok(())
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        note(&self.state, "tools changed");
        self.changed.settle(());
    }
}

#[test]
fn a_call_and_the_servers_own_messages_reach_state_that_is_not_send() {
    let seen = state();
    let kept = seen.clone();
    spine(async move {
        let server = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fakes/mcp-server.mjs");
        let mut command = tokio::process::Command::new("node");
        command.arg(server);
        let changed = Task::pending();
        let handler = Handler {
            state: kept.clone(),
            changed: changed.clone(),
            _local: Rc::new(()),
        };
        // Started by hand-poll, as every unawaited call is.
        let client = start(async move {
            handler
                .serve(TokioChildProcess::new(command).map_err(|e| e.to_string())?)
                .await
                .map(Rc::new)
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap();

        let tools = client.list_tools(None).await.unwrap();
        note(&kept, format!("tool {}", tools.tools[0].name));

        let arguments = serde_json::Map::from_iter([("say".to_owned(), "hi".into())]);
        let peer = client.clone();
        let call = start(async move {
            let request = CallToolRequestParams::new("echo").with_arguments(arguments);
            peer.call_tool(request)
                .await
                .map(|result| Rc::new(result.content))
                .map_err(|e| e.to_string())
        });
        note(&kept, "call started");
        let content = call.await.unwrap();
        changed.await;
        let text = content[0].as_text().map(|text| text.text.clone()).unwrap();
        note(&kept, text);
    });
    let all = lines(&seen);
    assert_eq!(all[..2], ["tool echo", "call started"], "{all:?}");
    assert_eq!(all.last().unwrap(), "2025-11-25 strada-brain/1.0.0 hi");
    assert!(all.iter().any(|line| line == "ping"), "{all:?}");
    assert!(all.iter().any(|line| line == "tools changed"), "{all:?}");
}
