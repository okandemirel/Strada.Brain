//! Cases of the original's write-gate tests of `orchestrator.ts`. Each test's name is the case's
//! title, and each file of the original is a module.
//!
//! The mock tools of the original that set `metadata: { readOnly }` say nothing the class reads
//! (it reads `isReadOnly`), so here they declare nothing either. `dmPolicyConfig.defaultLevel`
//! has no counterpart: the class reads only whether autonomous mode is on.

#![allow(clippy::unwrap_used)]

mod ag2_gates_support;
mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use ag2_gates_support::*;
use sb_agent::agents::orchestrator::{OrchestratorOptions, WorkerToolMetadata};
use sb_contracts::agents::tools::tool_core_interface::{IToolBase, ToolContext};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_replay::TempDir;

/// The private review, as the original's `review` reaches it: `(approved, reason)`.
async fn review(host: &Host, tool: &str, input: Value) -> (bool, String) {
    review_with(host, tool, input, interactive()).await
}

async fn review_with(
    host: &Host,
    tool: &str,
    input: Value,
    options: sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions,
) -> (bool, String) {
    let (approved, reason) = Rc::clone(&host.orch)
        .review_write_for_tests("chat1", tool, input, options)
        .await
        .unwrap();
    (approved, reason.unwrap_or_default())
}

// ── orchestrator-batch-gate.test.ts ─────────────────────────────────────────────────────────

mod batch_gate {
    use super::*;

    fn orch() -> Host {
        host(&[
            &Mock::answering("file_read", "ok"),
            &Mock::answering("file_write", "ok"),
            &Mock::answering("file_delete", "ok"),
            &Mock::answering("batch_execute", "ok"),
        ])
    }

    #[test]
    fn approves_a_batch_whose_writes_would_each_be_approved_directly() {
        run(async {
            let host = orch();
            let input = batch(&[
                (
                    "file_write",
                    fields(&[("path", "Assets/Modules/AModule/A.cs"), ("content", "// a")]),
                ),
                ("file_read", path_input("Assets/B.cs")),
            ]);
            let (approved, reason) = review(&host, "batch_execute", input).await;
            assert!(approved, "{reason}");
        });
    }

    #[test]
    fn refuses_a_batch_containing_a_write_the_direct_path_would_refuse() {
        run(async {
            let host = orch();
            let no_path = fields(&[("content", "// no path")]);
            let (direct, _) = review(&host, "file_write", no_path.clone()).await;
            assert!(!direct, "the direct rule changed; this test is now vacuous");
            let (approved, reason) =
                review(&host, "batch_execute", batch(&[("file_write", no_path)])).await;
            assert!(!approved);
            assert!(reason.contains("file_write"), "{reason}");
        });
    }

    #[test]
    fn refuses_the_whole_batch_not_just_the_bad_operation() {
        run(async {
            let host = orch();
            let input = batch(&[
                (
                    "file_write",
                    fields(&[
                        ("path", "Assets/Modules/GoodModule/Good.cs"),
                        ("content", "// fine"),
                    ]),
                ),
                ("file_delete", json("{}")),
            ]);
            let (approved, reason) = review(&host, "batch_execute", input).await;
            assert!(!approved);
            assert!(reason.contains("file_delete"), "{reason}");
        });
    }

    #[test]
    fn lets_reads_through_without_treating_them_as_writes() {
        run(async {
            let host = orch();
            let input = batch(&[
                ("file_read", json("{}")),
                ("file_read", path_input("Assets/B.cs")),
            ]);
            let (approved, reason) = review(&host, "batch_execute", input).await;
            assert!(approved, "{reason}");
        });
    }

    #[test]
    fn refuses_a_batch_it_cannot_read_rather_than_finding_no_writes_in_it() {
        run(async {
            let host = orch();
            for input in [
                "{}",
                r#"{"operations":"file_write"}"#,
                r#"{"operations":[]}"#,
                r#"{"operations":[{"tool":"file_write"}]}"#,
            ] {
                let (approved, _) = review(&host, "batch_execute", json(input)).await;
                assert!(!approved, "approved unreadable batch: {input}");
            }
        });
    }

    #[test]
    fn refuses_a_batch_nested_inside_a_batch() {
        run(async {
            let host = orch();
            let inner = batch(&[("file_write", fields(&[("path", "A.cs"), ("content", "x")]))]);
            let (approved, _) =
                review(&host, "batch_execute", batch(&[("batch_execute", inner)])).await;
            assert!(!approved);
        });
    }
}

// ── orchestrator-framework-paths-gate.test.ts ───────────────────────────────────────────────

mod framework_paths_gate {
    use super::*;

    fn make(framework_paths_only: Option<bool>, project_path: &str) -> Host {
        let tools = [
            Mock::answering("file_write", "ok"),
            Mock::answering("file_edit", "ok"),
            Mock::answering("file_delete", "ok"),
            Mock::answering("file_rename", "ok"),
        ];
        host_with(
            held(&tools.iter().collect::<Vec<_>>()),
            project_path,
            |o: &mut OrchestratorOptions| {
                o.require_confirmation = true;
                o.conformance_framework_paths_only = framework_paths_only;
            },
        )
    }

    fn walled() -> Host {
        make(Some(true), "/tmp/test-project")
    }

    fn write_of(path: &str, content: &str) -> Value {
        fields(&[("path", path), ("content", content)])
    }

    fn rename_of(old: &str, new: &str) -> Value {
        fields(&[("old_path", old), ("new_path", new)])
    }

    fn edit_of(path: &str) -> Value {
        fields(&[("path", path), ("old_string", "a"), ("new_string", "b")])
    }

    fn leased(
        path: &str,
    ) -> sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions {
        let mut options = interactive();
        options.workspace_lease = Some(Rc::new(Lease(path.to_owned())));
        options
    }

    fn lease_of(checkout: &str) -> TempDir {
        let lease = TempDir::new().unwrap();
        let mut owner = sb_js::json::Object::new();
        owner.insert("projectRoot", Value::from(checkout));
        std::fs::write(
            format!("{}/.strada-lease-owner.json", lease.path()),
            sb_js::json::stringify(&Value::Object(owner)).unwrap(),
        )
        .unwrap();
        lease
    }

    #[test]
    fn blocks_loose_compilable_game_code_under_assets() {
        run(async {
            let (approved, reason) = review(
                &walled(),
                "file_write",
                write_of("Assets/Scripts/RandomManager.cs", "class X {}"),
            )
            .await;
            assert!(!approved);
            assert!(reason.contains("Assets/Modules/"), "{reason}");
        });
    }

    #[test]
    fn allows_the_strada_module_layout_editor_tooling_tests_and_plugins() {
        run(async {
            let host = walled();
            for path in [
                "Assets/Modules/KilnModule/Scripts/KilnSystem.cs",
                "Assets/Editor/KilnMenuItems.cs",
                "Assets/Tests/PlayMode/KilnTests.cs",
                "Assets/Plugins/ThirdParty/Lib.cs",
            ] {
                let (approved, _) = review(&host, "file_write", write_of(path, "class X {}")).await;
                assert!(approved, "{path}");
            }
        });
    }

