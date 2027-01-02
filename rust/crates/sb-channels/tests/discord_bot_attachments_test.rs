//! `channels/discord/bot.attachments.test.ts`: the real media validation, and the mention policy.
//!
//! `campaign/campaign-intake.ts` is not ported: what intake makes of the message is left to it,
//! and what it is given is asserted here.

#![allow(clippy::unwrap_used)]

mod common;
mod discord_common;

use std::cell::RefCell;
use std::rc::Rc;

use common::*;
use discord_common::*;
use sb_campaign::campaign::campaign_intake::{CampaignIntent, detect_campaign_intent};
use sb_channels::channels::discord::bot::DiscordChannel;
use sb_channels::channels::discord::bot::client::MessageAttachment;
use sb_contracts::channels::channel_messages_interface::{AttachmentType, IncomingMessage};

const CAPTION: &str = "build the game in this GDD";

type Got = Rc<RefCell<Vec<IncomingMessage>>>;

/// The world, the channel, which listens while it lives, and what its handler gets.
fn setup() -> (Rc<World>, DiscordChannel, Got) {
    let world = world(&[]);
    let bot = channel(&world, allow(&["allowed123"], &[]), None);
    let got = keeping(&bot);
    (world, bot, got)
}

fn file(name: &str, mime: &str, size: f64) -> MessageAttachment {
    let url = format!("https://cdn.discordapp.com/a/{name}");
    attached(Some(name), &url, Some(mime), size)
}

async fn send(world: &Rc<World>, text: &str, files: Vec<MessageAttachment>) {
    say(world, "allowed123", None, text, files);
    turns().await;
}

/// A real (uncompressed) PDF whose content stream holds a design's prose.
fn gdd_pdf() -> Vec<u8> {
    let prose = "PacMan GDD. The player steers a yellow circle through a maze, eating pellets \
                 while four ghosts chase it. Eating a power pellet turns the ghosts blue for \
                 eight seconds so they can be eaten for points. Clearing every pellet advances \
                 the level.";
    format!(
        "%PDF-1.4\n1 0 obj\n<< /Length {} >>\nstream\nBT ({prose}) Tj ET\nendstream\nendobj\n%%EOF\n",
        sb_js::len16(prose) + 20
    )
    .into_bytes()
}

#[test]
fn a_shared_pdf_gdd_reaches_intake_with_its_bytes_so_the_campaign_builds_that_document() {
    run_test(async {
        let (world, _bot, got) = setup();
        let pdf = gdd_pdf();
        let size = pdf.len() as f64;
        let url = "https://cdn.discordapp.com/a/PacMan_GDD.pdf";
        world
            .downloads
            .borrow_mut()
            .insert(url.to_owned(), (pdf.clone(), "application/pdf".to_owned()));
        send(
            &world,
            CAPTION,
            vec![file("PacMan_GDD.pdf", "application/pdf", size)],
        )
        .await;

        assert_eq!(calls_of("download"), [format!("download {url}")]);
        let got = got.borrow();
        assert_eq!(got.len(), 1);
        let attachment = &got[0].attachments.as_ref().unwrap()[0];
        assert_eq!(attachment.r#type, AttachmentType::Document);
        assert_eq!(attachment.name, "PacMan_GDD.pdf");
        assert_eq!(attachment.data.as_ref(), Some(&pdf));
        // Without the bytes this was `gdd-from-docs`: a different game.
        let intent = detect_campaign_intent(&got[0]).unwrap();
        assert!(
            matches!(
                &intent,
                Some(CampaignIntent::GddAttachment { source_name, .. })
                    if source_name == "PacMan_GDD.pdf"
            ),
            "{intent:?}"
        );
    });
}

/// The message is refused: the handler is not called and the one reply names the file.
fn refused(got: &Got, name: &str) -> String {
    assert!(got.borrow().is_empty());
    let replies = calls_of("reply");
    assert_eq!(replies.len(), 1);
    assert!(replies[0].contains(name), "{}", replies[0]);
    replies[0].clone()
}

#[test]
fn a_gdd_in_a_format_the_bot_cannot_take_is_refused_out_loud() {
    run_test(async {
        let (world, _bot, got) = setup();
        let docx = file(
            "PacMan_GDD.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            40_000.0,
        );
        send(&world, CAPTION, vec![docx]).await;
        let reply = refused(&got, "PacMan_GDD.docx");
        assert!(reply.contains("not accepted"), "{reply}");
    });
}

#[test]
fn a_document_whose_download_fails_is_refused_not_forwarded_as_a_bare_link() {
    run_test(async {
        let (world, _bot, got) = setup();
        let pdf = file("PacMan_GDD.pdf", "application/pdf", 9_000.0);
        send(&world, CAPTION, vec![pdf]).await;
        refused(&got, "PacMan_GDD.pdf");
    });
}

#[test]
fn one_refused_file_stops_the_whole_message() {
    run_test(async {
        let (world, _bot, got) = setup();
        let files = vec![
            file("concept.png", "image/png", 1_000.0),
            file("PacMan_GDD.md", "text/markdown; charset=utf-8", 4_000.0),
        ];
        send(&world, CAPTION, files).await;
        refused(&got, "PacMan_GDD.md");
    });
}

#[test]
fn an_image_whose_download_fails_still_goes_through_on_its_cdn_url() {
    run_test(async {
        let (world, _bot, got) = setup();
        send(
            &world,
            "what is this?",
            vec![file("photo.png", "image/png", 1_000.0)],
        )
        .await;
        let got = got.borrow();
        assert_eq!(got.len(), 1);
        let attachment = &got[0].attachments.as_ref().unwrap()[0];
        assert_eq!(attachment.r#type, AttachmentType::Image);
        assert_eq!(
            attachment.url.as_deref(),
            Some("https://cdn.discordapp.com/a/photo.png")
        );
    });
}

/// The options the channel gives its client, which the client puts on every message
/// (`wire_w3_ch2` has the bodies on the wire).
#[test]
fn sends_with_no_parsed_mentions_so_everyone_here_and_role_pings_stay_inert() {
    run_test(async {
        let world = world(&[]);
        let _bot = channel(&world, allow(&["u"], &[]), None);
        let made = events()
            .into_iter()
            .find(|l| l.starts_with("new "))
            .unwrap();
        assert!(made.contains(r#""allowedMentions":{"parse":[],"#), "{made}");
    });
}
