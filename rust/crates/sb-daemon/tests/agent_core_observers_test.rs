//! `observers/observers.test.ts` and `global-build-state.test.ts`.

#![allow(clippy::unwrap_used)]

mod agent_core_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use agent_core_support::rig::{advance_ms, run};
use sb_contracts::daemon::daemon_events::{DaemonEvent, TriggerFiredEvent};
use sb_daemon::agent_core::observation_types::{AgentObservation, ObservationSource, Observer};
use sb_daemon::agent_core::observers::file_watch_observer::FileEventType;
use sb_daemon::agent_core::observers::git_state_observer::{
    GIT_SUMMARY_PREFIX, GitRun, GitRunner, describe_git_status, should_report_git_growth,
    summarize_git_status,
};
use sb_daemon::agent_core::observers::index::{
    BuildStateObserver, FileEvent, FileWatchObserver, GitStateObserver, TestResult,
    TestResultObserver, TriggerObserver, UserActivityObserver,
};
use sb_daemon::agent_core::observers::trigger_observer::{FiredMetadata, TriggerRegistryRef};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::Bus;
use sb_verify::agents::autonomy::self_verification::{
    GlobalBuildState, SelfVerification, get_latest_global_build_state,
};

fn collect(observer: &dyn Observer) -> Vec<AgentObservation> {
    observer.collect().unwrap()
}

fn summary(o: &AgentObservation) -> String {
    o.summary.to_string_lossy()
}

struct Registry;

impl TriggerRegistryRef for Registry {
    fn metadata_of(&self, name: &str) -> Option<FiredMetadata> {
        let description = match name {
            "daily-check" => "Run tests",
            "backup" => "Back up saves",
            _ => return None,
        };
        Some(FiredMetadata {
            r#type: Some("cron".into()),
            description: Some(description.into()),
        })
    }
}

fn triggers() -> (Bus<DaemonEvent>, TriggerObserver) {
    let bus = Bus::<DaemonEvent>::new(|_| {}, sb_rt::date_now);
    let observer = TriggerObserver::new(Rc::new(Registry), bus.clone());
    (bus, observer)
}

fn fire(bus: &Bus<DaemonEvent>, name: &str, task: Option<&str>) {
    bus.emit(&DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
        trigger_name: name.to_owned(),
        task_id: task.map(str::to_owned),
        timestamp: sb_rt::date_now(),
    }));
}

#[test]
fn reports_a_trigger_the_heartbeat_fired_once() {
    run(async {
        let (bus, observer) = triggers();
        fire(&bus, "daily-check", Some("task_9"));
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].source, ObservationSource::Trigger);
        assert!(summary(&all[0]).contains("daily-check"));
        assert!(summary(&all[0]).contains("Run tests"));
        let context = |key: &str| all[0].context.get(key).and_then(Value::as_str).cloned();
        assert_eq!(context("triggerName"), Some("daily-check".into()));
        assert_eq!(context("taskId"), Some("task_9".into()));
        assert!(!all[0].actionable);
        assert!(collect(&observer).is_empty());
    });
}

#[test]
fn returns_empty_when_no_trigger_fired_whatever_the_triggers_states() {
    run(async {
        assert!(collect(&triggers().1).is_empty());
    });
}

#[test]
fn stops_listening_when_stopped() {
    run(async {
        let (bus, observer) = triggers();
        observer.stop();
        fire(&bus, "backup", None);
        assert!(collect(&observer).is_empty());
    });
}

#[test]
fn reports_idle_state_change() {
    run(async {
        let observer = UserActivityObserver::new(Some(60_000.0));
        observer.record_activity();
        assert!(collect(&observer).is_empty());
        advance_ms(61_000);
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert!(summary(&all[0]).contains("idle"));
        assert!(collect(&observer).is_empty());
    });
}

#[test]
fn reports_return_from_idle() {
    run(async {
        let observer = UserActivityObserver::new(Some(60_000.0));
        advance_ms(61_000);
        collect(&observer);
        observer.record_activity();
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert!(summary(&all[0]).contains("returned"));
    });
}

// ── BuildStateObserver ─────────────────────────────────────────────────────

