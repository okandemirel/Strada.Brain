//! What a finished tool call and a verifier verdict tell the rest of the system: the learning
//! event, the dashboard's frames and the runtime artifacts' evaluations.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::core::event_bus::{LearningEvent, ToolErrorDetails, ToolResultEvent};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{
    CanvasShape, CanvasShapesAdd, CodeFileOpen, CodeFileUpdate, CodeTerminalOutput,
    MonitorAgentActivity, TouchedStatus, WorkspaceEvent, WorkspaceModeSuggest,
};
use sb_contracts::learning::error_signature::{ErrorSignature, to_signature_error_details};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_learning::learning::runtime_artifact_manager::{RuntimeArtifactEvaluationInput, Verdict};
use sb_prompt::agents::orchestrator_context_builder::match_key;
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_conversation_scope;
use sb_rt::{date_now, set_immediate, start};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::RuntimeArtifactEvaluation;
use sb_turn::agents::orchestrator_runtime_utils::reflection::decision::normalize_failure_fingerprint;
use sb_turn::agents::orchestrator_runtime_utils::tools::result_sanitizer::sanitize_event_input;
use sb_values::dashboard::workspace_routes::detect_language;

use super::Orchestrator;

impl Orchestrator {
    pub(crate) fn record_runtime_artifact_evaluation(
        &self,
        params: &RuntimeArtifactEvaluation<'_>,
    ) -> Result<(), AppError> {
        let Some(manager) = &self.runtime_artifact_manager else {
            return Ok(());
        };
        let Some(key) = match_key(params.task_run_id.as_deref(), Some(params.chat_id)) else {
            return Ok(());
        };
        let Some(matched) = self.runtime_artifact_matches.borrow().get(&key).cloned() else {
            return Ok(());
        };
        let mut artifact_ids: Vec<String> = Vec::new();
        for id in matched
            .active_guidance_ids
            .iter()
            .chain(&matched.shadow_ids)
        {
            if !artifact_ids.contains(id) {
                artifact_ids.push(id.clone());
            }
        }
        if artifact_ids.is_empty() {
            return Ok(());
        }

        let fingerprint = if params.decision == "approve" {
            String::new()
        } else {
            let reason = params.failure_reason.as_ref().unwrap_or(&params.summary);
            normalize_failure_fingerprint(Some(reason))
        };
        let presented_instinct_ids = if params.chat_id.is_empty() {
            Vec::new()
        } else {
            self.current_session_instinct_ids
                .borrow()
                .get(&instinct_scope_key(
                    params.chat_id,
                    params.task_run_id.as_deref(),
                ))
                .cloned()
                .unwrap_or_default()
        };
        let input = RuntimeArtifactEvaluationInput {
            artifact_ids,
            // Only what the prompt carried earns promotion credit.
            exposed_artifact_ids: matched.exposed_ids,
            presented_instinct_ids,
            identity_key: self
                .get_task_execution_context()
                .and_then(|c| c.identity_key.clone()),
            verdict: match params.decision {
                "approve" => Verdict::Clean,
                "continue" => Verdict::Retry,
                _ => Verdict::Failure,
            },
            blocker: params.decision == "replan",
            reason: params.summary.clone(),
            failure_fingerprint: Some(fingerprint)
                .filter(|f| !f.is_empty())
                .map(JsString::from),
        };
        manager
            .record_evaluation(&input)
            .map_err(|e| AppError::new(e.to_string()))?;

        if params.decision == "approve" {
            self.runtime_artifact_matches.borrow_mut().delete(&key);
        }
        Ok(())
    }

