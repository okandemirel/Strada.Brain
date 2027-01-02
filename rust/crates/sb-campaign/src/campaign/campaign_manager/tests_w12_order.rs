//! The order of the collaborator calls of one final settle, a second campaign settling beside it
//! (`fixtures/sb-campaign/W12-CAMP1/record-order.ts`): the manager whole, real tickets, real git.
//! Every collaborator call is held until it is let go, and one campaign moves at a time.

use std::collections::VecDeque;

use super::*;

use crate::campaign::campaign_manager::delivery::set_run_ids;

const TASKS: [&str; 2] = ["t1", "tb"];

/// A call in flight: whose it is, and what lets it answer.
type Held = (&'static str, Rc<Cell<bool>>);

#[derive(Clone)]
struct Gates {
    world: Rc<World>,
    side: Side,
    ledger: Rc<RefCell<Option<Handle>>>,
    ledger_path: String,
    db: Db,
    held: Rc<RefCell<VecDeque<Held>>>,
    who: Rc<Cell<&'static str>>,
    trace: Rc<RefCell<Vec<String>>>,
    on: Rc<Cell<bool>>,
}

impl Gates {
    fn named(&self, mut text: String) -> String {
        for (row, name) in self.side.rows().iter().zip(["A", "B"]) {
            let id = get(row, "id").map(string).unwrap();
            text = text.replace(&id, &format!("<campaign {name}>"));
        }
        text
    }

    /// The tickets as they stand.
    fn tickets(&self) -> String {
        if !std::path::Path::new(&self.ledger_path).exists() {
            return String::new();
        }
        let handle = self
            .ledger
            .borrow_mut()
            .get_or_insert_with(|| self.db.open(&self.ledger_path).unwrap())
            .clone();
        let rows = self
            .db
            .with(&handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT run_id, campaign_id, kind, state FROM campaign_evidence_runs ORDER BY rowid",
                    &[],
                )
            })
            .unwrap();
        let rows: Vec<String> = rows
            .into_iter()
            .map(|row| {
                let row = Value::Object(row);
                ["run_id", "campaign_id", "kind", "state"]
                    .map(|key| get(&row, key).map(string).unwrap())
                    .join(":")
            })
            .collect();
        self.named(rows.join(" "))
    }

    /// What the fakes were told since the last look, as this campaign's.
    fn drain(&self) {
        let entries = std::mem::take(&mut *self.world.log.borrow_mut());
        if !self.on.get() {
            return;
        }
        for entry in entries {
            let entry = entry.as_array().unwrap();
            let word = |i: usize| string(&entry[i]);
            let line = match word(0).as_str() {
                "submit" => format!("submit {} {}", word(1), word(2)),
                "history" => format!("history {} {}", word(1), word(2)),
                "cancel" => format!("cancel {}", word(1)),
                other => other.to_owned(),
            };
            let line = self.named(line);
            self.trace
                .borrow_mut()
                .push(format!("{} {line}", self.who.get()));
        }
    }

    /// A collaborator call: noted with the tickets, and held until let go.
    async fn call(&self, line: String) {
        if !self.on.get() {
            return;
        }
        self.drain();
        let who = self.who.get();
        let line = self.named(line);
        let tickets = self.tickets();
        self.trace
            .borrow_mut()
            .push(format!("{who} {line} | {tickets}"));
        let go = Rc::new(Cell::new(false));
        self.held.borrow_mut().push_back((who, go.clone()));
        while !go.get() {
            sb_rt::sleep(2.0).await;
        }
    }

    fn waiting(&self, name: &str) -> bool {
        self.held.borrow().iter().any(|(who, _)| *who == name)
    }
}

/// Until the state is reached: nothing is taken to have happened after a time alone.
async fn until(what: &str, reached: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !reached() {
        assert!(
            std::time::Instant::now() < deadline,
            "never reached: {what}"
        );
        sb_rt::sleep(5.0).await;
    }
}

