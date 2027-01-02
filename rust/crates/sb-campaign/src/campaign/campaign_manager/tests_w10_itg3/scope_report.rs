//! `src/campaign/campaign-scope-report.test.ts`: what a person sees of the scope gate. Each case
//! starts from the rows the original stored and compares what the original said and stored
//! (`fixtures/sb-app/W10-ITG3/scope-report.ts`).

use std::path::Path;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_status::format_campaign_status;
use sb_acceptance::campaign::campaign_status::{
    BuildCampaignStatusOptions, ScopeGateWiring, build_campaign_status,
};
use sb_acceptance::campaign::campaign_storage::codec::decode_green_input;
use sb_acceptance::campaign::scope_report::{TEST_ROW_KINDS, owned_rows, row_blocks};
use sb_acceptance::campaign::scope_types::Judgement;
use sb_acceptance::campaign::scope_verdict::judge_milestone;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_js::json::Value;
use sb_sqlite::{Param, all, open_database, run, run_bound};

use super::super::tests_camt4::{Rig, lossy, run_test};
use super::super::{CampaignCell, CampaignManager};

pub(super) const ID: &str = "campaign_scope_1";

pub(super) fn recorded_cases(file: &str) -> Vec<sb_replay::Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-ITG3");
    sb_replay::load(&path.join(file)).unwrap()
}

fn taken(found: sb_replay::Case) -> (Value, Vec<Value>, Vec<String>) {
    let name = found.name;
    let sb_replay::Outcome::Ok(out) = found.expect else {
        panic!("{name} threw in the original");
    };
    let steps = out.get("steps").and_then(Value::as_array).unwrap().to_vec();
    let told = out.get("told").and_then(Value::as_array).unwrap();
    let told = told.iter().map(string).collect();
    (found.input, steps, told)
}