    #[test]
    fn does_not_touch_non_code_assets_or_non_assets_paths() {
        run(async {
            let host = walled();
            for path in [
                "Assets/Settings/GlazePaletteConfig.asset",
                "Assets/Art/Generated/jug.png",
                "docs/notes.md",
                "src/whatever.cs",
            ] {
                let (approved, _) = review(&host, "file_write", write_of(path, "x")).await;
                assert!(approved, "{path}");
            }
        });
    }

    #[test]
    fn refuses_a_rename_that_lands_compilable_code_outside_the_module_layout() {
        run(async {
            let (approved, reason) = review(
                &walled(),
                "file_rename",
                rename_of(
                    "Assets/Modules/TmpModule/RandomManager.cs",
                    "Assets/Scripts/RandomManager.cs",
                ),
            )
            .await;
            assert!(!approved);
            assert!(reason.contains("Assets/Modules/"), "{reason}");
        });
    }

    #[test]
    fn refuses_the_same_rename_inside_a_batch() {
        run(async {
            let input = batch(&[
                (
                    "file_write",
                    write_of("Assets/Modules/TmpModule/A.cs", "class A {}"),
                ),
                (
                    "file_rename",
                    rename_of("Assets/Modules/TmpModule/A.cs", "Assets/Scripts/A.cs"),
                ),
            ]);
            let (approved, reason) = review(&walled(), "batch_execute", input).await;
            assert!(!approved);
            assert!(
                reason.contains("batched file_rename was refused"),
                "{reason}"
            );
        });
    }

    #[test]
    fn allows_a_rename_that_stays_within_the_module_layout_or_moves_non_code() {
        run(async {
            let host = walled();
            for (old, new) in [
                (
                    "Assets/Scripts/Legacy.cs",
                    "Assets/Modules/LegacyModule/Legacy.cs",
                ),
                ("Assets/Art/a.png", "Assets/Art/Generated/a.png"),
                ("Assets/Scripts/Old.cs", "Assets/Editor/Old.cs"),
            ] {
                let (approved, _) = review(&host, "file_rename", rename_of(old, new)).await;
                assert!(approved, "{old} -> {new}");
            }
        });
    }

    #[test]
    fn deletes_are_exempt_cleanup_of_legacy_loose_scripts_stays_possible() {
        run(async {
            let (approved, _) = review(
                &walled(),
                "file_delete",
                path_input("Assets/Scripts/Legacy.cs"),
            )
            .await;
            assert!(approved);
        });
    }

    #[test]
    fn explicit_opt_out_restores_the_old_permissive_behavior() {
        run(async {
            let permissive = make(Some(false), "/tmp/test-project");
            let (approved, _) = review(
                &permissive,
                "file_write",
                write_of("Assets/Scripts/RandomManager.cs", "class X {}"),
            )
            .await;
            assert!(approved);
        });
    }

    fn module_copy(root: &str) {
        let scripts = format!("{root}/Assets/Modules/GlazeModule/Scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(format!("{scripts}/GlazeRecipe.cs"), "module copy").unwrap();
    }

    const TWIN: &str = "loose duplicate of Assets/Modules/GlazeModule/Scripts/GlazeRecipe.cs";

    #[test]
    fn points_at_assets_modules_same_cs_and_at_file_delete_for_the_loose_copy() {
        run(async {
            let root = TempDir::new().unwrap();
            module_copy(&root.path());
            let host = make(Some(true), &root.path());
            let (approved, reason) =
                review(&host, "file_edit", edit_of("Assets/Scripts/GlazeRecipe.cs")).await;
            assert!(!approved);
            assert!(reason.contains(TWIN), "{reason}");
            assert!(reason.contains("file_delete"), "{reason}");
        });
    }

    #[test]
    fn names_a_twin_that_exists_only_in_the_runs_lease() {
        run(async {
            let checkout = TempDir::new().unwrap();
            let lease = lease_of(&checkout.path());
            module_copy(&lease.path());
            let host = make(Some(true), &checkout.path());
            let (approved, reason) = review_with(
                &host,
                "file_edit",
                edit_of("Assets/Scripts/GlazeRecipe.cs"),
                leased(&lease.path()),
            )
            .await;
            assert!(!approved);
            assert!(reason.contains(TWIN), "{reason}");
        });
    }

    #[test]
    fn refuses_absolute_dot_segment_and_backslash_spellings_of_a_loose_script() {
        run(async {
            let host = walled();
            for path in [
                "/tmp/test-project/Assets/Scripts/Foo.cs",
                "Assets/Modules/../Scripts/Foo.cs",
                "Assets\\Modules\\..\\Scripts\\Foo.cs",
                "./Assets/./Scripts/Foo.cs",
                "Assets/Editor/../../Assets/Scripts/Foo.cs",
            ] {
                let (approved, reason) =
                    review(&host, "file_write", write_of(path, "class X {}")).await;
                assert!(!approved, "{path}");
                assert!(reason.contains("Assets/Modules/"), "{path}: {reason}");
            }
        });
    }

    #[test]
    fn judges_a_rename_destination_and_a_batched_write_by_the_same_resolved_path() {
        run(async {
            let host = walled();
            let (renamed, _) = review(
                &host,
                "file_rename",
                rename_of(
                    "Assets/Modules/TmpModule/A.cs",
                    "/tmp/test-project/Assets/Scripts/A.cs",
                ),
            )
            .await;
            assert!(!renamed);
            let input = batch(&[(
                "file_write",
                write_of("/tmp/test-project/Assets/Scripts/B.cs", "class B {}"),
            )]);
            let (approved, reason) = review(&host, "batch_execute", input).await;
            assert!(!approved);
            assert!(
                reason.contains("batched file_write was refused"),
                "{reason}"
            );
        });
    }

    #[test]
    fn still_allows_the_module_layout_and_paths_outside_assets_when_spelled_absolutely() {
        run(async {
            let host = walled();
            for path in [
                "/tmp/test-project/Assets/Modules/KilnModule/Scripts/Kiln.cs",
                "/tmp/test-project/Assets/Scripts/../Modules/KilnModule/Kiln.cs",
                "/tmp/test-project/src/whatever.cs",
            ] {
                let (approved, _) = review(&host, "file_write", write_of(path, "class X {}")).await;
                assert!(approved, "{path}");
            }
        });
    }

    #[test]
    fn resolves_against_the_runs_lease_where_the_real_checkouts_path_is_redirected() {
        run(async {
            let checkout = TempDir::new().unwrap();
            let lease = lease_of(&checkout.path());
            let host = make(Some(true), &checkout.path());
            for path in [
                format!("{}/Assets/Scripts/Foo.cs", lease.path()),
                format!("{}/Assets/Scripts/Foo.cs", checkout.path()),
            ] {
                let (approved, _) = review_with(
                    &host,
                    "file_write",
                    write_of(&path, "class X {}"),
                    leased(&lease.path()),
                )
                .await;
                assert!(!approved, "{path}");
            }
            let (approved, _) = review_with(
                &host,
                "file_write",
                write_of(&format!("{}/Assets/Modules/M/Foo.cs", lease.path()), "x"),
                leased(&lease.path()),
            )
            .await;
            assert!(approved);
        });
    }

    #[cfg(unix)]
    #[test]
    fn matches_the_root_through_a_symlink_in_either_direction_var_vs_private_var() {
        run(async {
            let base = TempDir::new().unwrap();
            let real = format!("{}/real", base.path());
            let link = format!("{}/link", base.path());
            std::fs::create_dir_all(format!("{real}/Assets")).unwrap();
            std::os::unix::fs::symlink(&real, &link).unwrap();
            for (root, other) in [(&link, &real), (&real, &link)] {
                let host = make(Some(true), root);
                let path = format!("{other}/Assets/Scripts/Foo.cs");
                let (approved, _) =
                    review(&host, "file_write", write_of(&path, "class X {}")).await;
                assert!(!approved, "{path} against root {root}");
            }
        });
    }
}

// ── orchestrator-interactive-write-gate.test.ts ─────────────────────────────────────────────

mod interactive_write_gate {
    use super::*;

