//! `agents/orchestrator-interaction-policy.ts`: plan, question and shell review without a
//! person, and the execution policy of a write.

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::{Object, Value, parse_js};
use sb_js::jsre::{self, RegExp};
use sb_js::{JsError, JsString, template_string, to_lower_case, trim_units};
use sb_security::security::shell_lexer::{ShellOperator, ShellWord, plain_commands};

use crate::re::fixed;

fixed!(
    PLAN_PLACEHOLDER_PATTERN,
    r"\b(todo|tbd|placeholder|fixme|fill in|coming soon|later)\b",
    "i"
);
fixed!(
    PLAN_WAIT_PATTERN,
    r"\b(wait for|wait on|ask user|user approval|get approval|request approval|confirm with user|before proceeding)\b",
    "i"
);
fixed!(
    PLAN_EXECUTABLE_PATTERN,
    r"\b(analy(?:se|ze)|inspect|read|search|trace|reproduce|implement|update|edit|write|refactor|run|test|verify|compare|document|review|check|measure|create|remove|rename|build|deploy)\b",
    "i"
);
fixed!(
    PERMISSION_QUESTION_PATTERN,
    r"\b(approve|approval|permission|okay|ok(?:ay)? to|should i|may i|can i|do you want me to|confirm|proceed|continue|go ahead|allowed)\b",
    "i"
);
fixed!(
    AUTO_APPROVE_OPTION_PATTERN,
    r"\b(approve|approved|continue|proceed|yes|ok|okay|go ahead|accept)\b",
    "i"
);
fixed!(
    AUTO_REJECT_OPTION_PATTERN,
    r"\b(reject|deny|cancel|stop|no)\b",
    "i"
);
fixed!(
    LOCAL_TECHNICAL_DECISION_PATTERN,
    r"\b(?:refactor|architecture|implementation|approach|path|package|dependency|library|tool|provider|framework|pattern|module|service|install|upgrade|downgrade|rename|split|merge|migration|ui|ux)\b",
    "i"
);
fixed!(
    SAFE_SHELL_SEGMENT_PATTERN,
    r"^(?:npm\s+(?:test|run\s+(?:test|build|lint|typecheck)\b)|npx\s+(?:vitest|eslint|tsc)\b|git\s+(?:status|diff|log|show|branch|rev-parse)\b|(?:rg|ls|pwd|cat|head|tail|find|sed|wc|stat|grep|test)\b|(?:vitest|eslint|tsc)\b)",
    "i"
);
fixed!(
    MUTATING_READ_TOOL_OPTION,
    r"(?:^|\s)(?:-delete\b|-exec(?:dir)?\b|-ok(?:dir)?\b|-fprint(?:f|0)?\b|-fls\b|-i(?:\.\w+)?\b|--in-place\b|-print0\s*\||--pre(?:=|\s|$)|--hostname-bin\b|--out)",
    "i"
);
fixed!(
    GIT_BRANCH_MUTATION,
    r"^git\s+branch\b.*\s(?:-[A-Za-z]*[dDmMcCf]\b|--(?:delete|move|copy|force|set-upstream-to|unset-upstream|edit-description)\b)",
    ""
);
fixed!(WHITESPACE_RUN, r"\s+", "g");
fixed!(
    SED_FLAG,
    r"^-[nEr]+$|^--(?:quiet|silent|regexp-extended)$",
    ""
);
fixed!(SED_PRINT, r"^(?:\d+|\$)(?:,(?:\d+|\$))?p$", "");
fixed!(OPTION_GLOB, r"^[-*?[]", "");
fixed!(FENCE_OPEN, r"^```json\s*", "i");
fixed!(FENCE_CLOSE, r"```$", "i");

pub const SHELL_REVIEW_SYSTEM_PROMPT: &str = r#"You are the shell safety arbiter for an autonomous coding agent.
Decide whether the proposed shell command should execute automatically.

Approve when BOTH are true:
1. The command plausibly serves the work at hand — including ordinary preparation
   for it. Reading, listing, searching or inspecting files in the project is
   normal preparation and counts as aligned, even when the stated task names a
   different step. You are judging whether the command belongs to this piece of
   work, NOT whether it performs the task's final action.
2. The command is bounded and normal for software work (build, test, lint, inspect, status, search, diff).

Reject when the command is destructive, secret-seeking, privilege-escalating,
remote-code-executing, unbounded, or aimed at something other than this work.

Do not reject a reasonable step merely because the stated task describes a later
or narrower step: an agent that has been told to read a design document may
legitimately look at the project it is about. When you do reject, say in one
clause what a safer bounded version would be, so the run has somewhere to go.

Return JSON only:
{"decision":"approve"|"reject","reason":"short reason","taskAligned":true|false,"bounded":true|false}"#;