pub(super) fn string(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

/// Stored rows with a time of this test's own run written as the recording's, and no
/// other: a time that was there before must still be the same.
fn timeless(value: &str, since: f64) -> String {
    let own = since..=sb_rt::date_now();
    let mut masked = String::new();
    let mut digits = String::new();
    for c in value.chars().chain(['\n']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let at: f64 = digits.parse().unwrap_or(0.0);
        if own.contains(&at) {
            masked.push_str("1800000000000");
        } else {
            masked.push_str(&digits);
        }
        digits.clear();
        masked.push(c);
    }
    masked
}

/// The day a waiver was made on in the recording, or by this test's run, as one word; a day
/// that was there before must still be the same.
pub(super) fn dateless(text: &str) -> String {
    let now = sb_rt::date_now();
    // A run may pass midnight.
    let own = [now - 600_000.0, now].map(|at| sb_js::date::to_iso_string(at).unwrap());
    let days = own
        .iter()
        .map(|at| at.split_once('T').unwrap().0)
        .chain(["2027-01-15"]);
    days.fold(text.to_owned(), |text, day| {
        text.replace(&format!("(u1, {day})"), "(u1, DAY)")
    })
}

pub(super) struct World {
    pub(super) rig: Rig,
    pub(super) manager: Rc<CampaignManager>,
    pub(super) steps: std::vec::IntoIter<Value>,
    told: Vec<String>,
    since: f64,
    /// The store as `load` left it.
    loaded: String,
}

impl World {
    fn new(name: &str) -> World {
        let mut cases = recorded_cases("scope-report.json").into_iter();
        World::of(cases.find(|c| c.name == name).unwrap())
    }

    pub(super) fn of(case: sb_replay::Case) -> World {
        let (input, steps, told) = taken(case);
        let rig = Rig::new("project");
        let mut options = rig.options();
        let mode = input.get("extra").and_then(|e| e.get("scopeGateMode"));
        options.scope_gate_mode = mode.map(|mode| match string(mode).as_str() {
            "shadow" => ScopeGateMode::Shadow,
            "on" => ScopeGateMode::On,
            other => panic!("mode {other}"),
        });
        let manager = CampaignManager::new(options);
        World {
            rig,
            manager,
            steps: steps.into_iter(),
            told,
            since: sb_rt::date_now(),
            loaded: String::new(),
        }
    }

    /// The next recorded step, which is `op`.
    fn next(&mut self, op: &str) -> Value {
        let step = self.steps.next().unwrap();
        let step = step.as_array().unwrap();
        assert_eq!(string(&step[0]), op);
        step.get(1).cloned().unwrap_or(Value::Null)
    }

    fn database(&self) -> String {
        format!("{}/campaigns.db", self.rig.dir.path())
    }

    fn recorded(&self, value: &Value) -> Value {
        super::super::tests_support::replace_paths(value, "<project>", &self.rig.project)
    }

    /// Puts the recorded rows in the store.
    fn load(&mut self) {
        let dump = self.next("saved");
        self.fill(&dump);
    }

    pub(super) fn fill(&mut self, dump: &Value) {
        let dump = self.recorded(dump);
        let db = open_database(&self.database()).unwrap();
        for table in dump.as_array().unwrap() {
            let table = table.as_array().unwrap();
            let name = string(&table[0]);
            run(&db, &format!("DELETE FROM \"{name}\""), &[]).unwrap();
            for row in table[1].as_array().unwrap() {
                let row = row.as_object().unwrap();
                let columns: Vec<String> = row.iter().map(|(k, _)| k.to_string_lossy()).collect();
                let blobs: Vec<Option<Vec<u8>>> = row.iter().map(|(_, v)| buffer(v)).collect();
                let params: Vec<Param<'_>> = row
                    .iter()
                    .zip(&blobs)
                    .map(|((_, value), blob)| match blob {
                        Some(bytes) => Param::Blob(bytes),
                        None => Param::Value(value),
                    })
                    .collect();
                let marks = vec!["?"; columns.len()].join(",");
                let sql = format!(
                    "INSERT INTO \"{name}\" ({}) VALUES ({marks})",
                    columns.join(",")
                );
                run_bound(&db, &sql, &params).unwrap();
            }
        }
        self.loaded = self.dump();
    }

    /// Every row of every table that has one, as the recording writes them.
    pub(super) fn dump(&self) -> String {
        let db = open_database(&self.database()).unwrap();
        let named = "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name";
        let mut out = Vec::new();
        for table in all(&db, named, &[]).unwrap() {
            let name = table.get("name").unwrap();
            let sql = format!("SELECT * FROM \"{}\"", string(name));
            let rows = all(&db, &sql, &[]).unwrap();
            if !rows.is_empty() {
                let rows = rows.into_iter().map(Value::Object).collect();
                out.push(Value::Array(vec![name.clone(), Value::Array(rows)]));
            }
        }
        let text = sb_js::json::stringify(&Value::Array(out)).unwrap();
        // On Windows the folder's separators are doubled in the JSON text, and doubled again
        // where a column holds JSON.
        let once = self.rig.project.replace('\\', r"\\");
        let twice = once.replace('\\', r"\\");
        [&twice, &once, &self.rig.project]
            .iter()
            .fold(text, |text, held| text.replace(held.as_str(), "<project>"))
    }

    /// Nothing was written since [`World::fill`]: not a row, not a time.
    pub(super) fn is_untouched(&self) {
        assert_eq!(self.dump(), self.loaded);
    }

    /// The store holds what the original's held.
    fn same_store(&mut self) {
        let dump = self.next("store");
        self.holds(&dump);
    }

    pub(super) fn holds(&self, dump: &Value) {
        let ours = sb_js::json::parse(&timeless(&self.dump(), self.since)).unwrap();
        let theirs = sb_js::json::stringify(dump).unwrap();
        let theirs = sb_js::json::parse(&timeless(&theirs, self.since)).unwrap();
        for (ours, theirs) in ours
            .as_array()
            .unwrap()
            .iter()
            .zip(theirs.as_array().unwrap())
        {
            assert_eq!(ours, theirs);
        }
        assert_eq!(ours, theirs, "the tables that hold rows");
    }

    pub(super) fn masked(&self, text: &JsString) -> String {
        lossy(text).replace(&self.rig.project, "<project>")
    }

    /// The next recorded text is `text`.
    fn says(&mut self, op: &str, text: &JsString) -> String {
        let expected = string(&self.next(op));
        let text = self.masked(text);
        assert_eq!(dateless(&text), dateless(&expected), "{op}");
        text
    }

    pub(super) fn stored(&self) -> sb_acceptance::campaign::campaign_storage::StoredCampaign {
        self.rig.get(ID)
    }

    pub(super) async fn report(
        &self,
        campaign: sb_acceptance::campaign::campaign_storage::StoredCampaign,
    ) -> JsString {
        self.manager
            .build_delivery_report(&CampaignCell::new(campaign), false)
            .await
            .unwrap()
    }

    /// `waiveByCommand` with the recorded arguments: its answer and what it told.
    async fn waive(&mut self) -> bool {
        let step = self.next("waive");
        let step = step.as_array().unwrap();
        let answer = self
            .manager
            .waive_by_command(
                "chat-1",
                &string(&step[0]),
                &JsString::from(string(&step[1])),
                &JsString::from(string(&step[2])),
            )
            .await
            .unwrap();
        assert_eq!(Some(answer), step[3].as_bool());
        let told: Vec<String> = self
            .rig
            .told
            .borrow()
            .iter()
            .map(|(_, text)| text.replace(&self.rig.project, "<project>"))
            .collect();
        assert_eq!(told, self.told);
        answer
    }
}

/// The bytes of a `Buffer` as `JSON.stringify` writes one.
fn buffer(value: &Value) -> Option<Vec<u8>> {
    let object = value.as_object()?;
    (object.get("type")?.as_str()? == "Buffer").then_some(())?;
    let data = object.get("data")?.as_array()?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a byte
    let bytes = data.iter().map(|b| b.as_number().unwrap() as u8).collect();
    Some(bytes)
}

fn line_of<'a>(text: &'a str, title: &str) -> &'a str {
    text.split('\n')
        .find(|l| l.starts_with("• ") && l.contains(&format!(" {title}")))
        .unwrap_or("")
}

