//! `agents/tools/dynamic/create-skill.ts`: writes a `SKILL.md` for future sessions.

use sb_js::json::truthy;
use std::future::ready;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, SkillStatus, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString, path, template_string, trim_units};
use sb_rt::start;

use super::types::DynamicSkillSpec;
use crate::skills::bundled::common::{concat, fail, join_with, ok, schema, thrown};
use crate::skills::skill_import_scan::cwd;
use crate::skills::trust::approval::approve_workspace_skill_injection;
use crate::skills::{World, make_dirs_async, write_text};

/// How deep an array may nest before JavaScript's stack gives out in `String()`.
const MAX_DEPTH: usize = 3126;
const MAX_CONTENT_LENGTH: usize = 50_000;
const PREVIEW_LENGTH: i64 = 200;

/// `String(value)`, with the lone surrogates of a string kept.
fn text_of(value: &Value) -> Result<JsString, AppError> {
    fn text(value: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
        match value {
            Value::String(s) => Ok(s.clone()),
            Value::Array(items) => depth.enter(|depth| {
                let mut parts = Vec::with_capacity(items.len());
                for item in items {
                    parts.push(match item {
                        Value::Undefined | Value::Null => JsString::new(),
                        item => text(item, depth)?,
                    });
                }
                Ok::<_, JsError>(join_with(&parts, ","))
            })?,
            other => template_string(other, depth).map(|s| JsString::from(s.as_str())),
        }
    }
    text(value, &mut DepthGuard::new(MAX_DEPTH)).map_err(thrown)
}

/// `String(input[name] ?? fallback).trim()`.
fn trimmed_member(input: &Object, name: &str, fallback: &str) -> Result<JsString, AppError> {
    let text = match input.get(name) {
        None | Some(Value::Undefined | Value::Null) => JsString::from(fallback),
        Some(value) => text_of(value)?,
    };
    Ok(JsString::from_units(trim_units(text.units()).to_vec()))
}

fn not_a_function(what: &str) -> AppError {
    thrown(JsError {
        kind: ErrorKind::TypeError,
        message: format!("{what} is not a function"),
    })
}

/// A frontmatter scalar as a double-quoted string the parser reads back verbatim: quotes are
/// dropped and newlines folded.
fn quote_scalar(value: &JsString) -> JsString {
    let mut out = Vec::with_capacity(value.len() + 2);
    out.push(u16::from(b'"'));
    for &unit in value.units() {
        if unit == u16::from(b'"') {
            continue;
        }
        if unit == u16::from(b'\n') {
            if out.last() == Some(&u16::from(b'\r')) {
                out.pop();
            }
            out.push(u16::from(b' '));
        } else {
            out.push(unit);
        }
    }
    out.push(u16::from(b'"'));
    JsString::from_units(out)
}

/// `spec.capabilities?.length` and, where that is truthy, `spec.capabilities.join(", ")`.
fn capability_list(capabilities: Option<&Value>) -> Result<Option<JsString>, AppError> {
    let joinable = match capabilities {
        Some(Value::Array(items)) if !items.is_empty() => {
            let mut parts = Vec::with_capacity(items.len());
            for item in items {
                parts.push(match item {
                    Value::Undefined | Value::Null => JsString::new(),
                    item => text_of(item)?,
                });
            }
            return Ok(Some(join_with(&parts, ", ")));
        }
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Object(o)) => o.get("length").is_some_and(truthy),
        _ => false,
    };
    if joinable {
        Err(not_a_function("spec.capabilities.join"))
    } else {
        Ok(None)
    }
}

