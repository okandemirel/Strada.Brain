//! What is offered to agents: the availability of each registered tool, and the runtime's status.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::core::tool_registry_types::ToolMetadata as BrainToolMetadata;
use sb_js::json::Value;
use sb_js::{JsString, cmp16};
use sb_log::{Meta, MetaValue, get_logger_safe};

use super::bridge::StradaMcpRuntime;
use super::types::{McpThrown, McpToolMetadata};

/// `{ available, availabilityReason }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Availability {
    pub available: Option<bool>,
    pub availability_reason: Option<JsString>,
}

impl Availability {
    pub(super) fn yes() -> Self {
        Availability {
            available: Some(true),
            availability_reason: None,
        }
    }

    pub(super) fn no(reason: JsString) -> Self {
        Availability {
            available: Some(false),
            availability_reason: Some(reason),
        }
    }
}

/// The registry's `Map<string, ToolMetadata>`, in its order.
pub type MetadataMap = Rc<RefCell<Vec<(String, BrainToolMetadata)>>>;

#[derive(Clone, Debug, PartialEq)]
pub struct StradaMcpRuntimeStatus {
    pub installed: bool,
    pub source_path: Option<String>,
    pub version: Value,
    pub tool_count: usize,
    pub resource_count: usize,
    pub prompt_count: usize,
    pub bridge_configured: bool,
    pub bridge_connected: bool,
    pub bridge_state: String,
    pub available_tool_count: usize,
    pub unavailable_tool_count: usize,
    pub active_editor_port: Option<f64>,
    pub active_editor_instance_id: Option<String>,
    pub active_editor_project_name: Option<String>,
    pub editor_selection_source: Option<String>,
    pub editor_discovery_count: f64,
    pub bridge_unavailable_reason: Option<JsString>,
    pub last_error: Option<JsString>,
    pub bridge_protocol_version: Option<String>,
    pub bridge_capability_method_count: usize,
    pub install_source: Option<&'static str>,
    /// The refused copy's path and reason.
    pub refused_copy: Option<(String, String)>,
}

impl StradaMcpRuntime {
    pub fn register_tool(&self, name: &str, metadata: &McpToolMetadata) {
        {
            let mut registered = self.registered.borrow_mut();
            let add = |list: &mut Vec<String>| {
                if !list.iter().any(|n| n == name) {
                    list.push(name.to_owned());
                }
            };
            add(&mut registered.tools);
            if metadata.needs_bridge() {
                add(&mut registered.bridge_tools);
            }
            let entry = (
                name.to_owned(),
                metadata.required_bridge_methods.clone().unwrap_or_default(),
                metadata
                    .required_bridge_capabilities
                    .clone()
                    .unwrap_or_default(),
            );
            match registered.requirements.iter_mut().find(|r| r.0 == name) {
                Some(slot) => *slot = entry,
                None => registered.requirements.push(entry),
            }
        }
        self.sync_tool_metadata(name);
    }

    pub fn bind_tool_metadata_map(&self, map: MetadataMap) {
        self.registered.borrow_mut().metadata_map = Some(map);
        self.sync_all_tool_metadata();
    }

    pub fn get_tool_availability(
        &self,
        metadata: &McpToolMetadata,
    ) -> Result<Availability, McpThrown> {
        metadata.reading("requiresBridge")?;
        if !metadata.needs_bridge() {
            return Ok(Availability::yes());
        }
        Ok(self.availability_of(
            metadata.required_bridge_methods.as_deref(),
            metadata.required_bridge_capabilities.as_deref(),
        ))
    }

