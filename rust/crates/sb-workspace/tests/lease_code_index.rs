//! `lease-code-index.test.ts`. The original drives these through the lease manager, the file tools
//! and a real pipeline (later units). Here each case calls the point as that side does, and a fake
//! index keeps what it was told, as `path -> content`.

#![allow(clippy::unwrap_used)]

mod common;

use common::native;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use common::*;
use sb_contracts::AppError;
use sb_workspace::agents::multi::lease_code_index::*;
use sb_workspace::agents::multi::workspace_change_review::*;
use sb_workspace::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_workspace::tasks::background_executor_git::{files_changed_between, merge_delivered_branch};

const OVEN: &str = "Assets/Scripts/Kitchen/OvenRules.cs";
const MIXER: &str = "Assets/Scripts/Kitchen/DoughMixer.cs";
const PROOFER: &str = "Assets/Scripts/Kitchen/ProofingBox.cs";

#[derive(Default)]
struct Index {
    files: RefCell<BTreeMap<String, String>>,
    fails: Cell<bool>,
    failed: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Index {
    async fn index_file(&self, path: &str, content: &str) -> Result<(), AppError> {
        if self.fails.get() {
            self.failed.set(self.failed.get() + 1);
            return Err(AppError::new("embedding provider unreachable"));
        }
        self.files
            .borrow_mut()
            .insert(path.to_owned(), content.to_owned());
        Ok(())
    }
    async fn remove_file(&self, path: &str) -> Result<(), AppError> {
        self.files.borrow_mut().remove(path);
        Ok(())
    }
}

/// An invented bakery, indexed as bootstrap would index it.
struct Kitchen {
    temp: TempDir,
    project: String,
    index: Rc<Index>,
}

impl Kitchen {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let project = native(temp.join("bakery"));
        let index = Rc::new(Index::default());
        let kitchen = Kitchen {
            temp,
            project,
            index,
        };
        kitchen.seed(OVEN, "LoavesPerTray = 12");
        kitchen.seed(MIXER, "FlourPerBatch = 900");
        kitchen
    }

    fn seed(&self, rel: &str, body: &str) {
        let file = native(put(&self.project, rel, body));
        self.index.files.borrow_mut().insert(file, body.to_owned());
    }

    fn keys(&self) -> Vec<String> {
        self.index.files.borrow().keys().cloned().collect()
    }

    fn paths(&self, rels: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = rels
            .iter()
            .map(|r| native(format!("{}/{r}", self.project)))
            .collect();
        out.sort();
        out
    }

    fn text(&self, rel: &str) -> String {
        self.index.files.borrow()[&native(format!("{}/{rel}", self.project))].clone()
    }

    fn code_index(&self) -> CodeIndex {
        self.index.clone()
    }

    /// A lease directory: a folder whose owner file names what it publishes into.
    fn lease(&self, name: &str, source: &str) -> String {
        let lease = native(self.temp.join(name));
        put(
            &lease,
            ".strada-lease-owner.json",
            &format!("{{\"projectRoot\":{:?}}}", source),
        );
        lease
    }

    async fn published(&self, lease: &str, target: &str, result: WorkspaceCommitResult) {
        index_published_files(
            Some(self.code_index()),
            lease.to_owned(),
            target.to_owned(),
            result,
            INDEX_WAIT_MS,
        )
        .await;
    }

    /// What a file tool of a run working in `root` does after its write.
    async fn tool_touched(&self, root: &str, files: &[String]) {
        index_run_file_changes(root.to_owned(), files.to_vec(), FILE_TOOL_INDEX_WAIT_MS).await;
    }
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|&s| s.to_owned()).collect()
}

fn result(written: &[&str]) -> WorkspaceCommitResult {
    WorkspaceCommitResult {
        written: strings(written),
        conflicts: Vec::new(),
        refused_system_owned: None,
        refused_framework_package: None,
        removed: Vec::new(),
        deleted: Vec::new(),
        failed: Vec::new(),
        conflicts_quarantined_under: None,
        quarantined: 0.0,
        captures_pruned: None,
        commits_replayed: None,
        change_review: None,
    }
}

#[test]
fn a_cs_file_a_lease_publishes_is_in_the_index_under_the_checkouts_path() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        put(&k.project, PROOFER, "ProofMinutes = 45");
        put(&k.project, MIXER, "FlourPerBatch = 1200");
        let lease = k.lease("lease", &k.project);
        k.published(&lease, &k.project, result(&[MIXER, PROOFER]))
            .await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER, PROOFER]));
        assert_eq!(k.text(MIXER), "FlourPerBatch = 1200");
    });
}