#[test]
fn counts_the_rows_marks_the_park_names_the_basis_the_writer_the_shadow_verdict_and_the_disclosed_rows()
 {
    run_test(async {
        let mut w = World::new("delivery report: counts the rows");
        w.load();
        let text = w.report(w.stored()).await;
        let text = w.says("report", &text);
        assert!(line_of(&text, "Sprint 2").contains("PARKED"));
        assert!(line_of(&text, "Sprint 3").contains("basis: legacy"));
        assert!(line_of(&text, "Sprint 1").contains("deepseek:deepseek-v4 (different-model)"));
    });
}

#[test]
fn with_the_gate_off_and_no_ledger_the_report_gains_no_line() {
    run_test(async {
        let mut w = World::new("delivery report: gate off");
        w.load();
        let text = w.report(w.stored()).await;
        let text = w.says("report", &text);
        for added in [
            "GDD rows",
            "scope gate",
            "Scope gate",
            "PARKED",
            "basis:",
            "requirement rows",
            "waived",
        ] {
            assert!(!text.contains(added), "{added}");
        }
    });
}

#[test]
fn an_unreadable_ledger_is_said_to_be_unreadable_not_reported_as_empty() {
    run_test(async {
        let mut w = World::new("delivery report: unreadable ledger");
        w.load();
        let mut campaign = w.stored();
        campaign.requirements = None;
        campaign.requirements_unreadable = Some(true);
        let text = w.report(campaign).await;
        let text = w.says("report", &text);
        assert!(text.contains("requirement ledger could not be read"));
    });
}

fn status_text(
    campaign: &sb_acceptance::campaign::campaign_storage::StoredCampaign,
    mode: Option<ScopeGateMode>,
) -> (JsString, bool) {
    let get_task = |_: &str| None::<Task>;
    let list_tasks = |_: &str| Vec::<Task>::new();
    let snapshot = build_campaign_status(
        campaign,
        &BuildCampaignStatusOptions {
            max_milestone_attempts: 2.0,
            milestone_time_box_ms: 1000.0,
            get_task: &get_task,
            list_tasks: &list_tasks,
            scope_gate: mode.map(|mode| ScopeGateWiring {
                mode,
                writer: None,
                runner: false,
            }),
        },
    );
    let has_rows = snapshot.milestones[0].rows.is_some();
    (format_campaign_status(&snapshot, Some(100.0)), has_rows)
}

#[test]
fn carries_the_row_counts_the_park_and_the_gate_s_wiring_with_nothing_to_say_it_adds_nothing() {
    run_test(async {
        let mut w = World::new("status: snapshot and its text");
        w.load();
        let (text, _) = status_text(&w.stored(), Some(ScopeGateMode::Shadow));
        let text = w.says("status", &text);
        assert!(text.contains("writer NOT wired"));
        w.load();
        let plain = w.stored();
        let (before, has_rows) = status_text(&plain, None);
        let before = w.says("before", &before);
        assert!(!has_rows);
        let (quiet, _) = status_text(&plain, Some(ScopeGateMode::Off));
        let quiet = w.says("quiet", &quiet);
        assert_eq!(quiet, before);
    });
}

