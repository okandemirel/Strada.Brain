//! The port beside the original on real checkouts of Strada.Core, Strada.Modules and Strada.MCP
//! (`fixtures/sb-app/W12-REAL1/neighbours.mjs`: `strada sync`, two daemon starts, the stored
//! snapshots and the framework lines of the log), then the port's prompt section over the
//! original's own database.
//!
//! Needs Node, `npm ci` and `STRADA_NEIGHBOURS`: a folder holding the three checkouts. At the
//! commits `neighbours.json` names, the original's answers must also be the recorded ones.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use sb_codeintel::intelligence::framework::framework_prompt_generator::FrameworkPromptGenerator;
use sb_codeintel::intelligence::framework::framework_store::FrameworkKnowledgeStore;
use sb_js::json::{Value, parse, stringify};
use sb_sqlite::Db;

/// Both tests start a daemon of this checkout, and one install runs one at a time.
static ONE_INSTALL: Mutex<()> = Mutex::new(());

#[test]
#[ignore = "needs real checkouts: STRADA_NEIGHBOURS=<dir> (see the module's head)"]
fn the_port_reads_the_real_neighbours_as_the_original_does() {
    let _one = ONE_INSTALL.lock().unwrap_or_else(PoisonError::into_inner);
    let neighbours = std::env::var("STRADA_NEIGHBOURS").expect("STRADA_NEIGHBOURS");
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let fixtures = repository.join("rust/fixtures/sb-app/W12-REAL1");
    let keep = sb_replay::TempDir::new().unwrap();
    let keep = Path::new(&keep.path()).canonicalize().unwrap();
    let result = keep.join("result.json");

    let status = Command::new("node")
        .arg(fixtures.join("neighbours.mjs"))
        .arg(&neighbours)
        .arg(env!("CARGO_BIN_EXE_strada"))
        .args([&result, &keep])
        .current_dir(&repository)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "the port and the original differ (see above)"
    );

    let read = |path: &Path| parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    let seen = read(&result);
    let recorded = read(&fixtures.join("neighbours.json"));
    let commits = |v: &Value| stringify(v.get("commits").unwrap());
    if commits(&seen) == commits(&recorded) {
        assert_eq!(stringify(&seen), stringify(&recorded));
    } else {
        eprintln!("other commits than recorded: only the side-by-side comparison holds");
    }

    // Over one database the section is the same to the byte, whatever order the files came in.
    let original = std::fs::read_to_string(keep.join("prompt.txt")).unwrap();
    assert!(
        sb_js::len16(&original) > 1000,
        "the original's section is empty: {original}"
    );
    let db = keep.join("framework-knowledge.db");
    let port = sb_rt::run(async move {
        let store =
            FrameworkKnowledgeStore::new(Db::spawn().unwrap(), db.to_str().unwrap()).unwrap();
        store.initialize().unwrap();
        let store = Rc::new(store);
        let section = FrameworkPromptGenerator::new(store.clone(), None, None)
            .build_framework_knowledge_section()
            .unwrap()
            .unwrap()
            .to_string_lossy();
        store.close().unwrap();
        section
    })
    .unwrap();
    assert_eq!(port, original);
}

/// The real Strada.MCP loaded by both engines (`fixtures/sb-app/W12-REAL1/mcp.mjs`): the tools the
/// model is offered, and what it gets back from calls no Unity editor is needed for, batches among
/// them. Needs `npm ci` run in the checkout.
#[test]
#[ignore = "needs real checkouts: STRADA_NEIGHBOURS=<dir> (see the module's head)"]
fn the_port_serves_the_real_strada_mcp_as_the_original_does() {
    let _one = ONE_INSTALL.lock().unwrap_or_else(PoisonError::into_inner);
    let neighbours = std::env::var("STRADA_NEIGHBOURS").expect("STRADA_NEIGHBOURS");
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let fixtures = repository.join("rust/fixtures/sb-app/W12-REAL1");
    let keep = sb_replay::TempDir::new().unwrap();
    let result = Path::new(&keep.path()).join("mcp.json");

    let status = Command::new("node")
        .arg(fixtures.join("mcp.mjs"))
        .arg(Path::new(&neighbours).join("Strada.MCP"))
        .arg(env!("CARGO_BIN_EXE_strada"))
        .arg(&result)
        .current_dir(&repository)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "the port and the original differ (see above)"
    );

    let read = |path: &Path| parse(&sb_replay::read_to_string(path).unwrap()).unwrap();
    let seen = read(&result);
    let recorded = read(&fixtures.join("mcp.json"));
    let commit = |v: &Value| stringify(v.get("commit").unwrap());
    if commit(&seen) == commit(&recorded) {
        assert_eq!(stringify(&seen), stringify(&recorded));
    } else {
        eprintln!("another commit than recorded: only the side-by-side comparison holds");
    }
}
