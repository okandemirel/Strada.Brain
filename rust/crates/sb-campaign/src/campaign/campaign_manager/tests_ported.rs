//! Cases of `find-for-status.test.ts`, `campaign-status-failed.test.ts` and
//! `scope-settle-manager.test.ts` that earlier units left for this file.
//!
//! The first original hands the manager mocked storage lists; here the same campaigns are
//! rows of a real database.

use super::*;
use crate::campaign::campaign_manager::player_verification::unmeasurable_proof;
use sb_acceptance::campaign::scope_types::{
    AcceptanceAuthorLike, AcceptanceCompileError, AcceptanceSource, AcceptanceWriteContext,
    AcceptanceWriteResult, RequirementRow, SuiteAnswer,
};

/// A manager on a fresh project, and a way to put rows under it.
struct Fixture {
    run: Run,
}

impl Fixture {
    fn new(options: &[(&str, f64)]) -> Self {
        let root = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let db_path = format!("{}/campaigns.db", root.path());
        drop(
            CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap(),
        );
        let handle = db.open(&db_path).unwrap();
        let run = Run {
            whole: false,
            world: Rc::default(),
            random: Rc::new(Cell::new(7)),
            side: Side {
                db: db.clone(),
                handle,
                base: sb_rt::date_now(),
            },
            db,
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
            root,
            options: Value::Object(
                options
                    .iter()
                    .map(|(k, v)| (k.to_string(), Value::from(*v)))
                    .collect(),
            ),
        };
        Self { run }
    }

    fn save(&self, id: &str, chat: &str, state: &str, updated_at: f64, project: Option<&str>) {
        let project = project.map_or_else(|| self.run.project(), ToOwned::to_owned);
        let milestones = r#"[{"id":"m1","title":"Harbour","prompt":"p","status":"running","attempts":1,"taskId":"task_1"}]"#;
        self.run.side.exec(&format!(
            "INSERT INTO campaigns (id, chat_id, channel_type, user_id, project_root, state, \
             draft_attempts, milestones_json, current_milestone, created_at, updated_at) VALUES \
             ('{id}', '{chat}', 'web', 'u', '{project}', '{state}', 0, '{milestones}', 0, 1, {updated_at})"
        ));
    }
}

fn found(manager: &CampaignManager, chat: Option<&str>) -> Option<String> {
    manager.find_for_status(chat).unwrap().map(|c| c.id.clone())
}

#[test]
fn prefers_the_active_campaign_on_the_asking_chat_then_any_active_one_on_the_project() {
    sb_rt::run(async {
        let fixture = Fixture::new(&[]);
        fixture.save("tg", "tg-chat", "executing", 5.0, None);
        fixture.save("web", "web-chat", "executing", 9.0, None);
        let manager = fixture.run.manager();
        assert_eq!(found(&manager, Some("tg-chat")).as_deref(), Some("tg"));
        assert_eq!(found(&manager, Some("other-chat")).as_deref(), Some("web"));
        assert_eq!(found(&manager, None).as_deref(), Some("web"));
    })
    .unwrap();
}

#[test]
fn falls_back_to_the_newest_terminal_campaign_of_this_project_ignoring_other_projects() {
    sb_rt::run(async {
        let fixture = Fixture::new(&[]);
        fixture.save("old", "chat", "done", 3.0, None);
        fixture.save("newer", "chat", "failed", 8.0, None);
        fixture.save("elsewhere", "chat", "failed", 99.0, Some("/other"));
        let manager = fixture.run.manager();
        assert_eq!(found(&manager, Some("any")).as_deref(), Some("newer"));
        let other_only = Fixture::new(&[]);
        other_only.save("elsewhere", "chat", "failed", 99.0, Some("/other"));
        assert_eq!(found(&other_only.run.manager(), Some("any")), None);
    })
    .unwrap();
}

#[test]
fn describe_status_carries_the_manager_s_own_limits_and_resolves_the_milestone_task() {
    sb_rt::run(async {
        let limits = [
            ("maxMilestoneAttempts", 2.0),
            ("milestoneTimeBoxMs", 1000.0),
        ];
        let fixture = Fixture::new(&limits);
        fixture.save("live", "chat", "executing", 1.0, None);
        let mut task = fixture.run.world.new_task("task_1", "chat");
        task.status = TaskStatus::Executing;
        fixture.run.world.tasks.borrow_mut().push(task);
        let manager = fixture.run.manager();
        let snapshot = manager.describe_status(Some("chat")).unwrap().unwrap();
        assert_eq!(snapshot.id, "live");
        assert_eq!(snapshot.milestone_time_box_ms, 1000.0);
        assert_eq!(snapshot.milestones.len(), 1);
        assert_eq!(snapshot.milestones[0].id, "m1");
        assert_eq!(snapshot.milestones[0].max_attempts, 2.0);
        let task = snapshot.current_task.unwrap();
        assert_eq!(task.id, "task_1");
        assert_eq!(task.status, "executing");
        let empty = Fixture::new(&[]);
        assert!(
            empty
                .run
                .manager()
                .describe_status(Some("chat"))
                .unwrap()
                .is_none()
        );
    })
    .unwrap();
}

#[test]
fn a_failed_campaign_is_the_one_described_over_an_older_delivered_one() {
    sb_rt::run(async {
        let fixture = Fixture::new(&[]);
        fixture.save("delivered", "chat", "done", 100.0, None);
        fixture.save("stopped", "chat", "failed", 200.0, None);
        let snapshot = fixture.run.manager().describe_status(Some("chat")).unwrap();
        assert_eq!(snapshot.map(|s| s.id), Some("stopped".to_owned()));
    })
    .unwrap();
}