#[test]
fn what_a_lease_does_not_publish_never_enters_the_index() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        put(&k.project, MIXER, "FlourPerBatch = 950");
        put(&k.project, PROOFER, "ProofMinutes = 45");
        let mut published = result(&[PROOFER]);
        published.conflicts = strings(&["Assets/StradaAcceptance/OvenChecks.cs", MIXER]);
        published.refused_system_owned = Some(strings(&["Assets/StradaAcceptance/OvenChecks.cs"]));
        let lease = k.lease("lease", &k.project);
        k.published(&lease, &k.project, published).await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER, PROOFER]));
        assert_eq!(k.text(MIXER), "FlourPerBatch = 900");
    });
}

#[test]
fn a_lease_that_publishes_into_another_lease_leaves_the_index_alone() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let outer = k.lease("outer", &k.project);
        let inner = k.lease("inner", &outer);
        put(&outer, PROOFER, "ProofMinutes = 45");
        k.published(&inner, &outer, result(&[PROOFER])).await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER]));
        put(&k.project, PROOFER, "ProofMinutes = 45");
        k.published(&outer, &k.project, result(&[PROOFER])).await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER, PROOFER]));
    });
}

#[test]
fn a_deletion_the_commit_applied_leaves_the_index_and_one_left_in_place_stays() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        std::fs::remove_file(format!("{}/{MIXER}", k.project)).unwrap();
        let mut published = result(&[]);
        published.deleted = vec![format!("{MIXER} — a campaign leftover")];
        published.removed = strings(&[OVEN]);
        let lease = k.lease("lease", &k.project);
        k.published(&lease, &k.project, published).await;
        assert_eq!(k.keys(), k.paths(&[OVEN]));
    });
}

#[test]
fn an_index_update_that_fails_says_so_in_one_warning() {
    sb_log::create_logger("warn", &TempDir::new().unwrap().join("log.txt")).unwrap();
    let k = Rc::new(Kitchen::new());
    run(async move {
        let second = "Assets/Scripts/Kitchen/CoolingRack.cs";
        put(&k.project, PROOFER, "ProofMinutes = 45");
        put(&k.project, second, "Slots = 8");
        k.index.fails.set(true);
        let lease = k.lease("lease", &k.project);
        k.published(&lease, &k.project, result(&[second, PROOFER]))
            .await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER]));
        assert_eq!(k.index.failed.get(), 1);
        let mine: Vec<_> = sb_log::get_log_ring_buffer()
            .into_iter()
            .filter(|e| {
                let meta = e.meta.clone().map(sb_js::json::Value::Object);
                let text = meta.and_then(|m| sb_js::json::stringify(&m).ok());
                // Inside a JSON text a `\` is written twice.
                let project = k.project.replace('\\', "\\\\");
                text.is_some_and(|t| t.to_string().contains(&project))
            })
            .collect();
        assert_eq!(mine.len(), 1);
        assert!(mine[0].message.to_string_lossy().contains("code index"));
        let meta = sb_js::json::Value::Object(mine[0].meta.clone().unwrap());
        let text = sb_js::json::stringify(&meta).unwrap().to_string();
        assert!(text.contains(&format!("{second}: embedding provider unreachable")));
        assert!(text.contains(&format!("{PROOFER}: not attempted after the failure above")));
    });
}

#[test]
fn an_undo_of_a_publication_takes_the_index_back_with_the_checkout() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let previous = previous_copy_path(&k.project, "r1", MIXER).unwrap();
        std::fs::create_dir_all(std::path::Path::new(&previous).parent().unwrap()).unwrap();
        std::fs::write(&previous, "FlourPerBatch = 900").unwrap();
        put(&k.project, PROOFER, "ProofMinutes = 45");
        put(&k.project, MIXER, "FlourPerBatch = 1200");
        let lease = k.lease("lease", &k.project);
        k.published(&lease, &k.project, result(&[MIXER, PROOFER]))
            .await;
        let mut restore = ReviewedChange::new(MIXER, UndoAction::Restore);
        restore.published_hash = Some(hash_buffer_hex(b"FlourPerBatch = 1200"));
        restore.previous_path = Some(previous);
        restore.previous_hash = Some(hash_buffer_hex(b"FlourPerBatch = 900"));
        let mut delete = ReviewedChange::new(PROOFER, UndoAction::Delete);
        delete.published_hash = Some(hash_buffer_hex(b"ProofMinutes = 45"));
        record_change_review(RecordChangeReviewInput {
            project_root: k.project.clone(),
            review_id: "r1".to_owned(),
            lease_id: "lease".into(),
            label: None,
            task_id: None,
            changes: vec![restore, delete],
            history: None,
        })
        .unwrap();

        let off = register_checkout_code_index(&k.project, k.code_index());
        let undone = apply_undo(k.project.clone(), "r1".to_owned(), UndoOptions::default())
            .await
            .unwrap();
        off();
        assert_eq!(undone.status.as_str(), "undone");
        assert_eq!(undone.deleted, [PROOFER]);
        assert_eq!(undone.restored, [MIXER]);
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER]));
        assert_eq!(k.text(MIXER), "FlourPerBatch = 900");
    });
}

