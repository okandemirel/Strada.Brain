//! `StradaMcpToolAdapter`: a Strada.MCP tool as a tool of this program.

pub(crate) use sb_js::json::truthy;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value, parse_js, stringify};
use sb_js::number::{number_to_string, to_number};
use sb_js::{DepthGuard, JsString, template_string};
use sb_rt::{Task, TimerHandle, date_now, race, set_timeout, start};

use super::super::strada_mcp_lease_bridge::{
    LeaseDeclaration, LeasedBridgeRuling, rule_on_leased_bridge_call,
};
use super::super::strada_mcp_project_boundary::{Escape, project_path_escape};
use super::bridge::StradaMcpRuntime;
use super::types::{McpCallContext, McpRawTool, McpThrown, McpToolResult};

const DEFAULT_STRADA_MCP_TOOL_TIMEOUT_MS: f64 = 30_000.0;
const JSON_SNIPPET_MAX: usize = 500;
/// The longest a single timed-out call may hold its tool, whatever the tool's own budget is.
const ORPHAN_HOLD_CAP_MS: f64 = 600_000.0;
/// How deep a schema or an argument is walked before JavaScript's stack would give up.
const DEPTH: usize = 3_000;

/// Tools that drive one headless editor against one project.
fn drives_headless_editor(tool_name: &str) -> bool {
    ["unity_verify", "unity_compile", "unity_playmode"]
        .iter()
        .any(|p| tool_name.starts_with(p))
}

fn format_age(ms: f64) -> String {
    if ms < 1_000.0 {
        format!("{}ms", number_to_string(sb_js::number::round(ms).max(0.0)))
    } else if ms < 60_000.0 {
        format!("{}s", number_to_string(sb_js::number::round(ms / 1_000.0)))
    } else {
        format!(
            "{}min",
            number_to_string(sb_js::number::round(ms / 60_000.0))
        )
    }
}

/// What to do instead when a scene-composition tool needs an Editor that is not there.
fn alternative(tool_name: &str) -> Option<&'static str> {
    Some(match tool_name {
        "unity_create_gameobject" => {
            "To put a prefab into a scene without the Editor use unity_place_prefab (writes the PrefabInstance \
             into the .unity file); to put a sprite on a GameObject use unity_bind_sprite."
        }
        "unity_modify_gameobject" => {
            "To change what a GameObject renders without the Editor use unity_bind_sprite (edits the .prefab/.unity file)."
        }
        "unity_add_component" => {
            "A SpriteRenderer can be added without the Editor by unity_bind_sprite (edits the .prefab/.unity file)."
        }
        "unity_set_transform" => {
            "A prefab instance's position can be set at placement by unity_place_prefab (no Editor needed)."
        }
        "unity_set_parent" => {
            "unity_place_prefab places a prefab instance as a scene root without the Editor."
        }
        // A member every object has: the original answers its source text.
        _ => return None,
    })
}

pub fn file_based_alternative(tool_name: &str) -> String {
    alternative(tool_name).map_or_else(String::new, |hint| format!(" {hint}"))
}