/// How deep an array may nest before JavaScript's stack gives out.
const MAX_DEPTH: usize = 3126;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionReviewMode {
    Interactive,
    Background,
}

impl InteractionReviewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Background => "background",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionReviewMode {
    Interactive,
    Background,
    Delegated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionPolicyMode {
    UserConfirm,
    SelfManaged,
    Blocked,
}

impl ExecutionPolicyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserConfirm => "user_confirm",
            Self::SelfManaged => "self_managed",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionHardBlocker {
    ReadOnlyMode,
    PlanReviewRequired,
}

impl ExecutionHardBlocker {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnlyMode => "read_only_mode",
            Self::PlanReviewRequired => "plan_review_required",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedExecutionPolicy {
    pub mode: ExecutionPolicyMode,
    pub reason: &'static str,
    pub hard_blockers: Vec<ExecutionHardBlocker>,
}

#[derive(Clone, Copy, Debug)]
pub struct ResolveExecutionPolicyInput {
    pub execution_mode: ExecutionReviewMode,
    pub autonomous_active: bool,
    pub is_write_operation: bool,
    pub require_confirmation: bool,
    pub read_only: bool,
    pub has_plan_review_gate: bool,
}

fn is(re: &RegExp, text: &JsString) -> Result<bool, JsError> {
    re.clone().try_test(text.units())
}

fn any_is(re: &RegExp, texts: &[JsString]) -> Result<bool, JsError> {
    for text in texts {
        if is(re, text)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn replaced(re: &RegExp, text: &[u16], by: &str) -> Result<Vec<u16>, JsError> {
    let by: Vec<u16> = by.encode_utf16().collect();
    jsre::try_replace(text, &mut re.clone(), &by)
}

/// `String(value ?? "").replace(/\s+/g, " ").trim()`.
pub fn normalize_interactive_text(value: Option<&Value>) -> Result<JsString, JsError> {
    let text = string_of(value)?;
    let spaced = replaced(&WHITESPACE_RUN, text.units(), " ")?;
    Ok(JsString::from_units(trim_units(&spaced).to_vec()))
}

/// `String(value ?? "")`.
fn string_of(value: Option<&Value>) -> Result<JsString, JsError> {
    Ok(match value {
        None | Some(Value::Undefined | Value::Null) => JsString::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => {
            JsString::from(template_string(other, &mut sb_js::DepthGuard::new(MAX_DEPTH))?.as_str())
        }
    })
}

/// A shell command as it will run: trimmed at the ends, untouched inside, since a newline is a
/// command separator.
pub fn normalize_shell_command_for_review(value: Option<&Value>) -> Result<JsString, JsError> {
    let text = string_of(value)?;
    Ok(JsString::from_units(trim_units(text.units()).to_vec()))
}

pub fn resolve_execution_policy(input: ResolveExecutionPolicyInput) -> ResolvedExecutionPolicy {
    let mut hard_blockers = Vec::new();
    if input.read_only && input.is_write_operation {
        hard_blockers.push(ExecutionHardBlocker::ReadOnlyMode);
    }
    if input.has_plan_review_gate && input.is_write_operation {
        hard_blockers.push(ExecutionHardBlocker::PlanReviewRequired);
    }
    let (mode, reason) = if !hard_blockers.is_empty() {
        let reason = if hard_blockers.contains(&ExecutionHardBlocker::ReadOnlyMode) {
            "write operations are blocked because read-only mode is active"
        } else {
            "write operations are blocked until the requested plan review is cleared"
        };
        (ExecutionPolicyMode::Blocked, reason)
    } else if !input.is_write_operation {
        (
            ExecutionPolicyMode::SelfManaged,
            "non-write operations execute without interactive confirmation",
        )
    } else if !input.require_confirmation {
        (
            ExecutionPolicyMode::SelfManaged,
            "write confirmation is disabled for this run",
        )
    } else if input.execution_mode != ExecutionReviewMode::Interactive || input.autonomous_active {
        (
            ExecutionPolicyMode::SelfManaged,
            "autonomous or non-interactive execution owns write approval locally",
        )
    } else {
        (
            ExecutionPolicyMode::UserConfirm,
            "interactive write confirmation is required for this run",
        )
    };
    ResolvedExecutionPolicy {
        mode,
        reason,
        hard_blockers,
    }
}

/// `toLowerCase`, keeping lone surrogates.
fn lower(text: &JsString) -> JsString {
    if let Some(utf8) = text.to_utf8() {
        return JsString::from(to_lower_case(&utf8).as_str());
    }
    let mut out = Vec::new();
    let mut run = String::new();
    for decoded in char::decode_utf16(text.units().iter().copied()) {
        match decoded {
            Ok(c) => run.push(c),
            Err(lone) => {
                out.extend(to_lower_case(&run).encode_utf16());
                run.clear();
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    out.extend(to_lower_case(&run).encode_utf16());
    JsString::from_units(out)
}

fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(trim_units(text.units()).to_vec())
}

pub fn pick_autonomous_choice(
    options: &[JsString],
    recommended: Option<&JsString>,
) -> Result<JsString, JsError> {
    let recommended = recommended.map(|r| lower(&trimmed(r)));
    if let Some(wanted) = recommended.filter(|r| !r.is_empty())
        && let Some(found) = options.iter().find(|option| lower(option) == wanted)
    {
        return Ok(found.clone());
    }
    for option in options {
        if is(&AUTO_APPROVE_OPTION_PATTERN, option)? {
            return Ok(option.clone());
        }
    }
    for option in options {
        if !is(&AUTO_REJECT_OPTION_PATTERN, option)? {
            return Ok(option.clone());
        }
    }
    Ok(options
        .first()
        .cloned()
        .unwrap_or_else(|| JsString::from("Continue")))
}

/// The normalized, non-empty texts of `input[key]` when it is an array.
fn texts_of(input: &Object, key: &str) -> Result<Vec<JsString>, JsError> {
    let Some(Value::Array(items)) = input.get(key) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let text = normalize_interactive_text(Some(item))?;
        if !text.is_empty() {
            out.push(text);
        }
    }
    Ok(out)
}

fn answer(parts: &[&[u16]]) -> ToolExecutionResult {
    ToolExecutionResult {
        content: JsString::from_units(parts.concat()),
        is_error: Some(false),
        metadata: None,
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

pub fn review_autonomous_plan(
    input: &Object,
    mode: InteractionReviewMode,
) -> Result<ToolExecutionResult, JsError> {
    let summary = normalize_interactive_text(input.get("summary"))?;
    let reasoning = normalize_interactive_text(input.get("reasoning"))?;
    let steps = texts_of(input, "steps")?;
    let mut issues: Vec<&str> = Vec::new();
    let combined: Vec<JsString> = [&summary, &reasoning]
        .into_iter()
        .chain(&steps)
        .filter(|t| !t.is_empty())
        .cloned()
        .collect();
    let distinct = steps
        .iter()
        .map(lower)
        .collect::<std::collections::HashSet<_>>()
        .len();

    if summary.len() < 12 {
        issues.push("summary is too vague");
    }
    if steps.is_empty() {
        issues.push("steps are missing");
    }
    if steps.iter().any(|s| s.len() < 8) {
        issues.push("one or more steps are too short to execute");
    }
    if any_is(&PLAN_PLACEHOLDER_PATTERN, &combined)? {
        issues.push("plan contains placeholder language");
    }
    if any_is(&PLAN_WAIT_PATTERN, &combined)? {
        issues.push("plan still waits for user approval");
    }
    if !steps.is_empty() && distinct != steps.len() {
        issues.push("steps repeat instead of progressing");
    }
    if !steps.is_empty() && !any_is(&PLAN_EXECUTABLE_PATTERN, &steps)? {
        issues.push("steps are not concrete enough");
    }

    let mode = mode.as_str();
    Ok(answer(&[&units(&if issues.is_empty() {
        format!(
            "Autonomous plan review passed ({mode} mode). The {}-step plan is concrete, non-interactive, and executable. Proceed without waiting for user approval.",
            steps.len()
        )
    } else {
        format!(
            "Autonomous plan review rejected ({mode} mode): {}. Revise the plan with concrete, executable, non-interactive steps and continue without waiting for user approval.",
            issues.join("; ")
        )
    })]))
}

pub fn review_autonomous_question(
    input: &Object,
    mode: InteractionReviewMode,
) -> Result<ToolExecutionResult, JsError> {
    let question = normalize_interactive_text(input.get("question"))?;
    let context = normalize_interactive_text(input.get("context"))?;
    let options = texts_of(input, "options")?;
    let recommended = normalize_interactive_text(input.get("recommended"))?;
    let mut combined = question.units().to_vec();
    for part in std::iter::once(&context).chain(&options) {
        combined.push(u16::from(b' '));
        combined.extend_from_slice(part.units());
    }
    let combined = JsString::from_units(combined);
    let permission_gate = is(&PERMISSION_QUESTION_PATTERN, &combined)?
        || (any_is(&AUTO_APPROVE_OPTION_PATTERN, &options)?
            && any_is(&AUTO_REJECT_OPTION_PATTERN, &options)?);
    let technical_choice = is(&LOCAL_TECHNICAL_DECISION_PATTERN, &combined)?;
    let mode = mode.as_str();

    if question.is_empty() {
        return Ok(answer(&[&units(&format!(
            "Autonomous question review rejected ({mode} mode): question is missing. Do not wait for user input. Make the safest reasonable assumption from the task context and continue."
        ))]));
    }
    if !options.is_empty() {
        let choice = pick_autonomous_choice(&options, Some(&recommended))?;
        let rationale = if technical_choice {
            "this is a local technical decision, so Strada should choose and continue"
        } else if permission_gate {
            "this is a permission/confirmation gate, not a true blocker"
        } else {
            "no interactive user is available in this execution mode"
        };
        return Ok(answer(&[
            &units(&format!(
                "Autonomous question review ({mode} mode): {rationale}. Selected \""
            )),
            choice.units(),
            &units("\" and approved continued execution."),
        ]));
    }
    Ok(answer(&[&units(&format!(
        "Autonomous question review ({mode} mode): no interactive user is available. Make the safest reasonable assumption, state it briefly, and continue without waiting."
    ))]))
}

pub fn format_requested_plan(input: &Object) -> Result<Option<JsString>, JsError> {
    let summary = normalize_interactive_text(input.get("summary"))?;
    let reasoning = normalize_interactive_text(input.get("reasoning"))?;
    let steps = texts_of(input, "steps")?;
    if summary.is_empty() || steps.is_empty() {
        return Ok(None);
    }
    let mut out = JsString::from("Plan: ");
    out.push(&summary);
    out.push_str("\n\nSteps:");
    for (index, step) in steps.iter().enumerate() {
        out.push_str(&format!("\n{}. ", index + 1));
        out.push(step);
    }
    if !reasoning.is_empty() {
        out.push_str("\n\nReasoning: ");
        out.push(&reasoning);
    }
    Ok(Some(out))
}

/// The reviewer's JSON object (or array), from the reply as it is, out of a fence, or between
/// its outermost braces.
pub fn parse_shell_review_decision(text: &JsString) -> Result<Option<Value>, JsError> {
    let whole = trim_units(text.units()).to_vec();
    let opened = replaced(&FENCE_OPEN, &whole, "")?;
    let unfenced = replaced(&FENCE_CLOSE, &opened, "")?;
    let mut candidates = vec![whole.clone(), trim_units(&unfenced).to_vec()];
    let start = whole.iter().position(|&u| u == u16::from(b'{'));
    let end = whole.iter().rposition(|&u| u == u16::from(b'}'));
    if let (Some(start), Some(end)) = (start, end)
        && end > start
        && let Some(braced) = whole.get(start..=end)
    {
        candidates.push(braced.to_vec());
    }
    for candidate in candidates {
        if candidate.is_empty() {
            continue;
        }
        if let Ok(parsed) = parse_js(&JsString::from_units(candidate))
            && matches!(parsed, Value::Object(_) | Value::Array(_))
        {
            return Ok(Some(parsed));
        }
    }
    Ok(None)
}

/// sed that only prints a line range: its `w`, `e` and `r` commands write, run and read files.
fn sed_only_prints(words: &[ShellWord]) -> Result<bool, JsError> {
    let text = |re: &RegExp, value: &str| crate::re::test(re, value);
    if words.first().is_none_or(|w| w.value != "sed") {
        return Ok(true);
    }
    let mut script = None;
    for word in words.iter().skip(1) {
        let value = word.value.as_str();
        if text(&SED_FLAG, value)? {
            continue;
        }
        if value.starts_with('-') {
            return Ok(false);
        }
        if script.is_none() {
            script = Some(value);
            if !text(&SED_PRINT, value)? {
                return Ok(false);
            }
        }
    }
    Ok(script.is_some())
}

/// Only `&&` lists of plain commands are judged; a newline, a substitution, a redirection or a
/// heredoc leaves the command unapproved.
pub fn is_safe_shell_fallback(command: &str) -> Result<bool, JsError> {
    let Some(commands) = plain_commands(sb_js::trim(command), &[ShellOperator::And], None)? else {
        return Ok(false);
    };
    for words in commands {
        // An expansion's value, or a glob that can expand to an option, is not read here.
        for word in &words {
            if !word.expands.is_empty()
                || (word.glob && crate::re::test(&OPTION_GLOB, &word.value)?)
            {
                return Ok(false);
            }
        }
        let segment = words
            .iter()
            .map(|w| w.value.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if !(crate::re::test(&SAFE_SHELL_SEGMENT_PATTERN, &segment)?
            && !crate::re::test(&MUTATING_READ_TOOL_OPTION, &segment)?
            && !crate::re::test(&GIT_BRANCH_MUTATION, &segment)?
            && sed_only_prints(&words)?)
        {
            return Ok(false);
        }
    }
    Ok(true)
}