    pub fn get_status(&self) -> Result<StradaMcpRuntimeStatus, McpThrown> {
        let mut unavailable = 0;
        for tool in &self.parts.tools {
            if self.get_tool_availability(&tool.metadata())?.available == Some(false) {
                unavailable += 1;
            }
        }
        let state = self.state.borrow();
        Ok(StradaMcpRuntimeStatus {
            installed: true,
            source_path: self.source.path.clone(),
            version: self.source.version.clone(),
            tool_count: self.parts.tools.len(),
            resource_count: self.parts.resource_count,
            prompt_count: self.parts.prompt_count,
            bridge_configured: self.bridge_configured,
            bridge_connected: state.bridge_connected,
            bridge_state: state.bridge_state.clone(),
            available_tool_count: self.parts.tools.len() - unavailable,
            unavailable_tool_count: unavailable,
            active_editor_port: state.active_port,
            active_editor_instance_id: state.active_instance_id.clone(),
            active_editor_project_name: state.active_project_name.clone(),
            editor_selection_source: state.selection_source.clone(),
            editor_discovery_count: state.discovery_count,
            bridge_unavailable_reason: (unavailable > 0).then(|| state.unavailable_reason.clone()),
            last_error: state.last_error.clone(),
            bridge_protocol_version: state
                .capabilities
                .as_ref()
                .and_then(|c| c.protocol_version.clone()),
            bridge_capability_method_count: state
                .capabilities
                .as_ref()
                .and_then(|c| c.supported_methods.as_ref())
                .map_or(0, Vec::len),
            install_source: self.source.source.map(|s| s.as_str()),
            refused_copy: self
                .source
                .refused
                .as_ref()
                .map(|r| (r.path.clone(), r.reason.clone())),
        })
    }

    pub(super) fn sync_all_tool_metadata(&self) {
        let names = self.registered.borrow().tools.clone();
        for name in &names {
            self.sync_tool_metadata(name);
        }
        // Availability flips are said, once per flip.
        let map = self.registered.borrow().metadata_map.clone();
        let mut dropped: Vec<&String> = names
            .iter()
            .filter(|name| {
                map.as_ref().is_some_and(|map| {
                    map.borrow()
                        .iter()
                        .any(|(k, v)| k == *name && v.available == Some(false))
                })
            })
            .collect();
        dropped.sort_by(|a, b| cmp16(a, b));
        let signature = dropped
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(",");
        if signature == self.registered.borrow().last_signature {
            return;
        }
        self.registered.borrow_mut().last_signature = signature;
        if dropped.is_empty() {
            let _ = get_logger_safe().info("All bridge-gated tools available again", None);
            return;
        }
        let shown = dropped
            .iter()
            .take(20)
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let meta: Meta = [
            ("count", MetaValue::Data((dropped.len() as f64).into())),
            ("tools", MetaValue::Data(shown.into())),
            (
                "reason",
                MetaValue::Data(Value::String(
                    self.state.borrow().unavailable_reason.clone(),
                )),
            ),
        ]
        .into_iter()
        .collect();
        let _ = get_logger_safe().warn(
            "Bridge-gated tools are UNAVAILABLE and hidden from agents",
            Some(meta),
        );
    }

    fn sync_tool_metadata(&self, name: &str) {
        let (map, is_bridge, requirements) = {
            let registered = self.registered.borrow();
            (
                registered.metadata_map.clone(),
                registered.bridge_tools.iter().any(|n| n == name),
                registered
                    .requirements
                    .iter()
                    .find(|r| r.0 == name)
                    .map(|r| (r.1.clone(), r.2.clone())),
            )
        };
        let Some(map) = map else { return };
        let Some(requires) = map
            .borrow()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, m)| m.requires_bridge == Some(true))
        else {
            return;
        };
        let availability = if is_bridge || requires {
            let (methods, capabilities) = requirements.unzip();
            self.availability_of(methods.as_deref(), capabilities.as_deref())
        } else {
            Availability::yes()
        };
        if let Some((_, metadata)) = map.borrow_mut().iter_mut().find(|(k, _)| k == name) {
            metadata.available = availability.available;
            metadata.availability_reason = availability
                .availability_reason
                .map(|r| r.to_string_lossy());
        }
    }
}
