//! W12-NULL1: `null`, a list or a scalar handed to the install tool held to the owner's limits,
//! replayed against the original's `holdToOwnerLimits` (`fixtures/sb-agent/W12-NULL1/tools.ts`).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::device_installer::{
    DeviceSettings, HoldTarget, hold_to_owner_limits,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value, stringify};
use sb_replay::Outcome;

struct Install;

#[async_trait::async_trait(?Send)]
impl IToolBase for Install {
    fn name(&self) -> String {
        "unity_device_install".to_owned()
    }

    fn description(&self) -> String {
        String::new()
    }

    fn input_schema(&self) -> Object {
        Object::new()
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let seen = stringify(&Value::Object(input)).unwrap();
        Ok(ToolExecutionResult {
            content: format!("ran {seen}").into(),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for Install {}

struct Kept(RefCell<Rc<dyn ITool>>);

impl HoldTarget for Kept {
    fn tool(&self, _: &str) -> Option<Rc<dyn ITool>> {
        Some(self.0.borrow().clone())
    }

    fn replace_tool(&self, _: &Rc<dyn ITool>, held: Rc<dyn ITool>) {
        *self.0.borrow_mut() = held;
    }
}

#[test]
fn the_held_install_tool_spreads_its_input_into_a_new_object() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W12-NULL1/tools.json");
    let cases: Vec<_> = sb_replay::load_here(&fixture)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == "held")
        .collect();
    assert_eq!(cases.len(), 7);
    sb_rt::run(async move {
        let registry = Kept(RefCell::new(Rc::new(Install)));
        hold_to_owner_limits(&registry, &DeviceSettings::default());
        let held = registry.tool("unity_device_install").unwrap();
        for case in &cases {
            let Outcome::Ok(expected) = &case.expect else {
                panic!("{}: {:?}", case.name, case.expect);
            };
            let input = case.input.get("input").unwrap();
            let result = held
                .execute_raw(input, &ToolContext::default())
                .unwrap()
                .await
                .unwrap();
            let want = expected.get("content").and_then(Value::as_str).unwrap();
            assert_eq!(*want, result.content, "{}", case.name);
        }
    })
    .unwrap();
}
