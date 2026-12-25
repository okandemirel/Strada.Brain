//! `learning/chains/chain-manager.ts`: loads the stored chains, synthesizes new ones on a timer
//! and takes a chain away when a tool it runs is removed or it is deprecated.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::{ChainInvalidatedEvent, LearningEvent};
use sb_contracts::learning::chains::chain_types::{
    ChainMetadata, ChainMetadataV2, ToolChainConfig, chain_metadata_schema,
    chain_metadata_v2_schema, compute_composite_metadata, migrate_v1_to_v2, steps_match_sequence,
};
use sb_contracts::learning::types::{InstinctStatus, InstinctType};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Value, parse_js};
use sb_rt::{Emit, TimerHandle, set_interval, start};

use super::chain_detector::Detect;
use super::chain_synthesizer::{Synthesize, component_metadata};
use super::chain_validator::ValidatePostSynthesis;
use super::storage::ChainStorage;
use super::support::{join, js_error, js_max, logger, meta, text};
use super::tool::{AnyChainMetadata, CompositeTool, CompositeToolMetadata, ToolRegistry};
use crate::host::date_now;
use crate::learning::storage::learning_storage::InstinctFilter;

/// The metadata `addTool` is handed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddToolMetadata {
    pub read_only: bool,
    pub control_plane_only: Option<bool>,
    pub requires_bridge: Option<bool>,
}

/// What the manager asks of the orchestrator.
pub trait ChainToolHost {
    fn add_tool(
        &self,
        tool: Rc<dyn ITool>,
        metadata: Option<AddToolMetadata>,
    ) -> Result<(), AppError>;
    fn remove_tool(&self, name: &JsString) -> Result<(), AppError>;
}

pub struct ChainManagerDeps {
    pub detector: Rc<dyn Detect>,
    pub synthesizer: Rc<dyn Synthesize>,
    pub tool_registry: Rc<dyn ToolRegistry>,
    pub learning_storage: Rc<dyn ChainStorage>,
    pub orchestrator: Rc<dyn ChainToolHost>,
    pub event_bus: Rc<dyn Emit<LearningEvent>>,
    pub config: ToolChainConfig,
    pub chain_validator: Option<Rc<dyn ValidatePostSynthesis>>,
}

/// A `Set` of strings, in insertion order.
#[derive(Default)]
struct Names(Vec<JsString>);

impl Names {
    fn add(&mut self, name: JsString) {
        if !self.0.contains(&name) {
            self.0.push(name);
        }
    }

    fn delete(&mut self, name: &JsString) {
        self.0.retain(|n| n != name);
    }
}

struct Inner {
    deps: ChainManagerDeps,
    detection_timer: RefCell<Option<TimerHandle>>,
    active_chain_names: RefCell<Names>,
    /// The comma-joined sequences already synthesized.
    active_candidate_keys: RefCell<Names>,
}

#[derive(Clone)]
pub struct ChainManager(Rc<Inner>);

impl ChainManager {
    pub fn new(deps: ChainManagerDeps) -> Self {
        Self(Rc::new(Inner {
            deps,
            detection_timer: RefCell::default(),
            active_chain_names: RefCell::default(),
            active_candidate_keys: RefCell::default(),
        }))
    }

    /// Loads the stored chains and starts the periodic detection.
    pub fn start(&self) -> Result<(), AppError> {
        let config = &self.0.deps.config;
        if !config.enabled {
            logger()?
                .info("Tool chain synthesis disabled", None)
                .map_err(js_error)?;
            return Ok(());
        }

        self.load_existing_chains()?;

        // At least a minute between cycles.
        let interval = js_max(config.detection_interval_ms, 60_000.0);
        let this = self.clone();
        let timer = set_interval(interval, move || {
            start(this.run_detection_cycle());
        });
        *self.0.detection_timer.borrow_mut() = Some(timer);

        let loaded = self.0.active_chain_names.borrow().0.len();
        logger()?
            .info(
                "ChainManager started",
                Some(meta([
                    ("loadedChains", Value::Number(loaded as f64)),
                    (
                        "detectionIntervalMs",
                        Value::Number(config.detection_interval_ms),
                    ),
                ])),
            )
            .map_err(js_error)
    }

    /// Stops the detection timer.
    pub fn stop(&self) {
        if let Some(timer) = self.0.detection_timer.borrow_mut().take() {
            timer.clear();
        }
    }

