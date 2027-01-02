//! The text-building surface against what the original recorded.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::dashboard::workspace_events::CanvasAgentDraw;
use sb_contracts::supervisor::supervisor_types::SupervisorResult;
use sb_contracts::tasks::types::{
    ClassificationResult, TaskProgressKind, TaskProgressSignal, TaskProgressUpdate, TaskStatus,
};
use sb_goals::goals::decomposition_failure_archive::decomposition_failure_root;
use sb_goals::goals::goal_feedback::{
    PlanMarkdownOptions, build_goal_narrative_feedback, format_goal_plan_markdown,
};
use sb_goals::goals::goal_progress::{calculate_progress, render_progress_bar};
use sb_goals::goals::goal_renderer::{
    GoalRendererOptions, RenderFormat, render_goal_tree, summarize_tree,
};
use sb_goals::goals::goal_resume::{
    format_resume_prompt, is_tree_stale, prepare_tree_for_resume, prepare_tree_for_retry,
};
use sb_goals::supervisor::supervisor_feedback as feedback;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, Preference, TaggedGoalNode,
};
use sb_goals::tasks::checkpoint_replay::{
    describe_resume_failure, format_checkpoint_stage, still_running_notice, truncate,
};
use sb_goals::tasks::command_detector::{Detection, detect_command};
use sb_goals::tasks::message_bursting::{build_batched_prompt, build_burst_or_queue_notice};
use sb_goals::tasks::progress_signals::{Milestone, ProgressLanguage, build_task_progress_summary};
use sb_goals::visualization::mermaid_renderer::{
    ChainStep, get_mermaid_ink_url, render_chain_mermaid, render_goal_tree_mermaid,
    wrap_mermaid_for_web,
};
use sb_js::JsError;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, load_here, object};
use support::*;

fn thrown(error: JsError) -> Outcome {
    Outcome::from(error)
}

fn shown(tree: &sb_contracts::goals::types::GoalTree, now: f64) -> Value {
    array(tree.nodes.iter(), |(_, n)| {
        record(vec![
            ("id", string(n.id.as_str())),
            ("status", n.status.as_str().into()),
            ("result", or_null(n.result.clone(), Value::String)),
            ("error", or_null(n.error.clone(), Value::String)),
            ("startedAt", or_null(n.started_at, number)),
            ("completedAt", or_null(n.completed_at, number)),
            ("updatedAt", number(n.updated_at - now)),
            (
                "reviewStatus",
                or_null(n.review_status, |s| s.as_str().into()),
            ),
            ("reviewIterations", or_null(n.review_iterations, number)),
        ])
    })
}

fn messages(input: &Value) -> Vec<sb_js::JsString> {
    list(input, "messages")
        .iter()
        .map(|m| m.as_str().unwrap().clone())
        .collect()
}

