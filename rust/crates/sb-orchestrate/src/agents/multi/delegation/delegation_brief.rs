//! `agents/multi/delegation/delegation-brief.ts`: what a delegated sub-agent is told: its
//! type's system prompt, the task and the caller's context.

use sb_contracts::agents::multi::delegation::delegation_types::DelegationTypeConfig;
use sb_js::JsString;

pub fn delegation_brief(
    type_config: &DelegationTypeConfig,
    task: &JsString,
    context: Option<&JsString>,
) -> JsString {
    let mut units: Vec<u16> = match &type_config.system_prompt {
        Some(prompt) => prompt.units().to_vec(),
        None => format!(
            "You are a specialized sub-agent for {} tasks. Complete the assigned task concisely and return the result. Do not delegate further.",
            type_config.name.replace('_', " ")
        )
        .encode_utf16()
        .collect(),
    };
    units.extend("\n\nTask: ".encode_utf16());
    units.extend_from_slice(task.units());
    if let Some(context) = context.filter(|context| !context.units().is_empty()) {
        units.extend("\n\nContext: ".encode_utf16());
        units.extend_from_slice(context.units());
    }
    JsString::from_units(units)
}
