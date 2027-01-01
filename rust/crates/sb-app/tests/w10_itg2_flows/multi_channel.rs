//! `multi-channel.test.ts`.

use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_testkit::tests::helpers::mock_channel::{
    MockChannelAdapter, MockChannelOverrides, create_mock_discord_channel,
    create_mock_telegram_channel,
};
use sb_testkit::tests::helpers::mock_provider::{MockAiProvider, MockResponse, PartialResponse};
use sb_tools::agents::tools::code_search::CodeSearchTool;
use sb_tools::agents::tools::file_read::FileReadTool;
use sb_tools::agents::tools::file_write::FileWriteTool;

use super::support::*;

struct Flow {
    project: Project,
    telegram: Rc<MockChannelAdapter>,
    discord: Rc<MockChannelAdapter>,
    provider: Rc<MockAiProvider>,
    _orchestrators: [Rc<Orchestrator>; 2],
}

async fn before_each() -> Flow {
    let project = Project::new();
    let telegram = create_mock_telegram_channel(MockChannelOverrides::default());
    let discord = create_mock_discord_channel(MockChannelOverrides::default());
    let provider = provider();
    // `search` of the original answers `{ success: true, value: [] }`: no case reads what the
    // tool makes of it.
    let rag = Rag::new(|_| Vec::new(), stats(10.0, 50.0));
    let tools: Vec<Rc<dyn ITool>> = vec![Rc::new(FileReadTool), Rc::new(CodeSearchTool::new(rag))];
    let setup = |tools| Setup {
        tools,
        ..Setup::default()
    };
    let first = connected(&provider, &telegram, &project, setup(tools.clone())).await;
    let second = connected(&provider, &discord, &project, setup(tools)).await;
    Flow {
        project,
        telegram,
        discord,
        provider,
        _orchestrators: [first, second],
    }
}

/// `channel.simulateIncomingMessage` without awaiting it yet.
fn sending(channel: &Rc<MockChannelAdapter>, chat: &str, text: &str) -> sb_rt::Task<()> {
    let (channel, chat, text) = (channel.clone(), chat.to_owned(), text.to_owned());
    sb_rt::start(async move { say(&channel, &chat, &text).await })
}

fn used(text: &str, input: f64, output: f64) -> PartialResponse {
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
    Ok(Some(says(text).over(MockResponse {
        text: js(""),
        tool_calls: Vec::new(),
        stop_reason: Stop::EndTurn,
        usage: Default::default(),
    })))
}

/// A response chosen by what the run's messages say.
fn route(
    provider: &MockAiProvider,
    name: &str,
    routes: [(&'static [&'static str], &'static str); 2],
) {
    provider.register_response_handler(name, move |input| {
        let content = joined(input.messages);
        for (needles, reply) in routes {
            if needles.iter().all(|needle| content.contains(needle)) {
                return handled(reply);
            }
        }
        Ok(None)
    });
}

mod concurrent_message_handling {
    use super::*;

    #[test]
    fn should_handle_messages_from_telegram_and_discord_simultaneously() {
        run(async {
            let f = before_each().await;
            route(
                &f.provider,
                "channel-router",
                [
                    (
                        &["/command execute"],
                        "Telegram response: I received your command!",
                    ),
                    (&["!status"], "Discord response: Status check complete!"),
                ],
            );

            let first = sending(&f.telegram, "tg-chat-1", "/command execute");
            let second = sending(&f.discord, "discord-chat-1", "!status");
            first.await;
            second.await;

            assert!(has_markdown(&f.telegram, "Telegram response"));
            assert!(has_markdown(&f.discord, "Discord response"));
            assert!(!has_markdown(&f.telegram, "Discord response"));
            assert!(!has_markdown(&f.discord, "Telegram response"));
        });
    }

    #[test]
    fn should_handle_tool_calls_from_both_channels() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/GameManager.cs",
                "public class GameManager { }",
            );
            let turn = |text: &str, call: ToolCall| PartialResponse {
                tool_calls: Some(vec![call]),
                stop_reason: Some(Stop::ToolUse),
                ..used(text, 200.0, 100.0)
            };

            f.provider.queue_response(turn(
                "I'll read that file from Telegram...",
                call(
                    "tool-tg-1",
                    "file_read",
                    &[("path", "Assets/Scripts/GameManager.cs")],
                ),
            ));
            say(&f.telegram, "tg-chat-tool", "Read GameManager file").await;
            f.provider
                .queue_response(used("Telegram result: GameManager found!", 300.0, 50.0));
            say(&f.telegram, "tg-chat-tool-2", "What did you find?").await;

            f.provider.queue_response(turn(
                "I'll search from Discord...",
                call("tool-disc-1", "code_search", &[("query", "game manager")]),
            ));
            say(&f.discord, "discord-chat-tool", "Search for game manager").await;
            f.provider.queue_response(used(
                "Discord result: Found GameManager class!",
                300.0,
                50.0,
            ));
            say(&f.discord, "discord-chat-tool-2", "Show results").await;

            assert!(!f.telegram.sent_markdowns().is_empty());
            assert!(!f.discord.sent_markdowns().is_empty());
            f.provider.assert_tool_called("file_read").unwrap();
            f.provider.assert_tool_called("code_search").unwrap();
        });
    }
}