fn state(pending: &[&str], compilable: bool, ok: Option<bool>) -> GlobalBuildState {
    GlobalBuildState {
        pending_files: pending.iter().map(|&f| f.to_owned()).collect(),
        has_compilable_changes: compilable,
        last_build_ok: ok,
    }
}

fn building(state: GlobalBuildState, owned: bool) -> BuildStateObserver {
    BuildStateObserver::with_owner(Rc::new(move || state.clone()), Rc::new(move || owned))
}

#[test]
fn reports_build_failure() {
    run(async {
        let all = collect(&building(state(&["src/foo.cs"], true, Some(false)), false));
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].priority, 85.0);
        assert!(summary(&all[0]).contains("failed"));
    });
}

#[test]
fn hands_the_repair_to_the_guardian_instead_of_becoming_a_second_owner() {
    run(async {
        let all = collect(&building(
            state(&["Assets/Foo.cs"], true, Some(false)),
            true,
        ));
        assert_eq!(all.len(), 1);
        assert!(!all[0].actionable);
        assert!(summary(&all[0]).contains("guardian owns this repair"));
        assert!(summary(&all[0]).contains("1 pending file"));
    });
}

#[test]
fn is_ordinary_actionable_work_when_no_guardian_owns_it() {
    run(async {
        let all = collect(&building(
            state(&["Assets/Foo.cs"], true, Some(false)),
            false,
        ));
        assert_eq!((all[0].priority, all[0].actionable), (85.0, true));
    });
}

#[test]
fn a_failure_with_nothing_pending_is_reported_but_not_actionable() {
    run(async {
        let all = collect(&building(state(&[], false, Some(false)), false));
        assert_eq!(all.len(), 1);
        assert!(summary(&all[0]).contains("no files are pending"));
        assert!(!all[0].actionable);
        assert!(all[0].priority < 85.0);
    });
}

#[test]
fn only_reports_state_changes() {
    run(async {
        let observer = building(state(&[], false, None), false);
        assert!(collect(&observer).is_empty());
        assert!(collect(&observer).is_empty());
    });
}

#[test]
fn re_reports_a_still_failing_build_once_it_becomes_actionable() {
    run(async {
        let pending = Rc::new(RefCell::new(Vec::<String>::new()));
        let owned = Rc::new(Cell::new(true));
        let (files, guardian) = (pending.clone(), owned.clone());
        let observer = BuildStateObserver::with_owner(
            Rc::new(move || GlobalBuildState {
                pending_files: files.borrow().clone(),
                has_compilable_changes: true,
                last_build_ok: Some(false),
            }),
            Rc::new(move || guardian.get()),
        );
        assert!(!collect(&observer)[0].actionable);
        owned.set(false);
        assert!(!collect(&observer)[0].actionable);
        pending
            .borrow_mut()
            .push("Assets/Scripts/Sundial.cs".to_owned());
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].priority, all[0].actionable), (85.0, true));
        assert!(collect(&observer).is_empty());
    });
}

// ── GitStateObserver ───────────────────────────────────────────────────────

/// A git that prints what the case holds, and counts its runs.
#[derive(Default)]
struct Git {
    lines: RefCell<Vec<String>>,
    runs: Cell<usize>,
    exit_code: Cell<i32>,
}

impl Git {
    fn of(lines: &[&str]) -> Rc<Self> {
        let git = Rc::new(Self::default());
        git.set(lines.iter().map(|&l| l.to_owned()).collect());
        git
    }

    fn set(&self, lines: Vec<String>) {
        *self.lines.borrow_mut() = lines;
    }

    fn observer(self: &Rc<Self>, interval: f64) -> GitStateObserver {
        let git = self.clone();
        let runner: GitRunner = Rc::new(move |_args, _timeout| {
            git.runs.set(git.runs.get() + 1);
            let run = GitRun {
                exit_code: git.exit_code.get(),
                stdout: format!("{}\n", git.lines.borrow().join("\n")).into(),
            };
            Box::pin(std::future::ready(Ok(run)))
        });
        GitStateObserver::new("/proj".to_owned(), Some(interval), Some(runner))
    }
}

fn files(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("?? {prefix}{i}.cs")).collect()
}

fn lines(of: &[&str]) -> Vec<JsString> {
    of.iter().map(|&l| l.into()).collect()
}

