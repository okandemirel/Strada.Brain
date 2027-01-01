//! `error-recovery.test.ts`. The original replaces the process spawn under the real
//! `dotnet_build` with one that answers with MSBuild's CS0246 line; here the tool runs on a
//! stand-in for the machine that does the same.

use std::cell::Cell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, UserContent,
};
use sb_js::json::Value;
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_testkit::tests::helpers::mock_channel::{
    MockChannelAdapter, MockChannelOverrides, create_mock_telegram_channel,
};
use sb_testkit::tests::helpers::mock_provider::{MockAiProvider, MockResponse};
use sb_tools::agents::tools::dotnet::build_tool::DotnetBuildTool;
use sb_tools::agents::tools::file_edit::FileEditTool;
use sb_tools::agents::tools::file_write::FileWriteTool;

use super::support::*;

const BUILD_OUTPUT: &str = "Assets/Scripts/BrokenScript.cs(4,13): error CS0246: The type or namespace name 'GameObject' could not be found [/tmp/x.csproj]\n";

struct Exited;

impl Child for Exited {
    fn pid(&self) -> Option<i32> {
        Some(4242)
    }
    fn kill(&self, _signal: &str) -> bool {
        false
    }
}

/// `runProcess` answering `{ stdout, exitCode: 1 }`.
struct FailingBuild;

impl Host for FailingBuild {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        "/w10/node".to_owned()
    }
    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }
    fn now(&self) -> f64 {
        0.0
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        assert_eq!(spec.file, "dotnet");
        drop(sb_rt::start(async move {
            sb_rt::set_immediate().await;
            listener(ChildEvent::Stdout(BUILD_OUTPUT.as_bytes().to_vec()));
            listener(ChildEvent::StdoutEnd);
            listener(ChildEvent::StderrEnd);
            let status = ExitStatus {
                code: Some(1),
                signal: None,
            };
            listener(ChildEvent::Exit(status.clone()));
            listener(ChildEvent::Close(status));
        }));
        Ok(Rc::new(Exited))
    }
}

struct Flow {
    project: Project,
    channel: Rc<MockChannelAdapter>,
    provider: Rc<MockAiProvider>,
    _orchestrator: Rc<Orchestrator>,
}

async fn before_each() -> Flow {
    let project = Project::new();
    let channel = create_mock_telegram_channel(MockChannelOverrides {
        auto_confirm: Some(true),
        ..MockChannelOverrides::default()
    });
    let provider = provider();
    let setup = Setup {
        tools: vec![
            Rc::new(FileWriteTool),
            Rc::new(FileEditTool),
            Rc::new(DotnetBuildTool::with_host(Rc::new(FailingBuild))),
        ],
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

fn build(id: &str) -> sb_contracts::agents::providers::provider_core_interface::ToolCall {
    call(id, "dotnet_build", &[])
}

fn edit(
    id: &str,
    path: &str,
    old: &str,
    new: &str,
) -> sb_contracts::agents::providers::provider_core_interface::ToolCall {
    call(
        id,
        "file_edit",
        &[("path", path), ("old_string", old), ("new_string", new)],
    )
}

fn count(provider: &MockAiProvider, name: &str) -> usize {
    provider
        .get_all_tool_calls()
        .iter()
        .filter(|c| c.name == name)
        .count()
}

/// The build that ran is the stand-in's: its CS0246 line reached the model.
fn assert_build_reported(provider: &MockAiProvider) {
    let result = provider.get_tool_result("dotnet_build").unwrap();
    let text = result.content.to_string_lossy();
    assert!(text.contains("CS0246"), "{text}");
}

mod cs0246_type_or_namespace_not_found {
    use super::*;

    #[test]
    fn should_recover_from_missing_using_directive_cs0246() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/BrokenScript.cs",
                "public class BrokenScript\n{\n    // Missing: using UnityEngine;\n    private GameObject player; // CS0246: GameObject not found\n}",
            );
            let path = "Assets/Scripts/BrokenScript.cs";
            f.provider.queue_responses([
                asks("Let me build the project...", build("tool-1")),
                asks(
                    "I see the error. The GameObject type requires UnityEngine namespace. Let me fix it...",
                    edit(
                        "tool-2",
                        path,
                        "public class BrokenScript",
                        "using UnityEngine;\n\npublic class BrokenScript",
                    ),
                ),
                asks("Fixed! Now let me rebuild...", build("tool-3")),
                says("✅ Build successful! I've added the missing `using UnityEngine;` directive to fix the CS0246 error."),
            ]);

            say(&f.channel, "chat-cs0246", "Build the project").await;

            assert_eq!(count(&f.provider, "dotnet_build"), 2);
            f.provider.assert_tool_called("file_edit").unwrap();
            assert!(count(&f.provider, "dotnet_build") > 0);
            assert!(count(&f.provider, "file_edit") > 0);
            assert_build_reported(&f.provider);
        });
    }

    #[test]
    fn should_recover_from_typo_in_type_name() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/TypoScript.cs",
                "using UnityEngine;\n\npublic class TypoScript : MonoBehaviour\n{\n    private Transform playerTranform; // Typo: Tranform instead of Transform\n}",
            );
            f.provider.simulate_error_recovery_flow(
                build("tool-1"),
                edit(
                    "tool-2",
                    "Assets/Scripts/TypoScript.cs",
                    "playerTranform",
                    "playerTransform",
                ),
                "✅ Fixed the typo and build succeeded!",
            );

            say(&f.channel, "chat-typo", "Build and fix any issues").await;

            f.provider.assert_tool_called("file_edit").unwrap();
        });
    }
}

