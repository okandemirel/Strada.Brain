//! `channels/discord/formatters.ts`: markdown for Discord and cutting to its limits.

use sb_js::JsString;
use sb_js::jsre::{self, RegExp};
use sb_js::trim_units;
use sb_values::text_formatting::{TruncateOptions, truncate_text};

const DISCORD_MAX_MESSAGE_LENGTH: f64 = 2000.0;

fn regex(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(regex) => regex,
        // The patterns are literals of this module.
        Err(error) => panic!("bad pattern {source}: {error}"),
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `formatToDiscordMarkdown`.
pub fn format_to_discord_markdown(text: &JsString) -> JsString {
    let mut formatted = text.units().to_vec();

    // Fenced blocks: the code inside is trimmed.
    formatted = jsre::replace_fn(
        &formatted,
        &mut regex(r"```(\w+)?\n([\s\S]*?)```", "g"),
        &mut |found, input| {
            let group = |i| found.group(input, i).unwrap_or(&[]);
            let mut out = units("```");
            out.extend_from_slice(group(1));
            out.push(u16::from(b'\n'));
            out.extend_from_slice(trim_units(group(2)));
            out.extend(units("\n```"));
            out
        },
    );

    let mut apply = |pattern: &str, flags: &str, replacement: &str| {
        formatted = jsre::replace(&formatted, &mut regex(pattern, flags), &units(replacement));
    };
    apply(r"^#{1,6}\s+(.+)$", "gm", "**$1**");
    apply(r"^(\d+)\.\s*", "gm", "$1. ");
    apply(r"^>\s*(.+)$", "gm", "> $1");
    apply(
        r"<!--\s*spoiler\s*-->([\s\S]*?)<!--\s*\/spoiler\s*-->",
        "gi",
        "||$1||",
    );
    apply(r"^-{3,}$", "gm", "---");
    apply(r"^\*{3,}$", "gm", "***");
    apply(r"^_{3,}$", "gm", "___");
    apply(r"\n{3,}", "g", "\n\n");

    JsString::from_units(trim_units(&formatted).to_vec())
}

/// `truncateForDiscord` with both defaults.
pub fn truncate_for_discord_default(text: &JsString) -> JsString {
    truncate_for_discord(text, DISCORD_MAX_MESSAGE_LENGTH, true)
}

/// `truncateForDiscord`.
pub fn truncate_for_discord(text: &JsString, max_length: f64, add_ellipsis: bool) -> JsString {
    if text.len() as f64 <= max_length {
        return text.clone();
    }

    let ellipsis = if add_ellipsis { "..." } else { "" };
    // A limit that cannot hold the ellipsis is a plain cut.
    if max_length <= sb_js::len16(ellipsis) as f64 {
        // `Math.max(0, NaN)` is NaN, which `substring` reads as 0, as the cast does.
        let end = max_length.max(0.0);
        let end = if max_length.is_nan() { 0.0 } else { end };
        return text.substring(0, Some(end as i64));
    }

    truncate_text(
        text,
        max_length,
        &TruncateOptions {
            marker: ellipsis,
            boundaries: &[],
            reserve_marker_space: true,
        },
    )
}
