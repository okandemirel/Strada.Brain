//! `tests/vault/server-vault-routes.graph.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web2_vault_support;

use std::future::ready;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::{
    IVault, SymbolKind, VaultBacklinks, VaultEdge, VaultFile, VaultKind, VaultQuery,
    VaultQueryResult, VaultStats, VaultSymbol, VaultSyncResult, VaultUpdate, VaultWikilink,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{self, Value};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_testkit::test_helpers::{ResponseOverrides, create_mock_provider};
use serde_json::json;
use w10_web2_vault_support::*;

const CANVAS: &str = concat!(
    r#"{"nodes":[{"id":"a","type":"text","text":"**class** Foo","x":0,"y":0,"#,
    r#""width":100,"height":60,"file":"a.ts"}],"edges":[]}"#
);

/// A vault with the optional graph methods.
struct GraphVault;

#[async_trait::async_trait(?Send)]
impl IVault for GraphVault {
    fn id(&self) -> String {
        "v".to_owned()
    }
    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }
    fn root_path(&self) -> String {
        "/tmp".to_owned()
    }
    async fn init(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        Err(AppError::new("not asked"))
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        Err(AppError::new("not asked"))
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        Err(AppError::new("not asked"))
    }
    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(Vec::new())
    }
    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        Ok(if path == "a.cs" {
            "public class Move { }".to_owned()
        } else {
            String::new()
        })
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| ()))
    }
    fn read_canvas(&self) -> Option<LocalFuture<'_, Result<Value, AppError>>> {
        Some(Box::pin(ready(Ok(json::parse(CANVAS).unwrap()))))
    }
    fn find_callers<'a>(
        &'a self,
        symbol_id: &'a str,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultEdge>, AppError>>> {
        let edges = if symbol_id == "missing" {
            Vec::new()
        } else {
            vec![VaultEdge {
                from_symbol: "csharp::a.cs::Caller".to_owned(),
                to_symbol: symbol_id.to_owned(),
                kind: "calls".into(),
                at_line: 7.0,
                resolved: None,
            }]
        };
        Some(Box::pin(ready(Ok(edges))))
    }
    fn find_symbols_by_name<'a>(
        &'a self,
        name: &'a str,
        _: Option<f64>,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultSymbol>, AppError>>> {
        let symbols = if name == "Move" {
            vec![VaultSymbol {
                symbol_id: "csharp::a.cs::Move".to_owned(),
                path: "a.cs".to_owned(),
                kind: SymbolKind::Method,
                name: "Move".to_owned(),
                display: "Move".to_owned(),
                start_line: 1.0,
                end_line: 1.0,
                doc: None,
            }]
        } else {
            Vec::new()
        };
        Some(Box::pin(ready(Ok(symbols))))
    }
    fn list_backlinks<'a>(
        &'a self,
        path: &'a str,
    ) -> Option<LocalFuture<'a, Result<VaultBacklinks, AppError>>> {
        let wikilinks = if path == "n1.md" {
            vec![VaultWikilink {
                from_note: "n2.md".to_owned(),
                target: "n1.md".to_owned(),
                resolved: true,
                original_target: None,
            }]
        } else {
            Vec::new()
        };
        Some(Box::pin(ready(Ok(VaultBacklinks {
            wikilinks,
            callers: Vec::new(),
        }))))
    }
}

fn served(with_provider: bool) -> Routes {
    let registry = VaultRegistry::new();
    registry.register(Rc::new(GraphVault), None).unwrap();
    let mut ctx = with_registry(&registry);
    if with_provider {
        ctx.llm_provider = Some(Rc::new(create_mock_provider(ResponseOverrides {
            text: Some("Manages player movement.".into()),
            ..ResponseOverrides::default()
        })));
    }
    Routes::new(ctx)
}

const SUMMARIZE: &str = "/api/vaults/v/symbols/csharp::a.cs::Move/summarize";

#[test]
fn get_canvas_returns_the_canvas_json() {
    sb_rt::run(async {
        let answer = served(false).get("/api/vaults/v/canvas").await;
        assert_eq!(answer.status, 200);
        assert_eq!(answer.text, CANVAS);
    })
    .unwrap();
}

#[test]
fn get_symbols_by_name_returns_matches() {
    sb_rt::run(async {
        let answer = served(false)
            .get("/api/vaults/v/symbols/by-name?q=Move")
            .await;
        assert_eq!(
            answer.text,
            concat!(
                r#"{"items":[{"symbolId":"csharp::a.cs::Move","path":"a.cs","kind":"method","#,
                r#""name":"Move","display":"Move","startLine":1,"endLine":1,"doc":null}]}"#
            )
        );
    })
    .unwrap();
}

#[test]
fn get_symbol_callers_returns_edges() {
    sb_rt::run(async {
        let answer = served(false)
            .get("/api/vaults/v/symbols/target/callers")
            .await;
        assert_eq!(answer.json()["items"].as_array().unwrap().len(), 1);
        assert_eq!(answer.json()["items"][0]["toSymbol"], "target");
    })
    .unwrap();
}

#[test]
fn rejects_missing_q_on_symbols_by_name() {
    sb_rt::run(async {
        let answer = served(false).get("/api/vaults/v/symbols/by-name").await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json()["error"], "invalid q");
    })
    .unwrap();
}

#[test]
fn get_note_backlinks_returns_wikilinks_and_callers() {
    sb_rt::run(async {
        let answer = served(false)
            .get("/api/vaults/v/notes/n1.md/backlinks")
            .await;
        assert_eq!(
            answer.json(),
            json!({
                "wikilinks": [{"fromNote": "n2.md", "target": "n1.md", "resolved": true}],
                "callers": [],
            })
        );
    })
    .unwrap();
}

#[test]
fn get_note_backlinks_blocks_unsafe_paths() {
    sb_rt::run(async {
        let answer = served(false)
            .get("/api/vaults/v/notes/../etc/passwd/backlinks")
            .await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json()["error"], "invalid path");
    })
    .unwrap();
}

#[test]
fn post_symbol_summarize_returns_ai_summary() {
    sb_rt::run(async {
        let answer = served(true).send("POST", SUMMARIZE, &[], "").await;
        assert_eq!(answer.json()["summary"], "Manages player movement.");
    })
    .unwrap();
}

#[test]
fn post_symbol_summarize_returns_503_without_llm_provider() {
    sb_rt::run(async {
        let answer = served(false).send("POST", SUMMARIZE, &[], "").await;
        assert_eq!(answer.status, 503);
        assert_eq!(answer.json()["error"], "LLM provider not available");
    })
    .unwrap();
}
