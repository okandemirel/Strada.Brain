//! `holdToOwnerLimits`: a worker may call the install tool itself, and is held to the same
//! limits.
//!
//! The original replaces `execute` on the registered tool object, which every holder of that
//! object executes. Here the object is wrapped, and the wrapper replaces it wherever a holder
//! kept it ([`HoldTarget::replace_tool`]).

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolMetadata,
};
use sb_contracts::agents::tools::tool_interface::{ChainToolShape, ITool};
use sb_contracts::{AppError, LocalFuture};
use sb_js::Regex;
use sb_js::json::{Object, Value};
use sb_js::{JsString, js_concat};
use sb_toolset::core::tool_registry::ToolRegistry;

use super::{DeviceSettings, INSTALL_TOOL};

/// Where the install tool is registered, and who else holds it.
pub trait HoldTarget {
    /// `registry.get?.("unity_install_player")`.
    fn tool(&self, name: &str) -> Option<Rc<dyn ITool>>;
    /// Puts `held` where `tool` was.
    fn replace_tool(&self, tool: &Rc<dyn ITool>, held: Rc<dyn ITool>);
}

/// The install tool of the daemon's registry, and the root orchestrator that already took it.
pub struct RegisteredTools {
    pub registry: Rc<ToolRegistry>,
    pub orchestrator: Option<Rc<Orchestrator>>,
}

impl HoldTarget for RegisteredTools {
    fn tool(&self, name: &str) -> Option<Rc<dyn ITool>> {
        self.registry.get(name)
    }

    fn replace_tool(&self, tool: &Rc<dyn ITool>, held: Rc<dyn ITool>) {
        self.registry.replace_tool_object(tool, held.clone());
        if let Some(orchestrator) = &self.orchestrator {
            orchestrator.replace_tool_object(tool, held);
        }
    }
}

/// A tool and the one that wraps it with the owner's limits.
type Limited = (Weak<dyn ITool>, Weak<dyn ITool>);

thread_local! {
    /// Tools already held, each with its wrapper: a second call adds no second wrapper.
    static HELD: RefCell<Vec<Limited>> = RefCell::default();
}

fn same(weak: &Weak<dyn ITool>, tool: &Rc<dyn ITool>) -> bool {
    weak.upgrade()
        .is_some_and(|other| std::ptr::addr_eq(Rc::as_ptr(&other), Rc::as_ptr(tool)))
}

pub fn hold_to_owner_limits(target: &dyn HoldTarget, settings: &DeviceSettings) {
    let Some(tool) = target.tool(INSTALL_TOOL) else {
        return;
    };
    let known = HELD.with_borrow_mut(|held| {
        held.retain(|(_, wrapper)| wrapper.strong_count() > 0);
        held.iter()
            .find(|(inner, wrapper)| same(inner, &tool) || same(wrapper, &tool))
            .and_then(|(_, wrapper)| wrapper.upgrade())
    });
    if let Some(wrapper) = known {
        // The first settings stay.
        if !std::ptr::addr_eq(Rc::as_ptr(&wrapper), Rc::as_ptr(&tool)) {
            target.replace_tool(&tool, wrapper);
        }
        return;
    }
    let wrapper: Rc<dyn ITool> = Rc::new(Held {
        inner: tool.clone(),
        settings: settings.clone(),
    });
    HELD.with_borrow_mut(|held| held.push((Rc::downgrade(&tool), Rc::downgrade(&wrapper))));
    target.replace_tool(&tool, wrapper);
}

struct Held {
    inner: Rc<dyn ITool>,
    settings: DeviceSettings,
}

fn is_emulator(id: &JsString) -> bool {
    Regex::new(r"^emulator-\d+$", "").is_ok_and(|mut re| re.test_js(id).unwrap_or(false))
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Held {
    fn name(&self) -> String {
        self.inner.name()
    }

    fn description(&self) -> String {
        self.inner.description()
    }

    fn input_schema(&self) -> Object {
        self.inner.input_schema()
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let mut allowed = input;
        let mut left: Vec<&str> = Vec::new();
        let chosen = match allowed.get("deviceId") {
            None | Some(Value::Undefined) => true,
            Some(Value::String(id)) => {
                self.settings
                    .device_id
                    .as_ref()
                    .is_some_and(|named| id.units().iter().copied().eq(named.encode_utf16()))
                    || is_emulator(id)
            }
            Some(_) => false,
        };
        if !chosen {
            allowed.remove("deviceId");
            left.push(
                "deviceId was not passed: only an emulator, or the device the owner named in \
                 CAMPAIGN_DEVICE_ID, can be chosen by id (without one, a booted simulator or \
                 emulator is used)",
            );
        }
        let given =
            |input: &Object, key: &str| !matches!(input.get(key), None | Some(Value::Undefined));
        if given(&allowed, "uninstallExisting") {
            allowed.remove("uninstallExisting");
            left.push(
                "uninstallExisting was not passed: an installed app and its data are never removed",
            );
        }
        if given(&allowed, "allowProvisioningUpdates")
            && self.settings.allow_provisioning_updates != Some(true)
        {
            allowed.remove("allowProvisioningUpdates");
            left.push("allowProvisioningUpdates was not passed: CAMPAIGN_ALLOW_PROVISIONING_UPDATES is off");
        }
        let mut result = self.inner.execute(allowed, context).await?;
        if !left.is_empty() {
            let note = format!("\n\nNote: {}.", left.join("; "));
            result.content = js_concat(&[&result.content, &JsString::from(note.as_str())]);
        }
        Ok(result)
    }
}

impl ITool for Held {
    /// `{ ...input }`: a text or a list arrives as its indices, anything else as nothing.
    fn execute_raw(
        &self,
        input: &Value,
        context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        let mut spread = Object::new();
        match input {
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    spread.insert(index.to_string().as_str(), item.clone());
                }
            }
            Value::String(text) => {
                for (index, unit) in text.units().iter().enumerate() {
                    let one = JsString::from_units(vec![*unit]);
                    spread.insert(index.to_string().as_str(), Value::String(one));
                }
            }
            _ => {}
        }
        let context = context.clone();
        Some(Box::pin(self.execute(spread, context)))
    }

    fn as_chain(&self) -> Option<&dyn ChainToolShape> {
        self.inner.as_chain()
    }

    fn is_plugin(&self) -> Option<bool> {
        self.inner.is_plugin()
    }

    fn metadata(&self) -> Option<ToolMetadata> {
        self.inner.metadata()
    }

    fn read_only_undeclared(&self) -> bool {
        self.inner.read_only_undeclared()
    }

    fn get_metadata(&self) -> Result<Option<ToolMetadata>, AppError> {
        self.inner.get_metadata()
    }
}
