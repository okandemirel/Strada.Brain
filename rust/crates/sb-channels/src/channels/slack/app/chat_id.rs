//! A Slack conversation is a thread, not a channel: the chat id the rest of the system keys on is
//! `<channelId>:<threadTs>` inside a thread and the bare channel id for a top-level message.

use sb_js::jsre::RegExp;

/// `/^\d+\.\d+$/`.
fn is_slack_ts(text: &str) -> bool {
    test(r"^\d+\.\d+$", text)
}

fn test(source: &str, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    RegExp::from_str(source, "").is_ok_and(|mut re| re.test(&units))
}

/// `composeSlackChatId`.
pub fn compose_slack_chat_id(channel_id: &str, thread_ts: Option<&str>) -> String {
    match thread_ts {
        Some(ts) if !ts.is_empty() => format!("{channel_id}:{ts}"),
        _ => channel_id.to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSlackChatId {
    pub channel_id: String,
    pub thread_ts: Option<String>,
}

/// `parseSlackChatId`.
pub fn parse_slack_chat_id(chat_id: &str) -> ParsedSlackChatId {
    if let Some((channel_id, thread_ts)) = chat_id.rsplit_once(':')
        && !channel_id.is_empty()
        && is_slack_ts(thread_ts)
    {
        return ParsedSlackChatId {
            channel_id: channel_id.to_owned(),
            thread_ts: Some(thread_ts.to_owned()),
        };
    }
    ParsedSlackChatId {
        channel_id: chat_id.to_owned(),
        thread_ts: None,
    }
}

/// Slack channel ids (C…, D…, G…, W…), optionally thread-scoped.
pub(super) fn is_slack_chat_id(chat_id: &str) -> bool {
    test(r"^[CDGW][A-Z0-9]{2,}(?::\d+\.\d+)?$", chat_id)
}
