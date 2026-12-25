//! The complete system prompt, shared by the interactive and the background route.

use std::rc::Rc;

use sb_contracts::rag::types::{
    ContextBudget, FormattedContext, SearchOptions, TruncationStrategy,
};
use sb_js::JsString;
use sb_js::number::to_fixed;
use sb_log::logger::{Meta, MetaValue, get_logger};
use sb_rt::start;
use sb_security::security::prompt_injection::sanitize_prompt_injection;
use sb_verify::agents::prompt_targets::build_explicit_target_execution_directive;

use super::layers::{RecallIdentity, build_context_layers};
use crate::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use crate::agents::orchestrator_text_utils::{
    ProfileView, build_exact_response_directive, language_display_name,
};
use crate::error::PromptError;
use crate::js;

const AUTONOMOUS_MODE_DIRECTIVE: &str = "\n\n## AUTONOMOUS MODE ACTIVE
You are operating in AUTONOMOUS MODE. The user has explicitly granted you full autonomy.
- Execute ALL operations directly without asking for confirmation
- Do NOT use ask_user tool for permission/confirmation questions
- Do NOT use show_plan tool to wait for approval unless the user explicitly asked to review a plan first
- If you use show_plan internally, make it concrete and execution-ready; strong plans are self-reviewed and auto-approved
- Only use ask_user when you genuinely cannot determine user intent (missing critical info)
- If you use ask_user anyway, prefer decision-ready options because the system may resolve the choice autonomously
- Proceed confidently with your best judgment on all write operations
- Keep package choices, refactor paths, implementation sequencing, and other local engineering decisions internal
- Do not narrate routine milestone updates or \"next I will...\" progress memos to the user; continue until you have the final result, a sparse heartbeat, or a real hard blocker
- Do not end executable technical work by handing the next engineering step back to the user; either continue autonomously or report one real blocker
- Do NOT return internal tool-run checklists or \"first run X / then run Y\" operational memos in plain text; use the tools directly when you can
- Budget and safety limits are still enforced automatically\n";

/// Appends the personality section: the override when one is given, else the soul's.
pub fn inject_soul_personality(
    ctx: &ContextBuilderDeps,
    system_prompt: &JsString,
    channel_type: Option<&str>,
    persona_override: Option<&JsString>,
) -> Result<JsString, PromptError> {
    let content = match persona_override.filter(|p| !p.is_empty()) {
        Some(persona) => persona.clone(),
        None => {
            let Some(loader) = &ctx.soul_loader else {
                return Ok(system_prompt.clone());
            };
            let content = loader.get_content(channel_type);
            if content.is_empty() {
                return Ok(system_prompt.clone());
            }
            content.into()
        }
    };
    let content = sanitize_prompt_injection(content)?;
    Ok(js::concat(&[
        system_prompt.units(),
        &js::units("\n\n## Agent Personality\n\n"),
        content.units(),
        &js::units("\n"),
    ]))
}

