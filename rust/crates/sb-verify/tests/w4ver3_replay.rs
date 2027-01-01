//! Cases recorded from the original (`fixtures/sb-verify/W4-VER3/record.ts`): `cases.json`, and
//! `heldout.json` of another seed, recorded after the port matched. `check.json` (`check.ts`) is
//! the independent check's. `SB_HELD_OUT` names one more.
//!
//! The text the phrase functions return is only ever matched, so it is compared with a lone
//! surrogate read as U+FFFD.

#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_replay::{Case, Outcome, TempDir, object, to_number};
use sb_verify::agents::autonomy::clarification_review::*;
use sb_verify::agents::autonomy::completion_review::*;
use sb_verify::agents::autonomy::completion_review_answers::{FailureAnswer, file_on_path};
use sb_verify::agents::autonomy::failure_settlement::*;
use sb_verify::agents::autonomy::own_failure_phrases::*;
use sb_verify::agents::autonomy::self_verification::VerificationState;
use sb_verify::agents::autonomy::verifier_pipeline::*;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::*;
use sb_verify::agents::autonomy::visibility_boundary::*;
use sb_verify::agents::autonomy::visibility_review::*;
use sb_verify::agents::prompt_targets::*;

static NULL: Value = Value::Null;

fn s(v: impl AsRef<str>) -> Value {
    Value::from(v.as_ref())
}
fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
fn n(v: usize) -> Value {
    Value::from(v as f64)
}
fn b(v: bool) -> Value {
    Value::from(v)
}
fn arr<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}
fn texts_value(items: &[JsString]) -> Value {
    arr(items, js)
}
fn strings(items: &[String]) -> Value {
    arr(items, |i| s(i))
}
/// An object of the members that are there.
fn members<const N: usize>(members: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (JsString::from(k), v)))
            .collect::<Object>(),
    )
}
fn undefined(v: &Value) -> bool {
    v.get("$js").is_some_and(|kind| text(kind) == "undefined")
}
/// `null`, and the recorder's `undefined`, are nothing.
fn given(v: &Value) -> Option<&Value> {
    (!matches!(v, Value::Null) && !undefined(v)).then_some(v)
}
fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
fn jstr(v: &Value) -> JsString {
    v.as_str().cloned().unwrap_or_default()
}
fn text(v: &Value) -> String {
    jstr(v).to_string_lossy()
}
fn opt_text(v: &Value) -> Option<String> {
    given(v).map(text)
}
fn opt_js(v: &Value) -> Option<JsString> {
    given(v).map(jstr)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap_or_default()
}
fn texts(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}
fn jstrs(v: &Value) -> Vec<JsString> {
    list(v).iter().map(jstr).collect()
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
fn names(v: &Value) -> Option<Vec<String>> {
    given(v).map(texts)
}

fn step(v: &Value) -> StepResult {
    StepResult {
        tool_name: text(field(v, "toolName")),
        success: flag(field(v, "success")),
        summary: jstr(field(v, "summary")),
        timestamp: to_number(field(v, "timestamp")),
        error_category: None,
        input_signature: opt_text(field(v, "inputSignature")),
        target_path: opt_js(field(v, "targetPath")),
        command: opt_js(field(v, "command")),
    }
}

fn state(task: &Value, steps: &Value) -> AgentState {
    AgentState {
        phase: AgentPhase::Executing,
        step_results: list(steps).iter().map(step).collect(),
        ..create_initial_state(jstr(task))
    }
}

fn verification(v: &Value) -> VerificationState {
    VerificationState {
        pending_files: texts(field(v, "pendingFiles")),
        touched_files: texts(field(v, "touchedFiles")),
        has_compilable_changes: flag(field(v, "hasCompilableChanges")),
        last_build_ok: None,
        last_verification_at: given(field(v, "lastVerificationAt")).map(to_number),
        unity_console_errors: jstrs(field(v, "unityConsoleErrors")),
        unity_error_resolution_attempts: given(field(v, "unityErrorResolutionAttempts"))
            .map_or(0, |v| to_number(v) as u32),
        build_gate_exhausted: flag(field(v, "buildGateExhausted")),
    }
}

fn log_entry(v: &Value) -> ReviewLogEntry {
    ReviewLogEntry {
        timestamp: text(field(v, "timestamp")),
        timestamp_ms: given(field(v, "timestampMs")).map(to_number),
        level: text(field(v, "level")),
        message: jstr(field(v, "message")),
        meta: field(v, "meta").as_object().cloned(),
    }
}

fn log_value(e: &ReviewLogEntry) -> Value {
    members([
        ("timestamp", Some(s(&e.timestamp))),
        ("level", Some(s(&e.level))),
        ("message", Some(js(&e.message))),
        ("timestampMs", e.timestamp_ms.map(Value::from)),
        ("meta", e.meta.clone().map(Value::Object)),
    ])
}

fn answer_value(a: &FailureAnswer) -> Value {
    members([
        ("tool", Some(s(&a.tool))),
        ("error", Some(js(&a.error))),
        ("failedTarget", a.failed_target.as_ref().map(js)),
        ("kind", Some(s(a.kind.as_str()))),
        ("answerTarget", a.answer_target.as_ref().map(js)),
        ("blockedBy", a.blocked_by.as_ref().map(s)),
    ])
}

fn evidence_members(e: &CompletionReviewEvidence) -> Object {
    let value = members([
        ("touchedFiles", Some(strings(&e.touched_files))),
        ("recentFailures", Some(texts_value(&e.recent_failures))),
        (
            "recentFailuresRetriedOk",
            Some(b(e.recent_failures_retried_ok)),
        ),
        (
            "recentFailureAnswers",
            e.recent_failure_answers
                .as_ref()
                .map(|a| arr(a, answer_value)),
        ),
        ("recentSteps", Some(texts_value(&e.recent_steps))),
        ("totalStepCount", Some(n(e.total_step_count))),
        ("inspectionStepCount", Some(n(e.inspection_step_count))),
        ("verificationStepCount", Some(n(e.verification_step_count))),
        ("mutationStepCount", Some(n(e.mutation_step_count))),
        (
            "recentLogIssues",
            Some(arr(&e.recent_log_issues, log_value)),
        ),
    ]);
    value.as_object().cloned().unwrap_or_default()
}

fn profile_value(p: &PromptTargetProfile) -> Value {
    object([
        ("targets", texts_value(&p.targets)),
        ("hasExplicitTargets", b(p.has_explicit_targets)),
        ("isBoundedTargetSet", b(p.is_bounded_target_set)),
        ("hasEphemeralRootTarget", b(p.has_ephemeral_root_target)),
        ("allTargetsNonCompilable", b(p.all_targets_non_compilable)),
        ("hasCompilableTarget", b(p.has_compilable_target)),
    ])
}

fn tooling_value(t: &VerificationToolingRecord) -> Value {
    let checks = |c: &Option<
        sb_verify::agents::autonomy::verifier_pipeline_project_checks::ProjectCheckRecord,
    >| { c.as_ref().map_or(Value::Null, |c| c.to_value()) };
    members([
        ("source", Some(s(TOOLING_SOURCE))),
        ("offered", Some(n(t.offered))),
        ("checkTools", Some(strings(&t.check_tools))),
        ("projectChecks", Some(checks(&t.project_checks))),
        ("treeRead", Some(s(t.tree_read_text()))),
        ("pathlessWriters", Some(strings(&t.pathless_writers))),
        (
            "projectRoot",
            t.copied_from
                .as_ref()
                .and_then(|c| c.project_root.as_ref().map(s)),
        ),
        (
            "projectRootChecks",
            t.copied_from.as_ref().map(|c| checks(&c.checks)),
        ),
    ])
}

fn decision_value(d: &UnverifiableDecision) -> Value {
    members([
        ("opens", Some(b(d.opens))),
        (
            "inputs",
            Some(arr(&d.inputs, |r| {
                let value = ("value", s(&r.value));
                let unknown = ("whenUnknown", s(r.when_unknown));
                // The original spreads the first two rows from a base without the value.
                let spread = r.input.starts_with("a tool") || r.input.starts_with("the project");
                let (third, fourth) = if spread {
                    (unknown, value)
                } else {
                    (value, unknown)
                };
                object([
                    ("input", s(r.input)),
                    ("source", s(r.source)),
                    third,
                    fourth,
                    ("effect", s(r.effect.as_str())),
                ])
            })),
        ),
        ("ask", Some(b(d.ask))),
        ("nothingCanCheck", Some(s(&d.nothing_can_check))),
        ("notice", d.notice.as_ref().map(js)),
    ])
}

fn check_value(c: &VerifierCheck) -> Value {
    members([
        ("name", Some(s(c.name.as_str()))),
        ("status", Some(s(c.status.as_str()))),
        ("summary", Some(js(&c.summary))),
        ("escalate", c.escalate.map(b)),
        ("gate", c.gate.as_ref().map(js)),
    ])
}

fn boundary_value(d: &InteractionBoundaryDecision) -> Value {
    members([
        ("kind", Some(s(d.kind.as_str()))),
        ("reason", Some(s(&d.reason))),
        ("visibleText", d.visible_text.as_ref().map(js)),
        ("gate", d.gate.as_ref().map(s)),
    ])
}

fn evidence_value(e: &VerifierPipelineEvidence) -> Value {
    let mut out = evidence_members(e);
    out.insert("task", object([("type", s(&e.task.r#type))]));
    out.insert("hasTerminalFailureReport", e.has_terminal_failure_report);
    out.insert("conformanceRequired", e.conformance_required);
    out.insert("consecutiveSameErrors", n(e.consecutive_same_errors));
    out.insert(
        "repeatedErrorSignature",
        e.repeated_error_signature.as_ref().map_or(Value::Null, js),
    );
    if let Some(tooling) = &e.verification_tooling {
        out.insert(
            "verificationTooling",
            tooling.as_ref().map_or(Value::Null, tooling_value),
        );
    }
    if let Some(decision) = &e.unverifiable_decision {
        out.insert("unverifiableDecision", decision_value(decision));
    }
    Value::Object(out)
}

fn review_task(kind: &str) -> ReviewTask {
    ReviewTask {
        r#type: kind.to_owned(),
        complexity: TaskComplexity::Simple,
        criticality: TaskCriticality::Low,
    }
}

fn build(root: &str, entries: &[Value]) {
    std::fs::create_dir_all(root).unwrap();
    for (at, entry) in entries.iter().enumerate() {
        let entry = list(entry);
        let (kind, path) = (text(&entry[0]), text(&entry[1]));
        let content = entry.get(2).map(text).unwrap_or_default();
        let full = format!("{root}/{path}");
        std::fs::create_dir_all(Path::new(&full).parent().unwrap()).unwrap();
        match kind.as_str() {
            "dir" => std::fs::create_dir_all(&full).unwrap(),
            "link" => {
                // Windows settles at the making of a link whether it is one to a folder, so a
                // folder that a later entry writes into is made before the link to it.
                let below = format!("{content}/");
                if cfg!(windows)
                    && entries[at + 1..]
                        .iter()
                        .any(|next| text(&list(next)[1]).starts_with(&below))
                {
                    let beside = Path::new(&full).parent().unwrap().join(&content);
                    std::fs::create_dir_all(beside).unwrap();
                }
                let _ = sb_log::node_fs::symlink(&content, &full);
            }
            _ => std::fs::write(&full, content).unwrap(),
        }
    }
}

fn world() -> (TempDir, String) {
    let temp = TempDir::new().unwrap();
    let real = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let real = real.to_string_lossy().into_owned();
    // A second spelling of the project's folder.
    #[cfg(unix)]
    std::os::unix::fs::symlink("p", format!("{real}/link")).unwrap();
    // `p` is built after: the link is told to be one to a folder, as Node finds it then.
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir("p", format!("{real}\\link")).unwrap();
    (temp, real)
}

/// `text.split(from).join(to)`.
fn replaced(text: &JsString, from: &str, to: &str) -> Value {
    let mut out = JsString::new();
    let mut at = 0;
    while let Some(found) = text.index_of(&from.into(), at) {
        out.push(&text.slice(at as i64, Some(found as i64)));
        out.push_str(to);
        at = found + sb_js::len16(from);
    }
    out.push(&text.slice(at as i64, None));
    Value::String(out)
}

fn masked(value: &Value, dir: &str) -> Value {
    match value {
        Value::String(text) => replaced(text, dir, "$T"),
        Value::Array(items) => arr(items, |i| masked(i, dir)),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, v)| (k.clone(), masked(v, dir))).collect())
        }
        other => other.clone(),
    }
}

fn pipeline(input: &[Value]) -> Result<Value, JsError> {
    reset_no_work_evidence_gates();
    let (_temp, dir) = world();
    let entries = list(&input[0]);
    build(&format!("{dir}/p"), entries);
    let mut lease: Vec<Value> = entries.to_vec();
    lease.push(Value::Array(vec![
        s("file"),
        s(".strada-lease-owner.json"),
        s("{}"),
    ]));
    build(&format!("{dir}/lease"), &lease);
    // A lease that left everything out but the readme.
    let file = |path: &str, text: &str| Value::Array(vec![s("file"), s(path), s(text)]);
    build(
        &format!("{dir}/bare"),
        &[
            file("README.md", "# p\n"),
            file(".strada-lease-owner.json", "{}"),
        ],
    );
    let mut out = Vec::new();
    for c in list(&input[1]) {
        let at = |p: &Value| {
            opt_text(p).map(|p| {
                if p.is_empty() {
                    p
                } else {
                    sb_js::path::join(&[&dir, &p])
                }
            })
        };
        let tools_root = opt_text(field(c, "toolsRoot")).map(|kind| {
            if kind == "root" {
                ToolsRoot {
                    path: sb_js::path::join(&[&dir, "p"]),
                    source: ToolsRootSource::ProjectRoot,
                }
            } else {
                ToolsRoot {
                    path: sb_js::path::join(&[&dir, if kind == "bare" { "bare" } else { "lease" }]),
                    source: ToolsRootSource::Lease,
                }
            }
        });
        let project = if opt_text(field(c, "toolsRoot")).as_deref() == Some("lease-nop") {
            None
        } else {
            at(field(c, "projectPath"))
        };
        let prompt = jstr(field(c, "prompt"));
        let draft = jstr(field(c, "draft"));
        let task = review_task(&text(field(c, "type")));
        let placed = |text: JsString| replaced(&text, "$T", &dir);
        let mut agent = state(
            &placed(jstr(field(c, "taskDescription"))),
            field(c, "steps"),
        );
        for step in &mut agent.step_results {
            if let Some(target) = &mut step.target_path {
                *target = jstr(&placed(target.clone()));
            }
        }
        let verified = verification(field(c, "verification"));
        let build_gate = opt_js(field(c, "buildGate"));
        let conformance_gate = opt_js(field(c, "conformanceGate"));
        let logs: Vec<ReviewLogEntry> = list(field(c, "logs")).iter().map(log_entry).collect();
        let chat = text(field(c, "chatId"));
        let started = to_number(field(c, "startedAt"));
        let tools = names(field(c, "tools"));
        let plan = plan_verifier_pipeline(&VerifierPipelineParams {
            prompt: &prompt,
            draft: &draft,
            state: &agent,
            task: &task,
            verification_state: &verified,
            build_verification_gate: build_gate.as_ref(),
            conformance_gate: conformance_gate.as_ref(),
            log_entries: &logs,
            chat_id: &chat,
            task_started_at_ms: started,
            build_tools_available: given(field(c, "buildTools")).map(flag),
            available_tool_names: tools.as_deref(),
            project_path: project.as_deref(),
            tools_root: tools_root.as_ref(),
        })?;
        let notice = take_unverified_notice(&chat, started);
        let boundary = decide_interaction_boundary(&InteractionBoundaryInput {
            prompt: &prompt,
            worker_draft: &draft,
            visible_draft: &draft,
            task: &task,
            evidence: &plan.evidence,
            can_inspect_locally: true,
            terminal_failure_reported: plan.evidence.has_terminal_failure_report,
            available_tool_names: None,
        })?;
        let result = VerifierPipelineResult {
            decision: plan.initial_decision,
            gate: plan.gate.clone(),
            summary: plan.summary.clone(),
            checks: plan.checks.clone(),
            evidence: plan.evidence.clone(),
            review_decision: None,
            stage_results: None,
        };
        let settled = settle_failure_report(&result, Some(&draft), boundary)?;
        let or_null = |v: Option<&JsString>| v.map_or(Value::Null, js);
        let value = members([
            ("checks", Some(arr(&plan.checks, check_value))),
            ("reviewRequired", Some(b(plan.review_required))),
            ("initialDecision", Some(s(plan.initial_decision.as_str()))),
            ("gate", plan.gate.as_ref().map(js)),
            ("summary", Some(s(&plan.summary))),
            ("buildToolsAvailable", plan.build_tools_available.map(b)),
            ("evidence", Some(evidence_value(&plan.evidence))),
            ("notice", Some(or_null(notice.as_ref()))),
            (
                "again",
                Some(or_null(take_unverified_notice(&chat, started).as_ref())),
            ),
            (
                "final",
                Some(or_null(
                    with_unverified_notice(Some(&draft), notice.as_ref()).as_ref(),
                )),
            ),
            ("settled", Some(boundary_value(&settled))),
        ]);
        out.push(masked(&value, &dir));
    }
    Ok(Value::Array(out))
}

fn crowded() -> Result<Value, JsError> {
    reset_no_work_evidence_gates();
    let prompt = JsString::from("add it");
    let draft = JsString::from("Implemented successfully.");
    let agent = create_initial_state(prompt.clone());
    let task = review_task("implementation");
    let verified = verification(&Value::Object(Object::new()));
    let ask = |started: f64| -> Result<String, JsError> {
        let plan = plan_verifier_pipeline(&VerifierPipelineParams {
            prompt: &prompt,
            draft: &draft,
            state: &agent,
            task: &task,
            verification_state: &verified,
            build_verification_gate: None,
            conformance_gate: None,
            log_entries: &[],
            chat_id: "c",
            task_started_at_ms: started,
            build_tools_available: None,
            available_tool_names: None,
            project_path: None,
            tools_root: None,
        })?;
        Ok(format!(
            "{} {}",
            plan.initial_decision.as_str(),
            plan.summary
        ))
    };
    let mut out = vec![ask(1.0)?, ask(1.0)?, ask(2.0)?];
    for started in 3..=512 {
        ask(f64::from(started))?;
    }
    out.extend([ask(1.0)?, ask(513.0)?, ask(1.0)?, ask(2.0)?]);
    Ok(strings(&out))
}

struct Deps {
    project: Option<String>,
    root: Option<ToolsRoot>,
}
impl ToolsRootDeps for Deps {
    fn project_path(&self) -> Option<&str> {
        self.project.as_deref()
    }
    fn set_tools_root(&mut self, root: ToolsRoot) {
        self.root = Some(root);
    }
}

fn call(op: &str, input: &[Value]) -> Result<Value, JsError> {
    let a = |i: usize| input.get(i).unwrap_or(&NULL);
    Ok(match op {
        "targets" => {
            let prompt = jstr(a(0));
            // The recorder keeps the limit it drew beside the answer.
            let limit = to_number(a(1)) as usize;
            let profile = analyze_prompt_targets(&prompt, TARGET_LIMIT)?;
            Value::Array(vec![
                texts_value(&extract_prompt_targets(&prompt, limit)?),
                profile_value(&profile),
                js(&build_explicit_target_execution_directive(&prompt)?),
                js(&build_creation_execution_directive(&prompt)?),
                b(should_defer_raw_boundary_for_direct_target(
                    &prompt,
                    to_number(a(2)) as usize,
                    flag(a(3)),
                )?),
                n(limit),
            ])
        }
        "phrases" => {
            let normalized = normalize_report(&jstr(a(0)).to_string_lossy());
            let patterns = {
                let claims = |d: &str| draft_claims_work_done(Some(d));
                (
                    without_own_failure_phrases(&normalized)?,
                    without_asides(&normalized, claims)?,
                )
            };
            object([
                ("normalized", s(&normalized)),
                ("without", s(patterns.0)),
                ("success", b(reports_success(&normalized)?)),
                ("asides", s(patterns.1)),
                ("leftUndone", b(states_left_undone(&normalized)?)),
            ])
        }
        "report" => {
            let t = jstr(a(0));
            let lossy = t.to_string_lossy();
            Value::Array(vec![
                b(draft_claims_work_done(Some(&lossy))?),
                b(is_terminal_failure_report(Some(&t), false)?),
                b(is_terminal_failure_report(Some(&t), true)?),
                b(report_admits_failure(&t, false)?),
                b(report_admits_failure(&t, true)?),
                b(report_leaves_undone(&t, false)?),
                b(report_leaves_undone(&t, true)?),
                b(draft_claims_check_passed(Some(&t))?),
            ])
        }
        "stamp" => Value::Array(vec![
            b(is_terminal_failure_report(Some(&jstr(a(0))), false)?),
            b(is_terminal_failure_report(Some(&jstr(a(0))), true)?),
        ]),
        "drift" => {
            let (draft, prompt, tools) = (jstr(a(0)), jstr(a(1)), names(a(2)));
            let tools = tools.as_deref();
            Value::Array(vec![
                s(classify_autonomy_drift(&draft, &prompt, tools)?.as_str()),
                b(user_explicitly_asked_for_plan(&prompt)?),
                b(user_explicitly_asked_for_completion_review(&prompt)?),
                b(draft_looks_like_internal_plan_artifact(&draft, tools)?),
                b(draft_looks_like_internal_tooling_checklist(&draft, tools)?),
                b(draft_leaves_open_investigations(Some(&draft))?),
            ])
        }
        "omits" => texts_value(&completion_omits_named_deliverables(
            Some(&jstr(a(0))),
            Some(&jstr(a(1))),
        )?),
        "evidence" => {
            let agent = state(a(0), a(1));
            let verified = verification(a(2));
            let logs: Vec<ReviewLogEntry> = list(a(3)).iter().map(log_entry).collect();
            let (draft, prompt) = (jstr(a(5)), jstr(a(6)));
            let evidence = collect_completion_review_evidence(&CompletionEvidenceParams {
                state: &agent,
                verification_state: &verified,
                log_entries: &logs,
                chat_id: "chat-1",
                task_started_at_ms: to_number(a(4)),
                project_path: None,
            })?;
            let mut verdicts = Vec::new();
            for st in &agent.step_results {
                verdicts.push(Value::Array(vec![
                    b(is_verification_step(&st.tool_name, st.command.as_ref())?),
                    verification_step_verdict(st)?.map_or(Value::Null, |v| s(v.as_str())),
                ]));
            }
            Value::Array(vec![
                Value::Object(evidence_members(&evidence)),
                b(should_run_completion_review(&evidence, &draft, &prompt)?),
                build_autonomy_deflection_gate(&draft, &evidence, &prompt, None)?
                    .map_or(Value::Null, s),
                Value::Array(verdicts),
            ])
        }
        "clarify" => {
            let agent = state(&s("t"), a(1));
            let draft = jstr(a(2));
            let project = text(a(3));
            let touched = names(a(4));
            let evidence = collect_clarification_review_evidence(&ClarificationEvidenceParams {
                prompt: &draft,
                draft: &draft,
                state: &agent,
                project_path: &project,
                touched_files: touched.as_deref(),
            });
            let parsed = parse_clarification_review_decision(&jstr(a(0)));
            let decision = sanitize_clarification_review_decision(parsed.as_ref())?;
            let signals = analyze_clarification_draft(&draft)?;
            let decision_json = decision.as_ref().map_or(Value::Null, |d| {
                members([
                    ("decision", d.decision.clone()),
                    ("reason", d.reason.as_ref().map(js)),
                    ("blockingType", d.blocking_type.clone()),
                    (
                        "recommendedNextAction",
                        d.recommended_next_action.as_ref().map(js),
                    ),
                    ("question", d.question.as_ref().map(js)),
                    ("options", d.options.as_ref().map(|o| texts_value(o))),
                    ("recommendedOption", d.recommended_option.as_ref().map(js)),
                ])
            });
            Value::Array(vec![
                object([
                    ("prompt", js(&evidence.prompt)),
                    ("draft", js(&evidence.draft)),
                    ("projectPath", s(&evidence.project_path)),
                    ("recentSteps", texts_value(&evidence.recent_steps)),
                    ("recentFailures", texts_value(&evidence.recent_failures)),
                    ("touchedFiles", strings(&evidence.touched_files)),
                    (
                        "hasLocalProjectAccess",
                        b(evidence.has_local_project_access),
                    ),
                    ("canInspectLocally", b(evidence.can_inspect_locally)),
                ]),
                object([
                    ("hasQuestionMark", b(signals.has_question_mark)),
                    ("hasQuestionStem", b(signals.has_question_stem)),
                    ("addressesUser", b(signals.addresses_user)),
                    ("requestsUserInput", b(signals.requests_user_input)),
                    ("enumeratesChoices", b(signals.enumerates_choices)),
                    (
                        "mentionsExternalBlocker",
                        b(signals.mentions_external_blocker),
                    ),
                    ("gathersRequirements", b(signals.gathers_requirements)),
                ]),
                b(should_run_clarification_review(&draft)?),
                js(&build_clarification_review_request(&evidence)),
                decision_json,
                js(&build_clarification_continuation_gate(
                    &evidence,
                    decision.as_ref(),
                )),
                format_clarification_prompt(decision.as_ref())
                    .as_ref()
                    .map_or(Value::Null, js),
            ])
        }
        "visibility" => {
            // The verification state of these cases is drawn and then mostly overwritten.
            let agent = state(&s("t"), a(1));
            let draft = jstr(a(2));
            let verified = VerificationState {
                touched_files: vec!["b".to_owned(), "a".to_owned()],
                ..verification(&Value::Object(Object::new()))
            };
            let evidence = collect_completion_review_evidence(&CompletionEvidenceParams {
                state: &agent,
                verification_state: &verified,
                log_entries: &[],
                chat_id: "c",
                task_started_at_ms: 0.0,
                project_path: None,
            })?;
            let index = to_number(a(3)) as usize;
            let task = review_task(
                ["analysis", "conversational", "implementation", "debugging"][index % 4],
            );
            let parsed = parse_visibility_review_decision(&jstr(a(0)))?;
            let decision = sanitize_visibility_review_decision(parsed.as_ref());
            let value = |d: &Option<VisibilityReviewDecision>| {
                d.as_ref().map_or(Value::Null, |d| {
                    members([
                        ("decision", d.decision.map(|k| s(k.as_str()))),
                        ("reason", d.reason.as_ref().map(js)),
                        (
                            "recommendedNextAction",
                            d.recommended_next_action.as_ref().map(js),
                        ),
                    ])
                })
            };
            Value::Array(vec![
                b(should_run_visibility_review(&draft, &evidence, &task)),
                js(&build_visibility_review_request(
                    &VisibilityReviewRequestParams {
                        prompt: &draft,
                        draft: &draft,
                        evidence: &evidence,
                        task: &task,
                        can_inspect_locally: index.is_multiple_of(2),
                    },
                )),
                value(&parsed),
                value(&decision),
                js(&build_visibility_review_gate(decision.as_ref(), &evidence)),
            ])
        }
        "boundary" => {
            let (prompt, worker, visible) = (jstr(a(0)), jstr(a(1)), jstr(a(2)));
            let task = review_task(&text(a(3)));
            let total = to_number(a(4)) as usize;
            let tools = names(a(7));
            let evidence = CompletionReviewEvidence {
                touched_files: Vec::new(),
                recent_failures: Vec::new(),
                recent_failures_retried_ok: false,
                recent_failure_answers: None,
                recent_log_issues: Vec::new(),
                recent_steps: Vec::new(),
                total_step_count: total,
                inspection_step_count: if total > 1 { 2 } else { 0 },
                verification_step_count: usize::from(total > 4),
                mutation_step_count: 0,
                verification_state: verification(&Value::Object(Object::new())),
            };
            boundary_value(&decide_interaction_boundary(&InteractionBoundaryInput {
                prompt: &prompt,
                worker_draft: &worker,
                visible_draft: &visible,
                task: &task,
                evidence: &evidence,
                can_inspect_locally: flag(a(5)),
                terminal_failure_reported: flag(a(6)),
                available_tool_names: tools.as_deref(),
            })?)
        }
        "pipeline" => pipeline(input)?,
        "crowded" => crowded()?,
        "notices" => {
            reset_unverifiable_state();
            let mut out = Vec::new();
            for step in list(a(0)) {
                let step = list(step);
                let run = text(&step[1]);
                match text(&step[0]).as_str() {
                    "take" => out.push(take_unverified_notice(&run, 1.0)),
                    _ => record_unverified_notice(
                        &unverifiable_run_key(&run, 1.0),
                        step.get(2).map(jstr).as_ref(),
                    ),
                }
            }
            out.extend((0..600).map(|i| take_unverified_notice(&format!("r{i}"), 1.0)));
            reset_unverifiable_state();
            arr(&out, |n| n.as_ref().map_or(Value::Null, js))
        }
        "constants" => Value::Array(vec![
            s(CLARIFICATION_REVIEW_SYSTEM_PROMPT),
            s(VISIBILITY_REVIEW_SYSTEM_PROMPT),
        ]),
        "offer" => {
            offer_unknown_because(names(a(0)).as_deref(), &text(a(1))).map_or(Value::Null, s)
        }
        "withNotice" => with_unverified_notice(opt_js(a(0)).as_ref(), opt_js(a(1)).as_ref())
            .as_ref()
            .map_or(Value::Null, js),
        "toolsRoot" => {
            let deps = Deps {
                project: opt_text(a(1)),
                root: None,
            };
            with_tools_root(Some(deps), opt_text(a(0)).as_deref())
                .and_then(|d| d.root)
                .map_or(Value::Null, |r| {
                    object([("path", s(&r.path)), ("source", s(r.source.as_str()))])
                })
        }
        "fileOnPath" => {
            let (_temp, dir) = world();
            build(&format!("{dir}/p"), list(a(0)));
            let root = opt_text(a(1)).map(|r| {
                if r.is_empty() {
                    r
                } else {
                    sb_js::path::join(&[&dir, &r])
                }
            });
            let target = text(a(2)).replacen("$T", &dir, 1);
            file_on_path(root.as_deref(), &target).map_or(Value::Null, s)
        }
        other => panic!("no such op: {other}"),
    })
}

fn run(case: &Case) -> Outcome {
    let input = list(&case.input);
    let mut input = input.to_vec();
    // The visibility cases pick their task by their number.
    if case.op == "visibility" {
        let number = case
            .name
            .rsplit('-')
            .next()
            .unwrap()
            .parse::<f64>()
            .unwrap();
        input.push(Value::from(number));
    }
    match call(&case.op, &input) {
        Ok(value) => Outcome::Ok(value),
        Err(error) => Outcome::error(format!("{:?}", error.kind), error.message),
    }
}

/// The recorded answer without the members the recorder wrote as `undefined`, and with what the
/// port does not return taken out.
fn expected(op: &str, value: &Value) -> Value {
    fn defined(v: &Value) -> Value {
        match v {
            Value::Array(items) => arr(items, defined),
            Value::Object(o) if !o.contains_key("$js") => Value::Object(
                o.iter()
                    .filter(|(_, v)| !undefined(v))
                    .map(|(k, v)| (k.clone(), defined(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    let value = defined(value);
    match op {
        // `patterns` reads private patterns; the pipeline cases cover them.
        "phrases" => {
            let mut object = value.as_object().cloned().unwrap_or_default();
            object.remove("patterns");
            let lossy: Object = object
                .iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::String(t) => s(t.to_string_lossy()),
                        other => other.clone(),
                    };
                    (k.clone(), v)
                })
                .collect();
            Value::Object(lossy)
        }
        _ => value,
    }
}

fn replay(path: &Path) {
    let mut cases = sb_replay::load_here(path).unwrap();
    assert!(!cases.is_empty(), "{}: no cases", path.display());
    for case in &mut cases {
        if let Outcome::Ok(value) = &case.expect {
            case.expect = Outcome::Ok(expected(&case.op, value));
        }
    }
    let report = sb_replay::replay(&cases, run);
    if report.failed > 0 {
        // The report shows the first difference; every case that differs is named.
        let differ: Vec<&str> = cases
            .iter()
            .filter(|c| sb_replay::replay(std::slice::from_ref(*c), run).failed > 0)
            .map(|c| c.name.as_str())
            .collect();
        panic!("{}: {report}\ndiffer: {differ:?}", path.display());
    }
}

#[test]
fn recorded_cases_replay() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-verify/W4-VER3");
    replay(&fixtures.join("cases.json"));
    replay(&fixtures.join("check.json"));
    let held_out = fixtures.join("heldout.json");
    if sb_replay::exists(&held_out) {
        replay(&held_out);
    }
    if let Ok(path) = std::env::var("SB_HELD_OUT") {
        replay(Path::new(&path));
    }
}
