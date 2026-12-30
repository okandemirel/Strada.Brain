//! Compaction of a session before a call, and after a hard timeout.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::number::to_fixed;
use sb_js::{JsError, JsString};
use sb_log::Meta;
use sb_providers::agents::context_ceilings::{
    CeilingScope, effective_context_window, note_context_answered, record_context_ceiling,
};
use sb_session::agents::conversation_normalizer::normalize_conversation;
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_session::agents::recall_ledger::keep_recalls;
use sb_session::agents::session_compaction::{
    CompactionDecisionInput, CompactionOptions, DEFAULT_CONTEXT_WINDOW, compact_for_retry,
    compact_session, decide_compaction, estimate_tokens, is_hard_timeout_error, tool_schema_tokens,
};
use sb_values::common::token_estimator::estimate_text_tokens;

use super::{ContextCallPlan, Orchestrator};

fn js<T>(result: Result<T, JsError>) -> Result<T, AppError> {
    result.map_err(|e| AppError::new(e.to_string()))
}

fn log() -> Result<&'static sb_log::Logger, AppError> {
    sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))
}

impl Orchestrator {
    /// The plan of the session's last call, when it is still the same session.
    fn context_call_plan(&self, session: &SessionRef) -> Option<ContextCallPlan> {
        self.context_call_plans
            .borrow()
            .iter()
            .find(|(held, _)| std::ptr::eq(held.as_ptr(), Rc::as_ptr(session)))
            .map(|(_, plan)| plan.clone())
    }

    fn set_context_call_plan(&self, session: &SessionRef, plan: ContextCallPlan) {
        let mut plans = self.context_call_plans.borrow_mut();
        // A `WeakMap`: a session nobody holds takes its plan with it.
        plans.retain(|(held, _)| held.strong_count() > 0);
        match plans
            .iter_mut()
            .find(|(held, _)| std::ptr::eq(held.as_ptr(), Rc::as_ptr(session)))
        {
            Some(entry) => entry.1 = plan,
            None => plans.push((Rc::downgrade(session), plan)),
        }
    }

