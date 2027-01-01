//! `workspace-change-review.test.ts`. The original publishes through a real lease (W4-WS2); `publish`
//! here does what a lease commit does to the project and hands the review the same record.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use common::*;
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{Task, start};
use sb_workspace::agents::multi::workspace_change_review::*;
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceCommandRunner;

const EXISTING: &str = "Assets/Scripts/Existing.cs";
const NEW: &str = "Assets/Scripts/New.cs";
const OTHER: &str = "Assets/Scripts/Other.cs";

fn source() -> (TempDir, String) {
    let temp = TempDir::new().unwrap();
    let path = temp.path();
    (temp, path)
}

fn git(cwd: &str, args: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(["-c", "user.email=a@b", "-c", "user.name=t"])
        .args(args)
        .current_dir(cwd)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}");
    String::from_utf8(done.stdout).unwrap().trim().to_owned()
}

fn make_git_repo(root: &str) {
    put(root, ".gitignore", ".strada/\n");
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "init"]);
}

fn commit_all(root: &str, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    git(root, &["rev-parse", "HEAD"])
}

/// Every file in the project and its bytes, and every directory left empty.
fn snapshot(root: &str) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &str, dir: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" || name == ".strada" {
                continue;
            }
            let full = format!("{dir}/{name}");
            let rel = full.strip_prefix(&format!("{root}/")).unwrap().to_owned();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &full, out);
                if std::fs::read_dir(&full).unwrap().next().is_none() {
                    out.insert(format!("{rel}/"), Vec::new());
                }
            } else {
                out.insert(rel, std::fs::read(&full).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn stamp(file: &str) -> FileStamp {
    let meta = std::fs::metadata(file).unwrap();
    let ms = |s: i64, n: i64| s as f64 * 1000.0 + n as f64 / 1e6;
    let (mtime, mtime_nsec) = sb_log::node_fs::mtime(&meta);
    let ctime = sb_log::node_fs::times_ns(&meta, file).unwrap().1;
    FileStamp {
        m: ms(mtime, mtime_nsec),
        s: meta.len() as f64,
        c: ms(
            (ctime / 1_000_000_000) as i64,
            (ctime % 1_000_000_000) as i64,
        ),
    }
}

fn keep_copy(at: &str, body: &[u8]) {
    std::fs::create_dir_all(Path::new(at).parent().unwrap()).unwrap();
    std::fs::write(at, body).unwrap();
}

/// What a lease commit does with `writes` and `deletes`, and what it records.
fn publish_with(
    root: &str,
    id: &str,
    writes: &[(&str, &str)],
    deletes: &[&str],
    history: Option<ReviewedHistory>,
) -> Option<ChangeReviewRecord> {
    let mut changes = Vec::new();
    for (rel, body) in writes {
        let target = format!("{root}/{rel}");
        let mut change = match std::fs::read(&target) {
            Ok(before) if before == body.as_bytes() => continue,
            Ok(before) => {
                let previous = previous_copy_path(root, id, rel).unwrap();
                keep_copy(&previous, &before);
                let mut change = ReviewedChange::new(*rel, UndoAction::Restore);
                change.previous_path = Some(previous);
                change.previous_hash = Some(hash_buffer_hex(&before));
                change.previous_bytes = Some(before.len() as f64);
                change
            }
            Err(_) => ReviewedChange::new(*rel, UndoAction::Delete),
        };
        put(root, rel, body);
        change.published_hash = Some(hash_buffer_hex(body.as_bytes()));
        change.published_stamp = Some(stamp(&target));
        changes.push(change);
    }
    for rel in deletes {
        let target = format!("{root}/{rel}");
        let before = std::fs::read(&target).unwrap();
        let previous = format!("{root}/.strada/lease-conflicts/{id}/deleted/{rel}");
        keep_copy(&previous, &before);
        std::fs::remove_file(&target).unwrap();
        let mut change = ReviewedChange::new(*rel, UndoAction::RestoreDeleted);
        change.previous_path = Some(previous);
        change.previous_hash = Some(hash_buffer_hex(&before));
        change.previous_bytes = Some(before.len() as f64);
        changes.push(change);
    }
    record_change_review(RecordChangeReviewInput {
        project_root: root.to_owned(),
        review_id: id.to_owned(),
        lease_id: id.into(),
        label: Some("t".into()),
        task_id: None,
        changes,
        history,
    })
}

fn publish(root: &str, writes: &[(&str, &str)]) -> String {
    publish_with(root, "r1", writes, &[], None)
        .unwrap()
        .review_id
}

/// The run publishes into a repository and its commit lands on HEAD.
fn publish_commit(root: &str, writes: &[(&str, &str)]) -> String {
    let base = git(root, &["rev-parse", "HEAD"]);
    for (rel, _) in writes {
        if let Ok(before) = std::fs::read(format!("{root}/{rel}")) {
            keep_copy(&previous_copy_path(root, "r1", rel).unwrap(), &before);
        }
    }
    let mut changes = Vec::new();
    for (rel, body) in writes {
        let previous = previous_copy_path(root, "r1", rel).unwrap();
        let mut change = match std::fs::read(&previous) {
            Ok(before) => {
                let mut change = ReviewedChange::new(*rel, UndoAction::Restore);
                change.previous_hash = Some(hash_buffer_hex(&before));
                change.previous_path = Some(previous);
                change
            }
            Err(_) => ReviewedChange::new(*rel, UndoAction::Delete),
        };
        let target = put(root, rel, body);
        change.published_hash = Some(hash_buffer_hex(body.as_bytes()));
        change.published_stamp = Some(stamp(&target));
        changes.push(change);
    }
    let head = commit_all(root, "run");
    record_change_review(RecordChangeReviewInput {
        project_root: root.to_owned(),
        review_id: "r1".to_owned(),
        lease_id: "r1".into(),
        label: None,
        task_id: None,
        changes,
        history: Some(ReviewedHistory {
            base,
            head: head.clone(),
            commits: vec![head],
            paths: writes.iter().map(|(r, _)| (*r).to_owned()).collect(),
            raw: None,
        }),
    })
    .unwrap()
    .review_id
}

async fn preview(root: &str, id: &str) -> UndoPreview {
    preview_undo(root.to_owned(), id.to_owned(), UndoOptions::default())
        .await
        .unwrap()
        .unwrap()
}

async fn undo_with(root: &str, id: &str, options: UndoOptions) -> UndoResult {
    apply_undo(root.to_owned(), id.to_owned(), options)
        .await
        .unwrap()
}

async fn undo(root: &str, id: &str) -> UndoResult {
    undo_with(root, id, UndoOptions::default()).await
}

fn status(root: &str, id: &str) -> &'static str {
    read_change_review(root, id).unwrap().status.as_str()
}

#[test]
fn records_a_restore_and_a_delete_with_the_previous_bytes_preserved() {
    let (_t, root) = source();
    put(&root, EXISTING, "the user's version");
    let id = publish(
        &root,
        &[(EXISTING, "the run's version"), (NEW, "brand new")],
    );
    let record = read_change_review(&root, &id).unwrap();
    assert_eq!(record.changes.len(), 2);
    assert_eq!(record.changes[0].action.as_str(), "restore");
    assert_eq!(record.changes[1].action.as_str(), "delete");
    let previous = record.changes[0].previous_path.clone().unwrap();
    assert_eq!(
        std::fs::read_to_string(previous).unwrap(),
        "the user's version"
    );
    assert_eq!(
        record.changes[1].published_hash.as_deref(),
        Some(hash_buffer_hex(b"brand new").as_str())
    );
}

#[test]
fn records_nothing_when_a_commit_published_nothing() {
    let (_t, root) = source();
    put(&root, EXISTING, "untouched");
    assert!(publish_with(&root, "r1", &[], &[], None).is_none());
    assert!(list_change_reviews(&root).is_empty());
}

#[test]
fn names_every_path_and_the_commits_that_would_go_and_writes_nothing() {
    let (_t, root) = source();
    make_git_repo(&root);
    put(&root, EXISTING, "the user's version");
    commit_all(&root, "existing");
    let id = publish_commit(
        &root,
        &[(EXISTING, "the run's version"), (NEW, "brand new")],
    );
    run(async move {
        let before = snapshot(&root);
        let p = preview(&root, &id).await;
        assert!(p.complete);
        assert_eq!((p.ready, p.changed_since), (2, 0));
        let mut named: Vec<String> = p
            .entries
            .iter()
            .map(|e| format!("{} {}", e.action.as_str(), e.path))
            .collect();
        named.sort();
        assert_eq!(
            named,
            [format!("delete {NEW}"), format!("restore {EXISTING}")]
        );
        let history = p.history.unwrap();
        assert_eq!(history.state.as_str(), "ready");
        assert_eq!(history.commits, 1);
        assert_eq!(snapshot(&root), before);
        assert_eq!(status(&root, &id), "open");
    });
}

#[test]
fn shows_a_file_a_human_edited_after_the_run_as_changed_since() {
    let (_t, root) = source();
    put(&root, EXISTING, "the user's version");
    let id = publish(
        &root,
        &[(EXISTING, "the run's version"), (NEW, "brand new")],
    );
    put(&root, EXISTING, "the run's version, then mine");
    run(async move {
        let p = preview(&root, &id).await;
        let entry = p.entries.iter().find(|e| e.path == EXISTING).unwrap();
        assert_eq!(entry.state.as_str(), "changed-since");
        assert!(
            entry
                .detail
                .as_deref()
                .unwrap()
                .contains("after the run published it")
        );
        assert!(!p.complete);
        assert_eq!(p.ready, 1);
    });
}

#[test]
fn puts_the_files_the_empty_directories_and_head_back_exactly() {
    let (_t, root) = source();
    make_git_repo(&root);
    put(&root, EXISTING, "the user's version");
    put(&root, "Assets/Scripts/Untouched.cs", "nobody touches this");
    let base = commit_all(&root, "existing");
    let before = snapshot(&root);
    let generated = "Assets/Generated/New.cs";
    let id = publish_commit(
        &root,
        &[(EXISTING, "the run's version"), (generated, "brand new")],
    );
    assert_ne!(git(&root, &["rev-parse", "HEAD"]), base);
    assert_ne!(snapshot(&root), before);
    run(async move {
        let done = undo(&root, &id).await;
        assert_eq!(done.status.as_str(), "undone");
        assert!(done.left_over.is_empty());
        assert!(done.history_moved);
        assert_eq!(done.restored, [EXISTING]);
        assert_eq!(done.deleted, [generated]);
        assert_eq!(snapshot(&root), before);
        assert!(!exists(&root, "Assets/Generated"));
        assert_eq!(git(&root, &["rev-parse", "HEAD"]), base);
        assert_eq!(git(&root, &["status", "--porcelain"]), "");
        assert_eq!(status(&root, &id), "undone");
    });
}

#[test]
fn puts_a_file_the_run_deleted_back_with_its_previous_bytes() {
    let (_t, root) = source();
    let scaffold = "Assets/Scenes/InitTestScene123.unity";
    let keep = "Assets/Scripts/Keep.cs";
    put(&root, scaffold, "generated scaffold");
    put(&root, keep, "keep");
    let before = snapshot(&root);
    let id = publish_with(
        &root,
        "r1",
        &[(keep, "the run's version")],
        &[scaffold],
        None,
    )
    .unwrap()
    .review_id;
    run(async move {
        let p = preview(&root, &id).await;
        let entry = p.entries.iter().find(|e| e.path == scaffold).unwrap();
        assert_eq!(entry.action.as_str(), "restore-deleted");
        let done = undo(&root, &id).await;
        assert_eq!(done.status.as_str(), "undone");
        assert!(done.left_over.is_empty());
        assert_eq!(snapshot(&root), before);
    });
}

#[test]
fn rolls_the_whole_undo_back_when_one_file_cannot_be_put_back() {
    let (_t, root) = source();
    let (a, b) = ("Assets/Scripts/A.cs", "Assets/Scripts/B.cs");
    put(&root, a, "user A");
    put(&root, b, "user B");
    let id = publish(&root, &[(a, "run A"), (b, "run B")]);
    let published = snapshot(&root);
    run(async move {
        refuse_renames_to(Some(&common::native(b)));
        let done = undo(&root, &id).await;
        refuse_renames_to(None);
        assert_eq!(done.status.as_str(), "refused");
        assert!(done.restored.is_empty());
        assert!(done.left_over.is_empty());
        assert!(
            done.reason
                .unwrap()
                .to_string_lossy()
                .contains("as it was before the undo")
        );
        assert_eq!(snapshot(&root), published);
    });
}

fn two_published(root: &str) -> String {
    put(root, EXISTING, "the user's version");
    put(root, OTHER, "other, the user's version");
    publish(
        root,
        &[
            (EXISTING, "the run's version"),
            (OTHER, "other, the run's version"),
        ],
    )
}

#[test]
fn refuses_the_whole_undo_by_default_and_names_the_file() {
    let (_t, root) = source();
    let id = two_published(&root);
    put(&root, EXISTING, "mine, written after the run");
    let published = snapshot(&root);
    run(async move {
        let done = undo(&root, &id).await;
        assert_eq!(done.status.as_str(), "refused");
        assert_eq!(done.kept, [EXISTING]);
        let reason = done.reason.unwrap().to_string_lossy();
        assert!(reason.contains(EXISTING));
        assert!(reason.contains("onBlocked: \"skip\""));
        assert_eq!(snapshot(&root), published);
        assert_eq!(read(&root, EXISTING), "mine, written after the run");
    });
}

#[test]
fn with_on_blocked_skip_reverts_the_rest_and_keeps_the_humans_version() {
    let (_t, root) = source();
    let id = two_published(&root);
    put(&root, EXISTING, "mine, written after the run");
    run(async move {
        let options = UndoOptions {
            on_blocked: Some(OnBlocked::Skip),
            ..UndoOptions::default()
        };
        let done = undo_with(&root, &id, options).await;
        assert_eq!(done.status.as_str(), "partially-undone");
        assert_eq!(done.restored, [OTHER]);
        assert_eq!(done.kept, [EXISTING]);
        assert!(done.left_over.is_empty());
        assert!(
            done.reason
                .unwrap()
                .to_string_lossy()
                .contains("someone changed after the run")
        );
        assert_eq!(read(&root, EXISTING), "mine, written after the run");
        assert_eq!(read(&root, OTHER), "other, the user's version");
        assert_eq!(status(&root, &id), "partially-undone");
    });
}

#[test]
fn a_human_deleting_the_file_the_run_wrote_is_not_overruled() {
    let (_t, root) = source();
    put(&root, EXISTING, "the user's version");
    let id = publish(&root, &[(EXISTING, "the run's version")]);
    std::fs::remove_file(format!("{root}/{EXISTING}")).unwrap();
    run(async move {
        let p = preview(&root, &id).await;
        assert_eq!(p.entries[0].state.as_str(), "changed-since");
        let detail = p.entries[0].detail.clone().unwrap();
        assert!(detail.contains("removed after the run published it"));
        assert_eq!(undo(&root, &id).await.status.as_str(), "refused");
        assert!(!exists(&root, EXISTING));
    });
}

#[test]
fn a_touch_or_a_chmod_that_changed_no_byte_does_not_block_an_undo() {
    let (_t, root) = source();
    put(&root, EXISTING, "the user's version");
    let id = publish(
        &root,
        &[(EXISTING, "the run's version"), (NEW, "brand new")],
    );
    let touched = format!("{root}/{EXISTING}");
    let later = SystemTime::now() + Duration::from_secs(120);
    // Windows sets a file's times only through a handle that may write.
    std::fs::File::options()
        .read(true)
        .write(cfg!(windows))
        .open(&touched)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new()
                .set_accessed(later)
                .set_modified(later),
        )
        .unwrap();
    sb_log::node_fs::set_mode(format!("{root}/{NEW}"), 0o600).unwrap();
    assert!(std::fs::metadata(&touched).unwrap().modified().unwrap() > SystemTime::now());
    run(async move {
        let p = preview(&root, &id).await;
        let states: Vec<_> = p.entries.iter().map(|e| e.state.as_str()).collect();
        assert_eq!(states, ["ready", "ready"]);
        assert!(p.complete);
        let done = undo(&root, &id).await;
        assert_eq!(done.status.as_str(), "undone");
        assert!(done.left_over.is_empty());
        assert_eq!(read(&root, EXISTING), "the user's version");
        assert!(!exists(&root, NEW));
    });
}