#[test]
fn has_correct_name_and_rate_limits_checks() {
    run(async {
        advance_ms(1_000_000);
        let git = Git::of(&[]);
        git.exit_code.set(128);
        let observer = git.observer(120_000.0);
        assert_eq!(observer.name(), "git-state-observer");
        collect(&observer);
        sb_rt::yield_now().await;
        assert!(collect(&observer).is_empty());
        assert_eq!(git.runs.get(), 1);
    });
}

#[test]
fn counts_stradas_own_output_apart_classifies_the_rest_and_names_the_top_directories() {
    let b = summarize_git_status(&lines(&[
        " M Assets/Scripts/Sundial.cs",
        "?? Assets/Generated/a.png",
        "?? Assets/Generated/b.png",
        " D Assets/Old.cs",
        "R  Assets/A.cs -> Assets/B.cs",
        "?? Recordings/playthrough/frame-1.png",
        "?? .strada/lease-conflicts/x",
    ]))
    .unwrap();
    assert_eq!((b.total, b.own, b.system_output), (7.0, 5.0, 2.0));
    let s = &b.by_status;
    assert_eq!(
        (s.modified, s.untracked, s.deleted, s.added, s.renamed),
        (1.0, 2.0, 1.0, 0.0, 1.0)
    );
    assert_eq!(b.top_dirs[0], (JsString::from("Assets"), 5.0));
    let said = describe_git_status(&b, 0.0).to_string_lossy();
    assert!(said.starts_with(GIT_SUMMARY_PREFIX));
    assert!(said.contains("5 — 1 modified, 2 untracked, 1 deleted, 1 renamed; top: Assets (5); 2 more under Strada's own output"), "{said}");
}

fn context(o: &AgentObservation) -> &Object {
    &o.context
}

#[test]
fn reports_the_first_non_zero_count_then_only_meaningful_growth() {
    run(async {
        let git = Git::of(&["?? Assets/a.cs", "?? Assets/b.cs"]);
        let observer = git.observer(0.0);
        observer.refresh_now().await.unwrap();
        let first = collect(&observer);
        assert_eq!(first.len(), 1);
        let head = |s: &str| s.chars().take(60).collect::<String>();
        assert_eq!(head(&summary(&first[0])), head(GIT_SUMMARY_PREFIX));
        assert_eq!(
            context(&first[0]).get("measuredIn").and_then(Value::as_str),
            Some(&"/proj".into())
        );

        let mut held = git.lines.borrow().clone();
        held.extend((0..40).map(|i| format!("?? Recordings/playthrough/frame-{i}.png")));
        git.set(held.clone());
        observer.refresh_now().await.unwrap();
        assert!(collect(&observer).is_empty());

        held.push("?? Assets/c.cs".to_owned());
        git.set(held.clone());
        observer.refresh_now().await.unwrap();
        assert!(collect(&observer).is_empty());

        held.extend(files("Assets/gen-", 30));
        git.set(held);
        observer.refresh_now().await.unwrap();
        let again = collect(&observer);
        assert_eq!(again.len(), 1);
        assert!(summary(&again[0]).contains("+31 since the last report"));
        assert_eq!(
            context(&again[0]).get("systemOutputCount"),
            Some(&Value::from(40.0))
        );
    });
}

#[test]
fn the_first_porcelain_line_keeps_its_leading_status_space() {
    run(async {
        let observer = Git::of(&[" M Recordings/frame.png", "?? .strada/x"]).observer(0.0);
        observer.refresh_now().await.unwrap();
        assert!(collect(&observer).is_empty());
        let b = summarize_git_status(&lines(&[" M Assets/A.cs"])).unwrap();
        assert_eq!(b.top_dirs[0], (JsString::from("Assets"), 1.0));
    });
}

#[test]
fn a_clean_tree_resets_the_baseline() {
    run(async {
        let git = Git::of(&[]);
        git.set(files("Assets/f", 100));
        let observer = git.observer(0.0);
        observer.refresh_now().await.unwrap();
        assert_eq!(collect(&observer).len(), 1);
        git.set(Vec::new());
        observer.refresh_now().await.unwrap();
        assert!(collect(&observer).is_empty());
        git.set(files("Assets/g", 30));
        observer.refresh_now().await.unwrap();
        assert_eq!(collect(&observer).len(), 1);
    });
}

