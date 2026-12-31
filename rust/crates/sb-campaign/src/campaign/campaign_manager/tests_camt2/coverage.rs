//! Lines 4400-4650: which requirements are still open, and the tree a closure is bound to.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_acceptance::campaign::model::{Campaign, CampaignMilestone, MilestoneStatus};
use sb_replay::TempDir;

use super::support::*;
use crate::campaign::campaign_manager::CampaignCell;
use crate::campaign::campaign_manager::manager::CampaignManager;

type Seen = Rc<RefCell<Vec<Vec<String>>>>;

/// A campaign on the fixture's design with these rows.
fn rows(id: &str, root: &str, milestones: Vec<CampaignMilestone>) -> Campaign {
    let mut c = campaign(id, "chat1", root);
    c.gdd_text = Some(js("# GDD"));
    c.gdd_path = Some("docs/Game_GDD.md".into());
    c.milestones = milestones;
    c
}

fn gap_rows(n: usize, status: MilestoneStatus, attempts: f64) -> Vec<CampaignMilestone> {
    (0..n)
        .map(|i| {
            let mut m = milestone(
                &format!("mcov1-{i}"),
                &format!("Req{}", i + 1),
                "p",
                status,
                attempts,
            );
            m.spec.coverage_gap = Some(js(&format!("Req{}: absent", i + 1)));
            m
        })
        .collect()
}

async fn open(manager: &CampaignManager, campaign: &CampaignCell) -> Vec<String> {
    let found = manager.open_requirements(campaign).await.unwrap();
    found.open.iter().map(text).collect()
}

fn flat(seen: &Seen) -> Vec<String> {
    seen.borrow().iter().flatten().cloned().collect()
}

#[test]
fn asks_the_requirements_it_has_not_judged_yet() {
    case(async |fx| {
        let seen: Seen = Rc::default();
        let into = seen.clone();
        fx.planner.set_resolve(move |reqs| {
            let asked: Vec<String> = reqs.iter().take(30).cloned().collect();
            into.borrow_mut().push(asked.clone());
            gaps(&[], &asked, &[])
        });
        let mut row = rows(
            "c_rotate",
            &fx.root,
            gap_rows(31, MilestoneStatus::Failed, 2.0),
        );
        for m in &mut row.milestones {
            m.spec.from_audit = Some(true);
        }
        let campaign = cell(row);
        open(&fx.manager(), &campaign).await;
        open(&fx.manager(), &campaign).await;

        let ever: HashSet<String> = flat(&seen).into_iter().collect();
        assert_eq!(seen.borrow()[0].len(), 30);
        // The second pass reaches the one the first could not.
        assert_eq!(ever.len(), 31);
        assert!(ever.contains("Req31: absent"));
    });
}

#[test]
fn a_legacy_green_repair_with_no_coveragegap_and_no_audit_mark_is_still_an_obligation() {
    case(async |fx| {
        let seen: Seen = Rc::default();
        let into = seen.clone();
        fx.planner.set_resolve(move |reqs| {
            into.borrow_mut().push(reqs.to_vec());
            gaps(&[], reqs, &[])
        });
        let campaign = cell(rows(
            "c_legacy",
            &fx.root,
            vec![milestone(
                "mcov1",
                "Coverage completion 1.1 — Save progress across restarts: no milestone i",
                "The audit found this undelivered:\r\n- Save progress across restarts: no milestone implemented it\r\n\r\nImplement it.",
                MilestoneStatus::Green,
                1.0,
            )],
        ));
        let result = open(&fx.manager(), &campaign).await;
        let wanted = "Save progress across restarts: no milestone implemented it".to_owned();
        assert!(flat(&seen).contains(&wanted));
        assert!(result.contains(&wanted));
    });
}

/// A planner that judges thirty and returns the rest unasked; `close` says they closed.
fn windowed(seen: &Seen, close: bool) -> Rc<Planner> {
    let into = seen.clone();
    Planner::new().resolves(move |reqs| {
        let at = reqs.len().min(30);
        let asked = reqs[..at].to_vec();
        into.borrow_mut().push(asked.clone());
        if close {
            gaps(&asked, &[], &reqs[at..])
        } else {
            gaps(&[], &asked, &reqs[at..])
        }
    })
}

/// A project without git: nothing to cache a closure against.
fn gitless(fx: &Fx, seen: &Seen, close: bool) -> (TempDir, Rc<CampaignManager>) {
    let dir = TempDir::new().unwrap();
    let mut options = fx.options(windowed(seen, close));
    options.project_root = dir.path();
    (dir, fx.build(options))
}

fn stamped(campaign: &CampaignCell) -> usize {
    campaign.with(|c| {
        c.milestones
            .iter()
            .filter(|m| m.evidence.coverage_judged_at_ms.is_some())
            .count()
    })
}

#[test]
fn thirty_one_correct_requirements_without_git_are_all_judged_in_one_pass_and_a_finished_game_delivers()
 {
    case(async |fx| {
        let seen: Seen = Rc::default();
        let (dir, manager) = gitless(&fx, &seen, true);
        let campaign = cell(rows(
            "c_all_windows",
            &dir.path(),
            gap_rows(31, MilestoneStatus::Green, 1.0),
        ));
        let result = open(&manager, &campaign).await;
        // Two windows in one pass: thirty, then the thirty-first.
        let sizes: Vec<usize> = seen.borrow().iter().map(Vec::len).collect();
        assert_eq!(sizes, [30, 1]);
        let all: HashSet<String> = flat(&seen).into_iter().collect();
        assert_eq!(all.len(), 31);
        assert_eq!(result, Vec::<String>::new());
        assert_eq!(stamped(&campaign), 31);
    });
}

