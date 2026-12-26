//! `agents/providers/selection/model-probe.ts`: the probe a new model passes before it may be
//! chosen. It answers, calls a tool with valid arguments, returns valid structured output and
//! writes a small piece of C# that parses.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::LazyLock;

use sb_budget::agents::providers::billed_call::{
    AskedModel, OwnerlessBilling, ProviderCallBilling, billed_chat,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_codeintel::vault::symbol_extractor::{Node, Source, with_csharp_tree};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, ProviderResponse, StopReason,
    ToolDefinition, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{ProviderCallOptions, ResponseSchema};
use sb_contracts::types::index::JsonObject;
use sb_js::json::{self, Value};
use sb_js::jsre::RegExp;
use sb_js::zod::{self, Schema};
use sb_js::{JsString, Regex, trim};
use sb_log::secret_patterns::sanitize_secrets;
use sb_rt::{AbortSignal, start};

use super::model_roster::{ProbeCheck, ProbeVerdict};
use super::model_shape::{
    force_response_format, names_response_format, note_response_format_refused,
    was_response_format_refused,
};
use crate::agents::providers::provider_error_status::{http_status_of, model_unsupported};
use crate::agents::providers::provider_registry::ProbeProvider;
use crate::agents::providers::selection::chain_model_failure::status_of;
use crate::re;

pub const PROBE_MAX_TOKENS: f64 = 2_048.0;
pub const PROBE_RETRY_MAX_TOKENS: f64 = 4_096.0;
/// 5 checks' calls, one without a refused field, one retry at the higher cap.
pub const MAX_PROBE_CALLS: f64 = 7.0;

const PROBE_TOOL_NAME: &str = "record_greenhouse_reading";
const PROBE_TOOL_DESCRIPTION: &str = "Record one reading taken in a greenhouse bed.";
/// Uses every JSON Schema construct the built-in tools use.
const PROBE_TOOL_SCHEMA: &str = r#"{"type":"object","properties":{"bed":{"type":"string","description":"Name of the bed"},"plants":{"type":"integer","description":"Plants counted"},"temperature":{"type":"number","description":"Degrees Celsius"},"watered":{"type":"boolean"},"soil":{"type":"string","enum":["dry","damp","wet"]},"tags":{"type":"array","items":{"type":"string"}},"readings":{"type":"array","minItems":1,"maxItems":3,"items":{"type":"object","properties":{"sensor":{"type":"string"},"values":{"type":"array","items":{"type":"number"}},"samples":{"type":"array","items":{"type":"integer"}}},"required":["sensor","values"]}},"observer":{"type":"object","properties":{"name":{"type":"string"},"shift":{"type":"integer","default":1}},"required":["name"]},"note":{"type":"string","description":"Optional remark"}},"required":["bed","plants","temperature","watered","soil","readings","observer"]}"#;
const PROBE_SCHEMA_NAME: &str = "greenhouse_summary";
const PROBE_SCHEMA_JSON: &str = r#"{"type":"object","additionalProperties":false,"required":["bed","plants","dry"],"properties":{"bed":{"type":"string"},"plants":{"type":"integer"},"dry":{"type":"boolean"}}}"#;

fn object_of(text: &str) -> JsonObject {
    match json::parse(text) {
        Ok(Value::Object(ref object)) => object.clone(),
        _ => JsonObject::default(),
    }
}

/// `PROBE_TOOL`.
pub fn probe_tool() -> ToolDefinition {
    ToolDefinition {
        name: PROBE_TOOL_NAME.to_owned(),
        description: PROBE_TOOL_DESCRIPTION.to_owned(),
        input_schema: object_of(PROBE_TOOL_SCHEMA),
    }
}

/// `PROBE_SCHEMA`.
pub fn probe_schema() -> ResponseSchema {
    ResponseSchema {
        name: PROBE_SCHEMA_NAME.to_owned(),
        schema: object_of(PROBE_SCHEMA_JSON),
    }
}

/// `z.fromJSONSchema(PROBE_TOOL.input_schema)`.
static TOOL_ARGUMENTS: LazyLock<Schema> = LazyLock::new(|| {
    let reading = zod::object([
        ("sensor", zod::string()),
        ("values", zod::array(zod::number())),
        ("samples", zod::array(zod::number().int()).optional()),
    ]);
    zod::object([
        ("bed", zod::string()),
        ("plants", zod::number().int()),
        ("temperature", zod::number()),
        ("watered", zod::boolean()),
        ("soil", zod::enumeration(["dry", "damp", "wet"])),
        ("tags", zod::array(zod::string()).optional()),
        ("readings", zod::array(reading).min(1).max(3)),
        (
            "observer",
            zod::object([
                ("name", zod::string()),
                ("shift", zod::number().int().default_value(1.0).optional()),
            ]),
        ),
        ("note", zod::string().optional()),
    ])
});

/// `z.fromJSONSchema(PROBE_SCHEMA.schema)`.
static SUMMARY: LazyLock<Schema> = LazyLock::new(|| {
    zod::strict_object([
        ("bed", zod::string()),
        ("plants", zod::number().int()),
        ("dry", zod::boolean()),
    ])
});

pub struct ProbeTarget {
    pub seat: String,
    pub model: String,
    pub provider: ProbeProvider,
    /// False for a class that never sends a schema: the field is then not measured.
    pub sends_schema: bool,
    /// Asked before every call; false stops the probe with no verdict.
    pub may_call: Box<dyn Fn(f64) -> Result<bool, AppError>>,
    /// Per call. A bare provider has no first-response budget of its own.
    pub timeout_ms: f64,
    pub signal: Option<AbortSignal>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProbeResult {
    Verdict(ProbeVerdict),
    Stopped { response_format: Option<bool> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProbeOutcome {
    pub calls: f64,
    pub result: ProbeResult,
}

/// What ends the probe early.
#[derive(Clone)]
enum Halt {
    Stopped,
    Failed(&'static str),
    Thrown(AppError),
}

impl From<AppError> for Halt {
    fn from(error: AppError) -> Self {
        Halt::Thrown(error)
    }
}

/// A reply without the reasoning a provider or model put in front of it.
fn answer_of(response: &ProviderResponse) -> Result<String, AppError> {
    let threw = |e: sb_js::JsError| AppError::new(e.message);
    let mut reasoning = Regex::new(r"<(reasoning|think)>[\s\S]*?<\/\1>", "gu").map_err(threw)?;
    let text = response.text.to_string_lossy();
    let bare = reasoning.replace(&text, "").map_err(threw)?;
    Ok(trim(&bare).to_owned())
}

re::fixed!(FENCE, r"```[\w#+-]*\s*\n([\s\S]*?)```", "u");

fn fenced(text: &str) -> Result<String, AppError> {
    let mut expression: RegExp = FENCE.clone();
    let units = re::units(text);
    let found = expression
        .try_exec(&units)
        .map_err(|e| AppError::new(e.message))?;
    let inner = found
        .as_ref()
        .and_then(|captures| captures.group(&units, 1))
        .map(String::from_utf16_lossy);
    Ok(inner.map_or_else(|| text.to_owned(), |inner| trim(&inner).to_owned()))
}

fn valid_summary(text: &str) -> bool {
    json::parse(text).is_ok_and(|value| SUMMARY.safe_parse(value).is_ok())
}

fn named(source: Source<'_>, node: Node<'_>, name: &str) -> bool {
    node.child_by_field_name("name")
        .is_some_and(|n| source.units(n) == re::units(name).as_slice())
}

/// `node.descendantsOfType(kind)`, the node itself included.
fn descendants_of_type<'t>(node: Node<'t>, kind: &str) -> Vec<Node<'t>> {
    let mut found = Vec::new();
    let mut cursor = node.walk();
    loop {
        let here = cursor.node();
        if here.kind() == kind {
            found.push(here);
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.node() == node {
                return found;
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

/// Syntax and names, not logic: nothing is compiled or run.
async fn is_tally_class(code: String) -> Result<bool, AppError> {
    with_csharp_tree(&JsString::from(code.as_str()), |source, root| {
        Ok(!root.has_error()
            && descendants_of_type(root, "class_declaration")
                .into_iter()
                .any(|class| {
                    named(source, class, "LanternTally")
                        && descendants_of_type(class, "method_declaration")
                            .into_iter()
                            .any(|method| named(source, method, "CountLit"))
                }))
    })
    .await
}

re::fixed!(
    NOT_THE_MODEL,
    r"quota|balance|billing|credit|rate.?limit",
    "iu"
);

/// Whether a failed call says something about the model.
fn is_about_the_model(error: &AppError) -> Result<bool, AppError> {
    let threw = |e: sb_js::JsError| AppError::new(e.message);
    let message = error.message.as_str();
    if model_unsupported(message).map_err(threw)? {
        return Ok(true);
    }
    if re::test(&NOT_THE_MODEL, message).map_err(threw)? {
        return Ok(false);
    }
    let status = http_status_of(status_of(error), message).map_err(threw)?;
    Ok([400.0, 404.0, 422.0].contains(&status.unwrap_or(0.0)))
}

struct Probe {
    target: ProbeTarget,
    calls: Cell<f64>,
    cap: Cell<f64>,
    check: Cell<ProbeCheck>,
    response_format: Cell<Option<bool>>,
}

fn say(content: &str) -> ConversationMessage {
    ConversationMessage::User(UserMessage {
        content: UserContent::Text(JsString::from(content)),
    })
}

impl Probe {
    async fn ask(
        self: Rc<Self>,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        response_schema: Option<ResponseSchema>,
    ) -> Result<ProviderResponse, Halt> {
        loop {
            if self.calls.get() >= MAX_PROBE_CALLS || !(self.target.may_call)(self.cap.get())? {
                return Err(Halt::Stopped);
            }
            self.calls.set(self.calls.get() + 1.0);
            let timeout = AbortSignal::timeout(self.target.timeout_ms)
                .map_err(|e| AppError::new(e.message))?;
            let signal = match &self.target.signal {
                Some(signal) => AbortSignal::any(&[timeout, signal.clone()]),
                None => timeout,
            };
            let response = billed_chat(
                self.target.provider.provider.clone(),
                ProviderCallBilling::Ownerless(OwnerlessBilling {
                    purpose: "model-probe".to_owned(),
                    ownerless: BudgetSource::Daemon,
                    campaign_id: None,
                    served: Some(AskedModel {
                        provider: self.target.seat.clone(),
                        model: Some(self.target.model.clone()),
                    }),
                }),
                JsString::from(
                    "You are answering a short capability check. Follow the instruction exactly.",
                ),
                messages.clone(),
                tools.clone(),
                Some(ProviderCallOptions {
                    max_tokens: Some(self.cap.get()),
                    signal: Some(signal),
                    response_schema: response_schema.clone(),
                    ..ProviderCallOptions::default()
                }),
            )
            .await?;
            if response.stop_reason != StopReason::MaxTokens {
                return Ok(response);
            }
            // It was paid for: one retry at the higher cap, then it is the model's answer.
            if self.cap.get() == PROBE_RETRY_MAX_TOKENS {
                return Err(Halt::Failed(
                    "still stops at max_tokens after the higher-cap retry",
                ));
            }
            self.cap.set(PROBE_RETRY_MAX_TOKENS);
        }
    }

    async fn checks(self: Rc<Self>) -> Result<(), Halt> {
        let ask = |messages, tools, schema| start(self.clone().ask(messages, tools, schema));
        let ready = ask(
            vec![say("Reply with the single word: ready")],
            Vec::new(),
            None,
        )
        .await?;
        if answer_of(&ready)?.is_empty() {
            return Err(Halt::Failed("the reply was empty"));
        }

        self.check.set(ProbeCheck::Tool);
        let request = say(
            "Call record_greenhouse_reading once: bed north, 12 plants, 21.5 degrees, watered, damp soil, tag herbs, one reading from sensor s1 with values 1.5 and 2 and sample 3, observed by Ada on shift 2.",
        );
        let called = ask(vec![request.clone()], vec![probe_tool()], None).await?;
        let Some(tool_call) = called.tool_calls.iter().find(|c| c.name == PROBE_TOOL_NAME) else {
            return Err(Halt::Failed("no tool call"));
        };
        if TOOL_ARGUMENTS
            .safe_parse(Value::Object(tool_call.input.clone()))
            .is_err()
        {
            return Err(Halt::Failed("the tool arguments do not match the schema"));
        }
        let results = called
            .tool_calls
            .iter()
            .map(|call| MessageContent::ToolResult {
                tool_use_id: call.id.clone(),
                content: JsString::from("recorded"),
                is_error: None,
            })
            .collect();
        let history = vec![
            request,
            ConversationMessage::Assistant(AssistantMessage {
                content: called.text.clone(),
                tool_calls: Some(called.tool_calls.clone()),
                stop_reason: None,
            }),
            ConversationMessage::User(UserMessage {
                content: UserContent::Blocks(results),
            }),
        ];
        let closing = ask(history, vec![probe_tool()], None).await?;
        if answer_of(&closing)?.is_empty() {
            return Err(Halt::Failed("no answer after the tool result"));
        }

        self.check.set(ProbeCheck::Structured);
        let shape = json::stringify(&Value::Object(probe_schema().schema))
            .map_err(|e| AppError::new(e.message))?;
        let question = vec![say(&format!(
            "Bed north holds 12 plants and its soil is not dry. Answer with one JSON object, and nothing else, that matches this schema: {shape}"
        ))];
        let cell = self.target.provider.cell.clone();
        let cell = cell.as_ref().map(|c| c.capability_cell());
        if self.target.sends_schema
            && let Some(cell) = cell
        {
            force_response_format(cell)?;
        }
        let mut refused = false;
        let first = ask(question.clone(), Vec::new(), Some(probe_schema())).await;
        let reply = match first {
            Ok(reply) => {
                // The OpenAI-compatible classes drop a refused field and send again themselves.
                if cell.is_some_and(was_response_format_refused) {
                    refused = true;
                    self.calls.set(self.calls.get() + 1.0);
                }
                reply
            }
            Err(Halt::Thrown(error)) => {
                if !names_response_format(status_of(&error), &error.message)? {
                    return Err(Halt::Thrown(error));
                }
                if let Some(cell) = cell {
                    note_response_format_refused(cell);
                }
                refused = true;
                ask(question, Vec::new(), None).await?
            }
            Err(halt) => return Err(halt),
        };
        // The field sent and honoured must give bare JSON; without it a fence is normal.
        let field_sent = self.target.sends_schema && !refused;
        let answer = answer_of(&reply)?;
        let valid = valid_summary(&if field_sent { answer } else { fenced(&answer)? });
        self.response_format.set(if refused {
            Some(false)
        } else {
            self.target.sends_schema.then_some(valid)
        });
        if !valid {
            return Err(Halt::Failed("the reply does not match the schema"));
        }

        self.check.set(ProbeCheck::Csharp);
        let code = ask(
            vec![say(
                "Write a C# static class named LanternTally with one static method named CountLit that takes an int[] and returns how many elements are greater than zero. Reply with the code only.",
            )],
            Vec::new(),
            None,
        )
        .await?;
        if !start(is_tally_class(fenced(&answer_of(&code)?)?)).await? {
            return Err(Halt::Failed(
                "the C# does not parse with that class and method",
            ));
        }
        Ok(())
    }
}

pub async fn probe_model(target: ProbeTarget) -> Result<ProbeOutcome, AppError> {
    let probe = Rc::new(Probe {
        target,
        calls: Cell::new(0.0),
        cap: Cell::new(PROBE_MAX_TOKENS),
        check: Cell::new(ProbeCheck::Answers),
        response_format: Cell::new(None),
    });
    // The checks run in place, so that they add no turn of their own.
    let done = probe.clone().checks().await;
    let response_format = probe.response_format.get();
    let failed_check = probe.check.get();
    let result = match done {
        Ok(()) => ProbeResult::Verdict(ProbeVerdict::Passed { response_format }),
        Err(Halt::Stopped) => ProbeResult::Stopped { response_format },
        Err(Halt::Failed(reason)) => ProbeResult::Verdict(ProbeVerdict::Rejected {
            failed_check,
            reason: JsString::from(reason),
            response_format,
        }),
        Err(Halt::Thrown(error)) => {
            let clean =
                sanitize_secrets(error.message.as_str()).map_err(|e| AppError::new(e.message))?;
            let units = clean.units();
            let kept = units.get(..units.len().min(200)).unwrap_or_default();
            let reason = JsString::from_units(kept.to_vec());
            ProbeResult::Verdict(if is_about_the_model(&error)? {
                ProbeVerdict::Rejected {
                    failed_check,
                    reason,
                    response_format,
                }
            } else {
                ProbeVerdict::Unmeasured {
                    reason,
                    response_format,
                }
            })
        }
    };
    Ok(ProbeOutcome {
        calls: probe.calls.get(),
        result,
    })
}
