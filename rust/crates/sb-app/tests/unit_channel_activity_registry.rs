//! The cases of `src/core/channel-activity-registry.test.ts` and
//! `src/tests/unit/channel-activity-registry.test.ts`. Fake time is the runtime's virtual time,
//! as offsets from its start.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_app::core::channel_activity_registry::{ChannelActivityRegistry, ChatActivity};
use sb_rt::{date_now, pass_virtual_time, run, use_virtual_time};

const MIN: u64 = 60 * 1000;
const HOUR: u64 = 60 * MIN;

/// Runs a case with the time frozen; `body` gets the time it started at.
fn at_fake_time(body: impl FnOnce(f64) + 'static) {
    run(async move {
        use_virtual_time();
        body(date_now());
    })
    .unwrap();
}

fn registry() -> ChannelActivityRegistry {
    ChannelActivityRegistry::new(Some(0.0), None, None)
}

fn ids(chats: &[ChatActivity]) -> Vec<&str> {
    chats.iter().map(|c| c.chat_id.as_str()).collect()
}

fn chat(channel: &str, id: &str, at: f64) -> ChatActivity {
    ChatActivity {
        channel_name: channel.to_owned(),
        chat_id: id.to_owned(),
        last_activity: at,
    }
}

#[test]
fn records_activity_for_a_channel_and_chat() {
    at_fake_time(|t0| {
        let r = registry();
        r.record_activity("web", "chat-1");
        assert_eq!(r.get_active_chat_ids(None), vec![chat("web", "chat-1", t0)]);
    });
}

#[test]
fn updates_timestamp_when_same_channel_chat_is_recorded_again() {
    at_fake_time(|t0| {
        let r = registry();
        r.record_activity("web", "chat-1");
        pass_virtual_time(HOUR);
        r.record_activity("web", "chat-1");
        let chats = r.get_active_chat_ids(None);
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].last_activity, t0 + HOUR as f64);
    });
}

#[test]
fn tracks_multiple_channels_independently() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        r.record_activity("telegram", "chat-2");
        r.record_activity("discord", "chat-3");
        let chats = r.get_active_chat_ids(None);
        let names: Vec<&str> = chats.iter().map(|c| c.channel_name.as_str()).collect();
        assert_eq!(names, ["web", "telegram", "discord"]);
    });
}

#[test]
fn tracks_multiple_chats_on_the_same_channel() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        r.record_activity("web", "chat-2");
        assert_eq!(ids(&r.get_active_chat_ids(None)), ["chat-1", "chat-2"]);
    });
}

#[test]
fn returns_0_when_no_activity_has_been_recorded() {
    at_fake_time(|_| assert_eq!(registry().get_last_activity_time(), 0.0));
}

#[test]
fn returns_the_most_recent_activity_timestamp() {
    // The third chat is recorded at an earlier time than the second. Virtual time only goes
    // forward, so the second is recorded in a run of its own, two hours ahead of the clock.
    let r = Rc::new(registry());
    r.record_activity("web", "chat-1");
    let ahead = r.clone();
    let latest = run(async move {
        use_virtual_time();
        pass_virtual_time(2 * HOUR);
        ahead.record_activity("telegram", "chat-2");
        date_now()
    })
    .unwrap();
    r.record_activity("discord", "chat-3");
    assert_eq!(r.get_last_activity_time(), latest);
}

#[test]
fn reflects_updated_timestamps_after_re_recording() {
    at_fake_time(|t0| {
        let r = registry();
        r.record_activity("web", "chat-1");
        pass_virtual_time(5 * HOUR);
        r.record_activity("web", "chat-1");
        assert_eq!(r.get_last_activity_time(), t0 + (5 * HOUR) as f64);
    });
}

#[test]
fn returns_an_empty_array_when_no_activity_exists() {
    at_fake_time(|_| assert_eq!(registry().get_active_chat_ids(None), vec![]));
}

#[test]
fn returns_all_recorded_chat_activities() {
    at_fake_time(|t0| {
        let r = registry();
        r.record_activity("web", "chat-1");
        r.record_activity("telegram", "chat-2");
        assert_eq!(
            r.get_active_chat_ids(None),
            vec![chat("web", "chat-1", t0), chat("telegram", "chat-2", t0)]
        );
    });
}

#[test]
fn returns_a_new_array_each_time_not_the_internal_reference() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        let first = r.get_active_chat_ids(None);
        let second = r.get_active_chat_ids(None);
        assert_ne!(first.as_ptr(), second.as_ptr());
        assert_eq!(first, second);
    });
}

#[test]
fn filters_out_entries_older_than_the_explicit_recency_window() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-old");
        pass_virtual_time(10 * MIN);
        r.record_activity("web", "chat-new");
        let active = r.get_active_chat_ids(Some((5 * MIN) as f64));
        assert_eq!(ids(&active), ["chat-new"]);
    });
}

