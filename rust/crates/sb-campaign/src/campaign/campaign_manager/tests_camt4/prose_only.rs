//! `src/campaign/prose-only.test.ts`: a sprint that commits only prose did not build what it
//! was asked to build.

use std::process::{Command, Stdio};

use sb_rt::date_now;

use crate::campaign::campaign_manager::transition::{OWNERSHIP_LEDGER_LIMIT, remember_owned_task};
use crate::campaign::delivery_failure_kinds::{DeliveryFailureFlags, delivery_failure_kinds};

use super::{CampaignManager, Rig, milestone, run_test, write};

fn git(rig: &Rig, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(&rig.project)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn repo() -> Rig {
    let rig = Rig::new("project");
    git(&rig, &["init", "-q"]);
    git(&rig, &["config", "user.email", "t@t"]);
    git(&rig, &["config", "user.name", "t"]);
    rig
}

fn commit(rig: &Rig, rel: &str) {
    write(rig.path(rel), "x");
    git(rig, &["add", "-A"]);
    git(rig, &["commit", "-qm", &format!("add {rel}")]);
}

fn judge(rig: &Rig) -> bool {
    let manager = CampaignManager::new(rig.options());
    let mut sprint = milestone(r#"{"id":"m1","title":"t","prompt":"p","status":"pending"}"#);
    sprint.evidence.started_at_ms = Some(date_now() - 3_600_000.0);
    manager.changed_only_prose(&sprint)
}

#[test]
fn flags_a_sprint_whose_only_commits_are_docs() {
    let rig = repo();
    commit(&rig, "docs/Retrospective.md");
    commit(&rig, "docs/ReleaseNotes.md");
    assert!(judge(&rig));
}

#[test]
fn passes_a_sprint_that_touched_code_or_a_scene() {
    let rig = repo();
    commit(&rig, "docs/Notes.md");
    commit(&rig, "Assets/Scripts/Weather/RainEmitter.cs");
    assert!(!judge(&rig));
}

#[test]
fn leaves_an_empty_sprint_to_the_no_work_gate() {
    assert!(!judge(&repo()));
}

#[test]
fn is_false_on_a_clean_checkout_true_with_uncommitted_work_and_true_where_git_cannot_answer() {
    run_test(async {
        async fn dirty(rig: &Rig) -> bool {
            CampaignManager::new(rig.options())
                .project_is_dirty_async()
                .await
        }
        let rig = repo();
        commit(&rig, "Assets/Boss.cs");
        assert!(!dirty(&rig).await);
        // What the run writes is not the build's input.
        write(rig.path("Recordings/run/playthrough.json"), "{}");
        write(rig.path(".strada/lease.json"), "{}");
        assert!(!dirty(&rig).await);
        write(rig.path("Assets/Boss.cs"), "edited");
        assert!(dirty(&rig).await);

        let untracked = repo();
        commit(&untracked, "Assets/A.cs");
        write(untracked.path("Assets/New.unity"), "x");
        assert!(dirty(&untracked).await);

        // Not a git tree at all: unknown, so nothing may be cached against it.
        assert!(dirty(&Rig::new("project")).await);
    });
}

fn none() -> DeliveryFailureFlags {
    DeliveryFailureFlags::default()
}

#[test]
fn names_the_gates_that_failed_and_nothing_a_sentence_can_change() {
    let kinds = |f: DeliveryFailureFlags| delivery_failure_kinds(f);
    assert!(kinds(none()).is_empty());
    assert_eq!(
        kinds(DeliveryFailureFlags {
            tests_not_run: true,
            ..none()
        }),
        ["testsNotRun"]
    );
    assert_eq!(
        kinds(DeliveryFailureFlags {
            compile_broken: true,
            player_missing: true,
            ..none()
        }),
        kinds(DeliveryFailureFlags {
            player_missing: true,
            compile_broken: true,
            ..none()
        })
    );
    assert_ne!(
        kinds(DeliveryFailureFlags {
            playthrough_refused: true,
            ..none()
        }),
        kinds(DeliveryFailureFlags {
            playthrough_missing: true,
            ..none()
        })
    );
    assert_eq!(
        kinds(DeliveryFailureFlags {
            structure_refused: true,
            ..none()
        }),
        ["structureRefused"]
    );
    assert_eq!(
        kinds(DeliveryFailureFlags {
            queued_gaps: true,
            ..none()
        }),
        ["queuedGaps"]
    );
    assert_eq!(
        kinds(DeliveryFailureFlags {
            target_unbuilt: true,
            ..none()
        }),
        ["targetUnbuilt"]
    );
}

#[test]
fn different_play_through_defects_are_different_work() {
    let refused_to_start = delivery_failure_kinds(DeliveryFailureFlags {
        playthrough_missing: true,
        playthrough_undriveable: true,
        ..none()
    });
    let no_frames = delivery_failure_kinds(DeliveryFailureFlags {
        playthrough_missing: true,
        playthrough_refused: true,
        playthrough_no_frames: true,
        ..none()
    });
    let no_actions = delivery_failure_kinds(DeliveryFailureFlags {
        playthrough_missing: true,
        playthrough_refused: true,
        playthrough_no_actions: true,
        ..none()
    });
    assert_ne!(refused_to_start, no_frames);
    assert_ne!(no_frames, no_actions);
    assert!(refused_to_start.contains(&"playthroughUndriveable"));
}

#[test]
fn an_ownership_ledger_keeps_the_earliest_roots_as_well_as_the_newest_tasks() {
    let mut sprint =
        milestone(r#"{"id":"m1","title":"t","prompt":"p","status":"pending","attempts":0}"#);
    // A milestone resubmitted eighty times keeps every root.
    for i in 0..80 {
        remember_owned_task(&mut sprint, &format!("task_{i}"));
    }
    assert_eq!(sprint.evidence.task_ids.as_ref().unwrap().len(), 80);

    // Past the bound the oldest entries still survive.
    for i in 80..OWNERSHIP_LEDGER_LIMIT + 40 {
        remember_owned_task(&mut sprint, &format!("task_{i}"));
    }
    let owned = sprint.evidence.task_ids.clone().unwrap();
    assert!(owned.contains(&"task_0".to_owned()));
    assert!(owned.contains(&format!("task_{}", OWNERSHIP_LEDGER_LIMIT + 39)));
    assert!(owned.len() <= OWNERSHIP_LEDGER_LIMIT);
    // And it never records the same task twice.
    remember_owned_task(&mut sprint, "task_0");
    assert_eq!(sprint.evidence.task_ids, Some(owned));
}
