//! `tasks/chat-write-confirmation.test.ts`: what a chat request is asked about, how much one
//! task may change before it is, and batches and chains.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod w10_itg3_chat_write_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::core::tool_registry_types::ToolMetadata as RegistryMetadata;
use sb_contracts::learning::chains::chain_types::{
    ChainMetadata, ChainStepMapping, CompositeMetadata, ParameterSource,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_learning::learning::chains::tool::{
    AnyChainMetadata, CompositeTool, CompositeToolMetadata, ToolRegistry,
};
use w10_itg3_chat_write_support::gate::*;
use w10_itg3_chat_write_support::*;

fn committed() -> GateOptions {
    GateOptions {
        committed: vec!["notes/a.txt".to_owned(), "notes/b.txt".to_owned()],
        ..GateOptions::default()
    }
}

async fn approves(tool: &str, given: Value) {
    let r = gate(committed());
    let (stub, _) = Stub::writing(tool);
    r.call_with(stub, given, Extra::default()).await;

    assert_eq!(r.asked(), 0);
    r.run.close().await;
}

async fn asks_about(tool: &str, given: Value) {
    let r = gate(GateOptions {
        setup: answered("No"),
        ..committed()
    });
    r.existing("notes/loose.txt");
    let (stub, runs) = Stub::writing(tool);
    let result = r.call_with(stub, given, Extra::default()).await;

    assert_eq!(r.asked(), 1, "{}", text(&result.content));
    assert_eq!(runs.get(), 0);
    r.run.close().await;
}

macro_rules! cases {
    ($check:ident: $($name:ident => $tool:literal, $input:expr;)*) => {
        $(
            #[test]
            fn $name() {
                run(async { $check($tool, $input).await });
            }
        )*
    };
}

fn object_of(entries: &[(&str, Value)]) -> Value {
    Value::Object(object(entries))
}

cases! { approves:
    approves_a_new_file_of_200_lines => "file_write",
        input(&[("path", "notes/new.txt"), ("content", &lines(200))]);
    approves_an_edit_of_80_lines_in_a_committed_file => "file_edit",
        input(&[("path", "notes/a.txt"), ("old_string", "a"), ("new_string", &lines(80))]);
    approves_an_overwrite_of_a_committed_file => "file_write",
        input(&[("path", "notes/a.txt"), ("content", "after")]);
    approves_a_delete_of_a_committed_file => "file_delete", input(&[("path", "notes/a.txt")]);
    approves_a_rename_of_a_committed_file => "file_rename",
        input(&[("old_path", "notes/a.txt"), ("new_path", "notes/c.txt")]);
    approves_a_shell_command_the_local_review_lets_through => "shell_exec",
        input(&[("command", "dotnet build")]);
    approves_a_commit => "git_commit", input(&[("message", "keep the notes")]);
    approves_a_stash => "git_stash", input(&[("action", "push")]);
    approves_a_new_branch => "git_branch", input(&[("action", "create"), ("name", "notes")]);
    approves_a_generator => "strada_create_module", input(&[("name", "Notes")]);
}

cases! { asks_about:
    asks_about_a_push => "git_push", input(&[]);
    asks_about_a_reset => "git_reset", input(&[("mode", "hard")]);
    asks_about_a_dropped_stash => "git_stash", input(&[("action", "drop")]);
    asks_about_a_push_from_the_shell => "shell_exec",
        input(&[("command", "git push origin main")]);
    asks_about_a_branch_deleted_from_the_shell => "shell_exec",
        input(&[("command", "cd . && git branch -d notes")]);
    asks_about_a_directory_delete => "file_delete_directory", input(&[("path", "notes")]);
    asks_about_a_write_outside_the_project => "file_write",
        input(&[("path", "../outside.txt"), ("content", "after")]);
    asks_about_an_overwrite_of_an_untracked_file => "file_write",
        input(&[("path", "notes/loose.txt"), ("content", "after")]);
    asks_about_a_delete_of_an_untracked_file => "file_delete",
        input(&[("path", "notes/loose.txt")]);
    asks_about_a_rename_of_an_untracked_file => "file_rename",
        input(&[("old_path", "notes/loose.txt"), ("new_path", "notes/c.txt")]);
    asks_about_a_rename_onto_an_untracked_file => "file_rename", object_of(&[
        ("old_path", Value::from("notes/a.txt")),
        ("new_path", Value::from("notes/loose.txt")),
        ("overwrite", Value::Bool(true)),
    ]);
}

fn path_of(path: &str) -> Value {
    input(&[("path", path)])
}

fn write_of(path: &str, content: &str) -> Value {
    input(&[("path", path), ("content", content)])
}

#[test]
fn asks_about_a_committed_file_with_changes_nobody_committed() {
    run(async {
        let r = gate(committed());
        put(&r.dir, "notes/a.txt", "edited since the commit\n");
        r.call(
            "file_write",
            write_of("notes/a.txt", "after"),
            Extra::default(),
        )
        .await;

        assert_eq!(r.asked(), 1);
        r.run.close().await;
    });
}

#[test]
fn asks_about_any_existing_file_of_a_project_that_is_not_a_repository_however_the_path_is_spelled()
{
    run(async {
        let r = gate(GateOptions {
            setup: answered("No"),
            ..GateOptions::default()
        });
        let absolute = sb_js::path::join(&[&r.dir, "notes/a.txt"]);
        let linked = sb_replay::TempDir::new().unwrap();
        let link = sb_js::path::join(&[linked.path().as_str(), "project"]);
        std::os::unix::fs::symlink(&r.dir, &link).unwrap();
        let through = sb_js::path::join(&[&link, "notes/a.txt"]);
        // After one no, a spelling the judge still sees as that file is denied.
        for path in [
            "notes/a.txt",
            "./notes/../notes/a.txt",
            absolute.as_str(),
            through.as_str(),
        ] {
            r.call("file_write", write_of(path, "after"), Extra::default())
                .await;
        }

        assert_eq!(r.asked(), 1);
        assert_eq!(r.deletes.get(), 0);
        r.run.close().await;
    });
}

#[test]
fn keeps_the_runs_own_refusal_of_a_destructive_command_a_yes_cannot_lift_it() {
    run(async {
        let r = gate(GateOptions::default());
        let result = r
            .call(
                "shell_exec",
                input(&[("command", "rm -rf notes")]),
                Extra::default(),
            )
            .await;

        assert!(
            text(&result.content).contains("looks destructive"),
            "{}",
            text(&result.content)
        );
        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 0);
        r.run.close().await;
    });
}