/// The text of the `SKILL.md`.
fn skill_markdown(spec: &DynamicSkillSpec) -> Result<JsString, AppError> {
    let line = |key: &str, value: &JsString| concat(&[&format!("{key}: ").as_str().into(), value]);
    // Every free-text scalar is quoted so the parser returns the string that was given.
    let mut lines = vec![
        JsString::from("---"),
        line("name", &spec.name),
        line("version", &quote_scalar(&spec.version)),
        line("description", &quote_scalar(&spec.description)),
    ];
    if let Some(author) = spec.author.as_ref().filter(|a| truthy(a)) {
        // `value.replace(…)` of something that is no text.
        let Value::String(author) = author else {
            return Err(not_a_function("value.replace"));
        };
        lines.push(line("author", &quote_scalar(author)));
    }
    if let Some(list) = capability_list(spec.capabilities.as_ref())? {
        lines.push(concat(&[&"capabilities: [".into(), &list, &"]".into()]));
    }
    if let Some(inject) = spec.inject {
        lines.push(line("inject", &inject.into()));
    }
    if let Some(triggers) = spec.triggers.as_ref().filter(|t| !t.is_empty()) {
        let quoted: Vec<JsString> = triggers.iter().map(quote_scalar).collect();
        lines.push(concat(&[
            &"triggers: [".into(),
            &join_with(&quoted, ", "),
            &"]".into(),
        ]));
    }
    lines.push("---".into());

    Ok(concat(&[
        &join_with(&lines, "\n"),
        &"\n\n".into(),
        &spec.content,
        &"\n".into(),
    ]))
}

pub struct CreateSkillTool {
    /// Where the approval of an `inject: always` skill is recorded.
    world: World,
}

impl CreateSkillTool {
    pub fn new(world: World) -> Self {
        Self { world }
    }

