//! `file-build-flow.test.ts`. The four cases that run the real `dotnet build` stay behind
//! `LOCAL_DOTNET_TESTS`, as the original's do.

use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_testkit::tests::helpers::mock_channel::{
    MockChannelAdapter, MockChannelOverrides, create_mock_telegram_channel,
};
use sb_testkit::tests::helpers::mock_provider::{
    CapturedToolResult, MockAiProvider, PartialResponse,
};
use sb_tools::agents::tools::dotnet::build_tool::DotnetBuildTool;
use sb_tools::agents::tools::file_edit::FileEditTool;
use sb_tools::agents::tools::file_write::FileWriteTool;

use super::support::*;

const MODULE_DIR: &str = "Assets/Modules/GameplayModule";

fn module_path(name: &str) -> String {
    format!("{MODULE_DIR}/{name}")
}

const CSPROJ: &str = "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    <TargetFramework>netstandard2.1</TargetFramework>\n  </PropertyGroup>\n</Project>";

fn plan_turn() -> PartialResponse {
    says("Plan: 1. make the change 2. report it")
}

struct Harness {
    project: Project,
    provider: Rc<MockAiProvider>,
}

/// `createHarness(state, options)`, connected.
async fn harness(
    state: &Harness,
    auto_confirm: bool,
    read_only: bool,
) -> (Rc<MockChannelAdapter>, Rc<Orchestrator>) {
    let channel = create_mock_telegram_channel(MockChannelOverrides {
        auto_confirm: Some(auto_confirm),
        ..MockChannelOverrides::default()
    });
    let tools: Vec<Rc<dyn ITool>> = vec![
        Rc::new(FileWriteTool),
        Rc::new(FileEditTool),
        Rc::new(DotnetBuildTool::new()),
    ];
    let setup = Setup {
        tools,
        require_confirmation: true,
        read_only,
        ..Setup::default()
    };
    let orchestrator = connected(&state.provider, &channel, &state.project, setup).await;
    (channel, orchestrator)
}

fn state() -> Harness {
    Harness {
        project: Project::new(),
        provider: provider(),
    }
}

/// A file in no repository: overwriting it is what the sender is asked about.
fn existing(state: &Harness, name: &str) {
    state
        .project
        .write(&module_path(name), "public class Before { }");
}

fn result_of(state: &Harness, name: &str) -> (String, bool) {
    let result: CapturedToolResult = state.provider.get_tool_result(name).expect(name);
    (result.content.to_string_lossy(), result.is_error)
}

mod what_the_run_actually_produced {
    use super::*;

    #[test]
    fn writes_the_file_the_run_asked_for_and_reports_the_tools_own_result() {
        run(async {
            let state = state();
            let (channel, _orchestrator) = harness(&state, true, false).await;
            existing(&state, "PlayerController.cs");
            state.provider.queue_responses([
                plan_turn(),
                asks(
                    "I'll create the PlayerController script for you...",
                    call(
                        "tool-1",
                        "file_write",
                        &[
                            ("path", &module_path("PlayerController.cs")),
                            ("content", "using UnityEngine;\n\npublic class PlayerController : MonoBehaviour\n{\n    void Update()\n    {\n        // Player movement logic\n    }\n}"),
                        ],
                    ),
                ),
                says("File created."),
            ]);

            say(
                &channel,
                "chat-write",
                "Create a PlayerController script in the gameplay module",
            )
            .await;

            let (content, is_error) = result_of(&state, "file_write");
            assert!(!is_error, "{content}");
            assert!(content.contains("PlayerController.cs"), "{content}");

            let on_disk = state
                .project
                .read(&module_path("PlayerController.cs"))
                .unwrap();
            assert!(on_disk.contains("class PlayerController"));
            assert!(on_disk.contains("Player movement logic"));

            channel
                .assert_confirmation_requested(Some(&js("file")), None)
                .unwrap();
        });
    }

    #[test]
    fn a_scripted_tool_name_is_not_evidence_a_walled_write_names_the_tool_and_writes_nothing() {
        run(async {
            let state = state();
            let (channel, _orchestrator) = harness(&state, true, false).await;
            state.provider.queue_responses([
                plan_turn(),
                asks(
                    "I'll create the file...",
                    call(
                        "tool-1",
                        "file_write",
                        &[
                            ("path", "Assets/Scripts/Loose.cs"),
                            ("content", "public class Loose { }"),
                        ],
                    ),
                ),
                says("Done."),
            ]);

            say(&channel, "chat-names", "Create Loose.cs").await;

            assert!(
                state
                    .provider
                    .get_all_tool_calls()
                    .iter()
                    .any(|c| c.name == "file_write")
            );
            let (content, is_error) = result_of(&state, "file_write");
            assert!(is_error, "{content}");
            assert!(content.contains("rejected"), "{content}");
            assert!(state.project.read("Assets/Scripts/Loose.cs").is_err());
        });
    }