    /// Registers the stored chains whose component tools all exist. A V1 chain is read as a V2
    /// one; its stored text is left as it is.
    fn load_existing_chains(&self) -> Result<(), AppError> {
        let instincts = self
            .0
            .deps
            .learning_storage
            .get_instincts(&chain_filter())?;
        let live = instincts.into_iter().filter(|i| {
            matches!(
                i.status,
                InstinctStatus::Active | InstinctStatus::Permanent | InstinctStatus::Proposed
            )
        });

        for instinct in live {
            let loaded =
                self.load_chain(&instinct.name, &instinct.action, &instinct.trigger_pattern);
            if let Err(error) = loaded {
                let mut message = JsString::from("Failed to load chain instinct '");
                message.push(&instinct.name);
                message.push_str("'");
                logger()?
                    .debug(message, Some(meta([("error", text(error.message))])))
                    .map_err(js_error)?;
            }
        }
        Ok(())
    }

    /// The body of the loop's `try`.
    fn load_chain(
        &self,
        name: &JsString,
        action: &JsString,
        trigger_pattern: &JsString,
    ) -> Result<(), AppError> {
        let deps = &self.0.deps;
        let parsed = parse_js(action).map_err(js_error)?;
        let Some(chain) = parse_chain_metadata(parsed, name)? else {
            return Ok(());
        };

        let registry = &deps.tool_registry;
        if !chain.tool_sequence.iter().all(|t| registry.has(t)) {
            logger()?
                .debug(skipping(name, "': missing component tools"), None)
                .map_err(js_error)?;
            return Ok(());
        }
        // A chain whose steps run other tools than its sequence is not loaded.
        let step_tools: Vec<JsString> = chain.steps.iter().map(|s| s.tool_name.clone()).collect();
        if !steps_match_sequence(&step_tools, &chain.tool_sequence) {
            logger()?
                .warn(
                    skipping(name, "': steps differ from its tool sequence"),
                    None,
                )
                .map_err(js_error)?;
            return Ok(());
        }

        let mut description = chain
            .description
            .clone()
            .unwrap_or_else(|| trigger_pattern.clone());
        let marker = JsString::from("[rollback-capable]");
        if chain.is_fully_reversible && description.index_of(&marker, 0).is_none() {
            description.push_str(" [rollback-capable]");
        }

        let chain = AnyChainMetadata::V2(Rc::new(chain));
        let tool: Rc<dyn ITool> = Rc::new(CompositeTool::new(
            CompositeToolMetadata {
                name: name.clone(),
                description,
                input_schema: Default::default(),
                chain_metadata: chain.clone(),
                resilience_config: Some(deps.config.resilience.clone()),
            },
            registry.clone(),
            deps.event_bus.clone(),
        ));

        let metadata = compute_composite_metadata(&component_metadata(registry.as_ref(), &chain));
        registry.register_or_update(tool.clone(), metadata)?;
        deps.orchestrator.add_tool(
            tool,
            Some(AddToolMetadata {
                read_only: metadata.read_only,
                control_plane_only: Some(metadata.control_plane_only),
                requires_bridge: Some(metadata.requires_bridge),
            }),
        )?;
        self.0.active_chain_names.borrow_mut().add(name.clone());
        self.0
            .active_candidate_keys
            .borrow_mut()
            .add(trigger_pattern.clone());
        Ok(())
    }

