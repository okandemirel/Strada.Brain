//! `src/agents/autonomy/batch-write-gate.test.ts`

use sb_js::json::{Object, Value, parse};
use sb_verify::agents::autonomy::batch_write_gate::{
    BATCH_DISPATCH_TOOLS, BatchOperation, BatchParse, ChainJudge, PlannedOperation,
    parse_batch_operations, parse_chain_operations,
};

fn obj(json: &str) -> Object {
    let parsed = parse(json).expect("json");
    let Value::Object(object) = &parsed else {
        panic!("not an object: {parsed:?}");
    };
    object.clone()
}

fn op(tool: &str, input: &str) -> BatchOperation {
    BatchOperation {
        tool: tool.to_owned(),
        input: obj(input),
    }
}

fn batch(json: &str) -> BatchParse {
    parse_batch_operations(&obj(json), None)
}

fn operations(parsed: BatchParse) -> Vec<BatchOperation> {
    match parsed {
        BatchParse::Ok { operations } => operations,
        BatchParse::Unreviewable { reason } => panic!("unreviewable: {reason}"),
    }
}

fn reason(parsed: BatchParse) -> String {
    match parsed {
        BatchParse::Unreviewable { reason } => reason,
        BatchParse::Ok { .. } => panic!("read as reviewable"),
    }
}

#[test]
fn reads_a_well_formed_batch() {
    let parsed = batch(
        r#"{"operations":[{"tool":"file_write","input":{"path":"Assets/A.cs","content":"// a"}},{"tool":"file_read","input":{"path":"Assets/B.cs"}}]}"#,
    );
    assert_eq!(
        operations(parsed),
        vec![
            op("file_write", r#"{"path":"Assets/A.cs","content":"// a"}"#),
            op("file_read", r#"{"path":"Assets/B.cs"}"#),
        ]
    );
}

#[test]
fn trims_a_tool_name() {
    let parsed =
        batch(r#"{"operations":[{"tool":"  file_delete  ","input":{"path":"Assets/A.cs"}}]}"#);
    assert_eq!(operations(parsed)[0].tool, "file_delete");
}

fn unread(name: &str, input: &str) {
    assert!(
        matches!(batch(input), BatchParse::Unreviewable { .. }),
        "{name} was read as reviewable"
    );
}

macro_rules! unreviewable_cases {
    ($($test:ident: $name:literal => $input:literal;)+) => {$(
        #[test]
        fn $test() {
            unread($name, $input);
        }
    )+};
}

unreviewable_cases! {
    operations_missing: "operations missing" => "{}";
    operations_not_an_array: "operations not an array" => r#"{"operations":"file_write"}"#;
    operations_empty: "operations empty" => r#"{"operations":[]}"#;
    entry_not_an_object: "an entry that is not an object" => r#"{"operations":["file_write"]}"#;
    entry_an_array: "an entry that is an array" => r#"{"operations":[[]]}"#;
    entry_no_tool_name: "an entry with no tool name" => r#"{"operations":[{"input":{}}]}"#;
    entry_blank_tool_name: "an entry whose tool name is blank" => r#"{"operations":[{"tool":"   ","input":{}}]}"#;
    entry_no_input: "an entry with no input" => r#"{"operations":[{"tool":"file_write"}]}"#;
    entry_input_array: "an entry whose input is an array" => r#"{"operations":[{"tool":"file_write","input":[]}]}"#;
    entry_input_null: "an entry whose input is null" => r#"{"operations":[{"tool":"file_write","input":null}]}"#;
}

#[test]
fn refuses_a_batch_nested_inside_a_batch() {
    let parsed = batch(r#"{"operations":[{"tool":"batch_execute","input":{"operations":[]}}]}"#);
    assert!(reason(parsed).contains("nests batch_execute"));
}

#[test]
fn refuses_a_chain_nested_inside_a_batch() {
    let dispatches = |tool: &str| tool == "read_then_delete";
    for tool in ["read_then_delete", "  batch_execute  "] {
        let json =
            format!(r#"{{"operations":[{{"tool":"{tool}","input":{{"path":"Assets/A.cs"}}}}]}}"#);
        let said = reason(parse_batch_operations(&obj(&json), Some(&dispatches)));
        assert!(said.contains(&format!("nests {}", tool.trim())), "{said}");
    }
}

#[test]
fn names_the_offending_operation() {
    let said = reason(batch(
        r#"{"operations":[{"tool":"file_write","input":{"path":"Assets/A.cs"}},{"tool":"shell_exec"}]}"#,
    ));
    assert!(said.contains('1'), "{said}");
    assert!(said.contains("shell_exec"), "{said}");
}

#[test]
fn knows_which_tools_dispatch_a_nested_list() {
    assert!(BATCH_DISPATCH_TOOLS.contains(&"batch_execute"));
    assert!(!BATCH_DISPATCH_TOOLS.contains(&"file_write"));
}

struct Judge;

impl ChainJudge for Judge {
    fn is_write(&self, tool: &str) -> bool {
        tool != "file_read"
    }

    fn dispatches(&self, tool: &str) -> bool {
        tool == "batch_execute" || tool == "other_chain"
    }
}

fn step(tool: &str, input: &str, unresolved: &[&str]) -> PlannedOperation {
    PlannedOperation {
        tool: tool.to_owned(),
        input: obj(input),
        unresolved: unresolved.iter().map(|s| (*s).to_owned()).collect(),
    }
}

#[test]
fn refuses_a_write_whose_input_an_earlier_step_supplies() {
    let read = parse_chain_operations(
        &[
            step("file_read", r#"{"path":"A.cs"}"#, &[]),
            step("file_read", "{}", &["path"]),
        ],
        &Judge,
    );
    assert_eq!(
        read,
        BatchParse::Ok {
            operations: vec![op("file_read", r#"{"path":"A.cs"}"#), op("file_read", "{}")]
        }
    );

    let write = parse_chain_operations(
        &[
            step("file_read", r#"{"path":"A.cs"}"#, &[]),
            step("file_write", r#"{"content":"x"}"#, &["path"]),
        ],
        &Judge,
    );
    assert!(reason(write).contains("step 2 (file_write) takes path"));
}

#[test]
fn refuses_a_chain_that_nests_a_dispatcher_or_has_no_steps() {
    for nested in ["batch_execute", "other_chain"] {
        let parsed = parse_chain_operations(&[step(nested, "{}", &[])], &Judge);
        assert!(
            matches!(parsed, BatchParse::Unreviewable { .. }),
            "{nested}"
        );
    }
    assert!(matches!(
        parse_chain_operations(&[], &Judge),
        BatchParse::Unreviewable { .. }
    ));
}