/// A tool that really writes what it is given, as the file tools do.
fn writer() -> Rc<dyn ITool> {
    let mut stub = Stub::answering("file_write", "written", Rc::default());
    stub.effect = Rc::new(|given, context| {
        let field = |key: &str| text(given.get(key).and_then(Value::as_str).unwrap());
        put(&context.project_path, &field("path"), &field("content"));
        "written".to_owned()
    });
    Rc::new(stub)
}

#[test]
fn counts_a_file_the_task_wrote_as_its_own_until_somebody_else_changes_it() {
    run(async {
        let r = gate(GateOptions::default());
        for content in ["one", "two"] {
            r.call_with(
                writer(),
                write_of("notes/mine.txt", content),
                Extra::default(),
            )
            .await;
        }
        assert_eq!(r.asked(), 0);

        put(&r.dir, "notes/mine.txt", "a person's words\n");
        r.call_with(
            writer(),
            write_of("notes/mine.txt", "three"),
            Extra::default(),
        )
        .await;
        assert_eq!(r.asked(), 1);
        r.run.close().await;
    });
}

#[test]
fn approves_in_a_leased_run_what_its_change_review_keeps_and_still_asks_about_a_push() {
    run(async {
        let r = gate(GateOptions::default());
        let lease = sb_replay::TempDir::new().unwrap();
        let lease = lease.path().to_string();
        put(&lease, "notes/only-in-lease.txt", "before\n");
        let in_lease = Extra::leased(&lease);

        r.call(
            "file_write",
            write_of("notes/only-in-lease.txt", "after"),
            in_lease.clone(),
        )
        .await;
        r.call(
            "file_delete",
            path_of("notes/only-in-lease.txt"),
            in_lease.clone(),
        )
        .await;
        assert_eq!(r.asked(), 0);
        r.call("git_push", input(&[]), in_lease).await;
        assert_eq!(r.asked(), 1);
        r.run.close().await;
    });
}