    pub(crate) fn maybe_compact_session(
        &self,
        session: &SessionRef,
        provider_name: &str,
        model_id: Option<&str>,
        system_prompt: &JsString,
        tool_chars: f64,
    ) -> Result<(), AppError> {
        let declared = self
            .provider_manager
            .get_provider_capabilities(provider_name, model_id)?
            .and_then(|c| c.context_window);
        if declared.is_none() && !self.context_window_warned.borrow().contains(provider_name) {
            // A window that cannot be resolved plans against the default: say so.
            self.context_window_warned
                .borrow_mut()
                .insert(provider_name.to_owned());
            let mut meta = Meta::new();
            meta.insert("providerName", provider_name);
            if let Some(model) = model_id {
                meta.insert("modelId", model);
            }
            meta.insert("defaultContextWindow", DEFAULT_CONTEXT_WINDOW);
            log()?
                .warn(
                    "Context window unknown for provider — compaction plans against the default",
                    Some(meta),
                )
                .map_err(|e| AppError::new(e.message))?;
        }
        // The previous call on this session answered `lastInputTokens`: a learned ceiling below
        // that no longer holds for the model it was planned for.
        let previous_plan = self.context_call_plan(session);
        let last_input = session.borrow().last_input_tokens;
        if let Some(plan) = previous_plan
            && let Some(answered) = last_input.filter(|n| *n != 0.0 && !n.is_nan())
        {
            note_context_answered(
                &plan.provider_name,
                answered,
                CeilingScope {
                    model: plan.model_id.as_deref(),
                    declared_window: None,
                },
                None,
            );
        }
        self.set_context_call_plan(
            session,
            ContextCallPlan {
                provider_name: provider_name.to_owned(),
                model_id: model_id.map(str::to_owned),
                declared_window: declared.unwrap_or(DEFAULT_CONTEXT_WINDOW),
            },
        );
        // min(declared, learned): a hard-timeout at N tokens taught the planner that this
        // provider and model answer below N.
        let effective = effective_context_window(
            provider_name,
            declared.unwrap_or(DEFAULT_CONTEXT_WINDOW),
            CeilingScope {
                model: model_id,
                declared_window: None,
            },
            None,
        );
        let (messages, summary_len, observed) = {
            let held = session.borrow();
            (
                held.messages.clone(),
                held.compaction_summary.as_ref().map_or(0, JsString::len),
                held.last_input_tokens,
            )
        };
        let estimated = js(estimate_tokens(
            &messages,
            (system_prompt.len() + summary_len) as f64,
        ))?;
        let decision = decide_compaction(CompactionDecisionInput {
            estimated_tokens: estimated,
            tool_tokens: Some(tool_schema_tokens(tool_chars)),
            observed_input_tokens: observed,
            context_window: effective.window,
        });
        let tool_share = || -> Result<f64, AppError> {
            Ok(sb_js::number::to_number(&js(to_fixed(
                decision.tool_share,
                3,
            ))?))
        };
        if decision.tool_share_exceeded && !self.tool_share_warned.borrow().contains(provider_name)
        {
            // The schemas alone leave the conversation at its floor: the offer must shrink.
            self.tool_share_warned
                .borrow_mut()
                .insert(provider_name.to_owned());
            let mut meta = Meta::new();
            meta.insert("providerName", provider_name);
            if let Some(model) = model_id {
                meta.insert("modelId", model);
            }
            meta.insert("toolChars", tool_chars);
            meta.insert("toolTokens", tool_schema_tokens(tool_chars));
            meta.insert("toolShare", tool_share()?);
            meta.insert("contextWindow", effective.window);
            meta.insert("conversationTarget", decision.max_tokens);
            log()?
                .warn(
                    "Tool schemas take more of the context window than compaction can make room for — narrow the tool offer",
                    Some(meta),
                )
                .map_err(|e| AppError::new(e.message))?;
        }
        if !decision.trigger {
            return Ok(());
        }
        let previous_summary = session.borrow().compaction_summary.clone();
        let result = js(compact_session(
            &messages,
            &CompactionOptions {
                max_tokens: decision.max_tokens,
                preserve_recent: Some(4),
                max_groups: Some(20),
                previous_summary,
            },
        ))?;
        if !result.compacted {
            return Ok(());
        }
        {
            let mut held = session.borrow_mut();
            held.messages = result.messages;
            if let Some(summary) = result.summary.filter(|s| !s.is_empty()) {
                held.compaction_summary = Some(summary);
            }
            held.last_input_tokens = None;
        }
        let mut meta = Meta::new();
        if let Some(stage) = result.stage_applied {
            meta.insert("stage", stage);
        }
        meta.insert("originalTokens", result.original_tokens);
        meta.insert("finalTokens", result.final_tokens);
        meta.insert(
            "systemPromptEstimate",
            if system_prompt.is_empty() {
                0.0
            } else {
                estimate_text_tokens(&system_prompt.to_string_lossy())
            },
        );
        meta.insert("toolTokens", tool_schema_tokens(tool_chars));
        meta.insert("observedInputTokens", decision.token_estimate);
        meta.insert("contextWindow", effective.window);
        if let Some(learned) = effective.learned {
            meta.insert("learnedContextCeiling", learned);
        }
        meta.insert("toolShare", tool_share()?);
        log()?
            .info("Session compacted", Some(meta))
            .map_err(|e| AppError::new(e.message))
    }