/// A person's same-length save inside the tick the run published in: the record is given the
/// stamp the file carries after that save.
fn save_in_tick(keep_hash: bool) {
    let (_t, root) = source();
    put(&root, EXISTING, "the user's version");
    let id = publish(&root, &[(EXISTING, "the run's version")]);
    let target = put(&root, EXISTING, "mine, same length");
    let mut record = read_change_review(&root, &id).unwrap();
    for change in &mut record.changes {
        if !keep_hash {
            change.published_hash = None;
        }
        change.published_stamp = Some(stamp(&target));
    }
    write_change_review(&record).unwrap();
    run(async move {
        let p = preview(&root, &id).await;
        assert_eq!(p.entries[0].state.as_str(), "changed-since");
        assert_eq!(undo(&root, &id).await.status.as_str(), "refused");
        assert_eq!(read(&root, EXISTING), "mine, same length");
    });
}

#[test]
fn a_same_length_save_in_the_tick_is_changed_since_and_left_alone() {
    save_in_tick(true);
}

#[test]
fn with_no_hash_recorded_an_unmoved_stamp_still_proves_nothing() {
    save_in_tick(false);
}

#[test]
fn undoes_a_review_the_user_had_already_decided_to_keep() {
    let (_t, root) = source();
    put(&root, EXISTING, "the user's version");
    let before = snapshot(&root);
    let id = publish(&root, &[(EXISTING, "the run's version")]);
    let kept = keep_changes(&root, &id).unwrap().unwrap();
    assert_eq!(kept.status.as_str(), "kept");
    run(async move {
        assert_eq!(undo(&root, &id).await.status.as_str(), "undone");
        assert_eq!(snapshot(&root), before);
    });
}