#[test]
fn a_pass_is_bounded_and_only_what_was_actually_asked_is_stamped() {
    case(async |fx| {
        let seen: Seen = Rc::default();
        let (dir, manager) = gitless(&fx, &seen, false);
        let campaign = cell(rows(
            "c_bounded",
            &dir.path(),
            gap_rows(160, MilestoneStatus::Failed, 1.0),
        ));
        let first = open(&manager, &campaign).await;
        assert_eq!(seen.borrow().len(), 5);
        assert_eq!(stamped(&campaign), 150);
        // The ten nobody asked are still open, not silently delivered.
        for i in 151..=160 {
            assert!(first.contains(&format!("Req{i}: absent")));
        }
        // The next pass asks the ten nobody asked yet, first.
        seen.borrow_mut().clear();
        open(&manager, &campaign).await;
        let wanted: Vec<String> = (151..=160).map(|i| format!("Req{i}: absent")).collect();
        assert_eq!(seen.borrow()[0][..10], wanted[..]);
    });
}

#[test]
fn one_hundred_fifty_one_correct_requirements_without_git_close_across_passes_the_trees_fingerprint_binds_the_closures()
 {
    case(async |fx| {
        let seen: Seen = Rc::default();
        let (dir, manager) = gitless(&fx, &seen, true);
        write(&join(&[&dir.path(), "Game.cs"]), "class Game {}");
        let campaign = cell(rows(
            "c_fp",
            &dir.path(),
            gap_rows(151, MilestoneStatus::Failed, 1.0),
        ));
        let first = open(&manager, &campaign).await;
        assert_eq!(seen.borrow().len(), 5);
        assert_eq!(first, ["Req151: absent"]);
        // The 150 closures are bound to the tree, not to nothing.
        let bound = campaign.with(|c| {
            c.milestones
                .iter()
                .filter(|m| {
                    m.evidence.coverage_closed == Some(true)
                        && m.evidence
                            .coverage_closed_revision
                            .as_deref()
                            .unwrap_or("")
                            .starts_with("fp:")
                })
                .count()
        });
        assert_eq!(bound, 150);
        seen.borrow_mut().clear();
        let second = open(&manager, &campaign).await;
        assert_eq!(*seen.borrow(), [["Req151: absent"]]);
        assert_eq!(second, Vec::<String>::new());
        // A tree that changed under the closures is re-judged.
        write(
            &join(&[&dir.path(), "Game.cs"]),
            "class Game { /* edited */ }",
        );
        seen.borrow_mut().clear();
        open(&manager, &campaign).await;
        assert!(flat(&seen).len() > 1);
    });
}

fn is_fingerprint(print: &str) -> bool {
    print.strip_prefix("fp:").is_some_and(|hex| {
        hex.chars().count() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

#[test]
fn the_fingerprint_sees_a_same_length_rewrite_walks_a_symlink_cycle_once_and_skips_build_folders_only_at_the_root()
 {
    case(async |fx| {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let at = |rel: &str| join(&[&root, rel]);
        mkdirs(&at("Assets/Library"));
        mkdirs(&at("Library"));
        write(&at("Assets/Game.cs"), "class Game { int x = 1; }");
        write(&at("Assets/Library/Util.cs"), "class Util {}");
        write(&at("Library/cache.bin"), "cache");
        let manager = fx.build(fx.options_at(Planner::new(), &root));
        let fingerprint = || manager.project_fingerprint();
        let first = fingerprint();
        assert!(is_fingerprint(&first), "{first}");
        assert_eq!(fingerprint(), first);
        // A build folder at the root is not content; a source folder of the same name is.
        write(&at("Library/cache.bin"), "CACHE");
        assert_eq!(fingerprint(), first);
        write(&at("Assets/Library/Util.cs"), "class Util { }");
        let source_changed = fingerprint();
        assert_ne!(source_changed, first);
        // A same-length rewrite with its mtime restored still moves the fingerprint.
        let before = std::fs::metadata(at("Assets/Game.cs")).unwrap();
        // The change time has the file system's grain: the rewrite has to fall in a later one.
        sleep(20.0).await;
        write(&at("Assets/Game.cs"), "class Game { int x = 2; }");
        std::fs::File::options()
            .write(true)
            .open(at("Assets/Game.cs"))
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_accessed(before.accessed().unwrap())
                    .set_modified(before.modified().unwrap()),
            )
            .unwrap();
        assert_ne!(fingerprint(), source_changed);
        // Two symlinks back to the root are walked once each, and the walk terminates.
        symlink(&root, &at("Assets/a"));
        symlink(&root, &at("Assets/b"));
        let looped = fingerprint();
        assert!(looped.starts_with("fp:"));
        assert_eq!(fingerprint(), looped);
        // Retargeting a directory link is a change, even when both targets were walked.
        mkdirs(&at("Assets/A"));
        mkdirs(&at("Assets/B"));
        write(&at("Assets/A/a.cs"), "class A {}");
        write(&at("Assets/B/b.cs"), "class B {}");
        symlink(&at("Assets/A"), &at("Assets/zLink"));
        let towards_a = fingerprint();
        remove_tree(&at("Assets/zLink"));
        symlink(&at("Assets/B"), &at("Assets/zLink"));
        assert_ne!(fingerprint(), towards_a);
    });
}