#[test]
fn a_milestone_branch_merged_into_the_checkout_reaches_the_index() {
    let k = Rc::new(Kitchen::new());
    let git = |args: &[&str]| {
        let done = std::process::Command::new("git")
            .args([
                "-c",
                "user.email=baker@example.invalid",
                "-c",
                "user.name=baker",
            ])
            .args(args)
            .current_dir(&k.project)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(done.status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "baker@example.invalid"]);
    git(&["config", "user.name", "baker"]);
    git(&["config", "core.autocrlf", "false"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "kitchen"]);
    git(&["checkout", "-q", "-b", "milestone/proofing"]);
    put(&k.project, PROOFER, "ProofMinutes = 45");
    put(&k.project, MIXER, "FlourPerBatch = 1200");
    std::fs::remove_file(format!("{}/{OVEN}", k.project)).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "proofing box"]);
    git(&["checkout", "-q", "main"]);
    let k2 = k.clone();
    run(async move {
        let root = k2.project.clone();
        merge_delivered_branch(root.clone(), "milestone/proofing".to_owned())
            .await
            .unwrap();
        let changed =
            files_changed_between(root.clone(), "ORIG_HEAD".to_owned(), "HEAD".to_owned())
                .await
                .unwrap();
        index_changed_files(
            Some(k2.code_index()),
            root,
            changed,
            MILESTONE_INTEGRATION,
            INDEX_WAIT_MS,
        )
        .await;
        assert_eq!(k2.keys(), k2.paths(&[MIXER, PROOFER]));
        assert_eq!(k2.text(MIXER), "FlourPerBatch = 1200");
    });
}

#[test]
fn a_run_without_a_lease_what_file_write_writes_is_indexed_under_the_checkouts_path() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let cooling = "Assets/Scripts/Kitchen/CoolingRack.cs";
        let off = register_checkout_code_index(&k.project, k.code_index());
        let first = put(&k.project, PROOFER, "ProofMinutes = 45");
        k.tool_touched(&k.project, &[first]).await;
        // The other spelling of the checkout keys no twin.
        let (holder, at) = (TempDir::new().unwrap(), "checkout");
        link(&k.project, &holder.join(at));
        put(&k.project, cooling, "Slots = 8");
        let real = format!("{}/{cooling}", k.project);
        k.tool_touched(&k.project, &[real]).await;
        off();
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER, PROOFER, cooling]));
    });
}

#[test]
fn a_run_without_a_lease_a_file_edit_answers_with_the_new_content() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let off = register_checkout_code_index(&k.project, k.code_index());
        let file = put(&k.project, MIXER, "FlourPerBatch = 1200");
        k.tool_touched(&k.project, &[file]).await;
        off();
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER]));
        assert_eq!(k.text(MIXER), "FlourPerBatch = 1200");
    });
}

#[test]
fn a_run_without_a_lease_renames_and_deletes_take_files_out() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let moved = "Assets/Scripts/Bakery/DoughMixer.cs";
        let off = register_checkout_code_index(&k.project, k.code_index());
        let at = |rel: &str| format!("{}/{rel}", k.project);
        std::fs::create_dir_all(at("Assets/Scripts/Bakery")).unwrap();
        std::fs::rename(at(MIXER), at(moved)).unwrap();
        k.tool_touched(&k.project, &[at(MIXER), at(moved)]).await;
        assert_eq!(k.keys(), k.paths(&[OVEN, moved]));
        std::fs::remove_file(at(OVEN)).unwrap();
        k.tool_touched(&k.project, &[at(OVEN)]).await;
        assert_eq!(k.keys(), k.paths(&[moved]));
        let bin = "Assets/Scripts/Pantry/FlourBin.cs";
        let tubs = "Assets/Scripts/Pantry/Shelves/DoughTubs.cs";
        k.seed(bin, "FlourSacks = 6");
        k.seed(tubs, "DoughTubs = 4");
        std::fs::remove_dir_all(at("Assets/Scripts/Pantry")).unwrap();
        k.tool_touched(&k.project, &[at(bin), at(tubs)]).await;
        assert_eq!(k.keys(), k.paths(&[moved]));
        off();
    });
}

const GENERATED: [&str; 3] = [
    "Assets/Scripts/Kitchen/LoafComponent.cs",
    "Assets/Scripts/Kitchen/LoafMediator.cs",
    "Assets/Scripts/Kitchen/LoafSystem.cs",
];