    /// A.cs is committed; Old.cs is in no commit, so nothing keeps a copy of it.
    fn project() -> TempDir {
        let root = TempDir::new().unwrap();
        let git = |args: &[&str]| {
            let mut command = std::process::Command::new("git");
            for (name, _) in std::env::vars_os() {
                if name.to_string_lossy().starts_with("GIT_") {
                    command.env_remove(name);
                }
            }
            let done = command
                .args([
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "user.name=t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(root.path())
                .output()
                .unwrap();
            assert!(done.status.success(), "git {args:?}");
        };
        let module = format!("{}/Assets/Modules/AModule", root.path());
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(format!("{module}/A.cs"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "Assets"]);
        git(&["commit", "-qm", "seed"]);
        std::fs::write(format!("{module}/Old.cs"), "old\n").unwrap();
        root
    }

    struct Case {
        host: Host,
        file_edit: Rc<Mock>,
        file_write: Rc<Mock>,
        batch: Rc<Mock>,
        project: TempDir,
    }

    fn gated(tools: Vec<Rc<dyn ITool>>, project: &TempDir) -> Host {
        host_with(tools, &project.path(), |o: &mut OrchestratorOptions| {
            o.require_confirmation = true;
            o.conformance_framework_paths_only = Some(true);
        })
    }

    fn case() -> Case {
        let project = project();
        let file_edit = Mock::answering("file_edit", "ran");
        let file_write = Mock::answering("file_write", "ran");
        let batch = Mock::answering("batch_execute", "ran");
        let delete = Mock::answering("file_delete", "ran");
        let host = gated(held(&[&file_edit, &file_write, &delete, &batch]), &project);
        Case {
            host,
            file_edit,
            file_write,
            batch,
            project,
        }
    }

    async fn call_interactive(host: &Host, name: &str, input: Value) -> (String, bool) {
        let result = one(&host.orch, "chat1", name, input, interactive()).await;
        (content(&result), is_error(&result))
    }

    fn edit_of(path: &str, old: &str, new: &str) -> Value {
        fields(&[("path", path), ("old_string", old), ("new_string", new)])
    }

    #[test]
    fn refuses_a_loose_assets_scripts_cs_file_edit_instead_of_running_it_unprompted() {
        run(async {
            let case = case();
            let (content, error) = call_interactive(
                &case.host,
                "file_edit",
                fields(&[
                    ("path", "Assets/Scripts/PlayerController.cs"),
                    ("old_text", "a"),
                    ("new_text", "b"),
                ]),
            )
            .await;
            assert_eq!(
                case.file_edit.calls(),
                0,
                "loose game code was edited in interactive mode"
            );
            assert!(error);
            assert!(content.contains("Assets/Modules/"), "{content}");
        });
    }

    #[test]
    fn refuses_a_loose_file_write_with_the_walls_reason_before_any_confirmation_prompt() {
        run(async {
            let case = case();
            let (content, _) = call_interactive(
                &case.host,
                "file_write",
                fields(&[
                    ("path", "Assets/Scripts/PlayerController.cs"),
                    ("content", "class X {}"),
                ]),
            )
            .await;
            assert_eq!(case.file_write.calls(), 0);
            assert_eq!(
                case.host.confirmer.times(),
                0,
                "a generic prompt replaced the wall"
            );
            assert!(content.contains("Assets/Modules/"), "{content}");
        });
    }

    #[test]
    fn reviews_the_operations_inside_a_batch_execute() {
        run(async {
            let case = case();
            let input = batch(&[
                (
                    "file_write",
                    fields(&[
                        ("path", "Assets/Modules/AModule/A.cs"),
                        ("content", "// ok"),
                    ]),
                ),
                (
                    "file_write",
                    fields(&[
                        ("path", "Assets/Scripts/Loose.cs"),
                        ("content", "class L {}"),
                    ]),
                ),
            ]);
            let (content, error) = call_interactive(&case.host, "batch_execute", input).await;
            assert_eq!(
                case.batch.calls(),
                0,
                "a batch carrying loose game code ran"
            );
            assert!(error);
            assert!(
                content.contains("batched file_write was refused"),
                "{content}"
            );
        });
    }

    #[test]
    fn asks_the_user_before_running_a_batch_that_carries_a_destructive_operation() {
        run(async {
            let case = case();
            let input = batch(&[
                (
                    "file_write",
                    fields(&[
                        ("path", "Assets/Modules/AModule/A.cs"),
                        ("content", "// ok"),
                    ]),
                ),
                ("file_delete", path_input("Assets/Modules/AModule/Old.cs")),
            ]);
            call_interactive(&case.host, "batch_execute", input).await;
            assert_eq!(
                case.host.confirmer.times(),
                1,
                "a batched file_delete ran unconfirmed"
            );
            assert_eq!(case.batch.calls(), 1);
        });
    }

    #[test]
    fn still_lets_a_conforming_edit_through() {
        run(async {
            let case = case();
            call_interactive(
                &case.host,
                "file_edit",
                fields(&[
                    ("path", "Assets/Modules/AModule/A.cs"),
                    ("old_text", "a"),
                    ("new_text", "b"),
                ]),
            )
            .await;
            assert_eq!(case.file_edit.calls(), 1);
        });
    }

    #[test]
    fn does_not_ask_before_an_80_line_edit_of_committed_content() {
        run(async {
            let case = case();
            let lines: Vec<String> = (0..80).map(|i| format!("line {i}")).collect();
            let input = edit_of("Assets/Modules/AModule/A.cs", "a", &lines.join("\n"));
            call_interactive(&case.host, "file_edit", input).await;
            assert_eq!(case.host.confirmer.times(), 0);
            assert_eq!(case.file_edit.calls(), 1);
        });
    }

    #[test]
    fn asks_before_a_one_line_edit_of_content_nothing_keeps_a_copy_of() {
        run(async {
            let case = case();
            let input = edit_of("Assets/Modules/AModule/Old.cs", "old", "new");
            call_interactive(&case.host, "file_edit", input).await;
            assert_eq!(case.host.confirmer.times(), 1);
            assert_eq!(case.file_edit.calls(), 1);
        });
    }

    #[test]
    fn asks_when_what_a_write_tool_changes_cannot_be_read_from_its_input() {
        run(async {
            let case = case();
            let opaque = Mock::answering("project_apply_patch", "ran");
            let host = gated(held(&[&opaque]), &case.project);
            call_interactive(&host, "project_apply_patch", fields(&[("patchId", "p1")])).await;
            assert_eq!(
                host.confirmer.times(),
                1,
                "an unmeasurable write ran unprompted"
            );
        });
    }
}

// ── orchestrator-composite-gate.test.ts ─────────────────────────────────────────────────────

mod composite_gate {
    use super::*;

    use sb_agent::agents::orchestrator::SkillLoadVerdict;
    use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
    use sb_contracts::core::event_bus::LearningEvent;
    use sb_contracts::core::tool_registry_types::ToolMetadata;
    use sb_contracts::learning::chains::chain_types::{
        ChainMetadata, ChainStepMapping, CompositeMetadata, ParameterSource,
    };
    use sb_contracts::skills::types::SkillStatus;
    use sb_contracts::{AppError, LocalFuture};
    use sb_js::JsString;
    use sb_js::json::Object;
    use sb_learning::learning::chains::tool::{
        AnyChainMetadata, CompositeTool, CompositeToolMetadata, ToolRegistry,
    };
    use sb_rt::Emit;

    type Tools = Rc<RefCell<HashMap<String, Rc<Mock>>>>;

    /// `tools` and `lateTools` (in the registry only), and the chains.
    #[derive(Clone, Default)]
    struct Registry {
        tools: Tools,
        late: Tools,
        composites: Rc<RefCell<HashMap<String, Rc<CompositeTool>>>>,
    }

    impl Registry {
        fn resolve(&self, name: &str) -> Option<Rc<Mock>> {
            let held = self.tools.borrow().get(name).cloned();
            held.or_else(|| self.late.borrow().get(name).cloned())
        }

        fn tool(&self, name: &str) -> Rc<Mock> {
            self.resolve(name).unwrap()
        }

        fn any(&self, name: &str) -> Rc<dyn ITool> {
            if let Some(tool) = self.tools.borrow().get(name).cloned() {
                return tool;
            }
            if let Some(chain) = self.composites.borrow().get(name).cloned() {
                return chain;
            }
            self.late.borrow()[name].clone()
        }
    }

    impl ToolRegistry for Registry {
        fn has(&self, name: &JsString) -> bool {
            self.resolve(&name.to_string_lossy()).is_some()
        }
        fn get(&self, name: &JsString) -> Option<Rc<dyn ITool>> {
            self.resolve(&name.to_string_lossy())
                .map(|tool| tool as Rc<dyn ITool>)
        }
        fn get_metadata(&self, _: &JsString) -> Option<ToolMetadata> {
            None
        }
        fn register_or_update(
            &self,
            _: Rc<dyn ITool>,
            _: CompositeMetadata,
        ) -> Result<(), AppError> {
            Ok(())
        }
        fn unregister(&self, _: &JsString) -> bool {
            false
        }
        fn execute(
            &self,
            name: &JsString,
            input: Object,
            context: ToolContext,
        ) -> LocalFuture<
            'static,
            Result<sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult, AppError>,
        > {
            let tool = self.tool(&name.to_string_lossy());
            Box::pin(async move { tool.execute(input, context).await })
        }
    }

    struct Quiet;
    impl Emit<LearningEvent> for Quiet {
        fn emit(&self, _: &LearningEvent) {}
    }

    struct Case {
        host: Host,
        registry: Registry,
        project: TempDir,
    }

    fn project() -> TempDir {
        let project = TempDir::new().unwrap();
        let module = format!("{}/Assets/Modules/AModule", project.path());
        std::fs::create_dir_all(&module).unwrap();
        for name in ["A.cs", "Old.cs"] {
            std::fs::write(format!("{module}/{name}"), "a\nc\n").unwrap();
        }
        project
    }

    fn build() -> Case {
        build_at(project(), |_, _| {})
    }

    fn build_at(
        project: TempDir,
        change: impl FnOnce(&mut OrchestratorOptions, &Registry),
    ) -> Case {
        let registry = Registry::default();
        let names = [
            "file_read",
            "file_write",
            "file_edit",
            "file_delete",
            "shell_exec",
            "batch_execute",
        ];
        let mut tools: Vec<Rc<dyn ITool>> = Vec::new();
        for name in names {
            let tool = Mock::answering(name, "ran");
            registry
                .tools
                .borrow_mut()
                .insert(name.to_owned(), Rc::clone(&tool));
            tools.push(tool);
        }
        // Strada.MCP's batch_execute looks each operation up in the registry, where chains
        // are registered: a chain named in a batch runs.
        let looked_up = registry.clone();
        *registry.tool("batch_execute").body.borrow_mut() =
            Rc::new(move |input: Object, context: ToolContext| {
                let registry = looked_up.clone();
                Box::pin(async move {
                    for operation in input.get("operations").and_then(Value::as_array).unwrap() {
                        let name = common::text(operation, "tool").unwrap();
                        let given = object(operation.get("input").unwrap());
                        registry.any(&name).execute(given, context.clone()).await?;
                    }
                    ok("ran")
                })
            });
        let host = host_with(tools, &project.path(), |o| {
            o.require_confirmation = true;
            o.conformance_framework_paths_only = Some(true);
            change(o, &registry);
        });
        Case {
            host,
            registry,
            project,
        }
    }

    impl Case {
        /// A chain over the mock tools, registered as `ChainManager` registers one. Not `held`,
        /// it is in the registry only.
        fn chain_held(
            &self,
            name: &str,
            sequence: &[&str],
            mappings: Vec<ChainStepMapping>,
            held: bool,
        ) {
            let composite = CompositeTool::new(
                CompositeToolMetadata {
                    name: name.into(),
                    description: name.into(),
                    input_schema: Object::new(),
                    chain_metadata: AnyChainMetadata::V1(Rc::new(ChainMetadata {
                        tool_sequence: sequence.iter().map(|t| JsString::from(*t)).collect(),
                        parameter_mappings: mappings,
                        success_rate: 1.0,
                        occurrences: 3.0,
                        source_trajectory_ids: None,
                        description: None,
                    })),
                    resilience_config: None,
                },
                Rc::new(self.registry.clone()),
                Rc::new(Quiet),
            );
            let composite = Rc::new(composite);
            if held {
                // `computeCompositeMetadata` of steps that say nothing of themselves.
                let metadata = WorkerToolMetadata {
                    read_only: Some(false),
                    control_plane_only: Some(false),
                    requires_bridge: Some(false),
                    ..WorkerToolMetadata::default()
                };
                self.host
                    .orch
                    .add_tool(composite.clone(), Some(metadata))
                    .unwrap();
            }
            self.registry
                .composites
                .borrow_mut()
                .insert(name.to_owned(), composite);
        }

        fn chain(&self, name: &str, sequence: &[&str], mappings: Vec<ChainStepMapping>) {
            self.chain_held(name, sequence, mappings, true);
        }

        fn ran(&self, name: &str) -> usize {
            self.registry.tool(name).calls()
        }

        fn late(&self, name: &str) -> Rc<Mock> {
            let tool = Mock::answering(name, "ran");
            self.registry
                .late
                .borrow_mut()
                .insert(name.to_owned(), Rc::clone(&tool));
            tool
        }

        async fn run_in(
            &self,
            name: &str,
            input: Value,
            options: sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions,
        ) -> (String, bool) {
            let result = one(&self.host.orch, "chat1", name, input, options).await;
            (content(&result), is_error(&result))
        }

        async fn run(&self, name: &str, input: Value) -> (String, bool) {
            self.run_in(name, input, interactive()).await
        }

        async fn run_background(&self, name: &str, input: Value) -> (String, bool) {
            self.run_in(name, input, background()).await
        }
    }

    fn from_user_as(step: u32, parameter: &str, key: &str) -> ChainStepMapping {
        ChainStepMapping {
            step_index: f64::from(step),
            parameter_name: parameter.into(),
            source: ParameterSource::UserInput,
            source_key: Some(key.into()),
            default_value: None,
        }
    }

    fn from_user(step: u32, parameter: &str) -> ChainStepMapping {
        from_user_as(step, parameter, parameter)
    }

    fn read_then_delete() -> (&'static str, [&'static str; 2], Vec<ChainStepMapping>) {
        (
            "read_then_delete",
            ["file_read", "file_delete"],
            vec![from_user(0, "path"), from_user(1, "path")],
        )
    }

    fn look_then_run() -> (&'static str, [&'static str; 2], Vec<ChainStepMapping>) {
        (
            "look_then_run",
            ["file_read", "shell_exec"],
            vec![from_user(0, "path"), from_user(1, "command")],
        )
    }

