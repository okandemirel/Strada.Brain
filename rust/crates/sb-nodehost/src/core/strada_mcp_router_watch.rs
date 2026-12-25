//! `core/strada-mcp-router-watch.ts`: keeping the Unity editor router connected. The router
//! connects when asked and not otherwise, so this looks on a slow clock and asks while nothing is
//! connected, except after a disconnect someone asked for. On its own it connects only to an
//! Editor that says it has this project open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::JsString;
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_rt::{Task, Thrown, TimerHandle, detach, set_interval, start};

use super::strada_mcp_project_boundary::path_key;
use super::strada_mcp_tool_loader::McpThrown;

/// `{ projectPath, instanceId? }` of `retarget`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetargetRequest {
    pub project_path: String,
    pub instance_id: Option<String>,
}

/// One entry of `listEditors()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedEditor {
    pub instance_id: Option<String>,
    pub project_path: String,
    /// What comparing the path throws, where it is no text.
    pub no_path: Option<String>,
}

/// What the watch asks of a router.
pub trait WatchedEditorRouter {
    fn initialize(&self) -> Task<Result<(), McpThrown>>;
    /// Whether the object has a `retarget`.
    fn has_retarget(&self) -> bool;
    /// `retarget` as it was before [`follow_requests`](Self::follow_requests): the watch's own
    /// attempts are not requests.
    fn retarget_own(&self, request: RetargetRequest) -> Task<Result<(), McpThrown>>;
    /// `None` where the object has no `listEditors`.
    fn list_editors(&self) -> Option<Result<Vec<ListedEditor>, McpThrown>>;
    /// `disconnect?.()` as it is on the object, patched or not.
    fn disconnect(&self) -> Result<(), McpThrown>;
    fn destroy(&self) -> Result<(), McpThrown>;
    /// Patches `disconnect` and `retarget` on the object so that a request made by anyone is
    /// told here before it is carried out.
    fn follow_requests(&self, on_disconnect: Rc<dyn Fn()>, on_retarget: Rc<dyn Fn()>);
}

/// Reads the router's status into the runtime and says whether it is connected.
pub type IsConnected = Rc<dyn Fn() -> Result<bool, McpThrown>>;

struct State {
    timer: RefCell<Option<TimerHandle>>,
    checking: RefCell<Option<Task<Result<(), McpThrown>>>>,
    stopped: Cell<bool>,
    /// A requested disconnect holds until a connection is asked for.
    detached: Cell<bool>,
}

struct Inner {
    router: Rc<dyn WatchedEditorRouter>,
    project_path: String,
    is_connected: IsConnected,
    state: Rc<State>,
}

#[derive(Clone)]
pub struct EditorRouterWatch(Rc<Inner>);

impl EditorRouterWatch {
    pub fn new(
        router: Rc<dyn WatchedEditorRouter>,
        project_path: String,
        is_connected: IsConnected,
    ) -> Self {
        let state = Rc::new(State {
            timer: RefCell::default(),
            checking: RefCell::default(),
            stopped: Cell::new(false),
            detached: Cell::new(false),
        });
        let (off, on) = (state.clone(), state.clone());
        router.follow_requests(
            Rc::new(move || off.detached.set(true)),
            Rc::new(move || on.detached.set(false)),
        );
        EditorRouterWatch(Rc::new(Inner {
            router,
            project_path,
            is_connected,
            state,
        }))
    }

    pub fn start(&self, interval_ms: f64) {
        let watch = Rc::downgrade(&self.0);
        let timer = set_interval(interval_ms, move || {
            let Some(inner) = watch.upgrade() else { return };
            let check = EditorRouterWatch(inner).check(false);
            detach("strada-mcp-router-watch", async move {
                check.await.map_err(|e| Thrown(e.message.to_string_lossy()))
            });
        });
        timer.unref();
        *self.0.state.timer.borrow_mut() = Some(timer);
    }

    /// One look, and one attempt if nothing is connected. Callers at the same time share it.
    /// `asked` says a person asked for the connection.
    pub fn check(&self, asked: bool) -> Task<Result<(), McpThrown>> {
        if asked {
            self.0.state.detached.set(false);
        }
        if let Some(checking) = self.0.state.checking.borrow().clone() {
            return checking;
        }
        // `attempt(asked).finally(clear)`.
        let attempt = start(attempt(self.0.clone(), asked));
        let checking: Task<Result<(), McpThrown>> = Task::pending();
        *self.0.state.checking.borrow_mut() = Some(checking.clone());
        let (state, settle) = (self.0.state.clone(), checking.clone());
        attempt.react(move |result| {
            state.checking.borrow_mut().take();
            after_finally(settle, result.clone());
        });
        checking
    }

    pub fn stop(&self) {
        self.0.state.stopped.set(true);
        if let Some(timer) = self.0.state.timer.borrow_mut().take() {
            timer.clear();
        }
    }
}

/// The promise `finally` returns settles three microtasks after its callback ran.
pub(crate) fn after_finally<T: Clone + 'static>(run: Task<T>, value: T) {
    let resolved: Task<()> = Task::pending();
    resolved.settle(());
    resolved.react(|()| {});
    let again = resolved.clone();
    resolved.react(move |()| again.react(move |()| run.settle(value)));
}

/// The open Editor that has this project: `Some(None)` when none says so, `None` when the router
/// has no list of them.
fn own_editor(inner: &Inner) -> Result<Option<Option<ListedEditor>>, McpThrown> {
    if inner.project_path.is_empty() {
        return Ok(None);
    }
    let Some(listed) = inner.router.list_editors() else {
        return Ok(None);
    };
    let own = path_key(&inner.project_path);
    for editor in listed? {
        if let Some(message) = &editor.no_path {
            return Err(McpThrown::new(message.as_str()));
        }
        if path_key(&editor.project_path) == own {
            return Ok(Some(Some(editor)));
        }
    }
    Ok(Some(None))
}

async fn attempt(inner: Rc<Inner>, asked: bool) -> Result<(), McpThrown> {
    let state = &inner.state;
    if state.stopped.get() || state.detached.get() || (inner.is_connected)()? {
        return Ok(());
    }
    // `Err(None)` is the return out of the whole function.
    let tried: Result<(), Option<McpThrown>> = async {
        let editor = own_editor(&inner).map_err(Some)?;
        // A person who asks for a connection gets the router's own choice.
        if matches!(editor, Some(None)) && !asked {
            return Err(None);
        }
        // Named by instance: the router compares paths its own way.
        let instance_id = editor
            .flatten()
            .and_then(|e| e.instance_id)
            .filter(|id| !id.is_empty());
        // `retarget` says nothing when no Editor answers; `initialize` warns every time.
        let pending = if inner.router.has_retarget() {
            inner.router.retarget_own(RetargetRequest {
                project_path: inner.project_path.clone(),
                instance_id,
            })
        } else {
            inner.router.initialize()
        };
        pending.await.map_err(Some)
    }
    .await;
    match tried {
        Err(None) => return Ok(()),
        Err(Some(error)) => {
            let meta: Meta = [("error", MetaValue::Data(JsString::into(error.message)))]
                .into_iter()
                .collect();
            let _ = get_logger_safe().debug("Unity editor router: still not connected", Some(meta));
        }
        Ok(()) => {}
    }
    // A connection that landed after shutdown would outlive it, and one that landed after a
    // disconnect would undo it.
    if state.stopped.get() {
        inner.router.destroy()?;
    } else {
        if state.detached.get() {
            inner.router.disconnect()?;
        }
        (inner.is_connected)()?;
    }
    Ok(())
}