mod session_isolation {
    use super::*;

    #[test]
    fn should_maintain_separate_sessions_for_different_channels() {
        run(async {
            let f = before_each().await;
            let first = "I understand you're asking about PlayerController on Telegram.";
            f.provider
                .queue_responses([used(first, 100.0, 30.0), used(first, 100.0, 30.0)]);
            say(
                &f.telegram,
                "tg-session-test",
                "Tell me about PlayerController",
            )
            .await;

            let second = "I understand you're asking about EnemyAI on Discord.";
            f.provider
                .queue_responses([used(second, 100.0, 30.0), used(second, 100.0, 30.0)]);
            say(&f.discord, "discord-session-test", "Tell me about EnemyAI").await;

            route(
                &f.provider,
                "context-check",
                [
                    (
                        &["Telegram", "PlayerController"],
                        "Yes, on Telegram we were discussing PlayerController.",
                    ),
                    (
                        &["Discord", "EnemyAI"],
                        "Yes, on Discord we were discussing EnemyAI.",
                    ),
                ],
            );

            let first = sending(
                &f.telegram,
                "tg-session-test",
                "What were we talking about?",
            );
            let second = sending(
                &f.discord,
                "discord-session-test",
                "What were we talking about?",
            );
            first.await;
            second.await;

            assert!(has_markdown(
                &f.telegram,
                "Telegram we were discussing PlayerController"
            ));
            assert!(has_markdown(
                &f.discord,
                "Discord we were discussing EnemyAI"
            ));
            assert!(!has_markdown(&f.telegram, "EnemyAI"));
            assert!(!has_markdown(&f.discord, "PlayerController"));
        });
    }

    #[test]
    fn should_maintain_separate_sessions_for_different_chats_on_the_same_channel() {
        run(async {
            let f = before_each().await;
            f.provider
                .queue_response(says("Context for Chat A: discussing Topic A"));
            say(&f.telegram, "tg-chat-a", "Let's talk about Topic A").await;
            f.provider
                .queue_response(says("Context for Chat B: discussing Topic B"));
            say(&f.telegram, "tg-chat-b", "Let's talk about Topic B").await;

            route(
                &f.provider,
                "multi-chat-check",
                [
                    (&["Topic A"], "We're discussing Topic A in this chat."),
                    (&["Topic B"], "We're discussing Topic B in this chat."),
                ],
            );

            let first = sending(&f.telegram, "tg-chat-a", "What are we discussing?");
            let second = sending(&f.telegram, "tg-chat-b", "What are we discussing?");
            first.await;
            second.await;

            assert!(has_markdown_in(&f.telegram, "Topic A", "tg-chat-a"));
            assert!(has_markdown_in(&f.telegram, "Topic B", "tg-chat-b"));
            assert!(!has_markdown_in(&f.telegram, "Topic B", "tg-chat-a"));
            assert!(!has_markdown_in(&f.telegram, "Topic A", "tg-chat-b"));
        });
    }
}