    #[test]
    fn edits_an_existing_file_and_reports_what_changed() {
        run(async {
            let state = state();
            let (channel, _orchestrator) = harness(&state, true, false).await;
            state.project.write(
                &module_path("GameManager.cs"),
                "public class GameManager\n{\n    void Start() { }\n}",
            );
            state.provider.queue_responses([
                plan_turn(),
                asks(
                    "I'll update the GameManager with a new method...",
                    call(
                        "tool-1",
                        "file_edit",
                        &[
                            ("path", &module_path("GameManager.cs")),
                            ("old_string", "void Start() { }"),
                            ("new_string", "void Start() { }\n\n    void Update()\n    {\n        // Game loop logic\n    }"),
                        ],
                    ),
                ),
                says("Changes made."),
            ]);

            say(&channel, "chat-edit", "Add Update method to GameManager").await;

            let (content, is_error) = result_of(&state, "file_edit");
            assert!(!is_error, "{content}");
            assert!(content.contains("GameManager.cs"), "{content}");

            let updated = state.project.read(&module_path("GameManager.cs")).unwrap();
            assert!(updated.contains("Update()"));
            assert!(updated.contains("Game loop logic"));
        });
    }
}

fn write_call(id: &str, name: &str, class: &str) -> PartialResponse {
    asks(
        "I'll create the file...",
        call(
            id,
            "file_write",
            &[
                ("path", &module_path(name)),
                ("content", &format!("public class {class} {{ }}")),
            ],
        ),
    )
}

mod dm_policy_confirmation {
    use super::*;

    #[test]
    fn should_request_confirmation_before_write_operations() {
        run(async {
            let state = state();
            let _first = harness(&state, true, false).await;
            let (manual, _orchestrator) = harness(&state, false, false).await;
            existing(&state, "Test.cs");
            state.provider.queue_responses([
                plan_turn(),
                write_call("tool-1", "Test.cs", "Test"),
                says("Done."),
            ]);

            say(&manual, "chat-confirm", "Create Test.cs").await;

            assert!(manual.request_confirmation_spy.call_count() > 0);
            let asked = manual.confirmations()[0].question.to_string_lossy();
            assert!(asked.contains("Test.cs"), "{asked}");
        });
    }

    #[test]
    fn should_cancel_operation_when_user_declines_confirmation() {
        run(async {
            let state = state();
            let _first = harness(&state, true, false).await;
            let (decline, _orchestrator) = harness(&state, false, false).await;
            existing(&state, "Cancelled.cs");
            state.provider.queue_responses([
                plan_turn(),
                write_call("tool-1", "Cancelled.cs", "Cancelled"),
                says("Operation was cancelled."),
            ]);

            say(&decline, "chat-decline", "Create Cancelled.cs").await;

            let confirmations = decline.confirmations();
            assert!(!confirmations.is_empty());
            assert_eq!(confirmations[0].response, js("No"));

            let (content, _) = result_of(&state, "file_write");
            assert!(content.to_lowercase().contains("cancelled"), "{content}");
            assert_eq!(
                state.project.read(&module_path("Cancelled.cs")).unwrap(),
                "public class Before { }"
            );
        });
    }

    #[test]
    fn should_require_confirmation_for_different_write_operations() {
        run(async {
            let state = state();
            let _first = harness(&state, true, false).await;
            let (channel, _orchestrator) = harness(&state, true, false).await;
            existing(&state, "NewFile.cs");

            let big_edit = (0..60)
                .map(|i| format!("    // line {i}"))
                .collect::<Vec<_>>()
                .join("\n");
            let path = module_path("NewFile.cs");
            let cases = [
                (
                    "file_write",
                    call(
                        "tool-1",
                        "file_write",
                        &[("path", &path), ("content", "public class NewFile { }")],
                    ),
                    "file create/overwrite",
                ),
                (
                    "file_edit",
                    call(
                        "tool-2",
                        "file_edit",
                        &[
                            ("path", &path),
                            ("old_string", "public class NewFile { }"),
                            (
                                "new_string",
                                &format!("public class NewFile\n{{\n{big_edit}\n}}"),
                            ),
                        ],
                    ),
                    "file edit",
                ),
            ];

            for (name, tool_call, description) in cases {
                channel.clear();
                channel.request_confirmation_spy.mock_clear();
                state.provider.clear();

                state.provider.queue_responses([
                    plan_turn(),
                    asks(&format!("Testing {name}..."), tool_call),
                    says("Done"),
                ]);

                say(&channel, &format!("chat-{name}"), &format!("Test {name}")).await;

                let (content, is_error) = result_of(&state, name);
                assert!(!is_error, "{content}");
                let calls = channel.request_confirmation_spy.calls();
                let last = calls.last().expect("a question");
                let question = last.question.to_string_lossy().to_lowercase();
                assert!(question.contains(description), "{question}");
            }
        });
    }
}

mod read_only_mode {
    use super::*;

    #[test]
    fn should_reject_write_operations_in_read_only_mode() {
        run(async {
            let state = state();
            let _first = harness(&state, true, false).await;
            let (channel, _orchestrator) = harness(&state, true, true).await;
            state.provider.queue_responses([
                plan_turn(),
                write_call("tool-1", "ReadOnlyTest.cs", "ReadOnlyTest"),
                says("Write operations are disabled in read-only mode."),
            ]);

            say(&channel, "chat-readonly", "Create a new file").await;

            let (content, is_error) = result_of(&state, "file_write");
            assert!(is_error, "{content}");
            assert!(content.to_lowercase().contains("read-only"), "{content}");
            assert!(state.project.read(&module_path("ReadOnlyTest.cs")).is_err());
        });
    }
}

