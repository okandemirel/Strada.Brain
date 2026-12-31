//! `src/campaign/campaign-revive-words.test.ts`: the revive words are a command, the whole
//! message, never the start of a question or of a refusal.

use sb_acceptance::campaign::model::CampaignState;

use super::{CampaignManager, Rig, js, run_test};

/// A guest's revive is answered without starting anything: true means "read as the command".
fn read(texts: &'static [&'static str], command: bool) {
    run_test(async move {
        let rig = Rig::new("");
        let mut failed = rig.campaign("c", CampaignState::Failed);
        failed.chat_id = "chat".into();
        failed.user_id = "owner".into();
        rig.save(&failed);
        let mut options = rig.options();
        options.max_milestone_attempts = Some(2.0);
        options.milestone_time_box_ms = Some(1000.0);
        let manager = CampaignManager::new(options);
        for text in texts {
            let read = manager
                .try_handle_revive("chat", &js(text), Some("guest"), None)
                .await
                .unwrap();
            assert_eq!(read, command, "{text}");
        }
        assert_eq!(rig.tasks.submitted(), 0);
    });
}

#[test]
fn a_question_or_a_refusal_is_not_the_command() {
    read(
        &[
            "kampanya devam ediyor mu?",
            "kampanya devam etmesin",
            "kampanya devam etme",
            "kampanya devam et mi?",
            "campaign retry count?",
            "campaign continue or cancel, which is safer?",
            "resume campaign tomorrow, not now",
        ],
        false,
    );
}

#[test]
fn the_whole_message_is_the_command() {
    read(
        &[
            "kampanya devam",
            "kampanya devam et",
            "kampanya devam et!",
            "kampanyayı devam ettir.",
            "kampanya devam etsin",
            "Kampanya devam edin, lütfen",
            "kampanya sürdür",
            "campaign resume",
            "Campaign retry.",
            "campaign continue please",
            "  resume campaign  ",
        ],
        true,
    );
}
