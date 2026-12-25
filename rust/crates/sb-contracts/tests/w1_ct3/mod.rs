//! Runs one recorded case on the port, and writes what came back as the original's objects.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::ContractError;
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::daemon::reporting::notification_types::URGENCY_ORDER;
use sb_contracts::dashboard::workspace_events::*;
use sb_contracts::goals::goal_validator::*;
use sb_contracts::goals::tree_shape::*;
use sb_contracts::goals::types::*;
use sb_contracts::learning::chains::chain_dag::*;
use sb_contracts::learning::chains::chain_types::ChainStepNode;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay, number};
use sb_rt::{BusListener, Event, Handled, Thrown, set_immediate, sleep};

pub fn fixture(name: &str) {
    let temp = sb_replay::TempDir::new().unwrap();
    let log = format!("{}/replay.log", temp.path());
    sb_log::create_logger("debug", &log).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-contracts/W1-CT3")
        .join(name);
    assert_replay(&path, run);
}

fn js(value: &Value) -> JsString {
    match value {
        Value::String(s) => s.clone(),
        other => panic!("not a string: {other:?}"),
    }
}

fn text(value: &Value) -> String {
    js(value).to_utf8().unwrap()
}

fn num(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        other => panic!("not a number: {other:?}"),
    }
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        other => panic!("not an array: {other:?}"),
    }
}

fn obj(value: &Value) -> &Object {
    value.as_object().unwrap()
}

/// A member that is there and is not `undefined`.
fn member<'a>(o: &'a Object, key: &str) -> Option<&'a Value> {
    o.get(key)
        .filter(|v| !matches!(v, Value::Object(m) if m.get("$js").is_some()))
}

fn req<'a>(o: &'a Object, key: &str) -> &'a Value {
    member(o, key).unwrap_or_else(|| panic!("no {key}"))
}

fn record<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (JsString::from(k), v))
            .collect(),
    )
}

fn string(s: impl Into<JsString>) -> Value {
    Value::String(s.into())
}

fn undefined() -> Value {
    record([("$js", string("undefined"))])
}

fn array<T>(values: impl IntoIterator<Item = T>, each: impl FnMut(T) -> Value) -> Value {
    Value::Array(values.into_iter().map(each).collect())
}

fn strings<'a>(values: impl IntoIterator<Item = &'a JsString>) -> Value {
    array(values, |s| Value::String(s.clone()))
}

fn texts<'a>(values: impl IntoIterator<Item = &'a String>) -> Value {
    array(values, |s| string(s.as_str()))
}

fn js_list(value: &Value) -> Vec<JsString> {
    items(value).iter().map(js).collect()
}

fn plan_node(value: &Value) -> LlmDecompositionNode {
    let o = obj(value);
    LlmDecompositionNode {
        id: js(req(o, "id")),
        task: js(req(o, "task")),
        depends_on: js_list(req(o, "dependsOn")),
        needs_further_decomposition: member(o, "needsFurtherDecomposition")
            .map(|v| matches!(v, Value::Bool(true))),
    }
}

fn plan_node_value(n: &LlmDecompositionNode) -> Value {
    let mut o = Object::new();
    o.insert("id", string(n.id.clone()));
    o.insert("task", string(n.task.clone()));
    o.insert("dependsOn", strings(&n.depends_on));
    if let Some(more) = n.needs_further_decomposition {
        o.insert("needsFurtherDecomposition", Value::Bool(more));
    }
    Value::Object(o)
}

fn step(value: &Value) -> ChainStepNode {
    let o = obj(value);
    ChainStepNode {
        step_id: js(req(o, "id")),
        tool_name: "t".into(),
        depends_on: js_list(req(o, "dependsOn")),
        reversible: false,
        compensating_action: None,
    }
}

fn validation(result: &DagValidationResult) -> Value {
    let mut o = Object::new();
    o.insert("valid", Value::Bool(result.valid));
    for (key, list) in [
        ("topologicalOrder", &result.topological_order),
        ("cycleNodes", &result.cycle_nodes),
        ("danglingRefs", &result.dangling_refs),
    ] {
        if let Some(list) = list {
            o.insert(key, strings(list));
        }
    }
    Value::Object(o)
}

