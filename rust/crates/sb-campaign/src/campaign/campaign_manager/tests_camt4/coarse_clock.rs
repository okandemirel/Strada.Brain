//! `src/campaign/campaign-fingerprint-coarse-clock.test.ts`, the cases that need the audit or
//! the whole manager: a rewrite inside one tick of the file system's clock moves no stamp. The
//! stamps every file reports are pinned, and the clock the walk reads is virtual.

use std::rc::Rc;

use sb_acceptance::campaign::model::{Campaign, CampaignState};

use super::super::fingerprint::{HASHED, OPENED, PINNED_STAMPS};
use super::{CampaignManager, Rig, advance, cell, gaps, js, matches, milestone, run_test, write};

const SECOND_NS: i128 = 1_000_000_000;

struct Project {
    rig: Rig,
    now_ns: i128,
}

fn project() -> Project {
    sb_rt::use_virtual_time();
    let rig = Rig::new("project");
    write(rig.path("Assets/Game.cs"), "class Game { int x = 1; }");
    PINNED_STAMPS.set((None, None));
    OPENED.set(0);
    let now_ns = sb_rt::date_now() as i128 * 1_000_000;
    Project { rig, now_ns }
}

fn stamp_all(ns: i128) {
    PINNED_STAMPS.set((Some(ns), Some(ns)));
}

fn rewrite_same_length(rig: &Rig) {
    write(rig.path("Assets/Game.cs"), "class Game { int x = 2; }");
}

/// An audit outlasts the settle window.
async fn outlast_the_window() {
    advance(10_000.0).await;
}

#[test]
fn a_same_length_rewrite_inside_one_tick_moves_the_fingerprint() {
    run_test(async {
        let p = project();
        // Every write until the tick ends carries this stamp.
        stamp_all(p.now_ns);
        let manager = p.rig.manager();
        let first = manager.project_fingerprint();
        assert!(matches(&first, "^fp:[0-9a-f]{64}$", ""), "{first}");
        // The same bytes are the same tree, so a fresh tree still binds a closure.
        assert_eq!(manager.project_fingerprint(), first);
        rewrite_same_length(&p.rig);
        assert_ne!(manager.project_fingerprint(), first);
    });
}

/// What the test's resolver does while it judges.
#[derive(Clone, Copy)]
enum During {
    Rewrite,
    RewriteAndOutlast,
    Outlast,
}

/// One coverage requirement, Req1, put to an audit whose resolver closes it after doing
/// `during`. Returns whether it was closed, and what stayed open.
async fn audit_closing_req1(p: &Project, during: During) -> (Option<bool>, Vec<String>, bool) {
    let rig = &p.rig;
    let project = rig.project.clone();
    rig.planner.set_resolve(move |requirements| {
        if matches!(during, During::Rewrite | During::RewriteAndOutlast) {
            write(
                format!("{project}/Assets/Game.cs"),
                "class Game { int x = 2; }",
            );
        }
        if matches!(during, During::RewriteAndOutlast | During::Outlast) {
            // The clock moves past the window while the model answers.
            sb_rt::pass_virtual_time(10_000);
        }
        gaps(requirements, &[], &[])
    });
    let manager = rig.manager();
    let mut campaign: Campaign = rig.campaign("c_fp_tick", CampaignState::Executing);
    campaign.gdd_text = Some(js("# GDD"));
    campaign.gdd_path = Some("docs/Game_GDD.md".into());
    campaign.milestones = vec![milestone(
        r#"{"id":"mcov1-0","title":"Req1","prompt":"p","status":"failed","attempts":1,"coverageGap":"Req1: absent"}"#,
    )];
    let held = cell(campaign);
    let result = manager.open_requirements(&held).await.unwrap();
    (
        held.with(|c| c.milestones[0].evidence.coverage_closed),
        result.open.iter().map(super::lossy).collect(),
        result.audit_failed.is_some(),
    )
}

#[test]
fn an_audit_across_a_same_length_rewrite_inside_one_tick_closes_nothing() {
    run_test(async {
        let p = project();
        stamp_all(p.now_ns);
        // The implementation changes while the audit is judging the old one.
        let (closed, open, _) = audit_closing_req1(&p, During::Rewrite).await;

        assert_ne!(closed, Some(true));
        assert_eq!(open, ["Req1: absent"]);
    });
}

#[test]
fn closes_nothing_either_when_the_audit_outlasts_the_settle_window() {
    run_test(async {
        let p = project();
        stamp_all(p.now_ns);
        let (closed, open, _) = audit_closing_req1(&p, During::RewriteAndOutlast).await;

        assert_ne!(closed, Some(true));
        assert_eq!(open, ["Req1: absent"]);
    });
}

#[test]
fn an_unchanged_fresh_tree_still_closes_when_the_audit_outlasts_the_settle_window() {
    run_test(async {
        let p = project();
        stamp_all(p.now_ns);
        let (closed, open, failed) = audit_closing_req1(&p, During::Outlast).await;

        assert_eq!(closed, Some(true));
        assert!(open.is_empty());
        assert!(!failed);
    });
}

#[test]
fn a_fresh_trees_fingerprint_holds_once_its_stamps_settle_unless_its_bytes_moved_first() {
    run_test(async {
        let p = project();
        stamp_all(p.now_ns);
        let manager: Rc<CampaignManager> = p.rig.manager();
        let fresh = manager.project_fingerprint();
        outlast_the_window().await;
        assert_eq!(manager.project_fingerprint(), fresh);
        // Once settled, the stamps vouch for the bytes read when they settled.
        OPENED.set(0);
        assert_eq!(manager.project_fingerprint(), fresh);
        assert_eq!(OPENED.get(), 0);

        // A second tree, fresh again as of now.
        let p = project();
        stamp_all(p.now_ns);
        let other = p.rig.manager();
        let before = other.project_fingerprint();
        rewrite_same_length(&p.rig);
        outlast_the_window().await;
        assert_ne!(other.project_fingerprint(), before);
    });
}

#[test]
fn a_tree_that_settled_before_the_walk_is_fingerprinted_by_its_stamps_alone() {
    run_test(async {
        let p = project();
        stamp_all(p.now_ns - 3600 * SECOND_NS);
        let manager = p.rig.manager();
        OPENED.set(0);
        let settled = manager.project_fingerprint();
        assert!(matches(&settled, "^fp:[0-9a-f]{64}$", ""));
        assert_eq!(manager.project_fingerprint(), settled);
        assert_eq!(OPENED.get(), 0);
        // A file whose ctime is fresh is read, whatever its mtime says.
        let old = PINNED_STAMPS.get().0;
        PINNED_STAMPS.set((old, Some(p.now_ns)));
        let copied = manager.project_fingerprint();
        assert_eq!(OPENED.get(), 1);
        rewrite_same_length(&p.rig);
        assert_ne!(manager.project_fingerprint(), copied);

        // The same on the file system's own stamps, the clock an hour past them.
        let p = project();
        PINNED_STAMPS.set((None, None));
        sb_rt::use_virtual_time();
        advance(3_600_000.0).await;
        let manager = p.rig.manager();
        HASHED.with(|h| h.borrow_mut().clear());
        let settled = manager.project_fingerprint();
        assert!(settled.starts_with("fp:"), "{settled}");
        assert_eq!(manager.project_fingerprint(), settled);
        let read = HASHED.with(|h| h.borrow().iter().any(|l| l.contains(":bytes=")));
        assert!(!read, "a settled file was read");
    });
}