fn tagged(value: &Value) -> TaggedGoalNode {
    let empty = object([
        ("id", value.get("id").cloned().unwrap()),
        ("parentId", Value::Null),
        ("task", value.get("task").cloned().unwrap()),
        ("dependsOn", Value::Array(Vec::new())),
        ("depth", number(1.0)),
        ("status", "pending".into()),
        ("createdAt", number(0.0)),
        ("updatedAt", number(0.0)),
    ]);
    TaggedGoalNode {
        node: node(&empty, 0.0),
        capability_profile: CapabilityProfile {
            primary: Vec::new(),
            preference: match text(value, "preference").as_str() {
                "speed" => Preference::Speed,
                "cost" => Preference::Cost,
                _ => Preference::Quality,
            },
            confidence: 1.0,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: opt_text(value, "provider"),
        assigned_model: None,
    }
}

fn tagged_list(input: &Value) -> Vec<TaggedGoalNode> {
    list(input, "nodes").iter().map(tagged).collect()
}

fn status(value: &Value) -> feedback::CanvasTaskStatus {
    use feedback::CanvasTaskStatus::{Done, Failed, Pending, Running, Skipped, Verifying};
    let name = text(value, "status");
    [Pending, Running, Verifying, Done, Failed, Skipped]
        .into_iter()
        .find(|s| s.as_str() == name)
        .unwrap()
}

fn drawn(draw: CanvasAgentDraw) -> Value {
    let mut out = vec![("action", Value::from(draw.action.as_str()))];
    if let Some(layout) = draw.layout {
        out.push(("layout", layout.as_str().into()));
    }
    out.push(("intent", Value::String(draw.intent.unwrap())));
    out.push(("autoSwitch", Value::Bool(draw.auto_switch.unwrap())));
    out.push((
        "shapes",
        array(draw.shapes, |s| {
            record(vec![
                ("type", string(s.r#type.unwrap())),
                ("id", string(s.id)),
                ("props", Value::Object(s.props)),
            ])
        }),
    ));
    record(out)
}

fn language(language: feedback::SupervisorFeedbackLanguage) -> (&'static str, Value) {
    ("language", language.as_str().into())
}

fn canvas(n: feedback::CanvasNarrative) -> Value {
    record(vec![
        language(n.language),
        ("narrative", Value::String(n.narrative)),
        ("markdown", Value::String(n.markdown)),
        ("canvasSummary", Value::String(n.canvas_summary)),
    ])
}

fn summary(n: feedback::SummaryNarrative) -> Value {
    record(vec![
        language(n.language),
        ("narrative", Value::String(n.narrative)),
        ("canvasSummary", Value::String(n.canvas_summary)),
    ])
}

fn run_case(case: &Case) -> Outcome {
    let input = &case.input;
    let now = sb_rt::date_now();
    let the_tree = || tree(input.get("tree").unwrap(), now);
    match case.op.as_str() {
        "render" => {
            clock_at(num(input, "spin"));
            let now = sb_rt::date_now();
            let options = get(input, "options").map(|o| GoalRendererOptions {
                annotate_parallelizable: flag(o, "annotate"),
                format: if text(o, "format") == "mermaid" {
                    RenderFormat::Mermaid
                } else {
                    RenderFormat::Ascii
                },
                channel_type: opt_text(o, "channel"),
            });
            let tree = tree(input.get("tree").unwrap(), now);
            match render_goal_tree(&tree, options.as_ref()) {
                Ok(out) => Outcome::ok(out),
                Err(e) => thrown(e),
            }
        }
        "summary" => Outcome::ok(summarize_tree(&the_tree()).as_str()),
        "progress" => {
            let p = calculate_progress(&the_tree());
            Outcome::ok(record(vec![
                ("completed", number(p.completed)),
                ("total", number(p.total)),
                ("percentage", number(p.percentage)),
            ]))
        }
        "narrative" => {
            let seed = opt_js(input, "seed");
            match build_goal_narrative_feedback(&the_tree(), seed.as_ref()) {
                Ok(f) => Outcome::ok(record(vec![
                    ("language", f.language.as_str().into()),
                    ("narrative", Value::String(f.narrative)),
                    ("current", number(f.milestone.current)),
                    ("total", number(f.milestone.total)),
                    ("label", f.milestone.label.into()),
                    ("focus", array(f.focus_tasks, Value::String)),
                ])),
                Err(e) => thrown(e),
            }
        }
        "markdown" => {
            let plan = input.get("plan").unwrap();
            let options = PlanMarkdownOptions {
                seed_text: opt_js(plan, "seed"),
                updated: flag(plan, "updated"),
                max_steps: opt_num(plan, "max"),
            };
            match format_goal_plan_markdown(&the_tree(), &options) {
                Ok(out) => Outcome::ok(out),
                Err(e) => thrown(e),
            }
        }
        "resume" => Outcome::ok(shown(&prepare_tree_for_resume(&the_tree()), now)),
        "retry" => {
            let node_id = opt_text(input, "nodeId");
            let tree = prepare_tree_for_retry(&the_tree(), node_id.as_deref());
            Outcome::ok(shown(&tree, now))
        }
        "stale" => Outcome::ok(is_tree_stale(&the_tree())),
        "prompt" => {
            let trees: Vec<_> = list(input, "trees").iter().map(|t| tree(t, now)).collect();
            match format_resume_prompt(&trees) {
                Ok(out) => Outcome::ok(out),
                Err(e) => thrown(e),
            }
        }
        "mermaid" => {
            let code = render_goal_tree_mermaid(&the_tree());
            Outcome::ok(record(vec![
                ("code", Value::String(code.clone())),
                ("url", string(get_mermaid_ink_url(&code))),
                ("web", Value::String(wrap_mermaid_for_web(&code))),
            ]))
        }
        "bar" => match render_progress_bar(
            num(input, "completed"),
            num(input, "total"),
            num(input, "width"),
        ) {
            Ok(out) => Outcome::ok(out.as_str()),
            Err(e) => thrown(e),
        },
        "chain" => {
            let steps: Vec<_> = list(input, "steps")
                .iter()
                .map(|s| ChainStep {
                    name: js(s, "name"),
                    status: text(s, "status"),
                    duration: opt_num(s, "duration"),
                })
                .collect();
            Outcome::ok(render_chain_mermaid(&steps))
        }
        "signal" => {
            let task = input.get("task").unwrap();
            let update = get(input, "update").map(|u| match u {
                Value::String(s) => TaskProgressUpdate::Text(s.clone()),
                u => TaskProgressUpdate::Signal(TaskProgressSignal {
                    kind: TaskProgressKind::parse(&text(u, "kind")).unwrap(),
                    message: js(u, "message"),
                    user_summary: opt_js(u, "userSummary"),
                    reason: None,
                    files: get(u, "files").map(|_| {
                        list(u, "files")
                            .iter()
                            .map(|f| f.as_str().unwrap().to_string_lossy())
                            .collect()
                    }),
                    tool_names: None,
                    delegation_type: None,
                }),
            });
            let language = match opt_text(input, "language").as_deref() {
                Some("tr") => ProgressLanguage::Tr,
                Some("de") => ProgressLanguage::De,
                Some("ja") => ProgressLanguage::Ja,
                _ => ProgressLanguage::En,
            };
            let progress = get(input, "progress").map(|p| Milestone {
                current: num(p, "current"),
                total: num(p, "total"),
                unit: js(p, "unit"),
            });
            Outcome::ok(build_task_progress_summary(
                &js(task, "title"),
                &js(task, "prompt"),
                update.as_ref(),
                language,
                progress.as_ref(),
            ))
        }
        "batch" => Outcome::ok(build_batched_prompt(&messages(input))),
        "notice" => Outcome::ok(or_null(
            build_burst_or_queue_notice(&messages(input), flag(input, "queued")),
            Value::String,
        )),
        "command" => {
            let args = |args: Vec<sb_js::JsString>| array(args, sb_js::json::Value::String);
            Outcome::ok(match detect_command(&js(input, "text")) {
                Detection::Classified(ClassificationResult::Command(c)) => record(vec![
                    ("type", "command".into()),
                    ("command", c.command.as_str().into()),
                    ("args", args(c.args)),
                ]),
                Detection::Classified(ClassificationResult::TaskRequest(t)) => record(vec![
                    ("type", "task_request".into()),
                    ("prompt", Value::String(t.prompt)),
                ]),
                Detection::ObjectMember { member, args: a } => record(vec![
                    ("type", "member".into()),
                    ("member", member.into()),
                    ("args", args(a)),
                ]),
            })
        }
        "failure" => Outcome::ok(describe_resume_failure(
            opt_text(input, "reason").as_deref(),
        )),
        "stage" => Outcome::ok(format_checkpoint_stage(&js(input, "stage"))),
        "truncate" => Outcome::ok(truncate(&js(input, "s"), num(input, "max"))),
        "running" => Outcome::ok(
            still_running_notice(
                &text(input, "id"),
                TaskStatus::parse(&text(input, "status")).unwrap(),
            )
            .as_str(),
        ),
        "normalize" => {
            let task = js(input, "task");
            let mut markdown = task.clone();
            markdown.push_str("\n  - ");
            markdown.push(&task);
            markdown.push_str("\n-\n- x");
            Outcome::ok(feedback::normalize_supervisor_progress_markdown(&markdown))
        }
        "activation" => {
            let n = feedback::build_supervisor_activation_narrative(&js(input, "task"));
            Outcome::ok(record(vec![
                language(n.language),
                ("narrative", Value::String(n.narrative)),
                ("markdown", Value::String(n.markdown)),
            ]))
        }
        "fallback" => {
            match feedback::build_supervisor_fallback_notice(
                &js(input, "task"),
                &js(input, "message"),
            ) {
                Ok(n) => Outcome::ok(record(vec![
                    language(n.language),
                    ("sentence", Value::String(n.sentence)),
                    ("note", Value::String(n.note)),
                ])),
                Err(e) => thrown(e),
            }
        }
        "plan" => Outcome::ok(canvas(feedback::build_supervisor_plan_narrative(
            feedback::PlanParams {
                task: &js(input, "task"),
                node_count: num(input, "nodeCount"),
                nodes: &tagged_list(input),
                total_waves: num(input, "totalWaves"),
                fallback: flag(input, "fallback"),
            },
        ))),
        "wave" => Outcome::ok(canvas(feedback::build_supervisor_wave_narrative(
            feedback::WaveParams {
                task: &js(input, "task"),
                wave_index: num(input, "waveIndex"),
                total_waves: num(input, "totalWaves"),
                nodes: &tagged_list(input),
            },
        ))),
        "verification" => Outcome::ok(canvas(feedback::build_supervisor_verification_narrative(
            &js(input, "task"),
        ))),
        "completion" => {
            let r = input.get("result").unwrap();
            let result = SupervisorResult {
                success: true,
                output: "".into(),
                total_nodes: num(r, "totalNodes"),
                succeeded: num(r, "succeeded"),
                failed: num(r, "failed"),
                blocked: 0.0,
                skipped: num(r, "skipped"),
                total_cost: 0.0,
                total_duration: 0.0,
                node_results: Vec::new(),
                partial: false,
                verification: None,
            };
            let verification = get(input, "verification").map(|v| feedback::Verification {
                verified: num(v, "verified"),
                candidates: num(v, "candidates"),
                scope_label: opt_js(v, "scopeLabel"),
            });
            Outcome::ok(summary(feedback::build_supervisor_completion_narrative(
                &js(input, "task"),
                &result,
                verification.as_ref(),
            )))
        }
        "abort" => Outcome::ok(summary(feedback::build_supervisor_abort_narrative(
            &js(input, "task"),
            &js(input, "reason"),
        ))),
        "node" => {
            let reason = opt_js(input, "reason");
            let n = feedback::build_supervisor_node_narrative(
                &js(input, "task"),
                &tagged(input.get("node").unwrap()),
                status(input),
                reason.as_ref(),
            );
            Outcome::ok(record(vec![
                language(n.language),
                ("narrative", Value::String(n.narrative)),
            ]))
        }
        "canvasPlan" => Outcome::ok(drawn(feedback::build_supervisor_canvas_plan(
            &text(input, "rootId"),
            &tagged_list(input),
            &js(input, "summary"),
        ))),
        "canvasSummary" => {
            let tone = match opt_text(input, "tone").as_deref() {
                Some("active") => feedback::SummaryTone::Active,
                Some("success") => feedback::SummaryTone::Success,
                Some("error") => feedback::SummaryTone::Error,
                _ => feedback::SummaryTone::Info,
            };
            Outcome::ok(drawn(feedback::build_supervisor_canvas_summary_update(
                &text(input, "rootId"),
                &js(input, "summary"),
                tone,
            )))
        }
        "canvasNode" => Outcome::ok(drawn(feedback::build_supervisor_canvas_node_update(
            &tagged(input.get("node").unwrap()),
            status(input),
        ))),
        "failureRoot" => {
            let env = input
                .get("env")
                .and_then(Value::as_object)
                .unwrap()
                .iter()
                .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
                .collect();
            let mut root = decomposition_failure_root(&env);
            if cfg!(windows) {
                // Recorded with `/`; `path.join` writes the system's separator.
                root = root.replace('\\', "/");
            }
            Outcome::ok(root.as_str())
        }
        other => panic!("unknown op {other}"),
    }
}

fn replay(name: &'static str) {
    let path = fixture(name);
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let mut cases = load_here(&path).unwrap();
        // Left out on Windows: a progress signal names a file by `path.basename`, which splits at
        // `\` there and not where these were recorded.
        cases.retain(|case| {
            let split = case.op == "signal"
                && case.input.get("update").is_some_and(|update| {
                    let files = update.get("files").and_then(Value::as_array);
                    files.is_some_and(|files| {
                        files.iter().any(|file| {
                            file.as_str()
                                .is_some_and(|f| f.to_string_lossy().contains('\\'))
                        })
                    })
                });
            !(cfg!(windows) && split)
        });
        assert!(!cases.is_empty(), "{}: no cases", path.display());
        let report = sb_replay::replay(&cases, run_case);
        assert!(report.failed == 0, "{}: {report}", path.display());
        println!("{name}: {report}");
    })
    .unwrap();
}

#[test]
fn text_surface_replays() {
    replay("pure.json");
}

#[test]
fn text_surface_edges_replay() {
    replay("pure-edges.json");
}
