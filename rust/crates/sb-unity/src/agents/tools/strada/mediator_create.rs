//! `mediator-create.ts`.

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::start;
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};
use sb_workspace::agents::multi::lease_code_index::{
    FILE_TOOL_INDEX_WAIT_MS, index_run_file_changes,
};

use super::component_create::with_suffix;
use super::generated_file::{Outcome, already_exists, create_generated_file, not_cs_file};
use super::input::{
    array, failed, given, is_identifier, is_type, iterate, join, js, length, name_value, property,
    schema, string_of, string_or_empty, succeeded, text, thrown,
};
use super::namespaces::namespace_of;

/// `strada_create_mediator`.
#[derive(Clone, Copy, Default)]
pub struct MediatorCreateTool;

fn quoted(what: &str, value: &Value) -> Result<ToolExecutionResult, AppError> {
    Ok(failed(text(&[
        &js(format!("Error: invalid {what} '")),
        &string_of(value)?,
        &js("'"),
    ])))
}

#[async_trait(?Send)]
impl IToolBase for MediatorCreateTool {
    fn name(&self) -> String {
        "strada_create_mediator".to_owned()
    }

    fn description(&self) -> String {
        include_str!("texts/mediator.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(include_str!("texts/mediator.schema.json"))
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed(
                "Error: mediator creation is disabled in read-only mode",
            ));
        }

        let raw_name = string_or_empty(&input, "name")?;
        let name = with_suffix(&raw_name, "Mediator");
        let view_type = string_or_empty(&input, "view_type")?;
        let rel_path = string_or_empty(&input, "path")?;
        let namespace = string_or_empty(&input, "namespace")?;
        let bindings = given(&input, "bindings")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));

        if view_type.is_empty() || rel_path.is_empty() || namespace.is_empty() {
            return Ok(failed(
                "Error: name, view_type, path, and namespace are required",
            ));
        }
        if let Some(not_cs) = not_cs_file("mediator", &rel_path, &name) {
            return Ok(failed(not_cs));
        }

        // Validate C# identifiers to prevent code injection.
        if !is_identifier(&name_value(&name), false)? {
            return Ok(failed("Error: invalid mediator name"));
        }
        if !is_identifier(&name_value(&view_type), false)? {
            return Ok(failed("Error: invalid view type name"));
        }
        if !is_identifier(&name_value(&namespace), true)? {
            return Ok(failed("Error: invalid namespace"));
        }
        for binding in iterate(&bindings, "bindings")? {
            let component = property(&binding, "component")?;
            if !is_identifier(&component, false)? {
                return quoted("component name", &component);
            }
            let member = property(&binding, "property")?;
            if !is_identifier(&member, false)? {
                return quoted("property name", &member);
            }
            let member_type = property(&binding, "property_type")?;
            if !is_type(&member_type)? {
                return quoted("property type", &member_type);
            }
            let method = property(&binding, "view_method")?;
            if !is_identifier(&method, false)? {
                return quoted("view method name", &method);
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

        // Generate binding code.
        let mut blocks = Vec::new();
        let mut listed = Vec::new();
        for binding in array(&bindings, "bindings", "map")? {
            let of = |key: &str| string_of(&property(binding, key)?);
            let component = of("component")?;
            let property_type = of("property_type")?;
            let member = of("property")?;
            let method = of("view_method")?;
            blocks.push(text(&[
                &js("            Bind<"),
                &component,
                &js(", "),
                &property_type,
                &js(">(\n                c => c."),
                &member,
                &js(",\n                value => View."),
                &method,
                &js("(value));"),
            ]));
            listed.push(text(&[
                &js("  "),
                &component,
                &js("."),
                &member,
                &js(" -> View."),
                &method,
                &js("()"),
            ]));
        }
        let mut binding_lines = join(&blocks, "\n\n");
        if binding_lines.is_empty() {
            binding_lines = js("            // Add component bindings here");
        }

        let code = text(&[
            &js(format!(
                "using {};\nusing {};\n\nnamespace ",
                namespace_of("sync")?,
                namespace_of("ecs")?
            )),
            &namespace,
            &js("\n{\n    public class "),
            &name,
            &js(" : EntityMediator<"),
            &view_type,
            &js(">\n    {\n        protected override void OnBind()\n        {\n"),
            &binding_lines,
            &js(
                "\n        }\n\n        protected override void OnUnbind()\n        {\n            \
                 // Cleanup if needed\n        }\n\n    }\n}\n",
            ),
        ]);

        let full_path = path_check.full_path;
        let written = start(create_generated_file(
            project.clone(),
            full_path.clone(),
            code.to_string_lossy(),
        ))
        .await;
        Ok(match written {
            Ok(Outcome::Kept) => failed(already_exists("mediator", &rel_path)),
            Err(_) => failed("Error: could not create mediator"),
            Ok(Outcome::Created) => {
                start(index_run_file_changes(
                    project,
                    vec![full_path],
                    FILE_TOOL_INDEX_WAIT_MS,
                ))
                .await;
                let count = match length(&bindings) {
                    super::input::Length::Own(n) => n,
                    super::input::Length::Other(_) => 0,
                };
                let summary: JsString = if count > 0 {
                    text(&[&js("Bindings:\n"), &join(&listed, "\n")])
                } else {
                    js("No bindings configured. Add them in OnBind().")
                };
                succeeded(join(
                    &[
                        text(&[&js("Mediator '"), &name, &js("' created at: "), &rel_path]),
                        text(&[&js("  View: "), &view_type]),
                        js(format!("  Bindings: {count}")),
                        js(""),
                        summary,
                    ],
                    "\n",
                ))
            }
        })
    }
}

impl ITool for MediatorCreateTool {}
