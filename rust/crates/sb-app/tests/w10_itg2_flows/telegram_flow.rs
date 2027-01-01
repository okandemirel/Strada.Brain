//! `telegram-flow.test.ts`.

use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
use sb_testkit::tests::helpers::mock_channel::{
    MockChannelAdapter, MockChannelOverrides, create_mock_telegram_channel,
};
use sb_testkit::tests::helpers::mock_provider::{MockAiProvider, MockResponse, PartialResponse};
use sb_tools::agents::tools::file_read::FileReadTool;
use sb_tools::agents::tools::file_write::FileWriteTool;

use super::support::*;

struct Flow {
    project: Project,
    channel: Rc<MockChannelAdapter>,
    provider: Rc<MockAiProvider>,
    _orchestrator: Rc<Orchestrator>,
}

async fn before_each() -> Flow {
    let project = Project::new();
    let channel = create_mock_telegram_channel(MockChannelOverrides::default());
    let provider = provider();
    let setup = Setup {
        tools: vec![Rc::new(FileReadTool), Rc::new(FileWriteTool)],
        ..Setup::default()
    };
    let orchestrator = connected(&provider, &channel, &project, setup).await;
    Flow {
        project,
        channel,
        provider,
        _orchestrator: orchestrator,
    }
}

fn answer(text: &str, input: f64, output: f64) -> PartialResponse {
    use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
    PartialResponse {
        usage: Some(TokenUsage {
            input_tokens: input,
            output_tokens: output,
            total_tokens: input + output,
            ..TokenUsage::default()
        }),
        ..says(text)
    }
}

fn handled(text: &str) -> Result<Option<MockResponse>, AppError> {
    Ok(Some(answer(text, 50.0, 20.0).over(MockResponse {
        text: js(""),
        tool_calls: Vec::new(),
        stop_reason: Stop::EndTurn,
        usage: Default::default(),
    })))
}

mod basic_message_flow {
    use super::*;

    #[test]
    fn should_receive_message_and_send_response() {
        run(async {
            let f = before_each().await;
            f.provider.queue_responses([
                answer("Hello! I received your message.", 50.0, 20.0),
                answer("Hello! I received your message.", 50.0, 20.0),
            ]);

            f.channel
                .simulate_incoming_message(
                    "chat-123",
                    &js("Hello bot!"),
                    Some("user-456"),
                    None,
                    None,
                )
                .await
                .unwrap();

            assert!(!f.channel.sent_markdowns().is_empty());
            assert!(has_markdown(&f.channel, "Hello! I received your message."));
        });
    }

    #[test]
    fn should_handle_messages_with_markdown_formatting() {
        run(async {
            let f = before_each().await;
            let text = "Here's some **bold** and `code` formatting.";
            f.provider
                .queue_responses([answer(text, 50.0, 25.0), answer(text, 50.0, 25.0)]);

            say(&f.channel, "chat-456", "Show me formatting").await;

            let last = last_markdown(&f.channel, "chat-456");
            assert!(last.contains("**bold**"), "{last}");
            assert!(last.contains("`code`"), "{last}");
        });
    }
}

mod tool_call_flow_file_read {
    use super::*;

    #[test]
    fn should_execute_file_read_tool_when_llm_requests_it() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/PlayerController.cs",
                "public class PlayerController : MonoBehaviour { }",
            );
            f.provider.simulate_tool_call_flow(
                vec![call(
                    "tool-1",
                    "file_read",
                    &[("path", "Assets/Scripts/PlayerController.cs")],
                )],
                "I found the PlayerController. It extends MonoBehaviour as expected.",
                None,
            );

            say(&f.channel, "chat-789", "Read the PlayerController file").await;

            f.provider.assert_tool_called("file_read").unwrap();
            let interactions = f.provider.interactions();
            assert!(interactions.len() >= 2);
            assert!(interactions[1].messages.iter().any(|m| m.role() == "user"));
            assert!(has_markdown(&f.channel, "PlayerController"));
            assert!(has_markdown(&f.channel, "MonoBehaviour"));
            let read = f.provider.get_tool_result("file_read").unwrap();
            assert!(!read.is_error, "{:?}", read.content);
        });
    }

    #[test]
    fn should_handle_file_not_found_error_gracefully() {
        run(async {
            let f = before_each().await;
            f.provider.simulate_tool_call_flow(
                vec![call(
                    "tool-1",
                    "file_read",
                    &[("path", "Assets/Scripts/NonExistent.cs")],
                )],
                "I couldn't find that file. Please check the path.",
                None,
            );

            say(&f.channel, "chat-error", "Read NonExistent.cs").await;

            assert!(!f.channel.sent_markdowns().is_empty());
            assert!(!f.provider.get_tool_call_interactions().is_empty());
        });
    }

    #[test]
    fn should_handle_multiple_file_reads_in_sequence() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/PlayerController.cs",
                "public class PlayerController { }",
            );
            f.project
                .write("Assets/Scripts/EnemyAI.cs", "public class EnemyAI { }");
            f.provider.simulate_multi_tool_sequence(
                vec![
                    (
                        vec![call(
                            "tool-1",
                            "file_read",
                            &[("path", "Assets/Scripts/PlayerController.cs")],
                        )],
                        "Let me check the player controller first...".to_owned(),
                    ),
                    (
                        vec![call(
                            "tool-2",
                            "file_read",
                            &[("path", "Assets/Scripts/EnemyAI.cs")],
                        )],
                        "Now let me check the enemy AI...".to_owned(),
                    ),
                ],
                "I've reviewed both files. PlayerController handles movement, EnemyAI handles \
                 behavior.",
            );

            say(&f.channel, "chat-multi", "Review both files").await;

            let calls = f.provider.get_all_tool_calls();
            for path in [
                "Assets/Scripts/PlayerController.cs",
                "Assets/Scripts/EnemyAI.cs",
            ] {
                assert!(calls.iter().any(|c| input_of(c, "path") == path), "{path}");
            }
            assert!(has_markdown(&f.channel, "PlayerController"));
            assert!(has_markdown(&f.channel, "EnemyAI"));
        });
    }
}