#[test]
fn drops_entries_older_than_the_default_activity_window() {
    at_fake_time(|_| {
        let windowed = ChannelActivityRegistry::new(Some(0.0), Some(MIN as f64), None);
        windowed.record_activity("web", "chat-1");
        pass_virtual_time(2 * MIN);
        assert_eq!(windowed.get_active_chat_ids(None), vec![]);
    });
}

#[test]
fn prunes_stale_entries_on_record_activity_so_the_map_stays_bounded() {
    at_fake_time(|_| {
        let windowed = ChannelActivityRegistry::new(Some(0.0), Some(MIN as f64), None);
        windowed.record_activity("web", "chat-1");
        pass_virtual_time(5 * MIN);
        windowed.record_activity("web", "chat-2");
        assert_eq!(ids(&windowed.get_active_chat_ids(None)), ["chat-2"]);
    });
}

#[test]
fn enforces_the_max_entries_cap_by_evicting_oldest_first() {
    at_fake_time(|_| {
        let capped = ChannelActivityRegistry::new(Some(0.0), Some((24 * HOUR) as f64), Some(2));
        capped.record_activity("web", "chat-1");
        pass_virtual_time(1000);
        capped.record_activity("web", "chat-2");
        pass_virtual_time(1000);
        capped.record_activity("web", "chat-3");
        assert_eq!(ids(&capped.get_active_chat_ids(None)), ["chat-2", "chat-3"]);
    });
}

#[test]
fn returns_true_when_no_activity_has_been_recorded() {
    at_fake_time(|_| assert!(registry().is_idle(5.0)));
}

#[test]
fn returns_false_when_last_activity_is_within_timeout() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        pass_virtual_time(2 * MIN);
        assert!(!r.is_idle(5.0));
    });
}

#[test]
fn returns_true_when_last_activity_exceeds_timeout() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        pass_virtual_time(10 * MIN);
        assert!(r.is_idle(5.0));
    });
}

#[test]
fn returns_false_at_exact_boundary_elapsed_equals_timeout() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        pass_virtual_time(5 * MIN);
        assert!(!r.is_idle(5.0));
    });
}

#[test]
fn respects_the_most_recent_activity_across_all_channels() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        pass_virtual_time(8 * MIN);
        r.record_activity("telegram", "chat-2");
        pass_virtual_time(3 * MIN);
        assert!(!r.is_idle(5.0));
        pass_virtual_time(3 * MIN + 1000);
        assert!(r.is_idle(5.0));
    });
}

#[test]
fn handles_zero_timeout_always_idle_unless_activity_is_at_exact_same_ms() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        assert!(!r.is_idle(0.0));
        pass_virtual_time(1);
        assert!(r.is_idle(0.0));
    });
}

// `src/tests/unit/channel-activity-registry.test.ts`

fn default_registry() -> ChannelActivityRegistry {
    ChannelActivityRegistry::new(None, None, None)
}

#[test]
fn unit_should_record_activity_and_return_last_activity_time() {
    at_fake_time(|now| {
        let r = default_registry();
        r.record_activity("web", "chat-1");
        assert_eq!(r.get_last_activity_time(), now);
    });
}

#[test]
fn unit_should_return_0_when_no_activity_recorded() {
    at_fake_time(|_| assert_eq!(default_registry().get_last_activity_time(), 0.0));
}

#[test]
fn unit_should_track_multiple_channels_independently() {
    at_fake_time(|t0| {
        let r = default_registry();
        pass_virtual_time(1000);
        r.record_activity("web", "chat-1");
        pass_virtual_time(1000);
        r.record_activity("telegram", "tg-123");
        assert_eq!(r.get_last_activity_time(), t0 + 2000.0);
        assert_eq!(
            r.get_active_chat_ids(None),
            vec![
                chat("web", "chat-1", t0 + 1000.0),
                chat("telegram", "tg-123", t0 + 2000.0)
            ]
        );
    });
}

#[test]
fn unit_should_update_existing_chat_activity_time() {
    at_fake_time(|t0| {
        let r = default_registry();
        pass_virtual_time(1000);
        r.record_activity("web", "chat-1");
        pass_virtual_time(4000);
        r.record_activity("web", "chat-1");
        let chats = r.get_active_chat_ids(None);
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].last_activity, t0 + 5000.0);
    });
}

#[test]
fn unit_should_detect_idle_state_based_on_timeout() {
    at_fake_time(|_| {
        let r = registry();
        r.record_activity("web", "chat-1");
        pass_virtual_time(4 * MIN);
        assert!(!r.is_idle(5.0));
        pass_virtual_time(2 * MIN);
        assert!(r.is_idle(5.0));
    });
}

#[test]
fn unit_should_be_idle_when_no_activity_ever_recorded() {
    at_fake_time(|_| assert!(registry().is_idle(5.0)));
}
