//! `src/agents/tools/regex-line-matcher.test.ts`

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_tools::agents::tools::regex_line_matcher::{LineMatchResult, WorkerLineMatcher};
use sb_tools::error::Error;

fn matcher(source: &str, flags: &str, timeout_ms: f64) -> WorkerLineMatcher {
    WorkerLineMatcher::new(JsString::from(source).units().to_vec(), flags, timeout_ms)
}

fn found(hits: &[(usize, &str)], line_count: usize) -> LineMatchResult {
    LineMatchResult {
        hits: hits.iter().map(|&(i, l)| (i, l.to_owned())).collect(),
        line_count,
    }
}

#[test]
fn tests_every_line_from_its_start_in_order_up_to_the_limit() {
    sb_rt::run(async {
        let m = matcher("a\\w", "g", 2_000.0);
        assert_eq!(
            m.find("ab\nxx\nac ad\nae".to_owned(), 10).await.unwrap(),
            found(&[(0, "ab"), (2, "ac ad"), (3, "ae")], 4)
        );
        assert_eq!(
            m.find("ab\nac\nad".to_owned(), 2).await.unwrap(),
            found(&[(0, "ab"), (1, "ac")], 3)
        );
        m.close().await;
    })
    .unwrap();
}

#[test]
fn rejects_an_overrunning_match_with_regex_timeout_error_and_a_later_match_gets_a_fresh_worker() {
    sb_rt::run(async {
        let m = matcher("(x+x+)+y", "g", 200.0);
        let overrun = m.find("x".repeat(40), 20).await;
        assert!(matches!(overrun, Err(Error::RegexTimeout(_))));
        assert_eq!(
            m.find("xxy".to_owned(), 20).await.unwrap(),
            found(&[(0, "xxy")], 1)
        );
        m.close().await;
    })
    .unwrap();
}
