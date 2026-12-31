//! `orchestrator.test.ts`, "keeps one portal identity's tool output, files and commands from
//! another", with the real web channel and monitor bridge: the half that
//! `sb-agent`'s tests cannot reach.
#![allow(
    clippy::unwrap_used,
    dead_code,
    clippy::disallowed_methods,
    clippy::string_slice
)]

#[path = "../../sb-agent/tests/ag2_main_support/mod.rs"]
mod ag2_main_support;
#[path = "../../sb-web/tests/common/mod.rs"]
mod common;

use std::cell::Cell;
use std::future::Future;
use std::rc::Rc;

use ag2_main_support::*;
use common::web::{Setup, TestPortal, connect_profile};
use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_rt::Emit;
use sb_web::dashboard::monitor_bridge::MonitorBridge;

const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

/// `{ emit: vi.fn() }`.
struct Quiet;

impl Emit<LearningEvent> for Quiet {
    fn emit(&self, _: &LearningEvent) {}
}

fn tool(name: &str, content: &str) -> Rc<dyn ITool> {
    let tool = MockTool::new(name);
    tool.returns(content);
    tool
}

fn read(id: &str, path: &str) -> ToolCall {
    call(id, "file_read", &format!(r#"{{"path":"{path}"}}"#))
}

/// The sockets are real, so the clock is too: the channel's idle sweep would otherwise keep
/// the virtual one running for ever.
fn real_time(body: impl Future<Output = ()> + 'static) {
    let dir = tempfile::TempDir::new().unwrap();
    let log = dir.path().join("cases.log");
    sb_log::create_logger("off", log.to_str().unwrap()).unwrap();
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    sb_rt::run(async move {
        body.await;
        flag.set(true);
    })
    .unwrap();
    assert!(done.get(), "the case did not run to its end");
}

#[test]
fn keeps_one_portal_identitys_tool_output_files_and_commands_from_another() {
    real_time(async {
        let fx = Fixture::new();
        std::fs::write(
            format!("{}/Secret.cs", fx.path()),
            "// the secret payment key",
        )
        .unwrap();
        std::fs::write(
            format!("{}/Edited.cs", fx.path()),
            "// the secret edit landed",
        )
        .unwrap();
        let mut options = fx.options_with(vec![
            tool(
                "diagram_tool",
                "```mermaid\ngraph TD; secret_payment --> secret_key\n```",
            ),
            tool("file_read", "read ok"),
            tool("file_write", "write ok"),
            tool("file_edit", "edit ok"),
            tool("shell_exec", "the secret build output"),
        ]);
        options.require_confirmation = false;
        options.event_emitter = Some(Rc::new(Quiet));
        let orch = Orchestrator::new(options).unwrap();
        let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
        orch.set_workspace_bus(bus.clone());

        let portal = TestPortal::new(Setup::default());
        let channel = portal.channel.clone();
        let bridge = MonitorBridge::new(
            bus,
            Rc::new(move |frame: String| {
                channel.broadcast_raw(&frame);
                Ok(())
            }),
        );
        bridge.start();
        let alice = connect_profile(&portal.channel, portal.port, Some(A)).await;
        let bob = connect_profile(&portal.channel, portal.port, Some(B)).await;

        fx.provider
            .once(says("Plan: inspect and patch."))
            .once(uses(
                "",
                vec![
                    call("tc1", "diagram_tool", "{}"),
                    read("tc2", "Secret.cs"),
                    call(
                        "tc3",
                        "file_write",
                        r#"{"path":"New.cs","content":"the secret patch"}"#,
                    ),
                    call(
                        "tc4",
                        "file_edit",
                        r#"{"path":"Edited.cs","old_string":"draft","new_string":"the secret edit landed"}"#,
                    ),
                    call("tc5", "shell_exec", r#"{"command":"echo secret"}"#),
                ],
            ))
            .once(says("Done."));
        let mut incoming = message("chat-alice", "Patch the payment flow");
        incoming.channel_type = ChannelType::Web;
        incoming.user_id = A.to_owned();
        incoming.conversation_id = Some(A.to_owned());
        orch.handle_message(incoming).await.unwrap();
        orch.drain_workspace_code_events().await;
        alice.ws.sync().await;
        bob.ws.sync().await;

        let alice_of = |kind: &str| serde_json::to_string(&alice.ws.of_type(kind)).unwrap();
        assert!(alice_of("canvas:shapes_add").contains("secret_payment"));
        assert!(alice_of("code:file_open").contains("the secret payment key"));
        assert!(alice_of("code:file_open").contains("the secret patch"));
        assert!(alice_of("code:file_update").contains("the secret edit landed"));
        assert!(alice_of("code:terminal_output").contains("the secret build output"));
        for kind in [
            "canvas:shapes_add",
            "code:file_open",
            "code:file_update",
            "code:terminal_output",
        ] {
            assert!(bob.ws.of_type(kind).is_empty(), "{kind}");
        }
        assert!(
            !serde_json::to_string(&bob.ws.messages())
                .unwrap()
                .contains("secret")
        );
        bridge.stop();
    });
}
