//! W12-NULL1: `null` handed to `browser_automation`, replayed against the original's own tool
//! (`fixtures/sb-agent/W12-NULL1/tools.ts`): every call is counted before the input is read.

#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_browser::agents::tools::browser_automation::BrowserAutomationTool;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir};

#[test]
fn a_null_call_is_counted_and_refused_past_the_limit_with_the_limit_message() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W12-NULL1/tools.json");
    let cases = sb_replay::load_here(&fixture).unwrap();
    let case = cases
        .iter()
        .find(|c| c.name == "browser_automation limited")
        .unwrap();
    let Outcome::Ok(expected) = &case.expect else {
        panic!("{:?}", case.expect);
    };
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy()
    };
    let first = text(expected.get("first").unwrap(), "message");
    let refused = text(expected.get("refused").unwrap(), "content");
    let refused_at = expected
        .get("refusedAt")
        .and_then(Value::as_number)
        .unwrap() as usize;

    let logs = TempDir::new().unwrap();
    sb_log::create_logger("error", &format!("{}/browser.log", logs.path())).unwrap();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let tool = BrowserAutomationTool::new(sb_browser::playwright::product_deps()).unwrap();
        for call in 1..=refused_at {
            let answered = tool
                .execute_raw(&Value::Null, &ToolContext::default())
                .unwrap()
                .await;
            match answered {
                Err(error) => {
                    assert!(call < refused_at, "call {call}: {}", error.message);
                    assert_eq!(error.message, first);
                }
                Ok(result) => {
                    assert_eq!(call, refused_at);
                    assert_eq!(result.content.to_string_lossy(), refused);
                    assert_eq!(result.is_error, Some(true));
                }
            }
        }
        tool.dispose().await.unwrap();
    })
    .unwrap();
}