mod tool_call_flow_file_write {
    use super::*;

    #[test]
    fn should_write_file_when_llm_requests_it() {
        run(async {
            let f = before_each().await;
            f.provider.simulate_tool_call_flow(
                vec![call(
                    "tool-1",
                    "file_write",
                    &[
                        ("path", "Assets/Scripts/NewScript.cs"),
                        ("content", "public class NewScript : MonoBehaviour { }"),
                    ],
                )],
                "I've created the NewScript.cs file for you.",
                None,
            );

            say(
                &f.channel,
                "chat-write",
                "Create a new script called NewScript",
            )
            .await;

            f.provider.assert_tool_called("file_write").unwrap();
            let calls = f.provider.get_all_tool_calls();
            let write = calls.iter().find(|c| c.name == "file_write").unwrap();
            assert_eq!(input_of(write, "path"), "Assets/Scripts/NewScript.cs");
            assert!(input_of(write, "content").contains("NewScript"));
        });
    }
}

mod session_management {
    use super::*;

    #[test]
    fn should_maintain_conversation_context_within_a_session() {
        run(async {
            let f = before_each().await;
            let first = "I understand you're asking about PlayerController.";
            f.provider
                .queue_responses([answer(first, 100.0, 30.0), answer(first, 100.0, 30.0)]);

            say(&f.channel, "chat-session", "Tell me about PlayerController").await;

            f.provider
                .register_response_handler("context-check", |input| {
                    let has_context = input.messages.iter().any(|m| {
                        matches!(m, ConversationMessage::Assistant(_))
                            && string_content(m).contains("PlayerController")
                    });
                    if has_context {
                        handled("Yes, I remember we were discussing PlayerController.")
                    } else {
                        Ok(None)
                    }
                });

            say(&f.channel, "chat-session", "What were we talking about?").await;

            assert!(has_markdown(&f.channel, "remember"));
            assert!(has_markdown(&f.channel, "PlayerController"));
        });
    }

    #[test]
    fn should_isolate_sessions_between_different_chats() {
        run(async {
            let f = before_each().await;
            f.provider
                .register_response_handler("chat-isolation", |input| {
                    let text = input
                        .messages
                        .iter()
                        .rev()
                        .find(|m| {
                            matches!(m, ConversationMessage::User(user)
                                if matches!(user.content,
                                    sb_contracts::agents::providers::provider_core_interface::UserContent::Text(_)))
                        })
                        .map(string_content)
                        .unwrap_or_default();
                    if text.contains("Message A") {
                        handled("Response for chat A")
                    } else if text.contains("Message B") {
                        handled("Response for chat B")
                    } else {
                        Ok(None)
                    }
                });

            say(&f.channel, "chat-A", "Message A").await;
            say(&f.channel, "chat-B", "Message B").await;

            assert!(!f.channel.get_markdowns_for_chat("chat-A").is_empty());
            assert!(!f.channel.get_markdowns_for_chat("chat-B").is_empty());
            assert!(has_markdown_in(&f.channel, "Response for chat A", "chat-A"));
            assert!(has_markdown_in(&f.channel, "Response for chat B", "chat-B"));
        });
    }
}

mod rate_limiting_and_safety {
    use super::*;

    #[test]
    fn should_process_messages_with_proper_channel_integration() {
        run(async {
            let f = before_each().await;
            f.provider
                .queue_response(answer("Here's your answer...", 50.0, 20.0));

            say(&f.channel, "chat-typing", "Quick question").await;

            assert!(!f.channel.sent_markdowns().is_empty());
        });
    }
}

mod error_handling {
    use super::*;

    #[test]
    fn should_handle_provider_errors_gracefully() {
        run(async {
            let f = before_each().await;
            f.provider
                .chat_stream_spy
                .mock_resolved_value(Err(AppError::new("Provider API error")));

            say(&f.channel, "chat-error", "Trigger error").await;

            assert!(!f.channel.sent_markdowns().is_empty());
            let last = last_markdown(&f.channel, "chat-error");
            assert!(!last.contains("stack"), "{last}");
            assert!(!last.contains("at Object"), "{last}");
        });
    }
}
