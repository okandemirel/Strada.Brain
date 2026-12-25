//! The context layers: user profile, task execution memory, project/world memory, runtime
//! artifacts, execution replay, open tasks, semantic memory and skill knowledge.

use std::future::ready;
use std::rc::Rc;

use sb_contracts::goals::types::GoalStatus;
use sb_contracts::memory::entry::MemoryScope;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::memory::query::{
    BaseRetrievalOptions, RetrievalMode, RetrievalOptions, RetrievalResult, SemanticMode,
};
use sb_js::json::Value;
use sb_js::{ErrorKind, JsError, JsString};
use sb_learning::agents::skill_knowledge_selection::{
    MAX_MEMORY_ENTRY_CHARS, clamp_memory_entry, select_skill_knowledge,
};
use sb_learning::agents::trajectory_replay_retriever::InsightsParams;
use sb_log::logger::{Meta, MetaValue, get_logger};
use sb_memory::memory::unified::task_execution_store::TaskExecutionMemory;
use sb_rt::{Task, all, start};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::artifact_ledger::{ArtifactQuery, build_runtime_artifact_memory_layer};
use crate::agents::context::strada_knowledge::{
    ProjectWorldMemorySection, build_project_world_memory_section,
};
use crate::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use crate::agents::orchestrator_text_utils::{ProfileView, build_profile_parts};
use crate::error::PromptError;
use crate::js;

pub(super) struct Layer {
    pub content: JsString,
    pub content_hashes: Vec<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContextLayers {
    pub context: JsString,
    pub content_hashes: Vec<JsString>,
    pub project_world_summary: Option<String>,
    pub project_world_fingerprint: Option<JsString>,
}

/// Who a turn belongs to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecallIdentity {
    pub user_id: Option<String>,
    pub project_id: Option<String>,
}

fn type_error(message: &str) -> PromptError {
    PromptError::Js(JsError {
        kind: ErrorKind::TypeError,
        message: message.to_owned(),
    })
}

/// `value.length`, for a list read from a stored row; `None` is `undefined`.
fn length(value: &Value) -> Result<Option<f64>, PromptError> {
    Ok(match value {
        Value::Array(items) => Some(items.len() as f64),
        Value::String(text) => Some(text.len() as f64),
        Value::Object(object) => object.get("length").and_then(Value::as_number),
        Value::Null => {
            return Err(type_error(
                "Cannot read properties of null (reading 'length')",
            ));
        }
        _ => None,
    })
}

fn positive(value: &Value) -> Result<bool, PromptError> {
    Ok(length(value)?.is_some_and(|n| n > 0.0))
}

/// The strings of a list; the store writes nothing else into one.
fn strings(value: &Value, not_a_list: &str) -> Result<Vec<JsString>, PromptError> {
    let Some(items) = value.as_array() else {
        return Err(type_error(not_a_list));
    };
    items
        .iter()
        .map(|item| {
            item.as_str()
                .cloned()
                .ok_or_else(|| type_error("text.replace is not a function"))
        })
        .collect()
}

fn sanitized(prefix: &str, text: &JsString) -> Result<JsString, PromptError> {
    let text = sanitize_prompt_injection(text.clone())?;
    Ok(js::concat(&[&js::units(prefix), text.units()]))
}

fn given(text: Option<&String>) -> Option<JsString> {
    text.filter(|t| !t.is_empty()).map(|t| t.as_str().into())
}

