//! The loop wired over doubles, for the ported cases of the original's vitest files.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, TokenUsage,
    ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_daemon::agent_core::agent_core::{AgentCore, AgentCoreParts};
use sb_daemon::agent_core::agent_core_types::{InstinctRetrieverRef, PartialAgentCoreConfig};
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};
use sb_daemon::agent_core::priority_scorer::PriorityScorer;
use sb_js::JsString;
use sb_learning::agents::instinct_retriever::InsightResult;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_rt::Task;

use super::{Budget, Chat, Tasks};

/// Runs a case on the virtual clock.
pub fn run(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        case.await;
    })
    .unwrap();
}

pub fn advance_ms(ms: u64) {
    sb_rt::pass_virtual_time(ms);
}

pub fn obs(source: ObservationSource, summary: &str, priority: f64) -> AgentObservation {
    create_observation(
        source,
        summary,
        ObservationOptions {
            priority: Some(priority),
            ..ObservationOptions::default()
        },
    )
}

pub fn quiet(mut observation: AgentObservation) -> AgentObservation {
    observation.actionable = false;
    observation
}

/// `collect: vi.fn().mockReturnValue(..)`, or a latched observer that reports once.
pub struct Source {
    items: RefCell<Vec<AgentObservation>>,
    once: bool,
}

impl Observer for Source {
    fn name(&self) -> &str {
        "test"
    }

    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        Ok(if self.once {
            self.items.borrow_mut().drain(..).collect()
        } else {
            self.items.borrow().clone()
        })
    }
}

pub fn repeating(items: Vec<AgentObservation>) -> Rc<Source> {
    Rc::new(Source {
        items: RefCell::new(items),
        once: false,
    })
}

pub fn once(items: Vec<AgentObservation>) -> Rc<Source> {
    Rc::new(Source {
        items: RefCell::new(items),
        once: true,
    })
}

/// How the scripted model answers.
pub enum Reply {
    Text(String),
    Fails(&'static str),
}

/// A reply made from the prompt.
pub type Answer = Box<dyn Fn(&str) -> String>;

/// `vi.fn()` as `provider.chat`.
#[derive(Default)]
pub struct Llm {
    pub prompts: RefCell<Vec<String>>,
    reply: RefCell<Option<Reply>>,
    pub usage: RefCell<Option<TokenUsage>>,
    /// Answers from the prompt, when the case needs ids out of it.
    pub answer: RefCell<Option<Answer>>,
    /// Settled by the case to release a held call.
    pub held: RefCell<Option<Task<()>>>,
    pub name: &'static str,
}

impl Llm {
    pub fn says(&self, json: &str) {
        *self.reply.borrow_mut() = Some(Reply::Text(block(json)));
    }

    pub fn says_text(&self, text: &str) {
        *self.reply.borrow_mut() = Some(Reply::Text(text.to_owned()));
    }

    pub fn fails(&self, message: &'static str) {
        *self.reply.borrow_mut() = Some(Reply::Fails(message));
    }

    pub fn calls(&self) -> usize {
        self.prompts.borrow().len()
    }