    pub(crate) fn emit_tool_result(
        &self,
        chat_id: &str,
        call: &ToolCall,
        result: &ToolResult,
        error_signature: Option<&ErrorSignature>,
    ) {
        let Some(emitter) = &self.event_emitter else {
            return;
        };
        let failed = result.is_error.unwrap_or(false);
        // A failure feeds learning only as a structured signature; the output is
        // attacker-influenced and never used.
        let error_details = failed
            .then(|| {
                to_signature_error_details(
                    &signature_value(error_signature),
                    Some(&self.project_path),
                )
            })
            .flatten()
            .map(|d| ToolErrorDetails {
                code: d.code,
                category: d.category.as_str().to_owned(),
                message: d.message,
                file: d.file,
                line: d.line,
            });
        let input = call
            .input
            .as_object()
            .and_then(|input| sanitize_event_input(input).ok())
            .unwrap_or_default();
        let task_run_id = self
            .get_task_execution_context()
            .and_then(|c| c.task_run_id.clone());
        // The instincts this run retrieved, under the scope they were stored with.
        let applied = self
            .current_session_instinct_ids
            .borrow()
            .get(&instinct_scope_key(chat_id, task_run_id.as_deref()))
            .cloned()
            .unwrap_or_default();
        emitter.emit(&LearningEvent::ToolResult(ToolResultEvent {
            session_id: chat_id.to_owned(),
            tool_name: call.name.clone(),
            input,
            output: head(&result.content, 500),
            success: !failed,
            error_details,
            retry_count: Some(0.0),
            task_run_id,
            applied_instinct_ids: Some(applied),
            timestamp: date_now(),
        }));

        let bus = self.workspace_bus.borrow().clone();
        if let Some(bus) = bus {
            self.emit_workspace_frames(&bus, chat_id, call, result);
        }
    }