mod cs0103_undefined_symbol {
    use super::*;

    #[test]
    fn should_recover_from_undefined_variable() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/UndefinedVar.cs",
                "using UnityEngine;\n\npublic class UndefinedVar : MonoBehaviour\n{\n    void Update()\n    {\n        player.Move(); // CS0103: player is not defined\n    }\n}",
            );
            f.provider.queue_responses([
                asks("Building...", build("tool-1")),
                asks(
                    "Found CS0103 error. The 'player' variable is not defined. Adding declaration...",
                    edit(
                        "tool-2",
                        "Assets/Scripts/UndefinedVar.cs",
                        "void Update()\n    {\n        player.Move();",
                        "public GameObject player;\n    \n    void Update()\n    {\n        player.Move();",
                    ),
                ),
                asks("Rebuilding...", build("tool-3")),
                says("✅ Fixed! Added the missing `player` declaration."),
            ]);

            say(&f.channel, "chat-cs0103", "Fix the code").await;

            assert!(count(&f.provider, "file_edit") > 0);
        });
    }
}

mod cs1061_missing_member {
    use super::*;

    #[test]
    fn should_handle_method_not_found_on_type() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/MissingMember.cs",
                "using UnityEngine;\n\npublic class MissingMember : MonoBehaviour\n{\n    void Start()\n    {\n        gameObject.SetActivee(true); // Typo: SetActivee instead of SetActive\n    }\n}",
            );
            f.provider.simulate_error_recovery_flow(
                build("tool-1"),
                edit(
                    "tool-2",
                    "Assets/Scripts/MissingMember.cs",
                    "SetActivee",
                    "SetActive",
                ),
                "✅ Fixed the method name typo!",
            );

            say(&f.channel, "chat-cs1061", "Build the project").await;

            f.provider.assert_tool_called("file_edit").unwrap();
        });
    }
}

mod multi_error_recovery {
    use super::*;

