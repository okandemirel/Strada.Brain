//! Counterparts of the cases of `src/core/strada-mcp-router-watch.test.ts`. Fake timers there,
//! virtual time here.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/strada.rs"]
mod strada;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use sb_contracts::agents::tools::tool_core_interface::ToolCategory;
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_nodehost::core::strada_mcp_router_watch::{ListedEditor, RetargetRequest};
use sb_nodehost::core::strada_mcp_tool_loader::{
    EditorRouter, McpToolMetadata, MetadataMap, StradaMcpRuntime,
};
use sb_rt::{Task, sleep, use_virtual_time};
use strada::{Editor, FakeRouter, runtime_over};

struct Started {
    runtime: Rc<StradaMcpRuntime>,
    router: Rc<FakeRouter>,
    metadata: MetadataMap,
}

impl Started {
    fn offered(&self) -> Option<bool> {
        self.metadata.borrow()[0].1.available
    }

    fn attempts(&self) -> usize {
        self.router.attempts.borrow().len()
    }

    fn last_attempt(&self) -> Option<RetargetRequest> {
        self.router.attempts.borrow().last().cloned().flatten()
    }

    async fn reconnect(&self, asked: bool) -> bool {
        self.runtime
            .clone()
            .try_lazy_reconnect(asked)
            .await
            .unwrap()
    }
}

/// What the registry holds of the one tool.
fn registry_metadata(requires_bridge: Option<bool>) -> ToolMetadata {
    ToolMetadata {
        name: "unity_create_scene".to_owned(),
        description: String::new(),
        category: ToolCategory::File,
        dangerous: false,
        requires_confirmation: false,
        read_only: false,
        read_only_inferred: None,
        dependencies: None,
        control_plane_only: None,
        requires_bridge,
        installed: None,
        available: None,
        availability_reason: None,
    }
}

fn bridge_tool() -> McpToolMetadata {
    McpToolMetadata {
        requires_bridge: Some(true),
        ..McpToolMetadata::default()
    }
}

async fn start_runtime(router: Rc<FakeRouter>, auto_connect: bool, project_path: &str) -> Started {
    let as_router: Rc<dyn EditorRouter> = router.clone();
    let runtime = runtime_over(project_path, auto_connect, Some(as_router), None);
    let metadata: MetadataMap = Rc::new(RefCell::new(vec![(
        "unity_create_scene".to_owned(),
        registry_metadata(Some(true)),
    )]));
    runtime.bind_tool_metadata_map(metadata.clone());
    runtime.register_tool("unity_create_scene", &bridge_tool());
    runtime.clone().start().await.unwrap();
    Started {
        runtime,
        router,
        metadata,
    }
}

fn run(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(async move {
        use_virtual_time();
        case.await;
    })
    .unwrap();
}

fn editor(open: bool) -> Rc<Editor> {
    let editor = Rc::new(Editor::default());
    editor.open.set(open);
    editor
}

fn listed(instance_id: &str, project_path: &str) -> ListedEditor {
    ListedEditor {
        instance_id: Some(instance_id.to_owned()),
        project_path: project_path.to_owned(),
        no_path: None,
    }
}

#[test]
fn is_made_when_the_editor_opens_after_the_start_and_noticed_when_it_closes() {
    run(async {
        let editor = editor(false);
        let t = start_runtime(FakeRouter::new(editor.clone()), true, "/tmp/harbor").await;
        assert_eq!(t.offered(), Some(false));
        editor.open.set(true);
        sleep(60_000.0).await;
        assert_eq!(t.offered(), Some(true));
        editor.open.set(false);
        sleep(60_000.0).await;
        assert_eq!(t.offered(), Some(false));
        t.runtime.shutdown().unwrap();
    });
}

#[test]
fn is_made_at_once_when_a_reconnect_is_asked_for() {
    run(async {
        let editor = editor(false);
        let t = start_runtime(FakeRouter::new(editor.clone()), true, "/tmp/harbor").await;
        editor.open.set(true);
        assert!(t.reconnect(false).await);
        assert_eq!(t.offered(), Some(true));
        t.runtime.shutdown().unwrap();
    });
}

#[test]
fn stays_down_after_a_requested_disconnect_until_a_connection_is_asked_for() {
    run(async {
        let t = start_runtime(FakeRouter::new(editor(true)), true, "/tmp/harbor").await;
        t.router.request_disconnect();
        sleep(180_000.0).await;
        // The same for a reconnect nobody asked for by hand (capability self-healing).
        assert!(!t.reconnect(false).await);
        assert_eq!(t.offered(), Some(false));
        assert!(t.reconnect(true).await);
        assert_eq!(t.offered(), Some(true));
        t.runtime.shutdown().unwrap();
    });
}

