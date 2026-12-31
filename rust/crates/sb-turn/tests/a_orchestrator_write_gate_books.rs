//! `src/agents/orchestrator-write-gate.books.test.ts`: what the gate books about an approved
//! write, the totals the large-change limit reads and what an undo can take back.

#![allow(clippy::unwrap_used)]

mod a_common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

use a_common::*;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_memory::memory::unified::user_profile_store::AutonomousDefaultOptions;
use sb_records::tasks::chat_work_store::{ChatWorkStore, chat_work_store};
use sb_records::tasks::task_storage::TaskStorage;
use sb_turn::agents::orchestrator_write_gate::*;
use sb_verify::agents::autonomy::batch_write_gate::{BatchOperation, BatchParse};
use sb_verify::agents::write_judge::{BULK_DELETED_FILES, TrustKind};

const CHAT: &str = "group-7";
const SENDER: &str = "sender-1";

#[derive(Default)]
struct Person {
    answers: RefCell<VecDeque<&'static str>>,
    questions: Cell<usize>,
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Person {
    async fn request_confirmation(&self, _: ConfirmationRequest) -> Result<JsString, AppError> {
        self.questions.set(self.questions.get() + 1);
        // Long enough for calls that run side by side to reach the queue.
        sb_rt::sleep(10.0).await;
        Ok(js(self.answers.borrow_mut().pop_front().unwrap_or("Yes")))
    }
}

impl Channel for Person {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

struct Never;

impl AutonomyPolicy for Never {
    fn is_autonomous_active(&self, _: &str, _: Option<&str>) -> bool {
        false
    }
}

struct Project {
    root: PathBuf,
    dir: String,
    storage: TaskStorage,
    person: Rc<Person>,
    host: ChatWriteHost,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = self.storage.close();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn chat_project(name: &str) -> Rc<Project> {
    let root =
        std::env::temp_dir().join(format!("strada-gate-books-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let root = sb_log::node_fs::canonicalize(root).unwrap();
    let dir = root.to_str().unwrap().to_owned();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = TaskStorage::new(db.clone(), format!("{dir}/tasks.db"))
        .with_strada_home(format!("{dir}/home"));
    storage.initialize().unwrap();
    let person = Rc::new(Person::default());
    let next = Cell::new(0);
    let host = ChatWriteHost {
        channel: Rc::clone(&person) as Rc<dyn Channel>,
        can_request_confirmation: None,
        dm_policy: Rc::new(Never),
        profiles: None,
        autonomous_default: AutonomousDefaultOptions {
            enabled: false,
            hours: 24.0,
            now: None,
        },
        require_confirmation: true,
        source_project_path: dir.clone(),
        chat_work: Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string()))),
        random_uuid: Rc::new(move || {
            next.set(next.get() + 1);
            format!("uuid-{}", next.get())
        }),
    };
    Rc::new(Project {
        root,
        dir,
        storage,
        person,
        host,
    })
}

impl Project {
    fn put(&self, path: &str, content: &str) {
        let full = self.root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }

