//! `agents/tools/strada/component-create.test.ts`. The original mocks the path guard; here the
//! real guard and identifier checks answer, and they refuse every input the original made them
//! refuse.

#![allow(clippy::unwrap_used)]

mod common;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::component_create::ComponentCreateTool;

fn run(root: &TempDir, input: &str) -> ToolExecutionResult {
    common::execute(ComponentCreateTool, input, common::context(&root.path())).unwrap()
}

fn has(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
}

fn refused(result: &ToolExecutionResult, part: &str) {
    assert_eq!(result.is_error, Some(true), "{}", common::content(result));
    has(&common::content(result), &[part]);
}

#[test]
fn creates_a_valid_component_with_struct_layout() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"Health","path":"Assets/Components/Health.cs","namespace":"Game.Combat","fields":[{"name":"Current","type":"float"},{"name":"Max","type":"float"}]}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &common::content(&result),
        &["Component 'HealthComponent' created"],
    );
    has(
        &common::read(&root.path(), "Assets/Components/Health.cs"),
        &[
            "using System.Runtime.InteropServices;",
            "using Strada.Core.ECS;",
            "[StructLayout(LayoutKind.Sequential)]",
            "public struct HealthComponent : IComponent",
            "public float Current;",
            "public float Max;",
        ],
    );
}

#[test]
fn includes_unity_mathematics_for_math_types() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"Velocity","path":"Assets/Vel.cs","namespace":"Game","fields":[{"name":"Value","type":"float3"}]}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &common::read(&root.path(), "Assets/Vel.cs"),
        &["using Unity.Mathematics;"],
    );
}

#[test]
fn returns_error_in_read_only_mode() {
    let context = ToolContext {
        read_only: true,
        ..common::context("/test/project")
    };
    let result = common::execute(
        ComponentCreateTool,
        r#"{"name":"A","path":"x","namespace":"Y","fields":[]}"#,
        context,
    )
    .unwrap();
    refused(&result, "read-only");
}

#[test]
fn returns_error_for_invalid_name() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"123Bad","path":"x.cs","namespace":"Y","fields":[]}"#,
    );
    refused(&result, "invalid component name");
}

#[test]
fn returns_error_for_invalid_field_type() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"Health","path":"x.cs","namespace":"Y","fields":[{"name":"Val","type":"bad;inject"}]}"#,
    );
    refused(&result, "invalid field type");
}

#[test]
fn returns_error_for_invalid_default_value() {
    let root = TempDir::new().unwrap();
    let result = run(
        &root,
        r#"{"name":"Health","path":"x.cs","namespace":"Y","fields":[{"name":"Val","type":"float","default_value":"0; System.Exec()"}]}"#,
    );
    refused(&result, "invalid default value");
}

#[test]
fn returns_error_when_required_params_missing() {
    let root = TempDir::new().unwrap();
    let result = run(&root, r#"{"name":"","path":"","namespace":""}"#);
    refused(&result, "required");
}