    pub fn prompt(&self, at: usize) -> String {
        self.prompts.borrow()[at].clone()
    }
}

pub fn block(json: &str) -> String {
    format!("```json\n{json}\n```")
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Llm {
    fn name(&self) -> String {
        if self.name.is_empty() {
            "scripted".to_owned()
        } else {
            self.name.to_owned()
        }
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let prompt = match messages.first() {
            Some(ConversationMessage::User(message)) => match &message.content {
                UserContent::Text(text) => text.to_string_lossy(),
                UserContent::Blocks(_) => panic!("the prompt is text"),
            },
            _ => panic!("the prompt is the user's message"),
        };
        self.prompts.borrow_mut().push(prompt.clone());
        let held = self.held.borrow().clone();
        if let Some(held) = held {
            held.await;
        }
        let text = match (&*self.answer.borrow(), &*self.reply.borrow()) {
            (Some(answer), _) => block(&answer(&prompt)),
            (None, Some(Reply::Text(text))) => text.clone(),
            (None, Some(Reply::Fails(message))) => return Err(AppError::new(*message)),
            (None, None) => panic!("the case scripted no reply"),
        };
        Ok(ProviderResponse {
            text: text.into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: self.usage.borrow().clone(),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

/// The instinct retriever double.
#[derive(Default)]
pub struct Retriever {
    pub insights: Vec<&'static str>,
    pub ids: Vec<&'static str>,
    pub asked: RefCell<usize>,
    pub recorded: RefCell<Vec<(String, bool)>>,
}

impl InstinctRetrieverRef for Retriever {
    fn get_insights_for_task(
        &self,
        _description: JsString,
    ) -> LocalFuture<'static, Result<InsightResult, AppError>> {
        *self.asked.borrow_mut() += 1;
        let found = InsightResult {
            insights: self.insights.iter().map(|&i| i.into()).collect(),
            matched_instinct_ids: self.ids.iter().map(|&i| i.to_owned()).collect(),
        };
        Box::pin(std::future::ready(Ok(found)))
    }

    fn record_outcome(
        &self,
        instinct_id: &str,
        success: bool,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        self.recorded
            .borrow_mut()
            .push((instinct_id.to_owned(), success));
        Some(Box::pin(std::future::ready(Ok(()))))
    }
}

/// What a case changes of `{ 0 ms, 30, 10 }`.
pub struct Setup {
    pub sources: Vec<Rc<dyn Observer>>,
    pub config: PartialAgentCoreConfig,
    pub retriever: Option<Rc<Retriever>>,
    /// The scripted provider's name, which prices its calls.
    pub provider: &'static str,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            config: PartialAgentCoreConfig {
                min_observation_priority: Some(30.0),
                min_reasoning_interval_ms: Some(0.0),
                budget_floor_pct: Some(10.0),
            },
            retriever: None,
            provider: "",
        }
    }
}

pub struct Rig {
    pub engine: Rc<ObservationEngine>,
    pub llm: Rc<Llm>,
    pub tasks: Rc<Tasks>,
    pub chat: Rc<Chat>,
    pub budget: Rc<Budget>,
    pub health: ProviderHealthRegistry,
    pub core: AgentCore,
}

impl Rig {
    pub fn new(setup: Setup) -> Self {
        let engine = Rc::new(ObservationEngine::new());
        for source in setup.sources {
            engine.register(source);
        }
        let llm = Rc::new(Llm {
            name: setup.provider,
            ..Llm::default()
        });
        let tasks = Rc::new(Tasks::default());
        let chat = Rc::new(Chat::default());
        let budget = Rc::new(Budget::default());
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let retriever = setup.retriever.map(|r| r as Rc<dyn InstinctRetrieverRef>);
        let core = AgentCore::new(AgentCoreParts {
            observation_engine: engine.clone(),
            priority_scorer: PriorityScorer::new(retriever.clone()),
            provider: llm.clone(),
            task_manager: tasks.clone(),
            channel: chat.clone(),
            budget_tracker: budget.clone(),
            instinct_retriever: retriever,
            config: setup.config,
            provider_router: None,
            provider_manager: None,
            health: health.clone(),
        });
        Self {
            engine,
            llm,
            tasks,
            chat,
            budget,
            health,
            core,
        }
    }

    /// One observation source and one scripted decision.
    pub fn with(source: Rc<Source>, json: &str) -> Self {
        let rig = Self::new(Setup {
            sources: vec![source],
            ..Setup::default()
        });
        rig.llm.says(json);
        rig
    }

    pub async fn tick(&self) {
        sb_rt::start(self.core.tick()).await;
        super::world::flush().await;
    }

    pub fn submits(&self) -> usize {
        self.tasks.submits.borrow().len()
    }

    pub fn prompts_submitted(&self) -> Vec<String> {
        self.tasks
            .submits
            .borrow()
            .iter()
            .map(|s| s.2.to_string_lossy())
            .collect()
    }

    pub fn sent(&self) -> Vec<(String, String)> {
        self.chat
            .sends
            .borrow()
            .iter()
            .map(|(chat, text)| (chat.clone(), text.to_string_lossy()))
            .collect()
    }

    /// The observation point of the left-out `getDeferredCount`: what comes back once every
    /// deferral has lapsed. The sources must report once.
    pub fn held_back(&self) -> Vec<&'static str> {
        advance_ms(65 * 60_000);
        self.engine
            .collect()
            .iter()
            .map(|o| o.source.as_str())
            .collect()
    }
}
