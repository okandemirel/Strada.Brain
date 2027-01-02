//! A symbol extractor that throws, against the original's two vaults.

#![allow(clippy::unwrap_used)]

mod w4;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang, ExtractOutput, ISymbolExtractor,
};
use sb_contracts::vault::vault_interface::IVault;
use sb_js::json::{Value, parse};
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_retrieval::vault::extractors::set_extractor_stand_in;
use w4::vaults::{Api, Embedding, Folder, obsidian, paths, unity};

struct GivesUp;

#[async_trait::async_trait(?Send)]
impl ISymbolExtractor for GivesUp {
    fn lang(&self) -> ExtractLang {
        ExtractLang::Markdown
    }

    async fn extract(&self, _: ExtractInput) -> Result<ExtractOutput, AppError> {
        Err(AppError::new("the parser gave up"))
    }
}

/// The messages of the log's lines after the first `seen`.
fn warnings(log: &str, seen: usize) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .skip(seen)
        .filter_map(|line| parse(line).unwrap().as_object()?.get("message").cloned())
        .collect()
}

fn reindex(kind: &str, log: &str) -> Value {
    let folder = Folder::new();
    let vault: Rc<dyn IVault> = match kind {
        "unity" => Rc::new(unity(&folder)),
        _ => Rc::new(obsidian(
            &folder,
            "obsidian:test",
            &Embedding::new(),
            Rc::new(Api::Offline),
        )),
    };
    let file = log.to_owned();
    let (result, files, seen) = sb_rt::run(async move {
        set_extractor_stand_in(Some(&GivesUp));
        vault.init().await.unwrap();
        folder.write("note.md", "# Title\n\nSome words.\n");
        let seen = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .count();
        let result = match vault.reindex_file("note.md".to_owned()).unwrap().await {
            Ok(done) => object([("ok", Value::Bool(done))]),
            Err(error) => object([("threw", error.message.into())]),
        };
        let files: Vec<Value> = paths(&*vault).into_iter().map(Value::from).collect();
        vault.dispose().await.unwrap();
        (result, Value::Array(files), seen)
    })
    .unwrap();
    object([
        ("result", result),
        ("warnings", Value::Array(warnings(log, seen))),
        ("files", files),
    ])
}

#[test]
fn an_extractor_that_throws_is_met_as_by_the_original() {
    let logs = TempDir::new().unwrap();
    let log = logs.join("log.txt");
    sb_log::create_logger("warn", &log).unwrap();
    let fixture = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-goals/W12-DATA1/extractor.json"
    ));
    assert_replay(fixture, |case| {
        let kind = case.input.get("kind").and_then(Value::as_str).unwrap();
        // The unity vault of these helpers is named with a dash where the recording's has a colon.
        let found = reindex(&kind.to_string(), &log);
        let text = sb_js::json::stringify(&found)
            .unwrap()
            .replace("test-unity", "unity:test");
        Outcome::ok(parse(&text).unwrap())
    });
}
