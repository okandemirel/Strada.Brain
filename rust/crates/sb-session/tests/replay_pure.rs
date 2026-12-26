//! The pure surface of the session modules against cases recorded from the original
//! (`fixtures/sb-session/W6-SESS/record.ts`). `SB_FIXTURE` replays another recording.

mod support;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use sb_session::SessionError;
use sb_session::agents::conversation_normalizer::normalize_conversation;
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::{
    Session, SessionManager, replace_provider_failure_notice,
};
use sb_session::agents::orchestrator_session_manager_last_user::{
    is_system_tool_result_turn, persons_content,
};
use sb_session::agents::orchestrator_session_manager_task_turn::{
    is_system_turn, last_task_turn_index,
};
use sb_session::agents::orchestrator_session_manager_trim::{
    TrimmableSession, trim_session_messages,
};
use sb_session::agents::recall_ledger::{RecallLedger, keep_recalls, without_recalled_memory};
use sb_session::agents::session_compaction::{
    CompactionDecisionInput, CompactionOptions, CompactionResult, MessageGroupKind,
    cap_rolling_summary, compact_for_retry, compact_session, decide_compaction,
    drop_orphan_tool_messages, estimate_tokens, group_messages, tool_schema_tokens,
};
use sb_session::agents::session_memory_transcript::{
    conversation_transcript, message_text_preview,
};
use sb_session::agents::turn_context::{
    append_to_last_user_turn, compose_turn_context, with_turn_context,
};
use support::{listed, message, messages, object, parse, text};

static ABSENT: Value = Value::Undefined;

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&ABSENT)
}

fn number(value: &Value, key: &str) -> Option<f64> {
    field(value, key).as_number()
}

