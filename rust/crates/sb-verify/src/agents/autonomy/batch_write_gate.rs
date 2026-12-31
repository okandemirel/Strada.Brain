//! `agents/autonomy/batch-write-gate.ts`: what a batch tool's `operations` array, or a chain's
//! plan, would run, so each operation can be reviewed like a direct call.

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::trim;

/// One entry of a batch tool's `operations` array.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchOperation {
    pub tool: String,
    pub input: Object,
}

/// Tools that dispatch a nested list of operations. A tool named here MUST have its operations
/// reviewed individually.
pub const BATCH_DISPATCH_TOOLS: &[&str] = &["batch_execute"];

#[derive(Clone, Debug, PartialEq)]
pub enum BatchParse {
    Ok { operations: Vec<BatchOperation> },
    Unreviewable { reason: String },
}

fn unreviewable(reason: String) -> BatchParse {
    BatchParse::Unreviewable { reason }
}

/// Read a batch tool's operations, or say why they cannot be reviewed. Anything this cannot
/// read is `Unreviewable` rather than empty.
///
/// `dispatches` names the tools that dispatch in turn beyond the batch tools themselves.
pub fn parse_batch_operations(
    input: &Object,
    dispatches: Option<&dyn Fn(&str) -> bool>,
) -> BatchParse {
    let Some(Value::Array(raw)) = input.get("operations") else {
        return unreviewable("operations is missing or not an array".to_owned());
    };
    if raw.is_empty() {
        return unreviewable("operations is empty".to_owned());
    }

    let mut operations = Vec::new();
    for (i, entry) in raw.iter().enumerate() {
        let Value::Object(record) = entry else {
            return unreviewable(format!("operation {i} is not an object"));
        };
        let tool = record.get("tool").and_then(Value::as_str);
        let Some(tool) = tool
            .map(sb_js::JsString::to_string_lossy)
            .filter(|t| !trim(t).is_empty())
        else {
            return unreviewable(format!("operation {i} has no tool name"));
        };
        // A batch or a chain inside a batch is nesting: the review reads one level.
        let name = trim(&tool).to_owned();
        if BATCH_DISPATCH_TOOLS.contains(&name.as_str()) || dispatches.is_some_and(|d| d(&name)) {
            return unreviewable(format!("operation {i} nests {name}; call it on its own"));
        }
        let Some(Value::Object(op_input)) = record.get("input") else {
            return unreviewable(format!("operation {i} ({tool}) has no input object"));
        };
        operations.push(BatchOperation {
            tool: name,
            input: op_input.clone(),
        });
    }

    BatchParse::Ok { operations }
}

/// One operation a chain would dispatch, as far as it is known before the chain runs.
/// `unresolved` names the parameters an earlier step's output supplies.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedOperation {
    pub tool: String,
    pub input: Object,
    pub unresolved: Vec<String>,
}

/// A tool that dispatches other tools from its own definition: a synthesized chain.
/// `isChainDispatchTool(tool)` of the original is the `Option` a tool's trait gives of this.
pub trait ChainDispatchTool {
    /// `input` as the model sent it; the chain's own mapping throws on some of it.
    fn planned_operations(&self, input: &Value) -> Result<Vec<PlannedOperation>, AppError>;
}

pub trait ChainJudge {
    fn is_write(&self, tool: &str) -> bool;
    fn dispatches(&self, tool: &str) -> bool;
}

/// Read a chain's plan the way [`parse_batch_operations`] reads a batch.
pub fn parse_chain_operations(planned: &[PlannedOperation], judge: &dyn ChainJudge) -> BatchParse {
    if planned.is_empty() {
        return unreviewable("the chain has no steps".to_owned());
    }
    let mut operations = Vec::new();
    for (i, op) in planned.iter().enumerate() {
        if judge.dispatches(&op.tool) {
            return unreviewable(format!("step {} nests {}", i + 1, op.tool));
        }
        if !op.unresolved.is_empty() && judge.is_write(&op.tool) {
            return unreviewable(format!(
                "step {} ({}) takes {} from an earlier step's output, which no review can see before the chain runs",
                i + 1,
                op.tool,
                op.unresolved.join(", ")
            ));
        }
        operations.push(BatchOperation {
            tool: op.tool.clone(),
            input: op.input.clone(),
        });
    }
    BatchParse::Ok { operations }
}