#[derive(Clone, Debug, Default)]
pub struct SystemPromptParams {
    pub chat_id: String,
    pub conversation_scope: String,
    pub identity_key: String,
    pub user_id: Option<String>,
    /// The identity automatic recall is scoped to. Separate from `user_id`, which the
    /// interactive route passes for the autonomous-mode directive only.
    pub recall_user_id: Option<String>,
    pub channel_type: Option<String>,
    pub prompt: JsString,
    pub persona_content: Option<JsString>,
    /// Per-request vault context, so that concurrent chats do not race on it.
    pub vault_context: Option<JsString>,
    pub profile: Option<ProfileView>,
    pub pre_computed_embedding: Option<Vec<f64>>,
    pub provider_context_window: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemPrompt {
    pub system_prompt: JsString,
    pub initial_content_hashes: Vec<JsString>,
    pub project_world_summary: Option<String>,
    pub project_world_fingerprint: Option<JsString>,
}

/// `Math.min`, where `NaN` stays.
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// `log.split(/\n(?=## )/)`, the head and length of each part, twelve at most.
fn layer_heads(context_layers: &JsString) -> Result<Vec<JsString>, PromptError> {
    let parts = js::split(&js::re(r"\n(?=## )", "")?, context_layers)?;
    let newline = JsString::from("\n");
    Ok(parts
        .iter()
        .take(12)
        .map(|part| {
            let end = part.index_of(&newline, 0).unwrap_or(part.len());
            let head = part.slice(0, Some(end.min(40) as i64));
            js::concat(&[head.units(), &js::units(&format!("={}", part.len()))])
        })
        .collect())
}

/// The system prompt with all context layers.
pub async fn build_system_prompt_with_context(
    ctx: Rc<ContextBuilderDeps>,
    params: SystemPromptParams,
) -> Result<SystemPrompt, PromptError> {
    let logger = get_logger().map_err(|e| PromptError::Thrown(e.to_string()))?;

    // 1. The language directive first: the profile's language, else the configured one.
    let language = params
        .profile
        .as_ref()
        .map_or(ctx.default_language.as_str(), |p| p.language.as_str());
    let name = language_display_name(language);
    let directive = format!(
        "\n## LANGUAGE RULE\nYour current language is {name}. Respond in {name} unless the user clearly switches to a different language — in that case, follow their lead.\n"
    );

    // 2. The personality, with an optional persona override.
    let personality = inject_soul_personality(
        &ctx,
        &ctx.system_prompt,
        params.channel_type.as_deref(),
        params.persona_content.as_ref(),
    )?;
    let mut system_prompt = js::concat(&[&js::units(&directive), personality.units()]);

    // 2.1. Per-request vault context.
    if let Some(vault) = &params.vault_context {
        system_prompt.push(vault);
    }

    // 2.5. Exact literal-output requests need a hard response contract.
    system_prompt.push(&build_exact_response_directive(&params.prompt)?);

    let explicit = build_explicit_target_execution_directive(&params.prompt)?;
    if !explicit.is_empty() {
        system_prompt.push_str("\n\n");
        system_prompt.push(&explicit);
        system_prompt.push_str("\n");
    }

    // 3. The autonomous mode directive.
    if ctx.dm_policy.as_ref().is_some_and(|policy| {
        policy.is_autonomous_active(&params.chat_id, params.user_id.as_deref())
    }) {
        system_prompt.push_str(AUTONOMOUS_MODE_DIRECTIVE);
    }

    // 4. The context layers.
    let layers = start(build_context_layers(
        ctx.clone(),
        params.conversation_scope.clone(),
        params.identity_key.clone(),
        params.prompt.clone(),
        params.profile.clone(),
        params.pre_computed_embedding.clone(),
        // The turn's identity reaches automatic recall.
        Some(RecallIdentity {
            user_id: params
                .recall_user_id
                .clone()
                .or_else(|| params.user_id.clone()),
            project_id: None,
        }),
    ))
    .await?;
    system_prompt.push(&layers.context);
    let mut hashes = layers.content_hashes;

    let window = params.provider_context_window.unwrap_or(128_000.0);

    // 5. RAG injection.
    if let Some(rag) = ctx.rag_pipeline.clone()
        && !params.prompt.is_empty()
    {
        // RAG_CONTEXT_MAX_TOKENS sets the cap; the 5% window share still bounds it.
        let budget = js_min(
            rag.context_max_tokens().unwrap_or(4000.0),
            (window * 0.05).floor(),
        );
        let search = {
            let rag = rag.clone();
            let query = params.prompt.clone();
            let options = SearchOptions {
                top_k: Some(6.0),
                min_score: Some(0.2),
                query_embedding: params.pre_computed_embedding.clone(),
                ..SearchOptions::default()
            };
            start(async move { rag.search(&query, Some(options)).await }).await
        };
        // A RAG failure is not fatal: what was added before it stays.
        let mut inject = || -> Option<()> {
            let results = search.as_ref().ok()?;
            if results.is_empty() {
                return Some(());
            }
            let spec = ContextBudget {
                max_tokens: budget,
                truncation_strategy: TruncationStrategy::DropLowest,
                context_lines: 3.0,
                reserve_tokens: None,
            };
            let formatted = match rag.format_context_with_spans(results, Some(&spec)) {
                Some(formatted) => formatted.ok()?,
                None => FormattedContext {
                    text: rag.format_context(results, Some(&spec)).ok()?,
                    included: results.clone(),
                    dropped: Vec::new(),
                },
            };
            let first = formatted.included.first()?;
            system_prompt.push_str("\n\n<!-- re-retrieval:rag:start -->\n");
            system_prompt.push(&formatted.text);
            system_prompt.push_str("\n<!-- re-retrieval:rag:end -->\n");
            hashes.extend(
                formatted
                    .included
                    .iter()
                    .map(|r| r.chunk.base.content.clone()),
            );
            let mut meta = Meta::new();
            meta.insert("chatId", params.chat_id.as_str());
            meta.insert("resultCount", formatted.included.len() as f64);
            meta.insert("droppedCount", formatted.dropped.len() as f64);
            meta.insert("topScore", to_fixed(first.final_score, 3).ok()?);
            logger.debug("Injected RAG context", Some(meta)).ok()
        };
        let _ = inject();
    }

    // What the prompt is made of, measured.
    let base_chars = ctx.system_prompt.len() as f64;
    let vault_chars = params.vault_context.as_ref().map_or(0, JsString::len) as f64;
    let layer_chars = layers.context.len() as f64;
    let heads: Vec<MetaValue> = layer_heads(&layers.context)?
        .into_iter()
        .map(MetaValue::from)
        .collect();
    let mut meta = Meta::new();
    meta.insert("chatId", params.chat_id.as_str());
    meta.insert("baseChars", base_chars);
    meta.insert(
        "langAndSoulChars",
        system_prompt.len() as f64 - layer_chars - vault_chars - base_chars,
    );
    meta.insert("vaultContextChars", vault_chars);
    meta.insert("contextLayersChars", layer_chars);
    meta.insert("contextLayerHeads", MetaValue::Array(heads));
    meta.insert("totalChars", system_prompt.len() as f64);
    logger.info("System prompt composed", Some(meta))?;

    // 6. The total budget, to leave room for the conversation.
    let max_chars = window * 3.0;
    if system_prompt.len() as f64 > max_chars {
        let mut meta = Meta::new();
        meta.insert("length", system_prompt.len() as f64);
        meta.insert("limit", max_chars);
        logger.warn("System prompt exceeds budget, truncating", Some(meta))?;
        system_prompt = system_prompt.slice(0, Some(max_chars.trunc() as i64));
    }

    Ok(SystemPrompt {
        system_prompt,
        initial_content_hashes: hashes,
        project_world_summary: layers.project_world_summary,
        project_world_fingerprint: layers.project_world_fingerprint,
    })
}