#[test]
fn a_failed_campaign_is_found_past_many_campaigns_of_other_projects() {
    sb_rt::run(async {
        let fixture = Fixture::new(&[]);
        fixture.save("stopped", "chat", "failed", 1.0, None);
        for i in 0..60 {
            let later = sb_rt::date_now() + 1000.0 + f64::from(i);
            fixture.save(
                &format!("elsewhere-{i}"),
                "chat",
                "done",
                later,
                Some("/other"),
            );
        }
        let manager = fixture.run.manager();
        assert_eq!(found(&manager, Some("chat")).as_deref(), Some("stopped"));
    })
    .unwrap();
}

#[test]
fn a_failed_campaign_is_the_one_a_waiver_is_aimed_at() {
    sb_rt::run(async {
        let fixture = Fixture::new(&[]);
        fixture.save("stopped", "chat", "failed", 200.0, None);
        fixture
            .run
            .manager()
            .waive_by_command("chat", "u", &"G-04".into(), &"cut from this release".into())
            .await
            .unwrap();
        sb_rt::idle().await;
        let told: Vec<String> = fixture
            .run
            .world
            .log
            .borrow()
            .iter()
            .filter_map(|e| e.as_array().and_then(|e| e.get(2)).map(string))
            .collect();
        assert!(
            told.join("\n")
                .contains("`stopped` has no requirement ledger yet"),
            "{told:?}"
        );
    })
    .unwrap();
}

#[test]
fn the_check_fault_wording_revives_twice_and_then_asks_a_person() {
    let unmeasurable =
        |text: &str| unmeasurable_proof(&text.encode_utf16().collect::<Vec<_>>()).unwrap();
    assert!(unmeasurable(
        "system-written acceptance checks could not be made to work for 2 row(s), so a person decides"
    ));
    assert!(unmeasurable(
        "the acceptance run was not admitted: no acceptance runner is configured"
    ));
    assert!(!unmeasurable("2 GDD row(s) not passing on abcdef12: EF-1"));
}

#[test]
fn a_failed_campaign_stays_out_of_the_list_the_boot_sweep_reads() {
    sb_rt::run(async {
        let fixture = Fixture::new(&[]);
        fixture.save("stopped", "chat", "failed", 200.0, None);
        let manager = fixture.run.manager();
        assert!(
            manager
                .storage
                .list_recent_terminal(Some(50.0), false)
                .unwrap()
                .is_empty()
        );
    })
    .unwrap();
}

struct Writer;

#[async_trait::async_trait(?Send)]
impl AcceptanceAuthorLike for Writer {
    async fn write(
        &self,
        _rows: &[RequirementRow],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        unreachable!()
    }
    async fn regenerate(
        &self,
        _row: &RequirementRow,
        _problems: &[JsString],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        unreachable!()
    }
    async fn repair_compile(
        &self,
        _file: &AcceptanceSource,
        _errors: &[AcceptanceCompileError],
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        unreachable!()
    }
    async fn rebind(
        &self,
        _row: &RequirementRow,
        _body: &JsString,
        _surface: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        unreachable!()
    }
    async fn revise(
        &self,
        _row: &RequirementRow,
        _body: &JsString,
        _reason: &JsString,
        _failure_message: &JsString,
        _ctx: &AcceptanceWriteContext,
    ) -> Result<AcceptanceWriteResult, AppError> {
        unreachable!()
    }
    fn describe(&self) -> String {
        "writer-provider:writer-model (configured)".to_owned()
    }
}

/// `campaign-manager-scope-wiring.test.ts`: (mode, writer, runner) of each of its three managers.
#[test]
fn the_scope_gate_reports_what_it_was_given() {
    sb_rt::run(async {
        let wiring = |manager: &CampaignManager| {
            let w = manager.scope_gate_wiring();
            (w.mode.as_str(), w.writer, w.runner)
        };
        let fixture = Fixture::new(&[]);
        assert_eq!(wiring(&fixture.run.manager()), ("off", None, false));
        let given = fixture.run.manager_with(|options| {
            options.scope_gate_mode = Some(ScopeGateMode::Shadow);
            options.acceptance_author = Some(Rc::new(Writer));
            options.run_acceptance_suite = Some(Rc::new(|_, _, _| {
                Box::pin(async {
                    Ok(SuiteAnswer {
                        receipt: Some("r".into()),
                        detail: None,
                        content: None,
                    })
                })
            }));
        });
        assert_eq!(
            wiring(&given),
            (
                "shadow",
                Some("writer-provider:writer-model (configured)".to_owned()),
                true
            )
        );
        let no_writer = fixture.run.manager_with(|options| {
            options.scope_gate_mode = Some(ScopeGateMode::On);
        });
        assert_eq!(wiring(&no_writer), ("on", None, false));
    })
    .unwrap();
}

/// `campaign-manager-dispose.test.ts`, "detaches from task events and closes its store".
#[test]
fn dispose_detaches_from_task_events_and_closes_its_store() {
    sb_rt::run(async {
        let fixture = Fixture::new(&[]);
        let manager = fixture.run.manager();
        let listening = || fixture.run.world.listeners.borrow().len();
        manager.attach_events();
        assert_eq!(listening(), 4);
        manager.dispose().unwrap().await;
        assert_eq!(listening(), 0);
        assert!(!manager.storage.is_open());
        // Idempotent, and a late attach does not resubscribe a disposed manager.
        manager.dispose().unwrap().await;
        manager.attach_events();
        assert_eq!(listening(), 0);
    })
    .unwrap();
}
