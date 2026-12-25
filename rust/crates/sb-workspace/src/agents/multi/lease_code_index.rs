//! `agents/multi/lease-code-index.ts`: the shared code index, after something changes the
//! checkout's files. What is on disk decides: a file that is there is indexed with its bytes,
//! one that is gone is dropped.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_contracts::AppError;
use sb_contracts::rag::traits::IRAGPipeline;
use sb_contracts::rag::types::is_rag_indexable_file;
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::{Task, race, set_timeout, start};
use sb_security::security::path_guard::{lease_owner_root_of, project_relative_target};

use super::workspace_commit_result::WorkspaceCommitResult;
use crate::fsx;

/// The part of the code index a change to the checkout updates.
#[async_trait::async_trait(?Send)]
pub trait PublishedCodeIndex {
    async fn index_file(&self, file_path: &str, content: &str) -> Result<(), AppError>;
    async fn remove_file(&self, file_path: &str) -> Result<(), AppError>;
}

/// A code index by its handle.
pub type CodeIndex = Rc<dyn PublishedCodeIndex>;

#[async_trait::async_trait(?Send)]
impl<T: IRAGPipeline> PublishedCodeIndex for T {
    async fn index_file(&self, file_path: &str, content: &str) -> Result<(), AppError> {
        IRAGPipeline::index_file(self, file_path, content)
            .await
            .map(drop)
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        IRAGPipeline::remove_file(self, file_path).await
    }
}

/// How long a writer waits for the index before it returns and lets the update finish alone.
pub const INDEX_WAIT_MS: f64 = 30_000.0;

/// What changed the checkout, in the words its logs use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeChange {
    /// Read after "after": "a lease publication".
    pub event: &'static str,
    /// What returns, or stands, while the index lags: "the publication".
    pub subject: &'static str,
}

pub const LEASE_PUBLICATION: TreeChange = TreeChange {
    event: "a lease publication",
    subject: "the publication",
};
pub const LEASE_SALVAGE: TreeChange = TreeChange {
    event: "the salvage of a crashed run's lease",
    subject: "the salvage",
};
pub const CHANGE_REVIEW_UNDO: TreeChange = TreeChange {
    event: "an undo of published changes",
    subject: "the undo",
};
pub const MILESTONE_INTEGRATION: TreeChange = TreeChange {
    event: "a merge of delivered milestone branches",
    subject: "the merge",
};
pub const ACCEPTANCE_CHECKS: TreeChange = TreeChange {
    event: "a write of the campaign's acceptance checks",
    subject: "the write",
};
pub const RUN_FILE_TOOL: TreeChange = TreeChange {
    event: "a run's file tool",
    subject: "the tool",
};

/// How long a file tool waits for the index.
pub const FILE_TOOL_INDEX_WAIT_MS: f64 = 5_000.0;

/// `deleted` entries read `<path> — <reason>`.
const REASON_SEPARATOR: &str = " — ";

fn deleted_path(entry: &str) -> &str {
    entry
        .split_once(REASON_SEPARATOR)
        .map_or(entry, |(file, _)| file)
}

type Registered = Vec<(u64, CodeIndex)>;

thread_local! {
    /// Checkout (resolved) to the indexes registered for it; the last one answers.
    static CHECKOUT_INDEXES: RefCell<HashMap<String, Registered>> = RefCell::default();
    static NEXT_ENTRY: Cell<u64> = const { Cell::new(0) };
}

/// `index` is the code index of `checkout` until the returned function is called.
pub fn register_checkout_code_index(checkout: &str, index: CodeIndex) -> Box<dyn Fn()> {
    let key = fsx::resolve(&[checkout]);
    let entry = NEXT_ENTRY.replace(NEXT_ENTRY.get() + 1);
    CHECKOUT_INDEXES.with_borrow_mut(|all| {
        all.entry(key.clone()).or_default().push((entry, index));
    });
    Box::new(move || {
        CHECKOUT_INDEXES.with_borrow_mut(|all| {
            if let Some(left) = all.get_mut(&key) {
                left.retain(|(registered, _)| *registered != entry);
                if left.is_empty() {
                    all.remove(&key);
                }
            }
        });
    })
}

/// The code index registered for `checkout`, if a lease manager with one serves it.
pub fn checkout_code_index(checkout: &str) -> Option<CodeIndex> {
    let key = fsx::resolve(&[checkout]);
    CHECKOUT_INDEXES.with_borrow(|all| all.get(&key)?.last().map(|(_, index)| index.clone()))
}

/// The files a commit changed in its target: what it wrote, and the deletions it applied.
pub fn published_paths(result: &WorkspaceCommitResult) -> Vec<String> {
    let deleted = result.deleted.iter().map(|e| deleted_path(e).to_owned());
    result.written.iter().cloned().chain(deleted).collect()
}

