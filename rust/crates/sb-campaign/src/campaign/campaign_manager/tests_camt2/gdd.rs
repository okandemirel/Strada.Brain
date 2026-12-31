//! Lines 4833-5107: the approved design document has one version.

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::model::{Campaign, CampaignState};
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_providers::agents::review::codex_second_opinion::SecondOpinion;

use super::receipts::sha256;
use super::support::*;
use crate::campaign::campaign_manager::CampaignCell;

fn sha(text: &str) -> String {
    sha256(text)
}

fn drift_of(fx: &Fx, campaign: &CampaignCell) -> Option<String> {
    fx.manager().gdd_drift_of(campaign).unwrap()
}

fn stored_drift(fx: &Fx, id: &str) -> Option<String> {
    drift_of(fx, &CampaignCell::new(fx.get(id)))
}

fn text_of(fx: &Fx, campaign: &Campaign) -> Option<String> {
    fx.manager().gdd_text_of(Some(campaign)).map(|t| text(&t))
}

fn sha_of(fx: &Fx, id: &str) -> Option<String> {
    fx.get(id).gdd_sha256.clone()
}

fn id_of(campaign: &CampaignCell) -> String {
    campaign.with(|c| c.id.clone())
}

fn path_of(campaign: &CampaignCell) -> Option<String> {
    campaign.with(|c| c.gdd_path.clone())
}

fn is_drift(found: Option<String>) -> bool {
    found.is_some_and(|d| d.contains("is not the approved document"))
}

fn amend(fx: &Fx, id: &str) -> Option<String> {
    let amended = fx.manager().amend_approved_gdd(id).unwrap();
    amended.map(|a| a.hash)
}

fn awaiting(id: &str, chat: &str, root: &str, path: &str) -> Campaign {
    let mut c = campaign(id, chat, root);
    c.gdd_path = Some(path.into());
    c.state = CampaignState::AwaitingApproval;
    c.draft_attempts = 1.0;
    c
}

fn say(chat: &str, said: &str) -> IncomingMessage {
    let mut message = share("", "");
    message.chat_id = chat.to_owned();
    // The TypeScript message carries no user; the owner's is the one that answers alike.
    message.user_id = "u".to_owned();
    message.text = js(said);
    message.attachments = None;
    message
}

#[test]
fn intake_fixes_the_hash_an_edit_on_disk_is_a_named_drift_until_the_amendment_is_acknowledged() {
    case(async |fx| {
        let gdd = "# GDD\n\nThe game ships 3 levels.";
        write(&fx.path(&["docs", "Game_GDD.md"]), gdd);
        let campaign = fx.start_gdd_in("chat1", gdd, Some("docs/Game_GDD.md"));
        let id = id_of(&campaign);
        assert_eq!(campaign.with(|c| c.gdd_sha256.clone()), Some(sha(gdd)));
        assert_eq!(sha_of(&fx, &id), Some(sha(gdd)));
        assert_eq!(drift_of(&fx, &campaign), None);
        // Someone appends a section after approval.
        let longer = format!("{gdd}\n\n## Multiplayer\n\nFour players online.");
        write(&fx.path(&["docs", "Game_GDD.md"]), &longer);
        assert!(is_drift(drift_of(&fx, &campaign)));
        // The accessor reads the disk, never a silent choice between versions.
        let read = campaign.with(|c| text_of(&fx, c)).unwrap();
        assert!(read.contains("Multiplayer"));
        // An explicit amendment takes the file as approved again.
        assert_eq!(amend(&fx, &id), Some(sha(&longer)));
        assert_eq!(stored_drift(&fx, &id), None);
        fx.wait_submitted(1).await;
    });
}