#[test]
fn refuses_to_move_head_when_something_committed_after_the_run() {
    let (_t, root) = source();
    make_git_repo(&root);
    put(&root, EXISTING, "the user's version");
    commit_all(&root, "existing");
    let id = publish_commit(&root, &[(EXISTING, "the run's version")]);
    put(&root, "Assets/Scripts/Mine.cs", "my own work");
    commit_all(&root, "mine");
    let published = snapshot(&root);
    run(async move {
        let p = preview(&root, &id).await;
        assert_eq!(p.history.unwrap().state.as_str(), "moved-on");
        assert!(!p.complete);
        let done = undo(&root, &id).await;
        assert_eq!(done.status.as_str(), "refused");
        assert!(
            done.reason
                .unwrap()
                .to_string_lossy()
                .contains("git history")
        );
        assert!(!done.history_moved);
        assert_eq!(snapshot(&root), published);
    });
}

#[test]
fn keeps_the_version_the_run_published() {
    let (_t, root) = source();
    put(&root, EXISTING, "the user's version");
    let id = publish(
        &root,
        &[(EXISTING, "the run's version"), (NEW, "brand new")],
    );
    run(async move {
        undo(&root, &id).await;
        let dir = change_review_dir(&root, &id).unwrap();
        let undone = format!("{dir}/undone");
        assert_eq!(read(&undone, EXISTING), "the run's version");
        assert_eq!(read(&undone, NEW), "brand new");
        assert!(!exists(&dir, "staging"));
    });
}

