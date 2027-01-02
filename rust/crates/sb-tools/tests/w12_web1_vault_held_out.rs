//! The query `vault_search` hands a vault for filters of odd strings and values, and what it
//! answers (`fixtures/sb-web/W12-WEB1/vault-held-out.ts`).

#![allow(clippy::unwrap_used)]

mod w6t2_vault_support;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::{self, Value};
use sb_rt::run;
use std::rc::Rc;
use w6t2_vault_support::*;

#[test]
fn the_tool_hands_on_odd_filters_as_the_original_does() {
    let recorded = json(sb_replay::fixture_str!(
        "sb-web/W12-WEB1/vault-held-out.json"
    ));
    run(async move {
        for case in recorded.as_array().unwrap() {
            let log = Log::default();
            let specs = [spec("generic:22222222", "framework", "/invented", "")];
            let registry = registry_of(&specs, &log);
            let input = get_str(case, "input").unwrap();
            let context = ToolContext {
                vault_registry: Some(Rc::new(registry.clone())),
                ..ToolContext::default()
            };
            let result = execute("vault_search", &registry, &input, context).await;
            let asked = log.borrow().iter().find_map(|call| {
                let call = call.as_array()?;
                (call[0] == text("query")).then(|| json::stringify(&call[2]).unwrap())
            });
            assert_eq!(asked, get_str(case, "tool"), "{input}");
            let content = case.get("content").and_then(Value::as_str);
            assert_eq!(Some(&result.content), content, "{input}");
        }
    })
    .unwrap();
}