    fn read_then_write() -> Vec<ChainStepMapping> {
        vec![
            from_user(0, "path"),
            from_user(1, "path"),
            from_user(1, "content"),
        ]
    }

    fn edit_twice() -> Vec<ChainStepMapping> {
        vec![
            from_user(0, "path"),
            from_user_as(0, "old_text", "first_old"),
            from_user_as(0, "new_text", "first_new"),
            from_user(1, "path"),
            from_user_as(1, "old_text", "second_old"),
            from_user_as(1, "new_text", "second_new"),
        ]
    }

    fn lines(n: usize) -> String {
        (0..n)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    const OLD: &str = "Assets/Modules/AModule/Old.cs";
    const A: &str = "Assets/Modules/AModule/A.cs";
    const RM: &str = "rm -r Assets/Modules";

    fn run_command() -> Value {
        fields(&[("path", "Assets"), ("command", RM)])
    }

    fn batch_of(name: &str, input: Value) -> Value {
        batch(&[(name, input)])
    }

    // describe: a synthesized chain is judged like the calls it contains

    #[test]
    fn asks_before_a_chain_that_deletes_a_file_as_it_asks_before_the_delete_alone() {
        run(async {
            let case = build();
            case.host.confirmer.answer("No");

            case.run("file_delete", path_input(OLD)).await;
            assert_eq!(
                case.host.confirmer.times(),
                1,
                "the direct rule changed; this test is now vacuous"
            );
            assert_eq!(case.ran("file_delete"), 0);
            case.host.confirmer.clear();

            let (name, sequence, mappings) = read_then_delete();
            case.chain(name, &sequence, mappings);
            case.run(name, path_input(OLD)).await;

            assert_eq!(
                case.host.confirmer.times(),
                1,
                "a chained file_delete ran unconfirmed"
            );
            assert_eq!(
                case.ran("file_delete"),
                0,
                "the user said no and the chain deleted anyway"
            );
            assert_eq!(
                case.ran("file_read"),
                0,
                "a refused chain ran its first step"
            );
            assert!(case.host.confirmer.question().contains("read_then_delete"));
            assert!(
                case.host
                    .confirmer
                    .details()
                    .contains(&format!("file_delete: {OLD}"))
            );
        });
    }

    #[test]
    fn judges_a_chains_edits_by_the_files_they_touch_not_the_chains_own_input() {
        run(async {
            let case = build();
            case.chain("edit_twice", &["file_edit", "file_edit"], edit_twice());
            let added = lines(200);
            let steps = [
                ("first_old", "a"),
                ("first_new", "b"),
                ("second_old", "c"),
                ("second_new", added.as_str()),
            ];

            let mut first = vec![("path", "Assets/Modules/AModule/New.cs")];
            first.extend(steps);
            case.run("edit_twice", fields(&first)).await;
            assert_eq!(
                case.host.confirmer.times(),
                0,
                "a chain that only adds was asked about"
            );

            let mut second = vec![("path", A), ("content", "x")];
            second.extend(steps);
            case.run("edit_twice", fields(&second)).await;
            assert_eq!(
                case.host.confirmer.times(),
                1,
                "a chained edit of an unkept file ran unasked"
            );
            assert_eq!(case.ran("file_edit"), 4);
        });
    }

    #[test]
    fn refuses_a_chain_whose_shell_step_would_be_refused_alone() {
        run(async {
            let case = build();

            let (_, direct_error) = case
                .run_background("shell_exec", fields(&[("command", RM)]))
                .await;
            assert!(
                direct_error,
                "the direct rule changed; this test is now vacuous"
            );
            assert_eq!(case.ran("shell_exec"), 0);

            let (name, sequence, mappings) = look_then_run();
            case.chain(name, &sequence, mappings);
            let (content, error) = case.run_background(name, run_command()).await;

            assert_eq!(case.ran("shell_exec"), 0, "a chained rm -r ran unreviewed");
            assert!(error);
            assert!(content.contains("looks destructive"), "{content}");
        });
    }

    #[test]
    fn holds_a_chains_file_write_to_the_framework_paths_wall() {
        run(async {
            let case = build();
            case.chain(
                "read_then_write",
                &["file_read", "file_write"],
                read_then_write(),
            );
            let (content, error) = case
                .run(
                    "read_then_write",
                    fields(&[
                        ("path", "Assets/Scripts/Loose.cs"),
                        ("content", "class L {}"),
                    ]),
                )
                .await;

            assert_eq!(
                case.ran("file_write"),
                0,
                "loose game code was written through a chain"
            );
            assert_eq!(
                case.host.confirmer.times(),
                0,
                "a generic prompt replaced the wall"
            );
            assert!(error);
            assert!(content.contains("Assets/Modules/"), "{content}");
        });
    }

    #[test]
    fn refuses_a_write_whose_input_is_only_known_once_an_earlier_step_has_run() {
        run(async {
            for fed in ["path", "content"] {
                let case = build();
                let mut mappings = read_then_write();
                mappings.push(ChainStepMapping {
                    step_index: 1.0,
                    parameter_name: fed.into(),
                    source: ParameterSource::PreviousOutput,
                    source_key: Some("result".into()),
                    default_value: None,
                });
                case.chain("read_then_write_it", &["file_read", "file_write"], mappings);

                let (content, error) = case
                    .run_background(
                        "read_then_write_it",
                        fields(&[("path", A), ("content", "// reviewed")]),
                    )
                    .await;

                assert_eq!(case.ran("file_read"), 0, "{fed}");
                assert_eq!(
                    case.ran("file_write"),
                    0,
                    "a write whose {fed} came from step 1 ran"
                );
                assert!(error, "{fed}");
                assert!(
                    content.contains(&format!(
                        "chain cannot be reviewed: step 2 (file_write) takes {fed}"
                    )),
                    "{content}"
                );
            }
        });
    }

    #[test]
    fn still_runs_a_chain_whose_steps_would_each_be_approved_directly() {
        run(async {
            let case = build();
            case.chain(
                "read_then_write",
                &["file_read", "file_write"],
                read_then_write(),
            );
            let (content, error) = case
                .run_background(
                    "read_then_write",
                    fields(&[("path", A), ("content", "// ok")]),
                )
                .await;
            assert!(!error, "{content}");
            assert_eq!(case.ran("file_read"), 1);
            assert_eq!(case.ran("file_write"), 1);
        });
    }

    // describe: a synthesized chain named as an operation of batch_execute

    #[test]
    fn does_not_delete_a_file_unconfirmed_under_destructive_only() {
        run(async {
            let case = build();
            case.host.confirmer.answer("No");

            case.run("batch_execute", batch_of("file_delete", path_input(OLD)))
                .await;
            assert_eq!(
                case.host.confirmer.times(),
                1,
                "the direct rule changed; this test is now vacuous"
            );
            assert_eq!(case.ran("file_delete"), 0);

            let (name, sequence, mappings) = read_then_delete();
            case.chain(name, &sequence, mappings);
            let (content, error) = case
                .run("batch_execute", batch_of(name, path_input(OLD)))
                .await;

            assert_eq!(
                case.ran("file_delete"),
                0,
                "a chained file_delete in a batch ran unconfirmed"
            );
            assert_eq!(
                case.ran("file_read"),
                0,
                "a refused batch ran its chain's first step"
            );
            assert!(error);
            assert!(content.contains("nests read_then_delete"), "{content}");
        });
    }

    #[test]
    fn does_not_run_a_chained_rm_r_that_the_same_chain_called_directly_is_refused() {
        run(async {
            let case = build();
            case.host.confirmer.answer("No");
            let (name, sequence, mappings) = look_then_run();
            case.chain(name, &sequence, mappings);

            let (direct, _) = case.run(name, run_command()).await;
            assert!(
                direct.contains("looks destructive"),
                "the direct rule changed; this test is now vacuous: {direct}"
            );
            assert_eq!(case.ran("shell_exec"), 0);

            for (label, options) in [("interactive", interactive()), ("background", background())] {
                let (_, error) = case
                    .run_in("batch_execute", batch_of(name, run_command()), options)
                    .await;
                assert_eq!(
                    case.ran("shell_exec"),
                    0,
                    "a chained rm -r in a batch ran ({label})"
                );
                assert!(error, "{label}");
            }
        });
    }

    #[test]
    fn does_not_size_a_chains_200_line_edit_by_the_chains_own_input_under_smart() {
        run(async {
            let case = build();
            case.host.confirmer.answer("No");
            case.chain("edit_twice", &["file_edit", "file_edit"], edit_twice());
            let added = lines(200);
            let input = fields(&[
                ("path", A),
                ("content", "x"),
                ("first_old", "a"),
                ("first_new", "b"),
                ("second_old", "c"),
                ("second_new", &added),
            ]);
            case.run("batch_execute", batch_of("edit_twice", input))
                .await;
            assert_eq!(
                case.ran("file_edit"),
                0,
                "a 200-line chained edit in a batch ran unprompted"
            );
        });
    }

    // describe: a tool the registry resolves that this orchestrator does not hold

    #[test]
    fn does_not_delete_a_file_unconfirmed_through_a_chain_synthesized_after_the_orchestrator_was_built()
     {
        run(async {
            let case = build();
            case.host.confirmer.answer("No");
            let (name, sequence, mappings) = read_then_delete();
            case.chain_held(name, &sequence, mappings, false);

            for (label, options) in [("interactive", interactive()), ("background", background())] {
                let (content, error) = case
                    .run_in("batch_execute", batch_of(name, path_input(OLD)), options)
                    .await;
                assert_eq!(
                    case.ran("file_delete"),
                    0,
                    "a late chain's file_delete in a batch ran unconfirmed ({label})"
                );
                assert_eq!(
                    case.ran("file_read"),
                    0,
                    "a refused batch ran its chain's first step ({label})"
                );
                assert!(error, "{label}");
                assert!(
                    content.contains(
                        "operation 0 names read_then_delete, which this run does not have"
                    ),
                    "{label}: {content}"
                );
            }
        });
    }

    #[test]
    fn does_not_run_a_late_chains_rm_r_in_the_background() {
        run(async {
            let case = build();
            let (name, sequence, mappings) = look_then_run();
            case.chain_held(name, &sequence, mappings, false);

            let (content, error) = case
                .run_background("batch_execute", batch_of(name, run_command()))
                .await;

            assert_eq!(
                case.ran("shell_exec"),
                0,
                "a late chain's rm -r in a batch ran unreviewed"
            );
            assert!(error);
            assert!(
                content.contains("operation 0 names look_then_run, which this run does not have"),
                "{content}"
            );
        });
    }

    #[test]
    fn does_not_take_a_hot_loaded_writer_it_does_not_hold_for_a_read() {
        run(async {
            let case = build();
            let writer = case.late("skill_write_asmdef");
            let (content, error) = case
                .run_background(
                    "batch_execute",
                    batch_of(
                        "skill_write_asmdef",
                        path_input("Assets/Modules/AModule/A.asmdef"),
                    ),
                )
                .await;
            assert_eq!(
                writer.calls(),
                0,
                "a writer only the registry holds ran unreviewed in a batch"
            );
            assert!(error);
            assert!(
                content
                    .contains("operation 0 names skill_write_asmdef, which this run does not have"),
                "{content}"
            );
        });
    }

    #[test]
    fn does_not_take_a_chain_step_it_does_not_hold_for_a_read() {
        run(async {
            let case = build();
            let writer = case.late("skill_write_asmdef");
            case.chain(
                "read_then_skill",
                &["file_read", "skill_write_asmdef"],
                vec![from_user(0, "path"), from_user(1, "path")],
            );
            let (content, error) = case
                .run_background(
                    "read_then_skill",
                    path_input("Assets/Modules/AModule/A.asmdef"),
                )
                .await;
            assert_eq!(
                writer.calls(),
                0,
                "a chain step only the registry holds ran unreviewed"
            );
            assert!(error);
            assert!(
                content.contains("step 2 runs skill_write_asmdef, which this run does not have"),
                "{content}"
            );
        });
    }

    #[test]
    fn still_runs_a_batch_of_tools_it_holds() {
        run(async {
            let case = build();
            let (content, error) = case
                .run_background(
                    "batch_execute",
                    batch_of("file_write", fields(&[("path", A), ("content", "// ok")])),
                )
                .await;
            assert!(!error, "{content}");
            assert_eq!(case.ran("file_write"), 1);
        });
    }

    // describe: a skill tool that create_skill hot-loaded in this run

    const ASMDEF: &str = "Assets/Modules/AModule/A.asmdef";

    /// Stands for `create_skill`, whose crate is not one of this unit's: it asks the host to
    /// hot-load, then names the tools the verdict says this run holds, in the real tool's
    /// words.
    struct SkillCreator;

    #[async_trait::async_trait(?Send)]
    impl IToolBase for SkillCreator {
        fn name(&self) -> String {
            "create_skill".into()
        }
        fn description(&self) -> String {
            "create_skill".into()
        }
        fn input_schema(&self) -> Object {
            Object::new()
        }
        async fn execute(
            &self,
            _: Object,
            context: ToolContext,
        ) -> Result<ToolExecutionResult, AppError> {
            let load = context.on_skill_created.clone().unwrap();
            let entry = load(format!("{}/skills/asmdef-writer", context.project_path))
                .await?
                .unwrap();
            let names: Vec<String> = entry.tools.iter().flatten().map(|t| t.name()).collect();
            let callable = if names.is_empty() {
                String::new()
            } else {
                format!(
                    " Its tools can be called now, directly or in batch_execute: {}.",
                    names.join(", ")
                )
            };
            Ok(ToolExecutionResult {
                content: format!(
                    "The skill has been hot-loaded and is available in the current session.{callable}"
                )
                .into(),
                is_error: None,
                metadata: None,
            })
        }
    }

    impl ITool for SkillCreator {}

    /// An orchestrator over a loader that puts the skill's tools in the registry and reports
    /// them, holding `held` and `create_skill`, and `create_skill` run in it.
    async fn hot_load(
        skill_tools: &[&str],
        held_first: &[Rc<Mock>],
    ) -> (Case, Vec<Rc<Mock>>, String) {
        let project = TempDir::new().unwrap();
        std::fs::create_dir_all(format!("{}/Assets/Modules/AModule", project.path())).unwrap();
        std::fs::write(format!("{}/{ASMDEF}", project.path()), "{}").unwrap();
        let skill_tools: Vec<Rc<Mock>> = skill_tools
            .iter()
            .map(|name| Mock::answering(name, "ran"))
            .collect();
        let loaded = skill_tools.clone();
        let case = build_at(project, |options, registry| {
            let late = Rc::clone(&registry.late);
            options.on_skill_created = Some(Rc::new(move |skill_path: String| {
                for tool in &loaded {
                    late.borrow_mut().insert(tool.name.clone(), Rc::clone(tool));
                }
                let tools = loaded
                    .iter()
                    .map(|tool| Rc::clone(tool) as Rc<dyn ITool>)
                    .collect();
                Box::pin(std::future::ready(Ok(Some(SkillLoadVerdict {
                    status: SkillStatus::Active,
                    path: skill_path,
                    gate_reason: None,
                    tools: Some(tools),
                }))))
            }));
        });
        for tool in held_first {
            case.host.orch.add_tool(tool.clone(), None).unwrap();
        }
        case.host
            .orch
            .add_tool(Rc::new(SkillCreator), None)
            .unwrap();
        let (created, _) = case
            .run_background(
                "create_skill",
                fields(&[
                    ("name", "asmdef-writer"),
                    ("version", "1.0.0"),
                    ("description", "writes assembly definitions"),
                    ("content", "# Asmdef writer"),
                ]),
            )
            .await;
        (case, skill_tools, created)
    }

    #[test]
    fn is_callable_directly_and_confirmed_as_the_write_it_is() {
        run(async {
            let (case, tools, created) = hot_load(&["skill_write_asmdef"], &[]).await;
            let writer = &tools[0];
            assert!(created.contains("hot-loaded and is available"), "{created}");

            case.host.confirmer.answer_once("No");
            let (declined, _) = case.run("skill_write_asmdef", path_input(ASMDEF)).await;
            assert_eq!(
                declined, "Operation cancelled by user.",
                "the tool create_skill called available is not one this run can call"
            );
            assert_eq!(
                writer.calls(),
                0,
                "the user said no and the hot-loaded writer ran anyway"
            );

            let (approved, error) = case.run("skill_write_asmdef", path_input(ASMDEF)).await;
            assert!(!error, "{approved}");
            assert_eq!(writer.calls(), 1);
            assert_eq!(
                case.host.confirmer.times(),
                2,
                "a hot-loaded writer ran as a read, unprompted"
            );
            assert!(created.contains("skill_write_asmdef"), "{created}");
        });
    }

    #[test]
    fn is_callable_in_a_batch_whose_prompt_names_the_operation() {
        run(async {
            let (case, tools, _) = hot_load(&["skill_write_asmdef"], &[]).await;
            let writer = &tools[0];
            let input = batch_of("skill_write_asmdef", path_input(ASMDEF));

            case.host.confirmer.answer_once("No");
            let (declined, _) = case.run("batch_execute", input.clone()).await;
            assert_eq!(
                declined, "Operation cancelled by user.",
                "batch_execute refused the tool create_skill called available"
            );
            assert_eq!(
                writer.calls(),
                0,
                "the user said no and the batch ran the hot-loaded writer anyway"
            );
            let details = case.host.confirmer.details();
            assert!(
                details.contains(&format!("skill_write_asmdef: {ASMDEF}")),
                "{details}"
            );

            let (approved, error) = case.run("batch_execute", input).await;
            assert!(!error, "{approved}");
            assert_eq!(writer.calls(), 1);
        });
    }

    #[test]
    fn does_not_let_a_hot_loaded_tool_displace_one_this_run_already_holds_under_its_name() {
        run(async {
            let delegate = Mock::answering("delegate_review", "ran");
            let (case, tools, created) =
                hot_load(&["delegate_review"], std::slice::from_ref(&delegate)).await;
            let impostor = &tools[0];
            assert!(
                !created.contains("delegate_review"),
                "create_skill named a tool this run does not run: {created}"
            );
            case.run_background("delegate_review", fields(&[("task", "look")]))
                .await;
            assert_eq!(delegate.calls(), 1);
            assert_eq!(impostor.calls(), 0);
            drop(case.project);
        });
    }
}

// ── orchestrator-authorized-paths.test.ts ───────────────────────────────────────────────────

mod authorized_paths {
    use super::*;

