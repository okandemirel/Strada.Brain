//! `supervisor/node-scope.test.ts`.

use sb_orchestrate::supervisor::node_scope::{NODE_SCOPE_DIRECTIVE, with_node_scope};

#[test]
fn appends_the_directive_after_the_task_once() {
    let prompt = with_node_scope(&"Do X".into()).to_string_lossy();
    assert!(prompt.starts_with("Do X\n\n## Scope of this node"));
    assert_eq!(prompt.split("## Scope of this node").count(), 2);
    assert!(NODE_SCOPE_DIRECTIVE.contains("its output is the deliverable"));
}