fn string(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

fn n(value: f64) -> Value {
    Value::Number(value)
}

fn compaction(result: CompactionResult) -> Value {
    object(vec![
        ("messages", Some(listed(&result.messages))),
        ("summary", result.summary.map(Value::String)),
        ("compacted", Some(Value::Bool(result.compacted))),
        (
            "stageApplied",
            Some(result.stage_applied.map_or(Value::Null, Value::from)),
        ),
        ("originalTokens", Some(n(result.original_tokens))),
        ("finalTokens", Some(n(result.final_tokens))),
    ])
}

fn restored(session: Option<Session>) -> Value {
    let Some(s) = session else {
        return Value::Null;
    };
    object(vec![
        ("messages", Some(listed(&s.messages))),
        ("visibleMessages", s.visible_messages.as_deref().map(listed)),
        (
            "lastActivity",
            Some(Value::from(
                sb_js::number::number_to_string(s.last_activity).as_str(),
            )),
        ),
        ("conversationScope", s.conversation_scope),
        ("profileKey", s.profile_key),
        ("lastJournalSnapshot", s.last_journal_snapshot),
        (
            "reflectionOverrideCount",
            s.reflection_override_count.map(n),
        ),
        ("compactionSummary", s.compaction_summary.map(Value::String)),
        (
            "consumedWriteRejections",
            s.consumed_write_rejections
                .map(|held| Value::Array(held.into_iter().map(Value::String).collect())),
        ),
    ])
}

fn strings(value: &Value) -> Vec<JsString> {
    value
        .as_array()
        .map(|a| a.iter().map(string).collect())
        .unwrap_or_default()
}

/// What the original throws for an error of the crate.
fn thrown(error: SessionError) -> Outcome {
    match error {
        SessionError::Js(error) => error.into(),
        other => Outcome::error("Error", other.to_string()),
    }
}

/// What `JSON.stringify` makes of the original's result.
fn call(manager: &SessionManager, op: &str, input: &Value) -> Result<Value, Outcome> {
    let held = || messages(field(input, "messages"));
    Ok(match op {
        "normalize" => normalize_conversation(&held())?
            .as_deref()
            .map_or(Value::Null, listed),
        "orphans" => listed(&drop_orphan_tool_messages(&held())?),
        "transcript" => {
            let messages = held();
            let mut previews = Vec::new();
            let transcript = conversation_transcript(&messages)?;
            for m in &messages {
                previews.push(message_text_preview(Some(m))?.map_or(Value::Null, Value::String));
            }
            object(vec![
                ("text", Some(Value::String(transcript))),
                ("previews", Some(Value::Array(previews))),
            ])
        }
        "lastUser" => {
            let messages = held();
            let system = messages
                .iter()
                .map(|m| Value::Bool(is_system_tool_result_turn(m)))
                .collect();
            let mut persons = Vec::new();
            for m in &messages {
                let user = m
                    .get("role")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r == "user");
                let content = if user { persons_content(m)? } else { None };
                persons.push(content.unwrap_or(Value::Null));
            }
            object(vec![
                ("system", Some(Value::Array(system))),
                ("persons", Some(Value::Array(persons))),
                (
                    "systemTurn",
                    Some(Value::Array(
                        messages
                            .iter()
                            .map(|m| Value::Bool(is_system_turn(m)))
                            .collect(),
                    )),
                ),
                (
                    "lastTask",
                    Some(n(last_task_turn_index(&messages).map_or(-1.0, |i| i as f64))),
                ),
            ])
        }
        "trimUnlogged" => {
            let mut all = held();
            let max = number(input, "max").unwrap_or_default() as usize;
            listed(
                &trim_session_messages(
                    &mut TrimmableSession {
                        messages: &mut all,
                        visible_messages: None,
                    },
                    max,
                )
                .map_err(thrown)?,
            )
        }
        "trim" => {
            // Made where the recording makes it: idempotent afterwards.
            let log = std::env::temp_dir().join(format!("sb-session-{}.log", std::process::id()));
            sb_log::create_logger("error", &log.to_string_lossy()).expect("a logger");
            let mut all = held();
            let indices = field(input, "visible").as_array().unwrap_or_default();
            let mut visible: Vec<Message> = indices
                .iter()
                .filter_map(|i| all.get(i.as_number()? as usize).cloned())
                .collect();
            let max = number(input, "max").unwrap_or_default() as usize;
            let removed = trim_session_messages(
                &mut TrimmableSession {
                    messages: &mut all,
                    visible_messages: Some(&mut visible),
                },
                max,
            )
            .map_err(thrown)?;
            object(vec![
                ("removed", Some(listed(&removed))),
                ("messages", Some(listed(&all))),
                ("visible", Some(listed(&visible))),
            ])
        }
        "compact" => {
            let options = field(input, "options");
            compaction(compact_session(
                &held(),
                &CompactionOptions {
                    max_tokens: number(options, "maxTokens").unwrap_or_default(),
                    preserve_recent: number(options, "preserveRecent").map(|v| v as usize),
                    max_groups: number(options, "maxGroups").map(|v| v as usize),
                    previous_summary: field(options, "previousSummary").as_str().cloned(),
                },
            )?)
        }
        "retry" => compaction(compact_for_retry(
            &held(),
            field(input, "previous").as_str().cloned(),
        )?),
        "estimate" => n(estimate_tokens(
            &held(),
            number(input, "chars").unwrap_or_default(),
        )?),
        "groups" => Value::Array(
            group_messages(&held())?
                .into_iter()
                .map(|g| {
                    let kind = match g.kind {
                        MessageGroupKind::System => "system",
                        MessageGroupKind::User => "user",
                        MessageGroupKind::AssistantText => "assistant_text",
                        MessageGroupKind::ToolCall => "tool_call",
                    };
                    object(vec![
                        ("kind", Some(kind.into())),
                        ("messages", Some(listed(&g.messages))),
                    ])
                })
                .collect(),
        ),
        "decide" => {
            let estimated = number(input, "estimatedTokens").unwrap_or_default();
            let d = decide_compaction(CompactionDecisionInput {
                estimated_tokens: estimated,
                tool_tokens: number(input, "toolTokens"),
                observed_input_tokens: number(input, "observedInputTokens"),
                context_window: number(input, "contextWindow").unwrap_or_default(),
            });
            object(vec![
                ("tokenEstimate", Some(n(d.token_estimate))),
                ("trigger", Some(Value::Bool(d.trigger))),
                ("maxTokens", Some(n(d.max_tokens))),
                ("toolShare", Some(n(d.tool_share))),
                (
                    "toolShareExceeded",
                    Some(Value::Bool(d.tool_share_exceeded)),
                ),
                ("schema", Some(n(tool_schema_tokens(estimated - 100_000.0)))),
            ])
        }
        "cap" => text(&cap_rolling_summary(&string(field(input, "summary")))),
        "turnContext" => {
            let mut all = held();
            let sections: Vec<Option<JsString>> = field(input, "sections")
                .as_array()
                .unwrap_or_default()
                .iter()
                .map(|s| s.as_str().cloned())
                .collect();
            let context = compose_turn_context(&sections);
            let out = with_turn_context(&all, Some(&context))?;
            let appended = append_to_last_user_turn(&mut all, &JsString::from("tail note"))?;
            object(vec![
                ("context", Some(text(&context))),
                ("out", Some(out.as_deref().map_or(Value::Null, listed))),
                ("appended", Some(Value::Bool(appended))),
                ("after", Some(listed(&all))),
            ])
        }
        "recall" => {
            let mut history = messages(field(input, "history"));
            let compacted = messages(field(input, "compacted"));
            let max = number(input, "max").unwrap_or_default() as usize;
            let mut ledger = RecallLedger::with_run_token(max, "00000000");
            for recall in strings(field(input, "recalls")) {
                ledger.add(&mut history, &recall)?;
            }
            let mut after = compacted.clone();
            let restored = ledger.restore(&mut after)?;
            let cut: Vec<Message> = history
                .iter()
                .map(|m| match m.get("content").and_then(Value::as_str) {
                    Some(content) => {
                        let keep = content.len().saturating_sub(20) as i64;
                        let mut cut = (**m).clone();
                        cut.insert("content", Value::String(content.slice(0, Some(keep))));
                        Rc::new(cut)
                    }
                    None => m.clone(),
                })
                .collect();
            let mut kept_in = compacted;
            let kept = keep_recalls(&cut, &mut kept_in)?;
            object(vec![
                ("history", Some(listed(&history))),
                ("restored", Some(n(restored as f64))),
                ("after", Some(listed(&after))),
                ("kept", Some(n(kept as f64))),
                ("compacted", Some(listed(&kept_in))),
                ("without", Some(listed(&without_recalled_memory(&history)?))),
                ("cut", Some(listed(&without_recalled_memory(&cut)?))),
            ])
        }
        "keep" => {
            let mut compacted = messages(field(input, "compacted"));
            let kept = keep_recalls(&held(), &mut compacted)?;
            object(vec![
                ("kept", Some(n(kept as f64))),
                ("compacted", Some(listed(&compacted))),
            ])
        }
        "without" => listed(&without_recalled_memory(&held())?),
        "notice" => {
            let mut session = Session {
                messages: vec![message(&parse(r#"{"role":"user","content":"hi"}"#))],
                ..Session::default()
            };
            replace_provider_failure_notice(&mut session, "old", &JsString::from("gone"))?;
            replace_provider_failure_notice(&mut session, "kimi", &string(field(input, "error")))?;
            listed(&session.messages)
        }
        "file" => restored(SessionManager::deserialize_session(
            &string(field(input, "file")).to_string_lossy(),
        )),
        "again" => {
            let file = string(field(input, "file")).to_string_lossy();
            match SessionManager::deserialize_session(&file) {
                Some(session) => SessionManager::serialize_session(&session)
                    .map_err(thrown)?
                    .as_str()
                    .into(),
                None => Value::Null,
            }
        }
        "session" => {
            let present = |key: &str| input.get(key).cloned();
            let session = Session {
                messages: held(),
                last_activity: number(input, "lastActivity").unwrap_or(f64::NAN),
                conversation_scope: present("conversationScope"),
                profile_key: present("profileKey"),
                last_journal_snapshot: present("lastJournalSnapshot"),
                reflection_override_count: number(input, "reflectionOverrideCount"),
                compaction_summary: field(input, "compactionSummary").as_str().cloned(),
                consumed_write_rejections: input.get("consumedWriteRejections").map(strings),
                ..Session::default()
            };
            let written = SessionManager::serialize_session(&session).map_err(thrown)?;
            let read = restored(SessionManager::deserialize_session(&written));
            object(vec![
                ("written", Some(Value::from(written.as_str()))),
                ("read", Some(read)),
            ])
        }
        "rejection" => {
            let session = Rc::new(RefCell::new(Session {
                messages: held(),
                ..Session::default()
            }));
            let draft = string(field(input, "draft"));
            let told = || -> Result<Value, Outcome> {
                manager
                    .get_pending_self_managed_write_rejection_visible_text(
                        &session,
                        Some(&draft),
                        None,
                    )
                    .map(|t| t.map_or(Value::Null, Value::String))
                    .map_err(thrown)
            };
            let first = told()?;
            let again = told()?;
            let consumed = session.borrow().consumed_write_rejections.clone();
            object(vec![
                ("first", Some(first)),
                ("again", Some(again)),
                (
                    "consumed",
                    Some(consumed.map_or(Value::Null, |c| {
                        Value::Array(c.into_iter().map(Value::String).collect())
                    })),
                ),
            ])
        }
        other => panic!("unknown op {other}"),
    })
}

fn replay(path: PathBuf) {
    let ran = sb_rt::run(async move {
        let manager = support::manager(support::deps());
        assert_replay(&path, |case: &Case| {
            match call(&manager, &case.op, &case.input) {
                Ok(value) => Outcome::ok(
                    sb_js::json::stringify(&value)
                        .expect("a JSON value")
                        .as_str(),
                ),
                Err(thrown) => thrown,
            }
        });
    });
    ran.expect("the run");
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-session/W6-SESS")
        .join(name)
}

/// The recorded cases, then what a session file can bring back (`odd.ts`): one test, as the logger
/// is the process's and one of the first cases runs before there is any. `SB_FIXTURE` and
/// `SB_ODD_FIXTURE` replay other recordings.
#[test]
fn the_recorded_cases_replay() {
    let path = |name, file| std::env::var_os(name).map_or_else(|| fixture(file), PathBuf::from);
    replay(path("SB_FIXTURE", "pure.json"));
    replay(path("SB_ODD_FIXTURE", "odd.json"));
}
