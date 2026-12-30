//! Queries over the live agents and the registry.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::AgentInstance;

use super::lifecycle::{AgentManager, LiveAgent};
use super::types::AgentOrchestrator;

impl AgentManager {
    /// The agent's instance, from the registry.
    pub fn get_agent(&self, id: &str) -> Result<Option<AgentInstance>, AppError> {
        self.opts.registry.get_by_id(id)
    }

    /// The orchestrator of an agent in memory.
    pub fn get_live_orchestrator(&self, id: &str) -> Option<Rc<dyn AgentOrchestrator>> {
        self.find_live_agent_by_id(id)
            .map(|live| live.orchestrator.clone())
    }

    /// Every agent the registry holds.
    pub fn get_all_agents(&self) -> Result<Vec<AgentInstance>, AppError> {
        self.opts.registry.get_all()
    }

    /// How many agents are in memory.
    pub fn get_active_count(&self) -> usize {
        self.agents.borrow().len()
    }

    pub(super) fn sync_live_agent_chat_id(
        &self,
        live: Rc<LiveAgent>,
        chat_id: &str,
    ) -> Result<Rc<LiveAgent>, AppError> {
        if live.instance.borrow().chat_id == chat_id {
            return Ok(live);
        }
        let instance = AgentInstance {
            chat_id: chat_id.to_owned(),
            ..live.instance()
        };
        *live.instance.borrow_mut() = instance.clone();
        self.opts.registry.upsert(&instance)?;
        Ok(live)
    }

    pub(super) fn find_live_agent_by_id(&self, id: &str) -> Option<Rc<LiveAgent>> {
        self.agents
            .borrow()
            .values()
            .find(|live| live.instance.borrow().id == id)
            .cloned()
    }
}
