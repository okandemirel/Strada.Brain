//! The planner's prompts and what of the runtime goes into them.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;

pub(super) use super::prompt_text::REACTIVE_PROMPT;
use super::prompt_text::{ONE_PROVIDER_HINT, PROACTIVE_HEAD, PROACTIVE_RULES, PROACTIVE_TAIL};
use crate::text::js;

/// A live section of the prompt: nothing to say is `None`.
pub type Section = Rc<dyn Fn() -> Option<JsString>>;

/// A live section whose read can fail; the failure fails the planning call.
pub type FallibleSection = Rc<dyn Fn() -> Result<Option<JsString>, AppError>>;

/// Runtime context, so that the model can decide how fine to cut.
#[derive(Clone)]
pub struct DecompositionContext {
    /// Healthy providers in the chain.
    pub provider_count: f64,
    /// Node cap across all depths; 12 when not given.
    pub max_total_nodes: Option<f64>,
    /// The primary provider's behavioral strengths.
    pub provider_strengths: Option<JsString>,
    /// The framework API, read from the frameworks' own source.
    pub framework_knowledge: Option<FallibleSection>,
    /// The live healthy-provider count, instead of `provider_count`.
    pub live_provider_count: Option<Rc<dyn Fn() -> f64>>,
    /// What the project already holds, measured at decomposition time.
    pub project_inventory: Option<Section>,
}

impl DecompositionContext {
    pub fn new(provider_count: f64) -> Self {
        Self {
            provider_count,
            max_total_nodes: None,
            provider_strengths: None,
            framework_knowledge: None,
            live_provider_count: None,
            project_inventory: None,
        }
    }
}

/// An empty section is no section.
fn said(section: Option<JsString>) -> Option<JsString> {
    section.filter(|s| !s.is_empty())
}

pub fn build_proactive_prompt(ctx: Option<&DecompositionContext>) -> Result<JsString, AppError> {
    let framework = said(
        ctx.and_then(|c| c.framework_knowledge.as_ref())
            .map_or(Ok(None), |f| f())?,
    )
    .map_or_else(JsString::new, |section| {
        js!(
            "\n\nThe frameworks below were read from their own source at startup. Plan against what they actually provide, not against what a similar framework would:\n\n",
            section
        )
    });
    let inventory = said(
        ctx.and_then(|c| c.project_inventory.as_ref())
            .and_then(|f| f()),
    )
    .map_or_else(JsString::new, |section| js!("\n\n", section));
    let providers = ctx.map_or(1.0, |c| {
        c.live_provider_count
            .as_ref()
            .map_or(c.provider_count, |live| live())
    });
    let max_nodes = ctx.and_then(|c| c.max_total_nodes).unwrap_or(12.0);
    let provider_hint = if providers <= 1.0 {
        JsString::from(ONE_PROVIDER_HINT)
    } else {
        js!(
            "\n- ",
            providers,
            " providers are available — independent goals can run in parallel"
        )
    };
    let behavioral = said(ctx.and_then(|c| c.provider_strengths.clone()))
        .map_or_else(JsString::new, |strengths| {
            js!("\n- Provider behavioral profile: ", strengths)
        });

    Ok(js!(
        PROACTIVE_HEAD,
        max_nodes,
        PROACTIVE_RULES,
        provider_hint,
        behavioral,
        inventory,
        framework,
        PROACTIVE_TAIL
    ))
}
