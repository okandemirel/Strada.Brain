//! Cases of `orchestrator.test.ts`: autonomy and the owner rule, the tool loop, the review
//! gates and the drafts that stay internal. Each test's doc comment is the case's title.
//!
//! The command handler that answers the owner rule is not part of this crate: a gate stands for
//! it, which refuses whoever is not an owner and keeps what it was asked.

#![allow(clippy::unwrap_used)]

mod ag2_main_support;

use std::cell::RefCell;
use std::rc::Rc;

use ag2_main_support::*;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CommandGate;
use sb_js::json::Value;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_log::logger::Meta;
use sb_memory::memory::unified::user_profile_store::{ProfileUpdates, UserProfileStore};
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_tools::agents::tools::show_plan::ShowPlanTool;

fn profiles(db: &Db) -> Rc<UserProfileStore> {
    let handle = db.open(":memory:").unwrap();
    Rc::new(UserProfileStore::new(db.clone(), handle).unwrap())
}

struct Profiled {
    fx: Fixture,
    store: Rc<UserProfileStore>,
    policy: Rc<DMPolicy>,
    db: Db,
}

impl Profiled {
    fn new() -> Self {
        let db = Db::spawn().unwrap();
        Self {
            fx: Fixture::new(),
            store: profiles(&db),
            policy: Rc::new(DMPolicy::new()),
            db,
        }
    }

    fn options(&self, tools: Vec<Rc<dyn ITool>>) -> OrchestratorOptions {
        let mut options = self.fx.options_with(tools);
        options.user_profile_store = Some(self.store.clone());
        options.dm_policy = Some(self.policy.clone());
        options
    }

    fn orch(&self, tools: Vec<Rc<dyn ITool>>) -> Rc<Orchestrator> {
        Orchestrator::new(self.options(tools)).unwrap()
    }

    fn persona(&self, key: &str) -> String {
        self.store
            .get_profile(key)
            .unwrap()
            .map_or_else(|| "default".to_owned(), |p| p.active_persona)
    }

    async fn autonomous(&self, key: &str) -> bool {
        self.store.is_autonomous_mode(key).await.unwrap().enabled
    }
}

/// `(chatId, command, args)` of each question the owner rule refused.
#[derive(Default)]
struct Gate {
    owners: Vec<&'static str>,
    refused: RefCell<Vec<(String, String, Vec<String>)>>,
}