    /// One cycle: detect, pass over the chains already there, synthesize and register.
    pub fn run_detection_cycle(&self) -> LocalFuture<'static, Result<(), AppError>> {
        let this = self.clone();
        Box::pin(async move {
            if let Err(error) = this.detection_cycle().await {
                logger()?
                    .debug(
                        "Chain detection cycle error",
                        Some(meta([("error", text(error.message))])),
                    )
                    .map_err(js_error)?;
            }
            Ok(())
        })
    }

    async fn detection_cycle(&self) -> Result<(), AppError> {
        let deps = &self.0.deps;
        let mut candidates = deps.detector.detect()?;
        {
            let keys = self.0.active_candidate_keys.borrow();
            candidates.retain(|c| !keys.0.contains(&c.key.as_str().into()));
        }
        if candidates.is_empty() {
            return Ok(());
        }
        logger()?
            .info(
                format!(
                    "Chain detection: {} new candidate(s) found",
                    candidates.len()
                )
                .as_str(),
                None,
            )
            .map_err(js_error)?;

        let new_tools = start(deps.synthesizer.synthesize(candidates)).await?;
        for tool in &new_tools {
            let name = JsString::from(tool.name());
            let metadata = deps.tool_registry.get_metadata(&name);
            deps.orchestrator.add_tool(
                tool.clone(),
                metadata.map(|m| AddToolMetadata {
                    read_only: m.read_only,
                    control_plane_only: m.control_plane_only,
                    requires_bridge: m.requires_bridge,
                }),
            )?;
            self.0.active_chain_names.borrow_mut().add(name);
            let key = join(&sequence_of(tool.as_ref())?, ",");
            self.0.active_candidate_keys.borrow_mut().add(key);
        }

        if let Some(validator) = &deps.chain_validator
            && !new_tools.is_empty()
        {
            let instincts = deps.learning_storage.get_instincts(&chain_filter())?;
            for tool in &new_tools {
                let name = JsString::from(tool.name());
                if let Some(instinct) = instincts.iter().find(|i| i.name == name) {
                    validator.validate_post_synthesis(
                        &name,
                        &sequence_of(tool.as_ref())?,
                        &instinct.id,
                    )?;
                }
            }
        }

        if !new_tools.is_empty() {
            logger()?
                .info(
                    format!(
                        "Chain synthesis: {} new composite tool(s) registered",
                        new_tools.len()
                    )
                    .as_str(),
                    None,
                )
                .map_err(js_error)?;
        }
        Ok(())
    }

    /// Takes away every active chain that runs the removed tool.
    pub fn handle_tool_removed(&self, tool_name: &JsString) -> Result<(), AppError> {
        let deps = &self.0.deps;
        let names = self.0.active_chain_names.borrow().0.clone();
        for chain_name in names {
            let Some(tool) = deps.tool_registry.get(&chain_name) else {
                continue;
            };
            let Some(chain) = tool.as_chain() else {
                continue;
            };
            if !chain.contains_tool(tool_name) {
                continue;
            }
            let candidate_key = join(&chain.tool_sequence(), ",");
            deps.tool_registry.unregister(&chain_name);
            deps.orchestrator.remove_tool(&chain_name)?;
            self.0.active_chain_names.borrow_mut().delete(&chain_name);
            self.0
                .active_candidate_keys
                .borrow_mut()
                .delete(&candidate_key);

            let mut reason = JsString::from("Component tool '");
            reason.push(tool_name);
            reason.push_str("' removed");
            self.emit_invalidated(&chain_name, reason);

            let mut message = JsString::from("Auto-invalidated chain '");
            message.push(&chain_name);
            message.push_str("': component '");
            message.push(tool_name);
            message.push_str("' removed");
            logger()?.info(message, None).map_err(js_error)?;
        }
        Ok(())
    }

    /// Takes away a chain the validator deprecated.
    pub fn handle_chain_deprecated(&self, chain_name: &JsString) -> Result<(), AppError> {
        let deps = &self.0.deps;
        let tool = deps.tool_registry.get(chain_name);
        if let Some(chain) = tool.as_ref().and_then(|t| t.as_chain()) {
            let key = join(&chain.tool_sequence(), ",");
            self.0.active_candidate_keys.borrow_mut().delete(&key);
        }

        deps.tool_registry.unregister(chain_name);
        deps.orchestrator.remove_tool(chain_name)?;
        self.0.active_chain_names.borrow_mut().delete(chain_name);

        self.emit_invalidated(chain_name, "Confidence below deprecation threshold".into());

        let mut message = JsString::from("Chain deprecated '");
        message.push(chain_name);
        message.push_str("': confidence below threshold");
        logger()?.info(message, None).map_err(js_error)
    }

    fn emit_invalidated(&self, chain_name: &JsString, reason: JsString) {
        self.0
            .deps
            .event_bus
            .emit(&LearningEvent::ChainInvalidated(ChainInvalidatedEvent {
                chain_name: chain_name.to_string_lossy(),
                reason,
                timestamp: date_now(),
            }));
    }
}

fn chain_filter() -> InstinctFilter {
    InstinctFilter {
        r#type: Some(InstinctType::ToolChain),
        ..InstinctFilter::default()
    }
}

fn skipping(name: &JsString, why: &str) -> JsString {
    let mut message = JsString::from("Skipping chain '");
    message.push(name);
    message.push_str(why);
    message
}

/// `tool.toolSequence` of a synthesized tool.
fn sequence_of(tool: &dyn ITool) -> Result<Vec<JsString>, AppError> {
    tool.as_chain().map(|c| c.tool_sequence()).ok_or_else(|| {
        let mut error = AppError::new("Cannot read properties of undefined (reading 'join')");
        error.name = "TypeError".to_owned();
        error
    })
}

/// V2 first, then V1 migrated in memory; `None` for neither.
fn parse_chain_metadata(
    parsed: Value,
    name: &JsString,
) -> Result<Option<ChainMetadataV2>, AppError> {
    if let Ok(value) = chain_metadata_v2_schema().safe_parse(parsed.clone()) {
        return Ok(ChainMetadataV2::from_parsed(&value));
    }
    if let Ok(value) = chain_metadata_schema().safe_parse(parsed)
        && let Some(v1) = ChainMetadata::from_parsed(&value)
    {
        let migrated = migrate_v1_to_v2(&v1);
        let mut message = JsString::from("Migrated V1 chain '");
        message.push(name);
        message.push_str("' to V2 in-memory");
        logger()?.debug(message, None).map_err(js_error)?;
        return Ok(Some(migrated));
    }
    logger()?
        .debug(
            skipping(name, "': failed both V2 and V1 schema parse"),
            None,
        )
        .map_err(js_error)?;
    Ok(None)
}