fn thrown(error: ContractError) -> Outcome {
    let (name, message) = match &error {
        ContractError::Js(e) => ("RangeError", e.message.clone()),
        ContractError::InvalidChainDag(reason) => {
            // A lone surrogate as the fixture's loader writes one out.
            let reason: String = char::decode_utf16(reason.units().iter().copied())
                .map(|c| match c {
                    Ok(c) => c.to_string(),
                    Err(e) => format!("<lone {:04X}>", e.unpaired_surrogate()),
                })
                .collect();
            ("Error", format!("Invalid chain DAG: {reason}"))
        }
        _ => panic!("unexpected error {error}"),
    };
    Outcome::error(name, message)
}

fn plan(output: Option<LlmDecompositionOutput>) -> Value {
    output.map_or(Value::Null, |p| {
        record([("nodes", array(&p.nodes, plan_node_value))])
    })
}

/// The n-th id to appear is `goal#n`, as the recording names them.
fn pinned(tree: &GoalTree) -> Value {
    let mut names: HashMap<String, String> = HashMap::new();
    let mut name = |id: &str| {
        let shaped = id
            .strip_prefix("goal_")
            .and_then(|rest| rest.split_once('_'));
        let shaped = shaped.is_some_and(|(at, hex)| {
            at.bytes().all(|b| b.is_ascii_digit())
                && sb_js::len16(hex) == 8
                && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        assert!(shaped, "id {id}");
        let next = format!("goal#{}", names.len());
        string(names.entry(id.to_owned()).or_insert(next).as_str())
    };
    let nodes: Vec<Value> = tree
        .nodes
        .iter()
        .map(|(key, n)| {
            assert_eq!(
                (n.created_at, n.updated_at),
                (tree.created_at, tree.created_at)
            );
            let key = name(key);
            let node = record([
                ("id", name(&n.id)),
                (
                    "parentId",
                    n.parent_id.as_deref().map_or(Value::Null, &mut name),
                ),
                ("task", string(n.task.clone())),
                (
                    "dependsOn",
                    Value::Array(n.depends_on.iter().map(|d| name(d)).collect()),
                ),
                ("depth", number(n.depth)),
                ("status", string(n.status.as_str())),
            ]);
            Value::Array(vec![key, node])
        })
        .collect();
    record([
        ("rootId", name(&tree.root_id)),
        ("sessionId", string(tree.session_id.as_str())),
        ("taskDescription", string(tree.task_description.clone())),
        (
            "planSummary",
            tree.plan_summary.clone().map_or_else(undefined, string),
        ),
        ("nodes", Value::Array(nodes)),
    ])
}

fn tree(o: &Object) -> GoalTree {
    let nodes = items(req(o, "nodes"))
        .iter()
        .map(|entry| {
            let entry = items(entry);
            let n = obj(&entry[1]);
            let node = GoalNode {
                id: text(req(n, "id")),
                parent_id: match req(n, "parentId") {
                    Value::Null => None,
                    other => Some(text(other)),
                },
                task: js(req(n, "task")),
                depends_on: items(req(n, "dependsOn")).iter().map(text).collect(),
                depth: num(req(n, "depth")),
                status: GoalStatus::parse(&text(req(n, "status"))).unwrap(),
                result: None,
                error: None,
                created_at: 0.0,
                updated_at: 0.0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: member(n, "reviewStatus")
                    .map(|v| ReviewStatus::parse(&text(v)).unwrap()),
                review_iterations: None,
            };
            (text(&entry[0]), node)
        })
        .collect();
    GoalTree {
        root_id: text(req(o, "rootId")),
        session_id: "s".to_owned(),
        task_description: "t".into(),
        nodes,
        created_at: 0.0,
        plan_summary: None,
    }
}

fn payload(p: &DagPayload) -> Value {
    let mut o = Object::new();
    o.insert("rootId", string(p.root_id.as_str()));
    o.insert(
        "nodes",
        array(&p.nodes, |n| {
            record([
                ("id", string(n.id.as_str())),
                ("task", string(n.task.clone())),
                ("status", string(n.status.as_str())),
                ("reviewStatus", string(n.review_status.as_str())),
                ("depth", number(n.depth)),
                ("dependsOn", texts(&n.depends_on)),
            ])
        }),
    );
    o.insert(
        "edges",
        array(&p.edges, |e| {
            record([
                ("source", string(e.source.as_str())),
                ("target", string(e.target.as_str())),
            ])
        }),
    );
    if let Some(conversation) = &p.conversation_id {
        o.insert("conversationId", string(conversation.as_str()));
    }
    Value::Object(o)
}

#[derive(Clone)]
struct Step {
    name: &'static str,
    fail: String,
    message: String,
}

impl Event for Step {
    fn name(&self) -> &'static str {
        self.name
    }
}

/// The reports of a listener that fails, under a clock that only the waits move.
fn listener_errors(input: &Value) -> Value {
    let steps: Vec<(f64, Step, Value)> = items(input)
        .iter()
        .map(|s| {
            let o = obj(s);
            let step = Step {
                name: match text(req(o, "event")).as_str() {
                    "tool:result" => "tool:result",
                    _ => "goal:retry",
                },
                fail: text(req(o, "fail")),
                message: js(req(o, "message")).to_string_lossy(),
            };
            (num(req(o, "wait")), step, req(o, "message").clone())
        })
        .collect();
    let before = sb_log::get_log_ring_buffer().len();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let bus = typed_event_bus::<Step>();
        let listener: BusListener<Step> = Rc::new(|step: &Step| {
            let failure = Err(Thrown(step.message.clone()));
            match step.fail.as_str() {
                "throw" => Handled::Done(failure),
                "reject" => Handled::Pending(Box::pin(async move { failure })),
                _ => Handled::Done(Ok(())),
            }
        });
        bus.on("tool:result", &listener);
        bus.on("goal:retry", &listener);
        let messages = RefCell::new(Vec::new());
        for (wait, step, message) in steps {
            // A timer of 0 ms takes one, which the recorded clock did not.
            if wait > 0.0 {
                sleep(wait).await;
            }
            let seen = sb_log::get_log_ring_buffer().len();
            bus.emit(&step);
            set_immediate().await;
            if sb_log::get_log_ring_buffer().len() > seen {
                messages.borrow_mut().push(message);
            }
        }
        messages.take()
    })
    .map(|messages| {
        // The log holds UTF-8: the thrown text goes back as the recording had it.
        let lines = sb_log::get_log_ring_buffer().into_iter().skip(before);
        Value::Array(
            lines
                .zip(messages)
                .map(|(line, original)| {
                    let mut meta = line.meta.unwrap_or_default();
                    let lossy = js(&original).to_string_lossy();
                    assert_eq!(meta.get("error"), Some(&string(lossy.as_str())));
                    meta.insert("error", original);
                    Value::Array(vec![
                        string(line.level.name()),
                        Value::String(line.message),
                        Value::Object(meta),
                    ])
                })
                .collect(),
        )
    })
    .unwrap()
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    let ok = match case.op.as_str() {
        "validateDAG" => {
            let nodes: Vec<_> = items(input).iter().map(plan_node).collect();
            validation(&validate_dag(&nodes, None))
        }
        "validateChainDAG" => {
            let steps: Vec<_> = items(input).iter().map(step).collect();
            validation(&validate_chain_dag(&steps))
        }
        "computeChainWaves" => {
            let steps: Vec<_> = items(input).iter().map(step).collect();
            match compute_chain_waves(&steps) {
                Ok(waves) => array(&waves, |wave| {
                    array(wave, |s| {
                        Value::Array(vec![string(s.step_id.clone()), strings(&s.depends_on)])
                    })
                }),
                Err(error) => return thrown(error),
            }
        }
        "deepChain" => {
            let o = obj(input);
            let n = num(req(o, "n")) as usize;
            let mut steps: Vec<ChainStepNode> = (0..n)
                .map(|i| ChainStepNode {
                    step_id: format!("s{i}").as_str().into(),
                    tool_name: "t".into(),
                    depends_on: i
                        .checked_sub(1)
                        .map(|p| JsString::from(format!("s{p}").as_str()))
                        .into_iter()
                        .collect(),
                    reversible: false,
                    compensating_action: None,
                })
                .collect();
            if matches!(req(o, "reversed"), Value::Bool(true)) {
                steps.reverse();
            }
            match compute_chain_waves(&steps) {
                Ok(waves) => number(waves.len() as f64),
                Err(error) => return thrown(error),
            }
        }
        "judgePlanShape" => {
            let tasks = js_list(input);
            let verdict = judge_plan_shape(&tasks);
            record([
                ("explorationOnly", Value::Bool(verdict.exploration_only)),
                ("workNodes", number(verdict.work_nodes as f64)),
                ("explorationNodes", number(verdict.exploration_nodes as f64)),
            ])
        }
        "isMeasurementOnlyNode" => Value::Bool(is_measurement_only_node(&js(input))),
        "isReadOnlyRequest" => Value::Bool(is_read_only_request(&js(input))),
        "foldMeasurementNodes" => {
            let nodes: Vec<_> = items(input).iter().map(plan_node).collect();
            let result = fold_measurement_nodes(&nodes);
            record([
                ("nodes", array(&result.nodes, plan_node_value)),
                ("folded", strings(&result.folded)),
            ])
        }
        "llmDecompositionSchema" | "goalBlockSchema" => {
            let schema = if case.op == "goalBlockSchema" {
                goal_block_schema()
            } else {
                llm_decomposition_schema()
            };
            match schema.safe_parse(input.clone()) {
                Ok(data) => record([("data", data)]),
                Err(issues) => record([("message", string(issues.message().as_str()))]),
            }
        }
        "parseLLMOutput" => plan(parse_llm_output(&js(input))),
        "parsePlanList" => plan(parse_plan_list(&js(input))),
        "balancedObjects" => strings(&balanced_objects(&js(input))),
        "parseGoalBlock" => parse_goal_block(&js(input)).map_or(Value::Null, |block| {
            record([
                ("isGoal", Value::Bool(block.is_goal)),
                ("estimatedMinutes", number(block.estimated_minutes)),
                (
                    "nodes",
                    array(&block.nodes, |n| {
                        record([
                            ("id", string(n.id.clone())),
                            ("task", string(n.task.clone())),
                            ("dependsOn", strings(&n.depends_on)),
                        ])
                    }),
                ),
            ])
        }),
        "buildGoalTreeFromBlock" => {
            let o = obj(input);
            let block = obj(req(o, "block"));
            let block = GoalBlockOutput {
                is_goal: true,
                estimated_minutes: 1.0,
                nodes: items(req(block, "nodes"))
                    .iter()
                    .map(|n| {
                        let n = plan_node(n);
                        GoalBlockNode {
                            id: n.id,
                            task: n.task,
                            depends_on: n.depends_on,
                        }
                    })
                    .collect(),
            };
            let summary = member(o, "planSummary").map(js);
            let built = build_goal_tree_from_block(
                &block,
                &text(req(o, "sessionId")),
                &js(req(o, "task")),
                summary.as_ref(),
            );
            pinned(&built.unwrap())
        }
        "tree" => {
            let o = obj(input);
            let tree = tree(o);
            let conversation = member(o, "conversationId").map(text);
            record([
                ("count", number(count_dispatchable_goals(&tree) as f64)),
                ("warrants", Value::Bool(warrants_supervisor(Some(&tree)))),
                (
                    "payload",
                    payload(&goal_tree_to_dag_payload(&tree, conversation.as_deref())),
                ),
            ])
        }
        "warrantsSupervisorNone" => Value::Bool(warrants_supervisor(None)),
        "constants" => record([(
            "urgency",
            array(URGENCY_ORDER, |(level, order)| {
                Value::Array(vec![string(level.as_str()), number(order)])
            }),
        )]),
        "listenerErrors" => listener_errors(input),
        other => panic!("unknown op {other}"),
    };
    Outcome::ok(ok)
}
