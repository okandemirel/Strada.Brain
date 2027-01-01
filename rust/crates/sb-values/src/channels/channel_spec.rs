//! `channels/channel-spec.ts`: "web", or several channels at once: "web,telegram".

use sb_js::{is_js_space, to_lower_case, trim};

use crate::common::constants::SupportedChannelType;

/// Channel types that no longer exist. A saved setup that still names one is told so.
const REMOVED_CHANNELS: [&str; 1] = ["teams"];

pub fn names_removed_channel(spec: &str) -> bool {
    spec.split(|c| c == ',' || c == '+' || is_js_space(c))
        .any(|part| REMOVED_CHANNELS.contains(&to_lower_case(trim(part)).as_str()))
}

/// The member channel types of a spec, in order, deduplicated. Empty when the spec is empty or
/// names a type that does not exist.
pub fn parse_channel_spec(spec: Option<&str>) -> Vec<SupportedChannelType> {
    let mut seen = Vec::new();
    let Some(spec) = spec else { return seen };
    for raw in spec.split(|c| c == ',' || c == '+' || is_js_space(c)) {
        let part = trim(raw).to_lowercase();
        if part.is_empty() {
            continue;
        }
        let Some(channel) = SupportedChannelType::parse(&part) else {
            return Vec::new();
        };
        if !seen.contains(&channel) {
            seen.push(channel);
        }
    }
    seen
}

pub fn is_valid_channel_spec(spec: Option<&str>) -> bool {
    !parse_channel_spec(spec).is_empty()
}

/// Canonical form: members joined with commas.
pub fn format_channel_spec(members: &[SupportedChannelType]) -> String {
    let names: Vec<&str> = members.iter().map(|m| m.as_str()).collect();
    names.join(",")
}

/// `CHANNEL_LABELS`.
pub fn channel_label(channel: SupportedChannelType) -> &'static str {
    use SupportedChannelType as C;
    match channel {
        C::Web => "Web dashboard",
        C::Cli => "Interactive CLI",
        C::Telegram => "Telegram bot",
        C::Discord => "Discord bot",
        C::Slack => "Slack",
    }
}

/// Human label: "Web dashboard + Telegram bot". Unknown specs are echoed verbatim.
pub fn describe_channel_spec(spec: &str) -> String {
    let members = parse_channel_spec(Some(spec));
    if members.is_empty() {
        return spec.to_owned();
    }
    let labels: Vec<&str> = members.into_iter().map(channel_label).collect();
    labels.join(" + ")
}