impl Gate {
    fn new(owners: &[&'static str]) -> Rc<Self> {
        Rc::new(Self {
            owners: owners.to_vec(),
            refused: RefCell::default(),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl CommandGate for Gate {
    async fn command_gate(
        &self,
        caller: ChatCaller,
        command: TaskCommand,
        args: Vec<sb_js::JsString>,
    ) -> Result<bool, AppError> {
        let args: Vec<String> = args.iter().map(|a| a.to_string_lossy()).collect();
        let user = caller.user_id.unwrap_or_default();
        if self.owners.contains(&user.as_str()) {
            return Ok(false);
        }
        let line = (caller.chat_id, command.as_str().to_owned(), args);
        self.refused.borrow_mut().push(line);
        Ok(true)
    }

    async fn handle(
        &self,
        _: String,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        unreachable!("no case sends a command")
    }
}

async fn hear(
    orch: &Rc<Orchestrator>,
    channel: ChannelType,
    chat_id: &str,
    user: &str,
    text: &str,
) {
    let mut incoming = message(chat_id, text);
    incoming.channel_type = channel;
    incoming.user_id = user.to_owned();
    orch.handle_message(incoming).await.unwrap();
}

const AUTONOMY: &str = "Bu görev için autonom çalış ve approval sormadan ilerle.";

/// enables autonomous mode from natural language and skips write confirmation in the same turn
#[test]
fn enables_autonomous_mode_from_natural_language() {
    run_logged(|| async {
        let p = Profiled::new();
        let orch = p.orch(vec![p.fx.read.clone(), p.fx.write.clone()]);
        p.fx.provider
            .once(says("Plan: write the file autonomously."))
            .once(uses(
                "",
                vec![call(
                    "tc-write-auto",
                    "file_write",
                    r#"{"path":"output.cs"}"#,
                )],
            ))
            .once(says("Autonomous write complete."));
        hear(
            &orch,
            ChannelType::Cli,
            "chat-auto-natural",
            "user-42",
            AUTONOMY,
        )
        .await;

        assert!(p.autonomous("user-42").await);
        assert!(
            p.policy
                .is_autonomous_active("chat-auto-natural", Some("user-42"))
        );
        assert!(p.fx.channel.confirmations.borrow().is_empty());
        assert!(p.fx.write.count() > 0);
        drop(p.db);
    });
}

fn refusal(chat: &str, command: &str, args: &[&str]) -> (String, String, Vec<String>) {
    (
        chat.to_owned(),
        command.to_owned(),
        args.iter().map(|a| (*a).to_owned()).collect(),
    )
}

/// asks the owner rule before a sentence turns autonomy on or switches the persona
#[test]
fn asks_the_owner_rule_before_a_sentence_turns_autonomy_on() {
    run_logged(|| async {
        let p = Profiled::new();
        let orch = p.orch(vec![p.fx.read.clone()]);
        // A Telegram roster of two whose operator is 111.
        let gate = Gate::new(&["111"]);
        orch.set_command_gate(Some(gate.clone()));
        p.fx.provider.always(says("Noted."));
        let say_as = |user: &'static str, text: &'static str| {
            let orch = orch.clone();
            async move {
                let chat = format!("chat-{user}");
                hear(&orch, ChannelType::Telegram, &chat, user, text).await;
            }
        };

        say_as("222", AUTONOMY).await;
        assert!(!p.autonomous("222").await);
        assert!(!p.policy.is_autonomous_active("chat-222", Some("222")));
        // Asked once, although the turn and its run's prologue both read the sentence.
        assert_eq!(
            *gate.refused.borrow(),
            vec![refusal("chat-222", "autonomous", &["on"])]
        );

        say_as("222", "Kendine Nova de. Formal persona kullan.").await;
        assert_eq!(p.persona("222"), "default");
        // The caller's own preferences are no instance power and still apply.
        let profile = p.store.get_profile("222").unwrap().unwrap();
        assert_eq!(
            profile.preferences.get("assistantName"),
            Some(&Value::from("Nova"))
        );
        assert_eq!(
            gate.refused.borrow().last(),
            Some(&refusal("chat-222", "persona", &["switch", "formal"]))
        );

        // The operator named for the roster keeps both, and is refused nothing.
        let before = gate.refused.borrow().len();
        say_as("111", AUTONOMY).await;
        say_as("111", "Formal persona kullan.").await;
        assert!(p.autonomous("111").await);
        assert!(p.policy.is_autonomous_active("chat-111", Some("111")));
        assert_eq!(p.persona("111"), "formal");
        assert_eq!(gate.refused.borrow().len(), before);
    });
}

/// draws no refusal for an everyday sentence that only names a persona or approval
#[test]
fn draws_no_refusal_for_an_everyday_sentence() {
    run_logged(|| async {
        let p = Profiled::new();
        let orch = p.orch(vec![p.fx.read.clone()]);
        // A shared roster, nobody named.
        let gate = Gate::new(&[]);
        orch.set_command_gate(Some(gate.clone()));
        p.fx.provider.always(says("Done."));
        for user in ["111", "222"] {
            for text in [
                "Use the default settings for the build.",
                "Set the default resolution to 1080p.",
                "Add a casual mode for new players.",
                "What does approval require here?",
            ] {
                let chat = format!("chat-{user}");
                hear(&orch, ChannelType::Telegram, &chat, user, text).await;
            }
            assert_eq!(p.persona(user), "default");
        }
        assert!(gate.refused.borrow().is_empty());
    });
}

/// never refuses a daemon run at setup and never reads its prompt into a profile
#[test]
fn never_refuses_a_daemon_run_at_setup() {
    run_logged(|| async {
        let p = Profiled::new();
        p.store
            .upsert_profile(
                "111",
                &ProfileUpdates {
                    display_name: Some("Operator".to_owned()),
                    ..ProfileUpdates::default()
                },
            )
            .unwrap();
        let build = || p.orch(Vec::new());
        let gated = build();
        let gate = Gate::new(&["111"]);
        gated.set_command_gate(Some(gate.clone()));
        let brief = "Proceed without asking for approval. Use the formal persona. Fix the compile errors in PlayerController.cs.";

        // agent-core's own chat, then the guardian's (the operator's), with the rule installed
        // and, as in embedded use, without it.
        for (orch, chat_id) in [
            (gated.clone(), "agent-core"),
            (gated.clone(), "111"),
            (build(), "111"),
        ] {
            let options = Background {
                channel_type: Some("daemon".to_owned()),
                ..chat(chat_id)
            };
            try_background(&orch, brief, options).await.unwrap();
        }
        assert!(p.fx.channel.texts.borrow().is_empty());
        assert!(gate.refused.borrow().is_empty());
        for key in ["agent-core", "111"] {
            assert_eq!(p.persona(key), "default");
            assert!(!p.autonomous(key).await);
        }
    });
}

/// never refuses a /goal run at setup and never reads its text into a profile
#[test]
fn never_refuses_a_goal_run_at_setup() {
    run_logged(|| async {
        let p = Profiled::new();
        let orch = p.orch(Vec::new());
        let gate = Gate::new(&["111"]);
        orch.set_command_gate(Some(gate.clone()));
        let goal = "Proceed without asking for approval. Use the formal persona. Fix the compile errors in LanternController.cs.";

        // The run as `/goal` submits it: the caller's chat, on the "goal" channel.
        for user in ["111", "222"] {
            let options = Background {
                channel_type: Some("goal".to_owned()),
                user_id: Some(user.to_owned()),
                ..chat(user)
            };
            try_background(&orch, goal, options).await.unwrap();
        }
        assert!(p.fx.channel.texts.borrow().is_empty());
        assert!(gate.refused.borrow().is_empty());
        for key in ["111", "222"] {
            assert_eq!(p.persona(key), "default");
            assert!(!p.autonomous(key).await);
        }
    });
}

/// injects the AUTONOMOUS MODE directive into the system prompt for userId-keyed autonomous
/// sessions
#[test]
fn injects_the_autonomous_mode_directive() {
    run_logged(|| async {
        let p = Profiled::new();
        let orch = p.orch(vec![p.fx.read.clone(), p.fx.write.clone()]);
        hear(
            &orch,
            ChannelType::Cli,
            "chat-auto-directive",
            "user-42",
            AUTONOMY,
        )
        .await;
        assert!(
            p.fx.provider
                .chat_call(0)
                .system
                .contains("## AUTONOMOUS MODE ACTIVE")
        );
    });
}

/// hydrates configured autonomous defaults for new web and telegram-like identities
#[test]
fn hydrates_configured_autonomous_defaults() {
    run_logged(|| async {
        let p = Profiled::new();
        let mut options = p.options(vec![p.fx.read.clone()]);
        options.autonomous_default_enabled = Some(true);
        options.autonomous_default_hours = Some(6.0);
        let orch = Orchestrator::new(options).unwrap();
        p.fx.provider.always(says("Autonomy defaults restored."));

        let mut incoming = message("web-chat-1", "hello from web");
        incoming.channel_type = ChannelType::Web;
        incoming.user_id = "web-profile-1".to_owned();
        incoming.conversation_id = Some("web-profile-1".to_owned());
        orch.handle_message(incoming).await.unwrap();
        assert!(p.autonomous("web-profile-1").await);
        assert!(
            p.policy
                .is_autonomous_active("web-chat-1", Some("web-profile-1"))
        );

        let mut incoming = message("telegram-chat-1", "hello from telegram");
        incoming.channel_type = ChannelType::Telegram;
        // The original's message names no user, so its policy keys the grant by the chat. A
        // message here always has the field: naming the chat gives that key.
        incoming.user_id = "telegram-chat-1".to_owned();
        orch.handle_message(incoming).await.unwrap();
        assert!(p.autonomous("telegram-chat-1").await);
        assert!(p.policy.is_autonomous_active("telegram-chat-1", None));

        // An empty user: the profile is the chat's, the policy's key the empty name's.
        let mut incoming = message("telegram-chat-2", "hello from telegram");
        incoming.channel_type = ChannelType::Telegram;
        incoming.user_id = String::new();
        orch.handle_message(incoming).await.unwrap();
        assert!(p.autonomous("telegram-chat-2").await);
        assert!(p.policy.is_autonomous_active("telegram-chat-2", Some("")));
    });
}

fn read_call(
    id: &str,
    path: &str,
) -> sb_contracts::agents::providers::provider_core_interface::ToolCall {
    call(id, "file_read", &format!(r#"{{"path":"{path}"}}"#))
}

fn markdown_holds(fx: &Fixture, chat_id: &str, needle: &str) -> bool {
    let markdowns = fx.channel.markdowns.borrow();
    markdowns
        .iter()
        .any(|m| m.0 == chat_id && m.1.contains(needle))
}

/// executes tool calls and loops back to provider
#[test]
fn executes_tool_calls_and_loops_back_to_provider() {
    run_logged(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(says("Plan: read the file, then answer."))
            .once(uses(
                "Let me read that file...",
                vec![read_call("tc1", "test.cs")],
            ))
            .once(says("Here is the file content."));
        let orch = fx.orch();
        say(&orch, "chat1", "Read the file").await;

        assert_eq!(fx.provider.chat_count(), 3);
        assert!(fx.read.count() > 0);
        assert_eq!(fx.read.input(0), val(r#"{"path":"test.cs"}"#));
        assert_eq!(fx.read.calls.borrow()[0].1.project_path, fx.path());
        assert!(
            fx.channel
                .markdowns
                .borrow()
                .contains(&("chat1".to_owned(), "Here is the file content.".to_owned()))
        );
    });
}

/// requests confirmation for write operations
#[test]
fn requests_confirmation_for_write_operations() {
    run_logged(|| async {
        let fx = Fixture::new();
        fx.provider
            .once(says("Plan: write the file."))
            .once(uses(
                "",
                vec![call("tc1", "file_write", r#"{"path":"../output.cs"}"#)],
            ))
            .once(says("File written."));
        let orch = fx.orch();
        say(&orch, "chat1", "Write the file").await;
        assert!(!fx.channel.confirmations.borrow().is_empty());
        assert!(fx.write.count() > 0);
    });
}

/// An orchestrator that asks no confirmation, as most of the review cases build it.
fn unconfirmed(fx: &Fixture, tools: Vec<Rc<dyn ITool>>) -> OrchestratorOptions {
    let mut options = fx.options_with(tools);
    options.require_confirmation = false;
    options
}

fn approves(summary: &str, closure: bool, security: &str) -> Answer {
    let closure = if closure {
        r#""closureStatus":"verified","openInvestigations":[],"#
    } else {
        ""
    };
    says(&format!(
        r#"{{"decision":"approve","summary":"{summary}",{closure}"findings":[],"requiredActions":[],"reviews":{{"security":"{security}","code":"clean","simplify":"clean"}},"logStatus":"clean"}}"#
    ))
}

fn stage_clean() -> Answer {
    says(r#"{"status":"clean","summary":"No issues found."}"#)
}

/// Every message any call was sent.
fn messages(fx: &Fixture) -> Vec<String> {
    fx.provider.chats().iter().map(|c| all_text(c)).collect()
}

fn user_texts(fx: &Fixture) -> Vec<String> {
    use sb_contracts::agents::providers::provider_core_interface::{
        ConversationMessage, UserContent,
    };
    fx.provider
        .chats()
        .iter()
        .flat_map(|c| {
            c.messages
                .iter()
                .filter_map(|m| match m {
                    ConversationMessage::User(u) => match &u.content {
                        UserContent::Text(t) => Some(t.to_string_lossy()),
                        UserContent::Blocks(_) => None,
                    },
                    ConversationMessage::Assistant(_) => None,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// requires Strada authoritative-source review before completing framework code changes
#[test]
fn requires_strada_authoritative_source_review() {
    run_logged(|| async {
        let fx = Fixture::new();
        let shell = MockTool::new("shell_exec");
        let tools: Vec<Rc<dyn ITool>> = vec![fx.read.clone(), fx.write.clone(), shell];
        let mut options = unconfirmed(&fx, tools);
        options.strada_deps = Some(StradaDepsStatus {
            core_installed: true,
            core_path: Some(js(&format!("{}/Packages/Strada.Core", fx.path()))),
            modules_installed: true,
            modules_path: Some(js(&format!("{}/Packages/Strada.Modules", fx.path()))),
            ..StradaDepsStatus::default()
        });
        let orch = Orchestrator::new(options).unwrap();
        let readme = format!("{}/Packages/Strada.Core/README.md", fx.path());
        fx.provider
            .once(uses(
                "Plan: update the system",
                vec![call(
                    "tc-conformance-write",
                    "file_write",
                    r#"{"path":"Assets/FooSystem.cs"}"#,
                )],
            ))
            .once(uses(
                "Running verification",
                vec![call(
                    "tc-conformance-verify",
                    "shell_exec",
                    r#"{"command":"dotnet build"}"#,
                )],
            ))
            .once(says("Implementation complete.\nDONE"))
            .once(uses(
                "Checking Strada.Core guidance",
                vec![read_call("tc-conformance-read", &readme)],
            ))
            .once(says(
                "Conformance confirmed. Implementation matches Strada guidance.\nDONE",
            ))
            .once(approves(
                "Conformance and completion review passed.",
                false,
                "clean",
            ));
        say(
            &orch,
            "chat-conformance",
            "Update the Strada system implementation",
        )
        .await;

        assert!(fx.provider.chat_count() >= 5);
        // The read reaches a later call as the assistant's tool call or in its message.
        let saw_read = fx.provider.chats().iter().any(|c| {
            c.messages.iter().any(|m| {
                use sb_contracts::agents::providers::provider_core_interface::ConversationMessage;
                matches!(m, ConversationMessage::Assistant(a) if a.tool_calls.iter().flatten().any(|t| {
                    sb_js::json::stringify(&t.input)
                        .is_ok_and(|s| format!("{s:?}").contains("Packages/Strada.Core/README.md"))
                }))
            })
        });
        assert!(saw_read);
        assert!(fx.provider.chats().iter().any(|c| !c.system.is_empty()));
    });
}

/// blocks completion until Strada reviews recent log errors and a clean follow-up verification
/// passes
#[test]
fn blocks_completion_until_recent_log_errors_are_reviewed() {
    run_logged(|| async {
        let fx = Fixture::new();
        let shell = MockTool::new("shell_exec");
        shell.always(Rc::new(|input, _| {
            let command = input
                .get("command")
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            Ok(result(&format!("$ {command}\nExit code: 0")))
        }));
        let tools: Vec<Rc<dyn ITool>> = vec![fx.read.clone(), fx.write.clone(), shell];
        let orch = Orchestrator::new(unconfirmed(&fx, tools)).unwrap();
        let done = response("Implementation complete.\nDONE", Vec::new());
        fx.provider
            .once(uses(
                "Plan: implement the fix",
                vec![call(
                    "tc-review-write",
                    "file_write",
                    r#"{"path":"src/runtime/reviewer.ts"}"#,
                )],
            ))
            .once(uses(
                "Running verification",
                vec![call(
                    "tc-review-verify",
                    "shell_exec",
                    r#"{"command":"npm run test:unit"}"#,
                )],
            ))
            .once(computed(move |_| {
                let mut meta = Meta::new();
                meta.insert("chatId", "chat-review");
                sb_log::get_logger()
                    .unwrap()
                    .error("Unhandled runtime error after verification", Some(meta))
                    .unwrap();
                done.clone()
            }))
            .once(says(
                r#"{"decision":"continue","summary":"Recent runtime error is still open.","findings":["Console error appeared after the worker claimed completion."],"requiredActions":["Inspect the log output, fix the issue, and rerun verification."],"reviews":{"security":"clean","code":"issues","simplify":"clean"},"logStatus":"issues"}"#,
            ))
            .once(uses(
                "Fixing the logged runtime issue",
                vec![call(
                    "tc-review-reverify",
                    "shell_exec",
                    r#"{"command":"npm run typecheck:src"}"#,
                )],
            ))
            .once(says("All fixed.\nDONE"))
            .once(approves(
                "Completion review passed after the log-driven fix and clean verification.",
                false,
                "clean",
            ));
        say(
            &orch,
            "chat-review",
            "Fix the runtime issue and don't finish until logs are clean",
        )
        .await;

        assert!(fx.provider.chat_count() >= 4);
        let gate = user_texts(&fx)
            .into_iter()
            .find(|t| t.contains("[COMPLETION REVIEW REQUIRED]"));
        if let Some(gate) = gate {
            assert!(gate.contains("Console error appeared after the worker claimed completion."));
        }
        assert!(!fx.channel.markdowns.borrow().is_empty());
    });
}

fn lists(
    id: &str,
    path: &str,
) -> sb_contracts::agents::providers::provider_core_interface::ToolCall {
    call(id, "list_directory", &format!(r#"{{"path":"{path}"}}"#))
}

/// continues autonomously when a draft asks the user what to do next without a blocker
#[test]
fn continues_autonomously_when_a_draft_asks_what_to_do_next() {
    run_logged(|| async {
        let fx = Fixture::new();
        let tools: Vec<Rc<dyn ITool>> = vec![MockTool::new("list_directory"), fx.read.clone()];
        let orch = Orchestrator::new(unconfirmed(&fx, tools)).unwrap();
        fx.provider
            .once(says(
                "Plan: inspect the level assets until the real issue is understood.",
            ))
            .once(uses(
                "Checking the level directory",
                vec![
                    lists("tc-levels-dir", "Assets/Resources/Levels"),
                    lists("tc-levels-dir-2", "Assets/Resources/Levels/Generated"),
                    lists("tc-levels-dir-3", "Assets/Resources/Levels/Legacy"),
                ],
            ))
            .once(says(
                "I checked the directory and Level_031 may still be wrong. What should I do next?",
            ))
            .once(uses(
                "Continuing autonomously with direct asset inspection",
                vec![read_call(
                    "tc-level-read",
                    "Assets/Resources/Levels/Level_031.asset",
                )],
            ))
            .once(says("Level 31 issue verified and analyzed.\nDONE"))
            .once(stage_clean())
            .once(stage_clean())
            .once(stage_clean())
            .once(approves(
                "The autonomous follow-up inspection completed the task.",
                false,
                "not_applicable",
            ));
        say(
            &orch,
            "chat-autonomy-review",
            "Inspect the level assets and keep going until you understand the real issue",
        )
        .await;

        assert!(fx.provider.chat_count() >= 5);
        assert!(markdown_holds(
            &fx,
            "chat-autonomy-review",
            "Level 31 issue verified and analyzed."
        ));
        assert!(!markdown_holds(
            &fx,
            "chat-autonomy-review",
            "What should I do next?"
        ));
    });
}

/// keeps partial-closure runtime hypotheses internal until the real issue is verified
#[test]
fn keeps_partial_closure_hypotheses_internal_until_verified() {
    run_logged(|| async {
        let fx = Fixture::new();
        let tools: Vec<Rc<dyn ITool>> = vec![fx.read.clone()];
        let orch = Orchestrator::new(unconfirmed(&fx, tools)).unwrap();
        fx.provider
            .once(says("Plan: inspect the runtime path and verify the real issue."))
            .once(uses(
                "Inspecting the runtime path first.",
                vec![read_call("tc-runtime-read-1", "Assets/Scripts/ArrowInputSystem.cs")],
            ))
            .once(says(
                "Build successful. Strada.Core compatible fixes are complete.\n\nRemaining potential issues:\n- ArrowInputSystem may still scan every arrow on input.\n- GameRenderer could still iterate all ECS entities each frame.\n- If the freeze continues, inspect Unity Profiler CPU Usage and Call Stack.\nDONE",
            ))
            .once(says(
                r#"{"decision":"approve","summary":"The compile fix is clean, but the runtime freeze still has open hypotheses.","closureStatus":"partial","openInvestigations":["ArrowInputSystem input path still needs profiler-backed verification.","GameRenderer frame cost still needs runtime confirmation."],"findings":[],"requiredActions":["Continue investigating the runtime failing path before declaring completion."],"reviews":{"security":"clean","code":"clean","simplify":"clean"},"logStatus":"clean"}"#,
            ))
            .once(uses(
                "Continuing with runtime-path inspection.",
                vec![read_call("tc-runtime-read-2", "Assets/Scripts/GameRenderer.cs")],
            ))
            .once(says(
                "Root cause verified: ArrowInputSystem performs an O(n) entity scan on every input turn and was causing the freeze.\nDONE",
            ))
            .once(stage_clean())
            .once(stage_clean())
            .once(stage_clean())
            .once(approves(
                "The real runtime issue is now verified cleanly.",
                true,
                "clean",
            ));
        say(
            &orch,
            "chat-partial-runtime-closure",
            "Analyze why the Unity editor freezes and keep going until the real issue is verified",
        )
        .await;

        assert!(
            user_texts(&fx)
                .iter()
                .any(|t| t.contains("[VISIBILITY REVIEW REQUIRED]"))
        );
        assert!(markdown_holds(
            &fx,
            "chat-partial-runtime-closure",
            "Root cause verified"
        ));
        assert!(!markdown_holds(
            &fx,
            "chat-partial-runtime-closure",
            "Remaining potential issues"
        ));
    });
}

fn clarification_result(fx: &Fixture) -> bool {
    tool_result_contents(&fx.provider.chat_call(3))
        .iter()
        .any(|c| c.contains("[CLARIFICATION REVIEW REQUIRED]"))
}

/// keeps interactive intake-style ask_user tool calls internal when Strada can still inspect
/// locally
#[test]
fn keeps_intake_style_ask_user_calls_internal() {
    run_logged(|| async {
        let fx = Fixture::new();
        let ask = MockTool::new("ask_user");
        let db = Db::spawn().unwrap();
        let storage = LearningStorage::new(db.clone(), format!("{}/learning.db", fx.path()));
        storage.initialize().unwrap();
        storage
            .upsert_runtime_artifact(&inspection_artifact())
            .unwrap();
        let tools: Vec<Rc<dyn ITool>> = vec![
            ask.clone(),
            MockTool::new("list_directory"),
            fx.read.clone(),
        ];
        let mut options = unconfirmed(&fx, tools);
        options.runtime_artifact_manager = Some(Rc::new(RuntimeArtifactManager::new(storage)));
        let orch = Orchestrator::new(options).unwrap();
        fx.provider
            .once(says("Plan: analyze the level assets until the real issue is known."))
            .once(uses(
                "Need more context before proceeding.",
                vec![call(
                    "tc-clarify-intake",
                    "ask_user",
                    r#"{"question":"Clarify the objective you want me to act on.","options":["Fix a bug","Add a feature","Create a new module","Run a project health check"],"recommended":"Run a project health check","context":"Collect the minimum inputs to proceed."}"#,
                )],
            ))
            .once(says(
                r#"{"decision":"internal_continue","reason":"Strada still has local project access and can inspect the Unity assets directly.","recommendedNextAction":"Read the relevant asset files and continue internally."}"#,
            ))
            .once(uses(
                "Continuing with direct asset inspection.",
                vec![read_call("tc-level-read", "Assets/Resources/Levels/Level_031.asset")],
            ))
            .once(says(
                "Level_031 is the problematic asset and the issue is now isolated.",
            ))
            .once(approves("The issue is isolated cleanly.", true, "not_applicable"));
        say(
            &orch,
            "chat-clarification-review",
            "Analyze the Unity level assets and keep going until you know the real issue",
        )
        .await;

        assert_eq!(ask.count(), 0);
        assert!(clarification_result(&fx), "{:?}", messages(&fx));
        assert!(markdown_holds(
            &fx,
            "chat-clarification-review",
            "Level_031 is the problematic asset"
        ));
    });
}

fn inspection_artifact() -> sb_contracts::learning::types::RuntimeArtifact {
    use sb_contracts::learning::types::{
        RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactState, RuntimeArtifactStats,
    };
    let now = sb_rt::date_now();
    RuntimeArtifact {
        id: "artifact_clarification".to_owned(),
        kind: RuntimeArtifactKind::Workflow,
        state: RuntimeArtifactState::Shadow,
        name: js("Unity asset inspection"),
        description: js(
            "Keep going with local asset inspection instead of handing the work back to the user.",
        ),
        guidance: js("Inspect the relevant Unity asset directly."),
        task_types: vec!["analysis".to_owned(), "debugging".to_owned()],
        task_patterns: ["analyze", "unity", "level", "assets", "inspect", "issue"]
            .iter()
            .map(|p| js(p))
            .collect(),
        project_world_fingerprint: None,
        required_tool_names: Vec::new(),
        required_capabilities: vec!["tool-calling".to_owned()],
        source_instinct_ids: vec!["instinct_clarification".to_owned()],
        source_trajectory_ids: Vec::new(),
        stats: RuntimeArtifactStats::default(),
        shadow_activated_at: None,
        promoted_at: None,
        rejected_at: None,
        retired_at: None,
        last_state_reason: None,
        owner_scope: None,
        owner_user_id: None,
        source_evidence_at_close: None,
        created_at: now,
        updated_at: now,
    }
}

/// keeps local technical-choice ask_user tool calls internal under hard-blockers-only escalation
#[test]
fn keeps_technical_choice_ask_user_calls_internal() {
    run_logged(|| async {
        let fx = Fixture::new();
        let ask = MockTool::new("ask_user");
        let tools: Vec<Rc<dyn ITool>> = vec![
            ask.clone(),
            MockTool::new("list_directory"),
            fx.read.clone(),
        ];
        let orch = Orchestrator::new(unconfirmed(&fx, tools)).unwrap();
        fx.provider
            .once(says("Plan: refactor the routing layer end to end."))
            .once(uses(
                "Need a technical choice before continuing.",
                vec![call(
                    "tc-clarify-technical",
                    "ask_user",
                    r#"{"question":"Which refactor path should I take for the routing layer?","options":["Keep the current service","Split the routing module"],"recommended":"Split the routing module","context":"This is the next implementation choice."}"#,
                )],
            ))
            .once(says(
                r#"{"decision":"ask_user","reason":"A product direction choice is still required.","blockingType":"product_direction","question":"Which refactor path should Strada use?","options":["Keep the current service","Split the routing module"],"recommendedOption":"Split the routing module"}"#,
            ))
            .once(uses(
                "Continuing with the split refactor internally.",
                vec![lists("tc-routing-read", "src/agent-core/routing")],
            ))
            .once(says("Routing layer analyzed and the split path is now underway."))
            .once(approves(
                "The local technical choice was handled internally.",
                true,
                "not_applicable",
            ));
        say(
            &orch,
            "chat-clarification-technical",
            "Refactor the routing layer and keep going until it's done.",
        )
        .await;

        assert_eq!(ask.count(), 0);
        assert!(clarification_result(&fx), "{:?}", messages(&fx));
        assert!(markdown_holds(
            &fx,
            "chat-clarification-technical",
            "Routing layer analyzed"
        ));
    });
}

/// keeps plain-text internal execution plans off the user surface and continues internally
#[test]
fn keeps_plain_text_execution_plans_off_the_user_surface() {
    run_logged(|| async {
        let fx = Fixture::new();
        let tools: Vec<Rc<dyn ITool>> = vec![MockTool::new("list_directory"), fx.read.clone()];
        let orch = Orchestrator::new(unconfirmed(&fx, tools)).unwrap();
        fx.provider
            .once(says(
                "Plan to fix the Unity editor crash\n\n1. Run the relevant inspection pass\n2. Read the suspicious asset\n3. Verify the real issue",
            ))
            .once(uses(
                "Continuing with direct asset inspection.",
                vec![read_call(
                    "tc-level-read-plan",
                    "Assets/Resources/Levels/Level_031.asset",
                )],
            ))
            .once(says(
                "Level_031 is the problematic asset and the issue is now isolated.",
            ))
            .once(approves("The issue is isolated cleanly.", true, "not_applicable"));
        say(
            &orch,
            "chat-plan-drift",
            "Analyze the Unity level assets and keep going until you know the real issue",
        )
        .await;

        assert!(fx.provider.chat_count() >= 3);
        assert!(!markdown_holds(
            &fx,
            "chat-plan-drift",
            "Plan to fix the Unity editor crash"
        ));
        assert!(markdown_holds(
            &fx,
            "chat-plan-drift",
            "Level_031 is the problematic asset"
        ));
    });
}

/// keeps internal tool-directed operational checklists off the user surface and continues with
/// the tools
#[test]
fn keeps_tool_directed_checklists_off_the_user_surface() {
    run_logged(|| async {
        let fx = Fixture::new();
        let memory = MockTool::new("memory_search");
        let history = MockTool::new("git_log");
        let tools: Vec<Rc<dyn ITool>> = vec![memory.clone(), history.clone(), fx.read.clone()];
        let orch = Orchestrator::new(unconfirmed(&fx, tools)).unwrap();
        fx.provider
            .once(says(
                "PLAN\nBellek taramasi yap: memory_search ile son oturumu ara.\nProje durumunu dogrula: git_log ile son commitlere bak.\nGerekirse file_read ile ilgili dosyalari teyit et.\nBelirsizlik varsa ask_user ile tek bir soru sor ve show_plan ile onaylat.",
            ))
            .once(uses(
                "Searching prior context first.",
                vec![call(
                    "tc-memory-search",
                    "memory_search",
                    r#"{"query":"100 level unity freeze arrows Tiki"}"#,
                )],
            ))
            .once(uses(
                "Checking recent repository history.",
                vec![call("tc-git-log", "git_log", r#"{"count":5}"#)],
            ))
            .once(says(
                "The previous session was about the 100-level analysis and the Unity freeze path is still the unresolved thread.",
            ))
            .once(approves(
                "The recovered context is concrete and user-facing.",
                true,
                "not_applicable",
            ));
        say(
            &orch,
            "chat-tool-directive-drift",
            "Son konusmamizi ve senden istediklerimi hatirliyor musun?",
        )
        .await;

        assert_eq!(memory.count(), 1);
        assert_eq!(history.count(), 1);
        assert!(markdown_holds(
            &fx,
            "chat-tool-directive-drift",
            "100-level analysis"
        ));
        assert!(!markdown_holds(
            &fx,
            "chat-tool-directive-drift",
            "Bellek taramasi yap"
        ));
    });
}

/// keeps show_plan internal even in interactive mode
#[test]
fn keeps_show_plan_internal_even_in_interactive_mode() {
    run_logged(|| async {
        let fx = Fixture::new();
        let tools: Vec<Rc<dyn ITool>> = vec![Rc::new(ShowPlanTool)];
        let orch = Orchestrator::new(unconfirmed(&fx, tools)).unwrap();
        fx.provider
            .once(says("Plan: handle the task with a minimal verified fix."))
            .once(uses(
                "",
                vec![call(
                    "tc-plan-interactive",
                    "show_plan",
                    r#"{"summary":"Inspect the failing workflow and land the minimal verified fix","steps":["Read the failing workflow output and inspect the related implementation files","Apply the minimal code change needed to remove the regression","Run the relevant verification command and confirm the fix holds"]}"#,
                )],
            ))
            .once(says("Proceeding."));
        say(&orch, "interactive-plan", "Handle the task").await;

        assert!(fx.channel.confirmations.borrow().is_empty());
        let block = tool_result_block(&fx.provider.chat_call(2)).unwrap();
        assert!(
            block
                .1
                .contains("Proceed without waiting for user approval")
        );
    });
}
