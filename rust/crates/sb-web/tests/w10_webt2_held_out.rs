//! The original canvas and change review handlers' recorded answers
//! (`fixtures/sb-web/W10-WEBT2/record-held-out.ts`), asked of these: status line, headers, body,
//! log lines, and the rows and files left behind.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web3_routes_support;
mod w10_webt2_support;

use std::rc::Rc;

use common::TempDir;
use sb_js::json::{self, Value};
use sb_log::logger::get_log_ring_buffer;
use sb_sqlite::Db;
use sb_web::channels::web::transport::http::Exchange;
use sb_web::dashboard::canvas_routes::handle_canvas_route;
use sb_web::dashboard::canvas_storage::CanvasStorage;
use sb_web::dashboard::change_review_routes::handle_change_review_route;
use sb_web::dashboard::test_hooks::serve;
use w10_web3_routes_support::{context, machine};
use w10_webt2_support::held_out::*;

const MARK: &str = "-- next step --";

/// The cases are asked one after another: the log they share is the process's.
#[test]
fn the_original_answers_are_given() {
    sb_rt::run(async {
        let _ = sb_log::logger::create_logger_with_console(
            "warn",
            "/dev/null",
            Box::new(std::io::sink()),
        );
        let fixture = fixture();
        let mut report = Report::new(&fixture);
        for case in list(&fixture, "canvas") {
            canvas_case(case, &mut report).await;
        }
        for case in list(&fixture, "reviews") {
            review_case(case, &mut report).await;
        }
        report.finish();
    })
    .unwrap();
}

#[test]
fn a_store_opens_over_the_tables_the_original_opens() {
    let fixture = fixture();
    for case in list(&fixture, "tables") {
        let table = text(case, "table").unwrap();
        let db = Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        let sql = table.clone();
        db.with(&handle, move |c| sb_sqlite::exec(c, &sql)).unwrap();
        let error = CanvasStorage::new(db, handle).err().map(|e| e.to_string());
        assert_eq!(error, text(case, "error"), "{table}");
    }
}

fn mark() {
    let _ = sb_log::get_logger().unwrap().error(MARK, None);
}

/// `[level, message, meta]` of what was logged since the mark.
fn logged() -> Vec<Value> {
    let all = get_log_ring_buffer();
    let marked = |e: &sb_log::logger::LogEntry| e.message == MARK;
    let from = all.iter().rposition(marked).unwrap();
    all[from + 1..]
        .iter()
        .map(|e| {
            Value::Array(vec![
                e.level.name().into(),
                e.message.clone().into(),
                e.meta.clone().map_or(Value::Null, Value::Object),
            ])
        })
        .collect()
}

async fn canvas_case(case: &Value, report: &mut Report<'_>) {
    let name = text(case, "name").unwrap();
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let run = |sql: String| db.with(&handle, move |c| sb_sqlite::exec(c, &sql)).unwrap();
    if let Some(table) = text(case, "table") {
        run(table);
    }
    let storage = Rc::new(CanvasStorage::new(db.clone(), handle.clone()).unwrap());
    let given = storage.clone();
    let (with, without) = (
        server(move |url, method, ex| handle_canvas_route(url, method, ex, Some(&given))),
        server(|url, method, ex| handle_canvas_route(url, method, ex, None)),
    );
    identify(&[]);
    for (at, step) in list(case, "steps").iter().enumerate() {
        mark();
        if let Some(ids) = member(step, "identities") {
            identify_as(ids);
            continue;
        }
        if let Some(sql) = text(step, "sql") {
            run(sql);
            continue;
        }
        let absent = member(step, "without").is_some();
        let port = if absent { &without } else { &with }.port();
        let answer = ask(port, step).await;
        let name = format!("{name} #{at} {}", asked(step));
        report.answer(&name, step, answer, logged(), "");
        if let Some(want) = member(step, "rows") {
            let rows = db.with(&handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT *, typeof(id) || ' ' || typeof(project_fingerprint) || ' ' || typeof(viewport) || ' ' || typeof(version)
          || ' ' || typeof(created_at) AS types FROM canvas_states ORDER BY rowid",
                    &[],
                )
            });
            let rows = rows.map_or(Value::Null, |rows| {
                Value::Array(rows.into_iter().map(Value::Object).collect())
            });
            report.kept(&format!("{name}: rows"), want, &rows);
        }
    }
}

async fn review_case(case: &Value, report: &mut Report<'_>) {
    let name = text(case, "name").unwrap();
    let root = TempDir::new("sb-webt2-");
    let home = TempDir::new("sb-webt2-home-");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut ctx = context();
    ctx.project_root = Some(project.clone());
    ctx.machine = Some(machine(&home.path()));
    let (ctx, bare) = (Rc::new(ctx), Rc::new(context()));
    let (with, without) = (
        server(move |url, method, ex| handle_change_review_route(url, method, ex, &ctx)),
        server(move |url, method, ex| handle_change_review_route(url, method, ex, &bare)),
    );
    identify(&[]);
    for (at, step) in list(case, "steps").iter().enumerate() {
        mark();
        if let Some(ids) = member(step, "identities") {
            identify_as(ids);
            continue;
        }
        if let Some(files) = member(step, "files") {
            write_files(&project, &root.path(), files);
            continue;
        }
        let name = format!("{name} #{at} {}", asked(step));
        if let Some(Value::Array(paths)) = member(step, "read") {
            let got = paths
                .iter()
                .map(|path| {
                    let path = path.as_str().unwrap().to_string_lossy();
                    std::fs::read_to_string(format!("{project}/{path}")).map_or(
                        Value::Null,
                        |text| {
                            let root = root.path();
                            // Windows' separator is escaped inside JSON.
                            let text = text.replace(&root.replace('\\', "\\\\"), "<root>");
                            masked(&text.replace(&root, "<root>")).into()
                        },
                    )
                })
                .collect();
            report.same(&name, &Value::Array(got), member(step, "got").unwrap());
            continue;
        }
        let absent = member(step, "without").is_some();
        let port = if absent { &without } else { &with }.port();
        let answer = ask(port, step).await;
        report.answer(&name, step, answer, logged(), &root.path());
    }
}

/// The handler on a loopback port; 299 is the answer to what it does not take.
fn server(
    route: impl Fn(&str, &str, &Exchange) -> bool + 'static,
) -> sb_web::channels::web::transport::http::Server {
    serve(Rc::new(move |ex: Exchange| {
        let (url, method) = (ex.req.url.clone(), ex.req.method.clone());
        if !route(&url, &method, &ex) {
            ex.res.write_head(299, &[]).unwrap();
            ex.res.end(b"");
        }
    }))
    .unwrap()
}

/// Every text a preview or an answer can carry was compared as JavaScript writes it.
#[test]
fn the_mask_takes_only_the_clock() {
    let now = sb_rt::date_now();
    let text = format!("{{\"a\":{now},\"b\":9007199254740992,\"c\":1234567890123}}");
    assert_eq!(
        masked(&text),
        "{\"a\":1772600767000,\"b\":9007199254740992,\"c\":1234567890123}"
    );
    assert_eq!(json::stringify(&Value::Number(1.0)).unwrap(), "1");
}
