//! The chat confirmation on inputs the original's test file does not make: sessions of calls
//! through the orchestrator and requests over the whole route, compared with what the original
//! did (`fixtures/sb-app/W10-ITG3/chat-write-held-out.ts`): what the model is told, every
//! question put, what ran, how the tasks ended and what the chat tables hold.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod w10_itg3_chat_write_support;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::ConfirmationRequest;
use sb_js::json::{Object, Value, parse, stringify};
use w10_itg3_chat_write_support::gate::*;
use w10_itg3_chat_write_support::*;

const TABLES: [&str; 5] = [
    "chat_task",
    "chat_lineage",
    "chat_trust",
    "chat_task_use",
    "chat_trust_path",
];

fn cases(op: &str) -> Vec<sb_replay::Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-ITG3/chat-write-held-out.json");
    let cases: Vec<_> = sb_replay::load(&path)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == op)
        .collect();
    assert!(!cases.is_empty());
    cases
}

fn expected(case: &sb_replay::Case) -> Value {
    match &case.expect {
        sb_replay::Outcome::Ok(value) => value.clone(),
        sb_replay::Outcome::Err { message, .. } => panic!("the original threw: {message}"),
    }
}

fn word(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(text)
}

fn list(value: &Value, key: &str) -> Vec<Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn words(value: &Value, key: &str) -> Vec<String> {
    let items = list(value, key);
    items
        .iter()
        .map(|item| text(item.as_str().unwrap()))
        .collect()
}

#[allow(clippy::cast_precision_loss)] // a few calls
fn count(value: usize) -> Value {
    Value::Number(value as f64)
}

fn or_null(value: Option<sb_js::JsString>) -> Value {
    value.map_or(Value::Null, Value::String)
}

fn question(asked: &ConfirmationRequest) -> Value {
    let options = asked.options.iter().map(|o| Value::String(o.clone()));
    Value::Object(object(&[
        ("chatId", Value::from(asked.chat_id.as_str())),
        (
            "userId",
            asked.user_id.as_deref().map_or(Value::Null, Value::from),
        ),
        ("question", Value::String(asked.question.clone())),
        ("details", or_null(asked.details.clone())),
        ("options", Value::Array(options.collect())),
    ]))
}

/// A tool that counts its runs; `file_write` really writes.
fn tool(name: &str, ran: &Rc<Cell<usize>>) -> Rc<dyn ITool> {
    let mut stub = Stub::answering(name, "", ran.clone());
    stub.declared_read_only = Some(false);
    let own = name.to_owned();
    stub.effect = Rc::new(move |given, context| {
        let path = given.get("path").and_then(Value::as_str).map(text);
        if let (true, Some(path)) = (own == "file_write", path)
            && !path.starts_with("..")
        {
            let content = text(given.get("content").and_then(Value::as_str).unwrap());
            put(&context.project_path, &path, &content);
        }
        format!("{own} ran")
    });
    Rc::new(stub)
}

/// The outcome with the project's folder and the tasks' ids as the recording writes them.
fn masked(value: &Value, dir: &str, ids: &[(String, String)]) -> Value {
    // The folder as the JSON text holds it.
    let dir = dir.replace('\\', r"\\");
    let mut said = stringify(value).unwrap().replace(&dir, "<project>");
    // The last ids first: an earlier one may begin a later one.
    for (alias, id) in ids.iter().rev() {
        said = said.replace(id, &format!("<{alias}>"));
    }
    parse(&said).unwrap()
}

/// The two outcomes step by step, so a difference names its step.
fn same(name: &str, ours: &[Value], theirs: &[Value]) {
    for (at, (ours, theirs)) in ours.iter().zip(theirs).enumerate() {
        assert_eq!(ours, theirs, "{name}, outcome {at}");
    }
    assert_eq!(ours.len(), theirs.len(), "{name}");
}