/// A value the model sent as text, for a field that is not text. Only what the schema declares is
/// converted, and only when the text really is that value. `None` where nothing changed: the
/// original hands back the input itself.
pub fn coerce_declared_types(input: &Object, input_schema: &Object) -> Option<Object> {
    let properties = match input_schema.get("properties") {
        Some(Value::Object(properties)) => Some(properties),
        // An array is an object too; only its indices are keys.
        Some(Value::Array(_)) => None,
        _ => return None,
    };
    let array = input_schema.get("properties").and_then(Value::as_array);
    let declared_of = |key: &JsString| -> Option<&Value> {
        match (properties, array) {
            (Some(properties), _) => properties.get(key.clone()),
            (None, Some(items)) => key
                .to_utf8()
                .and_then(|k| k.parse::<usize>().ok().filter(|i| i.to_string() == k))
                .and_then(|i| items.get(i)),
            _ => None,
        }
    };
    let mut out = input.clone();
    let mut changed = false;
    for (key, value) in input.iter() {
        let Value::String(value) = value else {
            continue;
        };
        let type_ = match declared_of(key) {
            Some(Value::Object(declared)) => declared.get("type"),
            _ => None,
        };
        let kinds: Vec<&Value> = match type_ {
            Some(Value::Array(kinds)) => kinds.iter().collect(),
            Some(kind) => vec![kind],
            None => Vec::new(),
        };
        let wants = |kind: &str| {
            kinds
                .iter()
                .any(|k| matches!(k, Value::String(s) if s.to_utf8().as_deref() == Some(kind)))
        };
        let text = JsString::from_units(sb_js::trim_units(value.units()).to_vec());
        if wants("object") || wants("array") {
            if !matches!(text.units().first(), Some(&c) if c == u16::from(b'[') || c == u16::from(b'{'))
            {
                continue;
            }
            // Not JSON after all: the tool sees what the model sent.
            if let Ok(parsed) = parse_js(&text) {
                let fits = match &parsed {
                    Value::Array(_) => wants("array"),
                    Value::Object(_) => wants("object"),
                    _ => false,
                };
                if fits {
                    out.insert(key.clone(), parsed);
                    changed = true;
                }
            }
            continue;
        }
        let text = text.to_string_lossy();
        if wants("boolean") && (text == "true" || text == "false") {
            out.insert(key.clone(), Value::Bool(text == "true"));
            changed = true;
            continue;
        }
        if (wants("number") || wants("integer")) && !text.is_empty() {
            let parsed = to_number(&text);
            if !parsed.is_finite() {
                continue;
            }
            if !wants("number") && parsed.fract() != 0.0 {
                continue;
            }
            out.insert(key.clone(), Value::Number(parsed));
            changed = true;
        }
    }
    changed.then_some(out)
}

fn template(value: &Value) -> Result<String, AppError> {
    template_string(value, &mut DepthGuard::new(DEPTH)).map_err(|e| {
        let mut error = AppError::new(e.message);
        "TypeError".clone_into(&mut error.name);
        error
    })
}