fn build_task_execution_memory_layer(
    memory: Option<&TaskExecutionMemory>,
    legacy_summary: Option<&JsString>,
) -> Result<Option<Layer>, PromptError> {
    let session = given(memory.and_then(|m| m.session_summary.as_ref()));
    let branch = given(memory.and_then(|m| m.branch_summary.as_ref()));
    let verifier = given(memory.and_then(|m| m.verifier_summary.as_ref()));
    let legacy = legacy_summary.filter(|t| !t.is_empty());
    let has_insights = |m: &TaskExecutionMemory| -> Result<bool, PromptError> {
        Ok(length(&m.learned_insights)?.is_some_and(|n| n != 0.0))
    };
    if session.is_none()
        && branch.is_none()
        && verifier.is_none()
        && !memory.map(has_insights).transpose()?.unwrap_or(false)
        && legacy.is_none()
    {
        return Ok(None);
    }

    let mut lines: Vec<JsString> = Vec::new();
    let mut content_hashes = Vec::new();

    if let Some(summary) = session.as_ref().or(legacy) {
        lines.push(sanitized("Recent session: ", summary)?);
        content_hashes.push(summary.clone());
    }

    if let Some(memory) = memory
        && positive(&memory.open_items)?
    {
        let items = strings(
            &memory.open_items,
            "taskExecutionMemory.openItems.map is not a function",
        )?
        .into_iter()
        .map(sanitize_prompt_injection)
        .collect::<Result<Vec<_>, _>>()?;
        lines.push(js::concat(&[
            &js::units("Open items: "),
            js::join(&items, "; ").units(),
        ]));
    }
    if let Some(branch) = &branch {
        lines.push(sanitized("Branch recovery: ", branch)?);
        content_hashes.push(branch.clone());
    }
    if let Some(verifier) = &verifier {
        lines.push(sanitized("Verifier memory: ", verifier)?);
        content_hashes.push(verifier.clone());
    }
    if let Some(memory) = memory
        && positive(&memory.learned_insights)?
    {
        lines.push("Execution insights:".into());
        let insights = strings(
            &memory.learned_insights,
            "taskExecutionMemory.learnedInsights.slice(...) is not a function or its return value is not iterable",
        )?;
        for insight in insights.into_iter().take(4) {
            lines.push(sanitized("- ", &insight)?);
            content_hashes.push(insight);
        }
    }

    Ok(Some(Layer {
        content: js::concat(&[
            &js::units(
                "## Task Execution Memory\nReference this context when continuing prior work or avoiding failed paths.\n",
            ),
            js::join(&lines, "\n").units(),
        ]),
        content_hashes,
    }))
}

fn build_trajectory_replay_memory_layer(
    ctx: &ContextBuilderDeps,
    user_message: &JsString,
    project_world_fingerprint: Option<&JsString>,
    owner: &RecallIdentity,
    project_id: &str,
) -> Option<Layer> {
    let retriever = ctx.trajectory_replay_retriever.as_ref()?;
    if js::trim(user_message).is_empty() {
        return None;
    }
    let build = || -> Result<Option<Layer>, PromptError> {
        let replay = retriever.get_insights_for_task(&InsightsParams {
            task_description: user_message.clone(),
            project_world_fingerprint: project_world_fingerprint.map(JsString::to_string_lossy),
            max_insights: Some(2.0),
            user_id: owner.user_id.clone(),
            project_id: Some(project_id.to_owned()),
        })?;
        if replay.insights.is_empty() {
            return Ok(None);
        }
        let lines = replay
            .insights
            .iter()
            .map(|insight| sanitized("- ", insight))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(Layer {
            content: js::concat(&[
                &js::units(
                    "## Execution Replay\nReference these prior similar trajectories before repeating a failed branch.\n",
                ),
                js::join(&lines, "\n").units(),
            ]),
            content_hashes: replay.insights,
        }))
    };
    build().unwrap_or(None)
}

/// The project/world memory section from the cached analysis; without one, or when reading it
/// throws, the section says that there is none.
pub async fn build_project_world_memory_layer(
    memory_manager: Option<Rc<dyn IMemoryManager>>,
    project_path: String,
) -> Result<ProjectWorldMemorySection, PromptError> {
    let Some(manager) = memory_manager else {
        return build_project_world_memory_section(&project_path, None);
    };

    let cached = {
        let path = project_path.clone();
        start(async move { manager.get_cached_analysis(&path, None).await }).await
    };
    let built = match cached {
        Ok(result) => {
            let analysis = result.ok().flatten();
            build_project_world_memory_section(&project_path, analysis.as_ref()).ok()
        }
        Err(_) => None,
    };
    match built {
        Some(section) => Ok(section),
        None => build_project_world_memory_section(&project_path, None),
    }
}

#[derive(Clone)]
enum Fetched {
    World(Result<ProjectWorldMemorySection, PromptError>),
    Memories(Option<Vec<RetrievalResult>>),
}

/// What the refresher must treat as already injected for a memory entry: the entry when it was
/// shown whole, the clamped text when it was not.
pub fn memory_dedup_key(
    full_content: &JsString,
    shown_content: &JsString,
) -> Result<JsString, PromptError> {
    Ok(
        if shown_content.len() < sanitize_prompt_injection(full_content.clone())?.len() {
            shown_content.clone()
        } else {
            full_content.clone()
        },
    )
}

