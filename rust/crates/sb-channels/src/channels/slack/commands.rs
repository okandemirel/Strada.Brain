//! `channels/slack/commands.ts`: the `/strada-*` slash commands.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::channels::channel_messages_interface::{
    ChannelType, IncomingMessage, limit_incoming_text,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::{RegExp, split};
use sb_log::{Level, Meta, get_logger_safe};
use sb_rt::{Task, date_now, start};
use sb_security::security::access_policy::{EmptyAllowlistMode, is_allowed_by_single_id_policy};

use super::blocks::{create_help_blocks, create_processing_block, object};
use super::bolt::{BoltApp, CommandArgs, Listener, SlackError, WebApi, member};
use super::formatters::escape_slack_text;

/// `SlashCommandAuthConfig`.
#[derive(Clone, Debug, Default)]
pub struct SlashCommandAuthConfig {
    pub allowed_workspaces: Option<Vec<String>>,
    pub allowed_user_ids: Option<Vec<String>>,
}

pub type RouteMessage = Rc<dyn Fn(IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>>;

#[derive(Clone, Copy)]
enum Command {
    Help,
    Ask,
    Analyze,
    Generate,
    Autonomous,
    Model,
}

impl Command {
    /// `handler.name`: the inline arrows have none.
    fn handler_name(self) -> &'static str {
        match self {
            Self::Help => "handleHelpCommand",
            Self::Ask => "handleAskCommand",
            Self::Analyze => "handleAnalyzeCommand",
            Self::Generate => "handleGenerateCommand",
            Self::Autonomous | Self::Model => "",
        }
    }
}

/// `registerSlashCommands`.
pub fn register_slash_commands(
    app: &dyn BoltApp,
    auth: &SlashCommandAuthConfig,
    route: Option<RouteMessage>,
) {
    for (name, command) in [
        ("/strada-help", Command::Help),
        ("/strada-ask", Command::Ask),
        ("/strada-analyze", Command::Analyze),
        ("/strada-generate", Command::Generate),
        ("/strada-autonomous", Command::Autonomous),
        ("/strada-model", Command::Model),
    ] {
        let (auth, route) = (auth.clone(), route.clone());
        let listener: Listener<CommandArgs> = Rc::new(move |args| {
            let (auth, route) = (auth.clone(), route.clone());
            Box::pin(async move {
                start(handle_command(args, command, auth, route)).await;
                Ok(())
            })
        });
        app.command(name, listener);
    }
    log(Level::Info, "Slash commands registered", Meta::new());
}

fn log(level: Level, message: &str, meta: Meta) {
    // A log call never fails its caller.
    let empty = meta.iter().next().is_none();
    let meta = (!empty).then_some(meta);
    let _ = get_logger_safe().log(level, message, meta);
}

/// The members of `entries` that are not `undefined`.
pub(super) fn meta_of<const N: usize>(entries: [(&str, Value); N]) -> Meta {
    entries
        .into_iter()
        .filter(|(_, value)| *value != Value::Undefined)
        .collect()
}

fn ephemeral(text: impl Into<Value>) -> Value {
    object([("text", text.into()), ("response_type", "ephemeral".into())])
}

fn respond_blocks(blocks: Vec<Value>, kind: &str) -> Value {
    object([
        ("blocks", Value::Array(blocks)),
        ("response_type", kind.into()),
    ])
}