mod channel_specific_features {
    use super::*;

    #[test]
    fn should_use_provider_streaming_for_discord_if_enabled() {
        run(async {
            let f = before_each().await;
            let discord = create_mock_discord_channel(MockChannelOverrides {
                supports_streaming: Some(true),
                ..MockChannelOverrides::default()
            });
            let _streaming = connected(
                &f.provider,
                &discord,
                &f.project,
                Setup {
                    streaming_enabled: true,
                    ..Setup::default()
                },
            )
            .await;
            let text = "Streaming response for Discord";
            f.provider
                .queue_responses([used(text, 100.0, 30.0), used(text, 100.0, 30.0)]);

            say(&discord, "discord-stream", "Test streaming").await;

            assert!(f.provider.chat_stream_spy.call_count() > 0);
            assert!(has_markdown_in(&discord, text, "discord-stream"));
        });
    }

    /// The original swaps `requestConfirmation` for a spy answering "Yes"; the double's own
    /// spy records each question, and it answers "Yes" when it confirms by itself.
    #[test]
    fn should_use_confirmation_dialogs_appropriately_per_channel() {
        run(async {
            let f = before_each().await;
            let telegram = create_mock_telegram_channel(MockChannelOverrides::default());
            let discord = create_mock_discord_channel(MockChannelOverrides::default());
            let setup = || Setup {
                tools: vec![Rc::new(FileReadTool), Rc::new(FileWriteTool)],
                require_confirmation: true,
                ..Setup::default()
            };
            let _first = connected(&f.provider, &telegram, &f.project, setup()).await;
            let _second = connected(&f.provider, &discord, &f.project, setup()).await;
            for name in ["TestTG.cs", "TestDiscord.cs"] {
                f.project.write(
                    &format!("Assets/Modules/TestModule/{name}"),
                    "class Before {}",
                );
            }

            let script = |id: &str, class: &str| {
                [
                    used("Plan: create the file.", 40.0, 10.0),
                    asks(
                        "I'll create that file...",
                        call(
                            id,
                            "file_write",
                            &[
                                ("path", &format!("Assets/Modules/TestModule/{class}.cs")),
                                ("content", &format!("class {class} {{}}")),
                            ],
                        ),
                    ),
                ]
            };

            f.provider.queue_responses(script("tool-tg", "TestTG"));
            say(&telegram, "tg-confirm", "Create Test.cs file").await;
            f.provider
                .queue_responses(script("tool-disc", "TestDiscord"));
            say(&discord, "discord-confirm", "Create Test.cs file").await;

            assert!(telegram.request_confirmation_spy.call_count() > 0);
            assert!(discord.request_confirmation_spy.call_count() > 0);
        });
    }
}

mod load_handling {
    use super::*;

    #[test]
    fn should_handle_rapid_messages_from_multiple_channels() {
        run(async {
            let f = before_each().await;
            for i in 0..10 {
                f.provider
                    .queue_response(used(&format!("Response {i}"), 50.0, 20.0));
            }

            let mut messages = Vec::new();
            for i in 0..5 {
                messages.push(sending(
                    &f.telegram,
                    &format!("tg-load-{i}"),
                    &format!("Message {i} from Telegram"),
                ));
                messages.push(sending(
                    &f.discord,
                    &format!("discord-load-{i}"),
                    &format!("Message {i} from Discord"),
                ));
            }
            for message in messages {
                message.await;
            }

            assert!(f.telegram.sent_markdowns().len() >= 5);
            assert!(f.discord.sent_markdowns().len() >= 5);
        });
    }
}