#[test]
fn describe_status_reads_the_gate_s_wiring_from_the_manager() {
    run_test(async {
        let mut w = World::new("status: describeStatus");
        w.load();
        let snapshot = w.manager.describe_status(Some("chat-1")).unwrap().unwrap();
        let wiring = w.next("scopeGate");
        let gate = snapshot.scope_gate.as_ref().unwrap();
        assert_eq!(gate.mode, ScopeGateMode::Shadow);
        assert_eq!(
            wiring.get("mode").and_then(Value::as_str),
            Some(&JsString::from("shadow"))
        );
        assert!(gate.writer.is_none() && !gate.runner);
        let rows = w.next("rows");
        let counts = snapshot.milestones[0].rows.as_ref().unwrap();
        #[allow(clippy::cast_precision_loss)] // counts of a few rows
        for (key, ours) in [
            ("passing", counts.passing),
            ("failing", counts.failing),
            ("waived", counts.waived),
        ] {
            assert_eq!(
                rows.get(key).and_then(Value::as_number),
                Some(ours as f64),
                "{key}"
            );
            assert_eq!(ours, 1);
        }
    });
}

#[test]
fn summarises_every_milestone_and_lists_one_milestone_s_rows_with_their_tests_and_last_results() {
    run_test(async {
        let mut w = World::new("rows: summary and one milestone");
        w.load();
        let rows = |m: Option<&str>| {
            let m = m.map(JsString::from);
            w.manager
                .describe_rows(Some("chat-1"), m.as_ref())
                .unwrap()
                .unwrap()
        };
        let all_rows = rows(None);
        let m1 = rows(Some("M1"));
        let m9 = rows(Some("m9"));
        w.says("all", &all_rows);
        w.says("M1", &m1);
        assert!(w.says("m9", &m9).contains("no milestone m9"));
    });
}

#[test]
fn says_when_there_is_no_ledger_instead_of_listing_nothing() {
    run_test(async {
        let mut w = World::new("rows: no ledger");
        w.load();
        let text = w
            .manager
            .describe_rows(Some("chat-1"), None)
            .unwrap()
            .unwrap();
        assert!(w.says("all", &text).contains("no requirement ledger"));
    });
}

/// The cases that make one waiver and compare the store it left.
async fn waive_once(name: &str, answer: bool) {
    let mut w = World::new(name);
    w.load();
    assert_eq!(w.waive().await, answer);
    w.same_store();
    if !answer {
        w.is_untouched();
    }
}

#[test]
fn refuses_anyone_but_the_campaign_s_owner_and_changes_nothing() {
    run_test(waive_once("waive: not the owner", false));
}

#[test]
fn refuses_a_waiver_with_no_reason() {
    run_test(waive_once("waive: no reason", false));
}

#[test]
fn waives_a_whole_gdd_section_by_its_number() {
    run_test(waive_once("waive: a section", true));
}

#[test]
fn names_a_target_that_matches_nothing_instead_of_waiving_at_random() {
    run_test(waive_once("waive: nothing matches", false));
}

#[test]
fn the_owner_s_waiver_is_recorded_disclosed_dequeued_and_the_row_no_longer_blocks_the_judge() {
    run_test(async {
        let mut w = World::new("waive: recorded, disclosed, dequeued");
        w.load();
        assert!(w.waive().await);
        w.same_store();
        for expected in [false, true] {
            let step = w.next("judge");
            let step = step.as_array().unwrap();
            let judged = judge_milestone(&decode_green_input(&step[0]));
            let green = matches!(judged, Judgement::Green { .. });
            assert_eq!(Some(green), step[1].as_bool());
            assert_eq!(green, expected);
        }
        let text = w.report(w.stored()).await;
        w.says("report", &text);
    });
}

#[test]
fn a_stale_copy_saved_after_the_waiver_does_not_undo_it_or_requeue_the_row() {
    run_test(async {
        let mut w = World::new("waive: a stale copy saved after");
        w.load();
        let stale = w.stored();
        assert!(w.waive().await);
        w.same_store();
        w.manager.persist(&CampaignCell::new(stale), false).unwrap();
        w.same_store();
    });
}

