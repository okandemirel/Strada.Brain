//! The case of `src/agents/autonomy/conformance-design-doc.test.ts` that reads the source of
//! the runtime stage.

/// The stage's source with every run of white space taken out, so a reformat moves nothing.
fn stage_source() -> String {
    include_str!("../src/core/bootstrap_stages/stage_runtime/task_runtime.rs")
        .split_whitespace()
        .collect()
}

#[test]
fn the_runtime_stage_tells_the_executor_where_a_campaign_s_gdd_is() {
    let source = stage_source();
    assert!(source.contains(
        "background_executor.set_campaign_design_docs(Rc::new(move|campaign_id:&str|{\
         design_docs.design_doc_of(campaign_id)"
    ));
}