/// `handleCommand`: the allowlists, then the handler.
async fn handle_command(
    args: CommandArgs,
    command: Command,
    auth: SlashCommandAuthConfig,
    route: Option<RouteMessage>,
) {
    let team_id = member(&args.body, "team_id").clone();
    let user_id = member(&args.body, "user_id").clone();
    let name = Value::from(command.handler_name());

    let done: Result<(), SlackError> = async {
        let as_text = |value: &Value| {
            value
                .as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        if !is_valid_workspace(
            &as_text(&team_id),
            auth.allowed_workspaces.as_deref().unwrap_or_default(),
        ) {
            log(
                Level::Warn,
                "Slash command from unauthorized workspace",
                meta_of([
                    ("teamId", team_id.clone()),
                    ("userId", user_id.clone()),
                    ("command", name.clone()),
                ]),
            );
            return (args.ack)(ephemeral(
                "This workspace is not authorized to use Strada Brain.",
            ))
            .await;
        }
        if !is_valid_user(
            &as_text(&user_id),
            auth.allowed_user_ids.as_deref().unwrap_or_default(),
        ) {
            log(
                Level::Warn,
                "Slash command from unauthorized user",
                meta_of([
                    ("userId", user_id.clone()),
                    ("teamId", team_id.clone()),
                    ("command", name.clone()),
                ]),
            );
            return (args.ack)(ephemeral("You are not authorized to use Strada Brain.")).await;
        }
        start(handle(args.clone(), command, route)).await?;
        Ok(())
    }
    .await;

    if let Err(error) = done {
        log(
            Level::Error,
            "Slash command error",
            meta_of([
                ("error", error.message.into()),
                ("command", name),
                ("userId", user_id),
            ]),
        );
        // A `respond` that fails is ignored.
        let _ = (args.respond)(ephemeral(
            "❌ An error occurred while processing your command. Please try again.",
        ))
        .await;
    }
}

/// `ctx.text.trim()`.
fn trimmed(args: &CommandArgs) -> Result<JsString, SlackError> {
    match member(&args.body, "text") {
        Value::String(text) => Ok(JsString::from_units(
            sb_js::trim_units(text.units()).to_vec(),
        )),
        other => {
            let message = match other {
                Value::Undefined => "Cannot read properties of undefined (reading 'trim')",
                Value::Null => "Cannot read properties of null (reading 'trim')",
                _ => "ctx.text.trim is not a function",
            };
            Err(SlackError::new(message))
        }
    }
}

fn joined(parts: &[&str], middle: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        out.push_str(part);
        if let Some(value) = middle.get(i) {
            out.push(value);
        }
    }
    out
}

async fn handle(
    args: CommandArgs,
    command: Command,
    route: Option<RouteMessage>,
) -> Result<(), SlackError> {
    match command {
        Command::Help => help(&args).await,
        Command::Ask => ask(&args).await,
        Command::Analyze => analyze(&args).await,
        Command::Generate => generate(&args).await,
        Command::Autonomous => routed(&args, route, "autonomous", "status").await,
        Command::Model => routed(&args, route, "model", "list").await,
    }
}

const HELP_TEXT: &str = r"
*🧠 Strada Brain - Available Commands*

*/strada-help* - Show this help message
*/strada-ask <question>* - Ask the AI a question
*/strada-analyze <file|project>* - Analyze code or project structure
*/strada-generate <type> <name>* - Generate Strada.Core code
*/strada-autonomous <action>* - Toggle autonomous mode
*/strada-model <action>* - Switch AI model provider

*Generation Types:*
• `component <Name>` - Create a Component class
• `mediator <Name>` - Create a Mediator class
• `system <Name>` - Create a System class
• `module <Name>` - Create a Module structure

*Autonomous Mode:*
• `/strada-autonomous on [hours]` - Enable autonomous mode
• `/strada-autonomous off` - Disable autonomous mode
• `/strada-autonomous status` - Check current status

*Model Selection:*
• `/strada-model list` - List available model providers
• `/strada-model <provider>` - Switch to a specific provider
• `/strada-model reset` - Reset to default model

*Examples:*
`/strada-ask How do I create a new enemy system?`
`/strada-analyze Assets/Scripts/PlayerController.cs`
`/strada-generate component PlayerHealth`
`/strada-autonomous on 24`
`/strada-model openai`
";

async fn help(args: &CommandArgs) -> Result<(), SlackError> {
    (args.ack)(Value::Undefined).await?;
    (args.respond)(object([
        ("blocks", Value::Array(create_help_blocks("Strada Brain"))),
        ("text", HELP_TEXT.into()),
        ("response_type", "ephemeral".into()),
    ]))
    .await
}

