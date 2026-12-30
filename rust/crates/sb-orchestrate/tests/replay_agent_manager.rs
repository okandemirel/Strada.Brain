//! The agent manager against recorded runs of the original: which agent is created, evicted or
//! reused, the queue notices, the batched prompts and the order of calls, under a virtual clock.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_js::json::Value;
use sb_replay::{Outcome, assert_replay};

mod agent_manager_world;

fn replay(fixture: &Path) {
    assert_replay(fixture, |case| {
        let dir = tempfile::TempDir::new().unwrap();
        let scratch = dir.path().to_string_lossy().into_owned();
        let input = case.input.clone();
        let out: Rc<RefCell<Value>> = Rc::new(RefCell::new(Value::Null));
        let kept = out.clone();
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            let value = agent_manager_world::scenario(input, scratch).await;
            *kept.borrow_mut() = value;
        })
        .unwrap();
        let value = out.borrow().clone();
        Outcome::ok(value)
    });
}

#[test]
fn the_agent_manager_does_what_the_original_did() {
    let logs = tempfile::TempDir::new().unwrap();
    sb_log::logger::create_logger_with_console(
        "info",
        &logs.path().join("del2.log").to_string_lossy(),
        Box::new(std::io::sink()),
    )
    .unwrap();
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-orchestrate/W8-DEL2");
    replay(&here.join("manager.json"));
    if let Ok(more) = std::env::var("SB_HELD_OUT_DEL2") {
        replay(Path::new(&more));
    }
}
