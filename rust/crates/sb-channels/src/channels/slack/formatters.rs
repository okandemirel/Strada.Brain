//! `channels/slack/formatters.ts`: what the adapter uses of it.

use sb_js::JsString;
use sb_js::jsre::{Match, RegExp, replace, replace_fn};
use sb_values::text_formatting::{TruncateBoundary, TruncateOptions, truncate_text};

const MAX_SLACK_MESSAGE_LENGTH: usize = 40000;
const TRUNCATION_MARKER: &str = "\n\n...(truncated)";

/// Slack's truncation boundaries: paragraph and newline gated at 80 %, a space wherever found.
const SLACK_TRUNCATE_BOUNDARIES: [TruncateBoundary<'static>; 3] = [
    TruncateBoundary {
        marker: "\n\n",
        min_ratio: Some(0.8),
    },
    TruncateBoundary {
        marker: "\n",
        min_ratio: Some(0.8),
    },
    TruncateBoundary {
        marker: " ",
        min_ratio: None,
    },
];

/// The three characters mrkdwn reads as its own: the one body of `escapeSlackText`,
/// `escapeMarkdown` of `blocks.ts` and `escapeText` of `commands.ts`.
pub fn escape_slack_text(text: &JsString) -> JsString {
    let mut out = Vec::with_capacity(text.len());
    for &unit in text.units() {
        let entity = match unit {
            0x26 => "&amp;",
            0x3c => "&lt;",
            0x3e => "&gt;",
            _ => {
                out.push(unit);
                continue;
            }
        };
        out.extend(entity.encode_utf16());
    }
    JsString::from_units(out)
}

/// A literal of this file; it compiles.
#[allow(clippy::unwrap_used)]
fn regexp(source: &str, flags: &str) -> RegExp {
    RegExp::from_str(source, flags).unwrap()
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn sub(text: &[u16], source: &str, flags: &str, replacement: &str) -> Vec<u16> {
    replace(text, &mut regexp(source, flags), &units(replacement))
}

fn sub_fn(
    text: &[u16],
    source: &str,
    flags: &str,
    f: &mut dyn FnMut(&Match, &[u16]) -> Vec<u16>,
) -> Vec<u16> {
    replace_fn(text, &mut regexp(source, flags), f)
}

/// `formatToSlackMrkdwn`: Markdown to Slack's mrkdwn.
pub fn format_to_slack_mrkdwn(markdown: &JsString) -> JsString {
    let mut text = escape_slack_text(markdown).into_units();

    // Headers.
    text = sub_fn(&text, r"^#{1,6}\s+(.+)$", "gm", &mut |m, s| {
        let mut out = units("*");
        out.extend_from_slice(sb_js::trim_units(m.group(s, 1).unwrap_or_default()));
        out.extend(units("*"));
        out
    });
    // Bold, italic, strikethrough, inline code.
    text = sub(&text, r"\*\*(.+?)\*\*", "g", "*$1*");
    text = sub(&text, r"(?<!\*)\*(?!\*)(.+?)(?<!\*)\*(?!\*)", "g", "_$1_");
    text = sub(&text, r"~~(.+?)~~", "g", "~$1~");
    text = sub(&text, r"`([^`]+)`", "g", "`$1`");
    // Code blocks.
    text = sub_fn(&text, r"```(\w+)?\n([\s\S]*?)```", "g", &mut |m, s| {
        let mut out = units("\n```");
        out.extend_from_slice(m.group(s, 1).unwrap_or_default());
        out.extend(units("\n"));
        out.extend_from_slice(sb_js::trim_units(m.group(s, 2).unwrap_or_default()));
        out.extend(units("\n```\n"));
        out
    });
    // Lists and blockquotes.
    text = sub(&text, r"^[-*]\s+(.+)$", "gm", "• $1");
    text = sub(&text, r"^\d+\.\s+(.+)$", "gm", "$1");
    text = sub(&text, r"^>\s?(.+)$", "gm", ">$1");
    // Links, then bare URLs.
    text = sub(&text, r"\[([^\]]+)\]\(([^)]+)\)", "g", "<$2|$1>");
    text = sub(&text, r"<(https?:\/\/[^>]+)>", "g", "$1");
    text = sub(&text, r"(https?:\/\/[^\s<>]+)", "g", "<$1>");
    // Mentions.
    text = sub(&text, r"@(\w+)", "g", "*@$1*");

    JsString::from_units(sb_js::trim_units(&text).to_vec())
}

/// `truncateForSlack` at its default length.
pub fn truncate_for_slack(text: &JsString) -> JsString {
    let marker: usize = sb_js::len16(TRUNCATION_MARKER);
    truncate_text(
        text,
        (MAX_SLACK_MESSAGE_LENGTH - marker) as f64,
        &TruncateOptions {
            marker: TRUNCATION_MARKER,
            boundaries: &SLACK_TRUNCATE_BOUNDARIES,
            reserve_marker_space: false,
        },
    )
}