#[test]
fn approval_freezes_the_document_on_disk_at_that_moment_an_intake_path_cannot_leave_the_project_amend_gdd_re_approves_by_hash()
 {
    case(async |fx| {
        // The text on disk when the person says yes is the approved one.
        let drafted = "# GDD\n\nDrafted: 2 levels.";
        write(&fx.path(&["docs", "Drafted_GDD.md"]), drafted);
        fx.save(
            &sb_acceptance::campaign::campaign_storage::StoredCampaign::from(awaiting(
                "c_await",
                "chat-approve",
                &fx.root,
                "docs/Drafted_GDD.md",
            )),
        );
        assert!(
            fx.manager()
                .try_handle_approval("chat-approve", &js("yes"), None)
                .await
                .unwrap()
        );
        assert_eq!(sha_of(&fx, "c_await"), Some(sha(drafted)));
        let grown = format!("{drafted}\n\n## Multiplayer");
        write(&fx.path(&["docs", "Drafted_GDD.md"]), &grown);
        assert!(is_drift(stored_drift(&fx, "c_await")));
        // The approval's planning pass persists its own copy of the campaign.
        wait!(fx.state("c_await") == CampaignState::Executing);
        // The amendment is a chat command, scoped to the chat's campaign.
        let amend_it = say("chat-approve", "amend gdd");
        assert!(fx.manager().try_handle_incoming(&amend_it).await.unwrap());
        assert_eq!(stored_drift(&fx, "c_await"), None);
        assert_eq!(sha_of(&fx, "c_await"), Some(sha(&grown)));
        // A path that leaves the project is not written; the text stands alone.
        let outside = fx.start_gdd_in(
            "chat-outside",
            "# GDD\n\nEscape.",
            Some("../escaped-gdd.md"),
        );
        assert!(!exists(&fx.path(&["..", "escaped-gdd.md"])));
        assert_eq!(path_of(&outside), None);
        assert_eq!(
            outside.with(|c| c.gdd_text.as_ref().map(text)).as_deref(),
            Some("# GDD\n\nEscape.")
        );
        // A leaf that is a symlink out of the project is not written through.
        let elsewhere = sb_replay::TempDir::new().unwrap();
        let victim = join(&[&elsewhere.path(), "victim.md"]);
        write(&victim, "untouched");
        symlink(&victim, &fx.path(&["docs", "Linked_GDD.md"]));
        let linked = fx.start_gdd_in(
            "chat-linked",
            "# GDD\n\nThrough the link.",
            Some("docs/Linked_GDD.md"),
        );
        assert_eq!(read(&victim), "untouched");
        assert_eq!(path_of(&linked), None);
        // A dangling symlink out of the project is not "missing".
        let absent = join(&[&elsewhere.path(), "absent-victim.md"]);
        symlink(&absent, &fx.path(&["docs", "Dangling_GDD.md"]));
        let dangling = fx.start_gdd_in(
            "chat-dangling",
            "# GDD\n\nThrough a dangling link.",
            Some("docs/Dangling_GDD.md"),
        );
        assert!(!exists(&absent));
        assert_eq!(path_of(&dangling), None);
        // A dangling link whose target is inside the project is legitimate.
        mkdirs(&fx.path(&["design"]));
        symlink(
            "../design/Inside_GDD.md",
            &fx.path(&["docs", "Inside_GDD.md"]),
        );
        let inside = fx.start_gdd_in(
            "chat-inside",
            "# GDD\n\nThrough a contained link.",
            Some("docs/Inside_GDD.md"),
        );
        assert_eq!(path_of(&inside).as_deref(), Some("docs/Inside_GDD.md"));
        assert_eq!(
            read(&fx.path(&["design", "Inside_GDD.md"])),
            "# GDD\n\nThrough a contained link."
        );
        // A chain of contained links is followed too.
        symlink(
            "../docs/Inside_GDD.md",
            &fx.path(&["design", "Chained_GDD.md"]),
        );
        let chained = fx.start_gdd_in(
            "chat-chained",
            "# GDD\n\nChained.",
            Some("design/Chained_GDD.md"),
        );
        assert_eq!(path_of(&chained).as_deref(), Some("design/Chained_GDD.md"));
        // A loop runs out of hops instead of spinning.
        symlink(
            &fx.path(&["docs", "LoopB_GDD.md"]),
            &fx.path(&["docs", "LoopA_GDD.md"]),
        );
        symlink(
            &fx.path(&["docs", "LoopA_GDD.md"]),
            &fx.path(&["docs", "LoopB_GDD.md"]),
        );
        let looped = fx.start_gdd_in("chat-loop", "# GDD\n\nLoop.", Some("docs/LoopA_GDD.md"));
        assert_eq!(path_of(&looped), None);
        // A folder whose name merely starts with dots is fine.
        mkdirs(&fx.path(&["..design"]));
        let dotted = fx.start_gdd_in("chat-dotted", "# GDD\n\nDotted.", Some("..design/GDD.md"));
        assert_eq!(path_of(&dotted).as_deref(), Some("..design/GDD.md"));
        assert_eq!(read(&fx.path(&["..design", "GDD.md"])), "# GDD\n\nDotted.");
        // The approval and the seven intakes each submit a sprint.
        fx.wait_submitted(8).await;
    });
}