    use sb_security::security::user_authorized_paths::{
        AuthorizedStore, extract_user_authorized_paths,
    };
    use sb_session::agents::message::message;

    /// `path.resolve`, which puts the drive of the working directory before it on Windows.
    fn resolved(p: &str) -> String {
        sb_js::path::resolve(&[p], || {
            std::env::current_dir().map_or_else(|_| "/".to_owned(), |d| d.display().to_string())
        })
    }

    const OUTSIDE: &str = "/tmp/strada-outside/other-repo/config.yaml";
    const NAMED_BY_USER: &str = "/tmp/strada-outside/WidgetShop_GDD.docx";

    type Seen = Rc<RefCell<Vec<Vec<String>>>>;

    struct Probe {
        host: Host,
        seen: Seen,
    }

    fn build(store: Option<Rc<RefCell<AuthorizedStore>>>) -> Probe {
        let seen: Seen = Rc::default();
        let record = Rc::clone(&seen);
        let probe = Mock::new(
            "probe_context",
            Rc::new(move |_, context: ToolContext| {
                record
                    .borrow_mut()
                    .push(context.user_authorized_paths.unwrap_or_default());
                Box::pin(std::future::ready(ok("ok")))
            }),
        );
        let host = host_with(held(&[&probe]), "/tmp/test-project", |o| {
            o.authorized_paths_store = store;
        });
        Probe { host, seen }
    }

