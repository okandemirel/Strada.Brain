//! `component-create.ts`.

use std::sync::LazyLock;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_rt::start;
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};
use sb_workspace::agents::multi::lease_code_index::{
    FILE_TOOL_INDEX_WAIT_MS, index_run_file_changes,
};

use super::generated_file::{Outcome, already_exists, create_generated_file, not_cs_file};
use super::input::{
    array, failed, given, is_identifier, is_type, iterate, join, js, matches, name_value, property,
    schema, string_of, string_or_empty, succeeded, text, thrown, truthy, type_error,
};
use super::namespaces::namespace_of;

/// Strict allowlist: only literal numbers, bools, simple identifiers, strings.
static SAFE_DEFAULT: LazyLock<Result<RegExp, sb_js::JsError>> = LazyLock::new(|| {
    RegExp::from_str(
        r#"^-?\d+(\.\d+)?f?$|^true$|^false$|^"[^"\\]*"$|^'[^'\\]'$|^[\w.]+$"#,
        "",
    )
});

const MATH_TYPES: [&str; 8] = [
    "float2",
    "float3",
    "float4",
    "quaternion",
    "int2",
    "int3",
    "float4x4",
    "float3x3",
];

/// `strada_create_component`.
#[derive(Clone, Copy, Default)]
pub struct ComponentCreateTool;

#[async_trait(?Send)]
impl IToolBase for ComponentCreateTool {
    fn name(&self) -> String {
        "strada_create_component".to_owned()
    }

    fn description(&self) -> String {
        include_str!("texts/component.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(include_str!("texts/component.schema.json"))
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed(
                "Error: component creation is disabled in read-only mode",
            ));
        }

        let raw_name = string_or_empty(&input, "name")?;
        let name = with_suffix(&raw_name, "Component");
        let rel_path = string_or_empty(&input, "path")?;
        let namespace = string_or_empty(&input, "namespace")?;
        let fields = given(&input, "fields")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));

        if rel_path.is_empty() || namespace.is_empty() {
            return Ok(failed("Error: name, path, and namespace are required"));
        }
        if let Some(not_cs) = not_cs_file("component", &rel_path, &name) {
            return Ok(failed(not_cs));
        }

        // Validate C# identifiers to prevent code injection.
        if !is_identifier(&name_value(&name), false)? {
            return Ok(failed("Error: invalid component name"));
        }
        if !is_identifier(&name_value(&namespace), true)? {
            return Ok(failed("Error: invalid namespace"));
        }
        for field in iterate(&fields, "fields")? {
            let field_name = property(&field, "name")?;
            if !is_identifier(&field_name, false)? {
                return Ok(failed(text(&[
                    &js("Error: invalid field name '"),
                    &string_of(&field_name)?,
                    &js("'"),
                ])));
            }
            let field_type = property(&field, "type")?;
            if !is_type(&field_type)? {
                return Ok(failed(text(&[
                    &js("Error: invalid field type '"),
                    &string_of(&field_type)?,
                    &js("'"),
                ])));
            }
            let default = property(&field, "default_value")?;
            if truthy(&default) {
                let safe = SAFE_DEFAULT.as_ref().map_err(|e| thrown(e.clone()))?;
                if !matches(safe, &string_of(&default)?)? {
                    return Ok(failed("Error: invalid default value"));
                }
            }
        }

        let project = context.project_path.clone();
        let asked = rel_path.to_string_lossy();
        let path_check = {
            let project = project.clone();
            start(async move {
                let options = ValidatePathOptions {
                    write: true,
                    allow_missing_parents: true,
                };
                validate_path(&project, &asked, options).await
            })
            .await
            .map_err(thrown)?
        };
        if !path_check.valid {
            let error = path_check.error.unwrap_or_default();
            return Ok(failed(js(format!("Error: {error}"))));
        }

        // Determine if we need Unity.Mathematics.
        let mut needs_math = false;
        for field in array(&fields, "fields", "some")? {
            let found = property(field, "type")?;
            let Value::String(field_type) = &found else {
                return Err(type_error("f.type.toLowerCase is not a function"));
            };
            let lower = sb_js::to_lower_case(&field_type.to_string_lossy());
            if MATH_TYPES.contains(&lower.as_str()) {
                needs_math = true;
                break;
            }
        }

        // Generate component code.
        let mut field_lines = Vec::new();
        let mut listed = Vec::new();
        for field in array(&fields, "fields", "map")? {
            let default = property(field, "default_value")?;
            let default = if truthy(&default) {
                text(&[&js(" = "), &string_of(&default)?])
            } else {
                JsString::new()
            };
            let field_type = string_of(&property(field, "type")?)?;
            let field_name = string_of(&property(field, "name")?)?;
            field_lines.push(text(&[
                &js("        public "),
                &field_type,
                &js(" "),
                &field_name,
                &default,
                &js(";"),
            ]));
            listed.push(text(&[&js("  "), &field_type, &js(" "), &field_name]));
        }

        let ecs = namespace_of("ecs")?;
        let mut usings = vec![
            "using System.Runtime.InteropServices;".to_owned(),
            format!("using {ecs};"),
        ];
        if needs_math {
            usings.push("using Unity.Mathematics;".to_owned());
        }

        let code = text(&[
            &js(usings.join("\n")),
            &js("\n\nnamespace "),
            &namespace,
            &js("\n{\n    [StructLayout(LayoutKind.Sequential)]\n    public struct "),
            &name,
            &js(" : IComponent\n    {\n"),
            &join(&field_lines, "\n"),
            &js("\n    }\n}\n"),
        ]);

        let full_path = path_check.full_path;
        let written = start(create_generated_file(
            project.clone(),
            full_path.clone(),
            code.to_string_lossy(),
        ))
        .await;
        Ok(match written {
            Ok(Outcome::Kept) => failed(already_exists("component", &rel_path)),
            Err(_) => failed("Error: could not create component"),
            Ok(Outcome::Created) => {
                start(index_run_file_changes(
                    project,
                    vec![full_path],
                    FILE_TOOL_INDEX_WAIT_MS,
                ))
                .await;
                let mut lines = vec![
                    text(&[&js("Component '"), &name, &js("' created at: "), &rel_path]),
                    js(""),
                    js("Fields:"),
                ];
                lines.extend(listed);
                lines.push(js(""));
                lines.push(text(&[
                    &js("Next: Add to entities via EntityManager.AddComponent<"),
                    &name,
                    &js(">(entity, new "),
                    &name,
                    &js(" { ... })"),
                ]));
                succeeded(join(&lines, "\n"))
            }
        })
    }
}

impl ITool for ComponentCreateTool {}

/// `raw.endsWith(suffix) ? raw : raw + suffix`.
pub(super) fn with_suffix(raw: &JsString, suffix: &str) -> JsString {
    let suffix = js(suffix);
    if raw.units().ends_with(suffix.units()) {
        raw.clone()
    } else {
        text(&[raw, &suffix])
    }
}