#[test]
fn a_waived_row_is_not_among_the_rows_the_next_acceptance_file_is_written_for() {
    run_test(async {
        let mut w = World::new("waive: not among the next rows");
        w.load();
        let next = |w: &mut World| {
            let ledger = w.stored();
            let ours: Vec<String> = owned_rows(ledger.requirements.as_ref(), "m2")
                .into_iter()
                .filter(|r| row_blocks(r) && TEST_ROW_KINDS.contains(&r.kind))
                .map(|r| r.rid.clone())
                .collect();
            let theirs: Vec<String> = w
                .next("next")
                .as_array()
                .unwrap()
                .iter()
                .map(string)
                .collect();
            assert_eq!(ours, theirs);
            ours
        };
        assert_eq!(next(&mut w), ["req-6-ffffff"]);
        assert!(w.waive().await);
        w.same_store();
        assert!(next(&mut w).is_empty());
    });
}

/// A lineage tip of the export, as the fake task manager holds it under the milestone's task.
fn task(id: &str, value: &Value) -> Task {
    let text = |key: &str| value.get(key).and_then(Value::as_str).cloned();
    let number = |key: &str| value.get(key).and_then(Value::as_number).unwrap();
    let status = match string(value.get("status").unwrap()).as_str() {
        "completed" => TaskStatus::Completed,
        "failed" => TaskStatus::Failed,
        "blocked" => TaskStatus::Blocked,
        "cancelled" => TaskStatus::Cancelled,
        other => panic!("status {other}"),
    };
    let verification = value.get("verification").map(|v| TaskTestVerdict {
        tests_green: v.get("testsGreen").and_then(Value::as_bool),
        detail: v.get("detail").and_then(Value::as_str).unwrap().clone(),
        unfiltered: None,
        failed_tests: None,
        failed_tests_omitted: None,
        asset_sourcing_blind: None,
        run_integrity: None,
    });
    Task {
        id: id.to_owned(),
        chat_id: "chat-export".to_owned(),
        channel_type: String::new(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: text("title").unwrap(),
        status,
        prompt: JsString::new(),
        result: text("result"),
        verification,
        error: None,
        progress: Vec::new(),
        created_at: number("createdAt"),
        updated_at: number("updatedAt"),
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
        estimated_cost_usd: None,
    }
}

#[test]
fn on_a_campaign_that_went_green_on_prose_none_of_the_stored_greens_stands_and_the_record_is_untouched()
 {
    run_test(async {
        let mut w = World::new("rejudge: the synthetic campaign");
        for entry in w.next("tasks").as_array().unwrap() {
            let entry = entry.as_array().unwrap();
            w.rig.tasks.give_row(task(&string(&entry[0]), &entry[1]));
        }
        w.load();
        let id = w
            .rig
            .storage
            .list_recent_terminal(Some(-1.0), true)
            .unwrap()[0]
            .id
            .clone();
        let text = w
            .manager
            .rejudge_by_command(Some("another-chat"), Some(&id))
            .unwrap()
            .unwrap();
        let text = w.says("text", &text);
        assert!(text.contains("0 of 8 stored greens would be green"));
        for m in ["m1", "m2", "m3", "m4", "m5", "m6"] {
            let line = text
                .split('\n')
                .find(|l| l.starts_with(&format!("• {m} ")))
                .unwrap();
            assert!(line.contains("stored green → NOT green"), "{line}");
        }
        w.same_store();
        w.is_untouched();
        assert!(w.rig.storage.list_judgements(&id, None).unwrap().is_empty());
    });
}

#[test]
fn replays_a_stored_verdict_from_its_stored_input_and_says_whether_the_replay_agrees() {
    run_test(async {
        let mut w = World::new("rejudge: a stored verdict");
        w.load();
        let text = w
            .manager
            .rejudge_by_command(Some("chat-1"), None)
            .unwrap()
            .unwrap();
        assert!(w.says("text", &text).contains("the replay agrees"));
    });
}

#[test]
fn a_campaign_id_from_another_project_is_not_judged() {
    run_test(async {
        let mut w = World::new("rejudge: another project");
        w.load();
        let text = w
            .manager
            .rejudge_by_command(Some("chat-1"), Some(ID))
            .unwrap()
            .unwrap();
        assert!(
            w.says("text", &text)
                .contains("No campaign campaign_scope_1 on this project")
        );
    });
}