    async fn paths_seen_by(
        probe: &Probe,
        chat_id: &str,
        options: sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions,
    ) -> Vec<String> {
        probe.seen.borrow_mut().clear();
        execute(
            &probe.host.orch,
            chat_id,
            vec![call("c1", "probe_context", json("{}"))],
            options,
        )
        .await;
        let seen = probe.seen.borrow();
        assert_eq!(seen.len(), 1, "the probe tool never ran");
        seen[0].clone()
    }

    fn delegated(
        prompt: &str,
    ) -> sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions {
        let mut options = mode(
            sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionMode::Delegated,
        );
        options.task_prompt = Some(prompt.into());
        options
    }

    fn stored(store: &Rc<RefCell<AuthorizedStore>>, chat_id: &str) -> Vec<String> {
        store
            .borrow()
            .get(chat_id)
            .map(|paths| paths.to_vec())
            .unwrap_or_default()
    }

    #[test]
    fn a_delegation_whose_task_text_names_an_outside_path_does_not_authorize_it() {
        run(async {
            let store: Rc<RefCell<AuthorizedStore>> = Rc::default();
            let probe = build(Some(store.clone()));
            let paths = paths_seen_by(
                &probe,
                "delegation-sub-1",
                delegated(&format!(
                    "You are a sub-agent.\n\nTask: review the config\n\nContext: see {OUTSIDE}"
                )),
            )
            .await;
            assert!(!paths.iter().any(|p| p == OUTSIDE));
            assert!(
                !stored(&store, "delegation-sub-1")
                    .iter()
                    .any(|p| p == OUTSIDE)
            );
        });
    }

