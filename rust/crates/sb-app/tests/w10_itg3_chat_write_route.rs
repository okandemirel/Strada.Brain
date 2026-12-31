//! `tasks/chat-write-confirmation.test.ts`, the requests that run as background tasks.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod w10_itg3_chat_write_support;

use w10_itg3_chat_write_support::*;

#[test]
fn asks_its_sender_before_a_delete_and_runs_it_on_yes() {
    run(async {
        let r = setup(Setup::default());
        r.send().await;
        r.settle_only().await;

        assert_eq!(r.asked(), 1);
        assert_eq!(r.request(0).chat_id, CHAT);
        assert_eq!(r.request(0).user_id.as_deref(), Some(SENDER));
        assert_eq!(r.deletes.get(), 1);
        r.close().await;
    });
}
