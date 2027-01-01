//! A channel read from a stored row is any text, and comes back as it was stored.

use sb_contracts::agents::multi::agent_types::resolve_agent_key;
use sb_contracts::channels::channel_messages_interface::ChannelType;
use sb_contracts::tasks::types::SYSTEM_RUN_CHANNELS;

#[test]
fn keeps_the_channel_of_a_run_no_chat_delivered() {
    for text in SYSTEM_RUN_CHANNELS
        .into_iter()
        .chain(["", "Web", "pager", "teams"])
    {
        let channel = ChannelType::from(text);
        assert_eq!(channel.as_str(), text);
        assert_eq!(resolve_agent_key(&channel, "c1"), format!("{text}:c1"));
    }
}

#[test]
fn a_known_channel_is_never_other() {
    for text in ["telegram", "cli", "web", "discord", "slack"] {
        let channel = ChannelType::from(text);
        assert!(!matches!(channel, ChannelType::Other(_)), "{text}");
        assert_eq!(channel.to_string(), text);
    }
}
