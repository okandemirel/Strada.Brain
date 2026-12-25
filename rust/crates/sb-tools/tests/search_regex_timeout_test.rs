//! `src/agents/tools/search-regex-timeout.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use common::text;
use misc_support::{call, context, matches, project, write};
use sb_js::JsString;
use sb_js::json::Value;
use sb_tools::agents::tools::regex_line_matcher::WorkerLineMatcher;
use sb_tools::agents::tools::search::GrepSearchTool;
use sb_tools::error::Error;

/// Takes seconds on one thread (and doubles per extra character).
const BACKTRACKING: &str = "(x+x+)+y";

fn pathological() -> (sb_replay::TempDir, String) {
    let (dir, root) = project();
    write(
        &root,
        "Assets/Guids.asset",
        format!("guid: {}\n", "x".repeat(30)),
    );
    (dir, root)
}

fn ordinary() -> (sb_replay::TempDir, String) {
    let (dir, root) = project();
    write(
        &root,
        "Assets/A.cs",
        "class Player {}\n  class Enemy : Base {}\nnothing\n",
    );
    write(&root, "Assets/B.cs", "// CLASS Boss\nclass Boss {}\n");
    (dir, root)
}

#[test]
fn is_stopped_with_a_clear_error_and_the_event_loop_keeps_running_meanwhile() {
    let (_dir, root) = pathological();
    let context = context(&root);
    sb_rt::run(async move {
        let ticks = Rc::new(Cell::new(0));
        let done = Rc::new(Cell::new(false));
        let (count, stop) = (Rc::clone(&ticks), Rc::clone(&done));
        let ticker = sb_rt::start(async move {
            while !stop.get() {
                sb_rt::sleep(20.0).await;
                count.set(count.get() + 1);
            }
        });
        let started = Instant::now();
        let result = call(
            &GrepSearchTool::new(Some(300.0)),
            vec![("pattern", text(BACKTRACKING))],
            context,
        )
        .await;
        let elapsed = started.elapsed().as_millis();
        let seen = ticks.get();
        done.set(true);
        ticker.await;

        assert!(result.failed());
        assert!(matches(&result.content, "regex was stopped"));
        assert!(result.content.contains("Assets/Guids.asset"));
        assert!(elapsed < 2_000, "{elapsed}");
        assert!(seen > 3, "{seen}");
    })
    .unwrap();
}

#[test]
fn is_stopped_under_the_default_limit_of_the_tool_as_registered() {
    let (_dir, root) = pathological();
    let context = context(&root);
    sb_rt::run(async move {
        let started = Instant::now();
        let result = call(
            &GrepSearchTool::default(),
            vec![("pattern", text(BACKTRACKING))],
            context,
        )
        .await;
        assert!(result.failed());
        assert!(matches(&result.content, "regex was stopped"));
        assert!(started.elapsed().as_millis() < 5_000);
    })
    .unwrap();
}

#[test]
fn reports_every_matching_line_with_its_file_line_number_and_trimmed_text() {
    let (_dir, root) = ordinary();
    let context = context(&root);
    let result = sb_rt::run(async move {
        let input = vec![
            ("pattern", text("class \\w+")),
            ("file_pattern", text("Assets/*.cs")),
        ];
        call(&GrepSearchTool::default(), input, context).await
    })
    .unwrap();
    assert!(!result.failed());
    // glob does not promise an order across files; within a file it is line order.
    let mut lines = result.content.split('\n');
    assert_eq!(lines.next(), Some("Found 3 match(es):"));
    let mut lines: Vec<&str> = lines.collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "Assets/A.cs:1: class Player {}",
            "Assets/A.cs:2: class Enemy : Base {}",
            "Assets/B.cs:2: class Boss {}",
        ]
    );
}

#[test]
fn honours_case_sensitive_false() {
    let (_dir, root) = ordinary();
    let context = context(&root);
    let result = sb_rt::run(async move {
        let input = vec![
            ("pattern", text("class boss")),
            ("file_pattern", text("Assets/B.cs")),
            ("case_sensitive", Value::Bool(false)),
        ];
        call(&GrepSearchTool::default(), input, context).await
    })
    .unwrap();
    assert_eq!(
        result.content,
        "Found 2 match(es):\nAssets/B.cs:1: // CLASS Boss\nAssets/B.cs:2: class Boss {}"
    );
}

// ── Not in the original: the same instance still works after a timeout ─────────

#[test]
fn a_worker_line_matcher_works_before_and_after_a_timeout() {
    sb_rt::run(async {
        let m = WorkerLineMatcher::new(JsString::from(BACKTRACKING).units().to_vec(), "g", 200.0);
        for _ in 0..2 {
            let ok = m.find("xxy\nno".to_owned(), 20).await.unwrap();
            assert_eq!(ok.hits, [(0, "xxy".to_owned())]);
            let overrun = m.find("x".repeat(40), 20).await;
            assert!(matches!(overrun, Err(Error::RegexTimeout(_))));
        }
        let ok = m.find("xxy".to_owned(), 20).await.unwrap();
        assert_eq!(ok.hits, [(0, "xxy".to_owned())]);
        m.close().await;
    })
    .unwrap();
}

#[test]
fn a_grep_search_tool_works_on_a_later_call_after_a_timeout() {
    let (_dir, root) = pathological();
    write(&root, "Assets/Ok.cs", "xxy\n");
    let first = context(&root);
    let second = context(&root);
    let third = context(&root);
    sb_rt::run(async move {
        let tool = GrepSearchTool::new(Some(300.0));
        for (file, context, stopped) in [
            ("Assets/Ok.cs", first, false),
            ("Assets/Guids.asset", second, true),
            ("Assets/Ok.cs", third, false),
        ] {
            let held = vec![
                ("pattern", text(BACKTRACKING)),
                ("file_pattern", text(file)),
            ];
            let result = call(&tool, held, context).await;
            if stopped {
                assert!(matches(&result.content, "regex was stopped"));
            } else {
                assert_eq!(result.content, "Found 1 match(es):\nAssets/Ok.cs:1: xxy");
            }
        }
    })
    .unwrap();
}