    /// A call that produced nothing for the whole hard ceiling gets a smaller retry: the session
    /// is compacted to half its estimate before the non-streaming fallback runs. True when
    /// something was compacted.
    pub(crate) fn compact_session_after_hard_timeout(
        &self,
        error_message: &str,
        session: &SessionRef,
        chat_id: &str,
        provider_name: Option<&str>,
        request_overhead_chars: f64,
    ) -> Result<bool, AppError> {
        if !is_hard_timeout_error(error_message) {
            return Ok(false);
        }
        if let Some(provider_name) = provider_name.filter(|n| !n.is_empty()) {
            // The turn that hung is the size this provider does not answer: the whole request
            // counts, system prompt and tool schemas included.
            let observed = {
                let held = session.borrow();
                let summary = held.compaction_summary.as_ref().map_or(0, JsString::len) as f64;
                let estimate = js(estimate_tokens(
                    &held.messages,
                    request_overhead_chars + summary,
                ))?;
                let last = held.last_input_tokens.unwrap_or(0.0);
                if last.is_nan() || estimate.is_nan() {
                    f64::NAN
                } else {
                    last.max(estimate)
                }
            };
            // Learned under the key the planner reads: the assignment's provider and model.
            let plan = self.context_call_plan(session);
            let ceiling = record_context_ceiling(
                plan.as_ref()
                    .map_or(provider_name, |p| p.provider_name.as_str()),
                observed,
                Some(sb_rt::date_now()),
                CeilingScope {
                    model: plan.as_ref().and_then(|p| p.model_id.as_deref()),
                    declared_window: plan.as_ref().map(|p| p.declared_window),
                },
            );
            if let Some(ceiling) = ceiling {
                let mut meta = Meta::new();
                meta.insert("chatId", chat_id);
                meta.insert("providerName", provider_name);
                meta.insert("observedTokens", observed);
                meta.insert("ceiling", ceiling);
                log()?
                    .warn(
                        "Context ceiling learned from a hard-timeout — compaction now plans against it",
                        Some(meta),
                    )
                    .map_err(|e| AppError::new(e.message))?;
            }
        }
        let (messages, summary) = {
            let held = session.borrow();
            (held.messages.clone(), held.compaction_summary.clone())
        };
        let mut result = js(compact_for_retry(&messages, summary))?;
        if !result.compacted {
            return Ok(false);
        }
        // What a memory refresh recalled rides on to the retry.
        js(keep_recalls(&messages, &mut result.messages))?;
        {
            let mut held = session.borrow_mut();
            held.messages = result.messages;
            if let Some(summary) = result.summary.filter(|s| !s.is_empty()) {
                held.compaction_summary = Some(summary);
            }
        }
        let mut meta = Meta::new();
        meta.insert("chatId", chat_id);
        if let Some(stage) = result.stage_applied {
            meta.insert("stage", stage);
        }
        meta.insert("originalTokens", result.original_tokens);
        meta.insert("finalTokens", result.final_tokens);
        log()?
            .warn(
                "Session compacted after hard-timeout — retrying with a smaller prompt",
                Some(meta),
            )
            .map_err(|e| AppError::new(e.message))?;
        Ok(true)
    }

    /// The provider-neutral conversation shape, enforced on the session in place right before a
    /// call, so that a repaired session also persists repaired.
    pub(crate) fn normalize_session_for_call(
        &self,
        session: &SessionRef,
        chat_id: &str,
    ) -> Result<(), AppError> {
        let messages = session.borrow().messages.clone();
        let Some(normalized) = js(normalize_conversation(&messages))? else {
            return Ok(());
        };
        let mut meta = Meta::new();
        meta.insert("chatId", chat_id);
        meta.insert("before", messages.len() as f64);
        meta.insert("after", normalized.len() as f64);
        log()?
            .warn(
                "Conversation repaired before the provider call (tool pairing / empty turn / head)",
                Some(meta),
            )
            .map_err(|e| AppError::new(e.message))?;
        session.borrow_mut().messages = normalized;
        Ok(())
    }

    /// The system prompt with the rolling compaction summary appended.
    pub(crate) fn with_compaction_summary(system_prompt: &JsString, session: &Session) -> JsString {
        match session
            .compaction_summary
            .as_ref()
            .filter(|s| !s.is_empty())
        {
            Some(summary) => {
                let mut out = system_prompt.clone();
                out.push_str("\n\n## Prior conversation summary (compacted)\n");
                out.push(summary);
                out
            }
            None => system_prompt.clone(),
        }
    }
}
