//! Lines 4260-4399: the final sprint's demand, the unreadable-queue flag and the doors a
//! design comes through.

use sb_contracts::channels::channel_messages_interface::{AttachmentType, IncomingMessage};

use super::support::*;

#[test]
fn the_final_sprint_is_asked_for_the_batch_the_producer_will_accept() {
    case(async |fx| {
        fx.fresh("campaigns-demand-0.db");
        fx.start(fx.timed_options(Planner::new()));
        let gdd = "# GDD\n\nThe game ships 31 levels. Each round lasts 260 seconds. You win a level by clearing it.";
        // The document on disk is what the gates judge.
        write(&fx.path(&["docs", "Game_GDD.md"]), gdd);
        fx.to_final(gdd).await;

        let final_prompt = fx.tasks().prompt_at(2);
        // An unknown catalogue with long rounds is discovered with one session.
        assert!(final_prompt.contains(r#"unity_playthrough sessions="1""#));
        assert!(final_prompt.contains(r#"with sessions: "1""#));
        assert!(!final_prompt.contains(r#"sessions="all""#));
    });
}

#[test]
fn an_audit_that_ran_discharges_the_unreadable_queue_flag() {
    case(async |fx| {
        let id = fx.start_gdd("# GDD", Some("docs/Game_GDD.md"));
        fx.wait_submitted(1).await;
        let mut live = fx.get(&id);
        live.campaign.delivery.coverage_queue_unreadable = Some(true);
        fx.save(&live);

        // The flag is derived at load: the case sets it on the copy it hands over.
        let mut carrying = fx.get(&id);
        carrying.campaign.delivery.coverage_queue_unreadable = Some(true);
        let carrying = crate::campaign::campaign_manager::CampaignCell::new(carrying);
        fx.manager()
            .build_coverage_remediation(&carrying)
            .await
            .unwrap();
        assert_eq!(
            carrying.with(|c| c.delivery.coverage_queue_unreadable),
            None
        );
    });
}

#[test]
fn builds_from_the_gdd_the_message_named_not_the_newest_one() {
    case(async |fx| {
        write(
            &fx.path(&["docs", "Space_GDD.md"]),
            &format!(
                "# Space\n\nThe game the message asked for.\n{}",
                "x".repeat(400)
            ),
        );
        write(
            &fx.path(&["docs", "Game_GDD.md"]),
            &format!(
                "# Other\n\nA newer document nobody asked for.\n{}",
                "y".repeat(400)
            ),
        );
        let from_docs = |chat: &str, preferred: Option<&str>| {
            fx.manager()
                .start_from_gdd_from_docs(&ctx(chat), preferred)
                .unwrap()
        };
        let named = from_docs("chat-named", Some("docs/Space_GDD.md")).unwrap();
        assert_eq!(
            named.with(|c| c.gdd_path.clone()).as_deref(),
            Some("docs/Space_GDD.md")
        );
        // A path that does not exist is a refusal, not a hint.
        assert!(from_docs("chat-missing", Some("docs/Nope.md")).is_none());
        // A message that named nothing still discovers.
        let discovered = from_docs("chat-discover", None).unwrap();
        assert!(discovered.with(|c| c.gdd_path.is_some()));
        // Both campaigns plan in the background: let them submit before the database closes.
        fx.wait_submitted(2).await;
    });
}

fn message(chat: &str, said: &str, attachment: Option<(&str, &[u8])>) -> IncomingMessage {
    let mut message = share(attachment.map_or("", |(name, _)| name), "");
    message.chat_id = chat.to_owned();
    message.text = js(said);
    match (attachment, message.attachments.as_mut()) {
        (Some((_, data)), Some(all)) => {
            assert_eq!(all[0].r#type, AttachmentType::Document);
            all[0].data = Some(data.to_vec());
        }
        _ => message.attachments = None,
    }
    message
}

fn said_to(fx: &Fx, chat: &str) -> String {
    let messages = fx.messages.borrow();
    let all: Vec<&str> = messages
        .iter()
        .filter(|(c, _)| c == chat)
        .map(|(_, t)| t.as_str())
        .collect();
    all.join("\n")
}

#[test]
fn records_the_door_a_gated_design_came_through_so_it_is_not_read_as_a_drafted_idea_later() {
    case(async |fx| {
        write(
            &fx.path(&["docs", "android-signing.md"]),
            &format!("# Signing\n\n{}", "z".repeat(400)),
        );
        let msg = message(
            "chat-gated-door",
            "Build the game following docs/android-signing.md",
            None,
        );
        assert!(fx.manager().try_handle_incoming(&msg).await.unwrap());
        let held = fx
            .storage()
            .find_awaiting_approval("chat-gated-door", None)
            .unwrap()
            .unwrap();
        assert_eq!(held.gdd_to_confirm, Some(true));
        assert_eq!(
            held.started_from.map(|s| s.as_str()),
            Some("confirmed-design")
        );
    });
}

#[test]
fn a_message_naming_a_gdd_that_cannot_be_read_gets_told_so_and_no_other_design_is_built() {
    case(async |fx| {
        write(
            &fx.path(&["docs", "Game_GDD.md"]),
            &format!(
                "# Other\n\nA newer document nobody asked for.\n{}",
                "y".repeat(400)
            ),
        );
        let before = fx.submitted();
        let msg = message(
            "chat-unreadable",
            "build the game from the GDD at docs/Nope.md",
            None,
        );
        assert!(fx.manager().try_handle_incoming(&msg).await.unwrap());
        let said = said_to(&fx, "chat-unreadable");
        assert!(said.contains("docs/Nope.md"));
        assert!(said.contains("could not read"));
        assert!(!said.contains("Building from"));
        assert_eq!(fx.submitted(), before);
        assert!(
            !fx.storage()
                .has_active_for_chat("chat-unreadable", None)
                .unwrap()
        );
    });
}

#[test]
fn a_shared_gdd_whose_text_cannot_be_read_gets_told_so_and_the_docs_gdd_is_not_built_in_its_place()
{
    case(async |fx| {
        write(
            &fx.path(&["docs", "Game_GDD.md"]),
            &format!("# Other\n\nA document nobody shared.\n{}", "y".repeat(400)),
        );
        let before = fx.submitted();
        let hex: String = "PacMan: eat every pellet in the maze."
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        let pdf = format!(
            "%PDF-1.4\n4 0 obj\n<< /Length 60 >>\nstream\nBT /F1 12 Tf <{hex}> Tj ET\nendstream\nendobj\n%%EOF\n"
        );
        let msg = message(
            "chat-hex-pdf",
            "build the game in this GDD",
            Some(("PacMan_GDD.pdf", pdf.as_bytes())),
        );
        assert!(fx.manager().try_handle_incoming(&msg).await.unwrap());
        let said = said_to(&fx, "chat-hex-pdf");
        assert!(said.contains("PacMan_GDD.pdf"));
        assert!(said.contains("no text could be read"));
        assert!(!said.contains("Building from"));
        assert_eq!(fx.submitted(), before);
        assert!(
            !fx.storage()
                .has_active_for_chat("chat-hex-pdf", None)
                .unwrap()
        );
    });
}
