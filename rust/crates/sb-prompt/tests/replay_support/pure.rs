//! The synchronous operations.

use std::rc::Rc;

use sb_config::config::strada_deps::{
    McpRefusal, StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_contracts::LocalFuture;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_contracts::goals::types::{GoalNodes, GoalTree};
use sb_contracts::vault::vault_interface::VaultQuery;
use sb_js::json::{Object, Value};
use sb_prompt::PromptError;
use sb_prompt::agents::context::strada_knowledge as sk;
use sb_prompt::agents::orchestrator_text_utils as tu;
use sb_prompt::agents::{paor_prompts, tool_schema_budget, unknown_tool_hint};
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::IdentityState;

use super::*;

pub fn run(op: &str, input: &Value) -> Result<Value, PromptError> {
    let f = |key: &str| at(input, key);
    Ok(match op {
        "text" => text(input)?,
        "identity" => identity(input)?,
        "paor" => paor(input)?,
        "unknown" => {
            let name = text_of(f("name"));
            let registered = strings(f("registered"));
            object([
                (
                    "suggestion",
                    or_null(unknown_tool_hint::suggest_tool(&name, &registered)?),
                ),
                (
                    "message",
                    unknown_tool_hint::unknown_tool_message(&name, &registered)?.into(),
                ),
            ])
        }
        "budget" => budget(input)?,
        "static" => object([
            ("preamble", sk::STRADA_AGENT_PREAMBLE.into()),
            ("framework", sk::STRADA_STATIC_FRAMEWORK_KNOWLEDGE.into()),
            ("system", sk::strada_system_prompt().into()),
            ("manifest", sk::build_capability_manifest().into()),
            (
                "languages",
                list(
                    ["en", "tr", "ja", "ko", "zh", "de", "es", "fr"]
                        .map(|code| list(vec![code.into(), tu::language_display_name(code).into()]))
                        .to_vec(),
                ),
            ),
        ]),
        "identitySection" => {
            let state = IdentityState {
                agent_uuid: "u".to_owned(),
                agent_name: text_of(f("agentName")),
                first_boot_ts: num(f("firstBootTs")),
                boot_count: num(f("bootCount")),
                cumulative_uptime_ms: num(f("cumulativeUptimeMs")),
                last_activity_ts: num(f("lastActivityTs")),
                total_messages: 0.0,
                total_tasks: 0.0,
                project_context: js(f("projectContext")),
                clean_shutdown: true,
                previous_session_activity_ts: None,
            };
            sk::build_identity_section(&state)?.into()
        }
        "crash" => {
            let tree = GoalTree {
                root_id: "r".into(),
                session_id: "s".to_owned(),
                task_description: "t".into(),
                nodes: GoalNodes::new(),
                created_at: 0.0,
                plan_summary: None,
            };
            sk::build_crash_notification_section(&CrashRecoveryContext {
                was_crash: true,
                downtime_ms: num(f("downtimeMs")),
                last_activity_ts: num(f("lastActivityTs")),
                boot_count: num(f("bootCount")),
                interrupted_trees: vec![tree; num(f("trees")) as usize],
                interrupted_trees_measured: flag(f("measured")),
            })?
            .into()
        }
        "hints" => {
            let vault = f("vault");
            let vault = vault.get("indexing").map(|indexing| sk::VaultAvailability {
                indexed_file_count: num(at(vault, "indexedFileCount")),
                framework_file_count: num(at(vault, "frameworkFileCount")),
                indexing: flag(indexing),
            });
            sk::build_tool_usage_hints(vault.as_ref()).into()
        }
        "render" => {
            let results: Vec<sk::VaultResults> = items(f("results"))
                .iter()
                .map(|r| sk::VaultResults {
                    id: opt_text(at(r, "id")),
                    hits: items(at(r, "hits"))
                        .iter()
                        .map(|h| hit(at(h, "chunk")))
                        .collect(),
                })
                .collect();
            sk::render_vault_context(&results, opt_num(f("max")))?.into()
        }
        "vaultContext" => vault_context(input)?,
        "world" => {
            let root = text_of(f("root"));
            let given = matches!(f("analysis"), Value::Object(_)).then(|| analysis(f("analysis")));
            let summary = given.as_ref().map(sk::build_analysis_summary).transpose()?;
            let section = sk::build_project_world_memory_section(&root, given.as_ref())?;
            object([
                ("summary", or_null(summary)),
                ("section", section_value(&section)),
                ("project", sk::build_project_context(&root).into()),
            ])
        }
        "deps" => deps(input)?,
        other => panic!("no operation {other}"),
    })
}

fn section_value(section: &sk::ProjectWorldMemorySection) -> Value {
    object([
        ("content", section.content.as_str().into()),
        (
            "contentHashes",
            list(
                section
                    .content_hashes
                    .iter()
                    .map(|h| h.as_str().into())
                    .collect(),
            ),
        ),
        ("summary", section.summary.as_str().into()),
        ("fingerprint", section.fingerprint.clone().into()),
    ])
}

fn hit(chunk: &Value) -> sk::RenderHit {
    sk::RenderHit {
        path: text_of(at(chunk, "path")),
        content: js(at(chunk, "content")),
        start_line: opt_num(at(chunk, "startLine")),
        end_line: opt_num(at(chunk, "endLine")),
    }
}

struct Vault {
    spec: Value,
    calls: Calls,
}

impl sk::ProjectVault for Vault {
    fn id(&self) -> String {
        text_of(at(&self.spec, "id"))
    }

    fn query(
        &self,
        q: VaultQuery,
    ) -> LocalFuture<'static, Result<Vec<sk::RenderHit>, PromptError>> {
        let mut query = Object::new();
        query.insert("text", q.text.clone());
        if let Some(top_k) = q.top_k {
            query.insert("topK", top_k);
        }
        if let Some(budget) = q.budget_tokens {
            query.insert("budgetTokens", budget);
        }
        if let Some(focus) = &q.focus_files {
            query.insert(
                "focusFiles",
                list(focus.iter().map(|p| p.as_str().into()).collect()),
            );
        }
        note(&self.calls, vec![self.id().into(), Value::Object(query)]);
        let answer = if flag(at(&self.spec, "fails")) {
            Err(PromptError::Thrown(text_of(at(&self.spec, "message"))))
        } else {
            Ok(items(at(&self.spec, "hits")).iter().map(hit).collect())
        };
        Box::pin(std::future::ready(answer))
    }
}