    #[test]
    fn should_recover_from_multiple_compilation_errors_in_sequence() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/MultiError.cs",
                "public class MultiError\n{\n    // Missing using UnityEngine\n    private GameObject obj;\n    \n    // Typo in method name\n    void Start()\n    {\n        obj.SetActivee(true);\n    }\n    \n    // Undefined variable\n    void Update()\n    {\n        speed = 5f;\n    }\n}",
            );
            let path = "Assets/Scripts/MultiError.cs";
            f.provider.queue_responses([
                asks("Building project...", build("tool-1")),
                asks(
                    "Multiple errors detected. Let me fix them one by one. First, adding the missing using directive...",
                    edit(
                        "tool-2",
                        path,
                        "public class MultiError",
                        "using UnityEngine;\n\npublic class MultiError",
                    ),
                ),
                asks(
                    "Fixed using directive. Now fixing the typo...",
                    edit("tool-3", path, "SetActivee", "SetActive"),
                ),
                asks(
                    "Fixed typo. Now adding the missing variable declaration...",
                    edit(
                        "tool-4",
                        path,
                        "void Update()\n    {\n        speed = 5f;",
                        "public float speed;\n    \n    void Update()\n    {\n        speed = 5f;",
                    ),
                ),
                asks("All fixes applied. Rebuilding...", build("tool-5")),
                says("✅ All errors fixed and build successful! Fixed: 1) Missing using directive, 2) Method name typo, 3) Missing variable declaration."),
            ]);

            say(&f.channel, "chat-multi-error", "Fix all build errors").await;

            assert_eq!(count(&f.provider, "file_edit"), 3);
            assert_eq!(count(&f.provider, "dotnet_build"), 2);
        });
    }
}

mod error_analysis_integration {
    use super::*;

    #[test]
    fn should_analyze_build_errors_and_provide_recovery_hints() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/ErrorAnalysis.cs",
                "public class ErrorAnalysis\n{\n    private NonExistentType data; // CS0246\n}",
            );
            f.provider.queue_responses([
                asks("Building to check for errors...", build("tool-1")),
                says("Analysis complete. The error CS0246 indicates 'NonExistentType' is not found. I need to either: 1) Add the correct using directive, 2) Fix the type name, or 3) Create the missing type. Let me check the project..."),
            ]);

            say(&f.channel, "chat-analysis", "Analyze build errors").await;

            assert!(!f.provider.interactions().is_empty());
        });
    }

    #[test]
    fn should_track_error_patterns_across_multiple_build_attempts() {
        run(async {
            let f = before_each().await;
            let attempts = Rc::new(Cell::new(0_usize));
            let seen = attempts.clone();
            f.provider
                .register_response_handler("error-tracking", move |_| {
                    let attempt = seen.get();
                    seen.set(attempt + 1);
                    let scripted = if attempt < 2 {
                        asks(
                            &format!("Build attempt {}...", attempt + 1),
                            build(&format!("build-{attempt}")),
                        )
                    } else {
                        says("Build successful after fixes!")
                    };
                    Ok(Some(scripted.over(MockResponse {
                        text: js(""),
                        tool_calls: Vec::new(),
                        stop_reason: Stop::EndTurn,
                        usage: Default::default(),
                    })))
                });

            say(&f.channel, "chat-tracking-1", "Build").await;
            say(&f.channel, "chat-tracking-2", "Fix and build again").await;
            say(&f.channel, "chat-tracking-3", "Build once more").await;

            assert!(count(&f.provider, "dotnet_build") >= 2);
        });
    }
}

mod recovery_strategy_patterns {
    use super::*;

