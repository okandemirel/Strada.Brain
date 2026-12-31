//! `src/core/bootstrap-stages/stage-runtime-update-notices.test.ts` (COR-15).

#![allow(clippy::unwrap_used)]

use sb_app::core::bootstrap_stages::stage_runtime::task_runtime::select_update_notice_chats;
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;

const IDLE_WINDOW_MS: f64 = 5.0 * 60_000.0;

fn chats(registry: &ChannelActivityRegistry) -> Vec<String> {
    select_update_notice_chats(registry, IDLE_WINDOW_MS)
        .into_iter()
        .map(|chat| chat.chat_id)
        .collect()
}

#[test]
fn falls_back_to_the_most_recent_chat_when_nobody_spoke_within_the_idle_window() {
    sb_rt::run(async {
        sb_rt::use_virtual_time();
        let registry = ChannelActivityRegistry::new(None, None, None);
        registry.record_activity("web", "older");
        sb_rt::pass_virtual_time(60_000);
        registry.record_activity("web", "latest");
        // Both went quiet before the idle-gated update ran.
        sb_rt::pass_virtual_time(2 * IDLE_WINDOW_MS as u64);
        assert_eq!(chats(&registry), ["latest"]);
    })
    .unwrap();
}

#[test]
fn keeps_notifying_only_the_recently_active_chats_when_there_are_some_guard() {
    let registry = ChannelActivityRegistry::new(None, None, None);
    registry.record_activity("web", "active");
    assert_eq!(chats(&registry), ["active"]);
}

#[test]
fn notifies_nobody_when_no_chat_ever_spoke() {
    assert!(chats(&ChannelActivityRegistry::new(None, None, None)).is_empty());
}
