//! What the original keeps for a chat and a model as a request body may hold them
//! (`fixtures/sb-web/W12-WEB1/preference.ts`).
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/w3_prv4_manager.rs"]
#[allow(dead_code)]
mod manager;

use std::rc::Rc;

use common::chain::*;
use manager::*;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_manager::ModelCatalogLookup;

struct Listed(Vec<String>);

impl ModelCatalogLookup for Listed {
    fn get_provider_models(&self, _provider: &str) -> Vec<String> {
        self.0.clone()
    }
    fn get_provider_official_snapshot(
        &self,
        _provider: &str,
    ) -> Option<sb_contracts::agents::providers::provider_source_registry::ProviderOfficialSnapshot>
    {
        None
    }
    fn get_catalog_health(
        &self,
        _provider: &str,
    ) -> Option<sb_contracts::agents::providers::provider_types::ProviderCatalogHealth> {
        None
    }
}

fn rows(path: &str) -> String {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(path).unwrap();
    let rows = db
        .with(&handle, |c| {
            sb_sqlite::all(
                c,
                "SELECT chat_id, typeof(chat_id) AS chat_type, model, typeof(model) AS model_type FROM provider_preferences ORDER BY rowid",
                &[],
            )
        })
        .unwrap();
    db.close(&handle).unwrap();
    json::stringify(&Value::Array(rows.into_iter().map(Value::Object).collect())).unwrap()
}

#[test]
fn keeps_odd_chats_and_models_as_the_original_does() {
    world(|| async {
        let text = sb_replay::fixture_str!("sb-web/W12-WEB1/preference.json");
        let cases = json::parse(text).unwrap();
        let mut wrong = Vec::new();
        for case in cases.as_array().unwrap() {
            let setup = Setup::new();
            let manager = setup.manager(two());
            let listed = case.get("listed").and_then(Value::as_array).unwrap();
            let listed = listed.iter().map(|m| m.as_str().unwrap().to_string_lossy());
            manager.set_model_catalog(Some(Rc::new(Listed(listed.collect()))));
            let model = case.get("model").cloned().unwrap_or(Value::Undefined);
            let chat = case.get("chat").unwrap();
            let thrown = manager
                .set_preference_values(chat, "one", &model, None)
                .err()
                .map_or(Value::Null, |e| format!("{}: {}", e.name, e.message).into());
            let want = json::stringify(&Value::Array(vec![
                case.get("thrown").unwrap().clone(),
                case.get("rows").unwrap().clone(),
            ]))
            .unwrap();
            let got = format!(
                "[{},{}]",
                json::stringify(&thrown).unwrap(),
                rows(&setup.dir.join("provider-preferences.db"))
            );
            if want != got {
                let case = json::stringify(case).unwrap();
                wrong.push(format!("{case}\n  got {got}"));
            }
            manager.shutdown();
        }
        assert!(
            wrong.is_empty(),
            "{} differ\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    });
}
