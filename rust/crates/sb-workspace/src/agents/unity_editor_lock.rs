//! `agents/unity-editor-lock.ts`: the Unity editor is one process driving one project; this is
//! the queue in front of it. Callers queue, and none is refused for being second.

use std::cell::RefCell;

use sb_log::logger::{Meta, MetaValue, get_logger};
use sb_rt::{Task, date_now, start, yield_now};

use crate::error::Result;

/// Tools that drive the editor rather than merely read a file the editor wrote.
const EDITOR_EXCLUSIVE_PREFIXES: [&str; 3] = ["unity_verify", "unity_compile", "unity_playmode"];
/// Batch-mode Unity runs: each is a full Unity process with a fresh Library import.
const EDITOR_EXCLUSIVE_NAMES: [&str; 6] = [
    "unity_prerender_frames",
    "unity_playthrough",
    "unity_scene_build",
    "unity_build_player",
    "unity_run_player",
    "unity_install_player",
];

/// Does this tool need the editor to itself?
pub fn is_unity_editor_exclusive_tool(tool_name: &str) -> bool {
    EDITOR_EXCLUSIVE_NAMES.contains(&tool_name)
        || EDITOR_EXCLUSIVE_PREFIXES
            .iter()
            .any(|prefix| tool_name.starts_with(prefix))
}

thread_local! {
    /// Settles when the current holder has released; `None` before the first caller.
    static QUEUE_TAIL: RefCell<Option<Task<()>>> = const { RefCell::new(None) };
    /// The tool currently in the editor, so a waiter can say what it waited behind.
    static CURRENT_HOLDER: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// What a caller waited for. Reported only when it actually waited.
#[derive(Clone, Debug, PartialEq)]
pub struct UnityEditorWait {
    pub waited_ms: f64,
    pub behind: String,
}

/// `release()` of the original, run however the holder leaves.
struct Release(Task<()>);

impl Drop for Release {
    fn drop(&mut self) {
        CURRENT_HOLDER.set(None);
        self.0.settle(());
    }
}

/// Run `run` with exclusive use of the editor, queueing behind any call already holding it. The
/// lock is released however `run` ends, and its error reaches the caller unchanged.
pub async fn with_unity_editor_lock<T, F>(
    tool_name: String,
    run: impl FnOnce() -> F,
    on_wait: Option<Box<dyn FnOnce(UnityEditorWait)>>,
) -> T
where
    T: Clone + 'static,
    F: Future<Output = T> + 'static,
{
    let mine: Task<()> = Task::pending();
    let predecessor = QUEUE_TAIL.replace(Some(mine.clone())).unwrap_or_else(|| {
        let resolved = Task::pending();
        resolved.settle(());
        resolved
    });

    let behind = CURRENT_HOLDER.with_borrow(Clone::clone);
    let wait_start = date_now();
    let release = Release(mine);
    predecessor.await;
    // The `.catch(...)` between the predecessor and the await.
    yield_now().await;
    if let (Some(behind), Some(on_wait)) = (behind, on_wait) {
        on_wait(UnityEditorWait {
            waited_ms: date_now() - wait_start,
            behind,
        });
    }

    CURRENT_HOLDER.set(Some(tool_name));
    let out = start(run()).await;
    drop(release);
    out
}

/// Log the wait at the call site's chat and tool, so a slow verify is explainable.
pub fn log_unity_editor_wait(tool_name: &str, chat_id: &str, wait: &UnityEditorWait) -> Result<()> {
    let meta: Meta = [
        ("chatId", MetaValue::from(chat_id)),
        ("tool", MetaValue::from(tool_name)),
        ("behind", MetaValue::from(wait.behind.as_str())),
        ("waitedMs", MetaValue::from(wait.waited_ms)),
    ]
    .into_iter()
    .collect();
    get_logger()?.info("Waited for the Unity editor", Some(meta))?;
    Ok(())
}
