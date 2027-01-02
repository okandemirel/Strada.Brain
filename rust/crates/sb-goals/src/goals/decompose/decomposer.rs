//! `GoalDecomposer`: a task into a tree before it runs, and a failed step into smaller ones.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::goals::goal_validator::is_read_only_request;
use sb_contracts::goals::types::{GoalNodes, GoalStatus, GoalTree, generate_goal_node_id};
use sb_js::JsString;
use sb_log::get_logger_safe;
use sb_log::logger::{Meta, MetaValue};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_outage::all_providers_cooling_down_ms;
use sb_rt::{AbortSignal, start, yield_now};

use super::llm_call::GoalDecompositionProviderError;
use super::prompt::{DecompositionContext, REACTIVE_PROMPT, build_proactive_prompt};
use super::reply::warn;
use super::tree_builder::{nodes_from_llm, pending_node, single_node_tree};
use crate::goals::decomposition_usage::DecompositionUsageSink;
use crate::text::{self, js};

/// Per call: the run's cancel signal and the sink its plan calls bill to.
#[derive(Clone, Default)]
pub struct DecomposeOptions {
    pub signal: Option<AbortSignal>,
    /// Receives each served reply once, plus what superseded or failed attempts spent.
    pub on_usage: Option<DecompositionUsageSink>,
}