mod build_result_handling_real_dotnet_build {
    use super::*;

    /// `describe.skipIf(!process.env["LOCAL_DOTNET_TESTS"])`.
    fn enabled() -> bool {
        std::env::var_os("LOCAL_DOTNET_TESTS").is_some_and(|v| !v.is_empty())
    }

    fn buildable(state: &Harness, files: &[(&str, &str)]) {
        std::fs::create_dir_all(state.project.join(MODULE_DIR)).unwrap();
        state.project.write("TestProject.csproj", CSPROJ);
        for (name, content) in files {
            state.project.write(&module_path(name), content);
        }
    }

    fn queue_build(state: &Harness) {
        state.provider.queue_responses([
            asks("Building...", call("tool-1", "dotnet_build", &[])),
            says("Build finished."),
        ]);
    }

    /// `/### <what> \(\d+\)/`.
    fn counted(content: &str, what: &str) -> bool {
        content
            .split(&format!("### {what} ("))
            .nth(1)
            .and_then(|rest| rest.split_once(')'))
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }

    /// One built project, and what `dotnet_build` told the model.
    async fn built(files: &[(&str, &str)], chat: &str, text: &str) -> (String, bool) {
        let state = state();
        let (channel, _orchestrator) = harness(&state, true, false).await;
        buildable(&state, files);
        queue_build(&state);
        say(&channel, chat, text).await;
        result_of(&state, "dotnet_build")
    }

    #[test]
    fn reports_the_build_that_actually_ran_a_valid_project_succeeds() {
        if !enabled() {
            return;
        }
        run(async {
            let (content, is_error) = built(
                &[("ValidClass.cs", "public class ValidClass { }")],
                "chat-build-success",
                "Build the project",
            )
            .await;
            assert!(!is_error, "{content}");
            assert!(content.contains("Exit code: 0"), "{content}");
            assert!(!content.contains("### Errors"), "{content}");
        });
    }

    #[test]
    fn and_the_same_assertion_fails_for_a_broken_project() {
        if !enabled() {
            return;
        }
        run(async {
            let (content, is_error) = built(
                &[("Broken.cs", "public class Broken { invalid syntax here }")],
                "chat-build-fail",
                "Build the broken project",
            )
            .await;
            assert!(is_error, "{content}");
            assert!(!content.contains("Exit code: 0"), "{content}");
            assert!(counted(&content, "Errors"), "{content}");
            assert!(content.contains("Broken.cs"), "{content}");
        });
    }

    #[test]
    fn a_warning_is_a_warning_not_a_failure() {
        if !enabled() {
            return;
        }
        run(async {
            let (content, is_error) = built(
                &[("Warned.cs", "public class Warned { private int unused; }")],
                "chat-build-warnings",
                "Build and check warnings",
            )
            .await;
            assert!(!is_error, "{content}");
            assert!(content.contains("Exit code: 0"), "{content}");
            assert!(counted(&content, "Warnings"), "{content}");
            assert!(!content.contains("### Errors"), "{content}");
        });
    }

    #[test]
    fn writes_three_files_and_builds_once_every_file_landed_and_the_build_passed() {
        if !enabled() {
            return;
        }
        run(async {
            let state = state();
            let (channel, _orchestrator) = harness(&state, true, false).await;
            buildable(&state, &[]);
            let write = |id: &str, class: &str| {
                asks(
                    &format!("Creating {class}..."),
                    call(
                        id,
                        "file_write",
                        &[
                            ("path", &module_path(&format!("{class}.cs"))),
                            ("content", &format!("public class {class} {{ }}")),
                        ],
                    ),
                )
            };
            state.provider.queue_responses([
                plan_turn(),
                write("tool-1", "Player"),
                write("tool-2", "Enemy"),
                write("tool-3", "GameManager"),
                // The reflection turn: its calls are not executed.
                says("The three classes are written; next I will build."),
                asks("Building...", call("tool-4", "dotnet_build", &[])),
                says("All done."),
            ]);

            say(
                &channel,
                "chat-multi",
                "Create Player, Enemy and GameManager, then build",
            )
            .await;

            let results = state.provider.get_tool_results();
            let writes: Vec<_> = results.iter().filter(|r| r.name == "file_write").collect();
            assert_eq!(writes.len(), 3);
            assert!(writes.iter().all(|w| !w.is_error));
            for name in ["Player.cs", "Enemy.cs", "GameManager.cs"] {
                let on_disk = state.project.read(&module_path(name)).unwrap();
                assert!(on_disk.contains("class"));
            }

            let builds: Vec<_> = results
                .iter()
                .filter(|r| r.name == "dotnet_build")
                .collect();
            assert_eq!(builds.len(), 1);
            assert!(!builds[0].is_error);
            assert!(builds[0].content.to_string_lossy().contains("Exit code: 0"));
        });
    }
}