#[test]
fn approves_a_delete_on_the_whole_route_when_the_run_holds_a_lease() {
    run(async {
        let r = setup(Setup {
            leased: true,
            ..Setup::default()
        });
        commit(&r.dir, &["notes/c.txt".to_owned()]);
        r.send().await;
        r.settle_only().await;

        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 1);
        r.close().await;
    });
}

// How much one task may change before it is asked about.

fn notes() -> Vec<String> {
    (0..20).map(|i| format!("notes/n{i}.txt")).collect()
}

fn with_notes() -> GateOptions {
    GateOptions {
        committed: notes(),
        ..GateOptions::default()
    }
}

fn batch(operations: Vec<Value>) -> Value {
    object_of(&[("operations", Value::Array(operations))])
}

fn step(tool: &str, given: Value) -> Value {
    object_of(&[("tool", Value::from(tool)), ("input", given)])
}

#[test]
fn asks_at_the_sixteenth_deleted_file_and_a_yes_covers_the_next_ones() {
    run(async {
        let r = gate(with_notes());
        let notes = notes();
        for path in &notes[..15] {
            r.call("file_delete", path_of(path), Extra::default()).await;
        }
        assert_eq!(r.asked(), 0);
        r.call("file_delete", path_of(&notes[15]), Extra::default())
            .await;
        assert_eq!(r.asked(), 1);
        r.call("file_delete", path_of(&notes[16]), Extra::default())
            .await;
        assert_eq!(r.asked(), 1);
        r.run.close().await;
    });
}

#[test]
fn counts_the_steps_of_a_batch_one_by_one() {
    run(async {
        let r = gate(with_notes());
        r.holds(&["batch_execute"]);
        let operations = notes()[..16]
            .iter()
            .map(|path| step("file_delete", path_of(path)))
            .collect();
        r.call("batch_execute", batch(operations), Extra::default())
            .await;

        assert_eq!(r.asked(), 1);
        r.run.close().await;
    });
}

// Batches and chains.

#[test]
fn asks_nothing_about_a_batch_whose_every_step_is_approved() {
    run(async {
        let r = gate(GateOptions {
            committed: vec!["notes/a.txt".to_owned()],
            ..GateOptions::default()
        });
        r.holds(&[
            "batch_execute",
            "file_edit",
            "file_write",
            "git_commit",
            "shell_exec",
        ]);
        let edit = step(
            "file_edit",
            input(&[
                ("path", "notes/a.txt"),
                ("old_string", "a"),
                ("new_string", &lines(30)),
            ]),
        );
        let operations = vec![
            edit.clone(),
            edit,
            step("file_write", write_of("notes/new.txt", &lines(200))),
            step("shell_exec", input(&[("command", "dotnet build")])),
            step("git_commit", input(&[("message", "keep the notes")])),
        ];
        r.call("batch_execute", batch(operations), Extra::default())
            .await;

        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 1);
        r.run.close().await;
    });
}

/// What a chain runs its steps on. A case's `plannedOperations` tool runs as the one stand-in
/// of `file_delete`, so a run of the chain counts once: at its writing step.
struct Steps(Rc<Cell<usize>>);

