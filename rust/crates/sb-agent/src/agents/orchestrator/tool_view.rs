//! The tools of a run: which are offered, and adding and removing them.

use std::rc::Rc;

use sb_codeintel::agents::dotnet_project_presence::{DOTNET_PROJECT_TOOLS, DotnetProjectPresence};
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_contracts::agents::tools::tool_interface::{ITool, get_tool_metadata};
use sb_js::json::Value;
use sb_js::number::to_fixed;
use sb_log::logger::Meta;
use sb_prompt::agents::tool_schema_budget::summarize_tool_schema_sizes;
use sb_rt::start;
use sb_security::security::read_only_guard::{ReadOnlyToolTraits, check_read_only_tool_access};
use sb_values::common::constants::WRITE_OPERATIONS;
use sb_verify::agents::autonomy::constants::looks_like_write_tool;

use super::Orchestrator;
use super::shell::SkillLoadVerdict;
use crate::error::AgentError;

/// What is known of a tool beside its definition.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkerToolMetadata {
    pub read_only: Option<bool>,
    pub control_plane_only: Option<bool>,
    pub requires_bridge: Option<bool>,
    pub available: Option<bool>,
    pub availability_reason: Option<String>,
}

/// `{ offered, reason? }`.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub offered: bool,
    pub reason: Option<String>,
}

impl Offer {
    fn yes() -> Self {
        Self {
            offered: true,
            reason: None,
        }
    }

    fn no(reason: String) -> Self {
        Self {
            offered: false,
            reason: Some(reason),
        }
    }
}

impl Orchestrator {
    /// Every tool a worker can call right now, by name.
    pub fn offered_tool_names(&self) -> Vec<String> {
        let names: Vec<String> = self
            .tool_definitions
            .borrow()
            .iter()
            .map(|d| d.name.clone())
            .collect();
        names
            .into_iter()
            .filter(|name| self.tool_offered_now(name).offered)
            .collect()
    }

    /// Is this tool offered to workers right now, and if not, why?
    pub fn tool_offered_now(&self, name: &str) -> Offer {
        let Some(metadata) = self.tool_metadata_by_name.borrow().get(name).cloned() else {
            // A name nothing registered cannot have been called by anyone.
            return if self
                .tool_definitions
                .borrow()
                .iter()
                .any(|d| d.name == name)
            {
                Offer::yes()
            } else {
                Offer::no(format!("{name} is not a tool this run has"))
            };
        };
        if DOTNET_PROJECT_TOOLS.contains(&name) && !self.dotnet_project_present() {
            return Offer::no(format!(
                "{name} needs a .sln or .csproj, and this project has none yet"
            ));
        }
        if metadata.control_plane_only == Some(true) {
            return Offer::no(format!("{name} is not offered to workers"));
        }
        // Availability as it is now, from the registry's own map when there is one.
        let live = self
            .live_tool_metadata
            .as_ref()
            .and_then(|live| live.borrow().get(name).cloned());
        let available = live
            .as_ref()
            .and_then(|l| l.available)
            .or(metadata.available);
        if available == Some(false) {
            let first = match &live {
                Some(live) if live.available == Some(false) => live.availability_reason.clone(),
                _ => metadata.availability_reason.clone(),
            };
            let reason = first
                .filter(|r| !r.is_empty())
                .or(metadata.availability_reason)
                .filter(|r| !r.is_empty());
            return Offer::no(reason.unwrap_or_else(|| format!("{name} is currently unavailable")));
        }
        Offer::yes()
    }

    fn dotnet_project_present(&self) -> bool {
        self.dotnet_project_presence
            .borrow_mut()
            .get_or_insert_with(|| DotnetProjectPresence::new(&self.project_path))
            .check()
    }

    /// Holds the tool for the run, with what is known of it; read-only mode holds only what is
    /// classified read-only.
    pub(crate) fn register_tool(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<WorkerToolMetadata>,
    ) -> Result<(), AgentError> {
        let intrinsic = get_tool_metadata(tool.as_ref())?;
        let name = tool.name();
        let existing = self.tool_metadata_by_name.borrow().get(&name).cloned();
        let declared = intrinsic
            .as_ref()
            .filter(|_| !tool.read_only_undeclared())
            .map(|m| m.is_read_only);
        let read_only = match metadata
            .as_ref()
            .and_then(|m| m.read_only)
            .or_else(|| existing.as_ref().and_then(|m| m.read_only))
            .or(declared)
        {
            Some(read_only) => read_only,
            // A tool nobody described: the allowlist and its shape.
            None => {
                !WRITE_OPERATIONS.contains(&name.as_str())
                    && !looks_like_write_tool(&name, Some(&Value::Object(tool.input_schema())))
            }
        };
        let traits = ReadOnlyToolTraits {
            read_only: Some(read_only),
            read_only_inferred: None,
        };
        if !check_read_only_tool_access(&name, self.read_only, Some(traits)).allowed {
            return Ok(());
        }

        let definition = ToolDefinition {
            name: name.clone(),
            description: tool.description(),
            input_schema: tool.input_schema(),
        };
        let replaced = self.tools.borrow_mut().replace(name.clone(), tool);
        drop(replaced);
        let given = metadata.unwrap_or_default();
        let existing = existing.unwrap_or_default();
        let control_plane = name == "ask_user" || name == "show_plan";
        self.tool_metadata_by_name.borrow_mut().replace(
            name.clone(),
            WorkerToolMetadata {
                read_only: Some(read_only),
                control_plane_only: Some(
                    given
                        .control_plane_only
                        .or(existing.control_plane_only)
                        .unwrap_or(control_plane),
                ),
                requires_bridge: Some(
                    given
                        .requires_bridge
                        .or(existing.requires_bridge)
                        .unwrap_or(false),
                ),
                available: Some(given.available.or(existing.available).unwrap_or(true)),
                availability_reason: given.availability_reason.or(existing.availability_reason),
            },
        );
        let mut definitions = self.tool_definitions.borrow_mut();
        match definitions.iter_mut().find(|d| d.name == name) {
            Some(held) => *held = definition,
            None => definitions.push(definition),
        }
        Ok(())
    }