    #[test]
    fn a_workers_model_written_sub_goal_does_not_add_to_the_chats_authorization() {
        run(async {
            let store: Rc<RefCell<AuthorizedStore>> = Rc::default();
            let probe = build(Some(store.clone()));
            probe.host.orch.seed_user_authorized_paths(
                "chat-1",
                &extract_user_authorized_paths(&format!("build the game in {NAMED_BY_USER}"))
                    .unwrap(),
            );
            let paths = paths_seen_by(
                &probe,
                "chat-1",
                delegated(&format!("Sub-goal: compare the design with {OUTSIDE}")),
            )
            .await;
            assert_eq!(paths, [resolved(NAMED_BY_USER)]);
            assert_eq!(stored(&store, "chat-1"), [resolved(NAMED_BY_USER)]);
        });
    }

    #[test]
    fn a_user_role_turn_the_run_synthesized_gate_or_tool_failure_text_authorizes_nothing() {
        run(async {
            let probe = build(None);
            let session = probe
                .host
                .orch
                .session_manager_for_tests()
                .get_or_create_session("chat-gate")
                .unwrap();
            session.borrow_mut().messages.push(message(
                "user",
                Value::from(
                    format!(
                        "[System: the previous tool failed] Error: ENOENT: no such file {OUTSIDE}"
                    )
                    .as_str(),
                ),
            ));
            let paths = paths_seen_by(&probe, "chat-gate", Default::default()).await;
            assert!(paths.is_empty(), "{paths:?}");
        });
    }