fn generate(root: &str) -> Vec<String> {
    GENERATED
        .iter()
        .map(|rel| put(root, rel, "class Loaf {}"))
        .collect()
}

#[test]
fn a_run_without_a_lease_what_the_generators_write_is_indexed() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let off = register_checkout_code_index(&k.project, k.code_index());
        let files = generate(&k.project);
        k.tool_touched(&k.project, &files).await;
        off();
        let mut rels = vec![OVEN, MIXER];
        rels.extend(GENERATED);
        assert_eq!(k.keys(), k.paths(&rels));
    });
}

#[test]
fn a_run_in_a_lease_what_the_generators_write_waits_for_the_publication() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let off = register_checkout_code_index(&k.project, k.code_index());
        let lease = k.lease("lease", &k.project);
        let files = generate(&lease);
        k.tool_touched(&lease, &files).await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER]));
        generate(&k.project);
        k.published(&lease, &k.project, result(&GENERATED)).await;
        off();
        let mut rels = vec![OVEN, MIXER];
        rels.extend(GENERATED);
        assert_eq!(k.keys(), k.paths(&rels));
    });
}

#[test]
fn a_run_in_a_lease_its_file_tools_leave_the_index_alone() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        let off = register_checkout_code_index(&k.project, k.code_index());
        let lease = k.lease("lease", &k.project);
        let files = [
            put(&lease, PROOFER, "ProofMinutes = 45"),
            put(&lease, MIXER, "FlourPerBatch = 1200"),
        ];
        k.tool_touched(&lease, &files).await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER]));
        assert_eq!(k.text(MIXER), "FlourPerBatch = 900");
        put(&k.project, PROOFER, "ProofMinutes = 45");
        put(&k.project, MIXER, "FlourPerBatch = 1200");
        let meta = format!("{PROOFER}.meta");
        put(&k.project, &meta, "guid: 1");
        k.published(&lease, &k.project, result(&[MIXER, PROOFER, &meta]))
            .await;
        off();
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER, PROOFER]));
        assert_eq!(k.text(MIXER), "FlourPerBatch = 1200");
    });
}

#[test]
fn with_no_code_index_nothing_is_touched() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        put(&k.project, PROOFER, "ProofMinutes = 45");
        let lease = k.lease("lease", &k.project);
        index_published_files(
            None,
            lease,
            k.project.clone(),
            result(&[PROOFER]),
            INDEX_WAIT_MS,
        )
        .await;
        assert_eq!(k.keys(), k.paths(&[OVEN, MIXER]));
    });
}

struct Stuck {
    answer: sb_rt::Task<()>,
    asked: RefCell<Vec<(String, String)>>,
    answered: Cell<bool>,
}

#[async_trait::async_trait(?Send)]
impl PublishedCodeIndex for Stuck {
    async fn index_file(&self, path: &str, content: &str) -> Result<(), AppError> {
        self.asked
            .borrow_mut()
            .push((path.to_owned(), content.to_owned()));
        self.answer.clone().await;
        self.answered.set(true);
        Ok(())
    }
    async fn remove_file(&self, _path: &str) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn returns_after_its_wait_when_the_index_does_not_answer_and_the_update_still_finishes() {
    let k = Rc::new(Kitchen::new());
    run(async move {
        put(&k.project, PROOFER, "ProofMinutes = 45");
        let stuck = Rc::new(Stuck {
            answer: sb_rt::Task::pending(),
            asked: RefCell::default(),
            answered: Cell::new(false),
        });
        let lease = native(k.temp.join("no-owner-file"));
        index_published_files(
            Some(stuck.clone()),
            lease,
            k.project.clone(),
            result(&[PROOFER]),
            20.0,
        )
        .await;
        let file = native(format!("{}/{PROOFER}", k.project));
        assert_eq!(
            *stuck.asked.borrow(),
            [(file, "ProofMinutes = 45".to_owned())]
        );
        assert!(!stuck.answered.get());
        stuck.answer.settle(());
        sb_rt::idle().await;
        assert!(stuck.answered.get());
    });
}

#[test]
fn the_checkouts_index_is_the_one_its_live_managers_were_given() {
    let k = Kitchen::new();
    let index = k.code_index();
    let same = |found: Option<CodeIndex>| {
        found.is_some_and(|f| std::ptr::addr_eq(Rc::as_ptr(&f), Rc::as_ptr(&index)))
    };
    assert!(checkout_code_index(&k.project).is_none());
    let runtime = register_checkout_code_index(&k.project, index.clone());
    let agents = register_checkout_code_index(&k.project, index.clone());
    assert!(same(checkout_code_index(&format!("{}/.", k.project))));
    runtime();
    assert!(same(checkout_code_index(&k.project)));
    agents();
    assert!(checkout_code_index(&k.project).is_none());
}