#[test]
fn an_amendment_survives_a_stale_save_from_planning_and_a_row_with_nothing_to_approve_is_not_approved()
 {
    case(async |fx| {
        let gdd = "# GDD\n\nRevision one.";
        write(&fx.path(&["docs", "Rev_GDD.md"]), gdd);
        let campaign = fx.start_gdd_in("chat-rev", gdd, Some("docs/Rev_GDD.md"));
        let id = id_of(&campaign);
        wait!(fx.state(&id) == CampaignState::Executing);
        fx.wait_submitted(1).await;
        // A stale copy from before the amendment, saved afterwards, does not restore it.
        let stale = CampaignCell::new(fx.get(&id));
        let amended = format!("{gdd} Amended.");
        write(&fx.path(&["docs", "Rev_GDD.md"]), &amended);
        assert_eq!(amend(&fx, &id), Some(sha(&amended)));
        fx.manager().persist(&stale, false).unwrap();
        assert_eq!(sha_of(&fx, &id), Some(sha(&amended)));
        assert_eq!(fx.get(&id).gdd_text.as_ref().map(text), Some(amended));
        // Nothing to approve: the gate stays.
        fx.save(
            &sb_acceptance::campaign::campaign_storage::StoredCampaign::from(awaiting(
                "c_empty",
                "chat-empty",
                &fx.root,
                "docs/Missing_GDD.md",
            )),
        );
        assert!(
            fx.manager()
                .try_handle_approval("chat-empty", &js("yes"), None)
                .await
                .unwrap()
        );
        assert_eq!(fx.state("c_empty"), CampaignState::AwaitingApproval);
        assert_eq!(sha_of(&fx, "c_empty"), None);
    });
}

#[test]
fn a_row_from_before_the_hash_takes_the_text_it_holds_as_approved_and_a_text_only_intake_cannot_drift()
 {
    case(async |fx| {
        let gdd = "# GDD\n\nThe game ships 2 levels.";
        write(&fx.path(&["docs", "Old_GDD.md"]), gdd);
        let started = fx.start_gdd_in("chat1", gdd, Some("docs/Old_GDD.md"));
        let id = id_of(&started);
        fx.wait_submitted(1).await;
        let mut old = fx.get(&id);
        old.campaign.gdd_sha256 = None;
        let old = CampaignCell::new(old);
        assert_eq!(drift_of(&fx, &old), None);
        assert_eq!(old.with(|c| c.gdd_sha256.clone()), Some(sha(gdd)));
        assert_eq!(sha_of(&fx, &id), Some(sha(gdd)));
        // A drift after the migration is still seen.
        write(&fx.path(&["docs", "Old_GDD.md"]), &format!("{gdd} Edited."));
        assert!(is_drift(drift_of(&fx, &old)));
        // No file: nothing to drift from; the intake text is the document.
        let text_only = fx.start_gdd_in("chat1", "# GDD\n\nText only.", None);
        assert_eq!(
            text_only.with(|c| c.gdd_sha256.clone()),
            Some(sha("# GDD\n\nText only."))
        );
        assert_eq!(drift_of(&fx, &text_only), None);
        assert_eq!(
            text_only.with(|c| text_of(&fx, c)).as_deref(),
            Some("# GDD\n\nText only.")
        );
        fx.wait_submitted(2).await;
    });
}

fn supplied_space() -> String {
    format!(
        "# Space GDD\n\n{}",
        "Pilot a ship through three asteroid fields; the game ships 3 levels. ".repeat(4)
    )
}

fn first_active(fx: &Fx) -> sb_acceptance::campaign::campaign_storage::StoredCampaign {
    fx.storage().list_active().unwrap().swap_remove(0)
}