/// Bring `index` up to date with what a lease commit published into `target`. Never fails.
pub async fn index_published_files(
    index: Option<CodeIndex>,
    lease_path: String,
    target: String,
    result: WorkspaceCommitResult,
    wait_ms: f64,
) {
    let Some(index) = index else { return };
    // Published into another lease: the checkout did not change.
    if lease_owner_root_of(&target).is_some() {
        return;
    }
    let checkout = lease_owner_root_of(&lease_path).unwrap_or_else(|| fsx::resolve(&[&target]));
    start(index_changed_files(
        Some(index),
        checkout,
        published_paths(&result),
        LEASE_PUBLICATION,
        wait_ms,
    ))
    .await;
}

/// A run's file tool changed `touched`. The index is the one registered for the run's own root,
/// and only a checkout has one. Never fails.
pub async fn index_run_file_changes(project_path: String, touched: Vec<String>, wait_ms: f64) {
    let Some(index) = checkout_code_index(&project_path) else {
        return;
    };
    // Filtered first: a directory delete names many files, and each mapping reads the disk.
    let changed = touched
        .iter()
        .filter(|file| is_rag_indexable_file(file))
        .filter_map(|file| project_relative_target(&project_path, file))
        .collect();
    start(index_changed_files(
        Some(index),
        project_path,
        changed,
        RUN_FILE_TOOL,
        wait_ms,
    ))
    .await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Finished {
    Updated,
    Waited,
}

/// The point where a change to `checkout`'s files reaches `index`. `changed` are paths relative
/// to the checkout, every file the writer wrote or removed. Never fails.
pub async fn index_changed_files(
    index: Option<CodeIndex>,
    checkout: String,
    changed: Vec<String>,
    change: TreeChange,
    wait_ms: f64,
) {
    let Some(index) = index else { return };
    let mut rels = LinkedHashSet::new();
    for file in changed {
        if is_rag_indexable_file(&file) && !rels.contains(&file) {
            rels.insert(file);
        }
    }
    if rels.is_empty() {
        return;
    }
    let rels: Vec<String> = rels.into_iter().collect();
    let count = rels.len() as f64;
    let root = fsx::resolve(&[&checkout]);

    let waited: Task<Finished> = Task::pending();
    let done = waited.clone();
    let timer = set_timeout(wait_ms, move || done.settle(Finished::Waited));
    timer.unref();
    let update = start(update_index(index, root.clone(), rels, change));
    let first = race(vec![update, waited]).await;
    if first.value == Finished::Waited {
        let meta: Meta = [
            ("checkout", MetaValue::from(root)),
            ("waitedMs", MetaValue::from(wait_ms)),
            ("files", MetaValue::from(count)),
        ]
        .into_iter()
        .collect();
        // A log call never fails its caller.
        let _ = get_logger_safe().warn(
            format!(
                "Code index update still running after {} — {} returns now, the update finishes on its own",
                change.event, change.subject
            ),
            Some(meta),
        );
    }
    timer.clear();
}

async fn update_index(
    index: CodeIndex,
    checkout: String,
    rels: Vec<String>,
    change: TreeChange,
) -> Finished {
    let (present, gone): (Vec<String>, Vec<String>) = rels
        .into_iter()
        .partition(|rel| fsx::exists(&fsx::resolve(&[&checkout, rel])));
    let mut failures: Vec<String> = Vec::new();
    let mut indexed = 0.0;
    let mut dropped = 0.0;
    for rel in present {
        // One failure is usually the provider: the rest are named as not indexed instead.
        if !failures.is_empty() {
            failures.push(format!("{rel}: not attempted after the failure above"));
            continue;
        }
        let file = fsx::resolve(&[&checkout, &rel]);
        let text = match fsx::io(std::fs::read(&file)).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                failures.push(format!("{rel}: {}", read_error(&e, &file)));
                continue;
            }
        };
        let index = index.clone();
        match start(async move { index.index_file(&file, &text).await }).await {
            Ok(()) => indexed += 1.0,
            Err(error) => failures.push(format!("{rel}: {}", error.message)),
        }
    }
    for rel in gone {
        let file = fsx::resolve(&[&checkout, &rel]);
        let index = index.clone();
        match start(async move { index.remove_file(&file).await }).await {
            Ok(()) => dropped += 1.0,
            Err(error) => failures.push(format!("{rel}: {}", error.message)),
        }
    }
    let logger = get_logger_safe();
    let _ = if failures.is_empty() {
        let meta: Meta = [
            ("checkout", MetaValue::from(checkout)),
            ("indexed", MetaValue::from(indexed)),
            ("dropped", MetaValue::from(dropped)),
        ]
        .into_iter()
        .collect();
        logger.info(
            format!("Code index updated from {}", change.event),
            Some(meta),
        )
    } else {
        let meta: Meta = [
            ("checkout", MetaValue::from(checkout)),
            ("failures", MetaValue::from(failures)),
        ]
        .into_iter()
        .collect();
        logger.warn(
            format!(
                "Files changed by {} did not reach the code index — {} stands; the next full index brings them in",
                change.event, change.subject
            ),
            Some(meta),
        )
    };
    Finished::Updated
}

/// What `readFile` of `fs/promises` says: a directory opens and fails at the read.
fn read_error(e: &std::io::Error, file: &str) -> String {
    if e.kind() == std::io::ErrorKind::IsADirectory {
        return "EISDIR: illegal operation on a directory, read".to_owned();
    }
    fsx::error(e, "open", file).message
}
