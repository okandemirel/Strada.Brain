//! What is made of a reply: the plan in it, or why there is none.

use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::goals::goal_validator::{fold_measurement_nodes, judge_plan_shape, validate_dag};
use sb_contracts::goals::types::{LlmDecompositionOutput, parse_llm_output};
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_log::get_logger_safe;
use sb_log::logger::{Meta, MetaValue};
use sb_rt::yield_now;

use super::decomposer::GoalDecomposer;
use crate::goals::decomposition_failure_archive::{
    archive_decomposition_failure, decomposition_failure_root,
};
use crate::text::{self, js};

/// How much of a reply's reasoning the retry is handed back.
pub const REASONING_CARRY_CHARS: usize = 2_500;

/// The end of the reply's reasoning block, tags stripped, or `None` when there is none.
pub fn extract_reasoning(reply: &JsString) -> Option<JsString> {
    let units = reply.units();
    let mut re = RegExp::from_str(r"<reasoning>([\s\S]*?)(?:<\/reasoning>|$)", "i").ok()?;
    let found = re.exec(units)?;
    let body = sb_js::trim_units(found.group(units, 1)?);
    if body.is_empty() {
        return None;
    }
    if body.len() <= REASONING_CARRY_CHARS {
        return Some(JsString::from_units(body.to_vec()));
    }
    let tail = body.get(body.len() - REASONING_CARRY_CHARS..)?;
    Some(js!("…", JsString::from_units(tail.to_vec())))
}

fn strings(values: &[JsString]) -> Vec<MetaValue> {
    values.iter().map(|v| v.clone().into()).collect()
}

/// A log call never fails its caller.
pub(super) fn warn(message: &str, meta: Meta) {
    let _ = get_logger_safe().warn(message, Some(meta));
}

impl GoalDecomposer {
    /// The plan of a served reply; `None` when it has none or the plan is refused.
    pub(super) async fn judge_reply(
        &self,
        provider: &str,
        response: &ProviderResponse,
        reject_exploration_only: bool,
    ) -> Option<LlmDecompositionOutput> {
        let reply = &response.text;
        let Some(mut parsed) = parse_llm_output(reply) else {
            // `await import("../utils/logger.js")`, as before every line below.
            yield_now().await;
            let root = decomposition_failure_root(&self.env);
            let archived = archive_decomposition_failure(reply, &root, None);
            *self.last_failed_reasoning.borrow_mut() = extract_reasoning(reply);
            let mut meta = Meta::new();
            meta.insert("responsePreview", text::head(reply, 300));
            if let Some(archived) = archived {
                meta.insert("archived", archived);
            }
            meta.insert("provider", provider);
            meta.insert("length", reply.len() as f64);
            meta.insert(
                "reasoningClosed",
                text::test(r"<\/reasoning>", "i", reply.units()),
            );
            meta.insert("hasJsonObject", reply.units().contains(&u16::from(b'{')));
            meta.insert("stopReason", response.stop_reason.as_str());
            warn("Goal decomposition LLM output parse failed", meta);
            return None;
        };

        // Only the proactive root plan is judged.
        if reject_exploration_only
            && judge_plan_shape(parsed.nodes.iter().map(|n| &n.task)).exploration_only
        {
            yield_now().await;
            let tasks: Vec<MetaValue> = parsed
                .nodes
                .iter()
                .map(|n| text::head(&n.task, 80).into())
                .collect();
            let mut meta = Meta::new();
            meta.insert("nodeCount", parsed.nodes.len() as f64);
            meta.insert("tasks", MetaValue::Array(tasks));
            warn(
                "Goal decomposition rejected — an exploration-only plan",
                meta,
            );
            *self.last_rejection.borrow_mut() = Some(
                "the plan was ONLY exploration (searching, reading, inventories) — every sub-goal must change the project or produce an artifact",
            );
            return None;
        }

        // A bare measurement node becomes the first step of the work that uses it.
        let fold = fold_measurement_nodes(&parsed.nodes);
        if !fold.folded.is_empty() {
            yield_now().await;
            let mut meta = Meta::new();
            meta.insert("folded", MetaValue::Array(strings(&fold.folded)));
            meta.insert("nodeCount", fold.nodes.len() as f64);
            let _ = get_logger_safe().info(
                "Goal decomposition folded measurement-only nodes into their dependents",
                Some(meta),
            );
            parsed.nodes = fold.nodes;
        }

        let validation = validate_dag(&parsed.nodes, None);
        if !validation.valid {
            yield_now().await;
            let mut meta = Meta::new();
            if let Some(cycle) = &validation.cycle_nodes {
                meta.insert("cycleNodes", MetaValue::Array(strings(cycle)));
            }
            if let Some(dangling) = &validation.dangling_refs {
                meta.insert("danglingRefs", MetaValue::Array(strings(dangling)));
            }
            meta.insert("nodeCount", parsed.nodes.len() as f64);
            warn("Goal decomposition DAG validation failed", meta);
            return None;
        }

        Some(parsed)
    }
}