async fn ask(args: &CommandArgs) -> Result<(), SlackError> {
    let question = trimmed(args)?;
    if question.is_empty() {
        return (args.ack)(ephemeral(
            "Please provide a question. Example: `/strada-ask How do I create a new component?`",
        ))
        .await;
    }
    (args.ack)(Value::Undefined).await?;
    let shown = escape_slack_text(&question.substring(0, Some(100)));
    let operation = joined(&["Processing your question: \"", "\"..."], &[&shown]);
    (args.respond)(respond_blocks(
        create_processing_block(&operation),
        "in_channel",
    ))
    .await
}

async fn analyze(args: &CommandArgs) -> Result<(), SlackError> {
    let target = trimmed(args)?;
    if target.is_empty() {
        return (args.ack)(ephemeral(
            "Please specify what to analyze. Examples:\n• `/strada-analyze project` - Analyze entire project\n• `/strada-analyze Assets/Scripts/Player.cs` - Analyze specific file",
        ))
        .await;
    }
    (args.ack)(Value::Undefined).await?;
    let is_project = target
        .to_utf8()
        .is_some_and(|t| sb_js::to_lower_case(&t) == "project");
    let action = if is_project {
        JsString::from("Analyzing project structure...")
    } else {
        joined(&["Analyzing `", "`..."], &[&escape_slack_text(&target)])
    };
    (args.respond)(respond_blocks(
        create_processing_block(&action),
        "in_channel",
    ))
    .await
}

const USAGE: &str = "Usage: `/strada-generate <type> <name>`

Available types:
• `component <Name>` - Create a Component
• `mediator <Name>` - Create a Mediator  
• `system <Name>` - Create a System
• `module <Name>` - Create a Module

Example: `/strada-generate component PlayerHealth`";

const VALID_TYPES: [&str; 4] = ["component", "mediator", "system", "module"];

async fn generate(args: &CommandArgs) -> Result<(), SlackError> {
    let text = trimmed(args)?;
    #[allow(clippy::unwrap_used)]
    let spaces = RegExp::from_str(r"\s+", "").unwrap();
    let words: Vec<JsString> = split(text.units(), &spaces, None)
        .into_iter()
        .map(|word| JsString::from_units(word.unwrap_or_default()))
        .collect();
    let [kind, name_parts @ ..] = words.as_slice() else {
        return (args.ack)(ephemeral(USAGE)).await;
    };
    if name_parts.is_empty() {
        return (args.ack)(ephemeral(USAGE)).await;
    }
    let mut name = JsString::new();
    for (i, part) in name_parts.iter().enumerate() {
        if i > 0 {
            name.push_str(" ");
        }
        name.push(part);
    }
    if kind.is_empty() {
        return (args.ack)(ephemeral("Type is required")).await;
    }
    let lower = kind.to_utf8().map(|k| sb_js::to_lower_case(&k));
    if !lower.is_some_and(|k| VALID_TYPES.contains(&k.as_str())) {
        let message = joined(
            &[
                "Invalid type \"",
                &format!("\". Valid types: {}", VALID_TYPES.join(", ")),
            ],
            &[&escape_slack_text(kind)],
        );
        return (args.ack)(ephemeral(message)).await;
    }
    (args.ack)(Value::Undefined).await?;
    let operation = joined(
        &["Generating ", " `", "`..."],
        &[&escape_slack_text(kind), &escape_slack_text(&name)],
    );
    (args.respond)(respond_blocks(
        create_processing_block(&operation),
        "in_channel",
    ))
    .await
}

