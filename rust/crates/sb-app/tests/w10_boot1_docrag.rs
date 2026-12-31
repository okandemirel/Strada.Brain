//! `bootstrap-docrag.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_docrag::{
    DocIndexing, DocIndexingPipeline, NamedPackage, index_framework_docs,
};
use sb_js::json::Value;
use sb_log::Level;
use sb_rt::Task;
use w10_boot1_support::Log;

struct Package(&'static str);

impl NamedPackage for Package {
    fn name(&self) -> &str {
        self.0
    }
}

/// The mocked pipeline: it records its calls, and fails where it is told to.
#[derive(Default)]
struct Pipeline {
    calls: Rc<RefCell<Vec<String>>>,
    broken: Option<&'static str>,
    bad: Option<(&'static str, &'static str)>,
}

fn settled(value: Result<(), String>) -> Task<Result<(), String>> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl DocIndexingPipeline<Package> for Pipeline {
    fn initialize(&self) -> Task<Result<(), String>> {
        self.calls.borrow_mut().push("initialize".to_owned());
        settled(self.broken.map_or(Ok(()), |m| Err(m.to_owned())))
    }

    fn index_package(&self, pkg: &Package) -> Task<Result<(), String>> {
        self.calls.borrow_mut().push(format!("index:{}", pkg.0));
        settled(match self.bad {
            Some((name, message)) if name == pkg.0 => Err(message.to_owned()),
            _ => Ok(()),
        })
    }
}

fn index(pipeline: Pipeline, roots: Vec<Package>, log: &Log) -> DocIndexing {
    let logger = log.logger;
    sb_rt::run(async move { index_framework_docs(&pipeline, &roots, logger).await }).unwrap()
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_owned()).collect()
}

#[test]
fn index_framework_docs_audit_05_f1_d45_initializes_the_doc_store_and_indexes_every_package_root_in_that_order()
 {
    let pipeline = Pipeline::default();
    let calls = pipeline.calls.clone();
    let result = index(
        pipeline,
        vec![Package("com.strada.core"), Package("com.strada.modules")],
        &Log::new(),
    );
    assert_eq!(
        *calls.borrow(),
        [
            "initialize",
            "index:com.strada.core",
            "index:com.strada.modules"
        ]
    );
    assert_eq!(
        result,
        DocIndexing {
            indexed: names(&["com.strada.core", "com.strada.modules"]),
            failed: Vec::new(),
        }
    );
}

#[test]
fn index_framework_docs_audit_05_f1_d45_a_package_that_fails_is_named_and_the_others_are_still_indexed_a_store_that_cannot_initialize_indexes_nothing_guard()
 {
    let pipeline = Pipeline {
        bad: Some(("bad", "no docs")),
        ..Pipeline::default()
    };
    let log = Log::new();
    let result = index(pipeline, vec![Package("bad"), Package("good")], &log);
    assert_eq!(
        result,
        DocIndexing {
            indexed: names(&["good"]),
            failed: names(&["bad"]),
        }
    );
    let warned = log.lines(Level::Warn, "DocRAG indexing failed for a package");
    assert_eq!(warned.len(), 1);
    assert_eq!(warned[0].get("package"), Some(&Value::from("bad")));
    assert_eq!(warned[0].get("error"), Some(&Value::from("no docs")));

    let broken = Pipeline {
        broken: Some("locked"),
        ..Pipeline::default()
    };
    let calls = broken.calls.clone();
    let log = Log::new();
    let none = index(broken, vec![Package("x")], &log);
    assert_eq!(
        none,
        DocIndexing {
            indexed: Vec::new(),
            failed: names(&["x"]),
        }
    );
    assert_eq!(*calls.borrow(), ["initialize"]);
    let warned = log.lines(
        Level::Warn,
        "DocRAG store could not be initialized; framework docs stay unindexed",
    );
    assert_eq!(warned[0].get("error"), Some(&Value::from("locked")));
}