#[test]
fn growth_rule_25_files_or_10_percent_whichever_is_larger() {
    for (own, last, report) in [
        (1.0, 0.0, true),
        (0.0, 0.0, false),
        (124.0, 100.0, false),
        (125.0, 100.0, true),
        (1040.0, 1000.0, false),
        (1100.0, 1000.0, true),
    ] {
        assert_eq!(should_report_git_growth(own, last), report, "{own} {last}");
    }
}

// ── FileWatchObserver (W9-03) ──────────────────────────────────────────────

fn push(observer: &FileWatchObserver, kind: FileEventType, path: &str) {
    observer.push_event(FileEvent {
        r#type: kind,
        path: path.to_owned(),
        timestamp: sb_rt::date_now(),
    });
}

#[test]
fn collects_buffered_file_events() {
    run(async {
        let observer = FileWatchObserver::new();
        push(&observer, FileEventType::Change, "src/foo.ts");
        push(&observer, FileEventType::Add, "src/bar.ts");
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].source, ObservationSource::FileWatch);
        assert!(summary(&all[0]).contains("1 modified"));
        assert!(summary(&all[0]).contains("1 added"));
    });
}

#[test]
fn drains_buffer_on_collect() {
    run(async {
        let observer = FileWatchObserver::new();
        push(&observer, FileEventType::Change, "src/foo.ts");
        assert_eq!(collect(&observer).len(), 1);
        assert!(collect(&observer).is_empty());
    });
}

#[test]
fn returns_empty_when_no_events() {
    run(async {
        assert!(collect(&FileWatchObserver::new()).is_empty());
    });
}

#[test]
fn caps_buffer_at_max_buffer() {
    run(async {
        let observer = FileWatchObserver::new();
        for i in 0..150 {
            push(&observer, FileEventType::Change, &format!("src/file{i}.ts"));
        }
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].context.get("eventCount"), Some(&Value::from(100.0)));
    });
}

#[test]
fn assigns_higher_priority_for_deletions() {
    run(async {
        let observer = FileWatchObserver::new();
        push(&observer, FileEventType::Unlink, "src/deleted.ts");
        assert_eq!(collect(&observer)[0].priority, 70.0);
    });
}

// ── TestResultObserver (W9-03) ─────────────────────────────────────────────

fn result(passed: f64, failed: f64, skipped: f64) -> TestResult {
    TestResult {
        passed,
        failed,
        skipped,
        duration: 3000.0,
        timestamp: sb_rt::date_now(),
        failed_tests: (failed > 0.0).then(|| vec!["test_a".into(), "test_b".into()]),
    }
}

#[test]
fn reports_test_failures() {
    run(async {
        let observer = TestResultObserver::new();
        observer.push_result(result(10.0, 2.0, 1.0));
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].priority, 80.0);
        assert!(summary(&all[0]).contains("2 test(s) failed"));
    });
}

#[test]
fn reports_all_tests_passed_with_low_priority() {
    run(async {
        let observer = TestResultObserver::new();
        observer.push_result(result(50.0, 0.0, 3.0));
        let all = collect(&observer);
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].priority, all[0].actionable), (5.0, false));
    });
}

#[test]
fn only_reports_once_per_result() {
    run(async {
        let observer = TestResultObserver::new();
        observer.push_result(result(10.0, 1.0, 0.0));
        assert_eq!(collect(&observer).len(), 1);
        assert!(collect(&observer).is_empty());
    });
}

#[test]
fn reports_again_after_new_result_pushed() {
    run(async {
        let observer = TestResultObserver::new();
        observer.push_result(result(10.0, 1.0, 0.0));
        collect(&observer);
        observer.push_result(result(11.0, 0.0, 0.0));
        assert_eq!(collect(&observer).len(), 1);
    });
}

// ── global-build-state.test.ts ─────────────────────────────────────────────