/// `handleAutonomousCommand` and `handleModelCommand`: the command as typed text to the message
/// handler.
async fn routed(
    args: &CommandArgs,
    route: Option<RouteMessage>,
    verb: &str,
    default: &str,
) -> Result<(), SlackError> {
    let typed = trimmed(args)?;
    (args.ack)(Value::Undefined).await?;

    let mut command_text = JsString::from(format!("/{verb}"));
    if !typed.is_empty() {
        command_text.push_str(" ");
        command_text.push(&typed);
    }

    if let Some(route) = route {
        let as_text = |key: &str| {
            member(&args.body, key)
                .as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        let msg = IncomingMessage {
            channel_type: ChannelType::Slack,
            chat_id: as_text("channel_id"),
            conversation_id: None,
            monitor_scope: None,
            user_id: as_text("user_id"),
            text: limit_incoming_text(&command_text),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: date_now(),
        };
        start(route(msg)).await.map_err(|e| SlackError {
            message: e.message,
            code: e.code,
            ..SlackError::default()
        })
    } else {
        let shown = if typed.is_empty() {
            JsString::from(default)
        } else {
            typed
        };
        let operation = joined(
            &[&format!("Processing {verb} command: \""), "\""],
            &[&escape_slack_text(&shown)],
        );
        (args.respond)(respond_blocks(
            create_processing_block(&operation),
            "ephemeral",
        ))
        .await
    }
}

/// `openGenerateModal`.
pub fn open_generate_modal(
    client: &dyn WebApi,
    trigger_id: &str,
    callback_id: &str,
) -> Task<Result<(), SlackError>> {
    let plain = |text: &str| object([("type", "plain_text".into()), ("text", text.into())]);
    let option =
        |label: &str, value: &str| object([("text", plain(label)), ("value", value.into())]);
    let input = |block: &str, element: Value, label: &str, optional: bool| {
        let mut block = object([
            ("type", "input".into()),
            ("block_id", block.into()),
            ("element", element),
            ("label", plain(label)),
        ]);
        if let (Value::Object(members), true) = (&mut block, optional) {
            members.insert("optional", true);
        }
        block
    };
    let text_input = |action: &str, placeholder: &str, extra: Option<(&str, Value)>| {
        let mut element = object([
            ("type", "plain_text_input".into()),
            ("action_id", action.into()),
            ("placeholder", plain(placeholder)),
        ]);
        if let (Value::Object(members), Some((key, value))) = (&mut element, extra) {
            members.insert(key, value);
        }
        element
    };
    let select = object([
        ("type", "static_select".into()),
        ("action_id", "type_select".into()),
        ("placeholder", plain("Select type...")),
        (
            "options",
            Value::Array(vec![
                option("Component", "component"),
                option("Mediator", "mediator"),
                option("System", "system"),
                option("Module", "module"),
            ]),
        ),
    ]);
    let view = object([
        ("type", "modal".into()),
        ("callback_id", callback_id.into()),
        ("title", plain("Generate Code")),
        ("submit", plain("Generate")),
        ("close", plain("Cancel")),
        (
            "blocks",
            Value::Array(vec![
                input("type_input", select, "Type", false),
                input(
                    "name_input",
                    text_input("name_text", "e.g., PlayerHealth", None),
                    "Name",
                    false,
                ),
                input(
                    "namespace_input",
                    text_input(
                        "namespace_text",
                        "e.g., MyGame.Player",
                        Some(("initial_value", "MyProject".into())),
                    ),
                    "Namespace (optional)",
                    true,
                ),
                input(
                    "description_input",
                    text_input(
                        "description_text",
                        "Brief description of what this should do...",
                        Some(("multiline", true.into())),
                    ),
                    "Description (optional)",
                    true,
                ),
            ]),
        ),
    ]);
    let sent = client.call(
        "views.open",
        object([("trigger_id", trigger_id.into()), ("view", view)]),
    );
    start(async move { sent.await.map(drop) })
}

/// `isValidWorkspace`: closed where no allowlist is configured.
pub fn is_valid_workspace(team_id: &str, allowed: &[String]) -> bool {
    allows(team_id, allowed)
}

/// `isValidUser`: closed where no allowlist is configured.
pub fn is_valid_user(user_id: &str, allowed: &[String]) -> bool {
    allows(user_id, allowed)
}

pub(super) fn allows(subject: &str, allowed: &[String]) -> bool {
    let allowed: HashSet<&str> = allowed.iter().map(String::as_str).collect();
    is_allowed_by_single_id_policy(&subject, &allowed, EmptyAllowlistMode::Closed)
}
