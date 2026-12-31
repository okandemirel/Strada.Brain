//! `src/integration.test.ts`: user, provider, tool, provider, channel. The original mocks the
//! framework prompt's text; nothing here reads it.
#![allow(clippy::unwrap_used)]

mod ag2_turns_support;

use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderResponse, UserContent,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;

/// The tool results among these messages: `(content, is_error)`.
fn tool_results(messages: &[ConversationMessage]) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    for message in messages {
        if let ConversationMessage::User(user) = message
            && let UserContent::Blocks(blocks) = &user.content
        {
            for block in blocks {
                if let MessageContent::ToolResult {
                    content, is_error, ..
                } = block
                {
                    found.push((content.to_string_lossy(), *is_error == Some(true)));
                }
            }
        }
    }
    found
}

/// One message to a fresh orchestrator holding a `file_read` stand-in.
async fn turn(
    replies: Vec<ProviderResponse>,
    after: ProviderResponse,
    chat: &str,
    text: &str,
) -> (Rc<Model>, Rc<Mock>, Rc<Chan>) {
    let model = Model::new(queued(replies, Some(after)));
    let read = Mock::answering(
        "file_read",
        "using UnityEngine;\npublic class Test {}",
        None,
    );
    let channel = Rc::new(Chan::default());
    let tools: Vec<Rc<dyn ITool>> = vec![read.clone()];
    let orch = Orchestrator::new(options(&model, tools, &channel, "/test/project")).unwrap();
    say(&orch, chat, "user-1", text).await;
    orch.dispose();
    (model, read, channel)
}

#[test]
fn handles_tool_call_round_trip_user_provider_tool_provider_channel() {
    run(async {
        let (model, read, channel) = turn(
            vec![
                text_reply("Plan: read the file, then answer."),
                calls_reply(
                    "Let me read that file.",
                    vec![call("tc-1", "file_read", object(&[("path", "test.cs")]))],
                ),
            ],
            text_reply("Here is the content of the file."),
            "integration-1",
            "Read the file at Assets/test.cs",
        )
        .await;

        assert!(model.calls() >= 3);
        assert_eq!(read.run_count(), 1);
        assert_eq!(
            Value::Object(read.runs.borrow()[0].clone()),
            object(&[("path", "test.cs")])
        );
        assert_eq!(*read.projects.borrow(), ["/test/project"]);
        let asked = model.asked.borrow();
        let results = tool_results(&asked.last().unwrap().messages);
        assert!(!results.is_empty());
        assert!(results[0].0.contains("using UnityEngine"));
        assert!(
            channel
                .to("integration-1")
                .contains(&"Here is the content of the file.".to_owned())
        );
    });
}

#[test]
fn handles_simple_text_response_without_tool_calls() {
    run(async {
        let reply = text_reply("Hello! How can I help you?");
        let (model, read, channel) = turn(Vec::new(), reply, "integration-2", "Hello").await;

        // PLANNING and EXECUTING: two calls, no tool loop.
        assert_eq!(model.calls(), 2);
        assert_eq!(read.run_count(), 0);
        assert!(
            channel
                .to("integration-2")
                .contains(&"Hello! How can I help you?".to_owned())
        );
    });
}

#[test]
fn does_not_leak_provider_reasoning_blocks_to_the_cli_visible_response() {
    run(async {
        let reply = text_reply("<reasoning>\ninternal-only\n</reasoning>\n\nVisible answer.");
        let (_, _, channel) = turn(
            Vec::new(),
            reply,
            "integration-reasoning",
            "Explain briefly",
        )
        .await;

        assert!(
            channel
                .to("integration-reasoning")
                .contains(&"Visible answer.".to_owned())
        );
    });
}

#[test]
fn handles_unknown_tool_call_by_sending_error_result_back_to_provider() {
    run(async {
        let (model, read, channel) = turn(
            vec![
                text_reply("Plan: try the special tool."),
                calls_reply(
                    "Let me try that.",
                    vec![call("tc-bad", "nonexistent_tool", object(&[]))],
                ),
            ],
            text_reply("Sorry, I could not find that tool."),
            "integration-3",
            "Do something special",
        )
        .await;

        assert!(model.calls() >= 3);
        assert_eq!(read.run_count(), 0);
        let asked = model.asked.borrow();
        let results = tool_results(&asked.last().unwrap().messages);
        assert!(!results.is_empty());
        assert!(results[0].0.contains("unknown tool"), "{}", results[0].0);
        assert!(results[0].1);
        assert!(
            channel
                .to("integration-3")
                .contains(&"Sorry, I could not find that tool.".to_owned())
        );
    });
}
