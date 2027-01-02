//! "the final milestone (scope gate on, W09)" and "partial delivery (scope gate on, W09)".

use std::cell::Cell;
use std::collections::HashSet;

use sb_acceptance::campaign::campaign_storage::codec::decode_milestone;
use sb_acceptance::campaign::model::{CampaignMilestone, CampaignState, MilestoneStatus};
use sb_acceptance::campaign::scope_types::ParkedRecord;

use super::*;

/// Spend the final milestone's delivery bounces so the gate decides on this settle.
pub(super) fn at_the_gate(h: &Harness, id: &str, scope_bounces: Option<f64>) {
    h.change(id, |c| {
        let at = c.current_milestone as usize;
        let budgets = &mut c.milestones[at].budgets;
        budgets.delivery_verification_bounces = Some(2.0);
        budgets.scene_hygiene_bounces = Some(2.0);
        budgets.visual_mismatch_bounces = Some(1.0);
        if scope_bounces.is_some() {
            budgets.scope_bounces = scope_bounces;
        }
    });
}

/// Starts the one-rung ladder, spends its bounces and completes the sprint; the stopped
/// campaign.
async fn decided_at_the_gate(h: &Harness) -> StoredCampaign {
    let id = h.start().await.id.clone();
    at_the_gate(h, &id, None);
    h.complete(Done::default());
    h.in_state(&id, CampaignState::Failed).await;
    h.get(&id)
}

fn owned_revisions(campaign: &StoredCampaign) -> Vec<String> {
    let rows = &campaign.requirements.as_ref().unwrap().rows;
    rows.iter()
        .filter(|r| r.owner.as_deref() == Some("m1"))
        .map(|r| r.last.as_ref().unwrap().revision.clone())
        .collect()
}

const UNCLOSED: &str = "GDD requirement(s) no sprint closed";
const NOT_DELIVERED: &str = "NOT DELIVERED|delivery proofs still missing";