    /// What the loader made of the file just written.
    async fn hot_load(context: &ToolContext, name: &JsString, skills_dir: &str) -> JsString {
        let Some(on_skill_created) = context.on_skill_created.clone() else {
            return "This skill will be discovered automatically in future sessions.".into();
        };
        let verdict = start(on_skill_created(skills_dir.to_owned())).await;
        let text = match verdict {
            Ok(None) => "Hot-load did NOT register the skill: the loader could not read the SKILL.md just written. \
                It is on disk and discovery will retry at the next session start."
                .to_owned(),
            Ok(Some(entry)) if path::resolve(&[&entry.path], cwd) != skills_dir => format!(
                "Hot-load did NOT load this skill: a skill named '{}' is already loaded from {} \
                 (status: {}) and the session keeps that one. The new file is on disk only — \
                 choose another name, or remove the existing skill first.",
                name.to_string_lossy(),
                entry.path,
                entry.status.as_str()
            ),
            Ok(Some(entry)) if entry.status == SkillStatus::Active => {
                // The tools this run now holds, not what the directory carries.
                let names: Vec<String> = entry
                    .tools
                    .iter()
                    .flatten()
                    .map(|tool| tool.name())
                    .collect();
                let callable = if names.is_empty() {
                    String::new()
                } else {
                    format!(
                        " Its tools can be called now, directly or in batch_execute: {}.",
                        names.join(", ")
                    )
                };
                format!(
                    "The skill has been hot-loaded and is available in the current session.{callable}"
                )
            }
            Ok(Some(entry)) => {
                let reason = entry
                    .gate_reason
                    .filter(|reason| !reason.is_empty())
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default();
                format!(
                    "Hot-load registered the skill with status '{}'{reason} — it is NOT available in this session.",
                    entry.status.as_str()
                )
            }
            Err(error) => format!(
                "Hot-load failed: {}. The skill is on disk and discovery will retry at the next session start.",
                error.message
            ),
        };
        text.as_str().into()
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for CreateSkillTool {
    fn name(&self) -> String {
        "create_skill".to_owned()
    }

    fn description(&self) -> String {
        "Create a new skill (SKILL.md) in the workspace skills directory. Its body reaches a future task's prompt only when that task names the skill or one of its `triggers` (frontmatter; `inject: always` forces it). Use this for reusable know-how, not for a plan of the task you are on — that plan would otherwise ride every later task.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"name":{"type":"string","description":"Skill name (lowercase, alphanumeric with hyphens). Used as the directory name."},"version":{"type":"string","description":"Semantic version (e.g. '1.0.0')."},"description":{"type":"string","description":"What this skill provides."},"content":{"type":"string","description":"The skill's body content (markdown). This is the knowledge/instructions that will be available when the skill is loaded."},"inject":{"type":"string","enum":["always","on-mention"],"description":"\"always\" puts the body in every future prompt; \"on-mention\" (default) only when a task names the skill or a trigger."},"triggers":{"type":"array","items":{"type":"string"},"description":"Words in a task that pull this skill into the prompt (e.g. [\"deploy\", \"release\"])."},"author":{"type":"string","description":"Optional author name."},"capabilities":{"type":"array","items":{"type":"string"},"description":"Optional capability tags."}},"required":["name","version","description","content"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        // Skill creation writes to disk.
        if context.read_only {
            return Ok(fail(
                "Skill creation is blocked in read-only mode (writes to disk).",
            ));
        }

        let spec = DynamicSkillSpec {
            name: trimmed_member(&input, "name", "")?,
            version: trimmed_member(&input, "version", "1.0.0")?,
            description: trimmed_member(&input, "description", "")?,
            content: trimmed_member(&input, "content", "")?,
            author: input.get("author").cloned(),
            capabilities: input.get("capabilities").cloned(),
            inject: match input.get("inject") {
                Some(Value::String(s)) if *s == "always" => Some("always"),
                Some(Value::String(s)) if *s == "on-mention" => Some("on-mention"),
                _ => None,
            },
            triggers: match input.get("triggers") {
                Some(Value::Array(items)) => Some(
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|t| !trim_units(t.units()).is_empty())
                        .cloned()
                        .collect(),
                ),
                _ => None,
            },
        };

        if spec.name.is_empty() {
            return Ok(fail("Error: skill name is required."));
        }
        // `^[a-z][a-z0-9-]*$`
        let name = spec.name.to_utf8().filter(|name| {
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        });
        let Some(name) = name else {
            return Ok(fail(
                "Error: skill name must start with a letter and contain only [a-z0-9-].",
            ));
        };
        if spec.description.is_empty() {
            return Ok(fail("Error: skill description is required."));
        }
        if spec.content.is_empty() {
            return Ok(fail("Error: skill content is required."));
        }
        if spec.content.len() > MAX_CONTENT_LENGTH {
            return Ok(fail("Error: skill content exceeds 50,000 character limit."));
        }

        let skill_md = skill_markdown(&spec)?;

        // The workspace's skills folder; the name holds no separator.
        let skills_dir = path::resolve(&[&context.project_path, "skills", &name], cwd);
        let file_path = path::join(&[&skills_dir, "SKILL.md"]);

        // `access`: libuv on Windows asks for the attributes of the path itself, so a link that
        // leads nowhere, or to itself, exists there.
        let found = if cfg!(windows) {
            std::fs::symlink_metadata(&file_path)
        } else {
            std::fs::metadata(&file_path)
        };
        let exists = ready(found).await.is_ok();
        if exists {
            return Ok(fail(format!(
                "Skill '{name}' already exists at {file_path}. Remove it first to replace."
            )));
        }

        let written = match ready(make_dirs_async(&skills_dir)).await {
            Ok(()) => ready(write_text(&file_path, &skill_md.to_string_lossy())).await,
            Err(error) => Err(error),
        };
        if let Err(error) = written {
            return Ok(fail(format!("Failed to write skill: {error}")));
        }

        // A workspace skill's `inject: always` is honoured only once it is approved for the
        // project. This one was written on request, so the approval is recorded now.
        let mut inject_note = String::new();
        if spec.inject == Some("always")
            && let Err(error) = start(approve_workspace_skill_injection(
                self.world.clone(),
                context.project_path.clone(),
                skills_dir.clone(),
                None,
            ))
            .await
        {
            inject_note = format!(
                "\n\ninject: always is NOT active ({error}); the body is included only when a task names the skill or one of its triggers."
            );
        }

        // Report what the loader actually holds.
        let outcome = Self::hot_load(&context, &spec.name, &skills_dir).await;

        let preview = if spec.content.len() > PREVIEW_LENGTH as usize {
            concat(&[&spec.content.slice(0, Some(PREVIEW_LENGTH)), &"...".into()])
        } else {
            spec.content.clone()
        };

        Ok(ok(concat(&[
            &format!("Skill '{name}' created at {file_path}\n\n")
                .as_str()
                .into(),
            &outcome,
            &format!("{inject_note}\n\nSkill content preview (first 200 chars):\n")
                .as_str()
                .into(),
            &preview,
        ])))
    }
}

impl ITool for CreateSkillTool {}