fn skill_layer(
    ctx: &ContextBuilderDeps,
    user_message: &JsString,
) -> Result<Option<JsString>, PromptError> {
    const MAX_SKILL_BODY_CHARS: usize = 8_000;
    const MAX_TOTAL_SKILL_CHARS: usize = 40_000;
    let Some(entries) = &ctx.skill_entries else {
        return Ok(None);
    };
    let mut parts: Vec<JsString> = Vec::new();
    let mut total = 0;
    // Only the skills this task calls for.
    let selection = select_skill_knowledge(entries, user_message);
    if !selection.withheld.is_empty() {
        let withheld: Vec<MetaValue> = selection
            .withheld
            .iter()
            .map(|w| {
                let mut entry = Meta::new();
                entry.insert("name", w.name.as_str());
                entry.insert("chars", w.chars);
                MetaValue::from(entry)
            })
            .collect();
        let mut meta = Meta::new();
        meta.insert("withheld", MetaValue::Array(withheld));
        get_logger()
            .map_err(|e| PromptError::Thrown(e.to_string()))?
            .info(
                "Skill knowledge withheld — the task does not name these skills",
                Some(meta),
            )?;
    }
    for skill in &selection.included {
        let Some(body) = skill.body.as_ref().filter(|b| !b.is_empty()) else {
            continue;
        };
        if skill.status.as_str() != "active" {
            continue;
        }
        if total >= MAX_TOTAL_SKILL_CHARS {
            break;
        }
        let body = if body.len() > MAX_SKILL_BODY_CHARS {
            let mut cut = body.slice(0, Some(MAX_SKILL_BODY_CHARS as i64));
            cut.push_str("\n[truncated]");
            cut
        } else {
            body.clone()
        };
        let name = sanitize_prompt_injection(skill.manifest.name.as_str())?;
        let shown = sanitize_prompt_injection(body.clone())?;
        parts.push(js::concat(&[
            &js::units("### "),
            name.units(),
            &js::units("\n"),
            shown.units(),
        ]));
        total += body.len();
    }
    Ok((!parts.is_empty()).then(|| {
        js::concat(&[
            &js::units("## Skill Knowledge\n"),
            js::join(&parts, "\n\n").units(),
        ])
    }))
}