#[test]
fn is_kept_again_once_the_router_is_asked_to_connect_as_unity_editor_route_does() {
    run(async {
        let editor = editor(true);
        let t = start_runtime(FakeRouter::new(editor.clone()), true, "/tmp/harbor").await;
        t.router.request_disconnect();
        t.router.retarget().await;
        editor.open.set(false);
        sleep(60_000.0).await;
        editor.open.set(true);
        sleep(60_000.0).await;
        assert_eq!(t.offered(), Some(true));
        t.runtime.shutdown().unwrap();
    });
}

#[test]
fn stays_down_when_the_disconnect_arrives_while_an_attempt_is_under_way() {
    run(async {
        let editor = editor(false);
        let t = start_runtime(FakeRouter::new(editor.clone()), true, "/tmp/harbor").await;
        let gate: Task<()> = Task::pending();
        *t.router.gate.borrow_mut() = Some(gate.clone());
        editor.open.set(true);
        sleep(60_000.0).await;
        t.router.request_disconnect();
        gate.settle(());
        sleep(60_000.0).await;
        assert_eq!(t.offered(), Some(false));
        t.runtime.shutdown().unwrap();
    });
}

#[test]
fn is_left_alone_after_shutdown_and_never_made_on_its_own_with_auto_connect_off() {
    run(async {
        let stopped = start_runtime(FakeRouter::new(editor(false)), true, "/tmp/harbor").await;
        stopped.runtime.shutdown().unwrap();
        let manual = start_runtime(FakeRouter::new(editor(false)), false, "/tmp/harbor").await;
        let before = (stopped.attempts(), manual.attempts());
        sleep(180_000.0).await;
        assert_eq!((stopped.attempts(), manual.attempts()), before);
        manual.runtime.shutdown().unwrap();
    });
}

#[test]
fn is_never_one_that_has_another_project_open() {
    run(async {
        let editor = editor(false);
        *editor.listed.borrow_mut() = Some(Vec::new());
        let t = start_runtime(FakeRouter::new(editor.clone()), true, "/tmp/harbor").await;
        let at_start = t.attempts();
        let add = |id: &str, path: &str| {
            editor
                .listed
                .borrow_mut()
                .get_or_insert_default()
                .push(listed(id, path));
        };
        add("other-1", "/tmp/other-game");
        sleep(180_000.0).await;
        assert_eq!(t.attempts(), at_start);
        assert_eq!(t.offered(), Some(false));
        add("harbor-1", "/tmp/harbor");
        sleep(60_000.0).await;
        assert_eq!(
            t.last_attempt(),
            Some(RetargetRequest {
                project_path: "/tmp/harbor".to_owned(),
                instance_id: Some("harbor-1".to_owned()),
            })
        );
        assert_eq!(t.offered(), Some(true));
        t.runtime.shutdown().unwrap();
    });
}

#[test]
fn is_still_the_router_s_own_choice_when_a_person_asks_to_reconnect() {
    run(async {
        let editor = editor(false);
        *editor.listed.borrow_mut() = Some(vec![listed("other-1", "/tmp/other-game")]);
        let router = FakeRouter::new(editor);
        router.initialize_does_nothing.set(true);
        let t = start_runtime(router, true, "/tmp/harbor").await;
        assert!(t.reconnect(true).await);
        assert_eq!(
            t.last_attempt(),
            Some(RetargetRequest {
                project_path: "/tmp/harbor".to_owned(),
                instance_id: None,
            })
        );
        t.runtime.shutdown().unwrap();
    });
}

#[test]
fn is_the_one_with_this_project_under_another_spelling_of_its_path() {
    let root = TempDir::new("watch-project");
    let harbor = root.dir("harbor");
    let link = root.at("link");
    std::os::unix::fs::symlink(&harbor, &link).unwrap();
    run(async move {
        let editor = editor(false);
        *editor.listed.borrow_mut() = Some(vec![listed("harbor-1", &harbor)]);
        let router = FakeRouter::new(editor);
        router.initialize_does_nothing.set(true);
        let t = start_runtime(router, true, &link).await;
        sleep(60_000.0).await;
        assert_eq!(t.offered(), Some(true));
        t.runtime.shutdown().unwrap();
    });
}
