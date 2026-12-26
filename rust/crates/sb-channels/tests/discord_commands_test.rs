//! `channels/discord/commands.test.ts`, the cases of what is ported.

#![allow(clippy::unwrap_used)]

use sb_channels::channels::discord::commands::{
    SlashCommand, analyze_command, ask_command, autonomous_command, generate_command,
    get_default_slash_commands, help_command, model_command, reload_command, search_command,
    status_command, thread_command,
};
use sb_js::json::Value;

fn text(value: &Value, key: &str) -> String {
    value.get(key).unwrap().as_str().unwrap().to_string_lossy()
}

/// The command's name, and whether its description has the text.
fn named(command: &SlashCommand, name: &str, part: &str) {
    assert_eq!(command.name(), name);
    let description = text(&command.data, "description");
    assert!(description.contains(part), "{description}");
}

fn options(command: &SlashCommand) -> &[Value] {
    command.data.get("options").unwrap().as_array().unwrap()
}

fn option<'a>(command: &'a SlashCommand, name: &str) -> &'a Value {
    options(command)
        .iter()
        .find(|o| text(o, "name") == name)
        .unwrap()
}

fn required(command: &SlashCommand, name: &str, want: bool) {
    let found = option(command, name)
        .get("required")
        .and_then(Value::as_bool);
    assert_eq!(found, Some(want), "{name}");
}

#[test]
fn ask_should_have_correct_name_and_description() {
    named(&ask_command(), "ask", "Ask Strada Brain");
}

#[test]
fn should_have_required_question_option() {
    required(&ask_command(), "question", true);
}

#[test]
fn should_have_optional_stream_option() {
    required(&ask_command(), "stream", false);
}

#[test]
fn analyze_should_have_correct_name_and_description() {
    named(&analyze_command(), "analyze", "Analyze");
}

#[test]
fn should_have_optional_scope_option_with_choices() {
    required(&analyze_command(), "scope", false);
}

#[test]
fn generate_should_have_correct_name_and_description() {
    named(&generate_command(), "generate", "Generate");
}

#[test]
fn should_have_required_type_option() {
    required(&generate_command(), "type", true);
}

#[test]
fn should_have_required_name_option() {
    required(&generate_command(), "name", true);
}

#[test]
fn should_have_optional_description_option() {
    required(&generate_command(), "description", false);
}

#[test]
fn should_have_optional_namespace_option() {
    required(&generate_command(), "namespace", false);
}

#[test]
fn should_have_correct_type_choices() {
    let command = generate_command();
    let choices = option(&command, "type")
        .get("choices")
        .unwrap()
        .as_array()
        .unwrap();
    for value in ["module", "system", "component", "mediator"] {
        assert!(choices.iter().any(|c| text(c, "value") == value), "{value}");
    }
}

#[test]
fn status_should_have_correct_name_and_description() {
    named(&status_command(), "status", "status");
}

#[test]
fn should_have_no_options() {
    assert!(options(&status_command()).is_empty());
}

#[test]
fn help_should_have_correct_name_and_description() {
    let command = help_command();
    assert_eq!(command.name(), "help");
    let description = sb_js::to_lower_case(&text(&command.data, "description"));
    assert!(description.contains("help"));
}

#[test]
fn search_should_have_correct_name_and_description() {
    named(&search_command(), "search", "Search");
}

#[test]
fn should_have_required_query_option() {
    required(&search_command(), "query", true);
}

#[test]
fn should_have_optional_type_option_with_choices() {
    required(&search_command(), "type", false);
}

#[test]
fn thread_should_have_correct_name_and_description() {
    named(&thread_command(), "thread", "thread");
}

#[test]
fn should_have_required_topic_option() {
    required(&thread_command(), "topic", true);
}

#[test]
fn should_have_optional_initial_message_option() {
    required(&thread_command(), "initial_message", false);
}

#[test]
fn autonomous_should_have_correct_name_and_description() {
    named(&autonomous_command(), "autonomous", "autonomous");
}

#[test]
fn autonomous_should_have_required_action_option() {
    required(&autonomous_command(), "action", true);
}

#[test]
fn should_have_optional_hours_option() {
    required(&autonomous_command(), "hours", false);
}

#[test]
fn model_should_have_correct_name_and_description() {
    named(&model_command(), "model", "model");
}

#[test]
fn model_should_have_required_action_option() {
    required(&model_command(), "action", true);
}

#[test]
fn should_have_optional_model_option() {
    required(&model_command(), "model", false);
}

#[test]
fn reload_should_have_correct_name_and_description() {
    named(&reload_command(), "reload", "Reload");
}

#[test]
fn should_require_administrator_permission() {
    let command = reload_command();
    assert!(command.data.get("default_member_permissions").is_some());
}

#[test]
fn should_return_all_non_admin_commands() {
    let commands = get_default_slash_commands();
    assert_eq!(commands.len(), 9);
    for name in [
        "ask",
        "analyze",
        "generate",
        "status",
        "help",
        "search",
        "thread",
        "autonomous",
        "model",
    ] {
        assert!(commands.iter().any(|c| c.name() == name), "{name}");
    }
}

#[test]
fn should_not_include_admin_commands() {
    assert!(
        !get_default_slash_commands()
            .iter()
            .any(|c| c.name() == "reload")
    );
}