    /// Adds a tool to the run.
    pub fn add_tool(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<WorkerToolMetadata>,
    ) -> Result<(), AgentError> {
        self.register_tool(tool, metadata)
    }

    /// Puts `held` where this run holds the object `tool`: the original patches a method of the
    /// object, which the port does by wrapping it.
    pub fn replace_tool_object(&self, tool: &Rc<dyn ITool>, held: Rc<dyn ITool>) {
        for slot in self.tools.borrow_mut().values_mut() {
            if std::ptr::addr_eq(Rc::as_ptr(slot), Rc::as_ptr(tool)) {
                *slot = held.clone();
            }
        }
    }

    /// Removes a tool from the run.
    pub fn remove_tool(&self, name: &str) {
        let removed = self.tools.borrow_mut().remove(name);
        drop(removed);
        self.tool_metadata_by_name.borrow_mut().remove(name);
        let mut definitions = self.tool_definitions.borrow_mut();
        if let Some(at) = definitions.iter().position(|d| d.name == name) {
            definitions.remove(at);
        }
    }

    /// Hot-loads the skill `create_skill` just wrote, and holds the tools the registry took for
    /// it: what the verdict lists is what this run now holds.
    pub async fn hot_load_skill(
        self: Rc<Self>,
        skill_path: String,
    ) -> Result<Option<SkillLoadVerdict>, AgentError> {
        let load = self
            .on_skill_created
            .clone()
            .ok_or_else(|| AgentError::Named {
                name: "TypeError".to_owned(),
                message: "this.onSkillCreated is not a function".to_owned(),
            })?;
        let verdict = start(async move { load(skill_path).await }).await?;
        let Some(mut verdict) = verdict else {
            return Ok(None);
        };
        let Some(tools) = verdict.tools.clone().filter(|t| !t.is_empty()) else {
            return Ok(Some(verdict));
        };
        let mut held = Vec::new();
        for tool in tools {
            let name = tool.name();
            // A name this run already holds keeps its tool.
            if !self.tools.borrow().contains_key(&name) {
                let metadata = self
                    .live_tool_metadata
                    .as_ref()
                    .and_then(|live| live.borrow().get(&name).cloned());
                self.add_tool(tool.clone(), metadata)?;
            }
            if self
                .tools
                .borrow()
                .get(&name)
                .is_some_and(|own| std::ptr::addr_eq(Rc::as_ptr(own), Rc::as_ptr(&tool)))
            {
                held.push(tool);
            }
        }
        verdict.tools = Some(held);
        Ok(Some(verdict))
    }

    /// The worker's tool list: the same in every phase and role of a run.
    pub fn build_worker_tool_definitions(&self) -> Result<Vec<ToolDefinition>, AgentError> {
        // Once per orchestrator: what the schemas cost per turn, and which tools carry it.
        if !self.tool_schema_budget_logged.get() && !self.tool_definitions.borrow().is_empty() {
            self.tool_schema_budget_logged.set(true);
            let budget = summarize_tool_schema_sizes(&self.tool_definitions.borrow(), None)?;
            let mut meta = Meta::new();
            meta.insert("tools", budget.tools);
            meta.insert("totalChars", budget.total_chars);
            meta.insert(
                "largestShare",
                sb_js::number::to_number(&to_fixed(budget.largest_share, 2)?),
            );
            meta.insert(
                "largest",
                Value::Array(
                    budget
                        .largest
                        .iter()
                        .map(|l| {
                            Value::from(
                                format!("{}={}", l.name, sb_js::number::number_to_string(l.chars))
                                    .as_str(),
                            )
                        })
                        .collect(),
                ),
            );
            sb_log::get_logger()?.info("Tool schema budget", Some(meta))?;
        }
        let definitions = self.tool_definitions.borrow().clone();
        Ok(definitions
            .into_iter()
            .filter(|d| self.tool_offered_now(&d.name).offered)
            .collect())
    }
}
