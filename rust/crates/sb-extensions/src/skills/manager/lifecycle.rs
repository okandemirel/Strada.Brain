//! A skill as a plugin of the registry.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_interface::ITool;
use sb_rt::Task;

use crate::error::SkillError;
use crate::plugins::registry::{Plugin, PluginMetadata};
use crate::skills::manifest::{raw_capabilities, raw_skill_dependencies};
use crate::skills::skill_loader::DiscoveredSkill;

/// Puts tools into the app's registry and returns the ones it took (`None` where the callback
/// returns nothing): a name it already holds resolves to that tool, not the skill's.
pub type ToolRegistrar =
    Rc<dyn Fn(&[Rc<dyn ITool>]) -> Result<Option<Vec<Rc<dyn ITool>>>, SkillError>>;
pub type ToolRemover = Rc<dyn Fn(&[String]) -> Result<(), SkillError>>;

struct SkillPlugin {
    metadata: PluginMetadata,
    tools: Vec<Rc<dyn ITool>>,
    tool_names: Vec<String>,
    registrar: Option<ToolRegistrar>,
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl Plugin for SkillPlugin {
    fn metadata(&self) -> &PluginMetadata {
        &self.metadata
    }

    fn initialize(&self) -> Task<Result<(), SkillError>> {
        let registered = match &self.registrar {
            Some(registrar) if !self.tools.is_empty() => registrar(&self.tools).map(|_| ()),
            _ => Ok(()),
        };
        settled(registered)
    }

    /// Nothing to dispose: the environment is restored by the manager.
    fn dispose(&self) -> Task<Result<(), SkillError>> {
        settled(Ok(()))
    }

    fn tool_names(&self) -> Vec<String> {
        self.tool_names.clone()
    }
}

pub(crate) fn create_skill_plugin(
    skill: &DiscoveredSkill,
    tools: Vec<Rc<dyn ITool>>,
    registrar: Option<ToolRegistrar>,
) -> Rc<dyn Plugin> {
    let manifest = &skill.manifest;
    Rc::new(SkillPlugin {
        metadata: PluginMetadata {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            description: manifest.description.to_string_lossy(),
            capabilities: raw_capabilities(manifest),
            permissions: None,
            dependencies: raw_skill_dependencies(manifest),
        },
        tool_names: tools.iter().map(|t| t.name()).collect(),
        tools,
        registrar,
    })
}
