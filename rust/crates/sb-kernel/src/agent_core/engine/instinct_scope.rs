//! `agent-core/engine/instinct-scope.ts`: which run retrieved instincts belong to, and whose
//! they are.

/// The conversation, and the run in it when there is one, separated by NUL so that a
/// conversation's entries are swept by its prefix.
pub fn instinct_scope_key(chat_id: &str, task_run_id: Option<&str>) -> String {
    match task_run_id.map(sb_js::trim) {
        Some(run) if !run.is_empty() => format!("{chat_id}\u{0}{run}"),
        _ => chat_id.to_owned(),
    }
}

/// Whose user-scoped instincts a run is given when that is not its own user's. No `user_id`:
/// the caller is unknown and the run gets shared learning only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstinctOwner {
    pub user_id: Option<String>,
}

/// The run's owner, else its own user.
pub fn instinct_user_id_of<'a>(
    user_id: Option<&'a str>,
    instinct_owner: Option<&'a InstinctOwner>,
) -> Option<&'a str> {
    match instinct_owner {
        Some(owner) => owner.user_id.as_deref(),
        None => user_id,
    }
}