fn vault_context(input: &Value) -> Result<Value, PromptError> {
    let calls = Calls::default();
    let vaults = items(at(input, "vaults"));
    let shared = calls.clone();
    let mark = mark();
    let request = sk::VaultProjectContextInput {
        vaults: Box::new(move || {
            vaults
                .iter()
                .map(|spec| {
                    Rc::new(Vault {
                        spec: spec.clone(),
                        calls: shared.clone(),
                    }) as Rc<dyn sk::ProjectVault>
                })
                .collect()
        }),
        user_message: js(at(input, "message")),
        context_budget: opt_num(at(input, "budget")),
        focus_files: matches!(at(input, "focus"), Value::Array(_))
            .then(|| strings(at(input, "focus"))),
    };
    let text = sb_rt::run(sk::build_vault_project_context(request)).unwrap()?;
    Ok(object([
        ("text", text.into()),
        ("calls", list(calls.take())),
        ("logs", logs_since(&mark)),
    ]))
}

fn deps(input: &Value) -> Result<Value, PromptError> {
    let status = at(input, "status");
    let s = |key: &str| at(status, key);
    let status = matches!(status, Value::Object(_)).then(|| StradaDepsStatus {
        core_installed: flag(s("coreInstalled")),
        core_path: opt_js(s("corePath")),
        modules_installed: flag(s("modulesInstalled")),
        modules_path: opt_js(s("modulesPath")),
        modules_checkout: matches!(s("modulesCheckout"), Value::Object(_)).then(|| {
            let c = s("modulesCheckout");
            StradaFrameworkCheckout {
                path: text_of(at(c, "path")),
                source: if text_of(at(c, "source")) == "configured-path" {
                    StradaDepInstallSource::ConfiguredPath
                } else {
                    StradaDepInstallSource::SiblingCheckout
                },
                version: at(c, "version").clone(),
                commit: opt_text(at(c, "commit")),
            }
        }),
        mcp_installed: flag(s("mcpInstalled")),
        mcp_path: opt_text(s("mcpPath")),
        mcp_version: s("mcpVersion").clone(),
        mcp_refused: matches!(s("mcpRefused"), Value::Object(_)).then(|| McpRefusal {
            path: text_of(at(s("mcpRefused"), "path")),
            reason: text_of(at(s("mcpRefused"), "reason")),
        }),
        ..StradaDepsStatus::default()
    });
    let project = opt_text(at(input, "project"));
    let vaults =
        matches!(at(input, "vaults"), Value::Array(_)).then(|| strings(at(input, "vaults")));
    let named = |name: &str| vaults.as_ref().is_some_and(|v| v.iter().any(|x| x == name));
    let options = sk::DepsContextOptions {
        project_path: project.as_deref(),
        vault_named: vaults.is_some().then_some(&named as &dyn Fn(&str) -> bool),
    };
    Ok(sk::build_deps_context(status.as_ref(), &options)?.into())
}

