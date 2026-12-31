//! `src/campaign/campaign-attached-design-gate.test.ts`: a document held at the gate with no
//! caption is still unapproved, so the row must say so or a resume would plan and build it.

use std::rc::Rc;

use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};

use super::{CampaignManager, Rig, js, run_test, write};

fn manager(rig: &Rig) -> Rc<CampaignManager> {
    let mut options = rig.options();
    options.max_milestone_attempts = Some(2.0);
    options.milestone_time_box_ms = Some(1000.0);
    CampaignManager::new(options)
}

fn project() -> Rig {
    let rig = Rig::new("");
    std::fs::create_dir_all(rig.path("docs")).unwrap();
    rig
}

fn message(text: &str, attached: &[(&str, &str)]) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::Cli,
        chat_id: "c".into(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "u1".into(),
        text: js(text),
        attachments: Some(
            attached
                .iter()
                .map(|(name, data)| Attachment {
                    r#type: AttachmentType::Document,
                    name: (*name).into(),
                    url: None,
                    data: Some(data.as_bytes().to_vec()),
                    mime_type: None,
                    size: None,
                })
                .collect(),
        ),
        reply_to: None,
        reply_token: None,
        timestamp: sb_rt::date_now(),
    }
}

async fn revive(manager: &CampaignManager, text: &str) -> bool {
    manager
        .try_handle_revive("c", &js(text), None, None)
        .await
        .unwrap()
}

async fn cancel(manager: &CampaignManager) -> bool {
    manager
        .try_handle_cancel("c", &js("kampanya iptal"), None)
        .await
        .unwrap()
}

#[test]
fn a_document_shared_with_no_words_is_held_as_unapproved_and_revives_to_the_gate() {
    run_test(async {
        let rig = project();
        let manager = manager(&rig);
        let body = "frame 31.2 ms render 12.8 ms\n".repeat(20);

        let shared = message("", &[("profile.txt", &body)]);
        assert!(manager.try_handle_incoming(&shared).await.unwrap());
        let held = rig
            .storage
            .find_awaiting_approval("c", None)
            .unwrap()
            .unwrap();
        assert_eq!(held.gdd_to_confirm, Some(true));
        // The manager reads this field to tell an unapproved request from an approved design.
        assert!(held.idea_text.as_ref().is_some_and(|t| !t.is_empty()));
        assert_eq!(rig.tasks.submitted(), 0);

        assert!(cancel(&manager).await);
        assert!(revive(&manager, "kampanya devam").await);
        let again = rig
            .storage
            .find_awaiting_approval("c", None)
            .unwrap()
            .unwrap();
        assert_eq!(again.id, held.id);
        assert_eq!(rig.tasks.submitted(), 0);
    });
}

#[test]
fn two_documents_that_could_each_be_the_design_are_held_at_the_gate() {
    run_test(async {
        let rig = project();
        let manager = manager(&rig);
        let text = "One storm each night, one ship to guide home. ".repeat(10);

        let shared = message(
            "Build the game from this",
            &[("Lantern_GDD.txt", &text), ("Harbour_GDD.txt", &text)],
        );
        assert!(manager.try_handle_incoming(&shared).await.unwrap());
        let held = rig
            .storage
            .find_awaiting_approval("c", None)
            .unwrap()
            .unwrap();
        assert_eq!(held.gdd_to_confirm, Some(true));
        assert!(rig.said().contains("You also attached `Harbour_GDD.txt`"));
        assert_eq!(rig.tasks.submitted(), 0);
    });
}

#[test]
fn a_document_held_over_a_file_of_the_same_name_overwrites_nothing_and_approves_the_one_sent() {
    const OWN: &str = "MY OWN NOTES";
    run_test(async {
        let rig = project();
        let manager = manager(&rig);
        let sent = "The keeper trims the lamp before the tide turns. ".repeat(10);
        let share = || message("(file attachment)", &[("notes.txt", &sent)]);
        let read = |rel: &str| std::fs::read_to_string(rig.path(rel)).unwrap();
        write(rig.path("docs/notes.md"), OWN);

        assert!(manager.try_handle_incoming(&share()).await.unwrap());
        let held = rig
            .storage
            .find_awaiting_approval("c", None)
            .unwrap()
            .unwrap();
        assert_eq!(read("docs/notes.md"), OWN);
        assert_eq!(held.gdd_path.as_deref(), Some("docs/notes-2.md"));
        assert_eq!(read("docs/notes-2.md"), sent);
        assert!(rig.said().contains("`docs/notes-2.md`"));

        assert!(cancel(&manager).await);
        assert_eq!(read("docs/notes.md"), OWN);

        // Sent again, the same document takes no further name.
        assert!(manager.try_handle_incoming(&share()).await.unwrap());
        let again = rig
            .storage
            .find_awaiting_approval("c", None)
            .unwrap()
            .unwrap();
        assert_eq!(again.gdd_path.as_deref(), Some("docs/notes-2.md"));
        let mut names: Vec<String> = std::fs::read_dir(rig.path("docs"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["notes-2.md", "notes.md"]);

        let approved = manager
            .try_handle_approval("c", &js("evet"), None)
            .await
            .unwrap();
        assert!(approved);
        assert_eq!(rig.get(&again.id).gdd_text, Some(js(&sent)));
        assert_eq!(read("docs/notes.md"), OWN);
    });
}
