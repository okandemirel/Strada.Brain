//! The base system prompt and the vault hint in it.

use std::rc::Rc;
use std::sync::LazyLock;

use sb_codeintel::intelligence::framework::framework_prompt_generator::{
    FrameworkPromptGenerator, Trim,
};
use sb_contracts::vault::vault_registry::VaultInitStatus;
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_log::logger::Meta;
use sb_prompt::agents::context::strada_knowledge::{
    DepsContextOptions, STRADA_AGENT_PREAMBLE, STRADA_STATIC_FRAMEWORK_KNOWLEDGE,
    VaultAvailability, build_capability_manifest, build_crash_notification_section,
    build_deps_context, build_identity_section, build_project_context, build_tool_usage_hints,
    strada_system_prompt,
};
use sb_security::security::read_only_guard::get_read_only_system_prompt;

use super::Orchestrator;
use crate::error::AgentError;

/// What the orchestrator reads of the framework prompt generator.
pub trait FrameworkKnowledge {
    fn build_framework_knowledge_section(&self) -> Result<Option<JsString>, AgentError>;
    fn get_last_trim(&self) -> Option<Trim>;
}

impl FrameworkKnowledge for FrameworkPromptGenerator {
    fn build_framework_knowledge_section(&self) -> Result<Option<JsString>, AgentError> {
        FrameworkPromptGenerator::build_framework_knowledge_section(self)
            .map_err(|e| AgentError::other(e.to_string()))
    }

    fn get_last_trim(&self) -> Option<Trim> {
        FrameworkPromptGenerator::get_last_trim(self)
    }
}

static FRAMEWORK_PATH: LazyLock<Option<RegExp>> = LazyLock::new(|| {
    RegExp::new(
        JsString::from(r"(^|\/)Strada\.(Core|Modules)(\/|$)").units(),
        "i",
    )
    .ok()
});

fn is_framework_file(path: &str) -> bool {
    let path: Vec<u16> = path.replace('\\', "/").encode_utf16().collect();
    FRAMEWORK_PATH
        .as_ref()
        .is_some_and(|re| re.clone().try_test(&path).unwrap_or(false))
}

impl Orchestrator {
    /// The base system prompt, rebuilt first when the project vault has moved on since its
    /// vault hint was written.
    pub fn system_prompt(&self) -> Result<JsString, AgentError> {
        if Some(self.current_vault_hint_state()) != *self.vault_hint_state.borrow() {
            self.rebuild_base_system_prompt()?;
        }
        Ok(self.base_system_prompt.borrow().clone())
    }

    pub(crate) fn set_system_prompt(&self, prompt: JsString) {
        *self.base_system_prompt.borrow_mut() = prompt;
    }

    pub fn set_framework_prompt_generator(
        &self,
        generator: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AgentError> {
        *self.framework_prompt_generator.borrow_mut() = Some(generator);
        self.rebuild_base_system_prompt()
    }

    /// What the vault holds for this project, for the tool-usage hint. Resolved by path: the
    /// self-vault is always registered and says nothing about this project.
    fn describe_vault_availability(&self) -> Option<VaultAvailability> {
        let state = self.current_vault_hint_state();
        *self.vault_hint_state.borrow_mut() = Some(state);
        let registry = self.vault_registry.as_ref()?;
        if self.source_project_path.is_empty() {
            return None;
        }
        let none = VaultAvailability {
            indexed_file_count: 0.0,
            framework_file_count: 0.0,
            indexing: false,
        };
        let Some(vault) = registry.vault_for_path(&self.source_project_path, None) else {
            return Some(none);
        };
        // The first index still running: what it lists so far is partial.
        if registry
            .init_state(&vault.id())
            .is_some_and(|s| s.status == VaultInitStatus::Indexing)
        {
            return Some(VaultAvailability {
                indexing: true,
                ..none
            });
        }
        // A vault that cannot be read is one the agent should not be sent to.
        let files = vault.list_files().ok()?;
        let framework = files.iter().filter(|f| is_framework_file(&f.path)).count();
        Some(VaultAvailability {
            indexed_file_count: files.len() as f64,
            framework_file_count: framework as f64,
            indexing: false,
        })
    }

    /// Whether a vault is registered under this name.
    fn has_vault_named(&self, name: &str) -> bool {
        self.vault_registry.as_ref().is_some_and(|registry| {
            registry
                .registered()
                .iter()
                .any(|v| registry.name(&v.id()).as_deref() == Some(name))
        })
    }

    /// What the vault hint depends on: the project's vault and its init status.
    fn current_vault_hint_state(&self) -> String {
        let Some(registry) = &self.vault_registry else {
            return "off".to_owned();
        };
        if self.source_project_path.is_empty() {
            return "off".to_owned();
        }
        match registry.vault_for_path(&self.source_project_path, None) {
            None => "none".to_owned(),
            Some(vault) => {
                let id = vault.id();
                let status = registry
                    .init_state(&id)
                    .map_or("untracked".to_owned(), |s| s.status.to_string());
                format!("{id}:{status}")
            }
        }
    }

    pub(crate) fn rebuild_base_system_prompt(&self) -> Result<(), AgentError> {
        let generator = self.framework_prompt_generator.borrow().clone();
        let framework_section = match &generator {
            Some(generator) => generator.build_framework_knowledge_section()?,
            None => None,
        };
        if let Some(trim) = generator.as_ref().and_then(|g| g.get_last_trim()) {
            let mut meta = Meta::new();
            meta.insert("density", trim.density);
            meta.insert("untrimmedChars", trim.untrimmed_chars as f64);
            meta.insert("chars", trim.chars as f64);
            sb_log::get_logger()?.info(
                "Framework knowledge section trimmed to fit the prompt budget",
                Some(meta),
            )?;
        }
        // The live section alone is a list of names; the static knowledge carries the usage
        // contracts. A run needs both.
        let mut prompt = match framework_section.filter(|s| !s.is_empty()) {
            Some(section) => {
                let mut base = JsString::from(STRADA_AGENT_PREAMBLE);
                base.push(&section);
                base.push_str("\n\n");
                base.push_str(STRADA_STATIC_FRAMEWORK_KNOWLEDGE);
                base
            }
            None => JsString::from(strada_system_prompt().as_str()),
        };
        prompt.push_str(&build_project_context(&self.project_path));
        let deps = {
            let status = self.strada_deps.borrow().clone();
            let vault_named = |name: &str| self.has_vault_named(name);
            build_deps_context(
                status.as_ref(),
                &DepsContextOptions {
                    project_path: Some(&self.source_project_path),
                    vault_named: Some(&vault_named),
                },
            )?
        };
        prompt.push_str(&deps);
        prompt.push_str(&build_capability_manifest());
        prompt.push_str(&build_tool_usage_hints(
            self.describe_vault_availability().as_ref(),
        ));
        if self.read_only {
            prompt.push_str(get_read_only_system_prompt());
        }
        if let Some(identity) = &self.get_identity_state {
            prompt.push(&build_identity_section(&identity())?);
        }
        if let Some(crash) = &self.crash_recovery_context {
            prompt.push_str(&build_crash_notification_section(crash)?);
        }
        self.set_system_prompt(prompt);
        Ok(())
    }
}
