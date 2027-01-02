//! A call whose arguments the model wrote as `null`: `JSON.parse` passes it on, and the first
//! read of a field is the error the model is told. Texts and counts are the original's.

#![allow(clippy::unwrap_used)]

mod ag2_gates_support;
mod common;

use std::rc::Rc;

use ag2_gates_support::{
    Mock, background, call, content, held, host, host_with, interactive, is_error, one, run,
};
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::{ITool, namespace_runtime_tool};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value, stringify};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions;

fn told(key: &str) -> String {
    format!("Tool execution failed: Cannot read properties of null (reading '{key}')")
}

#[test]
fn the_write_review_and_the_plan_review_fail_at_their_first_read() {
    run(async {
        for (tool, key) in [
            ("file_write", "path"),
            ("file_delete", "path"),
            ("file_rename", "old_path"),
            ("shell_exec", "command"),
            ("git_commit", "message"),
            ("batch_execute", "operations"),
            ("show_plan", "summary"),
        ] {
            let mock = Mock::answering(tool, "ran");
            let h = host(&[&mock]);
            let result = one(&h.orch, "chat", tool, Value::Null, interactive()).await;
            assert_eq!(content(&result), told(key), "{tool}");
            assert!(is_error(&result), "{tool}");
            assert_eq!(mock.calls(), 0, "{tool}");
        }
    });
}

/// A tool of a skill, whose JavaScript is what answers `null`.
struct OfASkill(Rc<Mock>);

#[async_trait::async_trait(?Send)]
impl IToolBase for OfASkill {
    fn name(&self) -> String {
        self.0.name()
    }
    fn description(&self) -> String {
        self.0.description()
    }
    fn input_schema(&self) -> Object {
        self.0.input_schema()
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.0.execute(input, context).await
    }
}

impl ITool for OfASkill {
    fn execute_raw(
        &self,
        input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        let input = input.clone();
        Some(Box::pin(async move {
            if matches!(input, Value::Null) {
                return Err(AppError::new(
                    "Cannot read properties of null (reading 'title')",
                ));
            }
            Ok(ToolExecutionResult {
                content: format!("given {}", stringify(&input).unwrap()).into(),
                is_error: None,
                metadata: None,
            })
        }))
    }
}

#[test]
fn the_tool_of_a_skill_is_handed_the_null_itself() {
    run(async {
        let mock = Mock::answering("note", "ran");
        let tool = namespace_runtime_tool(Rc::new(OfASkill(mock.clone())), "skill_demo_note");
        let h = host_with(vec![tool], "/tmp/test-project", |_| {});
        let result = one(
            &h.orch,
            "chat",
            "skill_demo_note",
            Value::Null,
            interactive(),
        )
        .await;
        assert_eq!(content(&result), told("title"));
        assert!(is_error(&result));
        assert_eq!(mock.calls(), 0);
        // A list reaches the tool as it is.
        let list = Value::Array(Vec::new());
        let result = one(&h.orch, "chat", "skill_demo_note", list, interactive()).await;
        assert!(!is_error(&result), "{}", content(&result));
        assert_eq!(content(&result), "given []");
        assert_eq!(mock.calls(), 0);
    });
}

#[test]
fn a_list_or_a_scalar_has_no_field_and_is_refused_by_the_review() {
    run(async {
        for input in [
            Value::Array(Vec::new()),
            Value::from("x"),
            Value::Number(7.0),
        ] {
            let mock = Mock::answering("file_write", "ran");
            let h = host(&[&mock]);
            let result = one(&h.orch, "chat", "file_write", input, interactive()).await;
            assert!(content(&result).contains("target path is missing"));
        }
    });
}

#[test]
fn a_file_read_the_vault_may_answer_fails_before_the_tool() {
    run(async {
        let read = Mock::answering("file_read", "ran");
        let h = host_with(held(&[&read]), "/tmp/test-project", |options| {
            options.vault_registry = Some(VaultRegistry::new());
        });
        let result = one(&h.orch, "chat", "file_read", Value::Null, interactive()).await;
        assert_eq!(content(&result), told("path"));
        assert!(is_error(&result));
        assert_eq!(read.calls(), 0);
    });
}

#[test]
fn in_the_background_the_question_review_fails_at_its_first_read() {
    run(async {
        let ask = Mock::answering("ask_user", "ran");
        let h = host(&[&ask]);
        let result = one(&h.orch, "chat", "ask_user", Value::Null, background()).await;
        assert_eq!(content(&result), told("question"));
        assert_eq!(ask.calls(), 0);
    });
}

#[test]
fn a_batch_with_such_a_call_has_no_progress_signal() {
    run(async {
        let h = host(&[]);
        let calls = [call("c1", "file_read", Value::Null)];
        let error = h.orch.batch_progress_for_tests(&calls).unwrap_err();
        assert_eq!(
            error.message,
            "Cannot read properties of null (reading 'path')"
        );
        let calls = [call("c1", "file_read", Value::from("x"))];
        assert!(h.orch.batch_progress_for_tests(&calls).is_ok());
    });
}

#[test]
fn the_clarification_review_fails_at_its_first_read() {
    run(async {
        let ask = Mock::answering("ask_user", "ran");
        let h = host(&[&ask]);
        let options = ToolExecutionOptions {
            task_prompt: Some("Fix the build".into()),
            identity_key: Some("person".to_owned()),
            agent_state: Some(create_initial_state("Fix the build".into())),
            ..interactive()
        };
        let result = one(&h.orch, "chat", "ask_user", Value::Null, options).await;
        assert_eq!(content(&result), told("question"));
        assert_eq!(ask.calls(), 0);
    });
}
