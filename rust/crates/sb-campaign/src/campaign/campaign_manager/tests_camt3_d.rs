//! `campaign-manager.test.ts` from line 10830: a design named by path, the draft the gate
//! presents, the compile of a dirty tree, the project a campaign belongs to and the final
//! sprint's suite run. The device stage is in `tests_camt3_d_device.rs`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::{Campaign, CampaignState, DeliveryState};
use sb_contracts::tasks::types::TaskStatus;
use sb_js::JsString;

use super::CampaignCell;
use super::manager::{CampaignManager, CampaignManagerOptions, RunAnswer, RunPlaymodeSuite};
use super::scope_service::CompileVerdict;
use super::tests_camt3_support::*;

#[path = "tests_camt3_d_device.rs"]
mod device;

const HOUR_MS: f64 = 60.0 * 60_000.0;

impl Harness {
    /// `manager.tryHandleIncoming({ channelType: "cli", chatId, userId: "u1", text })`.
    async fn say(&self, chat_id: &str, text: &str) -> bool {
        let manager = self.manager();
        manager
            .try_handle_incoming(&message(chat_id, "u1", text))
            .await
            .unwrap()
    }

    /// `told(chatId)`.
    fn told_to(&self, chat_id: &str) -> String {
        self.knobs
            .messages
            .borrow()
            .iter()
            .filter(|m| m.chat_id == chat_id)
            .map(|m| m.text.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `storage.listActive().find((c) => c.chatId === chatId)`.
    fn active_of(&self, chat_id: &str) -> Option<StoredCampaign> {
        self.storage()
            .list_active()
            .unwrap()
            .into_iter()
            .find(|c| c.campaign.chat_id == chat_id)
    }

    fn has_active(&self, chat_id: &str) -> bool {
        self.storage().has_active_for_chat(chat_id, None).unwrap()
    }

    fn rel(&self, rel: &str) -> String {
        format!("{}/{rel}", self.project_root)
    }
}

fn design() -> String {
    format!(
        "# Quillmoor\n\nThe game the message asked for.\n{}",
        "q".repeat(400)
    )
}

fn text_of(value: &Option<JsString>) -> Option<String> {
    value.as_ref().map(JsString::to_string_lossy)
}

// ---------------------------------------------------------------- the design a message named

const D: &str = "";

/// CampaignManager > the design a message named by its path (intake-gdd-path) > starts nothing when the only design beside the style sheet is one the message turns away
#[test]
fn starts_nothing_when_the_only_design_beside_the_style_sheet_is_turned_away() {
    run_case(|h| async move {
        write(
            h.rel("docs/art-style.md"),
            format!("# Art style\n\n{}", "s".repeat(400)),
        );
        write(h.rel("docs/Old_GDD.md"), design());
        assert!(
            !h.say(
                "chat-away",
                "Build the game per docs/art-style.md, not docs/Old_GDD.md"
            )
            .await
        );
        assert_eq!(h.told_to("chat-away"), D);
        assert!(!h.has_active("chat-away"));
        assert_eq!(h.submitted(), 0);
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > builds nothing from a GDD the message calls the design and rules out
#[test]
fn builds_nothing_from_a_gdd_the_message_calls_the_design_and_rules_out() {
    run_case(|h| async move {
        write(h.rel("docs/Old_GDD.md"), design());
        assert!(
            !h.say(
                "chat-ignore",
                "Build the game. Ignore the GDD at docs/Old_GDD.md."
            )
            .await
        );
        assert_eq!(h.told_to("chat-ignore"), "");
        assert!(!h.has_active("chat-ignore"));

        let idea = "Build a game where a gardener plants one new bed each season and every harvest buys a bigger greenhouse. Ignore the GDD at docs/Old_GDD.md.";
        assert!(h.say("chat-ignore-idea", idea).await);
        let campaign = h.active_of("chat-ignore-idea").map(|c| c.campaign);
        let campaign = campaign.unwrap();
        assert_eq!(text_of(&campaign.idea_text).as_deref(), Some(idea));
        assert_eq!(campaign.gdd_path, None);
        assert!(h.told_to("chat-ignore-idea").contains("Game idea received"));
        assert!(!h.told_to("chat-ignore-idea").contains("Building from"));
        sleep(20.0).await;
        assert!(h.planner().plan_calls.borrow().is_empty());
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > starts nothing for a build aimed at the build instructions
#[test]
fn starts_nothing_for_a_build_aimed_at_the_build_instructions() {
    run_case(|h| async move {
        write(
            h.rel("docs/BUILD.md"),
            format!(
                "# Build\n\nOpen the project, pick Android, press Build.\n{}",
                "b".repeat(400)
            ),
        );
        assert!(
            !h.say("chat-player-build", "Build the game per docs/BUILD.md")
                .await
        );
        assert_eq!(h.told_to("chat-player-build"), "");
        assert!(!h.has_active("chat-player-build"));
        assert_eq!(h.submitted(), 0);
    });
}

/// The idea, at the approval gate: what the three idea cases expect.
fn drafted_from_the_idea(h: &Harness, chat_id: &str, idea: &str) {
    let campaign = h.active_of(chat_id).unwrap().campaign;
    assert_eq!(text_of(&campaign.idea_text).as_deref(), Some(idea));
    assert_eq!(campaign.gdd_path, None);
    assert!(h.told_to(chat_id).contains("Game idea received"));
    assert!(!h.told_to(chat_id).contains("Building from"));
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > an idea that names its style sheet is drafted from the idea, at the approval gate
#[test]
fn an_idea_that_names_its_style_sheet_is_drafted_from_the_idea() {
    run_case(|h| async move {
        write(
            h.rel("docs/art-style.md"),
            format!("# Art style\n\n{}", "s".repeat(400)),
        );
        let idea = "Build this game from scratch: a cozy farming sim where you grow glowing mushrooms; follow the art direction in docs/art-style.md.";
        assert!(h.say("chat-idea", idea).await);
        drafted_from_the_idea(&h, "chat-idea", idea);
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > an idea beside a GDD the message says it does not have is drafted from the idea, not from docs/: %s
#[test]
fn an_idea_beside_a_gdd_the_message_says_it_does_not_have_is_drafted_from_the_idea() {
    for idea in [
        "I don't have a GDD, but build a game where the beekeeper moves her hives between meadows as the seasons turn",
        "The GDD doesn't exist yet; build a game where the beekeeper moves her hives between meadows as the seasons turn",
        "GDD henüz yazılmadı, şöyle bir oyun yap: arıcı kovanlarını mevsim döndükçe çayırdan çayıra taşır",
    ] {
        run_case(move |h| async move {
            assert!(h.say("chat-no-gdd", idea).await, "{idea}");
            drafted_from_the_idea(&h, "chat-no-gdd", idea);
        });
    }
}

// ---- a design named without a readable extension, or by a link

/// `refusedWithoutBuilding(chatId)`.
fn refused_without_building(h: &Harness, chat_id: &str) -> String {
    let said = h.told_to(chat_id);
    assert!(!said.contains("Building from"), "{said}");
    assert!(!h.has_active(chat_id));
    assert_eq!(h.submitted(), 0);
    said
}

/// Builds the document `rel`, written an hour ago.
async fn builds_the_named_document(h: &Harness, chat_id: &str, text: &str, rel: &str) {
    write(h.rel(rel), design());
    // Older than the repository's own GDD, which discovery would take instead.
    set_mtime(h.rel(rel), now_ms() - 3_600_000.0);
    assert!(h.say(chat_id, text).await, "{text}");
    let campaign = h.active_of(chat_id).unwrap().campaign;
    assert_eq!(campaign.gdd_path.as_deref(), Some(rel));
    assert_eq!(text_of(&campaign.gdd_text), Some(design()));
    assert!(
        h.told_to(chat_id)
            .contains(&format!("Building from `{rel}`"))
    );
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > %s builds %s, the document with that name
#[test]
fn a_name_builds_the_document_with_that_name() {
    for (text, rel) in [
        (
            "Build the game in docs/Quillmoor_GDD",
            "docs/Quillmoor_GDD.md",
        ),
        ("Build the game in QuillmoorGDD", "docs/QuillmoorGDD.md"),
        ("Quillmoor_GDD'deki oyunu yap", "docs/Quillmoor_GDD.md"),
        // A file that is called exactly that is that file.
        ("Build the game in docs/Quillmoor_GDD", "docs/Quillmoor_GDD"),
    ] {
        run_case(move |h| async move {
            builds_the_named_document(&h, "chat-stem", text, rel).await;
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > names every document the name could be, and builds none of them
#[test]
fn names_every_document_the_name_could_be_and_builds_none_of_them() {
    run_case(|h| async move {
        write(h.rel("docs/Quillmoor_GDD.md"), design());
        write(h.rel("docs/Quillmoor_GDD.txt"), design());
        assert!(
            h.say("chat-two", "Build the game in docs/Quillmoor_GDD")
                .await
        );
        let said = refused_without_building(&h, "chat-two");
        assert!(said.contains("`docs/Quillmoor_GDD.md`"));
        assert!(said.contains("`docs/Quillmoor_GDD.txt`"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > says a name with no document behind it could not be read
#[test]
fn says_a_name_with_no_document_behind_it_could_not_be_read() {
    run_case(|h| async move {
        assert!(
            h.say("chat-none", "Build the game in docs/Quillmoor_GDD")
                .await
        );
        assert!(
            refused_without_building(&h, "chat-none")
                .contains("could not read `docs/Quillmoor_GDD`")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > does not read a file with no extension as the design when it is not text
#[test]
fn does_not_read_a_file_with_no_extension_that_is_not_text() {
    run_case(|h| async move {
        write(
            h.rel("docs/Quillmoor_GDD"),
            [0x50u8, 0x4b, 0x03, 0x04, 0x00, 0x00, 0x08, 0x00],
        );
        assert!(
            h.say("chat-binary", "Build the game in docs/Quillmoor_GDD")
                .await
        );
        assert!(
            refused_without_building(&h, "chat-binary")
                .contains("could not read `docs/Quillmoor_GDD`")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > refuses a link in so many words
#[test]
fn refuses_a_link_in_so_many_words() {
    run_case(|h| async move {
        assert!(
            h.say(
                "chat-link",
                "Build this game: https://example.com/files/Quillmoor_GDD.md"
            )
            .await
        );
        assert!(
            refused_without_building(&h, "chat-link")
                .contains("`https://example.com/files/Quillmoor_GDD.md` is a link")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > refuses a format no design is read from, even when the file is there
#[test]
fn refuses_a_format_no_design_is_read_from() {
    run_case(|h| async move {
        write(
            h.rel("docs/Quillmoor_GDD.html"),
            format!("<html><body>{}</body></html>", design()),
        );
        assert!(
            h.say("chat-html", "Build this game: docs/Quillmoor_GDD.html")
                .await
        );
        assert!(
            refused_without_building(&h, "chat-html")
                .contains("`docs/Quillmoor_GDD.html` is not a format I read a design from")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > reads a named PowerPoint deck through the document extractor
#[test]
fn reads_a_named_powerpoint_deck_through_the_document_extractor() {
    run_case(|h| async move {
        write(h.rel("docs/Quillmoor_GDD.pptx"), "not a deck");
        assert!(
            h.say("chat-pptx", "Build this game: docs/Quillmoor_GDD.pptx")
                .await
        );
        assert!(
            refused_without_building(&h, "chat-pptx")
                .contains("`docs/Quillmoor_GDD.pptx`, but no text could be read from it")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > %s builds %s, not the original beside it or the repository's GDD
#[test]
fn a_copy_is_built_not_the_original_beside_it() {
    for (text, rel) in [
        (
            "Build this game: docs/Quillmoor_GDD (1).md",
            "docs/Quillmoor_GDD (1).md",
        ),
        (
            "Bu oyunu yap: docs/Quill+Moor_GDD.md",
            "docs/Quill+Moor_GDD.md",
        ),
    ] {
        run_case(move |h| async move {
            write(
                h.rel("docs/Quillmoor_GDD.md"),
                "# Quillmoor\n\nThe original, before the copy was edited.\n",
            );
            builds_the_named_document(&h, "chat-copy", text, rel).await;
        });
    }
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > reads a named workbook through the document extractor
#[test]
fn reads_a_named_workbook_through_the_document_extractor() {
    run_case(|h| async move {
        write(h.rel("docs/quillmoor-balance.xlsx"), "not a workbook");
        assert!(
            h.say("chat-xlsx", "Build this game: docs/quillmoor-balance.xlsx")
                .await
        );
        assert!(
            refused_without_building(&h, "chat-xlsx")
                .contains("`docs/quillmoor-balance.xlsx`, but no text could be read from it")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a design named without a readable extension, or by a link > refuses a drive-letter path as outside the project
#[test]
fn refuses_a_drive_letter_path_as_outside_the_project() {
    run_case(|h| async move {
        assert!(
            h.say(
                "chat-drive",
                "Build the game in C:\\Games\\Quillmoor_GDD.odt"
            )
            .await
        );
        assert!(refused_without_building(&h, "chat-drive").contains("is outside this project"));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > reads an unquoted name with spaces whole, and builds no shorter name in its place
#[test]
fn reads_an_unquoted_name_with_spaces_whole() {
    run_case(|h| async move {
        write(
            h.rel("docs/GDD.md"),
            format!("# Another game\n\n{}", "o".repeat(400)),
        );
        assert!(
            h.say("chat-spaced", "Build the game in Quill Moor GDD.md")
                .await
        );
        let said = h.told_to("chat-spaced");
        assert!(said.contains("could not read `Quill Moor GDD.md`"));
        assert!(!said.contains("Building from"));
        assert!(!h.has_active("chat-spaced"));

        write(h.rel("docs/Quill Moor GDD.md"), design());
        assert!(
            h.say("chat-spaced-there", "Build the game in Quill Moor GDD.md")
                .await
        );
        assert_eq!(
            h.active_of("chat-spaced-there")
                .and_then(|c| c.campaign.gdd_path)
                .as_deref(),
            Some("docs/Quill Moor GDD.md")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > says a named document that is not there could not be read, and builds no other design
#[test]
fn says_a_named_document_that_is_not_there_could_not_be_read() {
    run_case(|h| async move {
        assert!(
            h.say("chat-missing", "Build this game: docs/Missing_GDD.md")
                .await
        );
        let said = h.told_to("chat-missing");
        assert!(said.contains("could not read `docs/Missing_GDD.md`"));
        assert!(!said.contains("Building from"));
        assert!(!h.has_active("chat-missing"));
        assert_eq!(h.submitted(), 0);
    });
}

// ---- a named document in a rich format

const PROSE: &str = "Quillmoor: the baker opens one new recipe every morning and every loaf sold buys another oven.";

/// A one-page PDF whose content stream shows `shown` (FlateDecode, as exporters write it).
fn pdf(shown: &str) -> Vec<u8> {
    use std::io::Write as _;
    let mut deflate = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    deflate
        .write_all(format!("BT /F1 12 Tf 72 712 Td {shown} Tj ET").as_bytes())
        .unwrap();
    let content = deflate.finish().unwrap();
    [
        format!(
            "%PDF-1.4\n4 0 obj\n<< /Length {} /Filter /FlateDecode >>\nstream\n",
            content.len()
        )
        .into_bytes(),
        content,
        b"\nendstream\nendobj\n%%EOF\n".to_vec(),
    ]
    .concat()
}

fn read(path: String) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a named document in a rich format > is built from its text, kept as Markdown beside it; the PDF itself is not touched
#[test]
fn a_pdf_is_built_from_its_text_kept_as_markdown_beside_it() {
    run_case(|h| async move {
        let bytes = pdf(&format!("({PROSE})"));
        write(h.rel("docs/Quillmoor_GDD.pdf"), &bytes);
        assert!(
            h.say("chat-pdf", "Build the game in docs/Quillmoor_GDD.pdf")
                .await
        );
        let campaign = h.active_of("chat-pdf").unwrap().campaign;
        assert_eq!(text_of(&campaign.gdd_text).as_deref(), Some(PROSE));
        assert_eq!(
            campaign.gdd_path.as_deref(),
            Some("docs/Quillmoor_GDD.pdf.md")
        );
        assert_eq!(read(h.rel("docs/Quillmoor_GDD.pdf.md")), PROSE);
        assert_eq!(
            std::fs::read(h.rel("docs/Quillmoor_GDD.pdf")).unwrap(),
            bytes
        );
        assert!(h.told_to("chat-pdf").contains(
            "Building from the text of `docs/Quillmoor_GDD.pdf`, kept as `docs/Quillmoor_GDD.pdf.md`"
        ));
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a named document in a rich format > held at the gate, is kept as its text and approved from it, never from the PDF's bytes
#[test]
fn a_pdf_held_at_the_gate_is_approved_from_its_text() {
    run_case(|h| async move {
        write(
            h.rel("docs/quillmoor-notes.pdf"),
            pdf(&format!("({PROSE})")),
        );
        assert!(
            h.say(
                "chat-pdf-gate",
                "Build the game using docs/quillmoor-notes.pdf"
            )
            .await
        );
        let campaign = h.active_of("chat-pdf-gate").unwrap().campaign;
        assert_eq!(campaign.state, CampaignState::AwaitingApproval);
        assert_eq!(
            campaign.gdd_path.as_deref(),
            Some("docs/quillmoor-notes.pdf.md")
        );
        assert_eq!(read(h.rel("docs/quillmoor-notes.pdf.md")), PROSE);
        assert!(
            h.told_to("chat-pdf-gate")
                .contains("`docs/quillmoor-notes.pdf`")
        );
        assert!(h.say("chat-pdf-gate", "onay").await);
        h.wait_for(|| text_of(&h.stored(&campaign.id).campaign.gdd_text).as_deref() == Some(PROSE))
            .await;
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a named document in a rich format > never replaces another document that already holds the same name
#[test]
fn a_pdf_never_replaces_another_document_of_the_same_name() {
    run_case(|h| async move {
        let hand_written = "# Quillmoor\n\nThe design as the user wrote it by hand.\n";
        write(h.rel("docs/Quillmoor_GDD.md"), hand_written);
        write(
            h.rel("docs/design/Quillmoor_GDD.pdf"),
            pdf(&format!("({PROSE})")),
        );
        assert!(
            h.say(
                "chat-same-name",
                "Build the game in docs/design/Quillmoor_GDD.pdf"
            )
            .await
        );
        assert_eq!(read(h.rel("docs/Quillmoor_GDD.md")), hand_written);
        let campaign = h.active_of("chat-same-name").unwrap().campaign;
        assert_eq!(text_of(&campaign.gdd_text).as_deref(), Some(PROSE));
        assert_eq!(
            campaign.gdd_path.as_deref(),
            Some("docs/design/Quillmoor_GDD.pdf.md")
        );
    });
}

/// CampaignManager > the design a message named by its path (intake-gdd-path) > a named document in a rich format > with no text to read is said so, and no other design is built
#[test]
fn a_pdf_with_no_text_to_read_is_said_so() {
    run_case(|h| async move {
        let hex: String = PROSE.bytes().map(|b| format!("{b:02x}")).collect();
        write(h.rel("docs/Quillmoor_GDD.pdf"), pdf(&format!("<{hex}>")));
        assert!(
            h.say("chat-scan", "Bu oyunu yap: docs/Quillmoor_GDD.pdf")
                .await
        );
        let said = h.told_to("chat-scan");
        assert!(said.contains("`docs/Quillmoor_GDD.pdf`, but no text could be read from it"));
        assert!(!said.contains("Building from"));
        assert!(!h.has_active("chat-scan"));
        assert_eq!(h.submitted(), 0);
    });
}

// ---------------------------------------------------------------- the gate presents the draft

/// An older document of the repo: written well before any draft began.
fn stale(h: &Harness, rel: &str, text: &str) {
    write(h.rel(rel), text);
    set_mtime(h.rel(rel), now_ms() - HOUR_MS);
}

fn start_idea(h: &Harness, idea: &str) -> String {
    h.manager()
        .start_from_idea(&ctx(), &idea.into())
        .unwrap()
        .with(|c| c.id.clone())
}

fn state_of(h: &Harness, id: &str) -> CampaignState {
    h.stored(id).campaign.state
}

fn gdd_path_of(h: &Harness, id: &str) -> Option<String> {
    h.stored(id).campaign.gdd_path
}

async fn approve(h: &Harness, text: &str) -> bool {
    let manager = h.manager();
    manager
        .try_handle_approval("cli-local", &text.into(), None)
        .await
        .unwrap()
}

/// CampaignManager > the gate presents the document the draft just wrote (CMP-5) > a fresh draft in a subfolder wins over an older docs/GDD.md with a closer name
#[test]
fn a_fresh_draft_in_a_subfolder_wins_over_an_older_gdd() {
    run_case(|h| async move {
        std::fs::remove_file(h.rel("docs/Game_GDD.md")).unwrap();
        stale(&h, "docs/GDD.md", "# Another game's GDD\n");
        let id = start_idea(&h, "a roguelike about ash");
        write(h.rel("docs/design/Ashen_GDD.md"), "# Ashen GDD\n");
        h.tasks()
            .emit("task:completed", "task_1", "The design is written."); // names no path
        h.wait_for(|| state_of(&h, &id) == CampaignState::AwaitingApproval)
            .await;
        assert_eq!(
            gdd_path_of(&h, &id).as_deref(),
            Some("docs/design/Ashen_GDD.md")
        );
    });
}

/// CampaignManager > the gate presents the document the draft just wrote (CMP-5) > the path the draft names wins, and a revision is told which file it revises
#[test]
fn the_path_the_draft_names_wins_and_a_revision_is_told_which_file_it_revises() {
    run_case(|h| async move {
        std::fs::remove_file(h.rel("docs/Game_GDD.md")).unwrap();
        stale(&h, "docs/GDD.md", "# Another game's GDD\n");
        let id = start_idea(&h, "an orchard game where pears ripen in winter");
        write(h.rel("docs/Pear_Draft_GDD.md"), "# Pear GDD v1\n");
        h.tasks().emit(
            "task:completed",
            "task_1",
            "Wrote the GDD.\n\ndocs/Pear_Draft_GDD.md",
        );
        h.wait_for(|| state_of(&h, &id) == CampaignState::AwaitingApproval)
            .await;
        assert_eq!(
            gdd_path_of(&h, &id).as_deref(),
            Some("docs/Pear_Draft_GDD.md")
        );

        assert!(approve(&h, "add a boss level").await);
        h.wait_submitted(2).await;
        assert!(
            h.tasks()
                .prompt(1)
                .contains("`docs/Pear_Draft_GDD.md` — revise THAT file in place")
        );
    });
}

/// CampaignManager > the gate presents the document the draft just wrote (CMP-5) > a revision written beside the old draft is the one presented
#[test]
fn a_revision_written_beside_the_old_draft_is_the_one_presented() {
    run_case(|h| async move {
        std::fs::remove_file(h.rel("docs/Game_GDD.md")).unwrap();
        let id = start_idea(&h, "an orchard game where pears ripen in winter");
        write(h.rel("docs/Pear_GDD.md"), "# Pear GDD v1\n");
        h.tasks().emit("task:completed", "task_1", "done");
        h.wait_for(|| gdd_path_of(&h, &id).as_deref() == Some("docs/Pear_GDD.md"))
            .await;
        // The first draft is history by the time the revision runs.
        set_mtime(h.rel("docs/Pear_GDD.md"), now_ms() - HOUR_MS);

        assert!(approve(&h, "make it about cats").await);
        h.wait_submitted(2).await;
        write(h.rel("docs/Pear_GDD_v2.md"), "# Pear GDD v2 — cats\n");
        h.tasks().emit("task:completed", "task_2", "revised");
        h.wait_for(|| state_of(&h, &id) == CampaignState::AwaitingApproval)
            .await;
        assert_eq!(gdd_path_of(&h, &id).as_deref(), Some("docs/Pear_GDD_v2.md"));
        assert!(h.last_text().contains("docs/Pear_GDD_v2.md"));
    });
}

// ---------------------------------------------------------------- a dirty tree (CMP-6)

fn git(root: &str, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn init_repo(root: &str) {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "t@t"]);
    git(root, &["config", "user.name", "t"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "baseline"]);
}

/// A compiler that answers green, with a receipt for the run it was given.
fn green_compiler_with_receipt(h: &Harness, o: &mut CampaignManagerOptions) {
    let root = h.project_root.clone();
    o.verify_compile = Some(Rc::new(move |_, run_id| {
        let receipt = run_id.map(|run_id| {
            let revision = git(&root, &["rev-parse", "HEAD"]);
            JsString::from(format!(
                r#"{{"schemaVersion":1,"runId":"{run_id}","kind":"compile","medium":"compiler","revision":"{}","execution":{{"completed":true,"exitCode":0,"timedOut":false}}}}"#,
                revision.trim()
            ))
        });
        let verdict = CompileVerdict {
            errors: Some(0.0),
            detail: Some("compiles".into()),
            receipt,
            ..compile(true, true)
        };
        Box::pin(async move { Ok(verdict) })
    }));
    o.receipts_expected = Some(true);
}

/// A test's own campaign literal: executing, with no milestones.
fn literal_campaign(h: &Harness, id: &str) -> CampaignCell {
    let now = now_ms();
    CampaignCell::new(StoredCampaign::from(Campaign {
        id: id.to_owned(),
        chat_id: "chat".to_owned(),
        channel_type: "cli".to_owned(),
        user_id: "u".to_owned(),
        conversation_id: None,
        project_root: h.project_root.clone(),
        state: CampaignState::Executing,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: None,
        gdd_sha256: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones: Vec::new(),
        current_milestone: 0.0,
        created_at: now,
        updated_at: now,
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: None,
        requirements_unreadable: None,
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState::default(),
    }))
}

/// `new CampaignManager({ storage, planner, taskManager, messenger, projectRoot, … })` with
/// none of the harness's collaborators and none of its delays.
fn without_delays(o: &mut CampaignManagerOptions) {
    o.retry_adoption_grace_ms = None;
    o.completed_settle_delay_ms = None;
    o.milestone_time_box_ms = None;
}

/// CampaignManager > a compile a dirty tree cannot bind is NOT MEASURED, never 'does not compile' (CMP-6) > the verdict says NOT MEASURED and carries no refusal
#[test]
fn the_verdict_says_not_measured_and_carries_no_refusal() {
    run_case(|h| async move {
        init_repo(&h.project_root);
        write(h.rel("Uncommitted.cs"), "class Uncommitted {}");
        let campaign = literal_campaign(&h, "c_dirty");
        h.set_planner(FakePlanner::bare(default_ladder()));
        let m = h.build(|o| {
            h.with_suite(o);
            green_compiler_with_receipt(&h, o);
            without_delays(o);
        });
        let verdict = m.measure_compile(Some(&campaign), Some("m1")).await;
        assert!(!verdict.ok);
        assert!(!verdict.ran);
        assert_eq!(verdict.refused, None);
        let detail = text_of(&verdict.detail).unwrap();
        assert!(detail.contains("NOT MEASURED"), "{detail}");
        assert!(detail.contains("commit"), "{detail}");
    });
}

/// CampaignManager > a compile a dirty tree cannot bind is NOT MEASURED, never 'does not compile' (CMP-6) > a mid-ladder sprint whose milestone commit failed is not bounced as a compile failure
#[test]
fn a_mid_ladder_sprint_whose_commit_failed_is_not_bounced_as_a_compile_failure() {
    run_case(|h| async move {
        init_repo(&h.project_root);
        // Every commit is rejected by a hook: the sprint's work stays in the tree.
        let hook = h.rel(".git/hooks/pre-commit");
        write(&hook, "#!/bin/sh\nexit 1\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        h.fresh("campaigns-dirty.db");
        h.set_planner(FakePlanner::auditing(&[]));
        h.build(|o| {
            h.with_suite(o);
            green_compiler_with_receipt(&h, o);
        })
        .attach_events();

        let id = h.start("# GDD").with(|c| c.id.clone());
        h.wait_submitted(1).await;
        write(h.rel("SprintA.cs"), "class SprintA {}");
        h.settle("sprint A done");
        h.wait_submitted(2).await;
        assert!(!h.tasks().prompt(1).contains("DOES NOT COMPILE"));
        let after = h.stored(&id).campaign;
        assert_eq!(after.current_milestone, 1.0); // the ladder moved on
        let detail = after.milestones[0]
            .evidence
            .compile_verdict
            .as_ref()
            .and_then(|v| v.detail.clone());
        assert!(
            detail
                .map(|d| d.to_string_lossy())
                .unwrap_or_default()
                .contains("NOT MEASURED")
        );
    });
}

// ---------------------------------------------------------------- its own project (CMP-7)

/// The same database and task manager, serving another project from the same directory.
fn manager_for(h: &Harness, root: &str) -> Rc<CampaignManager> {
    h.set_planner(FakePlanner::auditing(&[]));
    h.build(|o| o.project_root = root.to_owned())
}

fn other_root(h: &Harness) -> String {
    let root = format!("{}/other-game", h.dir.path());
    write(
        format!("{root}/docs/Other_GDD.md"),
        "# Other GDD\n\nA different game.",
    );
    root
}

/// CampaignManager > a campaign is only acted on by the manager of its own project (CMP-7) > boot resume and revival in project B never touch project A's campaign
#[test]
fn boot_resume_and_revival_in_project_b_never_touch_project_a() {
    run_case(|h| async move {
        let a = h.start("# GDD").with(|c| c.id.clone());
        h.wait_submitted(1).await;
        h.tasks().mark_terminal("task_1", TaskStatus::Failed, None); // died with the process
        let b = manager_for(&h, &other_root(&h));

        b.resume_active().await.unwrap();
        sleep(100.0).await;
        assert_eq!(h.submitted(), 1); // A's sprint was not resubmitted against B

        let mut failed = h.stored(&a);
        failed.campaign.state = CampaignState::Failed;
        h.save(&failed);
        assert!(
            !b.try_handle_revive("cli-local", &"kampanya devam".into(), None, None)
                .await
                .unwrap()
        );
        assert_eq!(state_of(&h, &a), CampaignState::Failed);
        assert_eq!(h.submitted(), 1);
    });
}

/// CampaignManager > a campaign is only acted on by the manager of its own project (CMP-7) > project A's active campaign on a shared chat does not block a campaign for project B
#[test]
fn project_as_active_campaign_does_not_block_one_for_project_b() {
    run_case(|h| async move {
        h.start("# GDD");
        h.wait_submitted(1).await;
        let root = other_root(&h);
        let b = manager_for(&h, &root);
        let consumed = b
            .try_handle_incoming(&message(
                "cli-local",
                "u1",
                "build the game from the GDD at docs/Other_GDD.md",
            ))
            .await
            .unwrap();
        assert!(consumed);
        h.wait_for(|| {
            h.storage()
                .list_active()
                .unwrap()
                .iter()
                .filter(|c| c.campaign.project_root == root)
                .count()
                == 1
        })
        .await;
    });
}

/// CampaignManager > a campaign is only acted on by the manager of its own project (CMP-7) > the same project spelled differently is still the same project
#[test]
fn the_same_project_spelled_differently_is_the_same_project() {
    run_case(|h| async move {
        let id = h.start("# GDD").with(|c| c.id.clone());
        h.wait_submitted(1).await;
        h.tasks().mark_terminal("task_1", TaskStatus::Failed, None);
        let same = manager_for(
            &h,
            &format!("{}{}", h.project_root, std::path::MAIN_SEPARATOR),
        );
        same.resume_active().await.unwrap();
        h.wait_submitted(2).await;
        assert_eq!(state_of(&h, &id), CampaignState::Executing);
    });
}

// ---------------------------------------------------------------- the suite run (CMP-8)

/// `managerWithSuite(runPlaymodeSuite, extra)`.
fn manager_with_suite(
    h: &Harness,
    suite: Option<RunPlaymodeSuite>,
    receipts_expected: Option<bool>,
) -> Rc<CampaignManager> {
    thread_local!(static DB: Cell<usize> = const { Cell::new(0) });
    DB.set(DB.get() + 1);
    h.fresh(&format!("campaigns-cmp8-{}.db", DB.get()));
    h.set_planner(FakePlanner::standard());
    let m = h.build(|o| {
        o.run_playmode_suite = suite;
        h.with_compile(o);
        h.with_builder(o);
        h.with_player(o);
        o.receipts_expected = receipts_expected;
    });
    m.attach_events();
    m
}

async fn reach_final_settle(h: &Harness) -> String {
    let id = h.start("# GDD").with(|c| c.id.clone());
    h.wait_submitted(1).await;
    h.settle("sprint A done");
    h.wait_submitted(2).await;
    h.settle("sprint B done");
    h.wait_submitted(3).await;
    // The worker leaves a fresh, stamped, green, unfiltered record.
    *h.settling.run_record.borrow_mut() = Some(GREEN_RECORD.to_owned());
    h.settle("green, shipping");
    id
}

fn record_path(root: &str) -> String {
    format!("{root}/Recordings/tests/playmode-last.json")
}

/// A green, unfiltered record of `total` tests that names no run.
fn unnamed_record(total: u32) -> String {
    format!(
        r#"{{"total":{total},"passed":{total},"failed":0,"skipped":0,"unfiltered":true,"measuredAt":"{}"}}"#,
        iso_now()
    )
}

/// CampaignManager > the final sprint's suite proof is a run the campaign makes itself (CMP-8) > a record the worker wrote is not delivery proof when the campaign runs no suite of its own
#[test]
fn a_record_the_worker_wrote_is_not_proof_when_the_campaign_runs_no_suite() {
    run_case(|h| async move {
        manager_with_suite(&h, None, None);
        let id = reach_final_settle(&h).await;
        h.wait_for(|| h.submitted() > 3).await;
        let after = h.stored(&id).campaign;
        assert_ne!(after.state, CampaignState::Done);
        assert_eq!(after.milestones[2].evidence.test_verdict, None);
        assert!(
            text_of(&after.milestones[2].evidence.suite_run_missing)
                .unwrap()
                .contains("no test verifier is configured")
        );
    });
}

/// CampaignManager > the final sprint's suite proof is a run the campaign makes itself (CMP-8) > a record the campaign's run did not stamp with its ticket's run id is not delivery proof
#[test]
fn a_record_not_stamped_with_the_tickets_run_id_is_not_proof() {
    run_case(|h| async move {
        let ran_with: Rc<RefCell<Vec<String>>> = Rc::default();
        // A producer that ran and left a green record naming no run.
        let seen = ran_with.clone();
        manager_with_suite(
            &h,
            Some(Rc::new(move |root, run_id| {
                seen.borrow_mut().push(run_id);
                write(record_path(&root), unnamed_record(42));
                Box::pin(async { Ok(None) })
            })),
            None,
        );
        let id = reach_final_settle(&h).await;
        h.wait_for(|| h.submitted() > 3).await;
        assert!(!ran_with.borrow().is_empty());
        let after = h.stored(&id).campaign;
        assert_ne!(after.state, CampaignState::Done);
        assert!(
            text_of(&after.milestones[2].evidence.suite_run_missing)
                .unwrap()
                .contains("run id the campaign issued")
        );
    });
}

/// CampaignManager > the final sprint's suite proof is a run the campaign makes itself (CMP-8) > the campaign's own run, stamped with its ticket, delivers — and the worker's record is removed first
#[test]
fn the_campaigns_own_run_delivers_and_the_workers_record_is_removed_first() {
    run_case(|h| async move {
        let saw: Rc<Cell<Option<bool>>> = Rc::default();
        let (seen, settling) = (saw.clone(), h.settling.clone());
        manager_with_suite(
            &h,
            Some(Rc::new(move |root, run_id| {
                seen.set(Some(Path::new(&record_path(&root)).exists()));
                if let Some(record) = settling.run_record.borrow().as_deref() {
                    write_run_record(&root, record, Some(&run_id));
                }
                Box::pin(async { Ok(None) })
            })),
            None,
        );
        let id = reach_final_settle(&h).await;
        h.wait_for(|| state_of(&h, &id) == CampaignState::Done)
            .await;
        assert_eq!(saw.get(), Some(false));
        assert_eq!(
            h.stored(&id).campaign.milestones[2]
                .evidence
                .test_verdict_unfiltered,
            Some(true)
        );
    });
}

/// CampaignManager > the final sprint's suite proof is a run the campaign makes itself (CMP-8) > an admitted receipt binds the record only when its counts are the record's
#[test]
fn an_admitted_receipt_binds_the_record_only_when_its_counts_are_the_records() {
    run_case(|h| async move {
        let campaign = literal_campaign(&h, "c_cmp8");
        let record_total: Rc<Cell<u32>> = Rc::new(Cell::new(42));
        let total = record_total.clone();
        let m = manager_with_suite(
            &h,
            Some(Rc::new(move |root, run_id| {
                write(record_path(&root), unnamed_record(total.get()));
                // What the producer measured, in its receipt; the record names no run.
                let receipt = format!(
                    r#"{{"schemaVersion":1,"runId":"{run_id}","kind":"playmode-suite","medium":"editor","revision":"","execution":{{"completed":true,"exitCode":0,"timedOut":false}},"payload":{{"result":"Passed","total":42,"passed":42,"failed":0,"skipped":0,"exceptions":0,"filter":null,"categories":null}}}}"#
                );
                Box::pin(async move {
                    Ok(Some(RunAnswer {
                        receipt: Some(receipt.as_str().into()),
                        detail: None,
                    }))
                })
            })),
            Some(true),
        );
        let bound = m.measure_delivery_suite(&campaign, "m_cmp8").await.unwrap();
        assert_eq!(bound.missing, None);
        assert_eq!(bound.run.green, Some(true));
        // A green record that is not the run the receipt describes is some other file.
        record_total.set(40);
        let other = m.measure_delivery_suite(&campaign, "m_cmp8").await.unwrap();
        assert!(!other.run.found);
        assert!(
            text_of(&other.missing)
                .unwrap()
                .contains("not the run the receipt describes")
        );
    });
}
