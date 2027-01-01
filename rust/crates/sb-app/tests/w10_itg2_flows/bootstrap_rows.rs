//! A case other units left because no Rust code of the boot called what it reads:
//! `lease-code-index-wiring.test.ts` (left by W10-BOOT3). The others are in
//! `w10_boot2_source_wiring.rs`.

/// The source, without comment lines and white space: a mention in a comment wires nothing.
fn packed(file: &str) -> String {
    let path = format!(
        "{}/src/core/bootstrap/compose/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{path}: {error}"))
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(str::split_whitespace)
        .collect()
}

#[test]
fn bootstrap_hands_its_code_index_to_both_stages() {
    let index = "code_index:phase.rag_pipeline.clone()\
                 .map(|pipeline|Rc::new(LeaseIndex(pipeline))as_),";
    for (file, call) in [
        ("tasks.rs", "initialize_task_runtime_stage(params"),
        (
            "daemon.rs",
            "initialize_multi_agent_delegation_stage(params",
        ),
    ] {
        let source = packed(file);
        let (before, _) = source
            .split_once(call)
            .unwrap_or_else(|| panic!("`{call}` moved; this measures nothing"));
        // The parameters of this call: from their last opening to the call itself.
        let (_, params) = before
            .rsplit_once("Params{")
            .unwrap_or_else(|| panic!("the parameters of `{call}` moved"));
        assert!(params.contains(index), "{file}: {params}");
    }
}