#[test]
fn results_are_bound_to_the_revision_the_gate_s_closure_reads_and_no_system_commit_lands_between_the_run_and_the_gate()
 {
    sb_rt::run(async {
        let h = Build::on().one_rung().harness();
        let c = decided_at_the_gate(&h).await;
        let m1 = &c.milestones[0];
        assert!(verdict(m1).green);
        assert_eq!(m1.status, MilestoneStatus::Green);
        let head = h.head();
        let revisions = owned_revisions(&c);
        assert!(!revisions.is_empty());
        assert!(revisions.iter().all(|r| *r == head));
        // Every row passed on the revision the closure reads: none is held as unclosed.
        assert!(!proofs(m1).contains(UNCLOSED));
        assert!(!proofs(m1).contains("GDD row(s) not passing"));
        assert!(matches(&last_error(&c), NOT_DELIVERED));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_check_the_system_repairs_at_the_final_milestone_is_its_own_commit_and_the_gate_does_not_read_it_as_the_tree_moving_under_its_proofs()
 {
    sb_rt::run(async {
        let h = Build::on()
            .one_rung()
            .unregistered_until_regenerated()
            .harness();
        let c = decided_at_the_gate(&h).await;
        let m1 = &c.milestones[0];
        // The repair landed between the gate's first read and its last.
        assert_eq!(h.author.regenerated.borrow().len(), 1);
        assert_eq!(
            h.git_log()
                .matches("campaign: acceptance checks for m1 (system-owned)")
                .count(),
            2
        );
        assert!(verdict(m1).green);
        let proofs = proofs(m1);
        assert!(!proofs.contains("the project changed while its proofs were being read"));
        assert!(!proofs.contains(UNCLOSED));
        let kinds = m1
            .evidence
            .delivery_failure_kinds
            .clone()
            .unwrap_or_default();
        assert!(!kinds.iter().any(|k| k == "treeMoved"));
        let head = h.head();
        let revisions = owned_revisions(&c);
        assert!(!revisions.is_empty());
        assert!(revisions.iter().all(|r| *r == head));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn while_a_publication_that_lands_in_the_same_window_is_still_the_tree_moving_under_the_proofs() {
    sb_rt::run(async {
        let published = Rc::new(Cell::new(false));
        let flag = published.clone();
        let h = Build::on()
            .one_rung()
            .unregistered_until_regenerated()
            .harness_with(move |options, root| {
                let root = root.to_owned();
                // A worker's lease publishes into the project while the compile is read.
                options.verify_compile = Some(Rc::new(move |_, _| {
                    if !flag.replace(true) {
                        write(
                            format!("{root}/Assets/Game/Late.cs"),
                            "public class Late {}\n",
                        );
                        git(&root, &["add", "-A", "--", "Assets/Game"]);
                        git(&root, &["commit", "-qm", "worker: late publication"]);
                    }
                    Box::pin(async { Ok(compiles()) })
                }));
            });
        let c = decided_at_the_gate(&h).await;
        assert!(published.get());
        assert_eq!(h.author.regenerated.borrow().len(), 1);
        assert!(
            proofs(&c.milestones[0])
                .contains("the project changed while its proofs were being read")
        );
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_project_without_git_binds_results_to_its_content_fingerprint_the_revision_closure_reads_there_so_passing_rows_close()
 {
    sb_rt::run(async {
        let mut build = Build::on().one_rung();
        build.git = false;
        let h = build.harness();
        let c = decided_at_the_gate(&h).await;
        let m1 = &c.milestones[0];
        assert!(verdict(m1).green);
        let revisions: HashSet<String> = owned_revisions(&c).into_iter().collect();
        assert_eq!(revisions.len(), 1);
        assert!(!revisions.iter().next().unwrap().trim().is_empty());
        assert!(!proofs(m1).contains(UNCLOSED));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_park_at_the_last_milestone_falls_through_to_the_delivery_gate_which_names_the_failing_rows() {
    sb_rt::run(async {
        let h = Build::on()
            .one_rung()
            .failing(|label| label == "EF-2")
            .harness();
        let id = h.start().await.id.clone();
        let rid = by_label(&h.get(&id), "EF-2").rid;
        // The milestone's scope bounces are spent, and so is the row's repair budget.
        let spent = |n: u32| -> CampaignMilestone {
            decode_milestone(
                &sb_js::json::parse(&format!(
                    r#"{{"id":"mcov{n}-{n}","title":"Coverage completion {n}.1 — boarding","prompt":"- EF-2","status":"failed","attempts":2,"requirementIds":["{rid}"]}}"#
                ))
                .unwrap(),
            )
        };
        h.change(&id, |c| {
            c.milestones.insert(0, spent(1));
            c.milestones.insert(1, spent(2));
            c.current_milestone = 2.0;
        });
        at_the_gate(&h, &id, Some(2.0));
        h.complete(Done::default());
        h.in_state(&id, CampaignState::Failed).await;
        let c = h.get(&id);
        let m1 = &c.milestones[2];
        assert_eq!(
            m1.evidence.parked.as_ref().map(|p| p.queued.clone()),
            Some(vec![rid.clone()])
        );
        assert_eq!(m1.status, MilestoneStatus::Failed);
        let proofs = proofs(m1);
        assert!(
            matches(&proofs, r"1 GDD row\(s\) not passing on [0-9a-f]{8}: EF-2"),
            "{proofs}"
        );
        let kinds = m1.evidence.delivery_failure_kinds.clone().unwrap_or_default();
        assert!(kinds.iter().any(|k| k == "scopeRowsFailing"));
        assert!(matches(&last_error(&c), NOT_DELIVERED));
        h.end().await;
    })
    .unwrap();
}

#[test]
fn a_parked_milestone_counts_as_settled_a_spent_coverage_sprint_leads_to_the_final_proof_sprint_not_a_stop()
 {
    sb_rt::run(async {
        let h = Build::on().harness();
        let id = h.start().await.id.clone();
        h.tasks.mark_terminal("task_mcov", TaskStatus::Executing);
        h.tasks.set_created_at("task_mcov", sb_rt::date_now());
        h.change(&id, |c| {
            c.milestones[0].status = MilestoneStatus::Failed;
            c.milestones[0].budgets.attempts = 2.0;
            c.milestones[0].evidence.parked = Some(ParkedRecord {
                at_ms: sb_rt::date_now(),
                reasons: Vec::new(),
                queued: Vec::new(),
            });
            c.milestones[1].status = MilestoneStatus::Green;
            c.milestones[2].status = MilestoneStatus::Green;
            c.milestones.push(decode_milestone(
                &sb_js::json::parse(
                    r#"{"id":"mcov1","title":"Coverage completion 1.1 — dock menu","prompt":"- The dock menu must show a Launch button.","status":"running","attempts":2,"taskId":"task_mcov"}"#,
                )
                .unwrap(),
            ));
            c.current_milestone = 3.0;
            c.delivery.pending_coverage_gaps = None;
        });
        h.complete(Done::failed(
            "still no Launch button",
            TerminalKey::MaxStepsReached,
        ));
        h.submitted(2).await;
        let now = h.get(&id);
        assert_eq!(now.state, CampaignState::Executing);
        let last = now.milestones.last().unwrap();
        assert!(last.spec.id.starts_with("mfinal"), "{}", last.spec.id);
        assert_eq!(now.current_milestone, (now.milestones.len() - 1) as f64);
        assert!(h.tasks.prompt(1).contains("FINAL DELIVERY PROOFS"));
        h.end().await;
    })
    .unwrap();
}
