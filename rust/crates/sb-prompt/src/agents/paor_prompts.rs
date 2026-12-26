//! `agents/paor-prompts.ts`: the prompts of the plan, reflection and replanning phases.

use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_js::number::number_to_string;
use sb_js::{JsError, JsString};
use sb_verify::agents::prompt_targets::{
    build_creation_execution_directive, build_explicit_target_execution_directive,
};

use crate::js;

fn lines(of: &[&str]) -> Vec<JsString> {
    of.iter().map(|&s| s.into()).collect()
}

fn marked(prefix: &str, rest: &JsString) -> JsString {
    js::concat(&[&js::units(prefix), rest.units()])
}

fn status(step: &StepResult) -> &'static str {
    if step.success { "OK" } else { "FAIL" }
}

/// `${toolName}: ${summary}` behind `[OK]` or `[FAIL]`.
fn step_line(prefix: &str, step: &StepResult) -> JsString {
    js::concat(&[
        &js::units(prefix),
        &js::units(&format!("[{}] {}: ", status(step), step.tool_name)),
        step.summary.units(),
    ])
}

fn truthy(text: Option<&JsString>) -> Option<&JsString> {
    text.filter(|t| !t.is_empty())
}

/// The planning prompt: a numbered plan is asked for. With `enable_goal_detection` the model is
/// also asked to classify the request as a goal.
pub fn build_planning_prompt(
    task_description: &JsString,
    learned_insights: Option<&[JsString]>,
    enable_goal_detection: bool,
) -> Result<JsString, JsError> {
    let mut out = lines(&[
        "## PLAN Phase",
        "",
        "**Task type (identify before planning):** implementation | debugging | refactoring | explanation | Unity/ECS. Shape your approach accordingly.",
        "",
        "Create a detailed numbered plan to accomplish the following task:",
        "",
    ]);
    out.push(task_description.clone());
    out.extend(lines(&[
        "",
        "Provide a clear, step-by-step PLAN with numbered steps.",
        "Each step should be a concrete, actionable item.",
        "Start with one sentence stating your approach before listing steps.",
        "",
        "### Verification Protocol",
        "- After editing code or config, run the most relevant verification available (for example dotnet_build, dotnet_test, shell-based build/test/lint/typecheck, or a runtime smoke).",
        "- After bug fixes, verify the specific failing behavior is now clean, not just that the patch was applied.",
        "- If verification fails, keep iterating until it passes or you can clearly explain the blocker.",
        "- NEVER declare done based only on the patch; finish only after a relevant clean verification signal.",
        "",
        "### Error Recovery Order",
        "- When build/test fails, fix in dependency order: missing types → undefined symbols → type mismatches → logic errors.",
        "- After each fix, verify again. If stuck after 3 attempts, try a fundamentally different approach.",
    ]));

    let explicit = build_explicit_target_execution_directive(task_description)?;
    if !explicit.is_empty() {
        out.extend(["".into(), explicit]);
    } else {
        // Only one of the two ever applies.
        let creation = build_creation_execution_directive(task_description)?;
        if !creation.is_empty() {
            out.extend(["".into(), creation]);
        }
    }

    if let Some(insights) = learned_insights.filter(|i| !i.is_empty()) {
        out.extend(lines(&["", "### Learned Patterns", ""]));
        out.extend(insights.iter().map(|i| marked("- ", i)));
    }

    if enable_goal_detection {
        out.extend(lines(&[
            "",
            "### Goal Classification",
            "",
            "After creating the plan, evaluate if this request is a complex multi-step goal",
            "that would benefit from autonomous background execution (3+ steps, multiple tools, or",
            "significant time investment).",
            "",
            "If YES (complex goal worth autonomous execution), also output a goal tree:",
            "```goal",
            r#"{"isGoal": true, "estimatedMinutes": N, "nodes": [{"id": "s1", "task": "...", "dependsOn": []}]}"#,
            "```",
            "",
            "If NO (simple question, quick action, single tool call), do NOT output a goal block.",
            "Most messages are NOT goals. Only classify as a goal when the task genuinely requires",
            "multiple independent steps that benefit from background parallel execution.",
        ]));
    }

    Ok(js::join(&out, "\n"))
}