    /// The dashboard's view of a tool call: the activity, any diagram or large diff, and the
    /// file or terminal it touched.
    fn emit_workspace_frames(
        &self,
        bus: &WorkspaceBus,
        chat_id: &str,
        call: &ToolCall,
        result: &ToolResult,
    ) {
        // The frames carry this run's output, so they name its conversation scope.
        let context = self.get_task_execution_context();
        let conversation_id = Some(resolve_conversation_scope(
            chat_id,
            context
                .as_ref()
                .filter(|c| c.chat_id == chat_id)
                .and_then(|c| c.conversation_id.as_deref()),
        ));
        bus.emit(&WorkspaceEvent::MonitorAgentActivity(
            MonitorAgentActivity {
                task_id: None,
                action: "tool_execute".to_owned(),
                tool: Some(call.name.clone()),
                detail: JsString::from(format!("Executing {}", call.name)),
                timestamp: date_now(),
                conversation_id: None,
            },
        ));

        let output = &result.content;
        let mut shapes = Vec::new();
        if matches(r"```(?:mermaid|plantuml)|@startuml", "i", output) {
            let language = if contains(output, "mermaid") {
                "mermaid"
            } else {
                "plantuml"
            };
            shapes.push(shape(
                "code-block",
                format!("diagram-{}", sb_js::number::number_to_string(date_now())),
                vec![
                    ("code", Value::String(output.clone())),
                    ("language", Value::from(language)),
                    ("title", Value::from("Generated diagram")),
                ],
            ));
        }
        let lines = output
            .units()
            .iter()
            .filter(|u| **u == u16::from(b'\n'))
            .count()
            + 1;
        if matches(r"^@@\s+-\d+", "m", output) && lines > 50 {
            shapes.push(shape(
                "diff-block",
                format!("diff-{}", sb_js::number::number_to_string(date_now())),
                vec![
                    ("diff", Value::String(output.clone())),
                    ("filePath", Value::from("Generated diff")),
                ],
            ));
        }
        if !shapes.is_empty() {
            let kinds: Vec<_> = shapes.iter().map(|s| s.r#type.clone()).collect();
            bus.emit(&WorkspaceEvent::CanvasShapesAdd(CanvasShapesAdd {
                shapes,
                layout: None,
                conversation_id: conversation_id.clone(),
            }));
            bus.emit(&mode_suggest(
                "canvas",
                format!("Visual output detected: {}", kinds.join(", ")),
                None,
            ));
        }

        let text = |key: &str| {
            call.input
                .as_object()
                .and_then(|input| input.get(key))
                .and_then(Value::as_str)
                .cloned()
        };
        let file_path = text("path")
            .map(|p| p.to_string_lossy())
            .unwrap_or_default();
        let absolute = if file_path.is_empty() || sb_js::path::is_absolute(&file_path) {
            file_path.clone()
        } else {
            sb_js::path::join(&[&self.project_path, &file_path])
        };
        let failed = result.is_error.unwrap_or(false);
        let file = FileFrames {
            bus: bus.clone(),
            path: file_path,
            absolute,
            output: output.clone(),
            conversation_id: conversation_id.clone(),
        };

        match call.name.as_str() {
            "file_read" if !file.path.is_empty() && !failed => {
                self.enqueue_code_event(async move { file.open(None, None).await });
            }
            "file_write" | "file_edit" if !file.path.is_empty() && !failed => {
                let edit = (call.name == "file_edit")
                    .then(|| text("old_string").zip(text("new_string")))
                    .flatten();
                let original = result
                    .metadata
                    .as_ref()
                    .and_then(|m| m.get("originalContent"))
                    .and_then(Value::as_str)
                    .cloned();
                let written = text("content")
                    .or_else(|| text("new_string"))
                    .unwrap_or_else(|| head(output, 10_000));
                self.enqueue_code_event(async move {
                    let bus = file.bus.clone();
                    match edit {
                        Some((old, new)) => file.update(&old, &new, original).await,
                        None => file.open(Some(written), Some(TouchedStatus::New)).await,
                    }
                    // In the same task, so it arrives after the file's frame.
                    bus.emit(&mode_suggest(
                        "code",
                        "File operation detected".to_owned(),
                        None,
                    ));
                });
            }
            "shell_exec" | "dotnet_build" | "dotnet_test" => {
                bus.emit(&WorkspaceEvent::CodeTerminalOutput(CodeTerminalOutput {
                    content: head(output, 10_000),
                    command: text("command"),
                    conversation_id,
                }));
                bus.emit(&mode_suggest(
                    "code",
                    "Shell execution detected".to_owned(),
                    None,
                ));
            }
            _ => {}
        }
    }

    /// Runs `work` after the code frames queued before it.
    fn enqueue_code_event(&self, work: impl Future<Output = ()> + 'static) {
        let before = self.workspace_code_event_queue.borrow().clone();
        let next = start(async move {
            before.await;
            work.await;
        });
        *self.workspace_code_event_queue.borrow_mut() = next;
    }
}

/// What a queued file frame needs of the call.
struct FileFrames {
    bus: WorkspaceBus,
    path: String,
    absolute: String,
    output: JsString,
    conversation_id: Option<String>,
}

impl FileFrames {
    /// The file as it is on disk; a turn of the loop passes first, as a read's does.
    async fn read(&self) -> Option<JsString> {
        set_immediate().await;
        std::fs::read(sb_js::path::named(&self.absolute))
            .ok()
            .map(|bytes| JsString::from(String::from_utf8_lossy(&bytes).as_ref()))
    }

    async fn open(self, content: Option<JsString>, touched: Option<TouchedStatus>) {
        let language = detect_language(&self.path).to_owned();
        let content = match content {
            Some(content) => Some(content),
            None if !self.absolute.is_empty() => self.read().await,
            None => None,
        };
        self.bus.emit(&WorkspaceEvent::CodeFileOpen(CodeFileOpen {
            content: head(content.as_ref().unwrap_or(&self.output), 500_000),
            path: self.path,
            language,
            touched_status: touched,
            conversation_id: self.conversation_id,
        }));
    }