    /// The project under git, with these files committed.
    fn commit(&self, paths: &[String]) {
        let git = |args: &[&str]| {
            let mut command = Command::new("git");
            command
                .args([
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "user.name=t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&self.root)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            for (name, _) in std::env::vars_os() {
                if name.to_string_lossy().starts_with("GIT_") {
                    command.env_remove(name);
                }
            }
            assert!(command.status().unwrap().success(), "git {args:?}");
        };
        for path in paths {
            self.put(path, "before\n");
        }
        git(&["init", "-q"]);
        let mut add = vec!["add"];
        add.extend(paths.iter().map(String::as_str));
        git(&add);
        git(&["commit", "-qm", "seed"]);
    }

    /// A chat request's task row, as the router leaves it.
    fn task(&self, id: &str) -> String {
        let now = sb_rt::date_now();
        self.storage
            .save(&Task {
                estimated_cost_usd: None,
                id: id.to_owned(),
                chat_id: CHAT.to_owned(),
                channel_type: "telegram".to_owned(),
                conversation_id: None,
                monitor_scope: None,
                user_id: Some(SENDER.to_owned()),
                goal_root_id: None,
                agent_id: None,
                campaign_id: None,
                title: "gate".into(),
                status: TaskStatus::Executing,
                prompt: "gate".into(),
                result: None,
                verification: None,
                error: None,
                progress: Vec::new(),
                created_at: now,
                updated_at: now,
                cancel_reason: None,
                completed_at: None,
                parent_id: None,
                origin: None,
                trigger_name: None,
                workspace_policy: None,
                supervisor_mode: None,
                goal_tree: None,
                force_shared_planning: None,
                user_content: None,
                attachments: None,
                orchestrator: None,
            })
            .unwrap();
        note_waiting_person(&self.host.chat_work, id, None, None, Some(SENDER)).unwrap();
        id.to_owned()
    }

    fn store(&self) -> Rc<ChatWorkStore> {
        (self.host.chat_work)().unwrap()
    }

    fn questions(&self) -> usize {
        self.person.questions.get()
    }

    fn streak(&self, kind: TrustKind) -> f64 {
        self.store().streak(&self.dir, SENDER, kind).unwrap()
    }

    fn complete(&self, id: &str) {
        self.storage.update_result(id, &js("Done.")).unwrap();
    }

    fn block(&self, id: &str) {
        self.storage.update_blocked(id, &js("blocked")).unwrap();
    }

    fn undo(&self, path: &str) {
        self.store()
            .forget_undone(&self.dir, &[path.to_owned()])
            .unwrap();
    }
}

/// One call of `run_id` that dispatches these operations; true when it may run. The call is
/// started here, so that calls made one after another run side by side.
fn call(project: &Project, run_id: &str, operations: Vec<BatchOperation>) -> sb_rt::Task<bool> {
    let call = ChatWriteCall {
        mode: "background".to_owned(),
        chat_id: CHAT.to_owned(),
        user_id: Some(SENDER.to_owned()),
        run_id: None,
        tool_category: None,
        tool_name: "batch_execute".to_owned(),
        input: sb_js::json::Value::Object(object("{}")),
        dispatched: Some(BatchParse::Ok { operations }),
        is_write: Rc::new(|_| true),
        signal: None,
        project_path: project.dir.clone(),
        host: project.host.clone(),
    };
    with_chat_work(
        &project.host.chat_work,
        project.host.clone(),
        ChatWorkContext {
            chat_id: CHAT.to_owned(),
            user_id: Some(SENDER.to_owned()),
            task_run_id: Some(run_id.to_owned()),
            identity_key: None,
            answering: false,
        },
        move || async move {
            let ruling = rule_on_chat_write(call).await.unwrap();
            ruling.is_none_or(|ruling| ruling.refusal.is_none())
        },
    )
    .unwrap()
}

fn operation(tool: &str, path: &str, content: Option<&str>) -> BatchOperation {
    let content = content.map_or(String::new(), |c| format!(r#","content":"{c}""#));
    BatchOperation {
        tool: tool.to_owned(),
        input: object(&format!(r#"{{"path":"{path}"{content}}}"#)),
    }
}

fn deletes(paths: &[String]) -> Vec<BatchOperation> {
    paths
        .iter()
        .map(|path| operation("file_delete", path, None))
        .collect()
}

fn names(count: usize) -> Vec<String> {
    (0..count).map(|i| format!("notes/n{i}.txt")).collect()
}

#[test]
fn counts_them_together_eight_nodes_deleting_at_once_are_asked_once_and_a_no_holds() {
    run(async {
        let project = chat_project("side-by-side");
        let files = names(96);
        project.commit(&files);
        project.person.answers.borrow_mut().push_back("No");
        let id = project.task("task_side_by_side");

        let calls: Vec<_> = (0..8)
            .map(|n| {
                call(
                    &project,
                    &format!("{id}:n{n}"),
                    deletes(&files[n * 12..n * 12 + 12]),
                )
            })
            .collect();
        let mut ran = 0;
        for one in calls {
            ran += usize::from(one.await);
        }

        assert_eq!(project.questions(), 1);
        assert_eq!(ran, BULK_DELETED_FILES / 12);
    });
}

/// A task that deletes one file nothing keeps a copy of.
async fn delete_loose(project: &Project, id: &str) {
    let path = format!("loose/{id}.txt");
    project.put(&path, "before\n");
    project.task(id);
    assert!(call(project, id, deletes(&[path])).await);
}

#[test]
fn takes_the_trust_back_when_its_task_is_blocked_not_completed() {
    run(async {
        let project = chat_project("blocked");
        for id in ["one", "two", "three"] {
            delete_loose(&project, id).await;
            project.complete(id);
        }
        delete_loose(&project, "stuck").await;
        assert_eq!(project.questions(), 3);
        project.block("stuck");

        project.undo("loose/stuck.txt");

        assert_eq!(project.streak(TrustKind::UnkeptDelete), 0.0);
    });
}

#[test]
fn while_the_task_still_runs_the_yes_does_not_count_when_the_task_completes() {
    run(async {
        let project = chat_project("running");
        delete_loose(&project, "one").await;
        project.complete("one");
        delete_loose(&project, "two").await;

        project.undo("loose/two.txt");
        project.complete("two");

        assert_eq!(project.streak(TrustKind::UnkeptDelete), 0.0);
    });
}

fn takes_a_large_change_back_for(name: &str, undone: &'static str) {
    let name = name.to_owned();
    run(async move {
        let project = chat_project(&name);
        let files = names(80);
        project.commit(&files);
        let id = project.task("task_large");
        for path in &files {
            let write = operation("file_write", path, Some("after"));
            assert!(call(&project, &id, vec![write]).await);
            project.put(path, "after\n");
        }
        project.complete(&id);
        assert_eq!(
            (project.questions(), project.streak(TrustKind::LargeChange)),
            (1, 1.0)
        );

        project.undo(undone);

        assert_eq!(project.streak(TrustKind::LargeChange), 0.0);
    });
}

#[test]
fn takes_a_large_change_back_for_any_of_its_files_one_changed_before_the_question() {
    takes_a_large_change_back_for("large-before", "notes/n0.txt");
}

#[test]
fn takes_a_large_change_back_for_any_of_its_files_one_that_the_question_named() {
    takes_a_large_change_back_for("large-named", "notes/n50.txt");
}

#[test]
fn takes_a_large_change_back_for_any_of_its_files_one_changed_after_the_yes() {
    takes_a_large_change_back_for("large-after", "notes/n79.txt");
}