fn git(project: &str, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(project)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

fn collaborators(options: &mut CampaignManagerOptions, gates: &Gates, verdict: &str) {
    options.completed_settle_delay_ms = Some(1.0);
    let held = gates.clone();
    options.messenger = Rc::new(move |chat_id, _| {
        let held = held.clone();
        Box::pin(async move {
            held.call(format!("tell {chat_id}")).await;
            Ok(())
        })
    });
    let held = gates.clone();
    options.verify_compile = Some(Rc::new(move |_root, run_id| {
        let held = held.clone();
        Box::pin(async move {
            held.call(format!("compile {}", string(&or_null(run_id))))
                .await;
            Ok(
                crate::campaign::campaign_manager::scope_service::CompileVerdict {
                    ok: true,
                    receipt: None,
                    ran: true,
                    errors: None,
                    detail: None,
                    refused: None,
                },
            )
        })
    }));
    let project = options.project_root.clone();
    let (held, root) = (gates.clone(), project.clone());
    options.run_playmode_suite = Some(Rc::new(move |_root, run_id| {
        let (held, root) = (held.clone(), root.clone());
        Box::pin(async move {
            held.call(format!("playmode {run_id}")).await;
            let now = sb_js::date::to_iso_string(sb_rt::date_now()).unwrap();
            let record = format!(
                r#"{{"total":9,"passed":9,"failed":0,"skipped":0,"unfiltered":true,"measuredAt":"{now}","runId":"{run_id}"}}"#
            );
            let at = std::path::Path::new(&root).join("Recordings/tests/playmode-last.json");
            write_at(&at, &record);
            Ok(None)
        })
    }));
    let (held, root) = (gates.clone(), project.clone());
    options.build_player = Some(Rc::new(move |_root, target, run_id| {
        let (held, root) = (held.clone(), root.clone());
        Box::pin(async move {
            let target = target.unwrap_or_else(|| "-".to_owned());
            held.call(format!("build {target} {}", string(&or_null(run_id))))
                .await;
            let at = std::path::Path::new(&root).join("Builds/game.bin");
            write_at(&at, "player bytes");
            Ok(sb_acceptance::campaign::types::PlayerBuildEvidence {
                ran: true,
                ok: Some(true),
                artifact_path: Some(at.to_string_lossy().as_ref().into()),
                size_bytes: Some(12.0),
                ..Default::default()
            })
        })
    }));
    let (held, root, verdict) = (gates.clone(), project, verdict.to_owned());
    options.run_player = Some(Rc::new(move |_root, _artifact, _spec, dispatch| {
        let (held, root, verdict) = (held.clone(), root.clone(), verdict.clone());
        Box::pin(async move {
            let run_id = or_null(dispatch.map(|d| d.run_id));
            held.call(format!("play {}", string(&run_id))).await;
            let at = std::path::Path::new(&root)
                .join("Recordings/player-playthrough/playthrough-verdict.json");
            write_at(&at, &verdict);
            Ok(None)
        })
    }));
}

async fn beside(input: Value) -> Value {
    let root = TempDir::new().unwrap();
    let project = format!("{}/project", root.path());
    let at = |rel: &str| std::path::Path::new(&project).join(rel);
    for file in get(&input, "files").and_then(Value::as_array).unwrap() {
        let file = file.as_array().unwrap();
        write_at(&at(&string(&file[0])), &string(&file[1]));
    }
    git(&project, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "t"),
        ("user.email", "t@example.test"),
        ("commit.gpgsign", "false"),
    ] {
        git(&project, &["config", key, value]);
    }
    git(&project, &["add", "-A"]);
    git(&project, &["commit", "-qm", "baseline"]);

    let db = Db::spawn().unwrap();
    let db_path = format!("{}/campaigns.db", root.path());
    drop(CampaignStorage::new(db.clone(), &db_path, CampaignStorageOptions::default()).unwrap());
    let handle = db.open(&db_path).unwrap();
    let ledger_path = format!("{project}/.strada/campaign-evidence.db");
    let run = Run {
        world: Rc::default(),
        health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        random: Rc::new(Cell::new(7)),
        side: Side {
            db: db.clone(),
            handle,
            base: 0.0,
        },
        db,
        root,
        whole: true,
        options: Value::Null,
    };
    let world = run.world.clone();
    *world.project.borrow_mut() = run.project();
    world
        .script
        .borrow_mut()
        .insert("ladder".to_owned(), get(&input, "ladder").unwrap().clone());
    world
        .script
        .borrow_mut()
        .insert("audit".to_owned(), Value::Array(Vec::new()));
    let gates = Gates {
        world: world.clone(),
        side: run.side.clone(),
        ledger: Rc::default(),
        ledger_path,
        db: run.db.clone(),
        held: Rc::default(),
        who: Rc::new(Cell::new("")),
        trace: Rc::default(),
        on: Rc::default(),
    };
    let verdict = sb_js::json::stringify(get(&input, "verdict").unwrap()).unwrap();
    let manager = run.manager_with(|options| collaborators(options, &gates, &verdict));

    manager.attach_events();
    let asked = "Build the game from the GDD at docs/GDD.md";
    manager
        .try_handle_incoming(&message("c1".into(), "u1".into(), asked.into()))
        .await
        .unwrap();
    until("the first sprint", || {
        let stored = run
            .side
            .rows()
            .first()
            .and_then(|row| plain(row, "milestones_json"));
        world.task("t1").is_some() && stored.is_some_and(|m| m.contains("\"taskId\""))
    })
    .await;
    // The second campaign: the first one's row again, its own chat and its own sprint task.
    let first = string(get(&run.side.rows()[0], "id").unwrap());
    let mut other = manager.storage.get(&first).unwrap().unwrap();
    other.id = "campaign_beside".into();
    other.chat_id = "c2".into();
    other.milestones[0].evidence.task_id = Some("tb".into());
    other.milestones[0].evidence.task_ids = Some(vec!["tb".into()]);
    manager.storage.save(&other).unwrap();
    let mut task = world.task("t1").unwrap();
    task.id = "tb".into();
    task.chat_id = "c2".into();
    world.keep(task);
    write_at(
        &at("Recordings/playthrough/playthrough-verdict.json"),
        &verdict,
    );

    gates.on.set(true);
    world.log.borrow_mut().clear();
    let ids: Vec<String> = run
        .side
        .rows()
        .iter()
        .map(|row| string(get(row, "id").unwrap()))
        .collect();
    let done = |at: usize| {
        get(&run.side.rows()[at], "delivery_reported").and_then(Value::as_number) == Some(1.0)
    };
    // Each campaign's sprint ends; each is taken to its first call before the next is heard.
    for (at_name, name) in ["A", "B"].into_iter().enumerate() {
        gates.drain();
        gates.who.set(name);
        // Its sprint left work in the tree.
        write_at(
            &at(&format!("Assets/Scripts/Lamp{name}.cs")),
            &format!("public class Lamp{name} {{}}\n"),
        );
        set_task(
            &world,
            TASKS[at_name],
            &object([("status", "completed".into())]),
        );
        let hearing: Vec<_> = world
            .listeners
            .borrow()
            .iter()
            .filter(|(_, event, _)| *event == "task:completed")
            .map(|(_, _, listener)| listener.clone())
            .collect();
        for listener in hearing {
            listener(TASKS[at_name], &"Sprint finished.".into()).unwrap();
        }
        until("the first call", || gates.waiting(name)).await;
    }
    // Then in turn: one call answers, and that campaign runs to its next call, or to its end.
    let mut turn = 0;
    while !gates.held.borrow().is_empty() {
        let at_name = turn % 2;
        turn += 1;
        let name = ["A", "B"][at_name];
        let Some(at_held) = gates.held.borrow().iter().position(|(who, _)| *who == name) else {
            continue;
        };
        gates.drain();
        gates.who.set(name);
        let (_, go) = gates.held.borrow_mut().remove(at_held).unwrap();
        go.set(true);
        until("the next call or the end", || {
            gates.waiting(name) || done(at_name)
        })
        .await;
        // What the end still writes has been written.
        if !gates.waiting(name) {
            let chain = manager.settle_chains.borrow().get(&ids[at_name]).cloned();
            chain.unwrap().await;
        }
    }
    gates.drain();
    let states: Vec<Value> = run
        .side
        .rows()
        .iter()
        .map(|row| {
            Value::Array(vec![
                get(row, "state").unwrap().clone(),
                get(row, "delivery_reported").unwrap().clone(),
            ])
        })
        .collect();
    let trace: Vec<Value> = gates
        .trace
        .borrow()
        .iter()
        .map(|l| l.as_str().into())
        .collect();
    let tickets = gates.tickets();
    gates.on.set(false);
    manager.dispose().unwrap().await;
    object([
        ("trace", Value::Array(trace)),
        ("states", Value::Array(states)),
        ("tickets", tickets.as_str().into()),
    ])
}

#[test]
fn one_final_settle_beside_another_calls_in_the_originals_order() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/order.json");
    assert_replay(&path, |case| {
        let input = case.input.clone();
        let mut runs = 0;
        set_run_ids(Some(Box::new(move || {
            runs += 1;
            format!("run-{runs}")
        })));
        let out = sb_rt::run(beside(input)).unwrap();
        set_run_ids(None);
        Outcome::Ok(out)
    });
}