    /// An edit's two sides. `modified` is read back from disk, so it may already hold a later
    /// edit of the same file.
    async fn update(self, old: &JsString, new: &JsString, original: Option<JsString>) {
        let Some(modified) = self.read().await else {
            self.open(Some(new.clone()), Some(TouchedStatus::Modified))
                .await;
            return;
        };
        let original = original.unwrap_or_else(|| replace_first(&modified, new, old));
        let mut diff = head(old, 250).units().to_vec();
        diff.extend(" → ".encode_utf16());
        diff.extend_from_slice(head(new, 250).units());
        self.bus
            .emit(&WorkspaceEvent::CodeFileUpdate(CodeFileUpdate {
                language: Some(detect_language(&self.path).to_owned()),
                path: self.path,
                diff: JsString::from_units(diff),
                original: head(&original, 500_000),
                modified: head(&modified, 500_000),
                conversation_id: self.conversation_id,
            }));
    }
}

/// `text.slice(0, max)`.
fn head(text: &JsString, max: usize) -> JsString {
    if text.units().len() <= max {
        return text.clone();
    }
    JsString::from_units(text.units()[..max].to_vec())
}

/// `text.replace(needle, () => with)`: the first occurrence.
fn replace_first(text: &JsString, needle: &JsString, with: &JsString) -> JsString {
    let (hay, needle) = (text.units(), needle.units());
    let at = if needle.is_empty() {
        Some(0)
    } else {
        hay.windows(needle.len()).position(|w| w == needle)
    };
    let Some(at) = at else {
        return text.clone();
    };
    let mut out = hay[..at].to_vec();
    out.extend_from_slice(with.units());
    out.extend_from_slice(&hay[at + needle.len()..]);
    JsString::from_units(out)
}

fn matches(pattern: &str, flags: &str, text: &JsString) -> bool {
    let source: Vec<u16> = pattern.encode_utf16().collect();
    RegExp::new(&source, flags).is_ok_and(|mut re| re.test(text.units()))
}

fn contains(text: &JsString, needle: &str) -> bool {
    let needle: Vec<u16> = needle.encode_utf16().collect();
    text.units().windows(needle.len()).any(|w| w == needle)
}

/// `errorSignature ?? { category: "unknown" }`.
fn signature_value(signature: Option<&ErrorSignature>) -> Value {
    let mut object = Object::new();
    let Some(signature) = signature else {
        object.insert("category", Value::from("unknown"));
        return Value::Object(object);
    };
    object.insert("category", Value::from(signature.category.as_str()));
    if let Some(code) = &signature.code {
        object.insert("code", Value::from(code.as_str()));
    }
    if let Some(file) = &signature.file {
        object.insert("file", Value::from(file.as_str()));
    }
    if let Some(line) = signature.line {
        object.insert("line", Value::Number(line));
    }
    Value::Object(object)
}

fn shape(kind: &str, id: String, members: Vec<(&str, Value)>) -> CanvasShape {
    let mut props = Object::new();
    props.insert("w", Value::Number(420.0));
    props.insert("h", Value::Number(260.0));
    for (key, value) in members {
        props.insert(key, value);
    }
    CanvasShape {
        r#type: kind.to_owned(),
        id,
        props,
    }
}

fn mode_suggest(mode: &str, reason: String, conversation_id: Option<String>) -> WorkspaceEvent {
    WorkspaceEvent::WorkspaceModeSuggest(WorkspaceModeSuggest {
        mode: mode.to_owned(),
        reason: JsString::from(reason),
        conversation_id,
    })
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used)]
mod windows_tests {
    use super::{FileFrames, WorkspaceBus};

    /// `a.` is a name of its own to Node; the system alone reads `a` under it.
    #[test]
    fn a_frame_reads_the_file_node_would() {
        let dir = sb_replay::TempDir::new().unwrap();
        let absolute = format!("{}\\a.", dir.path());
        std::fs::write(sb_js::path::named(&absolute), "dot").unwrap();
        std::fs::write(format!("{}\\a", dir.path()), "plain").unwrap();
        let read = sb_rt::run(async move {
            let frames = FileFrames {
                bus: WorkspaceBus::new(|_| {}, sb_rt::date_now),
                path: "a.".to_owned(),
                absolute,
                output: "".into(),
                conversation_id: None,
            };
            frames.read().await.unwrap().to_string_lossy()
        });
        assert_eq!(read.unwrap(), "dot");
    }
}