fn drift_of_stored(
    fx: &Fx,
    stored: &sb_acceptance::campaign::campaign_storage::StoredCampaign,
) -> Option<String> {
    drift_of(fx, &CampaignCell::new(fx.get(&stored.id)))
}

#[test]
fn a_shared_gdd_that_could_not_be_saved_is_never_given_another_documents_path_nor_written_outside_the_project()
 {
    case(async |fx| {
        let supplied = supplied_space();
        // 1. The save fails (a folder squats on docs/Space_GDD.md); docs/ holds another
        //    game's document.
        mkdirs(&fx.path(&["docs", "Space_GDD.md"]));
        let other_game = read(&fx.path(&["docs", "Game_GDD.md"]));
        let msg = share("Space_GDD.md", &supplied);
        assert!(fx.manager().try_handle_incoming(&msg).await.unwrap());
        fx.wait_submitted(1).await;
        let mut first = first_active(&fx);
        assert_ne!(first.gdd_path.as_deref(), Some("docs/Game_GDD.md"));
        assert_eq!(text_of(&fx, &first).as_ref(), Some(&supplied));
        assert_eq!(drift_of_stored(&fx, &first), None);
        assert_eq!(read(&fx.path(&["docs", "Game_GDD.md"])), other_game);
        // Whatever path it holds, the file there is the shared document.
        if let Some(path) = first.gdd_path.clone() {
            assert_eq!(read(&fx.path(&[&path])), supplied);
        }
        first.campaign.state = CampaignState::Cancelled;
        fx.save(&first);

        // 2. docs/ is a link out of the project: nothing is written there.
        let elsewhere = sb_replay::TempDir::new().unwrap();
        let outside = join(&[&elsewhere.path(), "outside-docs"]);
        mkdirs(&outside);
        remove_tree(&fx.path(&["docs"]));
        symlink(&outside, &fx.path(&["docs"]));
        assert!(fx.manager().try_handle_incoming(&msg).await.unwrap());
        fx.wait_submitted(2).await;
        let second = first_active(&fx);
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert_eq!(second.gdd_path, None);
        assert_eq!(text_of(&fx, &second).as_ref(), Some(&supplied));
        assert_eq!(drift_of_stored(&fx, &second), None);
    });
}

fn text_only_row(fx: &Fx, gdd: &str) -> Campaign {
    let mut c = campaign("c_text_only", "chat-text-only", &fx.root);
    c.user_id = "u1".into();
    c.gdd_text = Some(js(gdd));
    c
}

fn schedule(title: &str, rows: &str) -> String {
    format!("# {title}\n\n## Varieties by year\n\n| Year | Variety | Note |\n|---|---|---|\n{rows}")
}

#[test]
fn the_deliverys_element_schedule_is_the_campaigns_own_never_the_largest_document_in_docs() {
    case(async |fx| {
        // docs/ holds another game's GDD whose schedule this game never had.
        write(
            &fx.path(&["docs", "Game_GDD.md"]),
            &schedule("Other GDD", "| Y6 | Medlar | late frost |\n"),
        );
        mkdirs(&fx.path(&["Assets", "Scripts"]));
        write(
            &fx.path(&["Assets", "Scripts", "Quince.cs"]),
            "public class Quince {}",
        );
        let measure = |gdd: String| {
            let row = text_only_row(&fx, &gdd);
            let found = fx.manager().measure_delivery_structure(&row).unwrap();
            let lines: Vec<String> = found.lines.iter().map(text).collect();
            (found.refusal.unwrap_or_default(), lines.join("\n"))
        };
        let (refusal, lines) = measure(schedule("Quince GDD", "| Y1 | Quince | hardy |\n"));
        assert!(!format!("{refusal}\n{lines}").contains("Medlar"));
        assert!(lines.contains("all 1 scheduled element(s) have a trace in code"));
        // The campaign's own schedule is still held against the code.
        let (missing, _) = measure(schedule("Damson GDD", "| Y4 | Damson | shade |\n"));
        assert!(missing.contains("Y4 Damson"));
        assert!(!missing.contains("Medlar"));
    });
}

