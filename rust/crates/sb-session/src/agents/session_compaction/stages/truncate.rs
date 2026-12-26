//! Stage 4: hard truncation, the emergency backstop.

use sb_js::json::Value;
use sb_js::{JsError, sort_by};

use crate::agents::message::{Message, content, interpolated, message, role_is};

use super::super::model::{MessageGroup, estimate_tokens, group_messages};
use super::super::shrink::shrink_to_tokens;
use super::summarize::newest_user_group;

type Kept = Vec<(usize, Vec<Message>)>;

/// Split `cap` among the pinned turns, the smallest first: each gets an equal share of what is
/// left, and what a turn does not use passes on to the larger ones.
fn share_pinned(
    groups: &[MessageGroup],
    pinned: &[usize],
    cap: f64,
    kept: &mut Kept,
) -> Result<f64, JsError> {
    let mut by_size = Vec::with_capacity(pinned.len());
    for &index in pinned {
        if let Some(group) = groups.get(index) {
            by_size.push((index, estimate_tokens(&group.messages, 0.0)?));
        }
    }
    sort_by(&mut by_size, |x, y| x.1 - y.1);
    let mut used = 0.0;
    for (i, &(index, _)) in by_size.iter().enumerate() {
        let share = ((cap - used) / (by_size.len() - i) as f64).floor().max(1.0);
        let Some(group) = groups.get(index) else {
            continue;
        };
        let shrunk = shrink_to_tokens(&group.messages, share)?;
        used += estimate_tokens(&shrunk, 0.0)?;
        kept.push((index, shrunk));
    }
    Ok(used)
}

pub(in super::super) fn hard_truncation(
    messages: &[Message],
    max_tokens: f64,
) -> Result<Vec<Message>, JsError> {
    let (mut sys, rest): (Vec<Message>, Vec<Message>) = messages
        .iter()
        .cloned()
        .partition(|m| role_is(m, "system"));

    // Whole groups, newest first, so a tool call is never kept without its result. The newest
    // user turn and the newest group are always kept, shortened if they have to be.
    let groups = group_messages(&rest)?;
    let mut pinned: Vec<usize> = groups.len().checked_sub(1).into_iter().collect();
    if let Some(last_user) = newest_user_group(&groups)?
        && !pinned.contains(&last_user)
    {
        pinned.push(last_user);
    }

    let sys_tokens = estimate_tokens(&sys, 0.0)?;
    let mut pinned_tokens = 0.0;
    for &index in &pinned {
        if let Some(group) = groups.get(index) {
            pinned_tokens += estimate_tokens(&group.messages, 0.0)?;
        }
    }
    // The pinned turns take what they need. When they do not fit, the summary keeps what it
    // really holds, at most half the budget.
    let pinned_cap = if sys_tokens + pinned_tokens <= max_tokens {
        max_tokens - sys_tokens
    } else {
        max_tokens - sys_tokens.min((max_tokens / 2.0).floor())
    };
    let mut kept: Kept = Vec::new();
    let pinned_used = share_pinned(&groups, &pinned, pinned_cap, &mut kept)?;

    let mut budget = max_tokens - pinned_used - sys_tokens;
    if budget < 0.0 {
        // Never return an over-budget prompt: cut the summary text itself to fit, head first,
        // with room for the "\n\n" joins added later.
        let join_overhead = if sys.len() > 1 {
            (sys.len() - 1) as f64 * 2.0
        } else {
            0.0
        };
        let mut remaining = ((max_tokens - pinned_used) * 4.0 - join_overhead).max(0.0);
        for held in &mut sys {
            let Value::String(text) = content(held) else {
                continue;
            };
            let take = remaining.min(text.len() as f64);
            remaining -= take;
            let cut = Value::String(text.slice(0, Some(take as i64)));
            *held = message("system", cut);
        }
        budget = 0.0;
    }

    for (index, group) in groups.iter().enumerate().rev() {
        if pinned.contains(&index) {
            continue;
        }
        let cost = estimate_tokens(&group.messages, 0.0)?;
        if cost > budget {
            continue; // skip oversized groups, keep smaller ones
        }
        kept.push((index, group.messages.clone()));
        budget -= cost;
    }
    kept.sort_by_key(|(index, _)| *index);
    let mut out = Vec::new();
    for held in sys {
        if !interpolated(content(&held))?.is_empty() {
            out.push(held);
        }
    }
    out.extend(kept.into_iter().flat_map(|(_, messages)| messages));
    Ok(out)
}