#[test]
fn lists_the_reviews_a_project_holds_newest_first() {
    let (_t, root) = source();
    let a = "Assets/Scripts/A.cs";
    put(&root, a, "user A");
    for (id, body) in [("r1", "run 1"), ("r2", "run 2")] {
        publish_with(&root, id, &[(a, body)], &[], None).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    let reviews = list_change_reviews(&root);
    assert_eq!(reviews.len(), 2);
    assert!(reviews[0].created_at >= reviews[1].created_at);
}

#[test]
fn refuses_an_id_that_tries_to_walk_out_of_the_review_root() {
    let (_t, root) = source();
    let refused = change_review_dir(&root, "../../etc").unwrap_err();
    assert!(refused.to_string().contains("Not a change review id"));
    run(async move {
        let found = preview_undo(root.clone(), "../../etc".to_owned(), UndoOptions::default())
            .await
            .unwrap();
        assert!(found.is_none());
        let done = undo(&root, "..").await;
        assert_eq!(done.status.as_str(), "refused");
        assert!(
            done.reason
                .unwrap()
                .to_string_lossy()
                .contains("no change review named")
        );
    });
}

/// A review as it sits on disk, with the copy it keeps.
fn synthetic(root: &str, id: &str, created_at: f64) {
    let rel = "Assets/Scripts/A.cs";
    let previous = previous_copy_path(root, id, rel).unwrap();
    keep_copy(&previous, format!("previous of {id}").as_bytes());
    let mut change = ReviewedChange::new(rel, UndoAction::Restore);
    change.previous_path = Some(previous);
    write_change_review(&ChangeReviewRecord {
        review_id: id.to_owned(),
        project_root: root.to_owned(),
        lease_id: id.into(),
        label: None,
        task_id: None,
        created_at,
        changes: vec![change],
        history: None,
        status: ChangeReviewStatus::Kept,
        resolved_at: None,
    })
    .unwrap();
}

fn synthetics(root: &str, count: u32) {
    for i in 0..count {
        let at = 1_700_000_000_000.0 + f64::from(i) * 1_000.0;
        synthetic(root, &format!("review-{i:02}"), at);
    }
}

fn ids(root: &str) -> Vec<String> {
    list_change_reviews(root)
        .into_iter()
        .map(|r| r.review_id)
        .collect()
}

#[test]
fn keeps_the_most_recent_reviews_and_retires_the_rest() {
    let (_t, root) = source();
    synthetics(&root, 25);
    assert_eq!(prune_change_reviews(&root, MAX_CHANGE_REVIEWS).unwrap(), 5);
    let kept = ids(&root);
    assert_eq!(kept.len(), MAX_CHANGE_REVIEWS);
    assert!(kept.iter().any(|i| i == "review-24"));
    assert!(!kept.iter().any(|i| i == "review-00"));
    assert!(!Path::new(&change_review_dir(&root, "review-00").unwrap()).exists());
}

#[test]
fn a_new_commits_record_retires_the_oldest_by_itself() {
    let (_t, root) = source();
    synthetics(&root, u32::try_from(MAX_CHANGE_REVIEWS).unwrap());
    let a = "Assets/Scripts/A.cs";
    put(&root, a, "user A");
    let id = publish_with(&root, "newest", &[(a, "the run's version")], &[], None)
        .unwrap()
        .review_id;
    let kept = ids(&root);
    assert_eq!(kept.len(), MAX_CHANGE_REVIEWS);
    assert!(kept.contains(&id));
    assert!(!kept.iter().any(|i| i == "review-00"));
    run(async move {
        assert_eq!(preview(&root, &id).await.ready, 1);
    });
}

/// A run that rewrote one tracked file, added one and committed, in a real repository.
fn publish_into_repo(root: &str) -> (String, String, BTreeMap<String, Vec<u8>>) {
    make_git_repo(root);
    put(root, EXISTING, "the user's version");
    let base = commit_all(root, "existing");
    let before = snapshot(root);
    let id = publish_commit(root, &[(EXISTING, "the run's version"), (NEW, "brand new")]);
    assert_eq!(read(root, EXISTING), "the run's version");
    (id, base, before)
}

/// A runner that holds the git command naming `at` until the gate opens.
fn held(at: &'static str) -> (WorkspaceCommandRunner, Task<()>, Task<()>) {
    let (reached, gate): (Task<()>, Task<()>) = (Task::pending(), Task::pending());
    let (tell, wait) = (reached.clone(), gate.clone());
    let told = Rc::new(std::cell::Cell::new(false));
    let runner: WorkspaceCommandRunner = Rc::new(move |params| {
        let hold = params.args.iter().any(|a| a == at);
        if hold && !told.replace(true) {
            tell.settle(());
        }
        let wait = wait.clone();
        Box::pin(async move {
            if hold {
                wait.await;
            }
            default_runner()(params).await
        })
    });
    (runner, reached, gate)
}

fn with_runner(runner: WorkspaceCommandRunner) -> UndoOptions {
    UndoOptions {
        runner: Some(runner),
        ..UndoOptions::default()
    }
}

#[test]
fn a_second_undo_of_the_same_review_never_leaves_the_rejected_bytes() {
    let (_t, root) = source();
    let (id, base, before) = publish_into_repo(&root);
    run(async move {
        let (runner, reached, gate) = held("update-ref");
        let (r, i) = (root.clone(), id.clone());
        let first =
            start(async move { undo_with(&r, &i, with_runner(runner)).await.status.as_str() });
        reached.await;
        let (r, i) = (root.clone(), id.clone());
        let second = start(async move { undo(&r, &i).await.status.as_str() });
        sb_rt::sleep(1000.0).await;
        gate.settle(());
        first.await;
        second.await;
        assert_eq!(read(&root, EXISTING), "the user's version");
        assert!(!exists(&root, NEW));
        assert_eq!(git(&root, &["rev-parse", "HEAD"]), base);
        assert_eq!(snapshot(&root), before);
    });
}

/// A person saves `file` while the undo is inside its own preview.
fn saved_while_deciding(file: &'static str, body: &'static str, check: fn(&str, &UndoResult)) {
    let (_t, root) = source();
    let (id, _, _) = publish_into_repo(&root);
    run(async move {
        let (runner, reached, gate) = held("rev-parse");
        let (r, i) = (root.clone(), id.clone());
        let done = Rc::new(std::cell::RefCell::new(None));
        let kept = done.clone();
        let task = start(async move {
            let result = undo_with(&r, &i, with_runner(runner)).await;
            kept.replace(Some(result));
        });
        reached.await;
        put(&root, file, body);
        gate.settle(());
        task.await;
        assert_eq!(read(&root, file), body);
        let result = done.borrow().clone().unwrap();
        assert_eq!(result.status.as_str(), "refused");
        check(&root, &result);
    });
}

#[test]
fn refuses_a_restore_when_the_file_changed_between_the_preview_and_the_write() {
    saved_while_deciding(
        EXISTING,
        "a person saved this while the undo was deciding",
        |root, result| {
            assert!(result.restored.is_empty());
            assert_eq!(read(root, NEW), "brand new");
        },
    );
}

#[test]
fn does_not_write_while_another_publisher_holds_the_project_write_lock() {
    let (_t, root) = source();
    let (id, base, before) = publish_into_repo(&root);
    run(async move {
        let options = LockOptions {
            timeout_ms: Some(1_000.0),
            ..LockOptions::default()
        };
        let publisher = acquire_project_write_lock(&root, options).await;
        assert!(publisher.acquired);
        let waiting = UndoOptions {
            lock_timeout_ms: Some(300.0),
            ..UndoOptions::default()
        };
        let refused = undo_with(&root, &id, waiting).await;
        publisher.release();
        assert_eq!(refused.status.as_str(), "refused");
        assert!(
            refused
                .reason
                .unwrap()
                .to_string_lossy()
                .contains("project write lock")
        );
        assert_eq!(read(&root, EXISTING), "the run's version");
        assert!(exists(&root, NEW));
        assert_ne!(status(&root, &id), "undone");
        assert_eq!(undo(&root, &id).await.status.as_str(), "undone");
        assert_eq!(git(&root, &["rev-parse", "HEAD"]), base);
        assert_eq!(snapshot(&root), before);
    });
}

#[test]
fn holds_the_project_write_lock_while_it_writes() {
    let (_t, root) = source();
    let (id, _, _) = publish_into_repo(&root);
    run(async move {
        let (runner, reached, gate) = held("update-ref");
        let (r, i) = (root.clone(), id.clone());
        let task =
            start(async move { undo_with(&r, &i, with_runner(runner)).await.status.as_str() });
        reached.await;
        let options = LockOptions {
            timeout_ms: Some(300.0),
            ..LockOptions::default()
        };
        let publisher = acquire_project_write_lock(&root, options).await;
        publisher.release();
        gate.settle(());
        let ended = task.await;
        assert!(!publisher.acquired);
        assert_eq!(ended, "undone");
    });
}

#[test]
fn refuses_to_delete_a_file_the_run_created_once_a_person_has_edited_it() {
    saved_while_deciding(NEW, "brand new, and then my own line", |_, result| {
        assert!(result.deleted.is_empty());
    });
}

/// A record this process never wrote.
fn plant(root: &str, id: &str, changes: &str, extra: &str) {
    let dir = change_review_dir(root, id).unwrap();
    let record = format!(
        "{{\"version\":1,\"reviewId\":\"{id}\",\"projectRoot\":{root:?},\"leaseId\":\"{id}\",\
         \"createdAt\":1,\"status\":\"open\",\"changes\":{changes}{extra}}}"
    );
    put(&dir, "review.json", &record);
}

fn one_change(path: &str, previous: &str, body: Option<&str>) -> String {
    let hash = body.map_or(String::new(), |b| {
        format!(",\"previousHash\":\"{}\"", hash_buffer_hex(b.as_bytes()))
    });
    format!(
        "[{{\"path\":{path:?},\"action\":\"restore-deleted\",\"previousPath\":{previous:?}{hash}}}]"
    )
}

/// The planted review reads as unrecoverable, and skipping what is blocked writes no `escaped`.
fn refused_planted(root: String, id: &'static str, escaped: String) {
    run(async move {
        let p = preview(&root, id).await;
        assert_eq!(p.entries[0].state.as_str(), "unrecoverable");
        let options = UndoOptions {
            on_blocked: Some(OnBlocked::Skip),
            ..UndoOptions::default()
        };
        undo_with(&root, id, options).await;
        assert!(!Path::new(&escaped).exists());
    });
}

const PAYLOAD: &str = ".strada/lease-conflicts/x/deleted/evil.desktop";

#[test]
fn a_target_path_that_climbs_out_of_the_project_is_unrecoverable() {
    let (_t, root) = source();
    let (_o, outside) = source();
    let payload = put(&root, PAYLOAD, "payload");
    let climb = sb_js::path::relative(&root, &format!("{outside}/evil.desktop"), || "/".to_owned());
    plant(
        &root,
        "planted-1",
        &one_change(&climb, &payload, Some("payload")),
        "",
    );
    refused_planted(root, "planted-1", format!("{outside}/evil.desktop"));
}

#[test]
fn a_previous_copy_outside_the_change_storage_is_never_copied_in() {
    let (_t, root) = source();
    let (_o, outside) = source();
    let secret = put(&outside, "credentials", "secret");
    plant(
        &root,
        "planted-2",
        &one_change("leak.txt", &secret, Some("secret")),
        "",
    );
    let escaped = format!("{root}/leak.txt");
    refused_planted(root, "planted-2", escaped);
}

#[test]
fn a_symlinked_directory_does_not_carry_an_undo_outside_the_project() {
    let (_t, root) = source();
    let (_o, outside) = source();
    let payload = put(&root, PAYLOAD, "payload");
    link(&outside, &format!("{root}/Linked"));
    let changes = one_change("Linked/evil.desktop", &payload, Some("payload"));
    plant(&root, "planted-3", &changes, "");
    refused_planted(root, "planted-3", format!("{outside}/evil.desktop"));
}

#[test]
fn a_previous_copy_that_is_a_link_outside_the_project_is_refused() {
    let (_t, root) = source();
    let (_o, outside) = source();
    put(&outside, "credentials", "secret");
    let at = format!(
        "{}/previous/leak.txt",
        change_review_dir(&root, "planted-4").unwrap()
    );
    std::fs::create_dir_all(Path::new(&at).parent().unwrap()).unwrap();
    link(&format!("{outside}/credentials"), &at);
    plant(&root, "planted-4", &one_change("leak.txt", &at, None), "");
    let escaped = format!("{root}/leak.txt");
    refused_planted(root, "planted-4", escaped);
}

#[test]
fn history_whose_base_or_head_is_not_an_object_id_is_ignored() {
    let (_t, root) = source();
    let history = format!(
        ",\"history\":{{\"base\":\"--output=/tmp/x\",\"head\":\"{}\",\"commits\":[],\"paths\":[]}}",
        "a".repeat(40)
    );
    plant(&root, "planted-5", "[]", &history);
    assert!(
        read_change_review(&root, "planted-5")
            .unwrap()
            .history
            .is_none()
    );
}

#[test]
fn a_restore_from_the_reviews_own_storage_is_still_read_as_recoverable() {
    let (_t, root) = source();
    let previous = previous_copy_path(&root, "legit-1", "Assets/A.cs").unwrap();
    let changes =
        one_change("Assets/A.cs", &previous, Some("a")).replace("restore-deleted", "restore");
    plant(&root, "legit-1", &changes, "");
    let record = read_change_review(&root, "legit-1").unwrap();
    assert_eq!(record.changes[0].unrecoverable, None);
}