struct Linked {
    answer: Value,
    calls: Calls,
}

impl tu::IdentityLinkResolver for Linked {
    fn resolve_linked_identity(
        &self,
        channel: &str,
        user: &str,
    ) -> Result<Option<String>, PromptError> {
        note(&self.calls, vec![channel.into(), user.into()]);
        Ok(opt_text(&self.answer))
    }
}

fn identity(input: &Value) -> Result<Value, PromptError> {
    let calls = Calls::default();
    let chat = text_of(at(input, "chat"));
    let user = opt_text(at(input, "user"));
    let conv = opt_text(at(input, "conv"));
    let channel = opt_text(at(input, "channel"));
    let store = input
        .get("link")
        .filter(|a| !matches!(a, Value::Undefined))
        .map(|answer| Linked {
            answer: answer.clone(),
            calls: calls.clone(),
        });
    let key = tu::resolve_identity_key(
        &chat,
        user.as_deref(),
        conv.as_deref(),
        store.as_ref().map(|s| s as &dyn tu::IdentityLinkResolver),
        channel.as_deref(),
    )?;
    Ok(object([
        (
            "scope",
            tu::resolve_conversation_scope(&chat, conv.as_deref()).into(),
        ),
        (
            "owner",
            or_null(tu::resolve_conversation_owner(
                user.as_deref(),
                conv.as_deref(),
            )),
        ),
        ("key", key.into()),
        ("calls", list(calls.take())),
    ]))
}

fn text(input: &Value) -> Result<Value, PromptError> {
    let prompt = js(at(input, "prompt"));
    let latest = at(input, "latest");
    let latest = matches!(latest, Value::Object(_)).then(|| tu::DirectiveProfile {
        display_name: opt_js(at(latest, "displayName")),
        preferences: at(latest, "preferences").clone(),
    });
    let personas: Option<Vec<_>> = at(input, "personas")
        .as_array()
        .map(|p| p.iter().map(js).collect());
    let updates = tu::extract_natural_language_directive_updates(
        latest.as_ref(),
        &prompt,
        personas.as_deref(),
        Some(1_900_000_000_000.0),
        opt_num(at(input, "hours")),
    )?;
    let mut u = Object::new();
    if let Some(v) = updates.language {
        u.insert("language", v);
    }
    if let Some(v) = updates.display_name {
        u.insert("displayName", v);
    }
    if let Some(v) = updates.active_persona {
        u.insert("activePersona", v);
    }
    if let Some(v) = updates.preferences {
        u.insert("preferences", Value::Object(v));
    }
    if let Some(mode) = updates.autonomous_mode {
        let mut m = Object::new();
        m.insert("enabled", mode.enabled);
        if let Some(expires) = mode.expires_at {
            m.insert("expiresAt", expires);
        }
        u.insert("autonomousMode", Value::Object(m));
    }
    let format = tu::detect_response_format_preference(&prompt)?;
    let active = tu::detect_active_persona_preference(&prompt, personas.as_deref().unwrap_or(&[]))?;
    Ok(object([
        ("updates", Value::Object(u)),
        (
            "literal",
            or_null(tu::extract_exact_response_literal(&prompt)?),
        ),
        (
            "directive",
            tu::build_exact_response_directive(&prompt)?.into(),
        ),
        (
            "visible",
            tu::apply_visible_response_contract(&prompt, &js(at(input, "reply")))?.into(),
        ),
        (
            "verbosity",
            or_null(tu::detect_verbosity_preference(&prompt)?),
        ),
        (
            "style",
            or_null(tu::detect_communication_style_preference(&prompt)?),
        ),
        (
            "format",
            object([
                ("format", or_null(format.format)),
                ("instruction", or_null(format.instruction)),
            ]),
        ),
        (
            "persona",
            or_null(tu::detect_assistant_persona_preference(&prompt)?),
        ),
        (
            "personality",
            or_null(tu::detect_assistant_personality_preference(&prompt)?),
        ),
        ("active", or_null(active)),
        ("language", or_null(tu::detect_language_from_text(&prompt)?)),
        ("tail", tu::trim_directive_tail(&prompt)?.into()),
        ("pref", tu::sanitize_preference_text(&prompt, 160)?.into()),
        ("short", tu::sanitize_preference_text(&prompt, 7)?.into()),
        ("display", tu::sanitize_display_name(&prompt)?.into()),
        (
            "focus",
            list(
                sk::focus_files_from_message(&prompt)?
                    .into_iter()
                    .map(Into::into)
                    .collect(),
            ),
        ),
    ]))
}