fn compiles(path: &str, ok: bool) -> SelfVerification {
    let mut verifier = SelfVerification::new();
    let mut input = Object::new();
    input.insert("path", Value::from(path));
    let tool_result = |content: &str, is_error| {
        sb_contracts::agents::providers::provider_core_interface::ToolResult {
            tool_call_id: Value::from("t"),
            content: content.into(),
            is_error: Some(is_error),
            metadata: None,
        }
    };
    verifier
        .track("file_write", &input, &tool_result("written", false))
        .unwrap();
    let said = if ok {
        "compile green"
    } else {
        "error CS0103: The name does not exist"
    };
    verifier
        .track(
            "unity_verify_change",
            &Object::new(),
            &tool_result(said, !ok),
        )
        .unwrap();
    verifier
}

fn red(state: &GlobalBuildState, path: &str) -> (Option<bool>, bool) {
    (
        state.last_build_ok,
        state.pending_files.iter().any(|f| f == path),
    )
}

#[test]
fn stops_preferring_a_failing_state_once_it_is_older_than_the_staleness_window() {
    run(async {
        advance_ms(1_000_000);
        let dead = compiles("Assets/Scripts/A_LongGone.cs", false);
        assert_eq!(
            get_latest_global_build_state(None).last_build_ok,
            Some(false)
        );
        advance_ms(11 * 60_000);
        let live = ["B", "C", "D"].map(|n| compiles(&format!("Assets/Scripts/{n}.cs"), true));
        let state = get_latest_global_build_state(None);
        assert_eq!(
            red(&state, "Assets/Scripts/A_LongGone.cs"),
            (Some(true), false)
        );
        dead.dispose();
        live.iter().for_each(SelfVerification::dispose);
    });
}

#[test]
fn still_lets_a_fresh_failure_win_over_a_newer_clean_state() {
    run(async {
        advance_ms(1_000_000);
        let failing = compiles("Assets/Scripts/StillRed.cs", false);
        advance_ms(2 * 60_000);
        let green = compiles("Assets/Scripts/Green.cs", true);
        let state = get_latest_global_build_state(None);
        assert_eq!(
            red(&state, "Assets/Scripts/StillRed.cs"),
            (Some(false), true)
        );
        failing.dispose();
        green.dispose();
    });
}

#[test]
fn dispose_retires_a_verifiers_published_state_immediately() {
    run(async {
        advance_ms(1_000_000);
        let failing = compiles("Assets/Scripts/A.cs", false);
        let green = compiles("Assets/Scripts/B.cs", true);
        assert_eq!(
            get_latest_global_build_state(None).last_build_ok,
            Some(false)
        );
        failing.dispose();
        assert_eq!(
            get_latest_global_build_state(None).last_build_ok,
            Some(true)
        );
        green.dispose();
    });
}

#[test]
fn lets_the_observer_report_a_recovery_after_the_dead_failing_publisher_ages_out() {
    run(async {
        advance_ms(1_000_000);
        let observer = BuildStateObserver::new(Rc::new(|| get_latest_global_build_state(None)));
        let dead = compiles("Assets/Scripts/A_LongGone.cs", false);
        let said = collect(&observer);
        assert_eq!(said.len(), 1);
        assert!(summary(&said[0]).contains("Build failed"));

        advance_ms(15 * 60_000);
        let live = compiles("Assets/Scripts/B.cs", true);
        let said: Vec<String> = collect(&observer).iter().map(summary).collect();
        assert_eq!(said, ["Build succeeded"]);
        dead.dispose();
        live.dispose();
    });
}

#[test]
fn the_default_runner_asks_git_about_the_project() {
    let dir = sb_replay::TempDir::new().unwrap();
    let project = dir.join("");
    let made = std::process::Command::new("git")
        .args(["init", "-q", &project])
        .status()
        .unwrap();
    assert!(made.success());
    // The repository's own setting wins over whatever the machine's git config says.
    let set = std::process::Command::new("git")
        .args([
            "-C",
            &project,
            "config",
            "status.showUntrackedFiles",
            "normal",
        ])
        .status()
        .unwrap();
    assert!(set.success());
    std::fs::write(dir.join("new file.cs"), "x").unwrap();
    sb_rt::run(async move {
        let observer = GitStateObserver::new(project, Some(0.0), None);
        observer.refresh_now().await.unwrap();
        let found = observer.collect().unwrap();
        assert_eq!(found.len(), 1);
        let summary = found[0].summary.to_string_lossy();
        assert!(
            summary.ends_with(": 1 — 1 untracked; top: . (1)"),
            "{summary}"
        );
    })
    .unwrap();
}