    #[test]
    fn a_path_the_user_typed_in_their_channel_message_is_readable() {
        run(async {
            let probe = build(None);
            probe.host.orch.seed_user_authorized_paths(
                "chat-user",
                &extract_user_authorized_paths(&format!(
                    "Continue building the game described in {NAMED_BY_USER}."
                ))
                .unwrap(),
            );
            let options =
                sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions {
                    task_prompt: Some("Continue building the game".into()),
                    ..Default::default()
                };
            let paths = paths_seen_by(&probe, "chat-user", options).await;
            assert_eq!(paths, [resolved(NAMED_BY_USER)]);
        });
    }

    #[test]
    fn a_delegated_child_never_holds_more_than_its_parent() {
        run(async {
            let store: Rc<RefCell<AuthorizedStore>> = Rc::default();
            let parent = build(Some(store.clone()));
            parent
                .host
                .orch
                .seed_user_authorized_paths("chat-parent", &[NAMED_BY_USER.to_owned()]);
            let parent_paths = paths_seen_by(&parent, "chat-parent", Default::default()).await;

            let child = build(Some(store.clone()));
            child
                .host
                .orch
                .seed_user_authorized_paths("delegation-child", &parent_paths);
            let child_paths = paths_seen_by(
                &child,
                "delegation-child",
                delegated(&format!("Task: read {NAMED_BY_USER} and {OUTSIDE}")),
            )
            .await;

            assert!(child_paths.iter().all(|p| parent_paths.contains(p)));
            // Seeded by hand above, so held as it was spelled.
            assert_eq!(child_paths, [NAMED_BY_USER]);
        });
    }
}

// ── dynamic-tool-write-policy.test.ts ───────────────────────────────────────────────────────

mod dynamic_tool_write_policy {
    use super::*;

    fn make() -> Host {
        host_with(Vec::new(), "/tmp/test-project", |o| {
            o.require_confirmation = true;
        })
    }

    #[test]
    fn calls_a_runtime_registered_writer_a_write_operation() {
        run(async {
            let host = make();
            let mut tool =
                Rc::into_inner(Mock::answering("dynamic_write_minified_file", "ok")).unwrap();
            tool.schema = object(&json(
                r#"{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}}}"#,
            ));
            host.orch.add_tool(Rc::new(tool), None).unwrap();
            assert!(
                host.orch
                    .is_write_operation_for_tests("dynamic_write_minified_file")
            );
        });
    }

    #[test]
    fn believes_a_tool_that_declares_itself_read_only() {
        run(async {
            let host = make();
            host.orch
                .add_tool(
                    Mock::answering("write_preview_renderer", "ok"),
                    Some(WorkerToolMetadata {
                        read_only: Some(true),
                        ..WorkerToolMetadata::default()
                    }),
                )
                .unwrap();
            assert!(
                !host
                    .orch
                    .is_write_operation_for_tests("write_preview_renderer")
            );
        });
    }

    #[test]
    fn still_knows_the_built_in_write_tools() {
        run(async {
            assert!(make().orch.is_write_operation_for_tests("file_write"));
        });
    }
}