    #[test]
    fn should_suggest_adding_using_directive_for_missing_type() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/MissingNamespace.cs",
                "public class MissingNamespace\n{\n    private List<string> items; // Missing: using System.Collections.Generic;\n}",
            );
            f.provider.simulate_error_recovery_flow(
                build("tool-1"),
                edit(
                    "tool-2",
                    "Assets/Scripts/MissingNamespace.cs",
                    "public class MissingNamespace",
                    "using System.Collections.Generic;\n\npublic class MissingNamespace",
                ),
                "✅ Added missing using directive for System.Collections.Generic!",
            );

            say(&f.channel, "chat-using", "Build the project").await;

            let calls = f.provider.get_all_tool_calls();
            let edit = calls.iter().find(|c| c.name == "file_edit").unwrap();
            assert!(input_of(edit, "new_string").contains("using System.Collections.Generic"));
        });
    }

    #[test]
    fn should_suggest_fixing_null_safety_issues() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/NullSafety.cs",
                "using UnityEngine;\n\npublic class NullSafety : MonoBehaviour\n{\n    private Transform target;\n    \n    void Update()\n    {\n        target.position = Vector3.zero; // CS8602: target might be null\n    }\n}",
            );
            f.provider.simulate_error_recovery_flow(
                build("tool-1"),
                edit(
                    "tool-2",
                    "Assets/Scripts/NullSafety.cs",
                    "target.position = Vector3.zero;",
                    "target?.position = Vector3.zero;",
                ),
                "✅ Fixed null safety issue with null-conditional operator!",
            );

            say(&f.channel, "chat-null", "Fix null warnings").await;

            f.provider.assert_tool_called("file_edit").unwrap();
        });
    }
}

mod error_recovery_with_tool_results {
    use super::*;

    #[test]
    fn should_pass_error_details_back_to_llm_for_analysis() {
        run(async {
            let f = before_each().await;
            f.project.write(
                "Assets/Scripts/ErrorDetail.cs",
                "public class ErrorDetail\n{\n    private InvalidType data;\n}",
            );
            f.provider.queue_responses([
                says("Plan: build, analyze the error, fix it, rebuild."),
                asks("Building...", build("tool-1")),
                says("CONTINUE — the build failed, let me fix the reported error."),
                asks(
                    "I can see the build output shows CS0246 error for 'InvalidType'. Let me fix this by using the correct type...",
                    edit("tool-2", "Assets/Scripts/ErrorDetail.cs", "InvalidType", "string"),
                ),
                asks("Fixed the type. Building again...", build("tool-3")),
                says("CONTINUE — report the build results to the user."),
                says("✅ Build successful! Changed InvalidType to string."),
            ]);

            say(&f.channel, "chat-detail", "Build and fix errors").await;

            let first = Value::from("tool-1");
            let found = f.provider.interactions().iter().any(|i| {
                i.messages.iter().any(|m| {
                    matches!(m, ConversationMessage::User(user) if matches!(&user.content,
                        UserContent::Blocks(blocks) if blocks.iter().any(|block| matches!(block,
                            MessageContent::ToolResult { tool_use_id, .. } if *tool_use_id == first))))
                })
            });
            assert!(found);
        });
    }
}

mod edge_cases {
    use super::*;

    #[test]
    fn should_handle_build_timeout_gracefully() {
        run(async {
            let f = before_each().await;
            f.provider.queue_responses([
                says("Plan: build the project and report the outcome."),
                asks("Starting build (this may take a while)...", build("tool-1")),
                says("CONTINUE — the build had issues, let me report the results."),
                says("The build timed out. This might be due to a large project or complex dependencies. Try building in smaller chunks or check for circular dependencies."),
            ]);

            say(&f.channel, "chat-timeout", "Build the large project").await;

            assert!(
                has_markdown(&f.channel, "timed out")
                    || f.channel.has_message_containing(&js("timed out"), None)
            );
        });
    }

    #[test]
    fn should_handle_unrecoverable_errors() {
        run(async {
            let f = before_each().await;
            f.provider.queue_responses([
                says("Plan: attempt the build and assess recoverability."),
                asks("Attempting to build...", build("tool-1")),
                says("CONTINUE — the build failed, let me analyze the situation."),
                says("This error requires manual intervention. The project file is corrupted and needs to be restored from version control or recreated."),
            ]);

            say(
                &f.channel,
                "chat-unrecoverable",
                "Fix the corrupted project",
            )
            .await;

            assert!(has_markdown(&f.channel, "manual") || has_markdown(&f.channel, "requires"));
        });
    }
}
