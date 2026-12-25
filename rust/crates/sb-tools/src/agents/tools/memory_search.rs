//! `agents/tools/memory-search.ts`: the model's search of its persistent memory.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::memory::entry::{MemoryEntry, MemoryEntryType, MemoryScope};
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::memory::query::{
    BaseRetrievalOptions, Retrieval, RetrievalMode, RetrievalOptions, RetrievalResult, TextMode,
};
use sb_js::date::to_iso_string;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{JsString, to_upper_case};
use sb_memory::memory::retrieval_filters::UNSCOPED_CHAT_ID;
use sb_rt::start;
use sb_security::security::prompt_injection::sanitize_retrieval_content;

use super::js::{fail, join, join_with, ok, schema, string_member, to_js_string, truthy};

/// Lets the model recall previous conversations, analysis results and stored notes.
pub struct MemorySearchTool {
    memory: Rc<dyn IMemoryManager>,
}

impl MemorySearchTool {
    pub fn new(memory: Rc<dyn IMemoryManager>) -> Self {
        Self { memory }
    }

    /// One memory as the answer shows it; `None` where the original throws.
    fn shown(index: usize, found: &RetrievalResult) -> Option<JsString> {
        let entry: &MemoryEntry = &found.entry;
        let score = to_fixed(found.score * 100.0, 1).ok()?;
        let iso = to_iso_string(entry.base.created_at)?;
        let date = iso.split('T').next().unwrap_or_default();
        let type_label = to_upper_case(entry.body.entry_type()?.as_str());
        let text = |s: &str| JsString::from(s);
        let chat_label = match entry.base.chat_id.as_deref() {
            Some(chat) if !chat.is_empty() => format!(" [chat: {chat}]"),
            _ => String::new(),
        };
        let tags = if entry.base.tags.is_empty() {
            JsString::from("")
        } else {
            join(&[&text(" tags: "), &join_with(&entry.base.tags, ", ")])
        };
        // sec-H1: stored memory content is untrusted user input re-injected
        // into the agent context. Strip prompt-injection carriers before
        // preview so retrieval cannot be used to escalate system prompts.
        let safe =
            sanitize_retrieval_content(entry.base.content.clone(), "memory-search-tool").ok()?;
        let preview = if safe.len() > 300 {
            join(&[&safe.substring(0, Some(300)), &text("...")])
        } else {
            safe
        };
        Some(join(&[
            &text(&format!(
                "{}. [{type_label}] ({score}% match, {date}{chat_label}",
                index + 1
            )),
            &tags,
            &text(")\n"),
            &preview,
        ]))
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for MemorySearchTool {
    fn name(&self) -> String {
        "memory_search".to_owned()
    }

    fn description(&self) -> String {
        "Search your persistent memory for relevant context from past conversations, project analysis, and stored notes. Use this to recall previous discussions, decisions, and project knowledge that may have been trimmed from the current session.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"query":{"type":"string","description":"Text query to search for (e.g., 'combat system design', 'DI registration pattern', 'previous module creation')"},"type":{"type":"string","enum":["conversation","analysis","note"],"description":"Optional: filter by memory type"},"limit":{"type":"number","description":"Maximum results to return (default: 5, max: 10)"}},"required":["query"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let query = string_member(&input, "query", "")?;
        if query.is_empty() {
            return Ok(fail("Error: 'query' is required"));
        }

        let memory_type = input.get("type");
        let raw_limit = match input.get("limit") {
            Some(Value::Number(n)) => *n,
            _ => 5.0,
        };
        let limit = raw_limit.clamp(1.0, 10.0);

        // The caller's chat and person, as automatic recall scopes them (plan
        // 3.9): one memory serves every user of a multi-user channel, and an
        // unscoped search returned another chat's private conversation.
        let user_id = context.recall_user_id.or(context.user_id);
        let scope = MemoryScope {
            chat_id: Some(
                context
                    .chat_id
                    .filter(|chat| !chat.is_empty())
                    .unwrap_or_else(|| UNSCOPED_CHAT_ID.to_owned()),
            ),
            user_id: user_id.filter(|user| !user.is_empty()),
            project_id: None,
        };

        let types = match memory_type {
            Some(value) if truthy(Some(value)) => {
                let named = match value {
                    Value::String(_) => to_js_string(value)?.to_string_lossy(),
                    // No entry has a type that is not text.
                    _ => "\u{0}".to_owned(),
                };
                Some(vec![MemoryEntryType::from(named.as_str())])
            }
            _ => None,
        };
        let options: RetrievalOptions = Retrieval {
            base: BaseRetrievalOptions {
                limit: Some(limit),
                min_score: Some(0.1),
                scope: Some(scope),
                types,
                ..BaseRetrievalOptions::default()
            },
            mode: RetrievalMode::Text(TextMode {
                query: query.clone(),
                use_tf_idf: None,
            }),
        };

        let memory = Rc::clone(&self.memory);
        let failed = || fail("Error: memory search failed");
        let memories = match start(async move { memory.retrieve(options).await }).await {
            Err(_) => return Ok(failed()),
            Ok(Err(error)) => {
                return Ok(fail(
                    format!("Error searching memory: {}", error.message).as_str(),
                ));
            }
            Ok(Ok(memories)) => memories,
        };

        if memories.is_empty() {
            let Ok(stats) = self.memory.get_stats() else {
                return Ok(failed());
            };
            return Ok(ok(join(&[
                &JsString::from("No relevant memories found for: \""),
                &query,
                &JsString::from(
                    format!(
                        "\"\n\nMemory stats: {} total entries ({} conversations, {} notes)",
                        number_to_string(stats.total_entries),
                        number_to_string(stats.conversation_count),
                        number_to_string(stats.note_count),
                    )
                    .as_str(),
                ),
            ])));
        }

        let mut lines = Vec::new();
        for (i, found) in memories.iter().enumerate() {
            let Some(line) = Self::shown(i, found) else {
                return Ok(failed());
            };
            lines.push(line);
        }

        Ok(ok(join(&[
            &JsString::from(format!("Found {} relevant memory(s):\n\n", memories.len()).as_str()),
            &join_with(&lines, "\n\n"),
        ])))
    }
}

impl ITool for MemorySearchTool {}
