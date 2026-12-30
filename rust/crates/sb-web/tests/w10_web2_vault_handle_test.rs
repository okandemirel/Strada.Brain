//! `tests/vault/handle-vault-routes.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web2_vault_support;

use std::rc::Rc;

use sb_contracts::vault::vault_interface::{
    VaultChunk, VaultFile, VaultFileKind, VaultFileLang, VaultHit, VaultHitScores, VaultKind,
    VaultQueryResult, VaultSyncResult,
};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_testkit::test_helpers::FakeVault;
use serde_json::json;
use w10_web2_vault_support::*;

const BASE: &str = "/api/vaults/unity:abc";

fn file(path: &str, lang: VaultFileLang) -> VaultFile {
    VaultFile {
        path: path.to_owned(),
        blob_hash: String::new(),
        mtime_ms: 0.0,
        size: 0.0,
        lang,
        kind: VaultFileKind::Source,
        indexed_at: 0.0,
    }
}

fn the_vault() -> FakeVault {
    let vault = fake_vault("unity:abc");
    vault.list_files.mock_implementation(|()| {
        Ok(vec![
            file("a.cs", VaultFileLang::Csharp),
            file("b.md", VaultFileLang::Markdown),
        ])
    });
    vault.read_file.mock_implementation(|path| {
        let body = if path == "a.cs" { "ALPHA" } else { "BETA" };
        Box::pin(std::future::ready(Ok(body.to_owned())))
    });
    vault.query.mock_resolved_value(Ok(VaultQueryResult {
        hits: vec![VaultHit {
            chunk: VaultChunk {
                chunk_id: "c".to_owned(),
                path: "a.cs".to_owned(),
                start_line: 1.0,
                end_line: 1.0,
                content: "x".into(),
                token_count: 1.0,
            },
            scores: VaultHitScores {
                fts: Some(1.0),
                hnsw: Some(0.9),
                rrf: 0.1,
            },
        }],
        budget_used: 1.0,
        truncated: false,
    }));
    vault.sync.mock_resolved_value(Ok(VaultSyncResult {
        changed: 2.0,
        failed: 0.0,
        duration_ms: 50.0,
        canvas: None,
    }));
    vault
}

fn served(name: Option<&str>) -> (Routes, Rc<FakeVault>) {
    let registry = VaultRegistry::new();
    let vault = Rc::new(the_vault());
    registry.register(vault.clone(), name).unwrap();
    (Routes::new(with_registry(&registry)), vault)
}

#[test]
fn get_api_vaults_lists_vaults_with_a_name_and_without_root_path() {
    sb_rt::run(async {
        let answer = served(None).0.get("/api/vaults").await;
        assert_eq!(answer.status, 200);
        assert_eq!(
            answer.json()["items"][0],
            json!({"id": "unity:abc", "kind": "unity-project", "name": "Unity Project"})
        );
    })
    .unwrap();
}

#[test]
fn get_api_vaults_returns_the_registered_name_when_one_exists() {
    sb_rt::run(async {
        let answer = served(Some("My Project")).0.get("/api/vaults").await;
        assert_eq!(answer.json()["items"][0]["id"], "unity:abc");
        assert_eq!(answer.json()["items"][0]["name"], "My Project");
    })
    .unwrap();
}

#[test]
fn get_api_vaults_falls_back_to_a_path_free_kind_label_per_kind() {
    sb_rt::run(async {
        let registry = VaultRegistry::new();
        for (id, kind, root) in [
            ("self:x", VaultKind::Self_, "/abs/secret/self"),
            ("obs:y", VaultKind::Obsidian, "/abs/secret/obs"),
        ] {
            let mut vault = fake_vault(id);
            vault.kind = kind;
            vault.root_path = root.to_owned();
            registry.register(Rc::new(vault), None).unwrap();
        }
        let answer = Routes::new(with_registry(&registry))
            .get("/api/vaults")
            .await;
        let body = answer.json();
        let names: Vec<(&str, &str)> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| (i["id"].as_str().unwrap(), i["name"].as_str().unwrap()))
            .collect();
        assert_eq!(
            names,
            [
                ("self:x", "Strada.Brain (self)"),
                ("obs:y", "Obsidian Vault")
            ]
        );
    })
    .unwrap();
}

#[test]
fn get_tree_returns_the_file_list() {
    sb_rt::run(async {
        let answer = served(None).0.get(&format!("{BASE}/tree")).await;
        assert_eq!(
            answer.json(),
            json!({"items": [{"path": "a.cs", "lang": "csharp"}, {"path": "b.md", "lang": "markdown"}]})
        );
    })
    .unwrap();
}