#[derive(Debug, thiserror::Error)]
pub enum DecomposeError {
    #[error(transparent)]
    Provider(#[from] GoalDecompositionProviderError),
    /// The system gave no random bytes for a node id.
    #[error("{0}")]
    Random(getrandom::Error),
    /// The framework knowledge could not be read.
    #[error(transparent)]
    Knowledge(#[from] AppError),
}

impl From<getrandom::Error> for DecomposeError {
    fn from(error: getrandom::Error) -> Self {
        Self::Random(error)
    }
}

/// One instance serves every run. The last two fields carry over from a refused reply to the
/// retry prompt.
pub struct GoalDecomposer {
    pub(super) provider: Option<Rc<dyn IAIProvider>>,
    max_depth: f64,
    /// Backoff between retry rounds on transient provider outages.
    pub(super) outage_backoff_ms: Vec<f64>,
    /// `Some(false)`: `chat()`, never `chat_stream()`.
    pub(super) streaming_enabled: Option<bool>,
    pub(super) health: ProviderHealthRegistry,
    pub(super) env: Rc<Env>,
    context: RefCell<Option<DecompositionContext>>,
    pub(super) last_rejection: RefCell<Option<&'static str>>,
    pub(super) last_failed_reasoning: RefCell<Option<JsString>>,
}

/// What the constructor of the original takes besides the provider, with its defaults.
pub struct DecomposerSettings {
    pub max_depth: f64,
    pub outage_backoff_ms: Vec<f64>,
    pub streaming_enabled: Option<bool>,
}

impl Default for DecomposerSettings {
    fn default() -> Self {
        Self {
            max_depth: 3.0,
            outage_backoff_ms: vec![0.0, 15_000.0, 30_000.0, 45_000.0],
            streaming_enabled: None,
        }
    }
}

impl GoalDecomposer {
    pub fn new(
        provider: Option<Rc<dyn IAIProvider>>,
        health: ProviderHealthRegistry,
        env: Rc<Env>,
        settings: DecomposerSettings,
    ) -> Rc<Self> {
        Rc::new(Self {
            provider,
            max_depth: settings.max_depth,
            outage_backoff_ms: settings.outage_backoff_ms,
            streaming_enabled: settings.streaming_enabled,
            health,
            env,
            context: RefCell::new(None),
            last_rejection: RefCell::new(None),
            last_failed_reasoning: RefCell::new(None),
        })
    }

    pub fn set_decomposition_context(&self, context: DecompositionContext) {
        *self.context.borrow_mut() = Some(context);
    }

    fn context(&self) -> Option<DecompositionContext> {
        self.context.borrow().clone()
    }

    /// Only obviously trivial messages are kept from the model.
    pub fn should_decompose(&self, prompt: &JsString) -> bool {
        text::trimmed(prompt).len() >= 60
    }

    fn call(
        self: &Rc<Self>,
        system_prompt: JsString,
        user_message: JsString,
        options: DecomposeOptions,
        reject_exploration_only: bool,
    ) -> sb_rt::Task<CallOutcome> {
        let this = self.clone();
        start(async move {
            this.call_llm_for_decomposition(
                system_prompt,
                user_message,
                options,
                reject_exploration_only,
            )
            .await
            .map(|output| output.map(Rc::new))
        })
    }

    /// A goal tree for a task before it runs.
    pub async fn decompose_proactive(
        self: Rc<Self>,
        session_id: String,
        task: JsString,
        options: DecomposeOptions,
    ) -> Result<GoalTree, DecomposeError> {
        let signal = options.signal.clone();
        let aborted = || signal.as_ref().is_some_and(AbortSignal::aborted);
        if self.provider.is_none() || aborted() {
            return Ok(single_node_tree(&session_id, &task)?);
        }

        // No live capacity: the single-node fallback without a call.
        yield_now().await; // `await import("../agents/providers/provider-outage.js")`
        if all_providers_cooling_down_ms(&self.health) > 0.0 {
            yield_now().await; // `await import("../utils/logger.js")`
            let _ = get_logger_safe().info(
                "Skipping goal decomposition — all live chain members are cooling down",
                None,
            );
            return Ok(single_node_tree(&session_id, &task)?);
        }

        let root_id = generate_goal_node_id()?;
        let now = sb_rt::date_now();

        let context = self.context();
        let prompt = build_proactive_prompt(context.as_ref())?;
        let max_total_nodes = self
            .context()
            .and_then(|c| c.max_total_nodes)
            .unwrap_or(12.0);

        *self.last_rejection.borrow_mut() = None; // never carry another task's reason
        // A review or audit asks for reading; its exploration plan is the work.
        let reject = !is_read_only_request(&task);
        let asked = js!(
            "Decompose this task into sub-goals:\n\n<task>",
            task,
            "</task>"
        );
        let mut output = self
            .call(prompt.clone(), asked.clone(), options.clone(), reject)
            .await?;
        if aborted() {
            return Ok(single_node_tree(&session_id, &task)?);
        }

        if output.is_none() {
            let why = match self.last_rejection.borrow_mut().take() {
                Some(why) => js!("Previous attempt was rejected: ", why, ". "),
                None => "Previous attempt failed to produce valid JSON. ".into(),
            };
            let carried = self
                .last_failed_reasoning
                .borrow_mut()
                .take()
                .map_or_else(JsString::new, |reasoning| {
                    js!(
                        "You already reasoned this through in your previous reply:\n<your_previous_reasoning>\n",
                        reasoning,
                        "\n</your_previous_reasoning>\nDo not reason again. "
                    )
                });
            let again = js!(
                why,
                carried,
                "Please try again. Output the JSON object ONLY — start your reply with \"{\" and do not write a <reasoning> block or any prose before it.\n\n",
                asked
            );
            output = self.call(prompt, again, options.clone(), reject).await?;
        }

        let Some(output) = output.filter(|_| !aborted()) else {
            return Ok(single_node_tree(&session_id, &task)?);
        };

        let depth_one = nodes_from_llm(&output, &root_id, 0.0)?;

        let mut nodes = GoalNodes::new();
        nodes.set(
            root_id.clone(),
            pending_node(root_id.clone(), None, &task, Vec::new(), 0.0, now),
        );
        for node in &depth_one {
            nodes.set(node.id.clone(), node.clone());
        }

        // Depth two for the flagged nodes, within the depth and node caps.
        let flagged: Vec<&JsString> = output
            .nodes
            .iter()
            .filter(|n| n.needs_further_decomposition == Some(true))
            .map(|n| &n.task)
            .collect();
        let flagged = if self.max_depth > 1.0 {
            flagged
        } else {
            Vec::new()
        };
        for (index, &parent_task) in flagged.iter().enumerate() {
            if aborted() {
                break;
            }
            let count = nodes.len() as f64;
            if count >= max_total_nodes {
                yield_now().await;
                let left: Vec<MetaValue> = flagged
                    .iter()
                    .skip(index)
                    .map(|&t| t.clone().into())
                    .collect();
                let mut meta = Meta::new();
                meta.insert("unexpandedTasks", MetaValue::Array(left));
                meta.insert("nodeCount", count);
                meta.insert("maxTotalNodes", max_total_nodes);
                warn(
                    "Goal decomposition: flagged sub-goals left unexpanded — node cap reached",
                    meta,
                );
                break;
            }

            let Some(parent) = depth_one.iter().find(|n| n.task == *parent_task) else {
                continue;
            };
            if parent.depth + 1.0 > self.max_depth {
                continue;
            }

            let remaining = max_total_nodes - count;
            // One free slot cannot hold a decomposition: decide before paying for the call.
            if remaining < 2.0 {
                yield_now().await;
                let mut meta = Meta::new();
                meta.insert("parentTask", parent_task.clone());
                meta.insert("remainingSlots", remaining);
                meta.insert("nodeCount", count);
                meta.insert("maxTotalNodes", max_total_nodes);
                warn(
                    "Goal decomposition: sub-goal expansion not attempted — fewer than 2 free slots",
                    meta,
                );
                continue;
            }

            let mut sub_context = self
                .context()
                .unwrap_or_else(|| DecompositionContext::new(1.0));
            sub_context.max_total_nodes = Some(remaining);
            let sub_prompt = build_proactive_prompt(Some(&sub_context))?;
            let asked = js!(
                "Further decompose this sub-goal (max ",
                remaining,
                " sub-goals):\n\n<task>",
                parent_task,
                "</task>"
            );

            // An outage here keeps the depth-one tree and stops expanding.
            let Ok(sub_output) = self.call(sub_prompt, asked, options.clone(), false).await else {
                break;
            };

            if let Some(sub_output) = sub_output {
                let children = nodes_from_llm(&sub_output, &parent.id, parent.depth)?;
                // All or nothing: a child left out could be one another child waits for.
                let slots = max_total_nodes - nodes.len() as f64;
                if children.len() as f64 > slots {
                    yield_now().await;
                    let mut meta = Meta::new();
                    meta.insert("parentTask", parent_task.clone());
                    meta.insert("wanted", children.len() as f64);
                    meta.insert("remainingSlots", slots);
                    meta.insert("maxTotalNodes", max_total_nodes);
                    warn(
                        "Goal decomposition: sub-goal expansion skipped — node cap reached",
                        meta,
                    );
                    continue;
                }
                for child in children {
                    nodes.set(child.id.clone(), child);
                }
            }
        }

        Ok(GoalTree {
            root_id,
            session_id,
            task_description: task,
            nodes,
            created_at: now,
            plan_summary: None,
        })
    }

    /// Smaller steps under a failed node, or `None` when it is at the depth limit or no plan
    /// came.
    pub async fn decompose_reactive(
        self: Rc<Self>,
        tree: GoalTree,
        failing_node_id: String,
        reflection: JsString,
        on_usage: Option<DecompositionUsageSink>,
    ) -> Result<Option<GoalTree>, DecomposeError> {
        let Some(failing) = tree.nodes.get(&failing_node_id) else {
            return Ok(None);
        };
        if failing.depth >= self.max_depth || self.provider.is_none() {
            return Ok(None);
        }
        let (task, depth) = (failing.task.clone(), failing.depth);

        let completed: Vec<JsString> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.status == GoalStatus::Completed)
            .map(|(_, n)| js!("  - [completed] ", n.task))
            .collect();
        let completed = text::join(&completed, "\n");
        let completed = if completed.is_empty() {
            JsString::from("  (none)")
        } else {
            completed
        };
        let asked = js!(
            "The following sub-goal FAILED:\n<failed_task>",
            task,
            "</failed_task>\n<failure_context>",
            reflection,
            "</failure_context>\n\nCompleted so far:\n",
            completed,
            "\n\nDecompose the failing sub-goal into smaller recovery steps."
        );

        let options = DecomposeOptions {
            signal: None,
            on_usage,
        };
        let Some(output) = self
            .call(REACTIVE_PROMPT.into(), asked, options, false)
            .await?
        else {
            return Ok(None);
        };

        let mut updated = tree.clone();
        for node in nodes_from_llm(&output, &failing_node_id, depth)? {
            updated.nodes.set(node.id.clone(), node);
        }
        Ok(Some(updated))
    }
}

/// What the spawned plan call settles with.
type CallOutcome = Result<
    Option<Rc<sb_contracts::goals::types::LlmDecompositionOutput>>,
    GoalDecompositionProviderError,
>;