/// `formatZodBrief(err)`.
fn format_zod_brief(issues: Option<&Value>) -> Result<String, AppError> {
    let Some(Value::Array(issues)) = issues else {
        return Ok(String::new());
    };
    if issues.is_empty() {
        return Ok(String::new());
    }
    const MAX: usize = 5;
    let mut shown = Vec::new();
    for issue in issues.iter().take(MAX) {
        let issue = match issue {
            Value::Object(issue) => Some(issue),
            Value::Null | Value::Undefined => {
                let mut error = AppError::new(format!(
                    "Cannot read properties of {} (reading 'path')",
                    if matches!(issue, Value::Null) {
                        "null"
                    } else {
                        "undefined"
                    }
                ));
                "TypeError".clone_into(&mut error.name);
                return Err(error);
            }
            _ => None,
        };
        let member = |name: &str| issue.and_then(|i| i.get(name));
        let path = match member("path") {
            Some(Value::Array(path)) if !path.is_empty() => {
                let parts = path
                    .iter()
                    .map(|p| match p {
                        Value::Null | Value::Undefined => Ok(String::new()),
                        other => template(other),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                format!("\"{}\"", parts.join("."))
            }
            _ => "input".to_owned(),
        };
        let message = match member("message") {
            None | Some(Value::Null | Value::Undefined) => "invalid".to_owned(),
            Some(other) => template(other)?,
        };
        let mut parts = vec![format!("{path}: {message}")];
        if let Some(code) = member("code").filter(|v| truthy(v)) {
            parts.push(format!("code={}", template(code)?));
        }
        for name in ["expected", "received"] {
            if let Some(value) = member(name).filter(|v| !matches!(v, Value::Undefined)) {
                parts.push(format!("{name}={}", template(value)?));
            }
        }
        shown.push(parts.join(", "));
    }
    let more = if issues.len() > MAX {
        format!(" … {} more", issues.len() - MAX)
    } else {
        String::new()
    };
    Ok(format!("{}{more}", shown.join("; ")))
}

/// `truncateJsonForError(value, label)`.
fn truncate_json_for_error(value: &Value, label: &str) -> JsString {
    let Ok(serialized) = stringify(value) else {
        return JsString::from(format!("[unserializable {label}]").as_str());
    };
    let serialized = JsString::from(serialized.as_str());
    if serialized.len() <= JSON_SNIPPET_MAX {
        return serialized;
    }
    let mut out = serialized.slice(0, i64::try_from(JSON_SNIPPET_MAX).ok());
    out.push_str(&format!("…(truncated, total={})", serialized.len()));
    out
}

#[derive(Clone, Copy)]
struct Orphan {
    started_at: f64,
    expires_at: f64,
}

#[derive(Default)]
struct Orphans {
    /// Calls of this tool that lost the timeout race and have not settled since, by call.
    calls: RefCell<Vec<(u64, Orphan)>>,
    seq: Cell<u64>,
}

impl Orphans {
    fn delete(&self, id: u64) {
        self.calls.borrow_mut().retain(|(key, _)| *key != id);
    }
}

pub(super) struct StradaMcpToolAdapter {
    tool: Rc<dyn McpRawTool>,
    runtime: Option<Rc<StradaMcpRuntime>>,
    name: String,
    description: String,
    input_schema: Object,
    timeout_ms: Value,
    orphans: Rc<Orphans>,
}

impl StradaMcpToolAdapter {
    pub(super) fn new(
        tool: Rc<dyn McpRawTool>,
        runtime: Option<Rc<StradaMcpRuntime>>,
        timeout_ms: Value,
    ) -> Self {
        let timeout_ms = match timeout_ms {
            Value::Undefined => Value::Number(DEFAULT_STRADA_MCP_TOOL_TIMEOUT_MS),
            other => other,
        };
        StradaMcpToolAdapter {
            name: tool.name(),
            description: tool.description(),
            input_schema: tool.input_schema(),
            tool,
            runtime,
            timeout_ms,
            orphans: Rc::default(),
        }
    }

    /// `Number(this.timeoutMs)`, as a timer and `Math.min` read it.
    fn timeout_number(&self) -> f64 {
        match &self.timeout_ms {
            Value::Null => 0.0,
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Number(n) => *n,
            Value::String(s) => to_number(&s.to_string_lossy()),
            _ => f64::NAN,
        }
    }

    fn refusal(content: impl Into<JsString>) -> ToolExecutionResult {
        ToolExecutionResult {
            content: content.into(),
            is_error: Some(true),
            metadata: None,
        }
    }

    /// The message a timed-out call's earlier sibling gets, when one is still out.
    fn held(&self) -> Option<ToolExecutionResult> {
        let entered_at = date_now();
        let mut calls = self.orphans.calls.borrow_mut();
        calls.retain(|(_, orphan)| {
            orphan
                .expires_at
                .partial_cmp(&entered_at)
                .is_none_or(std::cmp::Ordering::is_gt)
        });
        let mut oldest: Option<Orphan> = None;
        for (_, orphan) in calls.iter() {
            if oldest.is_none_or(|o| orphan.started_at < o.started_at) {
                oldest = Some(*orphan);
            }
        }
        let oldest = oldest?;
        let editor_note = if drives_headless_editor(&self.name) {
            " This tool drives a headless editor, so an overlapping call would meet the project's Library lock."
        } else {
            ""
        };
        Some(Self::refusal(format!(
            "The previous '{}' call (started {} ago) has not returned yet; retrying now would overlap it. \
             It timed out after {}ms but was not cancelled — the timeout stopped waiting, it did not stop the work.\
             {editor_note} Wait for it to finish, or retry after {}, when this hold expires whether or not the call has returned.",
            self.name,
            format_age(entered_at - oldest.started_at),
            template(&self.timeout_ms).unwrap_or_default(),
            format_age(oldest.expires_at - entered_at),
        )))
    }

    /// The timer of one call, and the promise it rejects.
    fn timeout(&self, call_id: u64, started_at: f64) -> (TimerHandle, Task<Outcome>) {
        let promise: Task<Outcome> = Task::pending();
        let reject = promise.clone();
        let orphans = self.orphans.clone();
        let (ms, shown, name) = (
            self.timeout_number(),
            template(&self.timeout_ms).unwrap_or_default(),
            self.name.clone(),
        );
        let handle = set_timeout(ms, move || {
            // Losing the race abandons the leg; it does not cancel it.
            let hold = if ms.is_nan() {
                f64::NAN
            } else {
                ms.min(ORPHAN_HOLD_CAP_MS)
            };
            orphans.calls.borrow_mut().push((
                call_id,
                Orphan {
                    started_at,
                    expires_at: date_now() + hold,
                },
            ));
            reject.settle(Err(McpThrown::new(
                format!(
                    "StradaMCP tool '{name}' timed out after {shown}ms — the underlying call was NOT cancelled \
                     and may still be running; a retry before it returns would overlap it"
                )
                .as_str(),
            )));
        });
        (handle, promise)
    }

    async fn run(
        &self,
        input: Value,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let requires_bridge = self.tool.metadata().needs_bridge();
        // A dormant bridge is tried once before failing.
        if requires_bridge
            && let Some(runtime) = self.runtime.clone()
            && runtime.is_dormant()
        {
            let attempt = start(async move { runtime.try_lazy_reconnect(false).await });
            if !attempt.await? {
                return Ok(Self::refusal(format!(
                    "Unity bridge unavailable. Start Unity Editor to use this tool.{}",
                    file_based_alternative(&self.name)
                )));
            }
        }

        // Registration-time availability can go stale; checked again here.
        let metadata = self.tool.metadata();
        if metadata.absent.is_none()
            && let Some(runtime) = &self.runtime
        {
            let availability = runtime.get_tool_availability(&metadata)?;
            if availability.available == Some(false) {
                let required: Vec<String> = metadata
                    .required_bridge_methods
                    .iter()
                    .flatten()
                    .chain(metadata.required_bridge_capabilities.iter().flatten())
                    .cloned()
                    .collect();
                let required = if required.is_empty() {
                    String::new()
                } else {
                    format!(" required=[{}]", required.join(", "))
                };
                let reason = availability
                    .availability_reason
                    .unwrap_or_else(|| "tool dependencies not satisfied".into());
                let mut content = JsString::from("Unity bridge unavailable: ");
                content.push(&reason);
                content.push_str(&format!(
                    ".{required}{}",
                    file_based_alternative(&self.name)
                ));
                return Ok(Self::refusal(content));
            }
        }

        // A previous call of this tool timed out and has still not returned.
        if let Some(held) = self.held() {
            return Ok(held);
        }

        let mut input = input;
        let mut redirect_note = JsString::new();
        // `input.projectPath` is the first read of the input: `null` ends the call here.
        if matches!(input, Value::Null) {
            return Err(null_input_error("projectPath"));
        }
        if let Value::Object(input) = &mut input {
            match project_path_escape(
                input,
                &context.project_path,
                context.source_project_path.as_deref(),
            ) {
                Some(Escape::Refuse { refuse }) => return Ok(Self::refusal(refuse)),
                Some(Escape::Redirect { redirect, note }) => {
                    input.insert("projectPath", redirect.as_str());
                    redirect_note = JsString::from(note.as_str());
                }
                None => {}
            }
        }
        let editor_project = match &self.runtime {
            Some(runtime) => Some(runtime.editor_project_path()?),
            None => None,
        };
        let leased = rule_on_leased_bridge_call(
            &self.tool.name(),
            LeaseDeclaration {
                requires_bridge: metadata.needs_bridge(),
                read_only: metadata.read_only == Some(true),
                required_bridge_methods: metadata
                    .required_bridge_methods
                    .as_ref()
                    .map_or(0, Vec::len),
            },
            &context.project_path,
            context.source_project_path.as_deref(),
            editor_project.as_deref(),
        );
        match &leased {
            Some(LeasedBridgeRuling::Refuse(refuse)) => {
                return Ok(Self::refusal(format!(
                    "{refuse}{}",
                    file_based_alternative(&self.name)
                )));
            }
            // First, so a reader of the result sees whose tree it is about.
            Some(LeasedBridgeRuling::Note(note)) => {
                let mut joined = JsString::from(note.as_str());
                if !redirect_note.is_empty() {
                    joined.push_str("\n");
                    joined.push(&redirect_note);
                }
                redirect_note = joined;
            }
            _ => {}
        }

        // A time limit, so a bridge cannot hang the caller.
        let started_at = date_now();
        let call_id = self.orphans.seq.get() + 1;
        self.orphans.seq.set(call_id);
        let (timer, timeout) = self.timeout(call_id, started_at);
        let outcome = self
            .call(
                &input,
                context,
                &leased,
                (call_id, started_at),
                timeout,
                redirect_note,
            )
            .await;
        timer.clear();
        outcome
    }

    async fn call(
        &self,
        input: &Value,
        context: ToolContext,
        leased: &Option<LeasedBridgeRuling>,
        (call_id, started_at): (u64, f64),
        timeout: Task<Outcome>,
        redirect_note: JsString,
    ) -> Result<ToolExecutionResult, AppError> {
        let tried: Result<ToolExecutionResult, McpThrown> = 'tried: {
            let mut tool_context = match &self.runtime {
                Some(runtime) => runtime.create_tool_execution_context(context),
                // The sandbox is whatever project this call was handed.
                None => McpCallContext {
                    allowed_paths: Some(vec![context.project_path.clone()]),
                    unity_bridge_connected: false,
                    base: context,
                },
            };
            if matches!(leased, Some(LeasedBridgeRuling::Offline)) {
                tool_context.unity_bridge_connected = false;
            }
            let coerced = input
                .as_object()
                .and_then(|input| coerce_declared_types(input, &self.input_schema));
            let given = coerced.map_or_else(|| input.clone(), Value::Object);
            let exec = self.tool.execute(given, tool_context);
            // However this call ends, it stops being an orphan, and clears only its own entry.
            let orphans = self.orphans.clone();
            exec.react(move |_| orphans.delete(call_id));

            let won = race(vec![exec.clone(), timeout]).await;
            let result = match won.value {
                Ok(result) => result,
                Err(thrown) => break 'tried Err(thrown),
            };
            if let Some(runtime) = &self.runtime
                && let Err(thrown) = runtime.refresh_integration_state()
            {
                break 'tried Err(thrown);
            }
            Ok(success(result, &redirect_note))
        };
        match tried {
            Ok(result) => Ok(result),
            Err(thrown) => {
                if let Some(runtime) = &self.runtime {
                    runtime.refresh_integration_state()?;
                }
                let elapsed = date_now() - started_at;
                self.failure(input, &thrown, elapsed)
            }
        }
    }

    fn failure(
        &self,
        input: &Value,
        thrown: &McpThrown,
        elapsed: f64,
    ) -> Result<ToolExecutionResult, AppError> {
        let brief = format_zod_brief(thrown.issues.as_ref())?;
        let message = thrown.message.to_string_lossy();
        let is_validation =
            !brief.is_empty() || message.contains("invalid_type") || message.contains("ZodError");
        let input_snippet = truncate_json_for_error(input, "input");
        let schema_snippet =
            truncate_json_for_error(&Value::Object(self.input_schema.clone()), "schema");
        let mut detail;
        if is_validation {
            let brief = if brief.is_empty() {
                "(none parsed)"
            } else {
                &brief
            };
            detail = JsString::from(
                format!(
                    "Invalid argument for '{}': input did not match expected schema. Validation issues: {brief}. Input received: ",
                    self.name
                )
                .as_str(),
            );
            detail.push(&input_snippet);
            detail.push_str(". Expected schema: ");
            detail.push(&schema_snippet);
        } else {
            detail = JsString::from(
                format!(
                    "Error in {} (elapsed={}ms): ",
                    self.name,
                    number_to_string(elapsed)
                )
                .as_str(),
            );
            detail.push(&thrown.message);
            detail.push_str(". Input received: ");
            detail.push(&input_snippet);
        }
        Ok(Self::refusal(detail))
    }
}

type Outcome = Result<McpToolResult, McpThrown>;

/// `String(value)` of what a tool put in `content`; anything that is not text reaches the model
/// as its JSON.
fn content_text(content: &Value) -> JsString {
    match content {
        Value::String(s) => s.clone(),
        other => JsString::from(stringify(other).unwrap_or_default().as_str()),
    }
}

fn success(result: McpToolResult, redirect_note: &JsString) -> ToolExecutionResult {
    let content = if redirect_note.is_empty() {
        content_text(&result.content)
    } else {
        let mut content = redirect_note.clone();
        content.push_str("\n");
        match &result.content {
            Value::String(s) => content.push(s),
            other => content.push_str(
                &template_string(other, &mut DepthGuard::new(DEPTH))
                    .unwrap_or_else(|_| "[object Object]".to_owned()),
            ),
        }
        content
    };
    ToolExecutionResult {
        content,
        is_error: result.is_error,
        metadata: Some(ToolResultMetadata {
            execution_time_ms: result.execution_time_ms,
            files_affected: result.files_affected,
            ..ToolResultMetadata::default()
        }),
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for StradaMcpToolAdapter {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn input_schema(&self) -> Object {
        self.input_schema.clone()
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.run(input.into(), context).await
    }
}

impl ITool for StradaMcpToolAdapter {
    fn execute_raw(
        &self,
        input: &Value,
        context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        Some(Box::pin(self.run(input.clone(), context.clone())))
    }
}