/// The context injected into the system prompt.
pub async fn build_context_layers(
    ctx: Rc<ContextBuilderDeps>,
    goal_scope: String,
    execution_scope: String,
    user_message: JsString,
    profile: Option<ProfileView>,
    pre_computed_embedding: Option<Vec<f64>>,
    identity: Option<RecallIdentity>,
) -> Result<ContextLayers, PromptError> {
    let mut layers: Vec<JsString> = Vec::new();
    let mut content_hashes: Vec<JsString> = Vec::new();
    let mut project_world_summary = None;
    let mut project_world_fingerprint = None;
    let identity = identity.unwrap_or_default();
    let classified_task = (ctx.task_classifier)(&user_message)?;
    let task_context = ctx
        .get_task_execution_context
        .as_ref()
        .and_then(|get| get());

    let tool_names: Vec<String> = match &ctx.build_worker_tool_definitions {
        Some(build) => build(&classified_task),
        None => ctx
            .tool_definitions
            .iter()
            .filter(|name| {
                let meta = ctx.tool_metadata_by_name.get(*name);
                !meta.is_some_and(|m| {
                    m.control_plane_only == Some(true)
                        || (m.requires_bridge == Some(true) && m.available == Some(false))
                })
            })
            .cloned()
            .collect(),
    };

    // Layer 1: user profile
    if let Some(profile) = &profile {
        let parts = build_profile_parts(profile)?;
        if !parts.is_empty() {
            layers.push(js::concat(&[
                &js::units("## User Context\nUse this information naturally in your responses. Address the user by name and respect their preferences.\n"),
                js::join(&parts, "\n").units(),
            ]));
        }
    }

    // Layer 2: task execution memory
    let memory = match &ctx.task_execution_store {
        Some(store) => store.get_memory(&execution_scope)?,
        None => None,
    };
    let legacy = profile.as_ref().and_then(|p| p.context_summary.as_ref());
    if let Some(layer) = build_task_execution_memory_layer(memory.as_ref(), legacy)? {
        layers.push(layer.content);
        content_hashes.extend(layer.content_hashes);
    }

    // This person, this chat, this project: not everyone's.
    let project_id = identity
        .project_id
        .clone()
        .unwrap_or_else(|| ctx.project_path.clone());
    let truthy = |text: Option<&String>| text.filter(|t| !t.is_empty()).cloned();
    let scope = MemoryScope {
        user_id: truthy(identity.user_id.as_ref()),
        chat_id: truthy(task_context.as_ref().map(|c| &c.chat_id)),
        project_id: truthy(Some(&project_id)),
    };
    let scoped = scope.user_id.is_some() || scope.chat_id.is_some() || scope.project_id.is_some();

    // Layers 3 and 7 run in parallel: project/world memory and semantic memory.
    let world = {
        let section =
            build_project_world_memory_layer(ctx.memory_manager.clone(), ctx.project_path.clone());
        start(async move { Fetched::World(section.await) })
    };
    let memories = match ctx.memory_manager.clone() {
        Some(manager) if !user_message.is_empty() => {
            let options = RetrievalOptions {
                base: BaseRetrievalOptions {
                    limit: Some(5.0),
                    min_score: Some(0.15),
                    scope: scoped.then_some(scope),
                    ..BaseRetrievalOptions::default()
                },
                mode: RetrievalMode::Semantic(SemanticMode {
                    query: user_message.clone(),
                    embedding: pre_computed_embedding,
                }),
            };
            let call = start(async move { manager.retrieve(options).await });
            // `.catch(() => null)`: a promise of its own, one tick behind the call's.
            start(async move { Fetched::Memories(call.await.ok().and_then(Result::ok)) })
        }
        _ => start(ready(Fetched::Memories(None))),
    };
    let fetched: Task<Vec<Fetched>> = all(vec![world, memories]);
    let mut section = None;
    let mut recalled = None;
    for outcome in fetched.await {
        match outcome {
            Fetched::World(world) => section = Some(world?),
            Fetched::Memories(memories) => recalled = memories,
        }
    }

    // Layer 3: project / world memory
    if let Some(section) = section {
        layers.push(section.content.as_str().into());
        content_hashes.extend(section.content_hashes.iter().map(|h| h.as_str().into()));
        project_world_summary = Some(section.summary);
        project_world_fingerprint = Some(section.fingerprint);
    }

    // Layer 4: runtime self-improvement artifacts (needs layer 3's fingerprint)
    if let Some(layer) = build_runtime_artifact_memory_layer(
        &ctx,
        ArtifactQuery {
            user_message: &user_message,
            classified_task,
            project_world_fingerprint: project_world_fingerprint.as_ref(),
            tool_names,
            chat_id: task_context.as_ref().map(|c| c.chat_id.as_str()),
            task_run_id: task_context.as_ref().and_then(|c| c.task_run_id.as_deref()),
            user_id: identity.user_id.as_deref(),
        },
    ) {
        layers.push(layer.content);
        content_hashes.extend(layer.content_hashes);
    }

    // Layer 5: cross-session execution replay, for the owner it was recorded under
    if let Some(layer) = build_trajectory_replay_memory_layer(
        &ctx,
        &user_message,
        project_world_fingerprint.as_ref(),
        &identity,
        &project_id,
    ) {
        layers.push(layer.content);
        content_hashes.extend(layer.content_hashes);
    }

    // Layer 6: open tasks/goals
    if let Some(tree) = ctx.active_goal_trees.borrow().get(&goal_scope) {
        let lines: Vec<JsString> = tree
            .nodes
            .iter()
            .filter(|(_, node)| matches!(node.status, GoalStatus::Pending | GoalStatus::Executing))
            .take(5)
            .map(|(_, node)| {
                js::concat(&[
                    &js::units("- "),
                    node.task.units(),
                    &js::units(&format!(" — {}", node.status.as_str())),
                ])
            })
            .collect();
        if !lines.is_empty() {
            layers.push(js::concat(&[
                &js::units("## Open Tasks\n"),
                js::join(&lines, "\n").units(),
            ]));
        }
    }

    // Layer 7: semantic memory
    if let Some(memories) = recalled.filter(|m| !m.is_empty()) {
        let shown = memories
            .iter()
            .map(|m| {
                Ok(clamp_memory_entry(
                    &sanitize_prompt_injection(m.entry.base.content.clone())?,
                    MAX_MEMORY_ENTRY_CHARS,
                ))
            })
            .collect::<Result<Vec<_>, PromptError>>()?;
        layers.push(js::concat(&[
            &js::units("## Relevant Memory\n"),
            js::join(&shown, "\n---\n").units(),
        ]));
        // Dedupe on what was shown.
        for (m, shown) in memories.iter().zip(&shown) {
            content_hashes.push(memory_dedup_key(&m.entry.base.content, shown)?);
        }
    }

    // Layer 8: active skill knowledge
    if let Some(layer) = skill_layer(&ctx, &user_message)? {
        layers.push(layer);
    }

    let context = if layers.is_empty() {
        JsString::new()
    } else {
        js::concat(&[
            &js::units("\n\n<!-- context-layers:start -->\n"),
            js::join(&layers, "\n\n").units(),
            &js::units("\n<!-- context-layers:end -->\n"),
        ])
    };

    Ok(ContextLayers {
        context,
        content_hashes,
        project_world_summary,
        project_world_fingerprint,
    })
}