fn paor(input: &Value) -> Result<Value, PromptError> {
    let s = at(input, "state");
    let state = AgentState {
        phase: AgentPhase::Planning,
        task_description: js(at(s, "taskDescription")),
        iteration: num(at(s, "iteration")),
        plan: opt_js(at(s, "plan")),
        step_results: items(at(s, "stepResults"))
            .iter()
            .map(|r| StepResult {
                tool_name: text_of(at(r, "toolName")),
                success: flag(at(r, "success")),
                summary: js(at(r, "summary")),
                timestamp: num(at(r, "timestamp")),
                error_category: None,
                input_signature: None,
                target_path: None,
                command: None,
            })
            .collect(),
        consequential_step_count: None,
        failed_approaches: items(at(s, "failedApproaches")).iter().map(js).collect(),
        reflection_count: 0.0,
        last_reflection: opt_js(at(s, "lastReflection")),
        consecutive_errors: num(at(s, "consecutiveErrors")),
        learned_insights: Vec::new(),
        reflection_override_count: 0.0,
        loop_detection_blocked: false,
    };
    let insights: Option<Vec<_>> = at(input, "insights")
        .as_array()
        .map(|i| i.iter().map(js).collect());
    let health = opt_js(at(input, "health"));
    Ok(object([
        (
            "planning",
            paor_prompts::build_planning_prompt(
                &js(at(input, "task")),
                insights.as_deref(),
                flag(at(input, "goal")),
            )?
            .into(),
        ),
        (
            "reflection",
            paor_prompts::build_reflection_prompt(&state, health.as_ref()).into(),
        ),
        (
            "replanning",
            paor_prompts::build_replanning_prompt(&state).into(),
        ),
        (
            "execution",
            paor_prompts::build_execution_context(&state).into(),
        ),
    ]))
}

fn budget(input: &Value) -> Result<Value, PromptError> {
    let definitions: Vec<ToolDefinition> = items(at(input, "definitions"))
        .iter()
        .map(|d| ToolDefinition {
            name: text_of(at(d, "name")),
            description: text_of(at(d, "description")),
            input_schema: at(d, "input_schema")
                .as_object()
                .cloned()
                .unwrap_or_default(),
        })
        .collect();
    let top = opt_num(at(input, "top")).map(|n| n as usize);
    let b = tool_schema_budget::summarize_tool_schema_sizes(&definitions, top)?;
    Ok(object([
        ("tools", b.tools.into()),
        ("totalChars", b.total_chars.into()),
        (
            "largest",
            list(
                b.largest
                    .iter()
                    .map(|s| object([("name", s.name.as_str().into()), ("chars", s.chars.into())]))
                    .collect(),
            ),
        ),
        ("largestShare", b.largest_share.into()),
    ]))
}
