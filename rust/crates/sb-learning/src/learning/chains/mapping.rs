//! `learning/chains/composite-tool.ts`: the parameter mappings of a step (shared by the V1 run,
//! the V2 run and the review plan) and the reading of a step's output.

use std::collections::HashSet;

use sb_contracts::learning::chains::chain_types::{ChainStepMapping, ParameterSource};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse_js};

/// The outputs of the completed steps, by step id, in the order each id first completed.
#[derive(Clone, Debug, Default)]
pub struct StepOutputs(Vec<(JsString, Object)>);

impl StepOutputs {
    pub fn set(&mut self, step_id: JsString, output: Object) {
        match self.0.iter_mut().find(|(id, _)| *id == step_id) {
            Some((_, held)) => *held = output,
            None => self.0.push((step_id, output)),
        }
    }

    pub fn get(&self, step_id: &JsString) -> Option<&Object> {
        self.0.iter().find(|(id, _)| id == step_id).map(|(_, o)| o)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Object> {
        self.0.iter().map(|(_, o)| o)
    }
}

/// The members of `Object.prototype` that are functions.
const PROTOTYPE_FUNCTIONS: [&str; 11] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "toLocaleString",
];

/// `object[key]` of a plain object, `None` where `key in object` is false. An inherited function
/// is held as `Value::Undefined`, which `JSON.stringify` drops as it drops a function, and the
/// inherited `__proto__` as the empty object it prints as.
pub(super) fn property(object: &Object, key: &JsString) -> Option<Value> {
    if let Some(own) = object.get(key.clone()) {
        return Some(own.clone());
    }
    if key == "__proto__" {
        return Some(Value::Object(Object::new()));
    }
    PROTOTYPE_FUNCTIONS
        .iter()
        .any(|name| key == *name)
        .then_some(Value::Undefined)
}

/// What a `previousOutput` mapping resolves to.
pub(super) enum Resolved {
    Value(Value),
    /// While planning: only an earlier step's output can supply it.
    FromEarlierOutput,
}

/// A step's input. `unresolved` holds the keys only an earlier output can supply; their value in
/// `input` is a placeholder.
#[derive(Default)]
pub(super) struct StepInput {
    pub input: Object,
    pub unresolved: HashSet<JsString>,
}

impl StepInput {
    fn assign(&mut self, name: &JsString, value: Resolved) {
        // `stepInput["__proto__"] = ...` sets no property.
        if name == "__proto__" {
            return;
        }
        match value {
            Resolved::Value(value) => {
                self.unresolved.remove(name);
                self.input.insert(name.clone(), value);
            }
            Resolved::FromEarlierOutput => {
                self.unresolved.insert(name.clone());
                self.input.insert(name.clone(), Value::Undefined);
            }
        }
    }
}

/// Applies a step's parameter mappings. The callers differ only in how a `previousOutput`
/// mapping resolves (`None` is `undefined`).
pub(super) fn map_step_input(
    mappings: &[ChainStepMapping],
    step_index: f64,
    user_input: &Object,
    from_output: impl Fn(Option<&JsString>) -> Option<Resolved>,
) -> StepInput {
    let mut step_input = StepInput::default();
    for mapping in mappings {
        if mapping.step_index != step_index {
            continue;
        }
        let name = &mapping.parameter_name;
        let default = mapping
            .default_value
            .as_ref()
            .filter(|v| !matches!(v, Value::Undefined));
        let source_key = mapping.source_key.as_ref();
        let resolved = match mapping.source {
            ParameterSource::UserInput => source_key
                .filter(|k| !k.is_empty())
                .and_then(|k| property(user_input, k))
                .or_else(|| default.cloned())
                .map(Resolved::Value),
            ParameterSource::PreviousOutput => {
                from_output(source_key).or_else(|| default.cloned().map(Resolved::Value))
            }
            ParameterSource::Constant => {
                Some(Resolved::Value(default.cloned().unwrap_or_else(|| {
                    source_key.map_or(Value::Undefined, |k| Value::String(k.clone()))
                })))
            }
        };
        if let Some(value) = resolved {
            step_input.assign(name, value);
        }
    }
    step_input
}

/// A step's output as the record the next step's mappings read: the object or array it prints,
/// without the three keys that reach a prototype, else `{ result: content }`.
pub(super) fn parse_step_output(content: &JsString) -> Object {
    let mut safe = Object::new();
    match parse_js(content) {
        Ok(ref parsed) if parsed.as_object().is_some() => {
            for (key, value) in parsed.as_object().into_iter().flat_map(Object::iter) {
                if key != "__proto__" && key != "constructor" && key != "prototype" {
                    safe.insert(key.clone(), value.clone());
                }
            }
        }
        Ok(ref parsed) if parsed.as_array().is_some() => {
            let items = parsed.as_array().unwrap_or_default();
            for (i, value) in items.iter().enumerate() {
                safe.insert(i.to_string().as_str(), value.clone());
            }
        }
        _ => {
            safe.insert("result", Value::String(content.clone()));
        }
    }
    safe
}
