//! `src/campaign/campaign-design-doc.test.ts`.

use sb_acceptance::campaign::model::{Campaign, CampaignState};

use super::{Rig, js, run_test, write};

fn campaign(rig: &Rig, id: &str, extra: impl FnOnce(&mut Campaign)) {
    let mut campaign = rig.campaign(id, CampaignState::Executing);
    extra(&mut campaign);
    rig.save(&campaign);
}

fn doc(rig: &Rig, id: &str) -> (Option<String>, Option<String>) {
    let doc = rig.manager().design_doc_of(id).unwrap();
    (doc.text, doc.path)
}

#[test]
fn is_the_intake_text_for_a_campaign_whose_gdd_never_reached_the_project() {
    run_test(async {
        let rig = Rig::new("");
        write(rig.path("docs/Other_GDD.md"), "# Another game\n");
        campaign(&rig, "cmp_text", |c| c.gdd_text = Some(js("# This game\n")));

        assert_eq!(doc(&rig, "cmp_text"), (Some("# This game\n".into()), None));
    });
}

#[test]
fn is_the_document_on_disk_for_a_campaign_that_has_one() {
    run_test(async {
        let rig = Rig::new("");
        write(rig.path("docs/Game_GDD.md"), "# This game, as amended\n");
        campaign(&rig, "cmp_path", |c| {
            c.gdd_path = Some("docs/Game_GDD.md".into());
            c.gdd_text = Some(js("# This game\n"));
        });

        // Named with its file, so a run's asks can say where the design is (review gdd-W10).
        assert_eq!(
            doc(&rig, "cmp_path"),
            (
                Some("# This game, as amended\n".into()),
                Some("docs/Game_GDD.md".into())
            )
        );
    });
}

#[test]
fn names_no_file_when_the_file_cannot_be_read_and_the_intake_text_stands_in() {
    run_test(async {
        let rig = Rig::new("");
        campaign(&rig, "cmp_gone", |c| {
            c.gdd_path = Some("docs/Gone_GDD.md".into());
            c.gdd_text = Some(js("# This game\n"));
        });

        assert_eq!(doc(&rig, "cmp_gone"), (Some("# This game\n".into()), None));
    });
}

#[test]
fn holds_no_text_for_a_campaign_that_carries_none_or_one_it_does_not_know() {
    run_test(async {
        let rig = Rig::new("");
        campaign(&rig, "cmp_none", |_| {});

        assert_eq!(doc(&rig, "cmp_none"), (None, None));
        assert_eq!(doc(&rig, "cmp_unknown"), (None, None));
    });
}