#[test]
fn get_file_returns_the_body() {
    sb_rt::run(async {
        let routes = served(None).0;
        let answer = routes.get(&format!("{BASE}/file?path=b.md")).await;
        assert_eq!(answer.json()["body"], "BETA");
    })
    .unwrap();
}

#[test]
fn get_file_truncates_the_body_to_max_chars_when_provided() {
    sb_rt::run(async {
        let routes = served(None).0;
        let answer = routes
            .get(&format!("{BASE}/file?path=a.cs&maxChars=2"))
            .await;
        assert_eq!(answer.json()["body"], "AL");
    })
    .unwrap();
}

#[test]
fn get_file_returns_the_full_body_when_max_chars_is_absent_or_invalid() {
    sb_rt::run(async {
        let routes = served(None).0;
        let full = routes.get(&format!("{BASE}/file?path=a.cs")).await;
        assert_eq!(full.json()["body"], "ALPHA");
        let bad = routes
            .get(&format!("{BASE}/file?path=a.cs&maxChars=-1"))
            .await;
        assert_eq!(bad.json()["body"], "ALPHA");
    })
    .unwrap();
}

#[test]
fn get_file_blocks_path_traversal_plain_and_url_encoded_with_400() {
    sb_rt::run(async {
        let routes = served(None).0;
        for path in ["../etc/passwd", "%2e%2e/etc"] {
            let answer = routes.get(&format!("{BASE}/file?path={path}")).await;
            assert_eq!(answer.status, 400, "{path}");
            assert_eq!(answer.json()["error"], "invalid path", "{path}");
        }
    })
    .unwrap();
}

#[test]
fn post_search_returns_hits() {
    sb_rt::run(async {
        let routes = served(None).0;
        let answer = routes
            .post(&format!("{BASE}/search"), &json!({"text": "x"}))
            .await;
        assert_eq!(
            answer.text,
            concat!(
                r#"{"hits":[{"chunk":{"chunkId":"c","path":"a.cs","startLine":1,"endLine":1,"#,
                r#""content":"x","tokenCount":1},"scores":{"fts":1,"hnsw":0.9,"rrf":0.1}}],"#,
                r#""budgetUsed":1,"truncated":false}"#
            )
        );
    })
    .unwrap();
}

#[test]
fn post_search_rejects_non_string_text_with_400() {
    sb_rt::run(async {
        let routes = served(None).0;
        let answer = routes
            .post(&format!("{BASE}/search"), &json!({"text": 123}))
            .await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json()["error"], "invalid text");
    })
    .unwrap();
}

#[test]
fn post_search_caps_top_k_at_100_and_forwards_documented_filters() {
    sb_rt::run(async {
        let (routes, vault) = served(None);
        let search = format!("{BASE}/search");
        routes
            .post(&search, &json!({"text": "x", "topK": 9999}))
            .await;
        assert_eq!(vault.query.calls()[0].top_k, Some(100.0));
        vault.query.mock_clear();
        routes
            .post(
                &search,
                &json!({
                    "text": "needle", "topK": 5, "budgetTokens": 1000,
                    "langFilter": ["typescript"], "pathGlob": "src/**/*.ts",
                    "focusFiles": ["src/a.ts"],
                }),
            )
            .await;
        let query = vault.query.calls().remove(0);
        assert_eq!(query.text.to_string_lossy(), "needle");
        assert_eq!(query.top_k, Some(5.0));
        assert_eq!(query.budget_tokens, Some(1000.0));
        assert_eq!(query.lang_filter, Some(vec![VaultFileLang::Typescript]));
        assert_eq!(query.path_glob, Some("src/**/*.ts".into()));
        assert_eq!(query.focus_files, Some(vec!["src/a.ts".to_owned()]));
    })
    .unwrap();
}

#[test]
fn post_sync_returns_the_change_summary() {
    sb_rt::run(async {
        let routes = served(None).0;
        let answer = routes.send("POST", &format!("{BASE}/sync"), &[], "").await;
        assert_eq!(answer.json()["changed"], 2);
    })
    .unwrap();
}

#[test]
fn returns_404_for_an_unknown_vault_id() {
    sb_rt::run(async {
        let answer = served(None).0.get("/api/vaults/nope/tree").await;
        assert_eq!(answer.status, 404);
    })
    .unwrap();
}

#[test]
fn drops_the_registered_name_when_the_vault_is_unregistered() {
    sb_rt::run(async {
        let registry = VaultRegistry::new();
        registry
            .register(Rc::new(fake_vault("generic:abc")), Some("My Project"))
            .unwrap();
        assert_eq!(registry.name("generic:abc").as_deref(), Some("My Project"));
        registry.unregister("generic:abc");
        assert_eq!(registry.name("generic:abc"), None);
    })
    .unwrap();
}
