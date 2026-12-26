//! `channels/discord/commands.ts`: the slash commands, as the JSON their builders make.
//!
//! The channel answers every command itself; the definitions are what is registered.

use sb_js::json::Value;

/// A slash command: its definition as `data.toJSON()` gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct SlashCommand {
    pub data: Value,
}

impl SlashCommand {
    /// `data.name`.
    pub fn name(&self) -> String {
        let name = self.data.get("name").and_then(Value::as_str);
        name.map(sb_js::JsString::to_string_lossy)
            .unwrap_or_default()
    }
}

fn command(json: &str) -> SlashCommand {
    match sb_js::json::parse(json) {
        Ok(data) => SlashCommand { data },
        // The texts are literals of this module.
        Err(error) => panic!("bad command definition: {error}"),
    }
}

/// `/ask`: ask Strada Brain a question.
pub fn ask_command() -> SlashCommand {
    command(
        r#"{"options":[{"type":3,"name":"question","description":"What would you like to ask?","required":true,"max_length":2000},{"name":"stream","description":"Stream the response (shows typing effect)","required":false,"type":5}],"name":"ask","description":"Ask Strada Brain a question about your Unity project","type":1}"#,
    )
}

/// `/analyze`: analyze the project structure.
pub fn analyze_command() -> SlashCommand {
    command(
        r#"{"options":[{"type":3,"choices":[{"name":"Full Project","value":"full"},{"name":"Modules Only","value":"modules"},{"name":"Systems Only","value":"systems"},{"name":"Components Only","value":"components"},{"name":"Dependencies","value":"dependencies"}],"name":"scope","description":"What to analyze","required":false}],"name":"analyze","description":"Analyze your Unity/Strada.Core project structure","type":1}"#,
    )
}

/// `/generate`: generate Strada code.
pub fn generate_command() -> SlashCommand {
    command(
        r#"{"options":[{"type":3,"choices":[{"name":"Module","value":"module"},{"name":"System","value":"system"},{"name":"Component","value":"component"},{"name":"Mediator","value":"mediator"}],"name":"type","description":"What to generate","required":true},{"type":3,"name":"name","description":"Name for the generated item","required":true,"max_length":100},{"type":3,"name":"description","description":"Description or additional details","required":false,"max_length":500},{"type":3,"name":"namespace","description":"C# namespace (optional)","required":false,"max_length":200}],"name":"generate","description":"Generate a module, system, component, or mediator","type":1}"#,
    )
}

/// `/status`: the system status.
pub fn status_command() -> SlashCommand {
    command(
        r#"{"options":[],"name":"status","description":"Show Strada Brain system status and health","type":1}"#,
    )
}

/// `/help`.
pub fn help_command() -> SlashCommand {
    command(
        r#"{"options":[],"name":"help","description":"Show help information about Strada Brain","type":1}"#,
    )
}

/// `/search`: search code or documentation.
pub fn search_command() -> SlashCommand {
    command(
        r#"{"options":[{"type":3,"name":"query","description":"What to search for","required":true,"max_length":500},{"type":3,"choices":[{"name":"Code","value":"code"},{"name":"Documentation","value":"docs"},{"name":"Files","value":"files"},{"name":"All","value":"all"}],"name":"type","description":"Search type","required":false}],"name":"search","description":"Search your project code or documentation","type":1}"#,
    )
}

/// `/thread`: create a discussion thread.
pub fn thread_command() -> SlashCommand {
    command(
        r#"{"options":[{"type":3,"name":"topic","description":"Topic for the thread","required":true,"max_length":100},{"type":3,"name":"initial_message","description":"Initial message to start the discussion","required":false,"max_length":500}],"name":"thread","description":"Create a thread for detailed discussion","type":1}"#,
    )
}

/// `/autonomous`: toggle autonomous mode.
pub fn autonomous_command() -> SlashCommand {
    command(
        r#"{"options":[{"type":3,"choices":[{"name":"On","value":"on"},{"name":"Off","value":"off"},{"name":"Status","value":"status"}],"name":"action","description":"Turn autonomous mode on, off, or check status","required":true},{"max_value":168,"min_value":1,"type":4,"name":"hours","description":"Duration in hours (1-168)","required":false}],"name":"autonomous","description":"Toggle autonomous mode - execute tasks without approval","type":1}"#,
    )
}

/// `/model`: switch the AI model provider.
pub fn model_command() -> SlashCommand {
    command(
        r#"{"options":[{"type":3,"name":"action","description":"List available models, reset to default, or specify a provider name","required":true},{"type":3,"name":"model","description":"Specific model name","required":false}],"name":"model","description":"Switch AI model provider","type":1}"#,
    )
}

/// `/reload`: reload the configuration (administrators only).
pub fn reload_command() -> SlashCommand {
    command(
        r#"{"options":[],"name":"reload","description":"Reload Strada Brain configuration (Admin only)","default_member_permissions":"8","type":1}"#,
    )
}

/// `getDefaultSlashCommands`.
pub fn get_default_slash_commands() -> Vec<SlashCommand> {
    vec![
        ask_command(),
        analyze_command(),
        generate_command(),
        status_command(),
        help_command(),
        search_command(),
        thread_command(),
        autonomous_command(),
        model_command(),
    ]
}
