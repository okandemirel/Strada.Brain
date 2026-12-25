//! `agents/tools/strada/mediator-create.test.ts`. The original mocks the path guard; here the
//! real guard and identifier checks answer, and they refuse every input the original made them
//! refuse.

#![allow(clippy::unwrap_used)]

mod common;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::mediator_create::MediatorCreateTool;

fn run(root: &TempDir, input: &str) -> ToolExecutionResult {
    common::execute(MediatorCreateTool, input, common::context(&root.path())).unwrap()
}

fn has(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
}

#[test]
fn creates_mediator_with_bindings() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"EnemyMediator","view_type":"EnemyView","path":"Assets/Med.cs","namespace":"Game.Combat","bindings":[{"component":"Health","property":"Current","property_type":"float","view_method":"UpdateHealth"}]}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &common::content(&result),
        &["Mediator 'EnemyMediator' created", "Bindings: 1"],
    );
    has(
        &common::read(&root.path(), "Assets/Med.cs"),
        &[
            "class EnemyMediator : EntityMediator<EnemyView>",
            "Bind<Health, float>",
        ],
    );
}

#[test]
fn creates_mediator_without_bindings() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"PlayerMediator","view_type":"PlayerView","path":"Assets/Med.cs","namespace":"Game"}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &common::read(&root.path(), "Assets/Med.cs"),
        &["Add component bindings here"],
    );
    has(&common::content(&result), &["No bindings configured"]);
}

#[test]
fn returns_error_for_invalid_binding_identifier() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"M","view_type":"V","path":"x.cs","namespace":"N","bindings":[{"component":"bad;","property":"x","property_type":"int","view_method":"Do"}]}"#,
    );
    assert_eq!(result.is_error, Some(true));
    has(
        &common::content(&result),
        &["invalid component name 'bad;'"],
    );
}

#[test]
fn returns_error_in_read_only_mode() {
    let context = ToolContext {
        read_only: true,
        ..common::context("/test/project")
    };
    let result = common::execute(
        MediatorCreateTool,
        r#"{"name":"M","view_type":"V","path":"x","namespace":"N"}"#,
        context,
    )
    .unwrap();
    assert_eq!(result.is_error, Some(true));
}

#[test]
fn returns_error_when_required_params_missing() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"","view_type":"","path":"","namespace":""}"#,
    );
    assert_eq!(result.is_error, Some(true));
    has(&common::content(&result), &["required"]);
}