/// The reflection prompt: the recent step results, and CONTINUE, REPLAN or DONE is asked for.
pub fn build_reflection_prompt(
    state: &AgentState,
    provider_health_context: Option<&JsString>,
) -> JsString {
    let mut out = lines(&["## Reflection Phase", ""]);

    let from = state.step_results.len().saturating_sub(5);
    let recent = state.step_results.get(from..).unwrap_or_default();
    if !recent.is_empty() {
        out.extend(lines(&["### Recent Step Results", ""]));
        out.extend(recent.iter().map(|step| step_line("- ", step)));
        out.push("".into());
    }

    let success = state.step_results.iter().filter(|s| s.success).count();
    let failed = state.step_results.len() - success;
    out.push(format!("Results: {success} success, {failed} failures.").into());
    out.push("".into());

    if let Some(last) = state.step_results.last() {
        out.push(step_line("**Last step**: ", last));
        out.push("".into());
    }

    if failed > 0 {
        out.extend(lines(&[
            "**Root cause:** For each FAIL above, state the root cause in one sentence.",
            "",
        ]));
    }

    if state.consecutive_errors >= 3.0 {
        out.push(
            format!(
                "**WARNING**: Current approach is not working ({} consecutive errors). Consider replanning.",
                number_to_string(state.consecutive_errors)
            )
            .into(),
        );
        out.push("".into());
    }

    if let Some(health) = truthy(provider_health_context) {
        out.push(marked("**PROVIDER HEALTH**: ", health));
        out.extend(lines(&[
            "Consider this when deciding whether to CONTINUE, REPLAN, or mark DONE.",
            "If the provider has been unstable, simplifying your approach may be more productive than retrying complex operations.",
            "",
        ]));
    }

    if !state.failed_approaches.is_empty() {
        out.extend(lines(&["### Failed Approaches (do NOT repeat these)", ""]));
        out.extend(state.failed_approaches.iter().map(|a| marked("- ", a)));
        out.push("".into());
    }

    out.extend(lines(&[
        "### Meta-Cognitive Checkpoint",
        "",
        "Before deciding, briefly answer these internal checks (1 sentence each):",
        "1. **Assumptions**: What assumption am I making about the current approach?",
        "2. **Confidence**: On a scale of 1-10, how confident am I that the current approach will work?",
        "3. **Fallback**: If this approach fails, what fundamentally different strategy could I try?",
        "4. **Error velocity**: Are errors decreasing (progress) or increasing/unchanged (stuck)?",
        "",
        "**Key insight from this iteration (one sentence):** What is the most important thing you learned?",
        "",
        "Based on the results above, state your reasoning then end with EXACTLY one of these on its own line:",
        "- **CONTINUE** - proceed with the current plan",
        "- **REPLAN** - the current approach needs a new plan",
        "- **DONE** - the task is complete",
        "- **DONE_WITH_SUGGESTIONS** - task complete, but include proactive next-step recommendations for the user",
        "",
        "Only use DONE_WITH_SUGGESTIONS after you have already completed and verified the user's requested work. Never use suggestions as a substitute for continuing the task.",
        "Only choose DONE or DONE_WITH_SUGGESTIONS when recent failures are resolved and the final state has a relevant clean verification signal.",
        "If a bug fix still has failing tool output, missing verification, or contradictory evidence, choose CONTINUE or REPLAN.",
        "Your final line MUST be one of: **CONTINUE**, **REPLAN**, **DONE**, or **DONE_WITH_SUGGESTIONS**",
    ]));

    js::join(&out, "\n")
}

/// The replanning prompt: what failed, and a fundamentally different approach is asked for.
pub fn build_replanning_prompt(state: &AgentState) -> JsString {
    let mut out = lines(&["## Replanning Phase", ""]);

    if let Some(plan) = truthy(state.plan.as_ref()) {
        out.extend([
            "### Original Plan".into(),
            "".into(),
            plan.clone(),
            "".into(),
        ]);
    }

    if !state.failed_approaches.is_empty() {
        out.extend(lines(&["### Failed Approaches", ""]));
        out.extend(state.failed_approaches.iter().map(|a| marked("- ", a)));
        out.push("".into());
    }

    if let Some(reflection) = truthy(state.last_reflection.as_ref()) {
        out.extend([
            "### Last Reflection".into(),
            "".into(),
            reflection.clone(),
            "".into(),
        ]);
    }

    out.extend(lines(&[
        "The previous approach did not work. In one sentence, state WHY it failed and what root cause must change.",
        "Then create a fundamentally different plan that addresses that root cause.",
        "Avoid repeating any of the failed approaches listed above.",
        "Provide a new numbered plan with a different strategy.",
    ]));

    js::join(&out, "\n")
}

/// The current plan and iteration; empty without a plan.
pub fn build_execution_context(state: &AgentState) -> JsString {
    let Some(plan) = &state.plan else {
        return JsString::new();
    };

    let mut out: Vec<JsString> = vec![
        "## Current Plan".into(),
        "".into(),
        plan.clone(),
        "".into(),
        format!("Current iteration: {}", number_to_string(state.iteration)).into(),
    ];

    if let Some(reflection) = truthy(state.last_reflection.as_ref()) {
        let mut shown = reflection.slice(0, Some(800));
        if reflection.len() > 800 {
            shown.push_str("...");
        }
        out.extend(["".into(), "### Last Reflection".into(), "".into(), shown]);
    }

    js::join(&out, "\n")
}