impl ToolRegistry for Steps {
    fn has(&self, _: &JsString) -> bool {
        true
    }
    fn get(&self, _: &JsString) -> Option<Rc<dyn ITool>> {
        None
    }
    fn get_metadata(&self, _: &JsString) -> Option<RegistryMetadata> {
        None
    }
    fn register_or_update(&self, _: Rc<dyn ITool>, _: CompositeMetadata) -> Result<(), AppError> {
        Ok(())
    }
    fn unregister(&self, _: &JsString) -> bool {
        false
    }
    fn execute(
        &self,
        name: &JsString,
        _: Object,
        _: ToolContext,
    ) -> LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        if name == "file_write" {
            self.0.set(self.0.get() + 1);
        }
        Box::pin(std::future::ready(Ok(ToolExecutionResult {
            content: "deleted".into(),
            is_error: None,
            metadata: None,
        })))
    }
}

struct NoEvents;

impl sb_rt::Emit<LearningEvent> for NoEvents {
    fn emit(&self, _: &LearningEvent) {}
}

/// A tool with `plannedOperations`: a synthesized chain whose plan is these steps with these
/// fixed inputs.
fn chain(r: &Gate, name: &str, steps: &[(&str, &[(&str, &str)])]) -> Rc<dyn ITool> {
    let mappings = steps
        .iter()
        .enumerate()
        .flat_map(|(at, (_, given))| {
            given.iter().map(move |(key, value)| ChainStepMapping {
                step_index: at as f64,
                parameter_name: (*key).into(),
                source: ParameterSource::Constant,
                source_key: None,
                default_value: Some(Value::from(*value)),
            })
        })
        .collect();
    let composite = CompositeTool::new(
        CompositeToolMetadata {
            name: name.into(),
            description: name.into(),
            input_schema: Object::new(),
            chain_metadata: AnyChainMetadata::V1(Rc::new(ChainMetadata {
                tool_sequence: steps.iter().map(|(tool, _)| (*tool).into()).collect(),
                parameter_mappings: mappings,
                success_rate: 1.0,
                occurrences: 3.0,
                source_trajectory_ids: None,
                description: None,
            })),
            resilience_config: None,
        },
        Rc::new(Steps(r.deletes.clone())),
        Rc::new(NoEvents),
    );
    Rc::new(composite)
}

#[test]
fn does_not_judge_a_read_named_in_a_batch_or_a_chain() {
    run(async {
        let r = gate(GateOptions::default());
        let mut read = r.delete_copy("file_read");
        read.declared_read_only = None;
        r.add(Rc::new(read));
        r.holds(&["batch_execute", "file_write"]);
        let reading = vec![step("file_read", path_of("notes/a.txt"))];
        r.call("batch_execute", batch(reading), Extra::default())
            .await;
        let copy = chain(
            &r,
            "notes_copy",
            &[
                ("file_read", &[("path", "notes/a.txt")]),
                (
                    "file_write",
                    &[("path", "notes/copy.txt"), ("content", "after")],
                ),
            ],
        );
        r.call_with(copy, input(&[]), Extra::default()).await;

        assert_eq!(r.asked(), 0);
        assert_eq!(r.deletes.get(), 2);
        r.run.close().await;
    });
}

#[test]
fn asks_once_about_a_batch_with_steps_it_would_ask_about() {
    run(async {
        let r = gate(GateOptions::default());
        r.holds(&["batch_execute", "file_edit", "file_delete"]);
        let operations = ["a", "b"]
            .map(|id| step("file_delete", path_of(&format!("notes/{id}.txt"))))
            .to_vec();
        r.call("batch_execute", batch(operations), Extra::default())
            .await;

        assert_eq!(r.asked(), 1);
        r.run.close().await;
    });
}

#[test]
fn judges_a_chain_by_its_steps_as_it_does_a_batch() {
    run(async {
        let r = gate(GateOptions::default());
        r.holds(&["file_write"]);
        let adding = |name: &str, path: &str| {
            chain(
                &r,
                name,
                &[("file_write", &[("path", path), ("content", "after")])],
            )
        };
        r.call_with(
            adding("notes_add", "notes/new.txt"),
            input(&[]),
            Extra::default(),
        )
        .await;
        assert_eq!(r.asked(), 0);
        r.call_with(
            adding("notes_replace", "notes/a.txt"),
            input(&[]),
            Extra::default(),
        )
        .await;
        assert_eq!(r.asked(), 1);
        r.run.close().await;
    });
}