async fn session(case: sb_replay::Case) {
    let r = gate(GateOptions {
        committed: words(&case.input, "committed"),
        ..GateOptions::default()
    });
    let ran = Rc::new(Cell::new(0));
    for name in words(&case.input, "tools") {
        r.add(tool(&name, &ran));
    }
    let mut ids: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for step in list(&case.input, "steps") {
        let user = word(&step, "user").unwrap_or_else(|| SENDER.to_owned());
        if let Some(alias) = word(&step, "task") {
            ids.push((alias, r.task(&user)));
        } else if step.get("put").is_some() {
            for path in words(&step, "put") {
                put(&r.dir, &path, "before\n");
            }
        } else if let Some(alias) = word(&step, "end") {
            let id = &ids.iter().find(|(a, _)| *a == alias).unwrap().1;
            let said = js("The words.");
            match word(&step, "how").unwrap().as_str() {
                "complete" => r.tasks.complete(id, &said).unwrap(),
                "fail" => r.tasks.fail(id, &said).unwrap(),
                _ => r.tasks.block(id, &said).unwrap(),
            }
            let row = r.tasks.get_status(id).unwrap().unwrap();
            out.push(Value::Object(object(&[
                ("status", Value::from(row.status.as_str())),
                ("result", or_null(row.result)),
                ("error", or_null(row.error)),
            ])));
        } else if step.get("trust").is_some() {
            let said = autonomous(&r, words(&step, "trust"), user).await;
            out.push(Value::Array(
                said.iter().map(|s| Value::from(s.as_str())).collect(),
            ));
        } else {
            let run = word(&step, "run").unwrap();
            let (alias, node) = match run.split_once(':') {
                Some((alias, node)) => (alias, Some(node)),
                None => (run.as_str(), None),
            };
            let id = &ids.iter().find(|(a, _)| a == alias).unwrap().1;
            let extra = match node {
                Some(node) => Extra::delegated(format!("{id}:{node}")),
                None => Extra::run(id),
            };
            r.channel.once.borrow_mut().clear();
            if let Some(answer) = word(&step, "answer") {
                r.channel.answer_once(answering(&answer));
            }
            let (asked, before) = (r.asked(), ran.get());
            let name = word(&step, "call").unwrap();
            let given = step.get("input").unwrap().clone();
            let result = r.invoke(&name, given, extra).await;
            let questions = r.channel.asked.borrow()[asked..]
                .iter()
                .map(question)
                .collect();
            out.push(Value::Object(object(&[
                ("told", Value::String(result.content)),
                ("isError", Value::Bool(result.is_error == Some(true))),
                ("ran", count(ran.get() - before)),
                ("asked", Value::Array(questions)),
            ])));
        }
    }
    let db = sb_sqlite::open_database(&format!("{}/tasks.db", r.dir)).unwrap();
    // The task of the harness itself, which the recording has not.
    let own = format!(
        "SELECT * FROM {{}} WHERE task_id <> '{}' ORDER BY rowid",
        r.task_run_id
    );
    let mut store = Object::new();
    for table in TABLES {
        let sql = if table == "chat_task" {
            own.replace("{}", table)
        } else {
            format!("SELECT * FROM {table} ORDER BY rowid")
        };
        let rows = sb_sqlite::all(&db, &sql, &[]).unwrap();
        store.insert(
            table,
            Value::Array(rows.into_iter().map(Value::Object).collect()),
        );
    }
    let theirs = expected(&case);
    let ours = masked(&Value::Array(out), &r.dir, &ids);
    same(&case.name, ours.as_array().unwrap(), &list(&theirs, "out"));
    let store = masked(&Value::Object(store), &r.dir, &ids);
    for table in TABLES {
        same(
            &format!("{}, {table}", case.name),
            &list(&store, table),
            &list(theirs.get("store").unwrap(), table),
        );
    }
    drop(db);
    r.run.close().await;
}

#[test]
fn sessions_of_calls_go_as_in_the_original() {
    run(async {
        for case in cases("session") {
            session(case).await;
        }
    });
}

async fn route(case: sb_replay::Case) {
    let calls = list(&case.input, "calls")
        .iter()
        .map(|c| {
            let input = c.get("input").unwrap().clone();
            tool_call(&word(c, "id").unwrap(), &word(c, "name").unwrap(), input)
        })
        .collect();
    let r = setup(Setup {
        calls,
        ..Setup::default()
    });
    let committed = words(&case.input, "committed");
    if !committed.is_empty() {
        commit(&r.dir, &committed);
    }
    for answer in words(&case.input, "answers") {
        r.channel.answer_once(answering(&answer));
    }
    let ran = Rc::new(Cell::new(0));
    for name in words(&case.input, "tools") {
        r.orch.add_tool(tool(&name, &ran), None).unwrap();
    }
    r.send_text(&word(&case.input, "text").unwrap()).await;
    let retries = case
        .input
        .get("retries")
        .and_then(Value::as_number)
        .unwrap();
    let theirs = expected(&case);
    let mut ids = Vec::new();
    let mut out = Vec::new();
    let mut id = r.only().id;
    for attempt in 0u32.. {
        ids.push((format!("t{attempt}"), id.clone()));
        r.settled(&id).await;
        let row = r.tasks.get_status(&id).unwrap().unwrap();
        let asked = r.channel.asked.borrow_mut().split_off(0);
        out.push(Value::Object(object(&[
            ("status", Value::from(row.status.as_str())),
            ("result", or_null(row.result)),
            ("error", or_null(row.error)),
            ("ran", count(ran.get())),
            ("chats", count(r.model.chats.get())),
            ("asked", Value::Array(asked.iter().map(question).collect())),
        ])));
        if f64::from(attempt) >= retries {
            break;
        }
        r.model.reset_script();
        id = r.tasks.retry_task(&id).unwrap().unwrap().id;
    }
    let ours = masked(&Value::Array(out), &r.dir, &ids);
    same(
        &case.name,
        ours.as_array().unwrap(),
        theirs.as_array().unwrap(),
    );
    r.close().await;
}

#[test]
fn requests_over_the_whole_route_go_as_in_the_original() {
    run(async {
        for case in cases("route") {
            route(case).await;
        }
    });
}