#[test]
fn a_docs_gdd_md_that_holds_another_document_is_never_adopted_as_the_campaigns_path() {
    case(async |fx| {
        let supplied = supplied_space();
        let another = "# Farm GDD\n\nGrow carrots across 12 seasons.";
        write(&fx.path(&["docs", "GDD.md"]), another);
        // The save fails: a folder squats on docs/Space_GDD.md.
        mkdirs(&fx.path(&["docs", "Space_GDD.md"]));
        let msg = share("Space_GDD.md", &supplied);
        assert!(fx.manager().try_handle_incoming(&msg).await.unwrap());
        fx.wait_submitted(1).await;
        let campaign = first_active(&fx);
        assert_eq!(campaign.gdd_path, None);
        assert_eq!(read(&fx.path(&["docs", "GDD.md"])), another);
        assert_eq!(text_of(&fx, &campaign), Some(supplied));
    });
}

#[test]
fn a_named_path_whose_write_fails_is_not_kept_the_row_is_text_only() {
    case(async |fx| {
        let gdd = "# GDD\n\nSquatted: the game ships 2 levels.";
        mkdirs(&fx.path(&["docs", "Squat_GDD.md"]));
        let campaign = fx.start_gdd_in("chat1", gdd, Some("docs/Squat_GDD.md"));
        assert_eq!(path_of(&campaign), None);
        assert_eq!(
            campaign.with(|c| c.gdd_text.as_ref().map(text)).as_deref(),
            Some(gdd)
        );
        // Whatever planning adopts afterwards holds this text.
        fx.wait_submitted(1).await;
        if let Some(path) = fx.get(&id_of(&campaign)).gdd_path.clone() {
            assert_eq!(read(&fx.path(&[&path])), gdd);
        }
    });
}

#[test]
fn a_gap_sprint_carries_the_gdds_own_words_instead_of_sending_the_worker_to_look_for_a_file() {
    case(async |fx| {
        let fact = "The thruster fires every 3 seconds and costs 7 fuel.";
        let gdd = format!("# Space GDD\n\n## Thruster\n\n{fact}");
        let sprint = |row: &Campaign| {
            let built = fx
                .manager()
                .gap_sprint(row, 1.0, 0, &js("Thruster: absent"))
                .unwrap();
            text(&built.spec.prompt)
        };
        let quoted = sprint(&text_only_row(&fx, &gdd));
        assert!(quoted.contains(fact));
        assert!(quoted.contains("not saved in the project"));
        // A document too large to quote whole: the passages about the item travel.
        let lore: Vec<String> = (0..3000)
            .map(|i| format!("Lore paragraph {i}: the kingdom's history, told at length."))
            .collect();
        let lore = lore.join("\n\n");
        let big = format!("# Space GDD\n\n{lore}\n\n## Thruster\n\n{fact}\n\n{lore}");
        let big_sprint = sprint(&text_only_row(&fx, &big));
        assert!(big_sprint.contains(fact));
        assert!(big_sprint.encode_utf16().count() < big.encode_utf16().count() / 4);
        // A campaign whose document is in the project is still pointed at it.
        let mut on_disk = text_only_row(&fx, &gdd);
        on_disk.gdd_path = Some("docs/Game_GDD.md".into());
        let pointed = sprint(&on_disk);
        assert!(pointed.contains("docs/Game_GDD.md"));
        assert!(!pointed.contains("costs 7 fuel"));
    });
}

#[test]
fn the_independent_reviewer_is_handed_the_gdds_text_not_unknown_path_read_it() {
    case(async |fx| {
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let into = seen.clone();
        let mut options = fx.options(Planner::new());
        options.independent_reviewer = Some(Rc::new(move |_root, prompt| {
            into.borrow_mut().push(text(&prompt));
            Box::pin(async {
                Ok(SecondOpinion {
                    ok: true,
                    model: "fake-astra".into(),
                    text: js("VERDICT: DELIVERABLE"),
                    ms: 1.0,
                    error: None,
                })
            })
        }));
        let manager = fx.build(options);
        let row = text_only_row(
            &fx,
            "# Space GDD\n\nPilot a ship through three asteroid fields.",
        );
        fx.save(&row.clone().into());
        manager.gather_independent_review(&cell(row)).await.unwrap();
        let seen = seen.borrow();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].contains("(unknown path)"));
        assert!(seen[0].contains("Pilot a ship through three asteroid fields."));
        assert!(seen[0].contains("not saved in this project"));
    });
}
